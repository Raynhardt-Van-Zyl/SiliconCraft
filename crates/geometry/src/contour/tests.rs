use std::collections::BTreeSet;

use proptest::prelude::*;
use proptest::test_runner::TestCaseResult;

use super::*;
use crate::arith::on_segment;
use crate::effort::looks;
use crate::polygon::polygon_edges;
use crate::test_polygons::{p, poly, scaled};

mod mosaic;
mod slabs;

use mosaic::{Mosaic, mosaic};
use slabs::{crosses_itself, windings};

fn ring(points: &[(i64, i64)]) -> Vec<Point> {
    poly(points).points
}

fn doubled_area(contour: &[Point]) -> Result<i128> {
    Polygon { points: contour.to_vec() }.signed_area2()
}

/// Whether the contour winds around everything it encloses once and the same way.
fn is_wound_once(contour: &[Point]) -> bool {
    let windings = windings(&[vec![contour.to_vec()]]);
    windings.iter().all(|winding| [0, 1].contains(&winding[0])) || windings.iter().all(|winding| [0, -1].contains(&winding[0]))
}

/// The points that two polygons share, among the vertices of both.
fn shared_points(a: &Polygon, b: &Polygon) -> Result<BTreeSet<Point>> {
    let mut shared = BTreeSet::new();
    for (one, other) in [(a, b), (b, a)] {
        for &point in &one.points {
            for (from, to) in polygon_edges(other) {
                if on_segment(WHAT, point, from, to)? {
                    shared.insert(point);
                }
            }
        }
    }
    Ok(shared)
}

/// Whether an edge of one polygon runs back along an edge of the other.
fn share_a_line(a: &Polygon, b: &Polygon) -> bool {
    polygon_edges(a).any(|a| {
        polygon_edges(b).any(|b| {
            let on_one_line = turn(a.0, a.1, b.0) == Ordering::Equal && turn(a.0, a.1, b.1) == Ordering::Equal;
            let (low, high) =
                (height(a.0).min(height(a.1)).max(height(b.0).min(height(b.1))), height(a.0).max(height(a.1)).min(height(b.0).max(height(b.1))));
            on_one_line && low < high
        })
    })
}

/// The contour without the points where it goes straight on.
fn without_straight_points(contour: &[Point]) -> Vec<Point> {
    let count = contour.len();
    let goes_on = |index: usize| {
        let (from, at, to) = (contour[(index + count - 1) % count], contour[index], contour[(index + 1) % count]);
        turn(from, at, to) == Ordering::Equal && height(from).cmp(&height(at)) == height(at).cmp(&height(to))
    };
    (0..count).filter(|&index| !goes_on(index)).map(|index| contour[index]).collect()
}

/// The polygons are canonical, use points of the contour, cover exactly what it winds around, and none
/// of the cuts between them can go.
fn expect_cover(contour: &[Point], parts: &[Polygon]) -> TestCaseResult {
    for part in parts {
        prop_assert!(part.is_simple()?, "{:?}", part);
        prop_assert_eq!(&part.normalized()?, part);
        prop_assert!(part.points.iter().all(|point| contour.contains(point)), "{:?}", part);
    }
    prop_assert!(parts.is_sorted_by_key(|part| height(part.points[0])));
    let area: i128 = parts.iter().map(Polygon::signed_area2).sum::<Result<i128>>()?;
    prop_assert_eq!(area, doubled_area(contour)?.abs());
    let sets = [vec![contour.to_vec()], parts.iter().map(|part| part.points.clone()).collect()];
    for winding in windings(&sets) {
        prop_assert_eq!(winding[0].abs(), winding[1], "how often the contour and the polygons wind around some area");
    }
    for (index, a) in parts.iter().enumerate() {
        for b in &parts[index + 1..] {
            prop_assert!(!share_a_line(a, b) || shared_points(a, b)?.len() > 2, "{:?} and {:?} could be one", a, b);
        }
    }
    Ok(())
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(4_000))]

    /// Few of these contours are valid. The answer for all of them has to be that of the slabs.
    #[test]
    fn any_contour_is_split_exactly_when_it_winds_once_around_everything(
        points in prop::collection::vec((0i64..5, 0i64..5), 0..9),
        there_and_back in prop::option::of((0usize..9, 0i64..5, 0i64..5)),
    ) {
        let mut contour = ring(&points);
        if let Some((at, x, y)) = there_and_back.filter(|_| !contour.is_empty()) {
            let at = at % contour.len();
            contour.splice(at..at, [contour[at], p(x, y)]);
        }
        let parts = decompose_contour(&contour);
        prop_assert_eq!(parts.is_ok(), is_wound_once(&contour) && !crosses_itself(&contour), "{:?}", parts);
        match parts {
            Ok(parts) => expect_cover(&contour, &parts)?,
            Err(refusal) => prop_assert!(matches!(&refusal, Refusal::Invalid { what: WHAT, .. }), "{}", refusal),
        }
    }
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(1_000))]

    /// Contours around random triangles, which touch themselves in every way: holes, islands in them, and
    /// parts that meet at a point or in the middle of a side.
    #[test]
    fn contours_around_random_triangles_cover_just_those(
        mosaic in mosaic(),
        seeds in any::<[u64; 2]>(),
        sparse in any::<bool>(),
        reverse in any::<bool>(),
    ) {
        let mut contour = mosaic.contour(seeds[0]);
        let parts = decompose_contour(&contour)?;
        prop_assert_eq!(doubled_area(&contour)?, mosaic.doubled_area());
        expect_cover(&contour, &parts)?;
        let Mosaic { areas, holes, .. } = mosaic;
        prop_assert!((areas..=areas + holes).contains(&parts.len()), "{} polygons for {} areas and {} holes", parts.len(), areas, holes);

        // The way the contour was drawn changes nothing, nor do the points along its straight parts.
        let mut other = mosaic.contour(seeds[1]);
        if sparse {
            other = without_straight_points(&other);
        }
        if reverse {
            other.reverse();
        }
        match decompose_contour(&other) {
            // Without a point where they meet, three lines can cross at a corner of six triangles.
            Err(refusal) => prop_assert!(sparse && crosses_itself(&other), "{}", refusal),
            other => prop_assert_eq!(other?, &parts[..]),
        }

        // Nor does its size.
        const LARGE: i64 = i64::MAX / 100;
        contour.iter_mut().for_each(|point| *point = p(point.x * LARGE, point.y * LARGE));
        let large: Vec<_> = parts.iter().map(|part| scaled(part, LARGE, LARGE)).collect();
        prop_assert_eq!(decompose_contour(&contour)?, large);
    }
}

/// A contour, its area and the polygons it becomes.
type Case<'a> = (&'a str, &'a [(i64, i64)], i128, &'a [&'a [(i64, i64)]]);

#[test]
fn hand_made_contours_have_the_expected_parts() {
    let cases: &[Case] = &[
        ("a simple outline", &[(0, 0), (4, 0), (2, 3)], 12, &[&[(0, 0), (4, 0), (2, 3)]]),
        (
            "a triangle in a triangle, reached by a cut line from the top",
            &[(0, 0), (30, 0), (15, 30), (15, 20), (20, 10), (10, 10), (15, 20), (15, 30)],
            900 - 100,
            &[&[(0, 0), (30, 0), (20, 10), (10, 10), (15, 20), (15, 30)], &[(30, 0), (15, 30), (15, 20), (20, 10)]],
        ),
        (
            "the same with a cut line from the middle of the lowest side",
            &[(0, 0), (15, 0), (10, 10), (15, 20), (20, 10), (10, 10), (15, 0), (30, 0), (15, 30)],
            900 - 100,
            &[&[(0, 0), (30, 0), (20, 10), (10, 10), (15, 20), (15, 30)], &[(30, 0), (15, 30), (15, 20), (20, 10)]],
        ),
        (
            "two triangles that share a point",
            &[(0, 0), (6, 0), (3, 4), (6, 8), (0, 8), (3, 4)],
            48,
            &[&[(0, 0), (6, 0), (3, 4)], &[(3, 4), (6, 8), (0, 8)]],
        ),
        (
            "a spike in the middle of a side and one with a bend at a corner",
            &[(0, 0), (4, 0), (4, -5), (7, -9), (4, -5), (4, 0), (8, 0), (9, 1), (12, 1), (9, 1), (8, 0), (0, 8)],
            64,
            &[&[(0, 0), (8, 0), (0, 8)]],
        ),
        ("a line across the outline and back", &[(0, 0), (6, 0), (6, 6), (-7, -1), (6, 6)], 36, &[&[(0, 0), (6, 0), (6, 6)]]),
        (
            "a hole that touches the outside at its lowest corner needs one cut",
            &[(0, 0), (4, 0), (3, 3), (5, 3), (4, 0), (8, 0), (4, 8)],
            64 - 6,
            &[&[(0, 0), (4, 0), (3, 3), (5, 3), (4, 8)], &[(4, 0), (8, 0), (4, 8), (5, 3)]],
        ),
        ("a triangle twice, once in each direction", &[(0, 0), (4, 0), (2, 3), (0, 0), (2, 3), (4, 0)], 0, &[]),
        ("a line", &[(0, 0), (3, 1), (6, 2)], 0, &[]),
        ("a point", &[(3, 3), (3, 3)], 0, &[]),
        ("nothing", &[], 0, &[]),
    ];
    for &(name, points, area, expected) in cases {
        let mut contour = ring(points);
        let expected: Vec<_> = expected.iter().map(|points| poly(points)).collect();
        for _ in 0..2 {
            let parts = decompose_contour(&contour);
            assert_eq!(parts.as_deref(), Ok(&expected[..]), "{name}");
            expect_cover(&contour, &expected).unwrap();
            assert_eq!(doubled_area(&contour).map(i128::abs), Ok(area), "{name}");
            contour.reverse();
        }
    }
}

/// A square with its corners cut off, counter-clockwise.
fn octagon(center: i64, reach: i64, chamfer: i64) -> Vec<Point> {
    let (low, high, cut) = (center - reach, center + reach, reach - chamfer);
    let (left, right) = (center - cut, center + cut);
    ring(&[(left, low), (right, low), (high, left), (high, right), (right, high), (left, high), (low, right), (low, left)])
}

/// Closed contours as one: from the first point of the first one to each other one and back.
fn joined(contours: &[Vec<Point>]) -> Vec<Point> {
    let start = contours[0][0];
    let mut all = contours[0].clone();
    for contour in &contours[1..] {
        all.push(start);
        all.extend(contour);
        all.push(contour[0]);
    }
    all
}

#[test]
fn a_chamfered_ring_becomes_two_polygons_however_it_is_drawn() -> Result<()> {
    let (outer, mut hole) = (octagon(500, 500, 60), octagon(500, 480, 50));
    // The cuts are the shortest ones: from the upper corners of the hole to the corners next to them.
    let top = poly(&[(70, 980), (930, 980), (940, 1000), (60, 1000)]);
    let rest = [
        (60, 0),
        (940, 0),
        (1000, 60),
        (1000, 940),
        (940, 1000),
        (930, 980),
        (980, 930),
        (980, 70),
        (930, 20),
        (70, 20),
        (20, 70),
        (20, 930),
        (70, 980),
        (60, 1000),
        (0, 940),
        (0, 60),
    ];
    let expected = [poly(&rest), top];
    let sector = |from: usize, to: usize| -> Vec<Point> {
        let outside = (from..=to).map(|index| outer[index % 8]);
        outside.chain((from..=to).rev().map(|index| hole[index % 8])).collect()
    };
    let mut drawings = Vec::new();
    // One cut line at any corner, or a drawing in sectors with a cut line between any two.
    for sectors in [vec![0, 8], vec![3, 11], vec![0, 3, 8], vec![1, 2, 5, 9], (0..=8).collect()] {
        drawings.push(joined(&sectors.windows(2).map(|ends| sector(ends[0], ends[1])).collect::<Vec<_>>()));
    }
    hole.reverse();
    drawings.push(joined(&[outer.clone(), hole]));
    for mut drawing in drawings {
        for _ in 0..2 {
            assert_eq!(doubled_area(&drawing)?.abs(), 2 * (1000 * 1000 - 2 * 60 * 60 - (960 * 960 - 2 * 50 * 50)));
            assert_eq!(decompose_contour(&drawing)?, expected);
            drawing.reverse();
        }
    }
    Ok(())
}

/// A hole touches the left side at (1, 10), where the contour can have a point on the side or not. The third
/// polygon starts there and has no other side as low as the start of the fourth one.
#[test]
fn a_side_that_is_touched_can_have_a_point_there_or_not() -> Result<()> {
    let holes = [ring(&[(8, 4), (3, 4), (1, 10)]), ring(&[(4, 14), (6, 36), (20, 25)])];
    let expected = [
        poly(&[(0, 0), (40, 0), (40, 60), (4, 40), (6, 36), (20, 25), (4, 14), (1, 10), (8, 4), (3, 4)]),
        poly(&[(0, 0), (3, 4), (1, 10)]),
        poly(&[(1, 10), (4, 14), (6, 36), (4, 40)]),
        poly(&[(100, 12), (110, 12), (105, 20)]),
    ];
    for on_the_side in [&[][..], &[(1, 10)]] {
        let outline = ring(&[&[(0, 0), (40, 0), (40, 60), (4, 40)], on_the_side].concat());
        let contour = joined(&[outline, holes[0].clone(), holes[1].clone(), expected[3].points.clone()]);
        assert_eq!(decompose_contour(&contour)?, expected);
        expect_cover(&contour, &expected).unwrap();
    }
    Ok(())
}

/// Several contours, and the start of the reason why they are refused.
#[test]
fn contours_that_fill_rules_disagree_on_are_refused_by_name() {
    let cases: &[(&str, &[(i64, i64)])] = &[
        ("crosses itself, where its line from (0, 0) to (4, 4) meets its line from (4, 0) to (0, 4)", &[(0, 0), (4, 4), (4, 0), (0, 4)]),
        // Around the same triangle twice, and around the smaller one in it twice.
        ("winds more than once around an area beside its line from (0, 0) to (2, 9)", &[(0, 0), (9, 0), (2, 9), (0, 0), (9, 0), (2, 9)]),
        ("winds more than once around an area beside its line from (0, 0) to (2, 3)", &[(0, 0), (9, 0), (3, 9), (0, 0), (4, 1), (2, 3)]),
        // Two triangles that share a point, one in each direction.
        (
            "winds the other way than around the rest around an area beside its line from (3, 4) to (0, 8)",
            &[(0, 0), (6, 0), (3, 4), (0, 8), (6, 8), (3, 4)],
        ),
        // The same where a line goes on: below it on the left, and above it on the right.
        (
            "winds the other way than around the rest around an area beside its line from (4, 4) to (8, 8)",
            &[(0, 0), (4, 0), (4, 4), (8, 8), (8, 4), (4, 4)],
        ),
        // Two lines that cross at a corner between them.
        (
            "crosses itself, where its line from (0, 0) to (8, 8) meets its line from (8, 0) to (0, 8)",
            &[(8, 8), (0, 0), (3, 0), (4, 4), (5, 0), (8, 0), (0, 8)],
        ),
        // Three lines through one point, which is not a point of the contour. No area is wound around twice.
        ("crosses itself, where its line", &[(0, 0), (6, 6), (6, 3), (0, 3), (0, 6), (6, 0)]),
    ];
    for &(expected, points) in cases {
        let refused = decompose_contour(&ring(points));
        assert!(matches!(&refused, Err(Refusal::Invalid { what: WHAT, reason }) if reason.contains(expected)), "{expected}: {refused:?}");
    }
}

#[test]
fn contours_over_the_full_range_are_split_exactly() -> Result<()> {
    let (lo, hi) = (i64::MIN, i64::MAX);
    // A square of the full range with a hole one unit from its edges, and with slopes that are off the
    // diagonal by one unit. The cut line runs from corner to corner.
    let contour = ring(&[
        (lo, lo),
        (hi, lo),
        (hi, hi),
        (lo, hi),
        (lo, lo),
        (lo + 1, lo + 2),
        (lo + 1, hi - 1),
        (hi - 1, hi - 1),
        (hi - 1, lo + 1),
        (lo + 1, lo + 2),
    ]);
    let parts = decompose_contour(&contour)?;
    assert_eq!(parts.len(), 2);
    let area: i128 = parts.iter().map(Polygon::signed_area2).sum::<Result<i128>>()?;
    assert_eq!(area, doubled_area(&contour)?);
    for part in &parts {
        assert!(part.is_simple()? && part.points.iter().all(|point| contour.contains(point)), "{part:?}");
        assert_eq!(&part.normalized()?, part);
    }
    // The same area without a hole: a triangle twice, once with its points as they are and once cancelled.
    let half = ring(&[(lo, lo), (hi, lo), (hi, hi), (lo, lo), (hi, hi), (lo, hi), (hi, hi)]);
    assert_eq!(decompose_contour(&half)?, [poly(&[(lo, lo), (hi, lo), (hi, hi)])]);
    let bow_tie = ring(&[(lo, lo), (hi, hi), (hi, lo), (lo, hi)]);
    assert!(matches!(decompose_contour(&bow_tie), Err(Refusal::Invalid { reason, .. }) if reason.contains("crosses itself")));
    Ok(())
}

/// A plate with triangular holes at the given places, each reached from the lower left corner.
fn plate(width: i64, height: i64, holes: impl Iterator<Item = (i64, i64)>) -> Vec<Point> {
    let hole = |(x, y)| ring(&[(x, y), (x + 1, y + 6), (x + 6, y + 3)]);
    let outline = ring(&[(0, 0), (width, 0), (width, height), (1, height)]);
    joined(&std::iter::once(outline).chain(holes.map(hole)).collect::<Vec<_>>())
}

/// The sweep halves what is on the line for each point, and a cut looks at few points of the smaller of
/// two parts. So the work for each point hardly grows with their number.
#[test]
fn long_contours_take_few_comparisons_for_each_point() -> Result<()> {
    const HOLES: i64 = 3_000;
    let side = HOLES.isqrt();
    let turned = |contour: Vec<Point>| contour.into_iter().map(|point| p(point.y, point.x)).rev().collect::<Vec<_>>();
    let row = || plate(10 * HOLES + 10, 20, (0..HOLES).map(|index| (10 * index + 5, 5 + index % 3)));
    let field = || plate(10 * side + 10, 10 * side + 10, (0..side * side).map(|index| (10 * (index % side) + 5, 10 * (index / side) + 5)));
    // The same column on two legs with many corners. What is left of the holes shares a cut with what is
    // right of them between any two holes, and both have the corners of one leg below all of those.
    let trousers = || {
        let hole = |index: i64| ring(&[(5, 10 * index + 5), (8, 10 * index + 11), (11, 10 * index + 6)]);
        let right = (0..HOLES).map(|index| (20 + index % 2, index - HOLES));
        let left = (1..=HOLES).map(|index| (-(index % 2), -index));
        let outline = [(9, 1), (12, -HOLES)].into_iter().chain(right).chain([(20, 10 * HOLES + 10), (0, 10 * HOLES + 10)]).chain(left);
        let outline = ring(&outline.chain([(6, -HOLES)]).collect::<Vec<_>>());
        joined(&std::iter::once(outline).chain((0..HOLES).map(hole)).collect::<Vec<_>>())
    };
    // Triangles that each touch the next one at a point.
    let chain =
        joined(&(0..HOLES).map(|index| ring(&[(6 * index, index % 2), (6 * index + 3, 7), (6 * index + 6, (index + 1) % 2)])).collect::<Vec<_>>());
    // A star in a ring, whose points all see the outline.
    let star = |radius: f64, arms: i64| -> Vec<Point> {
        let around = |step: i64| {
            let angle = std::f64::consts::PI * step as f64 / arms as f64;
            let radius = if step % 2 == 0 { radius } else { radius * 0.7 };
            p((radius * angle.cos()).round() as i64, (radius * angle.sin()).round() as i64)
        };
        (0..2 * arms).map(around).collect()
    };
    let stars = joined(&[star(2e6, HOLES), star(1e6, HOLES).into_iter().rev().collect()]);
    for (name, contour, expected) in [
        ("a row of holes", row(), None),
        ("a column of holes", turned(row()), None),
        ("a field of holes", field(), None),
        ("a column of holes on two legs", trousers(), Some(2)),
        ("a chain", chain, Some(HOLES as usize)),
        ("two stars", stars, Some(2)),
    ] {
        let (looks, parts) = looks(|| decompose_contour(&contour));
        let parts = parts?;
        assert!(expected.is_none_or(|count| count == parts.len()), "{name}: {} parts", parts.len());
        let allowed = contour.len() as u64 * u64::from(4 * contour.len().ilog2());
        assert!(looks <= allowed, "{name}: {looks} looks for {} points", contour.len());
        assert_eq!(parts.iter().map(Polygon::signed_area2).sum::<Result<i128>>()?, doubled_area(&contour)?.abs(), "{name}");
        assert!(parts.is_sorted_by_key(|part| height(part.points[0])), "{name}");
    }
    Ok(())
}
