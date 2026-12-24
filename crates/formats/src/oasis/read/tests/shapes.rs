//! Every record of a shape or a text, in every form.

use super::*;

/// The shapes in a cell with these records, without their layer.
fn drawn(records: &[&[u8]]) -> Result<Vec<Geometry>> {
    Ok(shapes(&cell(&records.concat()))?.0.into_iter().map(|(_, geometry)| geometry).collect())
}

const CLEANED: &str = "POLYGON records that lost repeated points or zero-width spikes, with the same area: 1, first at byte 37 in cell \"A\"";

#[test]
fn rectangles_and_squares_use_the_sizes_before_them() -> Result<()> {
    let found = drawn(&[
        &RECTANGLE,
        // Another layer, and then only a position.
        &[20, 0b0001_0010, 7, 4],
        &[20, 0b0000_1000, 5],
        // A square has one size, which is the width and the height of what follows.
        &[20, 0b1100_0000, 7],
        &[20, 0b0010_0000, 3],
        &[20, 0b1000_0000],
        &[20, 0b0000_0000],
        // Relative positions add up.
        &[16, 20, 0b0001_1000, 2, 4, 20, 0b0001_1000, 2, 4, 20, 0],
    ])?;
    let expected = [
        rect(0, 0, 10, 20),
        rect(2, 0, 12, 20),
        rect(2, -2, 12, 18),
        rect(2, -2, 9, 5),
        rect(2, -2, 9, 1),
        rect(2, -2, 9, 5),
        rect(2, -2, 9, 5),
        rect(3, 0, 10, 7),
        rect(4, 2, 11, 9),
        rect(4, 2, 11, 9),
    ];
    assert_eq!(found, expected);
    let layers: Vec<_> = shapes(&cell(&[&RECTANGLE[..], &[20, 0b0000_0010, 7, 20, 0]].concat()))?.0.into_iter().map(|shape| shape.0).collect();
    assert_eq!(layers, [METAL, PIN, PIN]);
    refused(&cell(&[20, 0b1110_0011, 5, 0, 1, 1]), "RECTANGLE: a square with a height")?;
    refused(&cell(&[20, 0b0100_0011, 5, 0, 1]), "RECTANGLE: it leaves out the height")?;
    refused(&cell(&[20, 0b0110_0001, 5, 1, 1]), "RECTANGLE: it leaves out the datatype")?;
    refused(&cell(&[20, 0b0110_0011, 5, 0, 1, 0]), "RECTANGLE: a rectangle without area")?;
    refused(&cell(&[20, 0b0110_0011, 5, 1, 1, 1]), "RECTANGLE: unmapped OASIS pair GdsLayer { layer: 5, datatype: 1 } on RECTANGLE")?;
    refused(&cell(&[20, 0b0110_0011, 0x80, 0x80, 4, 0, 1, 1]), "RECTANGLE: layer 65536 and datatype 0: a layer map has numbers up to 65535")?;
    Ok(())
}

#[test]
fn polygons_keep_their_start_and_become_counter_clockwise() -> Result<()> {
    // The point lists of the types 0 to 4 for a rectangle or a triangle at (1, 2), some of them clockwise.
    let polygon_at = |list: &[u8]| drawn(&[&[21, 0b0011_1011, 5, 0], list, &[2, 4]]);
    assert_eq!(polygon_at(&[0, 2, 8, 6])?, [polygon(&[(1, 2), (5, 2), (5, 5), (1, 5)])]);
    assert_eq!(polygon_at(&[1, 2, 6, 8])?, [polygon(&[(1, 2), (5, 2), (5, 5), (1, 5)])]);
    assert_eq!(polygon_at(&[2, 3, 17, 12, 19])?, [polygon(&[(1, 2), (4, 2), (4, 6), (1, 6)])]);
    assert_eq!(polygon_at(&[3, 2, 32, 33])?, [polygon(&[(1, 2), (5, 2), (5, 6)])]);
    assert_eq!(polygon_at(&[4, 2, 17, 2, 64])?, [polygon(&[(1, 2), (9, 3), (5, 3)])]);
    // Type 5 changes the step: (4, 1), then (4, 1) + (0, 2).
    assert_eq!(polygon_at(&[5, 2, 17, 2, 34])?, [polygon(&[(1, 2), (5, 3), (9, 6)])]);

    // The list stays, also after a path with one of its own.
    let path = [22, 0b1110_0000, 1, 5, 4, 1, 64];
    let found = drawn(&[&[21, 0b0010_0011, 5, 0, 3, 2, 32, 33], &path, &[21, 0b0001_0000, 20]])?;
    assert_eq!(found[2], polygon(&[(10, 0), (14, 0), (14, 4)]));
    refused(&cell(&[21, 0b0000_0011, 5, 0]), "POLYGON: it leaves out the point list")?;
    refused(&cell(&[21, 0b0100_0011, 5, 0]), "POLYGON: undefined bits in its first byte 0x43")?;
    Ok(())
}

#[test]
fn polygons_that_touch_themselves_are_divided_as_in_a_gdsii_import() -> Result<()> {
    // A spike to the right of a square, along its lower side.
    let spike = [21, 0b0010_0011, 5, 0, 2, 4, 8 << 2, 4 << 2 | 2, 4 << 2 | 1, 4 << 2 | 2];
    let (found, report) = shapes(&cell(&spike))?;
    assert_eq!(found, [(METAL, polygon(&[(0, 0), (4, 0), (4, 4), (0, 4)]))]);
    assert_eq!(report.warnings, [CLEANED]);
    // Two squares that meet at a corner, and two triangles that do.
    let squares = [21, 0b0010_0011, 5, 0, 0, 6, 8, 8, 8, 8, 9, 9];
    let (found, report) = shapes(&cell(&squares))?;
    assert_eq!(found, [(METAL, rect(0, 0, 4, 4)), (METAL, rect(4, 4, 8, 8))]);
    assert!(report.warnings[0].starts_with("POLYGON records that touch themselves and became rectangles, with the same area: 1"));
    let triangles = [21, 0b0010_0011, 5, 0, 4, 5, 2 << 4, 2 << 4 | 2, 2 << 4, 2 << 4 | 2, 2 << 4 | 12];
    let (found, report) = shapes(&cell(&triangles))?;
    let mut expected = 0;
    for (_, shape) in &found {
        let Geometry::Polygon(shape) = shape else { panic!("{shape:?}") };
        expected += shape.signed_area2()?;
    }
    assert_eq!((found.len(), expected), (2, 8));
    assert!(report.warnings[0].starts_with("POLYGON records with sloped sides that touch themselves and became simple polygons"));
    // A line, and a loop that winds around its middle twice.
    refused(&cell(&[21, 0b0010_0011, 5, 0, 4, 2, 32, 32]), "POLYGON: the outline is a degenerate or non-simple polygon")?;
    let twice = [21, 0b0010_0011, 5, 0, 0, 6, 16, 16, 9, 9, 16, 16];
    refused(&cell(&twice), "at byte 37 in cell \"A\", POLYGON: the outline")?;
    Ok(())
}

#[test]
fn paths_have_their_width_and_ends() -> Result<()> {
    // A half-width of 5 and the points (0, 0), (10, 0), with each scheme for the two ends.
    let path = |scheme: &[u8]| drawn(&[&[22, 0b1110_0011, 5, 0, 5], scheme, &[4, 1, 160, 1]]);
    let line = [(0, 0), (10, 0)];
    let with = |begin, end| vec![wire(&line, 10, PathEnd::Extended { begin, end })];
    assert_eq!(path(&[0b0101])?, [wire(&line, 10, PathEnd::Flush)]);
    assert_eq!(path(&[0b1010])?, [wire(&line, 10, PathEnd::HalfWidth)]);
    assert_eq!(path(&[0b1111, 6, 9])?, with(3, -4));
    assert_eq!(path(&[0b0110])?, with(0, 5));
    assert_eq!(path(&[0b1001])?, with(5, 0));
    assert_eq!(path(&[0b1101, 6])?, with(3, 0));
    assert_eq!(path(&[0b1011, 6])?, with(5, 3));
    refused(&cell(&[22, 0b1110_0011, 5, 0, 5, 0b0100, 4, 1, 2]), "PATH: it leaves out the extension")?;
    refused(&cell(&[22, 0b1110_0011, 5, 0, 5, 16, 4, 1, 2]), "PATH: the undefined extension scheme 16")?;

    // A scheme can keep one of the two ends, and a path can leave out everything.
    let found = drawn(&[
        &[22, 0b1110_0011, 5, 0, 5, 0b1111, 6, 8, 4, 1, 160, 1],
        &[22, 0b1000_0000, 0b0100],
        &[22, 0b1000_0000, 0b0010],
        &[22, 0b0001_1000, 2, 4],
        &[22, 0b1100_0000, 0, 0b0101],
        &[22, 0b0100_0000, 1],
    ])?;
    let moved = [(1, 2), (11, 2)];
    let expected = [
        wire(&line, 10, PathEnd::Extended { begin: 3, end: 4 }),
        wire(&line, 10, PathEnd::Extended { begin: 0, end: 4 }),
        wire(&line, 10, PathEnd::Extended { begin: 0, end: 5 }),
        wire(&moved, 10, PathEnd::Extended { begin: 0, end: 5 }),
    ];
    assert_eq!(found[..4], expected);
    assert_eq!(found[4..], [wire(&moved, 0, PathEnd::Flush), wire(&moved, 2, PathEnd::Flush)]);
    Ok(())
}

#[test]
fn an_extension_by_half_of_an_earlier_width_is_not_guessed() -> Result<()> {
    let first = [22, 0b1110_0011, 5, 0, 5, 0b1010, 4, 1, 160, 1];
    assert_eq!(drawn(&[&first, &[22, 0b0100_0000, 5]])?.len(), 2);
    refused(&cell(&[&first[..], &[22, 0b0100_0000, 6]].concat()), "PATH: it leaves out an extension, and the path before it was extended by half")?;
    assert_eq!(drawn(&[&first, &[22, 0b1100_0000, 6, 0b1010]])?[1], wire(&[(0, 0), (10, 0)], 12, PathEnd::HalfWidth));
    Ok(())
}

#[test]
fn the_half_width_of_a_path_can_be_half_a_nanometre() -> Result<()> {
    // The grid is half a nanometre, so 5 steps to each side are a width of 5 nm.
    let read = |records: &[u8]| shapes(&[&start(&[0, 0xd0, 0x0f]), &[14, 1, b'A'][..], records, &end()].concat());
    let (found, _) = read(&[22, 0b1110_0011, 5, 0, 5, 0b1010, 4, 1, 192, 2])?;
    assert_eq!(found, [(METAL, wire(&[(0, 0), (10, 0)], 5, PathEnd::HalfWidth))]);
    let mixed = [&start(&[0, 0xd0, 0x0f]), &[14, 1, b'A', 22, 0b1110_0011, 5, 0, 5, 0b1001, 4, 1, 192, 2][..], &end()].concat();
    refused(&mixed, "PATH: an extension of 5 grid steps of 1/2 nm, which is not a whole number of nanometres")?;
    Ok(())
}

#[test]
fn a_path_with_a_circle_at_each_end_has_round_ends() -> Result<()> {
    // From (1, 2) to (11, 2), 10 wide.
    let path = [22, 0b1111_1011, 5, 0, 5, 0b0101, 4, 1, 160, 1, 2, 4];
    let (at_start, at_end) = ([27, 0b0010_0000, 5], [27, 0b0001_0000, 22]);
    let round = wire(&[(1, 2), (11, 2)], 10, PathEnd::Round);
    let (found, report) = shapes(&cell(&[&path[..], &at_start, &at_end].concat()))?;
    assert_eq!(found, [(METAL, round.clone())]);
    assert_eq!(report.warnings, ["PATH records with a CIRCLE at both ends that became wires with round ends: 1, first at byte 52 in cell \"A\""]);
    // What says nothing about shapes can be between them, and other shapes can follow.
    let property = [28, 0b0000_0100, 1, b'P'];
    let found = drawn(&[&path, &property, &at_start, &[0], &stored(&at_end), &[20, 0b0111_1000, 1, 1, 0, 0]])?;
    assert_eq!(found, [round, rect(0, 0, 1, 1)]);

    let stray = "CIRCLE: a circle, which the design cannot hold exactly";
    refused(&cell(&[27, 0b0010_0011, 5, 0, 5]), stray)?;
    for circles in [
        // Only one, the two in the other order, another radius, another layer and a repetition.
        &[&path[..], &at_start].concat(),
        &[&path[..], &[27, 0b0011_0000, 5, 22]].concat(),
        &[&path[..], &[27, 0b0010_0000, 6]].concat(),
        &[&path[..], &[27, 0b0010_0010, 7, 5]].concat(),
        &[&path[..], &[27, 0b0010_0100, 5, 2, 0, 1]].concat(),
        &[&path[..], &at_start, &[27, 0b0000_0000]].concat(),
        // With another shape in between, and after both circles.
        &[&path[..], &[20, 0b1100_0000, 1], &at_start].concat(),
        &[&path[..], &at_start, &[20, 0b1100_0000, 1], &at_end].concat(),
        &[&path[..], &at_start, &at_end, &at_end].concat(),
    ] {
        refused(&cell(circles), stray)?;
    }
    // Two circles in the right places and order, but not what an export writes: of another radius, on another layer, and
    // each drawn twice.
    for circles in [
        [&[27, 0b0010_0000, 6][..], &at_end].concat(),
        [&[27, 0b0010_0010, 7, 5][..], &at_end].concat(),
        [&[27, 0b0010_0100, 5, 2, 0, 1][..], &[27, 0b0001_0100, 22, 0]].concat(),
    ] {
        refused(&cell(&[&path[..], &circles].concat()), stray)?;
    }
    // The path has to be flush and drawn once. This one goes from (0, 0) to (10, 0).
    let with_ends = |scheme: &[u8]| [&[22, 0b1110_0011, 5, 0, 5][..], scheme, &[4, 1, 160, 1]].concat();
    let circles = [27, 0b0010_0000, 5, 27, 0b0001_0000, 20];
    assert_eq!(drawn(&[&with_ends(&[0b0101]), &circles])?, [wire(&[(0, 0), (10, 0)], 10, PathEnd::Round)]);
    for scheme in [&[0b1010][..], &[0b0110], &[0b1111, 2, 2]] {
        refused(&cell(&[&with_ends(scheme)[..], &circles].concat()), stray)?;
    }
    let repeated = [22, 0b1110_0111, 5, 0, 5, 0b0101, 4, 1, 160, 1, 2, 0, 50];
    refused(&cell(&[&repeated[..], &circles].concat()), stray)?;
    // The first of two circles is the one that has no place, wherever that is noticed.
    refused(&cell(&[&path[..], &at_start].concat()), "at byte 49 in cell \"A\", CIRCLE")?;
    refused(&file(&[&[14, 1, b'A'][..], &path, &at_start, &[14, 1, b'B']].concat()), "at byte 49 in cell \"A\", CIRCLE")?;
    Ok(())
}

#[test]
fn trapezoids_become_polygons_or_rectangles() -> Result<()> {
    // 10 wide and 4 high at (1, 2). The figures have tests of their own.
    let level = |record: u8, deltas: &[u8]| drawn(&[&[record, 0b0111_1011, 5, 0, 10, 4], deltas, &[2, 4]]);
    assert_eq!(level(23, &[6, 5])?, [polygon(&[(1, 2), (11, 2), (9, 6), (4, 6)])]);
    assert_eq!(level(24, &[6])?, [polygon(&[(1, 2), (11, 2), (11, 6), (4, 6)])]);
    assert_eq!(level(25, &[5])?, [polygon(&[(1, 2), (11, 2), (9, 6), (1, 6)])]);
    assert_eq!(level(23, &[0, 0])?, [rect(1, 2, 11, 6)]);
    let upright = |record: u8, deltas: &[u8]| drawn(&[&[record, 0b1111_1011, 5, 0, 4, 10], deltas, &[2, 4]]);
    assert_eq!(upright(23, &[6, 5])?, [polygon(&[(1, 5), (5, 2), (5, 12), (1, 10)])]);
    assert_eq!(upright(24, &[7])?, [polygon(&[(1, 2), (5, 5), (5, 12), (1, 12)])]);
    assert_eq!(upright(25, &[4])?, [polygon(&[(1, 2), (5, 2), (5, 10), (1, 12)])]);
    // Triangles.
    assert_eq!(level(23, &[20, 0])?, [polygon(&[(1, 2), (11, 2), (11, 6)])]);
    refused(&cell(&[23, 0b0110_0011, 5, 0, 10, 4, 22, 0]), "TRAPEZOID: slopes that do not fit in the box")?;
    refused(&cell(&[23, 0b0110_0011, 5, 0, 10, 4, 12, 11]), "TRAPEZOID: slopes that do not fit in the box")?;
    refused(&cell(&[23, 0b0110_0011, 5, 0, 10, 0, 0, 0]), "TRAPEZOID: a trapezoid without area")?;
    let report = shapes(&cell(&[24, 0b0110_0011, 5, 0, 10, 4, 6]))?.1;
    assert_eq!(report.warnings, ["TRAPEZOID and CTRAPEZOID records that became polygons or rectangles: 1, first at byte 37 in cell \"A\""]);
    Ok(())
}

#[test]
fn compact_trapezoids_have_a_type_and_the_sizes_it_needs() -> Result<()> {
    let found = drawn(&[
        // Type 4 in a box of 10 by 4 at (1, 2).
        &[26, 0b1111_1011, 5, 0, 4, 10, 4, 2, 4],
        // A triangle with only a width, which is then the height too.
        &[26, 0b1100_0000, 16, 5],
        &[20, 0b0000_0000],
        // A triangle with only a height, which is then the width too.
        &[26, 0b1010_0000, 20, 3],
        &[20, 0b0000_0000],
        // The type stays, and so does the height.
        &[26, 0b0000_0000],
        &[26, 0b1000_0000, 25],
        &[26, 0b1010_0000, 24, 9],
    ])?;
    let expected = [
        polygon(&[(1, 2), (11, 2), (7, 6), (5, 6)]),
        polygon(&[(1, 2), (6, 2), (1, 7)]),
        rect(1, 2, 6, 7),
        polygon(&[(1, 2), (7, 2), (4, 5)]),
        rect(1, 2, 4, 5),
        polygon(&[(1, 2), (7, 2), (4, 5)]),
        rect(1, 2, 4, 5),
        rect(1, 2, 4, 11),
    ];
    assert_eq!(found, expected);
    let refuse = |fields: &[u8], text: &str| refused(&cell(&[&[26][..], fields].concat()), text);
    refuse(&[0b1110_0011, 5, 0, 26, 9, 9], "CTRAPEZOID: the undefined type 26")?;
    refuse(&[0b0110_0011, 5, 0, 9, 9], "CTRAPEZOID: it leaves out the type")?;
    refuse(&[0b1110_0011, 5, 0, 16, 9, 9], "a width and a height for type 16")?;
    refuse(&[0b1110_0011, 5, 0, 20, 9, 9], "a width and a height for type 20")?;
    refuse(&[0b1110_0011, 5, 0, 0, 4, 5], "a box that is too short")?;
    refuse(&[0b1010_0011, 5, 0, 0, 5], "it leaves out the width")?;
    refuse(&[0b1110_0011, 5, 0, 24, 5, 0], "a trapezoid without area")?;
    refuse(&[0b1100_0011, 5, 0, 16, 0], "a trapezoid without area")?;
    Ok(())
}

#[test]
fn texts_become_labels() -> Result<()> {
    let found = drawn(&[
        &[19, 0b0101_1011, 2, b'a', b' ', 5, 7, 2, 4],
        // The string stays, and the text layer is not the layer of a shape.
        &[19, 0b0001_0000, 6],
        &RECTANGLE,
        &[19, 0b0100_1000, 1, b'b', 1],
    ])?;
    assert_eq!(found, [label(1, 2, "a "), label(3, 2, "a "), rect(0, 0, 10, 20), label(3, 0, "b")]);
    refused(&cell(&[19, 0b1000_0000]), "TEXT: undefined bits in its first byte 0x80")?;
    refused(&cell(&[19, 0b0001_1011, 5, 7, 2, 4]), "TEXT: it leaves out the text,")?;
    refused(&cell(&[&RECTANGLE[..], &[19, 0b0100_0000, 1, b'a']].concat()), "TEXT: it leaves out the text layer")?;
    refused(&cell(&[19, 0b0100_0011, 0, 5, 7]), "TEXT: an empty text, which has no native label")?;
    refused(&file(&[5, 0, 14, 1, b'A', 19, 0b0110_0011, 0, 5, 7]), "at byte 39 in cell \"A\", TEXT: an empty text")?;
    refused(&cell(&[19, 0b0100_0011, 1, 7, 5, 7]), "TEXT: a text must have printable ASCII characters")?;
    Ok(())
}

#[test]
fn a_repetition_of_a_shape_becomes_copies() -> Result<()> {
    let found = drawn(&[
        &[20, 0b0111_1111, 5, 0, 10, 20, 2, 4, 1, 0, 0, 30, 40],
        // A position is that of the first copy.
        &[20, 0b0000_0000],
        &[19, 0b0101_1111, 1, b'a', 5, 7, 2, 4, 6, 1, 5, 6],
        &[21, 0b0010_0100, 3, 2, 32, 33, 9, 0, 0x65, 3],
        &[22, 0b1110_0100, 1, 5, 4, 1, 64, 0],
    ])?;
    let expected = [
        rect(1, 2, 11, 22),
        rect(31, 2, 41, 22),
        rect(1, 42, 11, 62),
        rect(31, 42, 41, 62),
        rect(1, 2, 11, 22),
        label(1, 2, "a"),
        label(1, 7, "a"),
        label(1, 13, "a"),
        polygon(&[(1, 2), (5, 2), (5, 6)]),
        polygon(&[(26, 1), (30, 1), (30, 5)]),
        wire(&[(1, 2), (5, 2)], 2, PathEnd::Flush),
        wire(&[(26, 1), (30, 1)], 2, PathEnd::Flush),
    ];
    assert_eq!(found, expected);
    let far = [0xfe, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 1];
    let two = [&[19, 0b0101_0111, 1, b'a', 5, 7][..], &far, &[2, 0, 1]].concat();
    refused(&cell(&two), "TEXT: a copy that does not fit in the 64-bit range of coordinates")?;
    // From one end of the range to the other. The distance is more than any coordinate.
    let lowest = [0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 1];
    let widest = [0xfe, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 1];
    let ends = [&[19, 0b0101_0111, 1, b'a', 5, 7][..], &lowest, &[2, 0], &widest].concat();
    assert_eq!(drawn(&[&ends])?, [label(-i64::MAX, 0, "a"), label(i64::MAX, 0, "a")]);
    Ok(())
}

#[test]
fn a_repetition_that_becomes_copies_is_reported() -> Result<()> {
    let copies = |place| {
        let reason = "because the design has arrays only for evenly spaced placements";
        format!("records with a repetition that became copies, {reason}: 1, first at byte {place} in cell \"A\"")
    };
    assert_eq!(shapes(&cell(&[20, 0b0110_0111, 5, 0, 10, 20, 2, 0, 30]))?.1.warnings, [copies(37)]);
    let placed = |repetition: &[u8]| -> Result<Vec<String>> {
        Ok(import(&file(&[&[14, 1, b'B', 14, 1, b'A', 17, 0b1000_1000, 1, b'B'][..], repetition].concat()))?.1.warnings)
    };
    assert_eq!(placed(&[4, 1, 10, 15])?, [copies(40)]);
    assert!(placed(&[4, 1, 10, 10])?.is_empty());
    Ok(())
}

#[test]
fn numbers_beyond_the_coordinates_are_refused() -> Result<()> {
    let largest = [0xfe, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 1];
    let beyond = [0x80, 0x80, 0x80, 0x80, 0x80, 0x80, 0x80, 0x80, 0x80, 2];
    let text = |x: &[u8]| cell(&[&[19, 0b0101_0011, 1, b'a', 5, 7][..], x].concat());
    assert_eq!(shapes(&text(&largest))?.0, [(PIN, label(i64::MAX, 0, "a"))]);
    refused(&text(&beyond), "TEXT: an x coordinate of 9223372036854775808 grid steps of 1 nm, which does not fit in 64 bits as nanometres")?;
    // A rectangle from the largest coordinate, and one as wide as the whole range.
    refused(&cell(&[&[20, 0b0111_0011, 5, 0, 1, 1][..], &largest].concat()), "RECTANGLE: an x coordinate of 9223372036854775808")?;
    // Bytes that add nothing are fine up to a limit.
    let padded = |zeros: usize| text(&[&[0x82][..], &vec![0x80; zeros], &[0]].concat());
    assert_eq!(shapes(&padded(30))?.0, [(PIN, label(1, 0, "a"))]);
    refused(&padded(31), "TEXT: an integer of more than 32 bytes")?;
    let bits = |last: u8| text(&[&[0x80; 17][..], &[last]].concat());
    refused(&bits(1), "TEXT: an x coordinate of")?;
    refused(&bits(2), "TEXT: an integer of more than 120 bits")?;
    // Relative steps cannot overflow either.
    let step = [&[0x80; 17][..], &[1]].concat();
    let far = [&[16, 21, 0b0011_0011, 5, 0, 4, 2][..], &step, &step, &step].concat();
    refused(&cell(&far), "POLYGON: an x coordinate of")?;
    // Sides that grow by such a step are soon too large for any integer.
    let growing = [&[21, 0b0010_0011, 5, 0, 5, 120][..], &step.repeat(120)].concat();
    refused(&cell(&growing), "at byte 37 in cell \"A\", POLYGON: coordinates or distances that are too large to calculate with")?;
    Ok(())
}
