//! Segment intersection and polygon distance (DESIGN_SPEC.md §7.2).

use crate::arith::{cross, distance_squared, within_box};
use crate::polygon::{polygon_edges, polygons_touch};
use crate::{AngleClass, Point, Polygon, Refusal, Result};

/// Whether two closed segments share any point, using exact orientation tests. Touching at an end,
/// overlapping along a line and zero-length segments are all handled.
pub fn segments_intersect(a: (Point, Point), b: (Point, Point)) -> Result<bool> {
    const WHAT: &str = "geometry::segments_intersect";
    let side = |o: Point, d: Point, p: Point| cross(WHAT, o, d, p).map(i128::signum);
    let (a_b0, a_b1) = (side(a.0, a.1, b.0)?, side(a.0, a.1, b.1)?);
    let (b_a0, b_a1) = (side(b.0, b.1, a.0)?, side(b.0, b.1, a.1)?);
    // Each segment's ends lie strictly on opposite sides of the other: a proper crossing.
    if a_b0 * a_b1 < 0 && b_a0 * b_a1 < 0 {
        return Ok(true);
    }
    // Otherwise they meet only if an endpoint lies on the other segment.
    Ok((a_b0 == 0 && within_box(b.0, a.0, a.1))
        || (a_b1 == 0 && within_box(b.1, a.0, a.1))
        || (b_a0 == 0 && within_box(a.0, b.0, b.1))
        || (b_a1 == 0 && within_box(a.1, b.0, b.1)))
}

/// The nearest point to `p` on an axis-parallel segment is `p` clamped to the segment's box.
fn clamp_to(p: Point, a: Point, b: Point) -> Point {
    Point { x: p.x.clamp(a.x.min(b.x), a.x.max(b.x)), y: p.y.clamp(a.y.min(b.y), a.y.max(b.y)) }
}

/// The squared minimum distance between two polygons, exact, in square nanometres. Overlapping,
/// touching or nested polygons are 0 apart.
///
/// Manhattan polygons only: between any-angle edges the squared distance is in general a fraction,
/// which an integer result cannot hold. Other polygons are refused until a rational result type is
/// designed.
pub fn min_distance_squared(a: &Polygon, b: &Polygon) -> Result<i128> {
    const WHAT: &str = "geometry::min_distance_squared";
    for polygon in [a, b] {
        if polygon.points.len() < 3 {
            return Err(Refusal::invalid(WHAT, format!("a polygon needs at least three points, not {}", polygon.points.len())));
        }
        if polygon.angle_class()? != AngleClass::Manhattan {
            return Err(Refusal::unsupported(WHAT, "non-Manhattan polygons: their distances are not whole square nanometres"));
        }
    }
    if polygons_touch(a, b)? {
        return Ok(0);
    }
    // Disjoint segments are closest at an endpoint of one of them.
    let mut best: Option<i128> = None;
    for (a0, a1) in polygon_edges(a) {
        for (b0, b1) in polygon_edges(b) {
            for (p, s0, s1) in [(a0, b0, b1), (a1, b0, b1), (b0, a0, a1), (b1, a0, a1)] {
                let d = distance_squared(WHAT, p, clamp_to(p, s0, s1))?;
                best = Some(best.map_or(d, |best| best.min(d)));
            }
        }
    }
    best.ok_or(Refusal::invalid(WHAT, "a polygon has no edges"))
}

#[cfg(test)]
mod tests {
    use super::*;

    const fn p(x: i64, y: i64) -> Point {
        Point { x, y }
    }

    fn square(x: i64, y: i64, side: i64) -> Polygon {
        Polygon { points: vec![p(x, y), p(x + side, y), p(x + side, y + side), p(x, y + side)] }
    }

    #[test]
    fn segment_intersection_cases() {
        let cases = [
            ((p(0, 0), p(4, 4)), (p(0, 4), p(4, 0)), true, "crossing"),
            ((p(0, 0), p(4, 0)), (p(2, 0), p(2, 5)), true, "T at an endpoint"),
            ((p(0, 0), p(4, 0)), (p(4, 0), p(9, 3)), true, "sharing an endpoint"),
            ((p(0, 0), p(4, 0)), (p(3, 0), p(8, 0)), true, "collinear overlap"),
            ((p(0, 0), p(4, 0)), (p(5, 0), p(8, 0)), false, "collinear apart"),
            ((p(0, 0), p(4, 0)), (p(0, 1), p(4, 1)), false, "parallel"),
            ((p(0, 0), p(4, 0)), (p(2, 1), p(2, 5)), false, "T short of the line"),
            ((p(2, 0), p(2, 0)), (p(0, 0), p(4, 0)), true, "a point on a segment"),
            ((p(2, 1), p(2, 1)), (p(0, 0), p(4, 0)), false, "a point off a segment"),
        ];
        for (a, b, expected, name) in cases {
            assert_eq!(segments_intersect(a, b), Ok(expected), "{name}");
            assert_eq!(segments_intersect(b, a), Ok(expected), "{name}, swapped");
        }
    }

    #[test]
    fn distances_between_manhattan_polygons() {
        let a = square(0, 0, 10);
        assert_eq!(min_distance_squared(&a, &square(13, 0, 10)), Ok(9), "side by side");
        assert_eq!(min_distance_squared(&a, &square(13, 14, 10)), Ok(9 + 16), "corner to corner");
        assert_eq!(min_distance_squared(&a, &square(5, 5, 10)), Ok(0), "overlapping");
        assert_eq!(min_distance_squared(&a, &square(10, 0, 10)), Ok(0), "touching");
        assert_eq!(min_distance_squared(&a, &square(2, 2, 3)), Ok(0), "nested");
        assert_eq!(min_distance_squared(&square(2, 2, 3), &a), Ok(0), "nested, swapped");
    }

    #[test]
    fn distance_refuses_what_it_cannot_represent() {
        let triangle = Polygon { points: vec![p(20, 0), p(25, 5), p(20, 5)] };
        assert!(matches!(min_distance_squared(&square(0, 0, 10), &triangle), Err(Refusal::Unsupported { .. })));
        let line = Polygon { points: vec![p(20, 0), p(25, 0)] };
        assert!(matches!(min_distance_squared(&square(0, 0, 10), &line), Err(Refusal::Invalid { .. })));
    }
}
