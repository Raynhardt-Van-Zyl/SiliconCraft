//! Segment intersection and polygon distance (DESIGN_SPEC.md §7.2).

use std::cmp::Ordering;

use crate::arith::{distance_squared, turn, within_box};
use crate::polygon::{polygon_edges, polygons_touch};
use crate::{AngleClass, Point, Polygon, Refusal, Result};

/// Whether two closed segments share any point, using exact orientation tests. Touching at an end,
/// overlapping along a line and zero-length segments are all handled, over the full coordinate range.
pub fn segments_intersect(a: (Point, Point), b: (Point, Point)) -> Result<bool> {
    let (a_b0, a_b1) = (turn(a.0, a.1, b.0), turn(a.0, a.1, b.1));
    let (b_a0, b_a1) = (turn(b.0, b.1, a.0), turn(b.0, b.1, a.1));
    let opposite = |s: Ordering, t: Ordering| s != Ordering::Equal && s == t.reverse();
    // Each segment's ends lie strictly on opposite sides of the other: a proper crossing.
    if opposite(a_b0, a_b1) && opposite(b_a0, b_a1) {
        return Ok(true);
    }
    // Otherwise they meet only if an endpoint lies on the other segment.
    Ok((a_b0 == Ordering::Equal && within_box(b.0, a.0, a.1))
        || (a_b1 == Ordering::Equal && within_box(b.1, a.0, a.1))
        || (b_a0 == Ordering::Equal && within_box(a.0, b.0, b.1))
        || (b_a1 == Ordering::Equal && within_box(a.1, b.0, b.1)))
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
    use proptest::prelude::*;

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

    /// Solve the two line equations instead of testing sides: the segments meet where both parameters
    /// lie between 0 and 1. Parallel segments meet if one holds an end of the other.
    fn segments_meet(a: (Point, Point), b: (Point, Point)) -> bool {
        let vector = |from: Point, to: Point| (to.x - from.x, to.y - from.y);
        let cross = |u: (i64, i64), v: (i64, i64)| u.0 * v.1 - u.1 * v.0;
        let (r, s, gap) = (vector(a.0, a.1), vector(b.0, b.1), vector(a.0, b.0));
        let scale = cross(r, s);
        if scale != 0 {
            return [cross(gap, s), cross(gap, r)].iter().all(|t| (0..=scale.abs()).contains(&(t * scale.signum())));
        }
        let holds = |(from, to): (Point, Point), point: Point| cross(vector(from, to), vector(from, point)) == 0 && within_box(point, from, to);
        holds(a, b.0) || holds(a, b.1) || holds(b, a.0) || holds(b, a.1)
    }

    proptest! {
        #[test]
        fn intersection_matches_solving_the_lines_at_every_scale(ends in prop::array::uniform4((-8i64..=8, -8i64..=8))) {
            let [a0, a1, b0, b1] = ends.map(|(x, y)| p(x, y));
            let expected = segments_meet((a0, a1), (b0, b1));
            prop_assert_eq!(segments_intersect((a0, a1), (b0, b1)), Ok(expected));
            // Up to the coordinate limits, where products need more than 127 bits.
            let [a0, a1, b0, b1] = ends.map(|(x, y)| p(x * (i64::MAX / 8), y * (i64::MAX / 8)));
            prop_assert_eq!(segments_intersect((a0, a1), (b0, b1)), Ok(expected));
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
