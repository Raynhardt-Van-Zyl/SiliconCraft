use std::collections::BTreeSet;

use proptest::prelude::*;
use proptest::test_runner::TestCaseResult;

use super::*;
use crate::polygon::polygon_edges;
use crate::test_polygons::{p, poly, scaled, simple_polygon};

/// Check a triangulation without measuring areas, so it holds over the full coordinate range. Every
/// edge inside the polygon belongs to two triangles that lie on opposite sides of it, and the edges
/// left over are the polygon's own. With counter-clockwise triangles that is an exact cover.
fn expect_triangulation(polygon: &Polygon, triangles: &[[Point; 3]]) -> TestCaseResult {
    let outline = polygon.normalized()?;
    prop_assert_eq!(triangles.len(), outline.points.len() - 2);
    let mut directed = BTreeSet::new();
    for &[a, b, c] in triangles {
        prop_assert_eq!(turn(a, b, c), Ordering::Greater);
        for edge in [(a, b), (b, c), (c, a)] {
            prop_assert!(polygon.points.contains(&edge.0), "{:?} is not a vertex of the polygon", edge.0);
            prop_assert!(directed.insert(edge), "two triangles lie on the same side of {:?}", edge);
        }
    }
    let unpaired: BTreeSet<_> = directed.iter().copied().filter(|&(a, b)| !directed.contains(&(b, a))).collect();
    prop_assert_eq!(unpaired, polygon_edges(&outline).collect::<BTreeSet<_>>());
    Ok(())
}

fn area2(triangles: &[[Point; 3]]) -> Result<i128> {
    triangles.iter().try_fold(0, |total, triangle| Ok(total + Polygon { points: triangle.to_vec() }.signed_area2()?))
}

#[test]
fn a_triangle_and_a_square_have_exact_parts() {
    assert_eq!(triangulate(&poly(&[(3, 1), (1, 5), (0, 0)])), Ok(vec![[p(1, 5), p(0, 0), p(3, 1)]]));
    let square = poly(&[(0, 0), (4, 0), (4, 4), (0, 4)]);
    assert_eq!(triangulate(&square), Ok(vec![[p(0, 4), p(0, 0), p(4, 0)], [p(0, 4), p(4, 0), p(4, 4)]]));
}

#[test]
fn winding_start_repeats_and_straight_vertices_change_nothing() -> Result<()> {
    let ell = poly(&[(0, 0), (4, 0), (4, 2), (2, 2), (2, 4), (0, 4)]);
    let messy = poly(&[(2, 4), (2, 2), (3, 2), (4, 2), (4, 0), (4, 0), (1, 0), (0, 0), (0, 4), (2, 4)]);
    let triangles = triangulate(&ell)?;
    assert_eq!(triangles.len(), 4);
    assert_eq!(area2(&triangles)?, 24);
    assert_eq!(triangulate(&messy)?, triangles);
    Ok(())
}

/// Some cuts leave a vertex on a straight line between its neighbours. A triangle must not swallow it,
/// or it would lie partway along another triangle's edge.
#[test]
fn a_vertex_that_becomes_straight_stays_a_corner_of_its_triangles() -> TestCaseResult {
    for polygon in [
        poly(&[(0, 0), (1, -1), (2, 0), (3, -1), (4, 0), (2, 5)]),
        poly(&[(0, 0), (1, 1), (2, 0), (3, 1), (4, 0), (2, 5)]),
        poly(&[(0, 0), (2, 0), (2, -3), (6, -3), (6, 0), (4, 0), (4, 3), (0, 3)]),
    ] {
        expect_triangulation(&polygon, &triangulate(&polygon)?)?;
    }
    Ok(())
}

#[test]
fn boundaries_that_are_not_simple_are_refused() {
    let cases: &[&[(i64, i64)]] = &[
        &[],
        &[(0, 0), (4, 4)],
        &[(0, 0), (0, 0), (0, 0)],
        &[(0, 0), (2, 1), (4, 2)],
        &[(0, 0), (4, 4), (4, 0), (0, 4)],                 // crossing
        &[(0, 0), (4, 0), (6, 0), (4, 0), (4, 4), (0, 4)], // spike
        &[(0, 0), (2, 2), (4, 0), (4, 4), (2, 2), (0, 4)], // touches itself at a vertex
        &[(0, 0), (4, 0), (4, 4), (2, 0), (0, 4)],         // a vertex on another edge
    ];
    for points in cases {
        assert!(matches!(triangulate(&poly(points)), Err(Refusal::Invalid { what: WHAT, .. })), "{points:?}");
    }
}

#[test]
fn the_full_coordinate_range_is_exact() -> TestCaseResult {
    let (lo, hi) = (i64::MIN, i64::MAX);
    for polygon in [
        poly(&[(lo, lo), (hi, lo), (hi, hi), (lo, hi)]),
        // The second corner is one nanometre off the diagonal of the whole range.
        poly(&[(lo, lo), (hi, hi - 1), (hi, hi), (lo, hi)]),
        poly(&[(lo, lo), (hi, hi - 1), (hi, hi)]),
        poly(&[(lo, lo), (0, lo + 1), (hi, lo), (hi - 1, 0), (hi, hi), (0, hi - 1), (lo, hi), (lo + 1, 0)]),
    ] {
        expect_triangulation(&polygon, &triangulate(&polygon)?)?;
    }
    Ok(())
}

/// A saw blade: half of its vertices are reflex, and the long back is an ear only at the end.
#[test]
fn a_boundary_of_thousands_of_vertices_uses_no_recursion() -> TestCaseResult {
    let teeth = 1_000;
    let mut points = vec![p(2 * teeth, 100), p(0, 100)];
    points.extend((0..2 * teeth).map(|x| p(x, if x % 2 == 0 { 0 } else { 90 + x % 7 })));
    let blade = Polygon { points };
    expect_triangulation(&blade, &triangulate(&blade)?)
}

proptest! {
    #[test]
    fn triangles_cover_any_simple_polygon_exactly(polygon in simple_polygon()) {
        let triangles = triangulate(&polygon)?;
        expect_triangulation(&polygon, &triangles)?;
        prop_assert_eq!(area2(&triangles)?, polygon.signed_area2()?.abs());

        let mut other = polygon.clone();
        other.points.reverse();
        other.points.rotate_left(1);
        prop_assert_eq!(&triangulate(&other)?, &triangles);

        // Stretching keeps every orientation, up to the coordinate limits.
        let stretch = i64::MAX / 8;
        let stretched: Vec<_> = triangles.iter().map(|triangle| triangle.map(|point| p(point.x * stretch, point.y * stretch))).collect();
        prop_assert_eq!(triangulate(&scaled(&polygon, stretch, stretch))?, stretched);
    }
}
