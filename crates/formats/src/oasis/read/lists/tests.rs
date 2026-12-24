use super::*;
use crate::Refusal;

/// Read from the start of some bytes, and check that all of them were used.
fn read<'a, T>(bytes: &'a [u8], read: impl FnOnce(&mut Source<&'a [u8]>) -> Result<T>) -> Result<T> {
    let mut source = Source::new(bytes);
    let value = read(&mut source)?;
    assert_eq!(source.offset(), bytes.len() as u64, "{bytes:02x?}");
    Ok(value)
}

fn refused<'a, T: std::fmt::Debug>(bytes: &'a [u8], read: impl FnOnce(&mut Source<&'a [u8]>) -> Result<T>, text: &str) {
    let refusal = read(&mut Source::new(bytes)).unwrap_err();
    let (Refusal::Invalid { reason, .. } | Refusal::Unsupported { reason, .. }) = &refusal else {
        panic!("{refusal:?}");
    };
    assert!(reason.contains(text), "{reason}");
}

fn v(x: i128, y: i128) -> Vector {
    Vector { x, y }
}

fn vectors(points: &[(i128, i128)]) -> Vec<Vector> {
    points.iter().map(|&(x, y)| v(x, y)).collect()
}

#[test]
fn displacements_of_the_draft_have_their_meaning() -> Result<()> {
    // Table 7-5 of the draft.
    assert_eq!(read(&[0xf9, 0x23], Source::signed)?, -2300);
    assert_eq!(read(&[0xf8, 0x23], Source::signed)?, 2300);
    assert_eq!(read(&[0x98, 0x2a], |source| source.directed(2))?, v(1350, 0));
    assert_eq!(read(&[0x9b, 0x2a], |source| source.directed(2))?, v(0, -1350));
    assert_eq!(read(&[0xcd, 0x01], |source| source.directed(3))?, v(-25, 25));
    assert_eq!(read(&[0xd7, 0x07], |source| source.directed(3))?, v(122, -122));
    assert_eq!(read(&[0xe9, 0x03, 0x7a], Source::displacement)?, v(122, 61));
    assert_eq!(read(&[0xec, 0x05], Source::displacement)?, v(-46, -46));
    assert_eq!(read(&[0xbb, 0x01, 0xb7, 0x0f], Source::displacement)?, v(-46, -987));
    Ok(())
}

#[test]
fn every_direction_has_its_number() -> Result<()> {
    let directions = [v(3, 0), v(0, 3), v(-3, 0), v(0, -3), v(3, 3), v(-3, 3), v(-3, -3), v(3, -3)];
    for (number, expected) in (0u8..).zip(directions) {
        if number < 4 {
            assert_eq!(read(&[3 << 2 | number], |source| source.directed(2))?, expected);
        }
        assert_eq!(read(&[3 << 3 | number], |source| source.directed(3))?, expected);
        assert_eq!(read(&[3 << 4 | number << 1], Source::displacement)?, expected);
    }
    // The second form has a sign for each axis.
    for (bytes, expected) in [([0b0000_1101, 4], v(3, 2)), ([0b0000_1111, 4], v(-3, 2)), ([0b0000_1101, 5], v(3, -2)), ([0b0000_1111, 5], v(-3, -2))]
    {
        assert_eq!(read(&bytes, Source::displacement)?, expected);
    }
    Ok(())
}

#[test]
fn point_lists_of_the_draft_have_their_meaning() -> Result<()> {
    // Table 7-8 of the draft, with the points read off figure 7-6.
    let open = |bytes: &[u8]| read(bytes, |source| source.point_list(Outline::Open));
    assert_eq!(open(&[0, 4, 0x0c, 0x08, 0x11, 0x05])?, vectors(&[(0, 0), (6, 0), (6, 4), (-2, 4), (-2, 2)]));
    assert_eq!(open(&[1, 4, 0x11, 4, 4, 4])?, vectors(&[(0, 0), (0, -8), (2, -8), (2, -6), (4, -6)]));
    assert_eq!(open(&[2, 5, 0x20, 0x19, 0x12, 0x0b, 0x12])?, vectors(&[(0, 0), (8, 0), (8, 6), (4, 6), (4, 4), (0, 4)]));
    assert_eq!(open(&[3, 4, 0x15, 0x21, 0x30, 0x13])?, vectors(&[(0, 0), (-2, 2), (-2, 6), (4, 6), (4, 4)]));
    assert_eq!(open(&[4, 2, 0x44, 0x09, 0x0d])?, vectors(&[(0, 0), (-4, 0), (-2, -6)]));
    let last = [5, 9, 1, 3, 0x29, 0, 1, 4, 1, 3, 1, 3, 0x2b, 4, 0x2b, 0, 1, 3, 1, 3];
    let points = [(0, 0), (0, -1), (10, -2), (20, -1), (30, -1), (40, -2), (40, -1), (30, 0), (20, 0), (10, -1)];
    assert_eq!(open(&last)?, vectors(&points));
    Ok(())
}

#[test]
fn a_closed_list_leaves_out_what_follows_from_the_rest() -> Result<()> {
    let closed = |bytes: &[u8]| read(bytes, |source| source.point_list(Outline::Closed));
    // A box, 4 wide and 3 high, from each of the two first directions. Two sides are left out.
    assert_eq!(closed(&[0, 2, 8, 6])?, vectors(&[(0, 0), (4, 0), (4, 3), (0, 3)]));
    assert_eq!(closed(&[1, 2, 6, 8])?, vectors(&[(0, 0), (0, 3), (4, 3), (4, 0)]));
    // An L. The last point is level with the one before it, or right above it.
    assert_eq!(closed(&[0, 4, 8, 6, 5, 6])?, vectors(&[(0, 0), (4, 0), (4, 3), (2, 3), (2, 6), (0, 6)]));
    assert_eq!(closed(&[1, 4, 8, 6, 5, 6])?, vectors(&[(0, 0), (0, 4), (3, 4), (3, 2), (6, 2), (6, 0)]));
    // The other types leave out one side, which must have a direction of the type.
    assert_eq!(closed(&[2, 3, 4 << 2, 3 << 2 | 1, 4 << 2 | 2])?, vectors(&[(0, 0), (4, 0), (4, 3), (0, 3)]));
    assert_eq!(closed(&[3, 2, 4 << 3, 4 << 3 | 1])?, vectors(&[(0, 0), (4, 0), (4, 4)]));
    assert_eq!(closed(&[4, 2, 4 << 4, 3 << 4 | 2])?, vectors(&[(0, 0), (4, 0), (4, 3)]));
    Ok(())
}

#[test]
fn point_lists_that_break_a_rule_are_refused() {
    let closed = |bytes: &[u8], text: &str| refused(bytes, |source| source.point_list(Outline::Closed), text);
    closed(&[6, 2, 0, 0], "undefined type 6");
    closed(&[0, 3, 2, 2, 2], "odd number");
    closed(&[4, 1, 2], "too few");
    closed(&[0, 0], "too few");
    closed(&[0, 2, 0, 2], "displacement of 0");
    closed(&[2, 2, 4 << 2, 3 << 2 | 1], "last side");
    closed(&[3, 2, 4 << 3, 3 << 3 | 1], "last side");
    closed(&[4, 2, 4 << 4], "the file ends");
    let open = |bytes: &[u8], text: &str| refused(bytes, |source| source.point_list(Outline::Open), text);
    open(&[1, 0], "too few");
    open(&[1, 2, 2, 0], "displacement of 0");
    // The count takes no memory before the displacements are there.
    open(&[4, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0x7f], "the file ends");
}

fn copies(bytes: &[u8]) -> Result<Vec<Vector>> {
    let repetition = read(bytes, Source::repetition)?.unwrap();
    let all: Vec<_> = [Ok(v(0, 0))].into_iter().chain(repetition.copies()).collect::<Result<_>>()?;
    assert_eq!(repetition.count(), Some(all.len() as u64));
    Ok(all)
}

#[test]
fn every_repetition_has_its_places() -> Result<()> {
    let grid = |columns: i128, rows: i128, dx: i128, dy: i128| -> Vec<Vector> {
        (0..rows).flat_map(|row| (0..columns).map(move |column| v(column * dx, row * dy))).collect()
    };
    assert_eq!(read(&[0], Source::repetition)?, None);
    assert_eq!(copies(&[1, 1, 0, 10, 20])?, grid(3, 2, 10, 20));
    assert_eq!(copies(&[2, 1, 10])?, grid(3, 1, 10, 0));
    assert_eq!(copies(&[3, 1, 20])?, grid(1, 3, 0, 20));
    assert_eq!(copies(&[4, 1, 10, 15])?, vectors(&[(0, 0), (10, 0), (25, 0)]));
    assert_eq!(copies(&[5, 1, 5, 2, 3])?, vectors(&[(0, 0), (10, 0), (25, 0)]), "the grid comes after the dimension");
    assert_eq!(copies(&[6, 1, 10, 15])?, vectors(&[(0, 0), (0, 10), (0, 25)]));
    assert_eq!(copies(&[7, 1, 5, 2, 3])?, vectors(&[(0, 0), (0, 10), (0, 25)]));
    // Steps of (4, 1) and (-1, 3), as g-deltas of the second form.
    let tilted: Vec<_> = (0..3).flat_map(|row| (0..2).map(move |column| v(4 * column - row, column + 3 * row))).collect();
    assert_eq!(copies(&[8, 0, 1, 4 << 2 | 1, 2, 1 << 2 | 3, 6])?, tilted);
    assert_eq!(copies(&[9, 1, 4 << 2 | 1, 3])?, vectors(&[(0, 0), (4, -1), (8, -2)]));
    assert_eq!(copies(&[10, 1, 4 << 2 | 1, 3, 2 << 4])?, vectors(&[(0, 0), (4, -1), (6, -1)]));
    assert_eq!(copies(&[11, 1, 10, 4 << 2 | 1, 3, 2 << 4])?, vectors(&[(0, 0), (40, -10), (60, -10)]));
    Ok(())
}

#[test]
fn a_list_with_even_steps_is_a_grid() -> Result<()> {
    let row = |columns, column| Some(Repetition::Grid { columns, rows: 1, column, row: Vector::default() });
    assert_eq!(read(&[4, 2, 7, 7, 7], Source::repetition)?, row(4, v(7, 0)));
    assert_eq!(read(&[7, 0, 3, 5], Source::repetition)?, row(2, v(0, 15)));
    assert_eq!(read(&[10, 1, 1 << 4 | 4, 1 << 4 | 4], Source::repetition)?, row(3, v(-1, 0)));
    assert!(matches!(read(&[4, 2, 7, 7, 8], Source::repetition)?, Some(Repetition::Places(_))));
    assert!(matches!(read(&[4, 2, 8, 7, 7], Source::repetition)?, Some(Repetition::Places(_))));
    Ok(())
}

#[test]
fn repetitions_that_break_a_rule_are_refused() {
    refused(&[12], Source::repetition, "undefined type 12");
    let most = [0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 1];
    refused(&[&[2][..], &most].concat(), Source::repetition, "+ 2 copies");
    refused(&[4, 0xff, 0xff, 0xff, 0xff, 0x7f], Source::repetition, "the file ends");
}
