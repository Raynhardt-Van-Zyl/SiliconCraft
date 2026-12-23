//! The sweep against comparing every pair of edges.

use proptest::prelude::*;
use proptest::sample::{Index, select};
use proptest::test_runner::TestCaseResult;

use super::*;
use crate::effort::looks;
use crate::polygon::without_repeats;
use crate::test_polygons::{manhattan_polygon, p, poly, scaled, simple_45_polygon, simple_polygon};
use crate::{Polygon, reference};

/// What [`Polygon::is_simple`] says when the sweep checks the edges, however few there are.
fn is_simple_by_sweep(polygon: &Polygon) -> Result<bool> {
    let points = without_repeats(&polygon.points);
    if points.len() < 3 || super::super::doubles_back(&points) {
        return Ok(false);
    }
    Ok(!sweep(&points)?)
}

/// Both ways of checking agree with the reference, for the outline as it is, written the other way
/// round, from another vertex and turned over the diagonal.
fn expect_the_reference(polygon: &Polygon) -> TestCaseResult {
    let mut forms = vec![polygon.clone(); 3];
    forms[1].points.reverse();
    if !polygon.points.is_empty() {
        forms[1].points.rotate_left(polygon.points.len() / 2);
    }
    forms[2].points.iter_mut().for_each(|point| *point = p(point.y, point.x));
    let expected = reference::is_simple(polygon)?;
    for form in forms {
        prop_assert_eq!(is_simple_by_sweep(&form)?, expected, "{:?}", form);
        prop_assert_eq!(form.is_simple()?, expected, "{:?}", form);
    }
    Ok(())
}

/// The same outline with one vertex somewhere else, which often makes it touch itself in one place.
fn moved(mut polygon: Polygon, vertex: Index, to: Point) -> Polygon {
    let vertex = vertex.index(polygon.points.len());
    polygon.points[vertex] = to;
    polygon
}

/// Scales up to the limits of the coordinates for points from -16 to 16.
const SCALES: [i64; 4] = [1, 3, i64::MAX / 16, i64::MIN / 16];

proptest! {
    #![proptest_config(ProptestConfig::with_cases(4_000))]

    #[test]
    fn any_points_give_the_answer_of_every_pair(
        points in prop::collection::vec((-3i64..=3, -3i64..=3), 0..10),
        x in select(&SCALES[..]),
        y in select(&SCALES[..]),
    ) {
        expect_the_reference(&scaled(&poly(&points), x, y))?;
    }

    #[test]
    fn walks_along_the_axes_give_the_answer_of_every_pair(steps in prop::collection::vec((-4i64..=4, -4i64..=4), 0..10), scale in select(&SCALES[..])) {
        // Between two points, first along x and then along y.
        let corners = steps.iter().zip(steps.iter().cycle().skip(1)).flat_map(|(&(x, y), &(next, _))| [(x, y), (next, y)]);
        expect_the_reference(&scaled(&poly(&corners.collect::<Vec<_>>()), scale, scale))?;
    }
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(1_000))]

    #[test]
    fn simple_outlines_and_near_misses_give_the_answer_of_every_pair(
        polygon in prop_oneof![simple_polygon(), simple_45_polygon(), manhattan_polygon()],
        vertex in any::<Index>(),
        other in any::<Index>(),
        nudge in (-1i64..=1, -1i64..=1),
        anywhere in (-20i64..=20, -20i64..=20),
        scale in select(&[1, i64::MAX / 200][..]),
    ) {
        prop_assert!(is_simple_by_sweep(&polygon)?);
        expect_the_reference(&scaled(&polygon, scale, scale))?;
        // Onto or next to another vertex, and halfway along another edge.
        let near = polygon.points[other.index(polygon.points.len())];
        expect_the_reference(&scaled(&moved(polygon.clone(), vertex, p(near.x + nudge.0, near.y + nudge.1)), scale, scale))?;
        expect_the_reference(&scaled(&moved(polygon.clone(), vertex, p(anywhere.0, anywhere.1)), scale, scale))?;
        let (a, b) = edge(&polygon.points, other.index(polygon.points.len()));
        expect_the_reference(&scaled(&moved(scaled(&polygon, 2, 2), vertex, p(a.x + b.x, a.y + b.y)), scale / 2 + 1, scale / 2 + 1))?;
    }

}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(100))]

    #[test]
    fn long_outlines_give_the_answer_of_every_pair(
        shape in 0usize..4,
        vertex in any::<Index>(),
        other in any::<Index>(),
        turned in any::<bool>(),
        sheared in any::<bool>(),
    ) {
        let mut points = [comb(80), spiral(400), staircase(150), star(200)][shape].clone();
        if turned {
            points.iter_mut().for_each(|(x, y)| (*x, *y) = (*y, *x));
        }
        if sheared {
            points.iter_mut().for_each(|(x, y)| (*x, *y) = (3 * *x + *y, *y - *x));
        }
        let polygon = poly(&points);
        prop_assert!(is_simple_by_sweep(&polygon)?);
        expect_the_reference(&polygon)?;
        let (a, b) = edge(&polygon.points, other.index(polygon.points.len()));
        for to in [a, p((a.x + b.x) / 2, (a.y + b.y) / 2), p(a.x + 1, a.y), p(a.x, a.y - 1)] {
            expect_the_reference(&moved(polygon.clone(), vertex, to))?;
        }
    }
}

/// Upright teeth of different heights on a common base.
fn comb(teeth: i64) -> Vec<(i64, i64)> {
    let mut points = vec![(0, 0), (4 * teeth, 0), (4 * teeth, 1)];
    for tooth in (0..teeth).rev() {
        let top = 2 + tooth * 7 % teeth;
        points.extend([(4 * tooth + 3, 1), (4 * tooth + 3, top), (4 * tooth + 1, top), (4 * tooth + 1, 1)]);
    }
    points.push((0, 1));
    points
}

/// A wire of width 2 that winds inwards with a gap of 2 between its turns.
fn spiral(corners: i64) -> Vec<(i64, i64)> {
    const DIRECTIONS: [(i64, i64); 4] = [(1, 0), (0, 1), (-1, 0), (0, -1)];
    let legs = corners / 2 - 1;
    let (mut x, mut y) = (0, 0);
    let mut left = vec![(0, 1)];
    let mut right = vec![(0, -1)];
    for leg in 0..legs {
        let (dx, dy) = DIRECTIONS[leg as usize % 4];
        // The first three legs are the longest, and then every second one is a pitch shorter.
        let length = 2 * legs + 8 - 4 * ((leg - 1).max(0) / 2);
        (x, y) = (x + dx * length, y + dy * length);
        // The normals of the two legs that meet here, or of the last one alone.
        let next = if leg + 1 < legs { DIRECTIONS[(leg as usize + 1) % 4] } else { (0, 0) };
        let (nx, ny) = (-dy - next.1, dx + next.0);
        left.push((x + nx, y + ny));
        right.push((x - nx, y - ny));
    }
    right.into_iter().chain(left.into_iter().rev()).collect()
}

fn staircase(steps: i64) -> Vec<(i64, i64)> {
    (0..steps).flat_map(|step| [(step, step), (step + 1, step)]).chain([(steps, steps), (0, steps)]).collect()
}

/// Spikes around a centre, whose edges have many different slopes.
fn star(arms: i64) -> Vec<(i64, i64)> {
    let around = |step: i64, radius: f64| {
        let angle = std::f64::consts::PI * step as f64 / arms as f64;
        ((radius * angle.cos()).round() as i64, (radius * angle.sin()).round() as i64)
    };
    (0..arms).flat_map(|arm| [around(2 * arm, 1e6), around(2 * arm + 1, 4e5)]).collect()
}

/// Contacts that a comparison can miss when edges start, end or lie at the height of the contact.
#[test]
fn single_contacts_are_found_wherever_they_are() -> Result<()> {
    let contacts: &[(&str, &[(i64, i64)])] = &[
        ("a peak that touches a level edge from below", &[(0, 0), (8, 0), (4, 6), (4, 6), (9, 6), (9, 9), (-1, 9), (-1, 6), (4, 6)]),
        ("a peak below the middle of a level edge", &[(0, 0), (4, 6), (8, 0), (12, 0), (12, 6), (-4, 6), (-4, 0)]),
        ("a valley on the middle of a level edge", &[(0, 0), (8, 0), (8, 6), (4, 0), (0, 6)]),
        ("a vertex of a steady climb on another edge", &[(0, 0), (4, 0), (4, 8), (8, 8), (8, 12), (0, 12), (4, 4)]),
        ("two level edges that overlap", &[(0, 0), (9, 0), (9, 4), (3, 4), (3, 2), (6, 2), (6, 4), (0, 4)]),
        ("two upright edges that overlap", &[(0, 0), (4, 0), (4, 3), (2, 3), (2, 6), (4, 6), (4, 2), (8, 2), (8, 9), (0, 9)]),
        ("two sloped edges that overlap", &[(0, 0), (8, 8), (8, 9), (6, 9), (6, 6), (2, 2), (2, 9), (0, 9)]),
        ("two peaks at one point", &[(0, 0), (3, 5), (6, 0), (6, 9), (3, 5), (0, 9)]),
        // Below the crossings, a peak or a valley keeps the edges apart that cross.
        (
            "a spike through an edge behind a peak",
            &[
                // The edge, and three on its right so that the search for the tip of the spike does not see it.
                (20, 0),
                (16, 40),
                (34, 40),
                (34, 20),
                (36, 20),
                (36, 40),
                (40, 40),
                (40, -2),
                (-10, -2),
                (-10, 18),
                // The spike and the peak.
                (0, 18),
                (30, 30),
                (0, 16),
                (0, 2),
                (8, 2),
                (10, 17),
                (12, 2),
            ],
        ),
        ("a spike through an edge from a valley", &[(20, 0), (16, 40), (-10, 40), (-10, 12), (0, 12), (30, 30), (10, 10), (8, 14), (6, 1)]),
        ("the last edge crosses the first", &[(0, 0), (6, 0), (6, 4), (2, -4)]),
    ];
    for &(name, points) in contacts {
        let mut polygon = poly(points);
        for _ in points {
            polygon.points.rotate_left(1);
            for mirrored in [polygon.clone(), scaled(&polygon, -1, 1), scaled(&polygon, 1, -1), scaled(&polygon, -1, -1)] {
                assert!(!reference::is_simple(&mirrored)?, "{name}");
                assert!(!is_simple_by_sweep(&mirrored)?, "{name}");
            }
        }
    }
    Ok(())
}

/// The search for the place of a vertex halves the edges on the line, so twice as many vertices cost
/// little more than twice the work. Comparing every pair would take thousands of looks for each vertex.
#[test]
fn long_outlines_take_few_comparisons_for_each_vertex() -> Result<()> {
    let lying = |points: Vec<(i64, i64)>| points.into_iter().map(|(x, y)| (y, x)).collect::<Vec<_>>();
    for points in [comb(5_000), lying(comb(5_000)), spiral(20_000), staircase(10_000), star(10_000)] {
        let polygon = poly(&points);
        let (looks, simple) = looks(|| polygon.is_simple());
        assert!(simple?);
        let allowed = polygon.points.len() as u64 * u64::from(2 * polygon.points.len().ilog2());
        assert!(looks <= allowed, "{looks} looks for {} vertices", polygon.points.len());
    }
    Ok(())
}
