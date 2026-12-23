use proptest::prelude::*;

use super::*;
use crate::test_cells::*;
use crate::{Place, check_enclosure};

fn expect_extension(layer: &Region, over: &Region, min: Coord, places: &[Place]) -> Result<()> {
    expect([layer, over], places, |[layer, over]| check_extension(layer, over, min))
}

fn ends(markers: &[Rect]) -> Place {
    fault(Fault::Ends, markers)
}

#[test]
fn a_gate_extends_far_enough_on_both_ends() -> Result<()> {
    let active = region(&[rect(0, 0, 100, 60)])?;
    let gate = region(&[rect(40, -20, 50, 75)])?;
    expect_extension(&gate, &active, 15, &[])?;
    expect_extension(&gate, &active, 16, &[gap(0, 15, &[rect(40, 60, 50, 75)])])?;
    expect_extension(&gate, &active, 21, &[gap(0, 20, &[rect(40, -20, 50, 0)]), gap(0, 15, &[rect(40, 60, 50, 75)])])?;
    // The same rule for the source and drain, with the layers exchanged.
    expect_extension(&active, &gate, 40, &[])?;
    expect_extension(&active, &gate, 41, &[gap(40, 0, &[rect(0, 0, 40, 60)])])
}

#[test]
fn an_end_flush_with_the_other_layer_extends_by_zero() -> Result<()> {
    let active = region(&[rect(0, 0, 20, 12)])?;
    let flush = region(&[rect(8, -9, 10, 12)])?;
    expect_extension(&flush, &active, 0, &[])?;
    for min in [1, 2] {
        expect_extension(&flush, &active, min, &[gap(0, 0, &[rect(8, 11, 10, 13)])])?;
    }
    let short = region(&[rect(8, -9, 10, 13)])?;
    expect_extension(&short, &active, 1, &[])?;
    expect_extension(&short, &active, 2, &[gap(0, 1, &[rect(8, 12, 10, 13)])])?;
    // Two layers that are equal are flush everywhere.
    let edges = [rect(0, -1, 20, 1), rect(-1, 0, 1, 12), rect(19, 0, 21, 12), rect(0, 11, 20, 13)];
    expect_extension(&active, &active, 0, &[])?;
    expect_extension(&active, &active, 1, &[gap(0, 0, &edges)])
}

#[test]
fn a_second_active_on_the_way_changes_nothing() -> Result<()> {
    // The gate narrows inside the second active, 5 nm past the first.
    let actives = region(&[rect(0, 0, 20, 6), rect(0, 9, 20, 20)])?;
    let gate = region(&[rect(8, -12, 12, 11), rect(8, 11, 10, 34)])?;
    expect_extension(&gate, &actives, 5, &[])?;
    for min in [6, 10] {
        expect_extension(&gate, &actives, min, &[gap(0, 5, &[rect(10, 6, 12, 11)])])?;
    }
    // Only the side nearest to the end is reported.
    let straight = region(&[rect(8, -12, 12, 22)])?;
    expect_extension(&straight, &actives, 12, &[gap(0, 2, &[rect(8, 20, 12, 22)])])
}

#[test]
fn a_covered_corner_is_measured_to_the_nearest_notch() -> Result<()> {
    let active = region(&[rect(0, 0, 100, 50)])?;
    let notched = |x, y| minus(&[rect(-20, -20, 120, 70)], &[rect(x, y, 120, 70)]);
    expect_extension(&notched(105, 55)?, &active, 7, &[])?;
    expect_extension(&notched(105, 55)?, &active, 8, &[gap(5, 5, &[rect(100, 50, 105, 55)])])?;
    // A notch that starts right at the corner.
    expect_extension(&notched(100, 50)?, &active, 0, &[])?;
    expect_extension(&notched(100, 50)?, &active, 1, &[gap(0, 0, &[rect(99, 49, 101, 51)])])?;
    // Straight above the corner. The strip next to it only touches the notch.
    expect_extension(&notched(100, 57)?, &active, 7, &[])?;
    expect_extension(&notched(100, 57)?, &active, 8, &[gap(0, 7, &[rect(99, 50, 101, 57)])])
}

#[test]
fn a_layer_that_ends_on_the_other_is_an_incomplete_crossing() -> Result<()> {
    let active = region(&[rect(0, 0, 20, 12)])?;
    let expect_ends = |shapes: &[Rect], holes: &[Rect], island: &[Rect]| -> Result<()> {
        for min in [0, 2] {
            expect_extension(&minus(shapes, holes)?, &active, min, &[ends(island)])?;
        }
        Ok(())
    };
    expect_ends(&[rect(8, -4, 10, 6)], &[], &[rect(8, 0, 10, 6)])?;
    // A stub beside a gate that crosses completely.
    let gate = rect(8, -4, 10, 16);
    expect_ends(&[gate, rect(10, 5, 13, 7)], &[], &[rect(8, 0, 10, 5), rect(8, 5, 13, 7), rect(8, 7, 10, 12)])?;
    expect_ends(&[rect(16, 8, 24, 16)], &[], &[rect(16, 8, 20, 12)])?;
    // An end that hangs over one side.
    expect_ends(&[rect(-2, -4, 3, 7)], &[], &[rect(0, 0, 3, 7)])?;
    expect_ends(&[rect(8, 4, 10, 6)], &[], &[rect(8, 4, 10, 6)])?;
    // The corners of a hole don't make up for the covered corner.
    let around = [rect(12, 6, 20, 9), rect(12, 9, 15, 10), rect(16, 9, 20, 10), rect(12, 10, 20, 12)];
    expect_ends(&[rect(12, 6, 24, 16)], &[rect(15, 9, 16, 10)], &around)?;
    let ring = [rect(4, 4, 10, 6), rect(4, 6, 6, 8), rect(8, 6, 10, 8), rect(4, 8, 10, 10)];
    expect_ends(&[rect(4, 4, 10, 10)], &[rect(6, 6, 8, 8)], &ring)?;
    // A stub into a hole of the layer.
    let frame = [rect(-3, -3, 23, 15)];
    let holes = [rect(4, 4, 12, 7), rect(4, 7, 7, 8), rect(9, 7, 12, 8), rect(4, 8, 12, 10)];
    let found = check_extension(&minus(&frame, &[holes[0], holes[1], holes[2]])?, &active, 0)?;
    assert_eq!(found.places.len(), 1, "a tongue of 2 by 1 into the hole: {found:?}");
    assert_eq!(check_extension(&minus(&frame, &holes)?, &active, 0)?.places.len(), 1, "an island in the hole");
    assert_eq!(check_extension(&minus(&frame, &[rect(4, 4, 12, 10)])?, &active, 0)?, Findings::default());
    Ok(())
}

#[test]
fn a_free_corner_counts_on_the_boundary_of_a_hole_too() -> Result<()> {
    // Active has a hole like a bracket around a square, open at the upper right. The layer covers all of
    // active but a strip along two sides of that square, so its free corner (20, 20) lies on active, with
    // both edges ending in the hole.
    let hole = [rect(14, 14, 18, 32), rect(18, 28, 24, 32), rect(18, 14, 32, 18), rect(28, 18, 32, 24)];
    let active = minus(&[rect(0, 0, 44, 44)], &hole)?;
    let everything = [rect(-5, -5, 50, 50)];
    let found = check_extension(&minus(&everything, &[rect(16, 16, 20, 30), rect(20, 16, 30, 20)])?, &active, 0)?;
    assert!(matches!(&found.places[..], [Place { fault: Fault::Ends, .. }]), "{found:?}");
    // The same corner on the outer boundary, where the bracket is open to the outside.
    let corner = region(&[rect(18, 18, 44, 44)])?;
    expect_extension(&region(&[rect(20, 20, 50, 50)])?, &corner, 0, &[ends(&[rect(20, 20, 44, 44)])])?;
    // Without the strip there is no free corner.
    assert_eq!(check_extension(&minus(&everything, &hole)?, &active, 0)?, Findings::default());
    Ok(())
}

#[test]
fn bends_that_leave_the_other_layer_are_complete_crossings() -> Result<()> {
    let active = region(&[rect(0, 0, 20, 12)])?;
    let gates: [&[Rect]; 7] = [
        &[rect(8, -4, 10, 16)],
        // A step, an L and a T.
        &[rect(8, -4, 10, 6), rect(9, 6, 11, 16)],
        &[rect(8, 4, 10, 16), rect(8, 4, 24, 6)],
        &[rect(-4, 4, 24, 6), rect(8, 4, 10, 16)],
        // One end of active, all of it, and none of it.
        &[rect(-4, 6, 24, 16)],
        &[rect(-4, -4, 24, 16)],
        &[rect(-4, -4, 0, 16), rect(20, 12, 24, 16)],
    ];
    for gate in gates {
        for min in [0, 4] {
            expect_extension(&region(gate)?, &active, min, &[])?;
        }
    }
    expect_extension(&Region::default(), &active, 4, &[])?;
    expect_extension(&active, &Region::default(), 4, &[])
}

#[test]
fn a_turn_back_on_the_other_layer_is_reported_although_every_arm_leaves_it() -> Result<()> {
    let active = region(&[rect(0, 0, 20, 12)])?;
    let legs = [rect(8, -4, 10, 8), rect(14, -4, 16, 8)];
    let turn = region(&[legs[0], legs[1], rect(8, 8, 16, 10)])?;
    expect_extension(&turn, &active, 4, &[ends(&[rect(8, 0, 10, 8), rect(14, 0, 16, 8), rect(8, 8, 16, 10)])])?;
    // Two gates that are joined past the active cross it completely.
    expect_extension(&region(&[rect(8, -4, 10, 16), rect(14, -4, 16, 16), rect(8, 16, 16, 18)])?, &active, 4, &[])?;
    // A covered corner is reported, unless a slot splits the cover into two arms around a bend.
    let cover = rect(12, 6, 24, 16);
    expect_extension(&region(&[cover])?, &active, 4, &[ends(&[rect(12, 6, 20, 12)])])?;
    expect_extension(&minus(&[cover], &[rect(15, 8, 16, 16)])?, &active, 4, &[])
}

/// Two free corners make an end only if the other layer lies across the whole edge between them.
#[test]
fn an_edge_that_leaves_the_other_layer_in_the_middle_is_not_an_end() -> Result<()> {
    // The stem of an upside-down T ends at y = 12, right where a slot in active starts.
    let active = |slot: Rect| minus(&[rect(0, 0, 20, 30)], &[slot]);
    let layer = region(&[rect(-4, 2, 24, 5), rect(8, 5, 12, 12)])?;
    expect_extension(&layer, &active(rect(9, 12, 11, 20))?, 0, &[])?;
    // One nanometre of active above the stem makes it an end. So does a slot beside it.
    let stem = [rect(0, 2, 20, 5), rect(8, 5, 12, 12)];
    for slot in [rect(9, 13, 11, 20), rect(13, 12, 15, 20)] {
        expect_extension(&layer, &active(slot)?, 0, &[ends(&stem)])?;
    }
    Ok(())
}

#[test]
fn a_marker_goes_on_where_the_other_layer_starts_beside_it() -> Result<()> {
    let active = region(&[rect(8, 0, 20, 3), rect(0, 3, 20, 12)])?;
    expect_extension(&region(&[rect(8, -4, 10, 6)])?, &active, 0, &[ends(&[rect(8, 0, 10, 6)])])
}

#[test]
fn islands_that_touch_at_a_point_are_judged_on_their_own() -> Result<()> {
    let active = region(&[rect(0, 0, 20, 20)])?;
    // Two arms that meet at (10, 10). Each has a free corner there and a covered end beside it.
    let arms = region(&[rect(8, -4, 10, 10), rect(10, 10, 12, 24)])?;
    expect_extension(&arms, &active, 0, &[ends(&[rect(8, 0, 10, 10)]), ends(&[rect(10, 10, 12, 20)])])
}

#[test]
fn the_edges_of_the_coordinate_range_end_a_layer() -> Result<()> {
    let (lo, hi) = (Coord::MIN, Coord::MAX);
    let active = region(&[rect(lo, -5, hi, 5)])?;
    let gate = region(&[rect(0, lo, 3, hi)])?;
    assert_eq!(check_extension(&gate, &active, hi - 5)?, Findings::default());
    assert_eq!(check_extension(&gate, &active, hi - 4)?.places, [gap(0, hi - 5, &[rect(0, 5, 3, hi)])]);
    let everything = region(&[rect(lo, lo, hi, hi)])?;
    assert_eq!(check_extension(&everything, &active, 0)?, Findings::default());
    assert_eq!(check_extension(&everything, &active, 1)?.places.len(), 2);
    assert!(matches!(check_extension(&gate, &active, -1), Err(Refusal::Invalid { what: "drc::check_extension", .. })));
    Ok(())
}

#[test]
fn too_many_crossings_are_refused_with_the_count_and_the_limit() -> Result<()> {
    let wires = |count: Coord, exchanged: bool| {
        let length = 4 * count;
        let wire = |i: Coord| if exchanged { rect(4 * i, 0, 4 * i + 2, length) } else { rect(0, 4 * i, length, 4 * i + 2) };
        region(&(0..count).map(wire).collect::<Vec<_>>())
    };
    let (across, up) = (wires(3000, false)?, wires(3000, true)?);
    let refused = check_extension(&across, &up, 1);
    assert!(matches!(&refused, Err(Refusal::Unsupported { reason, .. }) if reason.contains("1048576")), "{refused:?}");
    Ok(())
}

/// Strips and boxes from a covered side or corner of `over` to the end of `layer`, walked cell by cell.
fn defined_distances(layer: &Cells, over: &Cells, min: Coord) -> Findings {
    let (on, under) = (|cell: Cell| layer.contains(&cell), |cell: Cell| over.contains(&cell));
    let mut found = strips(true, |at, x, y| {
        if !on(at(x - 1, y)) || !under(at(x - 1, y)) || under(at(x, y)) {
            return None;
        }
        let length = (0..min).find(|&length| !on(at(x + length, y)))?;
        // Another side of `over` with layer on its inside is nearer to the end.
        let nearer = (1..=length).any(|to| under(at(x + to - 1, y)) && !under(at(x + to, y)));
        (!nearer).then_some(length)
    });
    let starts = |[own, right, above, opposite]: [Cell; 4]| {
        let alone = |cell: Cell| on(cell) && !under(cell);
        if !on(own) || !under(own) || !alone(right) || !alone(above) || (on(opposite) && under(opposite)) { None } else { Some(!on(opposite)) }
    };
    found.extend(boxes(min, starts, on, |cell| !on(cell)));
    grouped(found)
}

fn distances(found: &Findings) -> Vec<Place> {
    found.places.iter().filter(|place| place.fault != Fault::Ends).cloned().collect()
}

/// The islands that a check marks as incomplete, as cells.
fn marked(found: &Findings) -> Vec<Cells> {
    let mut islands: Vec<Cells> =
        found.places.iter().filter(|place| place.fault == Fault::Ends).map(|place| place.markers.iter().copied().flat_map(block).collect()).collect();
    islands.sort();
    islands
}

/// Whether one edge of an island inside `over` ends in two convex corners, looking along rows and columns.
fn has_stub(island: &Cells, over: &Cells) -> bool {
    let free = |cell: Cell| over.contains(&cell) && !island.contains(&cell);
    [false, true].into_iter().any(|exchanged| {
        [1, -1].into_iter().any(|side| {
            let at = |x: Coord, y: Coord| if exchanged { (y, x) } else { (x, y) };
            let edge = |x: Coord, y: Coord| island.contains(&at(x, y)) && free(at(x, y + side));
            let convex = |x: Coord, y: Coord| free(at(x, y));
            (-2..SIDE + 2).any(|y| {
                (-2..SIDE + 2).any(|start| {
                    let end = (start..).find(|&x| !edge(x, y)).unwrap();
                    end > start && convex(start - 1, y) && convex(end, y)
                })
            })
        })
    })
}

proptest! {
    #![proptest_config(ProptestConfig { cases: 600, ..ProptestConfig::default() })]

    #[test]
    fn distances_match_the_definition(layer in cells(), over in cells(), min in 0..6i64) {
        let found = check_extension(&region_of(&layer)?, &region_of(&over)?, min)?;
        prop_assert!(!found.truncated);
        prop_assert_eq!(distances(&found), defined_distances(&layer, &over, min).places);
    }

    /// Where `layer` covers all of `over`, extending past it is the same as enclosing it.
    #[test]
    fn extension_past_a_covered_shape_is_enclosure(layer in cells(), over in cells(), min in 0..6i64) {
        let covered = region_of(&layer.intersection(&over).copied().collect())?;
        let layer = region_of(&layer)?;
        let found = check_extension(&layer, &covered, min)?;
        let enclosed = check_enclosure(&covered, &layer, min)?;
        prop_assert_eq!(found.places.is_empty(), enclosed.places.is_empty());
        prop_assert_eq!(smallest(&found), smallest(&enclosed));
        prop_assert!(marked(&found).is_empty(), "there is no other layer beside the shared area");
    }

    /// The boundaries are followed row by row, but `over` of any shape gives the same islands when the plane is
    /// turned or mirrored.
    #[test]
    fn incomplete_crossings_do_not_depend_on_the_orientation(layer in cells(), over in noise(0..SIDE)) {
        let found = check_extension(&region_of(&layer)?, &region_of(&over)?, 0)?;
        for direction in FLIPS {
            let turn = |cells: &Cells| cells.iter().map(|&(x, y)| flip((y, x), direction)).collect::<Cells>();
            let turned = check_extension(&region_of(&turn(&layer))?, &region_of(&turn(&over))?, 0)?;
            let mut expected: Vec<_> = marked(&found).iter().map(turn).collect();
            expected.sort();
            prop_assert_eq!(marked(&turned), expected);
        }
    }

    /// On a rectangle, count how often an island meets the rim instead of its corners.
    #[test]
    fn incomplete_crossings_match_the_rim(layer in noise(-1..SIDE), width in 2..SIDE, height in 2..SIDE) {
        let over = block(rect(0, 0, width, height));
        let found = check_extension(&region_of(&layer)?, &region(&[rect(0, 0, width, height)])?, 0)?;
        // The cells along the rim in order, with the corner cells once for each side.
        let bottom = (0..width).map(|x| (x, 0));
        let right = (0..height).map(|y| (width - 1, y));
        let top = (0..width).rev().map(|x| (x, height - 1));
        let left = (0..height).rev().map(|y| (0, y));
        let rim: Vec<Cell> = bottom.chain(right).chain(top).chain(left).collect();
        let corners = [(0, 0), (width - 1, 0), (width - 1, height - 1), (0, height - 1)];
        let mut expected: Vec<Cells> = components(&layer.intersection(&over).copied().collect())
            .into_iter()
            .filter(|island| {
                let on: Vec<bool> = rim.iter().map(|cell| island.contains(cell)).collect();
                let runs = (0..on.len()).filter(|&i| on[i] && !on[(i + on.len() - 1) % on.len()]).count();
                let covered = corners.iter().filter(|&corner| island.contains(corner)).count();
                2 * runs + covered < 4 || has_stub(island, &over)
            })
            .collect();
        expected.sort();
        prop_assert_eq!(marked(&found), expected);
    }
}
