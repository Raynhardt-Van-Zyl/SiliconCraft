use proptest::prelude::*;
use siliconcraft_geometry::Coord;

use super::*;
use crate::test_cells::rect;

#[test]
fn an_empty_index_finds_nothing() {
    let mut found = vec![7];
    assert_eq!(Index::new([]).near(&rect(0, 0, 9, 9), &mut found), 0);
    assert_eq!(Index::new([]).any(&rect(0, 0, 9, 9)), (false, 0));
    assert!(found.is_empty());
}

#[test]
fn long_shapes_side_by_side_are_found_with_little_work() {
    let wires = |exchanged: bool| {
        let wire = |i: Coord| rect(-i * 7919 % 100_003, 100 * i, 2_000_000 + i * 6007 % 100_003, 100 * i + 40);
        let turned = |shape: Rect| rect(shape.min.y, shape.min.x, shape.max.y, shape.max.x);
        (0..20_000).map(move |i| if exchanged { turned(wire(i)) } else { wire(i) }).collect::<Vec<_>>()
    };
    let mut found = Vec::new();
    for exchanged in [false, true] {
        let shapes = wires(exchanged);
        let index = Index::new(shapes.iter().copied());
        for position in (0..20_000).step_by(977) {
            let visited = index.near(&Rect { min: shapes[position].max, max: shapes[position].max }, &mut found);
            assert_eq!(found, [position]);
            assert!(visited < 100, "{visited} visits for one of 20,000 shapes");
        }
    }
}

#[test]
fn equal_and_huge_shapes_work() {
    let everything = rect(Coord::MIN, Coord::MIN, Coord::MAX, Coord::MAX);
    let index = Index::new([everything; 100]);
    let mut found = Vec::new();
    index.near(&rect(0, 0, 0, 0), &mut found);
    found.sort_unstable();
    assert_eq!(found, (0..100).collect::<Vec<_>>());
    let (any, visited) = index.any(&rect(0, 0, 0, 0));
    assert!(any && visited < 20, "one shape is enough, not {visited}");
}

proptest! {
    #[test]
    fn the_index_finds_what_a_scan_of_all_shapes_finds(
        shapes in prop::collection::vec((-50..50i64, -50..50i64, 1..40i64, 1..40i64), 0..80),
        area in (-60..60i64, -60..60i64, 0..30i64, 0..30i64),
    ) {
        let to_rect = |(x, y, width, height): (i64, i64, i64, i64)| rect(x, y, x + width, y + height);
        let (shapes, area) = (shapes.into_iter().map(to_rect).collect::<Vec<_>>(), to_rect(area));
        let mut found = Vec::new();
        Index::new(shapes.iter().copied()).near(&area, &mut found);
        found.sort_unstable();
        let expected: Vec<_> = (0..shapes.len()).filter(|&position| crate::test_cells::touch(&shapes[position], &area)).collect();
        prop_assert_eq!(Index::new(shapes.iter().copied()).any(&area).0, !expected.is_empty());
        prop_assert_eq!(found, expected);
    }
}
