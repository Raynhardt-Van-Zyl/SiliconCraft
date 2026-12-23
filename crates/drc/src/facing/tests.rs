use proptest::prelude::*;
use proptest::test_runner::TestCaseResult;

use super::*;
use crate::Place;
use crate::scan::scan_sides;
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

fn expect_where_met(inner: &[Rect], outer: &[Rect], min: Coord, places: &[Place]) -> Result<()> {
    expect([&region(inner)?, &region(outer)?], places, |[inner, outer]| check_enclosure_where_met(inner, outer, min))
}

fn expect_crossing(a: &Region, b: &Region, min: Coord, places: &[Place]) -> Result<()> {
    expect([a, b], places, |[a, b]| check_crossing_spacing(a, b, min))?;
    expect([b, a], places, |[a, b]| check_crossing_spacing(a, b, min))
}

/// Two layers that pass a limit as long as their distance and fail the next one, at this place only.
fn expect_apart(a: &Region, b: &Region, place: Place) -> Result<()> {
    let Fault::Distance { dx, dy } = place.fault else { panic!("{place:?} is not a distance") };
    let distance = (0..).find(|limit| limit * limit >= dx * dx + dy * dy).unwrap();
    expect_crossing(a, b, distance, &[])?;
    expect_crossing(a, b, distance + 1, &[place])
}

/// Two layers in which nothing faces, so that no limit is broken.
fn expect_no_distance(a: &Region, b: &Region) -> Result<()> {
    expect_crossing(a, b, 1000, &[])?;
    assert_eq!(check_crossing_spacing(a, b, HI)?, Findings::default());
    Ok(())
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

const ACTIVE: Rect = Rect { min: Point { x: 0, y: 0 }, max: Point { x: 100, y: 60 } };
/// A gate over [`ACTIVE`].
const GATE: Rect = Rect { min: Point { x: 40, y: -20 }, max: Point { x: 50, y: 75 } };

#[test]
fn a_gate_may_cross_active_and_bend_on_it_but_not_close_beside_it() -> Result<()> {
    let active = region(&[ACTIVE])?;
    expect_no_distance(&active, &region(&[GATE])?)?;
    let bent = |arm: Rect| region(&[GATE, arm]);
    expect_apart(&active, &bent(rect(50, 65, 90, 75))?, gap(0, 5, &[rect(50, 60, 90, 65)]))?;
    // Flush with active, and then across its edge.
    expect_apart(&active, &bent(rect(50, 60, 90, 70))?, gap(0, 0, &[rect(50, 59, 90, 61)]))?;
    expect_no_distance(&active, &bent(rect(50, 50, 90, 70))?)?;
    // A bend on active whose arm leaves it on the right.
    expect_no_distance(&active, &region(&[rect(40, -20, 50, 30), rect(40, 20, 120, 30)])?)
}

#[test]
fn a_gate_that_comes_back_beside_active_is_measured_like_any_other() -> Result<()> {
    let active = region(&[ACTIVE])?;
    let hook = region(&[rect(90, -20, 100, 80), rect(90, 70, 130, 80), rect(120, 30, 130, 80)])?;
    expect_apart(&active, &hook, gap(20, 0, &[rect(100, 30, 120, 60)]))?;
    // The hook's corner is level with the corner of active, which the gate covers.
    let level = region(&[rect(0, 30, 10, 60), rect(0, 50, 50, 60), rect(40, 40, 50, 50)])?;
    expect_apart(&region(&[rect(0, 0, 10, 40)])?, &level, gap(30, 0, &[rect(10, 39, 40, 41)]))?;
    // The base of a U above active, and its second leg beside another one.
    let around = region(&[rect(20, -20, 30, 75), rect(60, -20, 70, 75), rect(20, 75, 70, 85)])?;
    expect_apart(&active, &around, gap(0, 15, &[rect(30, 60, 60, 75)]))?;
    let beside = region(&[rect(100, -50, 140, 150), rect(100, 150, 380, 190), rect(340, -50, 380, 150)])?;
    expect_apart(&region(&[rect(0, 0, 300, 100)])?, &beside, gap(40, 0, &[rect(300, 0, 340, 100)]))?;
    // A U that turns back on active is no matter of distance, but it doesn't cross active.
    let turned = region(&[rect(20, -20, 30, 50), rect(60, -20, 70, 50), rect(20, 40, 70, 50)])?;
    expect_no_distance(&active, &turned)?;
    assert!(matches!(crate::check_extension(&turned, &active, 0)?.places[..], [Place { fault: Fault::Ends, .. }]));
    Ok(())
}

#[test]
fn steps_and_notches_beside_a_crossing_count() -> Result<()> {
    let gate = region(&[GATE])?;
    expect_apart(&region(&[ACTIVE, rect(0, 60, 30, 100)])?, &gate, gap(10, 0, &[rect(30, 60, 40, 75)]))?;
    let wider = region(&[ACTIVE, rect(100, 0, 200, 100)])?;
    expect_apart(&wider, &region(&[rect(60, -20, 80, 120)])?, gap(20, 0, &[rect(80, 60, 100, 100)]))?;
    let notched = minus(&[ACTIVE], &[rect(30, 40, 70, 60)])?;
    expect_apart(&notched, &region(&[rect(-20, 50, 120, 55)])?, gap(0, 10, &[rect(30, 40, 70, 50)]))?;
    // A notch in the gate right above active.
    let gate = minus(&[rect(40, -20, 60, 75)], &[rect(50, 60, 60, 65)])?;
    expect_apart(&region(&[ACTIVE])?, &gate, gap(0, 5, &[rect(50, 60, 60, 65)]))
}

#[test]
fn corners_face_each_other_even_if_the_other_layer_covers_them() -> Result<()> {
    let active = region(&[ACTIVE])?;
    expect_apart(&active, &region(&[rect(-30, -40, -3, -4)])?, gap(3, 4, &[rect(-3, -4, 0, 0)]))?;
    let near = rect(103, 64, 120, 90);
    for gates in [&[near][..], &[near, rect(95, -20, 101, 62)]] {
        expect_apart(&active, &region(gates)?, gap(3, 4, &[rect(100, 60, 103, 64)]))?;
    }
    expect_apart(&active, &region(&[rect(100, 0, 120, 60)])?, gap(0, 0, &[rect(99, 0, 101, 60)]))?;
    expect_apart(&active, &region(&[rect(100, 60, 110, 80)])?, gap(0, 0, &[rect(99, 59, 101, 61)]))
}

/// From the end of one layer to the start of the other, the first can start and the second end again. The span only
/// begins where the second one gets another shape, far from the end where it starts.
#[test]
fn a_distance_can_begin_where_only_its_far_end_changes() -> Result<()> {
    let a = region(&[rect(0, 0, 1, 2), rect(2, 0, 6, 2)])?;
    let b = region(&[rect(0, 0, 3, 2), rect(4, 1, 6, 2)])?;
    expect_apart(&a, &b, gap(3, 0, &[rect(1, 1, 4, 2)]))
}

/// A third corner between two others is nearer to one of them. The result is the same whichever layer it is on
/// and whichever layer comes first, because `expect_crossing` exchanges the two.
#[test]
fn only_a_nearer_corner_replaces_a_pair_of_corners() -> Result<()> {
    let one = region(&[rect(0, 0, 10, 10)])?;
    let far = rect(20, 20, 30, 30);
    let expect_nearest = |others: &[Rect], places: &[Place]| expect_crossing(&one, &region(others)?, 15, places);
    let between = rect(10, 10, 20, 20);
    expect_nearest(&[far], &[gap(10, 10, &[between])])?;
    expect_nearest(&[far, rect(15, 16, 17, 18)], &[gap(5, 6, &[rect(10, 10, 15, 16)])])?;
    // This one lies in the box too, but no corner of it points back.
    expect_nearest(&[far, rect(14, -9, 16, 15)], &[gap(4, 0, &[rect(10, 0, 14, 10), between])])
}

#[test]
fn a_contact_is_measured_to_the_next_gate_and_not_to_its_own() -> Result<()> {
    let contact = region(&[rect(5, 5, 55, 55)])?;
    let own = rect(0, 0, 60, 60);
    expect_no_distance(&contact, &region(&[own])?)?;
    let next = gap(15, 0, &[rect(55, 5, 70, 55)]);
    expect_apart(&contact, &region(&[own, rect(70, 0, 130, 60)])?, next.clone())?;
    // Nets play no part: the other arm of the same gate counts as well, and so does the far side of a hole.
    let arms = region(&[rect(0, 0, 60, 100), rect(70, 0, 130, 100), rect(0, 100, 130, 160)])?;
    expect_apart(&contact, &arms, next)?;
    let frame = minus(&[own], &[rect(20, 20, 40, 40)])?;
    expect_apart(&region(&[rect(5, 20, 15, 30)])?, &frame, gap(25, 0, &[rect(15, 20, 40, 30)]))?;
    // Half on a gate is no matter of distance. The enclosure sees it, whichever meaning the rule has.
    let half = rect(50, 5, 100, 55);
    expect_no_distance(&region(&[half])?, &region(&[own])?)?;
    let outside = [fault(Fault::Outside, &[rect(60, 5, 100, 55)])];
    expect_where_met(&[half], &[own], 0, &outside)?;
    expect_enclosure(&region(&[half])?, &region(&[own])?, 0, &outside)
}

#[test]
fn an_inner_shape_is_judged_only_if_it_shares_area_with_the_outer_layer() -> Result<()> {
    let outer = rect(0, 0, 15, 20);
    let sides = [gap(0, 5, &[rect(5, 0, 10, 5)]), gap(5, 0, &[rect(0, 5, 5, 10)]), gap(5, 0, &[rect(10, 5, 15, 10)])];
    // Another inner shape lies apart, touches an edge or touches a corner.
    for beside in [rect(30, 5, 35, 10), rect(15, 5, 20, 10), rect(15, 20, 20, 25)] {
        expect_where_met(&[rect(5, 5, 10, 10), beside], &[outer], 5, &[])?;
        expect_where_met(&[rect(5, 5, 10, 10), beside], &[outer], 6, &sides)?;
    }
    expect_apart(&region(&[rect(15, 5, 20, 10)])?, &region(&[outer])?, gap(0, 0, &[rect(14, 5, 16, 10)]))?;
    expect_where_met(&[rect(13, 5, 18, 10)], &[outer], 0, &[fault(Fault::Outside, &[rect(15, 5, 18, 10)])])?;
    // On two outer shapes there is uncovered area in between, unless they share an edge.
    let on_two = [rect(12, 5, 20, 10)];
    expect_where_met(&on_two, &[outer, rect(17, 0, 30, 20)], 0, &[fault(Fault::Outside, &[rect(15, 5, 17, 10)])])?;
    expect_where_met(&on_two, &[outer, rect(15, 0, 30, 20)], 5, &[])?;
    // In a hole, with and without room around it.
    let frame = minus(&[rect(0, 0, 40, 40)], &[rect(10, 10, 30, 30)])?;
    for inside in [rect(15, 15, 20, 20), rect(10, 10, 30, 30)] {
        assert_eq!(check_enclosure_where_met(&region(&[inside])?, &frame, 9)?, Findings::default());
    }
    // Without any outer shape nothing meets it. The rule that forbids this position reports the shape.
    expect_where_met(&[outer], &[], 5, &[])?;
    expect_enclosure(&region(&[outer])?, &Region::default(), 5, &[fault(Fault::Outside, &[outer])])
}

#[test]
fn an_inner_shape_that_meets_the_outer_layer_is_judged_as_a_whole() -> Result<()> {
    let outer = [rect(0, 0, 15, 20)];
    // The upper part has no outer layer below it at all, but it belongs to the covered part.
    expect_where_met(&[rect(5, 12, 10, 20), rect(7, 20, 9, 25)], &outer, 0, &[fault(Fault::Outside, &[rect(7, 20, 9, 25)])])?;
    // Two shapes that touch at a point are two.
    expect_where_met(&[rect(5, 12, 10, 20), rect(10, 20, 12, 25)], &outer, 0, &[])?;
    // Shapes 1 nm wide.
    expect_where_met(&[rect(15, 5, 16, 6), rect(14, 21, 15, 22)], &outer, 5, &[])?;
    expect_where_met(&[rect(14, 5, 16, 6)], &outer, 0, &[fault(Fault::Outside, &[rect(15, 5, 16, 6)])])?;
    expect_where_met(&[rect(14, 19, 15, 20)], &outer, 0, &[])?;
    expect_where_met(&[rect(14, 19, 15, 20)], &outer, 1, &[gap(0, 0, &[rect(14, 19, 16, 20), rect(14, 19, 15, 21)])])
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

#[test]
fn crossing_and_met_layers_are_measured_over_the_full_coordinate_range() -> Result<()> {
    let everything = region(&[rect(LO, LO, HI, HI)])?;
    let ends = region(&[rect(LO, LO, LO + 5, LO + 5), rect(HI - 5, HI - 5, HI, HI)])?;
    for (a, b) in [(&everything, &ends), (&ends, &everything), (&ends, &ends)] {
        assert_eq!(check_crossing_spacing(a, b, HI)?, Findings::default());
        assert_eq!(check_enclosure_where_met(a, b, 0)?.places.is_empty(), a != &everything);
    }
    // Both ends of the range are 0 nm from the edge of the outer layer.
    assert_eq!(check_enclosure_where_met(&ends, &everything, 1)?.places.len(), 2);
    let (low, high) = (region(&[rect(LO, 0, LO + 5, 1)])?, region(&[rect(HI - 5, 0, HI, 1)])?);
    assert_eq!(check_crossing_spacing(&low, &high, HI)?, Findings::default(), "the distance is longer than any limit");
    let middle = region(&[rect(-1, 0, 0, 1)])?;
    assert_eq!(check_crossing_spacing(&middle, &high, HI - 5)?, Findings::default());
    for (a, b) in [(&middle, &high), (&high, &middle)] {
        assert_eq!(check_crossing_spacing(a, b, HI - 4)?.places, [gap(HI - 5, 0, &[rect(0, 0, HI - 5, 1)])]);
    }
    let diagonal = region(&[rect(HI - 2, HI - 2, HI, HI)])?;
    assert_eq!(check_crossing_spacing(&region(&[rect(-1, -1, 0, 0)])?, &diagonal, HI)?, Findings::default());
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
fn sides_without_a_counterpart_nearby_count_as_work() {
    let (from, to) = ([rect(0, 0, 0, 5)], [rect(100, 2, 100, 7)]);
    let mut search = Search::new("test", 9);
    assert!(scan_sides(&from, &to, false, 5, &mut search, &mut |_, strip| panic!("{strip:?}")).is_ok());
    assert_eq!(search.steps(), 4, "both ends of each side");
}

#[test]
fn looking_for_the_outer_layer_of_a_shape_counts_as_work() -> Result<()> {
    let (inner, outer) = (region(&[rect(0, 0, 1, 1)])?, region(&[rect(100, 100, 101, 101)])?);
    let steps = |check: &dyn Fn(&mut Search) -> Step| {
        let mut search = Search::new("test", 9);
        assert!(check(&mut search).is_ok());
        search.steps()
    };
    // Nothing is left to judge, so the rest of the work is that of an empty layer.
    let empty = steps(&|search| find_enclosure(&[], outer.rectangles(), 5, search));
    assert_eq!(steps(&|search| find_enclosure_where_met(&inner, &outer, 5, search)), empty + 1, "one node for the shape");
    Ok(())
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
        let refused = check_crossing_spacing(&square, &square, min);
        assert!(matches!(refused, Err(Refusal::Invalid { what: "drc::check_crossing_spacing", .. })));
        let refused = check_enclosure_where_met(&square, &square, min);
        assert!(matches!(refused, Err(Refusal::Invalid { what: "drc::check_enclosure_where_met", .. })));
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

/// Two layers of any form, or two that both change little from row to row.
fn layers() -> impl Strategy<Value = (Cells, Cells)> {
    prop_oneof![(cells(), cells()), (drifting(), drifting())]
}

/// The nearest facing sides, tried cell by cell, and the opposite outward corners that no other corner of the two
/// kinds lies between, from a comparison of all pairs.
fn defined_crossing(a: &Cells, b: &Cells, min: Coord) -> Findings {
    let (in_a, in_b) = (|cell: Cell| a.contains(&cell), |cell: Cell| b.contains(&cell));
    let mut found = strips(true, |at, x, y| {
        let ends = |x: Coord| in_a(at(x - 1, y)) && !in_a(at(x, y));
        let starts = |x: Coord| !in_b(at(x - 1, y)) && in_b(at(x, y));
        let length = (0..min).find(|&length| starts(x + length))?;
        (ends(x) && !(1..=length).any(|length| ends(x + length))).then_some(length)
    });
    for direction in FLIPS {
        let has = |layer: &Cells, x: Coord, y: Coord| layer.contains(&flip((x, y), direction));
        // The cell right of a point and above it has the same coordinates as the point.
        let corners = |layer: &Cells, own: Coord, beside: Coord| -> Vec<(Coord, Coord)> {
            let plane = (-SIDE..=SIDE).flat_map(|x| (-SIDE..=SIDE).map(move |y| (x, y)));
            plane.filter(|&(x, y)| has(layer, x + own, y + own) && !has(layer, x + beside, y + own) && !has(layer, x + own, y + beside)).collect()
        };
        let (from, to) = (corners(a, -1, 0), corners(b, 0, -1));
        for &(px, py) in &from {
            for &(qx, qy) in to.iter().filter(|&&(qx, qy)| px <= qx && py <= qy) {
                let within = |&(x, y): &(Coord, Coord)| px <= x && x <= qx && py <= y && y <= qy;
                let alone = from.iter().filter(|&point| within(point)).count() + to.iter().filter(|&point| within(point)).count() == 2;
                let (dx, dy) = (qx - px, qy - py);
                if alone && dx * dx + dy * dy < min * min {
                    found.push((Fault::Distance { dx, dy }, flipped_box((px, py), (dx, dy), direction)));
                }
            }
        }
    }
    grouped(found)
}

/// The distance between two layers that may overlap, squared, by a rule that knows nothing about sides and
/// corners. Take a cell of each layer and the smallest box of cells around both. They are joined if a flood through
/// one layer from the first cell and a flood through the other layer from the second, both inside the box, reach a
/// common cell. The distance is the smallest one of a pair that isn't joined.
fn crossing_distance(a: &Cells, b: &Cells) -> Option<Coord> {
    // One bit for each cell. The eighth column stays free, so that a step to the side never reaches the next row.
    let bit = |(x, y): Cell| 1_u64 << (8 * y + x);
    let mask = |cells: &mut dyn Iterator<Item = Cell>| cells.fold(0, |mask, cell| mask | bit(cell));
    let (in_a, in_b) = (mask(&mut a.iter().copied()), mask(&mut b.iter().copied()));
    let flood = |layer: u64, from: Cell| {
        let mut reached = bit(from);
        loop {
            let next = (reached | reached << 1 | reached >> 1 | reached << 8 | reached >> 8) & layer;
            if next == reached {
                return reached;
            }
            reached = next;
        }
    };
    let joined = |p: Cell, q: Cell| {
        let around = rect(p.0.min(q.0), p.1.min(q.1), p.0.max(q.0) + 1, p.1.max(q.1) + 1);
        let around = mask(&mut block(around).into_iter());
        flood(in_a & around, p) & flood(in_b & around, q) != 0
    };
    let mut pairs: Vec<_> = a.iter().flat_map(|&p| b.iter().map(move |&q| (distance(p, q), p, q))).collect();
    pairs.sort_unstable();
    pairs.into_iter().find(|&(_, p, q)| !joined(p, q)).map(|(distance, ..)| distance)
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
    fn crossing_layers_match_the_definition((a, b) in layers(), min in 0..8i64) {
        agree(&check_crossing_spacing(&region_of(&a)?, &region_of(&b)?, min)?, &defined_crossing(&a, &b, min))?;
    }

    /// This works in both directions: a layout passes exactly if the model has no pair that is too close.
    #[test]
    fn crossing_layers_are_as_far_apart_as_their_closest_cells_that_are_not_joined((a, b) in layers(), min in 0..8i64) {
        let found = check_crossing_spacing(&region_of(&a)?, &region_of(&b)?, min)?;
        let nearest = crossing_distance(&a, &b).filter(|&squared| squared < min * min);
        prop_assert_eq!(smallest(&found), nearest);
        prop_assert_eq!(found.places.is_empty(), nearest.is_none());
        prop_assert_eq!(&check_crossing_spacing(&region_of(&b)?, &region_of(&a)?, min)?, &found, "the order of the layers plays no part");
    }

    #[test]
    fn layers_that_share_no_area_have_one_distance_whatever_the_rule_allows(a in cells(), b in cells(), min in 0..8i64) {
        let (a, b) = (region_of(&a)?, region_of(&b.difference(&a).copied().collect())?);
        let (crossing, apart) = (check_crossing_spacing(&a, &b, min)?, check_spacing(&a, Some(&b), min)?);
        prop_assert_eq!(crossing.places.is_empty(), apart.places.is_empty());
        prop_assert_eq!(smallest(&crossing), smallest(&apart));
    }

    /// Any two shapes that share no area keep their distance, even if both cross other shapes.
    #[test]
    fn shapes_that_do_not_meet_are_apart_at_every_point(a in cells(), b in cells(), min in 0..8i64) {
        let passes = check_crossing_spacing(&region_of(&a)?, &region_of(&b)?, min)?.places.is_empty();
        let strangers = components(&a).into_iter().flat_map(|one| components(&b).into_iter().map(move |other| (one.clone(), other)));
        let nearest = strangers.filter(|(one, other)| one.is_disjoint(other)).filter_map(|(one, other)| closest(&one, &other)).min();
        prop_assert!(!passes || nearest.is_none_or(|squared| squared >= min * min));
    }

    #[test]
    fn enclosure_where_met_is_the_enclosure_of_the_shapes_that_meet((inner, outer) in pairs(), min in 0..7i64) {
        let met: Cells = components(&inner).into_iter().filter(|shape| !shape.is_disjoint(&outer)).flatten().collect();
        let outer = region_of(&outer)?;
        prop_assert_eq!(check_enclosure_where_met(&region_of(&inner)?, &outer, min)?, check_enclosure(&region_of(&met)?, &outer, min)?);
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
