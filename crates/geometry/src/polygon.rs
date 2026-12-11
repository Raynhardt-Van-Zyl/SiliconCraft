//! Simple polygons: measurements, predicates and the canonical form (DESIGN_SPEC.md §7).
//!
//! The simplicity check is a brute-force O(n²) edge comparison. It is exact, which is what M0
//! needs; a sweep-line check belongs with the boolean operations.

use crate::arith::{add, cross, delta, dot, on_segment};
use crate::segment::segments_intersect;
use crate::{AngleClass, Point, Polygon, Rect, Refusal, Result, Transform};

/// The polygon's vertices with consecutive repeats removed, including a last point equal to the first.
fn without_repeats(points: &[Point]) -> Vec<Point> {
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
fn neighbours(points: &[Point], i: usize) -> (Point, Point) {
    let n = points.len();
    (points[(i + n - 1) % n], points[(i + 1) % n])
}

/// The polygon's edges as (start, end) pairs, closing back to the first vertex.
fn edges(points: &[Point]) -> impl Iterator<Item = (Point, Point)> + '_ {
    points.iter().enumerate().map(|(i, &start)| (start, points[(i + 1) % points.len()]))
}

/// Start a polygon at its lowest, then leftmost vertex.
pub(crate) fn rotate_to_lowest_vertex(points: &mut [Point]) {
    let start = points.iter().enumerate().min_by_key(|(_, p)| (p.y, p.x)).map_or(0, |(i, _)| i);
    points.rotate_left(start);
}

fn at_least_three(what: &'static str, polygon: &Polygon) -> Result<()> {
    if polygon.points.len() < 3 {
        return Err(Refusal::invalid(what, format!("a polygon needs at least three points, not {}", polygon.points.len())));
    }
    Ok(())
}

impl Polygon {
    /// Twice the signed area, exact in i128 (positive when counter-clockwise). Twice, so that it
    /// stays an integer for any-angle polygons.
    pub fn signed_area2(&self) -> Result<i128> {
        const WHAT: &str = "geometry::Polygon::signed_area2";
        let Some(&origin) = self.points.first() else {
            return Ok(0);
        };
        // Fan triangles from the first vertex: the terms stay small for polygons far from the origin.
        let mut sum = 0i128;
        for (a, b) in edges(&self.points) {
            sum = add(WHAT, sum, cross(WHAT, origin, a, b)?)?;
        }
        Ok(sum)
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
    /// are ignored; collinear points along a straight edge are allowed.
    pub fn is_simple(&self) -> Result<bool> {
        const WHAT: &str = "geometry::Polygon::is_simple";
        let points = without_repeats(&self.points);
        let n = points.len();
        if n < 3 {
            return Ok(false);
        }
        let manhattan = edges(&points).all(|(a, b)| a.x == b.x || a.y == b.y);
        // Adjacent edges share a vertex; they overlap if the path doubles back there.
        for (i, &vertex) in points.iter().enumerate() {
            let (before, after) = neighbours(&points, i);
            let retraces = if manhattan {
                let direction = |point: Point| (point.x.cmp(&vertex.x), point.y.cmp(&vertex.y));
                direction(before) == direction(after)
            } else {
                cross(WHAT, vertex, before, after)? == 0 && dot(WHAT, vertex, before, after)? > 0
            };
            if retraces {
                return Ok(false);
            }
        }
        for i in 0..n {
            // Edge i and edge j are adjacent when j is the next edge, or when i is the first and j the last.
            for j in i + 2..n {
                if i == 0 && j == n - 1 {
                    continue;
                }
                let a = (points[i], points[(i + 1) % n]);
                let b = (points[j], points[(j + 1) % n]);
                // An axis-aligned segment fills its bounding rectangle, even at coordinate limits.
                let intersects =
                    if manhattan { Rect::from_corners(a.0, a.1).intersects(&Rect::from_corners(b.0, b.1))? } else { segments_intersect(a, b)? };
                if intersects {
                    return Ok(false);
                }
            }
        }
        Ok(true)
    }

    /// Point-in-polygon, boundary counted as inside. Exact integer arithmetic. Needs at least three points.
    pub fn contains(&self, point: Point) -> Result<bool> {
        const WHAT: &str = "geometry::Polygon::contains";
        at_least_three(WHAT, self)?;
        let mut inside = false;
        for (a, b) in edges(&self.points) {
            if on_segment(WHAT, point, a, b)? {
                return Ok(true);
            }
            // Count edges crossing the horizontal ray to the right of the point, half-open in y so a
            // vertex on the ray counts once.
            if (a.y > point.y) != (b.y > point.y) {
                let side = cross(WHAT, a, b, point)?;
                let upward = b.y > a.y;
                if (upward && side > 0) || (!upward && side < 0) {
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
    pub fn normalized(&self) -> Result<Polygon> {
        const WHAT: &str = "geometry::Polygon::normalized";
        let mut points = without_repeats(&self.points);
        // Drop collinear vertices until none remain; each pass can expose new ones at spikes.
        loop {
            let mut kept = Vec::with_capacity(points.len());
            for (i, &vertex) in points.iter().enumerate() {
                let (before, after) = neighbours(&points, i);
                if cross(WHAT, vertex, before, after)? != 0 {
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
            return Err(Refusal::invalid(WHAT, "the polygon is degenerate or self-intersecting"));
        }
        let mut points = candidate.points;
        if (Polygon { points: points.clone() }).signed_area2()? < 0 {
            points.reverse();
        }
        rotate_to_lowest_vertex(&mut points);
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
    use super::*;
    use crate::Rotation;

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
        // Far from the origin the fan from the first vertex keeps the terms small.
        let far = i64::MAX - 10;
        assert_eq!(poly(&[(far, far), (far + 4, far), (far + 4, far + 3)]).signed_area2(), Ok(12));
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
