use proptest::prelude::*;
use proptest::test_runner::TestCaseResult;

use super::*;
use crate::arith::on_segment;
use crate::test_polygons::{manhattan_polygon, p, poly, scaled, simple_45_polygon, simple_polygon};
use crate::{decompose_rectangles, reference};

fn on_boundary(polygon: &Polygon, point: Point) -> Result<bool> {
    polygon_edges(polygon).try_fold(false, |found, (a, b)| Ok(found || on_segment(WHAT, point, a, b)?))
}

/// The parts are canonical trapezoids or triangles in order, their areas add up to the polygon's, and
/// a lattice of points finds the polygon covered and no point inside two parts.
fn expect_cover(polygon: &Polygon, parts: &[Polygon]) -> TestCaseResult {
    let mut area = 0;
    let mut order = Vec::new();
    for part in parts {
        prop_assert_eq!(&part.normalized()?, part);
        let bounds = part.bounding_box()?;
        let (bottom, top) = (bounds.min.y, bounds.max.y);
        let on = |y| part.points.iter().filter(|point| point.y == y).count();
        prop_assert!(matches!((on(bottom), on(top), part.points.len()), (2, 2, 4) | (1, 2, 3) | (2, 1, 3)), "{:?}", part);
        area += part.signed_area2()?;
        order.push((bottom, part.points[0].x));
    }
    prop_assert!(order.is_sorted());
    prop_assert_eq!(area, polygon.signed_area2()?.abs());

    const STEPS: i64 = 24;
    let (polygon, parts) = (scaled(polygon, STEPS, STEPS), parts.iter().map(|part| scaled(part, STEPS, STEPS)).collect::<Vec<_>>());
    let bounds = polygon.bounding_box()?;
    let (width, height) = ((bounds.max.x - bounds.min.x) / STEPS, (bounds.max.y - bounds.min.y) / STEPS);
    for x in (0..=STEPS).map(|step| bounds.min.x + width * step) {
        for y in (0..=STEPS).map(|step| bounds.min.y + height * step) {
            let (mut touching, mut inside) = (0, 0);
            for part in &parts {
                if part.contains(p(x, y))? {
                    touching += 1;
                    inside += usize::from(!on_boundary(part, p(x, y))?);
                }
            }
            prop_assert_eq!(touching > 0, polygon.contains(p(x, y))?, "at {}, {} of {}", x, y, STEPS);
            prop_assert!(inside == 0 || touching == 1, "{} parts overlap at {}, {} of {}", touching, x, y, STEPS);
        }
    }
    Ok(())
}

/// An independent reading of the refusal rule: from every corner, look left and right through the
/// inside of the polygon, and see whether the nearest edge is met between integers.
fn has_fractional_cut(outline: &Polygon) -> Result<bool> {
    for corner in &outline.points {
        for direction in [-1, 1] {
            // Crossings as numerator and positive denominator.
            let nearest = polygon_edges(outline)
                .map(|(a, b)| if a.y < b.y { (a, b) } else { (b, a) })
                .filter(|(low, high)| low.y < high.y && low.y <= corner.y && corner.y <= high.y)
                .map(|(low, high)| (low.x * (high.y - low.y) + (high.x - low.x) * (corner.y - low.y), high.y - low.y))
                .filter(|(x, scale)| direction * (x - corner.x * scale) > 0)
                .min_by_key(|(x, scale)| direction * x * (720_720 / scale));
            let Some((x, scale)) = nearest else {
                continue;
            };
            let middle = p(corner.x * scale + x, 2 * scale * corner.y);
            let outline = scaled(outline, 2 * scale, 2 * scale);
            if x % scale != 0 && outline.contains(middle)? && !on_boundary(&outline, middle)? {
                return Ok(true);
            }
        }
    }
    Ok(false)
}

#[test]
fn trapezoids_and_triangles_have_exact_corners() {
    let house = poly(&[(0, 0), (8, 0), (8, 4), (4, 8), (0, 4)]);
    let parts = [poly(&[(0, 0), (8, 0), (8, 4), (0, 4)]), poly(&[(0, 4), (8, 4), (4, 8)])];
    assert_eq!(decompose_trapezoids(&house), Ok(parts.to_vec()));

    let diamond = poly(&[(3, 0), (6, 3), (3, 6), (0, 3)]);
    assert_eq!(decompose_trapezoids(&diamond), Ok(vec![poly(&[(3, 0), (6, 3), (0, 3)]), poly(&[(0, 3), (6, 3), (3, 6)])]));

    // Any angle works when no cut meets a sloped edge.
    let trapezoid = poly(&[(0, 0), (10, 0), (7, 3), (1, 3)]);
    assert_eq!(decompose_trapezoids(&trapezoid), Ok(vec![trapezoid.clone()]));
}

#[test]
fn a_notch_and_a_peak_cut_only_the_area_around_them() -> Result<()> {
    // The notch reaches down to (4, 3) and the peak in the bottom edge up to (8, 2).
    let shape = poly(&[(0, 0), (6, 0), (8, 2), (10, 0), (12, 0), (12, 6), (7, 6), (4, 3), (1, 6), (0, 6)]);
    let expected = [
        poly(&[(0, 0), (6, 0), (8, 2), (0, 2)]),
        poly(&[(10, 0), (12, 0), (12, 2), (8, 2)]),
        poly(&[(0, 2), (12, 2), (12, 3), (0, 3)]),
        poly(&[(0, 3), (4, 3), (1, 6), (0, 6)]),
        poly(&[(4, 3), (12, 3), (12, 6), (7, 6)]),
    ];
    assert_eq!(decompose_trapezoids(&shape)?, expected);
    Ok(())
}

#[test]
fn a_cut_between_integers_is_refused_and_named() {
    // The corner (3, 1) looks left at the edge x = y / 2.
    let triangle = poly(&[(0, 0), (3, 1), (1, 2)]);
    let reason = "the horizontal cut at y=1 crosses the edge from (0, 0) to (1, 2) between whole nanometres";
    assert_eq!(decompose_trapezoids(&triangle), Err(Refusal::unsupported(WHAT, reason)));
    assert_eq!(decompose_trapezoids(&scaled(&triangle, 2, 1)).map(|parts| parts.len()), Ok(2));
}

/// The step at y=3 is hidden from the sloped edge by the slot between them, so the edge is not cut at
/// the height where it lies between integers.
#[test]
fn an_edge_is_not_cut_at_the_height_of_a_corner_it_cannot_see() -> Result<()> {
    let shape = poly(&[(0, 0), (12, 0), (12, 3), (11, 3), (11, 4), (6, 4), (6, 2), (4, 2), (4, 4), (2, 4)]);
    assert_eq!(decompose_trapezoids(&shape)?.len(), 4);
    let seen = poly(&[(0, 0), (12, 0), (12, 3), (11, 3), (11, 4), (2, 4)]);
    assert!(matches!(decompose_trapezoids(&seen), Err(Refusal::Unsupported { .. })));
    Ok(())
}

#[test]
fn a_straight_vertex_on_a_sloped_edge_makes_no_cut() {
    // (2, 1) divides the lower edge. A cut from it would meet the upper edge at x = 0.5.
    let triangle = poly(&[(0, 0), (4, 2), (1, 2)]);
    let divided = poly(&[(0, 0), (2, 1), (4, 2), (1, 2)]);
    assert_eq!(decompose_trapezoids(&divided), Ok(vec![triangle]));
}

#[test]
fn boundaries_that_are_not_simple_are_refused() {
    let cases: &[&[(i64, i64)]] = &[
        &[],
        &[(0, 0), (2, 1), (4, 2)],
        &[(0, 0), (4, 4), (4, 0), (0, 4)],                 // crossing
        &[(0, 0), (4, 0), (6, 0), (4, 0), (4, 4), (0, 4)], // spike
        &[(0, 0), (2, 2), (4, 0), (4, 4), (2, 2), (0, 4)], // touches itself at a vertex
    ];
    for points in cases {
        assert!(matches!(decompose_trapezoids(&poly(points)), Err(Refusal::Invalid { what: WHAT, .. })), "{points:?}");
    }
}

#[test]
fn cuts_are_exact_at_the_coordinate_limits() {
    let (lo, hi) = (i64::MIN, i64::MAX);
    // The product behind the cut at hi - 2 needs almost 128 bits.
    let shape = poly(&[(lo, lo), (hi, lo), (hi, hi - 2), (hi - 1, hi - 2), (hi - 1, hi - 1)]);
    let lower = poly(&[(lo, lo), (hi, lo), (hi, hi - 2), (hi - 2, hi - 2)]);
    let upper = poly(&[(hi - 2, hi - 2), (hi - 1, hi - 2), (hi - 1, hi - 1)]);
    assert_eq!(decompose_trapezoids(&shape), Ok(vec![lower, upper]));

    // An edge falling to the right, cut one nanometre above its low end.
    let shape = poly(&[(-hi, hi), (-hi, lo + 3), (-hi + 1, lo + 3), (-hi + 1, lo + 1), (hi - 1, lo + 2)]);
    let expected = [
        poly(&[(-hi + 1, lo + 1), (hi - 1, lo + 2), (-hi + 1, lo + 2)]),
        poly(&[(-hi + 1, lo + 2), (hi - 1, lo + 2), (hi - 2, lo + 3), (-hi + 1, lo + 3)]),
        poly(&[(-hi, lo + 3), (hi - 2, lo + 3), (-hi, hi)]),
    ];
    assert_eq!(decompose_trapezoids(&shape), Ok(expected.to_vec()));
    let diamond = poly(&[(0, -hi), (hi, 0), (0, hi), (-hi, 0)]);
    assert_eq!(decompose_trapezoids(&diamond).map(|parts| parts.len()), Ok(2));
}

proptest! {
    #[test]
    fn parts_and_refusals_are_those_of_visiting_every_pair_in_every_slab(
        polygon in prop_oneof![simple_polygon(), simple_45_polygon(), manhattan_polygon()],
        x in prop::sample::select(&[1, 60, 840, i64::MAX / 128][..]),
        y in prop::sample::select(&[1, 60, 840, i64::MAX / 128][..]),
    ) {
        let polygon = scaled(&polygon, x, y);
        prop_assert_eq!(decompose_trapezoids(&polygon), reference::decompose_trapezoids(&polygon));
    }

    #[test]
    fn parts_cover_any_polygon_whose_cuts_are_integers(polygon in simple_polygon()) {
        // The heights span at most 16, and 720720 is a multiple of every number up to 16.
        let polygon = scaled(&polygon, 720_720, 1);
        let parts = decompose_trapezoids(&polygon)?;
        expect_cover(&polygon, &parts)?;
        prop_assert_eq!(decompose_trapezoids(&polygon.normalized()?)?, parts);
    }

    #[test]
    fn a_polygon_is_refused_exactly_when_a_cut_falls_between_integers(
        polygon in simple_polygon(),
        // The more factors, the more cuts are integers.
        stretch in prop::sample::select(vec![1, 2, 12, 60, 840, 5_040]),
    ) {
        let polygon = scaled(&polygon, stretch, 1);
        let result = decompose_trapezoids(&polygon);
        if has_fractional_cut(&polygon.normalized()?)? {
            prop_assert!(matches!(result, Err(Refusal::Unsupported { .. })), "{:?}", result);
        } else {
            expect_cover(&polygon, &result?)?;
        }
    }

    #[test]
    fn polygons_at_45_degrees_are_never_refused(polygon in simple_45_polygon()) {
        expect_cover(&polygon, &decompose_trapezoids(&polygon)?)?;
    }

    #[test]
    fn manhattan_parts_are_the_rectangle_decomposition(
        columns in prop::collection::vec((1i64..=5, 1i64..=8, -8i64..=0), 1..8),
        transpose in any::<bool>(),
    ) {
        // A row of columns around y = 0, each with its own bottom and top.
        let (mut points, mut left) = (Vec::new(), 0);
        for &(width, top, _) in &columns {
            points.extend([p(left, top), p(left + width, top)]);
            left += width;
        }
        for &(width, _, bottom) in columns.iter().rev() {
            points.extend([p(left, bottom), p(left - width, bottom)]);
            left -= width;
        }
        if transpose {
            points = points.into_iter().map(|point| p(point.y, point.x)).collect();
        }
        let polygon = Polygon { points };
        let rectangles = decompose_rectangles(&polygon)?.iter().map(|part| part.to_polygon()).collect::<Result<Vec<_>>>()?;
        prop_assert_eq!(decompose_trapezoids(&polygon)?, rectangles);
    }
}
