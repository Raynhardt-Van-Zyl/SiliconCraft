use proptest::prelude::*;
use proptest::test_runner::TestCaseResult;

use super::*;
use crate::Place;
use crate::test_cells::*;

const LO: Coord = Coord::MIN;
const HI: Coord = Coord::MAX;

fn expect_width(solid: &Region, min: Coord, places: &[Place]) -> Result<()> {
    expect([solid], places, |[solid]| check_width(solid, min))
}

fn expect_spacing(solid: &Region, min: Coord, places: &[Place]) -> Result<()> {
    expect([solid], places, |[solid]| check_spacing(solid, None, min))
}

fn expect_between(a: &Region, b: &Region, min: Coord, places: &[Place]) -> Result<()> {
    expect([a, b], places, |[a, b]| check_spacing(a, Some(b), min))?;
    expect([b, a], places, |[a, b]| check_spacing(a, Some(b), min))
}

fn expect_enclosure(inner: &Region, outer: &Region, min: Coord, places: &[Place]) -> Result<()> {
    expect([inner, outer], places, |[inner, outer]| check_enclosure(inner, outer, min))
}

#[test]
fn a_shape_as_wide_as_the_limit_passes() -> Result<()> {
    let bar = region(&[rect(0, 0, 30, 5)])?;
    expect_width(&bar, 5, &[])?;
    expect_width(&bar, 6, &[gap(0, 5, &[rect(0, 0, 30, 5)])])?;
    // An L is as wide as its arms. Its outer corner is not a neck.
    let ell = region(&[rect(0, 0, 20, 5), rect(0, 5, 5, 20)])?;
    expect_width(&ell, 5, &[])?;
    // Each arm is marked up to the other one, so the two strips only meet at a point.
    expect_width(&ell, 6, &[gap(0, 5, &[rect(5, 0, 20, 5)]), gap(5, 0, &[rect(0, 5, 5, 20)])])?;
    let dot = region(&[rect(0, 0, 1, 1)])?;
    expect_width(&dot, 1, &[])?;
    expect_width(&dot, 2, &[gap(0, 1, &[rect(0, 0, 1, 1)])])
}

#[test]
fn width_covers_necks_between_concave_corners() -> Result<()> {
    let overlapping = region(&[rect(0, 0, 10, 10), rect(7, 6, 17, 16)])?;
    expect_width(&overlapping, 5, &[])?;
    expect_width(&overlapping, 6, &[gap(3, 4, &[rect(7, 6, 10, 10)])])?;
    // Every row is 10 wide, but the neck between the two halves is only 7.
    let shifted = region(&[rect(0, 0, 10, 20), rect(3, 20, 13, 40)])?;
    expect_width(&shifted, 7, &[])?;
    expect_width(&shifted, 8, &[gap(7, 0, &[rect(3, 19, 10, 21)])])?;
    expect_width(&shifted, 10, &[gap(7, 0, &[rect(3, 19, 10, 21)])])
}

#[test]
fn a_contact_at_a_point_has_no_width_and_no_space() -> Result<()> {
    let touching = region(&[rect(0, 0, 4, 4), rect(4, 4, 8, 8)])?;
    let contact = [gap(0, 0, &[rect(3, 3, 5, 5)])];
    for min in [1, 2] {
        expect_width(&touching, min, &contact)?;
        expect_spacing(&touching, min, &contact)?;
    }
    expect_spacing(&touching, 0, &[])?;
    assert_eq!(touching.islands().len(), 2);
    Ok(())
}

#[test]
fn spacing_covers_islands_notches_slots_and_holes() -> Result<()> {
    // Corner to corner the distance is 5.
    let diagonal = region(&[rect(0, 0, 10, 10), rect(13, 14, 20, 20)])?;
    expect_spacing(&diagonal, 5, &[])?;
    expect_spacing(&diagonal, 6, &[gap(3, 4, &[rect(10, 10, 13, 14)])])?;
    // Straight above each other without sharing a column: a gap with no width.
    let stacked = region(&[rect(0, 0, 10, 10), rect(10, 15, 20, 25)])?;
    expect_spacing(&stacked, 5, &[])?;
    expect_spacing(&stacked, 6, &[gap(0, 5, &[rect(9, 10, 11, 15)])])?;
    let hole = minus(&[rect(0, 0, 20, 20)], &[rect(8, 8, 12, 12)])?;
    expect_spacing(&hole, 4, &[])?;
    expect_spacing(&hole, 5, &[gap(0, 4, &[rect(8, 8, 12, 12)])])?;
    let notch = minus(&[rect(0, 0, 20, 20)], &[rect(8, 5, 11, 20)])?;
    expect_spacing(&notch, 3, &[])?;
    expect_spacing(&notch, 4, &[gap(3, 0, &[rect(8, 5, 11, 20)])])?;
    let close = region(&[rect(0, 0, 5, 5), rect(6, 0, 9, 5)])?;
    expect_spacing(&close, 0, &[])?;
    expect_spacing(&close, 1, &[])?;
    expect_spacing(&close, 2, &[gap(1, 0, &[rect(5, 0, 6, 5)])])
}

#[test]
fn a_shape_between_two_corners_hides_the_longer_distance() -> Result<()> {
    let ends = [rect(0, 0, 10, 10), rect(16, 16, 26, 26)];
    let corner = |extra: Rect| -> Result<Vec<Place>> { Ok(check_spacing(&region(&[ends[0], ends[1], extra])?, None, 10)?.places) };
    assert_eq!(corner(rect(100, 0, 101, 1))?, [gap(6, 6, &[rect(10, 10, 16, 16)])]);
    // Inside the box, across it without a corner in it, and touching its corner from outside.
    let boxed = gap(6, 6, &[rect(10, 10, 16, 16)]);
    for between in [rect(12, 12, 14, 14), rect(9, 12, 30, 14), rect(16, 9, 26, 10)] {
        let places = corner(between)?;
        assert!(!places.is_empty() && !places.contains(&boxed), "{between:?}: {places:?}");
        assert!(places.iter().any(|place| place.markers.iter().all(|marker| touch(marker, &rect(10, 10, 16, 16)))), "{between:?}: {places:?}");
    }
    // Next to the box without touching it.
    assert!(corner(rect(17, 0, 26, 9))?.contains(&boxed));
    Ok(())
}

#[test]
fn a_contact_array_has_one_place_per_gap() -> Result<()> {
    let contacts: Vec<_> = (0..4).flat_map(|i| (0..4).map(move |j| rect(10 * i, 10 * j, 10 * i + 5, 10 * j + 5))).collect();
    let array = region(&contacts)?;
    assert_eq!(check_spacing(&array, None, 5)?, Findings::default());
    // The contacts are 7.07 nm apart diagonally. The nearer ones stand between those.
    for min in [6, 8] {
        let places = check_spacing(&array, None, min)?.places;
        assert_eq!(places.len(), 24);
        assert!(
            places
                .iter()
                .all(|place| place.markers.len() == 1 && matches!(place.fault, Fault::Distance { dx: 5, dy: 0 } | Fault::Distance { dx: 0, dy: 5 }))
        );
    }
    Ok(())
}

#[test]
fn two_layers_may_touch_only_at_limit_zero_and_never_overlap() -> Result<()> {
    let a = region(&[rect(0, 0, 10, 5)])?;
    let beside = region(&[rect(10, 0, 20, 5)])?;
    expect_between(&a, &beside, 0, &[])?;
    expect_between(&a, &beside, 1, &[gap(0, 0, &[rect(9, 0, 11, 5)])])?;
    let shared = region(&[rect(9, 0, 20, 5)])?;
    for min in [0, 1, 3] {
        expect_between(&a, &shared, min, &[fault(Fault::Overlap, &[rect(9, 0, 10, 5)])])?;
    }
    let corner = region(&[rect(10, 5, 20, 9)])?;
    expect_between(&a, &corner, 0, &[])?;
    expect_between(&a, &corner, 1, &[gap(0, 0, &[rect(9, 4, 11, 6)])])?;
    let apart = region(&[rect(13, 9, 20, 12)])?;
    expect_between(&a, &apart, 5, &[])?;
    expect_between(&a, &apart, 6, &[gap(3, 4, &[rect(10, 5, 13, 9)])])?;
    let above = region(&[rect(-3, 7, 4, 9)])?;
    expect_between(&a, &above, 2, &[])?;
    expect_between(&a, &above, 3, &[gap(0, 2, &[rect(0, 5, 4, 7)])])?;
    // Distances within one of the layers don't count.
    let pair = region(&[rect(0, 0, 10, 5), rect(11, 0, 20, 5)])?;
    expect_between(&pair, &region(&[rect(50, 0, 60, 5)])?, 5, &[])?;
    // Two layers that are equal overlap everywhere.
    expect_between(&pair, &pair, 0, &[fault(Fault::Overlap, &[rect(0, 0, 10, 5)]), fault(Fault::Overlap, &[rect(11, 0, 20, 5)])])
}

#[test]
fn enclosure_holds_on_every_side_and_at_corners() -> Result<()> {
    let inner = region(&[rect(5, 5, 10, 10)])?;
    let outer = region(&[rect(0, 0, 15, 20)])?;
    expect_enclosure(&inner, &outer, 5, &[])?;
    let sides = [gap(0, 5, &[rect(5, 0, 10, 5)]), gap(5, 0, &[rect(0, 5, 5, 10)]), gap(5, 0, &[rect(10, 5, 15, 10)])];
    expect_enclosure(&inner, &outer, 6, &sides)?;
    // Edges that coincide have no margin.
    expect_enclosure(&inner, &inner, 0, &[])?;
    let edges = [rect(5, 4, 10, 6), rect(4, 5, 6, 10), rect(9, 5, 11, 10), rect(5, 9, 10, 11)];
    expect_enclosure(&inner, &inner, 1, &[gap(0, 0, &edges)])?;
    // A concave corner of the outer layer, 3 by 4 away.
    let ell = minus(&[rect(0, 0, 30, 40)], &[rect(23, 24, 30, 40)])?;
    let inner = region(&[rect(10, 10, 20, 20)])?;
    expect_enclosure(&inner, &ell, 5, &[])?;
    expect_enclosure(&inner, &ell, 6, &[gap(3, 4, &[rect(20, 20, 23, 24)])])
}

#[test]
fn inner_area_without_outer_is_a_fault_at_every_limit() -> Result<()> {
    let outer = minus(&[rect(0, 0, 40, 40)], &[rect(10, 10, 30, 30)])?;
    let outside = |inner: Rect, at: Rect| expect_enclosure(&region(&[inner])?, &outer, 0, &[fault(Fault::Outside, &[at])]);
    outside(rect(50, 0, 60, 10), rect(50, 0, 60, 10))?;
    outside(rect(15, 15, 20, 20), rect(15, 15, 20, 20))?;
    outside(rect(35, 5, 45, 8), rect(40, 5, 45, 8))?;
    let inner = region(&[rect(1, 1, 2, 2)])?;
    expect_enclosure(&inner, &Region::default(), 3, &[fault(Fault::Outside, &[rect(1, 1, 2, 2)])])?;
    expect_enclosure(&Region::default(), &outer, 3, &[])?;
    // Where the inner shape sticks out there is no margin to measure. Its other sides still count.
    let crossing = region(&[rect(2, 34, 45, 39)])?;
    let places = [fault(Fault::Outside, &[rect(40, 34, 45, 39)]), gap(0, 1, &[rect(2, 39, 40, 40)])];
    expect_enclosure(&crossing, &outer, 2, &places)
}

#[test]
fn an_uncovered_inner_shape_still_ends_the_margin_of_another() -> Result<()> {
    // The second inner shape starts where the outer layer ends, 2 nm from the first.
    let inner = region(&[rect(0, 0, 4, 4), rect(6, 0, 9, 4)])?;
    let outer = region(&[rect(-9, -9, 6, 13)])?;
    expect_enclosure(&inner, &outer, 2, &[fault(Fault::Outside, &[rect(6, 0, 9, 4)])])?;
    expect_enclosure(&inner, &outer, 3, &[gap(2, 0, &[rect(4, 0, 6, 4)]), fault(Fault::Outside, &[rect(6, 0, 9, 4)])])
}

#[test]
fn an_inner_corner_outside_the_outer_layer_has_no_corner_distance() -> Result<()> {
    // The corner (5, 0) belongs to uncovered inner area below the outer layer, near a notch at (6, 1).
    let inner = region(&[rect(2, -3, 5, 0)])?;
    let outer = minus(&[rect(0, 0, 20, 20)], &[rect(6, 1, 9, 20)])?;
    expect_enclosure(&inner, &outer, 4, &[fault(Fault::Outside, &[rect(2, -3, 5, 0)])])
}

#[test]
fn the_edges_of_the_coordinate_range_are_real_edges() -> Result<()> {
    let everything = region(&[rect(LO, LO, HI, HI)])?;
    assert_eq!(check_width(&everything, HI)?, Findings::default());
    assert_eq!(check_spacing(&everything, None, HI)?, Findings::default());
    assert_eq!(check_enclosure(&everything, &everything, 0)?, Findings::default());
    let edges = [rect(LO, LO, HI, LO + 1), rect(LO, LO, LO + 1, HI), rect(HI - 1, LO, HI, HI), rect(LO, HI - 1, HI, HI)];
    assert_eq!(check_enclosure(&everything, &everything, 1)?.places, [gap(0, 0, &edges)]);

    let corners = region(&[rect(LO, LO, LO + 5, LO + 5), rect(HI - 5, HI - 5, HI, HI)])?;
    assert_eq!(check_spacing(&corners, None, HI)?, Findings::default());
    assert_eq!(check_width(&corners, 6)?.places.len(), 2);
    let half = region(&[rect(LO, 0, -1, 1), rect(HI - 1, 0, HI, 1)])?;
    assert_eq!(check_spacing(&half, None, HI)?, Findings::default());
    let near = region(&[rect(0, 0, 1, 1), rect(HI - 1, 0, HI, 1)])?;
    assert_eq!(check_spacing(&near, None, HI - 1)?.places, [gap(HI - 2, 0, &[rect(1, 0, HI - 1, 1)])]);
    let diagonal = region(&[rect(-1, -1, 0, 0), rect(HI - 2, HI - 2, HI, HI)])?;
    assert_eq!(check_spacing(&diagonal, None, HI)?, Findings::default(), "2^63 times the square root of 2 is longer");
    Ok(())
}

/// Looking for a shape that could end the distance is work too, even if there is none.
#[test]
fn corners_without_a_counterpart_nearby_count_as_work() {
    let (alone, far) = ([rect(0, 0, 1, 1)], [rect(100, 100, 101, 101)]);
    let mut search = Search::new("test", 9);
    let solids = Solids::new(&[(&alone, false), (&far, true)]);
    assert!(find_corners(&alone, solids, &Mirror::ALL, false, 5, &mut search, |_, _, _, _| Ok(true)).is_ok());
    assert_eq!(search.steps(), 4, "one node for each of the four corners");
}

#[test]
fn senseless_limits_are_refused() -> Result<()> {
    let square = region(&[rect(0, 0, 4, 4)])?;
    for min in [0, -1, LO] {
        assert!(matches!(check_width(&square, min), Err(Refusal::Invalid { what: "drc::check_width", .. })));
    }
    for min in [-1, LO] {
        assert!(matches!(check_spacing(&square, None, min), Err(Refusal::Invalid { what: "drc::check_spacing", .. })));
        assert!(matches!(check_spacing(&square, Some(&square), min), Err(Refusal::Invalid { what: "drc::check_spacing", .. })));
        assert!(matches!(check_enclosure(&square, &square, min), Err(Refusal::Invalid { what: "drc::check_enclosure", .. })));
    }
    Ok(())
}

/// The findings by their definition: strips and boxes tried cell by cell. `meets` says which two cells are 0 nm
/// apart across an edge.
fn defined(
    min: Coord,
    from: impl Fn(Cell) -> bool,
    to: impl Fn(Cell) -> bool,
    open: impl Fn(Cell) -> bool,
    meets: impl Fn(Cell, Cell) -> bool,
) -> Vec<(Fault, Rect)> {
    let mut found = strips(false, |at, x, y| {
        let before = at(x - 1, y);
        if !from(before) {
            return None;
        }
        if min > 0 && !open(at(x, y)) {
            return meets(before, at(x, y)).then_some(0);
        }
        let length = (0..min).find(|&length| !open(at(x + length, y)))?;
        to(at(x + length, y)).then_some(length)
    });
    let starts = |[own, right, above, opposite]: [Cell; 4]| {
        if !from(own) || !open(right) || !open(above) || !(open(opposite) || to(opposite)) { None } else { Some(to(opposite)) }
    };
    found.extend(boxes(min, starts, &open, &to));
    found
}

fn defined_width(solid: &Cells, min: Coord) -> Findings {
    let outside = |cell: Cell| !solid.contains(&cell);
    grouped(defined(min, outside, outside, |cell| solid.contains(&cell), |_, _| false))
}

fn defined_spacing(solid: &Cells, min: Coord) -> Findings {
    let inside = |cell: Cell| solid.contains(&cell);
    grouped(defined(min, inside, inside, |cell| !solid.contains(&cell), |_, _| false))
}

fn defined_between(a: &Cells, b: &Cells, min: Coord) -> Findings {
    let (in_a, in_b) = (|cell: Cell| a.contains(&cell), |cell: Cell| b.contains(&cell));
    let meets = |one: Cell, other: Cell| in_a(one) && !in_b(one) && in_b(other) && !in_a(other);
    let mut found = defined(min, in_a, in_b, |cell| !in_a(cell) && !in_b(cell), meets);
    found.extend(a.intersection(b).map(|&(x, y)| (Fault::Overlap, rect(x, y, x + 1, y + 1))));
    grouped(found)
}

fn defined_enclosure(inner: &Cells, outer: &Cells, min: Coord) -> Findings {
    let (inside, covered) = (|cell: Cell| inner.contains(&cell), |cell: Cell| outer.contains(&cell));
    let from = |cell: Cell| inside(cell) && covered(cell);
    let mut found = defined(min, from, |cell| !covered(cell), |cell| covered(cell) && !inside(cell), |_, other| !covered(other) && !inside(other));
    found.extend(inner.difference(outer).map(|&(x, y)| (Fault::Outside, rect(x, y, x + 1, y + 1))));
    grouped(found)
}

/// Compare findings with the model. Area faults are compared as cells, because the model marks single cells.
fn agree(found: &Findings, model: &Findings) -> TestCaseResult {
    prop_assert!(!found.truncated);
    prop_assert_eq!(found.places.len(), model.places.len());
    for place in &found.places {
        if let Fault::Distance { .. } = place.fault {
            prop_assert!(model.places.contains(place), "{:?} is not in {:?}", place, model.places);
        } else {
            let covered = |place: &Place| place.markers.iter().copied().flat_map(block).collect::<Cells>();
            let area: Coord = place.markers.iter().map(|marker| (marker.max.x - marker.min.x) * (marker.max.y - marker.min.y)).sum();
            prop_assert_eq!(area, covered(place).len() as Coord, "area markers are disjoint");
            prop_assert!(model.places.iter().any(|other| other.fault == place.fault && covered(other) == covered(place)));
        }
    }
    prop_assert!(found.places.is_sorted_by_key(|place| crate::places::order(&place.markers[0])));
    Ok(())
}

/// Cells that fit mostly inside others: the others grown by one cell, or the others alone.
fn pairs() -> impl Strategy<Value = (Cells, Cells)> {
    (cells(), cells(), 0..4u8).prop_map(|(inner, outer, how)| {
        let grown = |cells: &Cells| cells.iter().flat_map(|&(x, y)| block(rect(x - 1, y - 1, x + 2, y + 2))).collect::<Cells>();
        match how {
            0 => (inner, outer),
            1 => (inner.intersection(&outer).copied().collect(), outer),
            2 => (inner.clone(), grown(&grown(&inner)).difference(&outer).copied().collect()),
            _ => (inner.clone(), grown(&grown(&inner))),
        }
    })
}

proptest! {
    #![proptest_config(ProptestConfig { cases: 600, ..ProptestConfig::default() })]

    #[test]
    fn one_layer_matches_the_definition(solid in cells(), min in 0..7i64) {
        let shapes = region_of(&solid)?;
        agree(&check_spacing(&shapes, None, min)?, &defined_spacing(&solid, min))?;
        agree(&check_width(&shapes, min + 1)?, &defined_width(&solid, min + 1))?;
    }

    #[test]
    fn two_layers_match_the_definition(a in cells(), b in cells(), apart in any::<bool>(), min in 0..7i64) {
        let b = if apart { b.difference(&a).copied().collect() } else { b };
        agree(&check_spacing(&region_of(&a)?, Some(&region_of(&b)?), min)?, &defined_between(&a, &b, min))?;
    }

    #[test]
    fn enclosure_matches_the_definition((inner, outer) in pairs(), min in 0..7i64) {
        agree(&check_enclosure(&region_of(&inner)?, &region_of(&outer)?, min)?, &defined_enclosure(&inner, &outer, min))?;
    }

    /// The distance between cells knows nothing about edges and corners.
    #[test]
    fn two_layers_pass_exactly_when_no_two_cells_are_too_close(a in cells(), b in cells(), apart in any::<bool>(), min in 0..7i64) {
        let b: Cells = if apart { b.difference(&a).copied().collect() } else { b };
        let found = check_spacing(&region_of(&a)?, Some(&region_of(&b)?), min)?;
        let nearest = closest(&a, &b).filter(|&squared| squared < min * min);
        prop_assert_eq!(found.places.iter().any(|place| place.fault == Fault::Overlap), !a.is_disjoint(&b));
        if a.is_disjoint(&b) {
            prop_assert_eq!(smallest(&found), nearest);
        }
    }

    #[test]
    fn enclosure_passes_exactly_when_no_uncovered_cell_is_too_close((inner, outer) in pairs(), min in 0..7i64) {
        let found = check_enclosure(&region_of(&inner)?, &region_of(&outer)?, min)?;
        let around: Cells = block(rect(-10, -10, SIDE + 10, SIDE + 10)).difference(&outer).copied().collect();
        let nearest = closest(&inner, &around).filter(|&squared| squared < min * min);
        prop_assert_eq!(found.places.iter().any(|place| place.fault == Fault::Outside), !inner.is_subset(&outer));
        if inner.is_subset(&outer) {
            prop_assert_eq!(smallest(&found), nearest);
        }
    }

    #[test]
    fn close_islands_have_a_marker_between_them(solid in cells(), min in 0..7i64) {
        let found = check_spacing(&region_of(&solid)?, None, min)?;
        let markers: Vec<_> = found.places.iter().flat_map(|place| &place.markers).collect();
        let islands = components(&solid);
        for (index, island) in islands.iter().enumerate() {
            for other in &islands[index + 1..] {
                let closest = island.iter().flat_map(|&a| other.iter().map(move |&b| (distance(a, b), a, b))).min();
                if let Some((squared, a, b)) = closest && squared < min * min {
                    prop_assert!(markers.iter().any(|marker| touch(marker, &between(a, b))));
                }
            }
        }
    }

    #[test]
    fn width_is_the_spacing_of_everything_else(solid in cells(), min in 1..7i64) {
        let around = block(rect(-9, -9, SIDE + 9, SIDE + 9)).difference(&solid).copied().collect();
        prop_assert_eq!(check_width(&region_of(&solid)?, min)?, check_spacing(&region_of(&around)?, None, min)?);
    }
}
