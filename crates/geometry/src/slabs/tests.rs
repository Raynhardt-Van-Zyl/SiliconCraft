use proptest::prelude::*;
use proptest::test_runner::TestCaseResult;

use super::*;
use crate::polygon::edges;
use crate::test_polygons::{manhattan_polygon, p, poly, scaled, simple_45_polygon, simple_polygon};
use crate::{Refusal, Rotation, segments_intersect};

mod model;

use model::{F, common_area2, runs_through, share_an_edge};

const LO: i64 = i64::MIN;
const HI: i64 = i64::MAX;

fn rect(left: Coord, bottom: Coord, right: Coord, top: Coord) -> Rect {
    Rect { min: p(left, bottom), max: p(right, top) }
}

fn plate(left: Coord, bottom: Coord, right: Coord, top: Coord) -> Polygon {
    poly(&[(left, bottom), (right, bottom), (right, top), (left, top)])
}

/// All eight orientations at one offset.
fn placements(offset: Point) -> impl Iterator<Item = Transform> {
    (0..8).map(move |way| Transform { mirror_x: way >= 4, rotation: Rotation::from_quarter_turns(way % 4), offset })
}

/// Whether two polygons overlap and whether they connect, by their slabs under one placement and in both orders.
fn relation(a: &Polygon, b: &Polygon, to_top: &Transform) -> Result<(bool, bool)> {
    let (a, b) = (Slabs::new(a)?.placed(to_top)?, Slabs::new(b)?.placed(to_top)?);
    let any = |test: fn(&Slab, &Slab) -> bool| {
        let one = a.iter().any(|one| b.iter().any(|other| test(one, other)));
        assert_eq!(one, b.iter().any(|other| a.iter().any(|one| test(other, one))));
        one
    };
    Ok((any(Slab::overlaps), any(Slab::connects)))
}

/// The x of a side at a height, by its own reading of the two ends.
fn x_at(side: &Side, y: Coord) -> F {
    let [(x0, y0), (x1, y1)] = side.ends().map(model::wide);
    x0 + (x1 - x0) * (F::from(y) - y0) / (y1 - y0)
}

fn slab_area2(slab: &Slab) -> F {
    let width = |y| x_at(&slab.right, y) - x_at(&slab.left, y);
    (width(slab.bottom) + width(slab.top)) * (F::from(slab.top) - slab.bottom.into())
}

#[test]
fn a_triangle_is_one_slab_between_its_sides() -> Result<()> {
    let slabs = Slabs::new(&poly(&[(0, 0), (3, 10), (0, 10)]))?;
    let [slab] = slabs.upright() else { panic!("{slabs:?}") };
    assert_eq!((slab.left.ends(), slab.right.ends()), ([p(0, 0), p(0, 10)], [p(0, 0), p(3, 10)]));
    assert_eq!((slab.bounds(), slab.as_rect(), slabs.weight()), (rect(0, 0, 3, 10), None, 2));
    assert_eq!(slabs.corners(), &poly(&[(0, 0), (3, 10), (0, 10)]));

    // A plate with one corner cut off is a rectangle and a slab.
    let slabs = Slabs::new(&poly(&[(0, 0), (10, 0), (10, 6), (6, 10), (0, 10)]))?;
    assert_eq!(slabs.upright().iter().map(Slab::as_rect).collect::<Vec<_>>(), [Some(rect(0, 0, 10, 6)), None]);
    assert_eq!((slabs.upright()[1].bounds(), slabs.weight()), (rect(0, 6, 10, 10), 3));

    // The corner (3, 1) cuts the edge from (0, 0) to (1, 2) at x = 1/2. No trapezoid with whole corners can have that.
    let slabs = Slabs::new(&poly(&[(0, 0), (3, 1), (1, 2)]))?;
    assert_eq!(slabs.upright().iter().map(Slab::bounds).collect::<Vec<_>>(), [rect(0, 0, 3, 1), rect(0, 1, 3, 2)]);
    assert_eq!(slabs.upright().iter().map(Slab::diagonals).collect::<Vec<_>>(), [[[0, 4], [-1, 2]], [[1, 4], [-1, 2]]]);
    Ok(())
}

#[test]
fn slabs_need_a_simple_boundary_and_nothing_else() {
    for points in [&[][..], &[(0, 0), (2, 1), (4, 2)], &[(0, 0), (4, 4), (4, 0), (0, 4)], &[(0, 0), (4, 0), (6, 0), (4, 0), (4, 4), (0, 4)]] {
        assert!(matches!(Slabs::new(&poly(points)), Err(Refusal::Invalid { what: "geometry::Slabs::new", .. })), "{points:?}");
    }
}

/// Whether two outlines overlap and whether they connect, each worked out by hand. Every pair is also checked with the
/// model and in all placements.
#[test]
fn contact_is_area_or_an_edge_and_never_a_point() -> Result<()> {
    let triangle = [(0, 0), (10, 0), (0, 10)];
    let sliver = [(0, 0), (1_000_000, 1), (0, 1)];
    let below = |shift: i64| poly(&[(shift, 0), (1_000_000 + shift, 0), (1_000_000 + shift, 1)]);
    for (a, b, expected) in [
        // Half a square nanometre, and the corner of a rectangle on the slope.
        (poly(&triangle), plate(4, 5, 9, 9), (true, true)),
        (poly(&triangle), plate(5, 5, 9, 9), (false, false)),
        // 3/8 and 1/6 nm2.
        (poly(&[(0, 0), (3, 0), (3, 1)]), poly(&[(0, 0), (4, 1), (0, 1)]), (true, true)),
        (poly(&[(0, 0), (3, 0), (3, 1)]), plate(2, 0, 3, 1), (true, true)),
        // A part of the slope, and only its lower end.
        (poly(&triangle), poly(&[(12, -2), (12, 4), (6, 4)]), (false, true)),
        (poly(&triangle), poly(&[(10, 0), (12, -2), (14, 2)]), (false, false)),
        // Two common corners with half a square nanometre between them.
        (poly(&[(0, 0), (7, 3), (0, 3)]), poly(&[(0, 0), (7, 0), (7, 3), (5, 2)]), (false, false)),
        // A long edge in common, then 1 nm apart and 1 nm into it.
        (poly(&sliver), below(0), (false, true)),
        (poly(&sliver), below(1), (false, false)),
        (poly(&sliver), below(-1), (true, true)),
        // On top of each other: along a part, and at a point.
        (poly(&triangle), poly(&[(9, 0), (30, 0), (30, -5)]), (false, true)),
        (poly(&triangle), poly(&[(10, 0), (30, 0), (30, -5)]), (false, false)),
        (poly(&[(0, 0), (4, 5), (-4, 5)]), plate(-3, -3, 3, 0), (false, false)),
        // One inside the other, and in a notch without touching its sides.
        (poly(&[(-9, -9), (9, -8), (0, 9)]), poly(&[(0, 0), (1, 0), (1, 1)]), (true, true)),
        (poly(&[(0, 0), (9, 0), (9, 9), (5, 2), (0, 9)]), poly(&[(5, 3), (6, 7), (4, 7)]), (false, false)),
    ] {
        let area = common_area2(&a, &b).sign() == Ordering::Greater;
        assert_eq!((area, area || share_an_edge(&a, &b)), expected, "{a:?} {b:?}");
        for to_top in placements(p(7, -3)) {
            assert_eq!(relation(&a, &b, &to_top)?, expected, "{a:?} {b:?} {to_top:?}");
        }
    }
    Ok(())
}

#[test]
fn the_full_coordinate_range_is_exact() -> Result<()> {
    let half = Slabs::new(&poly(&[(LO, LO), (HI, LO), (LO, HI)]))?;
    let [slab] = half.upright() else { panic!("{half:?}") };
    let square = |x, y| Slab::from_rect(&rect(x, y, x + 1, y + 1)).unwrap();
    // The slope goes through (0, -1) and (-1, 0). One square has half of its area below it, and two touch it at a corner.
    assert!(slab.overlaps(&square(-1, -1)) && !slab.connects(&square(0, -1)) && !slab.connects(&square(-1, 0)));
    assert!(slab.contains(p(0, -1)) && !slab.contains(p(0, 0)));
    assert_eq!(
        (slab.bounds(), slab.diagonals()),
        (rect(LO, LO, HI, HI), [[2 * i128::from(LO), -1], [i128::from(LO) - i128::from(HI), u64::MAX.into()]])
    );

    // Where an axis is mirrored, i64::MIN has no counterpart without an offset of -1. Every way to place the half goes
    // through its limits exactly, and one step further is refused.
    for to_top in placements(p(0, 0)) {
        let mirrored = to_top.apply(p(1, 1))?;
        let offset = p(if mirrored.x < 0 { -1 } else { 0 }, if mirrored.y < 0 { -1 } else { 0 });
        let to_top = Transform { offset, ..to_top };
        let placed = half.placed(&to_top)?;
        assert_eq!(placed.iter().map(Slab::bounds).collect::<Vec<_>>(), [rect(LO, LO, HI, HI)], "{to_top:?}");
        assert!(placed[0].contains(to_top.apply(p(0, -1))?) && placed[0].contains(to_top.apply(p(-1, 0))?), "{to_top:?}");
        assert!(!placed[0].contains(to_top.apply(p(0, 0))?), "{to_top:?}");
        for further in [p(offset.x + 1, offset.y), p(offset.x, offset.y - 1)] {
            assert!(matches!(half.placed(&Transform { offset: further, ..to_top }), Err(Refusal::Overflow { .. })), "{to_top:?}");
        }
    }

    // The two flattest edges there are, and one that differs from them by 1 nm at its end.
    let flat = Slabs::new(&poly(&[(LO, 0), (HI, 1), (LO, 1)]))?;
    let under = |x: i64| Slabs::new(&poly(&[(LO, 0), (x, 0), (x, 1)]));
    let connects = |other: &Slabs| flat.upright()[0].connects(&other.upright()[0]);
    assert!(connects(&under(HI)?) && connects(&under(HI - 1)?));
    assert!(!flat.upright()[0].overlaps(&under(HI)?.upright()[0]) && flat.upright()[0].overlaps(&under(HI - 1)?.upright()[0]));
    Ok(())
}

/// A corner that leaves a part of a quadrant bare does not cover it.
#[test]
fn a_quadrant_is_covered_only_whole() -> Result<()> {
    let quadrants = |points: &[(i64, i64)], at: Point| -> Result<Vec<(bool, bool)>> {
        let slabs = Slabs::new(&poly(points))?;
        let ways = [(true, true), (false, true), (false, false), (true, false)];
        Ok(ways.into_iter().filter(|&(right, above)| slabs.upright().iter().any(|slab| slab.covers_beside(at, right, above))).collect())
    };
    let triangle = [(0, 0), (10, 0), (0, 10)];
    assert_eq!(quadrants(&triangle, p(0, 0))?, [(true, true)]);
    assert_eq!(quadrants(&triangle, p(5, 5))?, [(false, false)]);
    assert_eq!(quadrants(&triangle, p(5, 0))?, [(true, true), (false, true)]);
    assert_eq!(quadrants(&triangle, p(2, 2))?.len(), 4);
    assert_eq!(quadrants(&triangle, p(10, 0))?, []);
    assert_eq!(quadrants(&[(0, 0), (3, 1), (1, 3)], p(0, 0))?, []);
    Ok(())
}

#[test]
fn a_slab_says_what_a_rectangle_has_of_it() -> Result<()> {
    // Straight up to y = 240, then a bend to the right.
    let gate = Slabs::new(&poly(&[(100, -20), (200, -20), (200, 240), (260, 300), (160, 300), (100, 240)]))?;
    let parts = |top: Coord| gate.upright().iter().map(|slab| slab.part_in(&rect(0, 0, 300, top))).collect::<Vec<_>>();
    assert_eq!(parts(240), [PartIn::Rect(rect(100, 0, 200, 240)), PartIn::Nothing]);
    let crossed = parts(241);
    let PartIn::Crossed(side) = crossed[1] else { panic!("{crossed:?}") };
    assert_eq!((crossed[0], side.ends()), (PartIn::Rect(rect(100, 0, 200, 240)), [p(100, 240), p(160, 300)]));
    // Between the two slopes the rectangle is full, and beside them it is empty.
    let bend = &gate.upright()[1];
    assert_eq!(bend.part_in(&rect(140, 270, 190, 280)), PartIn::Rect(rect(140, 270, 190, 280)));
    assert_eq!(bend.part_in(&rect(0, 250, 110, 300)), PartIn::Nothing);
    assert_eq!(bend.part_in(&rect(150, 270, 150, 280)), PartIn::Nothing);
    assert!(matches!(bend.part_in(&rect(0, 250, 111, 300)), PartIn::Crossed(_)));
    Ok(())
}

/// A polygon with random corners, at any angle or not.
fn outline() -> impl Strategy<Value = Polygon> {
    let is_small = |polygon: &Polygon| polygon.points.iter().all(|at| at.x.abs().max(at.y.abs()) <= 16);
    prop_oneof![
        4 => simple_polygon(),
        2 => simple_45_polygon().prop_filter("a small one", is_small),
        1 => manhattan_polygon().prop_filter("a small one", is_small),
    ]
}

fn check_points(polygon: &Polygon, slabs: &[Slab]) -> TestCaseResult {
    const NEAR: i64 = 1_000;
    let near = scaled(polygon, NEAR, NEAR);
    let box_ = polygon.bounding_box()?;
    for at in (box_.min.x - 1..=box_.max.x + 1).flat_map(|x| (box_.min.y - 1..=box_.max.y + 1).map(move |y| p(x, y))) {
        prop_assert_eq!(slabs.iter().any(|slab| slab.contains(at)), polygon.contains(at)?, "{:?}", at);
        for (right, above) in [(true, true), (false, true), (false, false), (true, false)] {
            let into = |x: i64, y: i64| (x > 0) == right && x != 0 && (y > 0) == above && y != 0;
            // No edge leaves the point into the quadrant, and a place close by in it is inside.
            let divided = edges(&polygon.points)
                .filter(|&(a, b)| crate::arith::on_segment(at, a, b))
                .any(|(a, b)| [a, b].iter().any(|end| into(end.x - at.x, end.y - at.y)));
            let beside = p(NEAR * at.x + if right { 1 } else { -1 }, NEAR * at.y + if above { 1 } else { -1 });
            let covered = !divided && near.contains(beside)?;
            prop_assert_eq!(slabs.iter().any(|slab| slab.covers_beside(at, right, above)), covered, "{:?} {} {}", at, right, above);
        }
    }
    Ok(())
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(1_500))]

    #[test]
    fn two_polygons_share_what_clipping_them_leaves(
        a in outline(),
        b in outline(),
        shift in (-8i64..=8, -8i64..=8),
        along in prop::option::weighted(0.4, (any::<prop::sample::Index>(), -2i64..=2)),
        near_limit in any::<bool>(),
    ) {
        let b = match along {
            None => Polygon { points: b.points.iter().map(|at| p(at.x + shift.0, at.y + shift.1)).collect() },
            // The first polygon turned around the middle of one of its edges, which both then have, and moved along it.
            Some((edge, steps)) => {
                let (from, to) = edges(&a.points).filter(|(from, to)| from != to).nth(edge.index(a.points.len() - 1)).unwrap_or((a.points[0], a.points[1]));
                let of = (1..=40).rev().find(|of| (to.x - from.x) % of == 0 && (to.y - from.y) % of == 0).unwrap_or(1);
                let step = p(steps * (to.x - from.x) / of, steps * (to.y - from.y) / of);
                Polygon { points: a.points.iter().map(|at| p(from.x + to.x - at.x + step.x, from.y + to.y - at.y + step.y)).collect() }
            }
        };
        let area = common_area2(&a, &b).sign() == Ordering::Greater;
        let expected = (area, area || share_an_edge(&a, &b));
        // The largest scale at which the coordinates stay in range, moved until they are at one end of it.
        const LARGEST: i64 = HI / 250;
        let corner = if near_limit { HI / 2 } else { LO / 2 };
        for (scale, offset) in [(1, p(5, -7)), (LARGEST, p(corner, corner))] {
            let (a, b) = (scaled(&a, scale, scale), scaled(&b, scale, scale));
            for to_top in placements(offset) {
                prop_assert_eq!(relation(&a, &b, &to_top)?, expected, "{:?} at {}", to_top, scale);
            }
        }
    }

    #[test]
    fn slabs_cover_the_polygon_and_nothing_else(polygon in outline()) {
        let slabs = Slabs::new(&polygon)?;
        let area2 = F(polygon.signed_area2()?.abs(), 1);
        prop_assert!(slabs.weight() <= 4 * polygon.points.len());
        prop_assert_eq!(slabs.corners(), &polygon.normalized()?);
        for to_top in placements(p(3, 1)) {
            let (placed, polygon) = (slabs.placed(&to_top)?, polygon.transformed(&to_top)?);
            prop_assert_eq!(placed.iter().map(slab_area2).fold(F(0, 1), |sum, area| sum + area), area2);
            check_points(&polygon, &placed)?;
            for (at, slab) in placed.iter().enumerate() {
                prop_assert!(slab_area2(slab).sign() == Ordering::Greater);
                prop_assert!(placed[..at].iter().all(|other| !slab.overlaps(other)));
                // The boxes are the smallest with whole numbers around the four corners.
                let corners = [&slab.left, &slab.right].map(|side| [slab.bottom, slab.top].map(|y| (x_at(side, y), F::from(y)))).concat();
                let floor = |value: F| value.0.div_euclid(value.1);
                let around = |of: &dyn Fn(&(F, F)) -> F| {
                    let values = || corners.iter().map(of);
                    [values().map(floor).min().unwrap(), values().map(|value| -floor(F(0, 1) - value)).max().unwrap()]
                };
                let bounds = slab.bounds();
                prop_assert_eq!([bounds.min.x, bounds.max.x].map(i128::from), around(&|at| at.0));
                prop_assert_eq!([bounds.min.y, bounds.max.y], [slab.bottom, slab.top]);
                prop_assert_eq!(slab.diagonals(), [around(&|at| at.0 + at.1), around(&|at| at.0 - at.1)]);
            }
        }
    }

    /// The search trees ask these questions about boxes around what they hold.
    #[test]
    fn contact_with_a_rectangle_stays_when_it_grows(
        polygon in outline(),
        corner in (-9i64..=9, -9i64..=9),
        size in (0i64..=4, 0i64..=4),
        more in prop::array::uniform4(0i64..=3),
    ) {
        let area = rect(corner.0, corner.1, corner.0 + size.0, corner.1 + size.1);
        let larger = rect(area.min.x - more[0], area.min.y - more[1], area.max.x + more[2], area.max.y + more[3]);
        let slabs = Slabs::new(&polygon)?;
        for slab in slabs.upright() {
            prop_assert!(!slab.meets(&area) || slab.meets(&larger));
            if let (Some(area), Some(larger)) = (Slab::from_rect(&area), Slab::from_rect(&larger)) {
                prop_assert!(!slab.overlaps(&area) || slab.overlaps(&larger));
                prop_assert!(!slab.connects(&area) || slab.connects(&larger));
            }
        }
        // A closed rectangle, line or point meets a polygon if one has a corner of the other or their edges meet.
        let corners = [area.min, p(area.max.x, area.min.y), area.max, p(area.min.x, area.max.y)];
        let within = |at: &Point| area.min.x <= at.x && at.x <= area.max.x && area.min.y <= at.y && at.y <= area.max.y;
        let mut meets = polygon.points.iter().any(within);
        for (at, &a) in corners.iter().enumerate() {
            meets |= polygon.contains(a)?;
            for edge in edges(&polygon.points) {
                meets |= segments_intersect((a, corners[(at + 1) % 4]), edge)?;
            }
        }
        prop_assert_eq!(slabs.upright().iter().any(|slab| slab.meets(&area)), meets);
    }

    #[test]
    fn a_part_is_refused_exactly_where_a_sloped_edge_runs_through(
        polygon in outline(),
        corner in (-9i64..=9, -9i64..=9),
        size in (2i64..=8, 2i64..=8),
        cut in (any::<prop::sample::Index>(), any::<prop::sample::Index>()),
    ) {
        let slabs = Slabs::new(&polygon)?;
        for to_top in placements(p(-2, 4)) {
            let (placed, polygon) = (slabs.placed(&to_top)?, polygon.transformed(&to_top)?);
            let (width, height) = if to_top.rotation.quarter_turns() % 2 == 0 { size } else { (size.1, size.0) };
            let Point { x, y } = to_top.apply(p(corner.0, corner.1))?;
            let area = rect(x, y, x + width, y + height);
            let (across, up) = (x + 1 + cut.0.index(width as usize - 1) as i64, y + 1 + cut.1.index(height as usize - 1) as i64);
            // Whole, in two halves beside each other and in two on top of each other.
            for areas in [vec![area], vec![rect(x, y, across, y + height), rect(across, y, x + width, y + height)], vec![rect(x, y, x + width, up), rect(x, up, x + width, y + height)]] {
                let (mut crossed, mut share) = (false, F(0, 1));
                for (area, slab) in areas.iter().flat_map(|area| placed.iter().map(move |slab| (area, slab))) {
                    match slab.part_in(area) {
                        PartIn::Nothing => {}
                        PartIn::Rect(part) => {
                            prop_assert!(area.min.x <= part.min.x && area.min.y <= part.min.y && part.max.x <= area.max.x && part.max.y <= area.max.y);
                            share = share + F(2 * part.area()?, 1);
                        }
                        PartIn::Crossed(side) => {
                            let [a, b] = side.ends();
                            prop_assert!(edges(&polygon.normalized()?.points).any(|edge| edge == (a, b) || edge == (b, a)));
                            crossed = true;
                        }
                    }
                }
                prop_assert_eq!(crossed, runs_through(&polygon.normalized()?, &area));
                if !crossed {
                    prop_assert_eq!(share, common_area2(&polygon, &area.to_polygon()?));
                }
            }
        }
    }
}
