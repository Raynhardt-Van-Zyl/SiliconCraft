//! Simple polygons: measurements, predicates and the canonical form (DESIGN_SPEC.md §7).

use std::cmp::Ordering;

use crate::arith::{delta, on_segment, turn};
use crate::segment::segments_intersect;
use crate::{AngleClass, Point, Polygon, Rect, Refusal, Result, Transform};

mod contact;

/// The polygon's vertices with consecutive repeats removed, including a last point equal to the first.
pub(crate) fn without_repeats(points: &[Point]) -> Vec<Point> {
    let mut out: Vec<Point> = Vec::with_capacity(points.len());
    for &point in points {
        if out.last() != Some(&point) {
            out.push(point);
        }
    }
    while out.len() > 1 && out.first() == out.last() {
        out.pop();
    }
    out
}

/// The vertex before and after index `i`, wrapping around.
pub(crate) fn neighbours(points: &[Point], i: usize) -> (Point, Point) {
    let n = points.len();
    (points[(i + n - 1) % n], points[(i + 1) % n])
}

/// Whether an edge runs back over the one before it. The points have no consecutive repeats.
fn doubles_back(points: &[Point]) -> bool {
    points.iter().enumerate().any(|(i, &vertex)| {
        let (before, after) = neighbours(points, i);
        let direction = |point: Point| (point.x.cmp(&vertex.x), point.y.cmp(&vertex.y));
        direction(before) == direction(after) && turn(vertex, before, after) == Ordering::Equal
    })
}

/// The polygon's edges as (start, end) pairs, closing back to the first vertex.
pub(crate) fn edges(points: &[Point]) -> impl Iterator<Item = (Point, Point)> + '_ {
    points.iter().enumerate().map(|(i, &start)| (start, points[(i + 1) % points.len()]))
}

/// Start a polygon at its lowest, then leftmost vertex.
pub(crate) fn rotate_to_lowest_vertex(points: &mut [Point]) {
    let start = points.iter().enumerate().min_by_key(|(_, p)| (p.y, p.x)).map_or(0, |(i, _)| i);
    points.rotate_left(start);
}

/// Order a simple polygon without repeated or collinear vertices counter-clockwise from its lowest,
/// then leftmost vertex. That vertex is an extreme point, so the turn there gives the winding
/// without measuring an area that may not fit.
fn wind_from_lowest_vertex(points: &mut [Point]) {
    rotate_to_lowest_vertex(points);
    if let (&[first, second, ..], Some(&last)) = (&*points, points.last())
        && turn(first, second, last) == Ordering::Less
    {
        points.reverse();
        rotate_to_lowest_vertex(points);
    }
}

/// The corners of a simple polygon in canonical order: counter-clockwise from the lowest, then
/// leftmost, with repeated and collinear vertices left out. Other boundaries are refused.
pub(crate) fn simple_corners(what: &'static str, polygon: &Polygon) -> Result<Polygon> {
    if !polygon.is_simple()? {
        return Err(Refusal::invalid(what, "the polygon needs a simple boundary enclosing a nonzero area"));
    }
    // A simple boundary never doubles back, so a collinear vertex is a straight subdivision and
    // removing it turns no other vertex.
    let points = without_repeats(&polygon.points);
    let is_corner = |i: usize| {
        let (before, after) = neighbours(&points, i);
        turn(points[i], before, after) != Ordering::Equal
    };
    let mut corners: Vec<Point> = points.iter().enumerate().filter(|&(i, _)| is_corner(i)).map(|(_, &point)| point).collect();
    wind_from_lowest_vertex(&mut corners);
    Ok(Polygon { points: corners })
}

fn at_least_three(what: &'static str, polygon: &Polygon) -> Result<()> {
    if polygon.points.len() < 3 {
        return Err(Refusal::invalid(what, format!("a polygon needs at least three points, not {}", polygon.points.len())));
    }
    Ok(())
}

impl Polygon {
    /// Twice the signed area, exact in i128 (positive when counter-clockwise). Twice, so that it
    /// stays an integer for any-angle polygons. A final area outside i128 returns [`Refusal::Overflow`].
    pub fn signed_area2(&self) -> Result<i128> {
        const WHAT: &str = "geometry::Polygon::signed_area2";
        // The exact partial sum is low + carry * 2^128. There can be at most one carry per edge,
        // and the number of vertices in a Vec<Point> is bounded by isize::MAX.
        let mut low = 0i128;
        let mut carry = 0isize;
        for (a, b) in edges(&self.points) {
            // Each product is at most 2^126 and strictly above -2^126, so the difference fits.
            let term = i128::from(a.x) * i128::from(b.y) - i128::from(a.y) * i128::from(b.x);
            let (next, overflow) = low.overflowing_add(term);
            if overflow {
                carry += if term < 0 { -1 } else { 1 };
            }
            low = next;
        }
        // A nonzero carry puts the sum outside the signed range of the low word.
        if carry == 0 { Ok(low) } else { Err(Refusal::overflow(WHAT)) }
    }

    /// The bounding box. An empty polygon has none and is refused.
    pub fn bounding_box(&self) -> Result<Rect> {
        let Some(&first) = self.points.first() else {
            return Err(Refusal::invalid("geometry::Polygon::bounding_box", "an empty polygon has no bounding box"));
        };
        Ok(self.points.iter().fold(Rect { min: first, max: first }, |r, &p| Rect {
            min: Point { x: r.min.x.min(p.x), y: r.min.y.min(p.y) },
            max: Point { x: r.max.x.max(p.x), y: r.max.y.max(p.y) },
        }))
    }

    /// Manhattan, 45-degree or any-angle: the most general edge decides. Zero-length edges are ignored.
    pub fn angle_class(&self) -> Result<AngleClass> {
        let mut class = AngleClass::Manhattan;
        for (a, b) in edges(&self.points) {
            let (dx, dy) = delta(a, b);
            if dx == 0 || dy == 0 {
                continue;
            }
            if dx.abs() != dy.abs() {
                return Ok(AngleClass::Any);
            }
            class = AngleClass::Diagonal45;
        }
        Ok(class)
    }

    /// Whether the polygon is simple: at least three distinct vertices, no edge crossing or touching a
    /// non-adjacent edge, and no edge doubling back over its neighbour. Repeated consecutive points
    /// are ignored; collinear points along a straight edge are allowed. Exact over the full
    /// coordinate range.
    ///
    /// For n vertices this takes O(n log n) comparisons, whatever the shape. Keeping the edges in order
    /// also moves up to O(√n) numbers in memory for each vertex, which only shows with millions of them.
    pub fn is_simple(&self) -> Result<bool> {
        let points = without_repeats(&self.points);
        if points.len() < 3 {
            return Ok(false);
        }
        Ok(!doubles_back(&points) && !contact::touches_itself(&points)?)
    }

    /// Point-in-polygon, boundary counted as inside. Exact over the full coordinate range. Needs at least three points.
    pub fn contains(&self, point: Point) -> Result<bool> {
        const WHAT: &str = "geometry::Polygon::contains";
        at_least_three(WHAT, self)?;
        let mut inside = false;
        for (a, b) in edges(&self.points) {
            if on_segment(point, a, b) {
                return Ok(true);
            }
            // Count edges crossing the horizontal ray to the right of the point, half-open in y so a
            // vertex on the ray counts once.
            if (a.y > point.y) != (b.y > point.y) {
                let on_the_left = if b.y > a.y { Ordering::Greater } else { Ordering::Less };
                if turn(a, b, point) == on_the_left {
                    inside = !inside;
                }
            }
        }
        Ok(inside)
    }

    /// Canonical form: counter-clockwise, no repeated or collinear points, lowest then leftmost vertex
    /// first. Two equal shapes normalise to identical vertex lists (deterministic output, §3).
    ///
    /// Collinear vertices are dropped, which also removes zero-width spikes. A polygon that is not
    /// simple after that, or has fewer than three vertices left, is refused.
    ///
    /// Each pass over the boundary shortens a spike by one vertex, so one that retraces many vertices
    /// takes quadratic time. Without such spikes the time is that of [`Self::is_simple`].
    pub fn normalized(&self) -> Result<Polygon> {
        let mut points = without_repeats(&self.points);
        // Drop collinear vertices until none remain; each pass can expose new ones at spikes.
        loop {
            let mut kept = Vec::with_capacity(points.len());
            for (i, &vertex) in points.iter().enumerate() {
                let (before, after) = neighbours(&points, i);
                if turn(vertex, before, after) != Ordering::Equal {
                    kept.push(vertex);
                }
            }
            let kept = without_repeats(&kept);
            if kept.len() == points.len() || kept.len() < 3 {
                points = kept;
                break;
            }
            points = kept;
        }
        let candidate = Polygon { points };
        if candidate.points.len() < 3 || !candidate.is_simple()? {
            return Err(Refusal::invalid("geometry::Polygon::normalized", "the polygon is degenerate or self-intersecting"));
        }
        let mut points = candidate.points;
        wind_from_lowest_vertex(&mut points);
        Ok(Polygon { points })
    }

    /// The polygon under a placement transform. A mirroring transform reverses the vertex order, so a
    /// counter-clockwise polygon stays counter-clockwise.
    pub fn transformed(&self, transform: &Transform) -> Result<Polygon> {
        let mut points = self.points.iter().map(|&p| transform.apply(p)).collect::<Result<Vec<_>>>()?;
        if transform.mirror_x {
            points.reverse();
        }
        Ok(Polygon { points })
    }
}

/// Used by [`crate::min_distance_squared`]: whether two polygons share any point.
pub(crate) fn polygons_touch(a: &Polygon, b: &Polygon) -> Result<bool> {
    for ea in edges(&a.points) {
        for eb in edges(&b.points) {
            if segments_intersect(ea, eb)? {
                return Ok(true);
            }
        }
    }
    // No edges meet, so either one lies wholly inside the other or they are apart.
    match (a.points.first(), b.points.first()) {
        (Some(&pa), Some(&pb)) => Ok(b.contains(pa)? || a.contains(pb)?),
        _ => Ok(false),
    }
}

/// Used by [`crate::min_distance_squared`]: the polygon's edges.
pub(crate) fn polygon_edges(polygon: &Polygon) -> impl Iterator<Item = (Point, Point)> + '_ {
    edges(&polygon.points)
}

#[cfg(test)]
mod tests {
    use proptest::prelude::*;

    use super::*;
    use crate::Rotation;
    use crate::arith::cross;

    fn poly(points: &[(i64, i64)]) -> Polygon {
        Polygon { points: points.iter().map(|&(x, y)| Point { x, y }).collect() }
    }

    /// An L made of the rectangles (0,0)-(4,2) and (0,0)-(2,4), counter-clockwise.
    fn ell() -> Polygon {
        poly(&[(0, 0), (4, 0), (4, 2), (2, 2), (2, 4), (0, 4)])
    }

    #[test]
    fn area_is_exact_and_signed() {
        assert_eq!(ell().signed_area2(), Ok(2 * 12));
        let mut clockwise = ell();
        clockwise.points.reverse();
        assert_eq!(clockwise.signed_area2(), Ok(-2 * 12));
        // A 45-degree triangle with an odd doubled area.
        assert_eq!(poly(&[(0, 0), (1, 0), (0, 1)]).signed_area2(), Ok(1));
        // Large coordinate products cancel, leaving the area of the same small triangle.
        let far = i64::MAX - 10;
        assert_eq!(poly(&[(far, far), (far + 4, far), (far + 4, far + 3)]).signed_area2(), Ok(12));
    }

    #[test]
    fn signed_area_survives_full_range_coordinate_differences() {
        let (lo, hi) = (i64::MIN, i64::MAX);
        let mut ell = poly(&[(lo, lo), (hi, lo), (hi, hi), (hi - 2, hi), (hi - 2, lo + 2), (lo, lo + 2)]);
        let expected = 8 * ((1i128 << 64) - 2);
        for _ in 0..ell.points.len() {
            assert_eq!(ell.signed_area2(), Ok(expected));
            ell.points.rotate_left(1);
        }
        ell.points.reverse();
        for _ in 0..ell.points.len() {
            assert_eq!(ell.signed_area2(), Ok(-expected));
            ell.points.rotate_left(1);
        }
    }

    #[test]
    fn only_final_overflow_is_refused() {
        let (lo, hi) = (i64::MIN, i64::MAX);
        let overflow = Err(Refusal::overflow("geometry::Polygon::signed_area2"));
        let mut full = poly(&[(lo, lo), (hi, lo), (hi, hi), (lo, hi)]);
        assert_eq!(full.signed_area2(), overflow);
        full.points.reverse();
        assert_eq!(full.signed_area2(), overflow);

        // Traverse the full-range rectangle and retrace the entire boundary in reverse.
        let mut cancelled = poly(&[(lo, lo), (hi, lo), (hi, hi), (lo, hi), (lo, lo), (lo, hi), (hi, hi), (hi, lo)]);
        assert_eq!(cancelled.signed_area2(), Ok(0));
        cancelled.points.reverse();
        assert_eq!(cancelled.signed_area2(), Ok(0));
    }

    #[test]
    fn containment_is_exact_across_the_whole_range() {
        let (lo, hi) = (i64::MIN, i64::MAX);
        let triangle = poly(&[(lo, lo), (hi, lo), (lo, hi)]);
        for (x, y, inside) in [(lo, lo), (0, -1), (-1, -1), (hi, lo), (hi - 1, lo + 1)].map(|(x, y)| (x, y, true)).into_iter().chain([
            (0, 0, false),
            (hi, hi, false),
            (hi, lo + 1, false),
        ]) {
            assert_eq!(triangle.contains(Point { x, y }), Ok(inside), "({x}, {y})");
        }
    }

    #[test]
    fn both_signed_area_limits_are_representable() {
        // Each traversal of the triangle contributes 2^126.
        let twice = poly(&[(0, 0), (i64::MIN, 0), (0, i64::MIN), (0, 0), (i64::MIN, 0), (0, i64::MIN)]);
        assert_eq!(twice.signed_area2(), Err(Refusal::overflow("geometry::Polygon::signed_area2")));
        let mut negative = twice.clone();
        negative.points.reverse();
        assert_eq!(negative.signed_area2(), Ok(i128::MIN));

        let mut at_max = twice;
        at_max.points.extend(poly(&[(0, 0), (0, 1), (1, 0)]).points);
        assert_eq!(at_max.signed_area2(), Ok(i128::MAX));
    }

    #[test]
    fn signed_area_is_an_algebraic_measurement_of_the_boundary() {
        for points in [&[][..], &[(2, -3)], &[(2, -3), (5, 7)], &[(2, 1), (2, 6), (2, 3)]] {
            assert_eq!(poly(points).signed_area2(), Ok(0));
        }
        let crossing = poly(&[(0, 0), (4, 4), (0, 4), (3, 0)]);
        assert_eq!(crossing.signed_area2(), Ok(4));
    }

    proptest! {
        #[test]
        fn signed_area_agrees_with_triangle_fan_after_translation(
            points in prop::collection::vec((any::<i32>(), any::<i32>()), 0..20),
            high_x in any::<bool>(),
            high_y in any::<bool>(),
        ) {
            let polygon = Polygon { points: points.into_iter().map(|(x, y)| Point { x: i64::from(x), y: i64::from(y) }).collect() };
            let origin = polygon.points.first().copied().unwrap_or_default();
            let expected = edges(&polygon.points).try_fold(0, |sum, (a, b)| cross("test triangle fan", origin, a, b).map(|term| sum + term))?;
            prop_assert_eq!(polygon.signed_area2()?, expected);

            let offset = |high| if high { i64::MAX - i64::from(i32::MAX) } else { i64::MIN - i64::from(i32::MIN) };
            let transform = Transform { offset: Point { x: offset(high_x), y: offset(high_y) }, ..Transform::default() };
            let mut placed = polygon.transformed(&transform)?;
            prop_assert_eq!(placed.signed_area2()?, expected);
            placed.points.reverse();
            prop_assert_eq!(placed.signed_area2()?, -expected);
        }
    }

    #[test]
    fn bounding_box_and_empty_polygons() {
        assert_eq!(ell().bounding_box(), Ok(Rect { min: Point { x: 0, y: 0 }, max: Point { x: 4, y: 4 } }));
        assert!(matches!(Polygon::default().bounding_box(), Err(Refusal::Invalid { .. })));
    }

    #[test]
    fn the_most_general_edge_decides_the_angle_class() {
        assert_eq!(ell().angle_class(), Ok(AngleClass::Manhattan));
        assert_eq!(poly(&[(0, 0), (4, 0), (4, 2), (2, 4), (0, 4)]).angle_class(), Ok(AngleClass::Diagonal45));
        assert_eq!(poly(&[(0, 0), (4, 0), (4, 1), (0, 4)]).angle_class(), Ok(AngleClass::Any));
    }

    #[test]
    fn containment_matches_the_union_of_two_rectangles() -> Result<()> {
        let l = ell();
        let a = Rect { min: Point { x: 0, y: 0 }, max: Point { x: 4, y: 2 } };
        let b = Rect { min: Point { x: 0, y: 0 }, max: Point { x: 2, y: 4 } };
        for x in -1..=5 {
            for y in -1..=5 {
                let point = Point { x, y };
                let expected = a.contains(point)? || b.contains(point)?;
                assert_eq!(l.contains(point), Ok(expected), "{point:?}");
            }
        }
        Ok(())
    }

    #[test]
    fn containment_on_a_diagonal_boundary() {
        let triangle = poly(&[(0, 0), (4, 0), (0, 4)]);
        assert_eq!(triangle.contains(Point { x: 2, y: 2 }), Ok(true));
        assert_eq!(triangle.contains(Point { x: 3, y: 2 }), Ok(false));
        assert_eq!(triangle.contains(Point { x: 1, y: 1 }), Ok(true));
        assert!(matches!(poly(&[(0, 0), (1, 1)]).contains(Point::default()), Err(Refusal::Invalid { .. })));
    }

    #[test]
    fn simplicity() {
        assert_eq!(ell().is_simple(), Ok(true));
        assert_eq!(poly(&[(0, 0), (4, 0), (4, 0), (4, 4), (0, 4), (0, 0)]).is_simple(), Ok(true), "repeats are ignored");
        assert_eq!(poly(&[(0, 0), (2, 0), (4, 0), (4, 4), (0, 4)]).is_simple(), Ok(true), "collinear points are allowed");
        assert_eq!(poly(&[(0, 0), (4, 4), (4, 0), (0, 4)]).is_simple(), Ok(false), "bow tie");
        assert_eq!(poly(&[(0, 0), (4, 0), (6, 0), (4, 0), (4, 4), (0, 4)]).is_simple(), Ok(false), "spike");
        assert_eq!(poly(&[(0, 0), (2, 0), (4, 0)]).is_simple(), Ok(false), "no area");
        assert_eq!(poly(&[(0, 0), (2, 2), (4, 0), (4, 4), (2, 2), (0, 4)]).is_simple(), Ok(false), "touches itself at a vertex");
        assert_eq!(poly(&[(0, 0), (4, 0)]).is_simple(), Ok(false));
    }

    #[test]
    fn equal_shapes_normalise_identically() {
        let canonical = ell().normalized();
        assert_eq!(canonical.as_ref().map(|p| p.points.first().copied()), Ok(Some(Point { x: 0, y: 0 })));
        // Clockwise, started elsewhere, with a repeat, a collinear point and a closing point.
        let messy = poly(&[(2, 4), (2, 2), (3, 2), (4, 2), (4, 0), (4, 0), (0, 0), (0, 4), (2, 4)]);
        assert_eq!(messy.normalized(), canonical);
        let spiky = poly(&[(0, 0), (4, 0), (6, 0), (4, 0), (4, 2), (2, 2), (2, 4), (0, 4)]);
        assert_eq!(spiky.normalized(), canonical);
        assert!(matches!(poly(&[(0, 0), (4, 4), (4, 0), (0, 4)]).normalized(), Err(Refusal::Invalid { .. })));
        assert!(matches!(poly(&[(0, 0), (2, 0), (4, 0)]).normalized(), Err(Refusal::Invalid { .. })));
    }

    #[test]
    fn sloped_polygons_are_checked_and_normalised_over_the_full_range() {
        let (lo, hi) = (i64::MIN, i64::MAX);
        let kite = [(lo, lo), (hi, hi - 1), (hi, hi), (lo, hi)];
        assert_eq!(poly(&kite).is_simple(), Ok(true));
        assert_eq!(poly(&[(lo, lo), (hi, hi), (hi, lo), (lo, hi)]).is_simple(), Ok(false), "bow tie");
        assert_eq!(poly(&[(lo, lo), (0, 0), (hi, hi)]).is_simple(), Ok(false), "no area");
        let clockwise = poly(&[(hi, hi), (hi, hi - 1), (0, 0), (lo, lo), (lo, hi)]);
        assert_eq!(clockwise.normalized().map(|polygon| polygon.points.len()), Ok(5), "(0, 0) is just off the long edge");
        assert_eq!(poly(&[kite[3], kite[2], kite[1], kite[0]]).normalized(), Ok(poly(&kite)));
    }

    #[test]
    fn transforms_keep_area_and_orientation() {
        for mirror_x in [false, true] {
            for turns in 0..4 {
                let t = Transform { mirror_x, rotation: Rotation::from_quarter_turns(turns), offset: Point { x: 9, y: -5 } };
                let moved = ell().transformed(&t);
                assert_eq!(moved.and_then(|p| p.signed_area2()), Ok(24), "{t:?}");
            }
        }
    }
}
