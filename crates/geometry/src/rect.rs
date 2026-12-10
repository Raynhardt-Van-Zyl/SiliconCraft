//! Axis-aligned rectangles (DESIGN_SPEC.md §7).

use crate::arith::{delta, mul};
use crate::{Point, Polygon, Rect, Refusal, Result};

impl Rect {
    /// The rectangle spanning two opposite corners, in either order.
    pub fn from_corners(a: Point, b: Point) -> Rect {
        Rect { min: Point { x: a.x.min(b.x), y: a.y.min(b.y) }, max: Point { x: a.x.max(b.x), y: a.y.max(b.y) } }
    }

    /// Refuses a rectangle whose `min` is not below and left of its `max`.
    fn checked(&self, what: &'static str) -> Result<&Rect> {
        if self.min.x > self.max.x || self.min.y > self.max.y {
            return Err(Refusal::invalid(what, format!("inverted rectangle: min {:?} is not at or below-left of max {:?}", self.min, self.max)));
        }
        Ok(self)
    }

    /// The rectangle's area in square nanometres, exact.
    pub fn area(&self) -> Result<i128> {
        const WHAT: &str = "geometry::Rect::area";
        self.checked(WHAT)?;
        let (width, height) = delta(self.min, self.max);
        mul(WHAT, width, height)
    }

    /// Whether the two rectangles overlap or touch.
    pub fn intersects(&self, other: &Rect) -> Result<bool> {
        const WHAT: &str = "geometry::Rect::intersects";
        let (a, b) = (self.checked(WHAT)?, other.checked(WHAT)?);
        Ok(a.min.x <= b.max.x && b.min.x <= a.max.x && a.min.y <= b.max.y && b.min.y <= a.max.y)
    }

    /// The smallest rectangle containing both.
    pub fn union(&self, other: &Rect) -> Result<Rect> {
        const WHAT: &str = "geometry::Rect::union";
        let (a, b) = (self.checked(WHAT)?, other.checked(WHAT)?);
        Ok(Rect { min: Point { x: a.min.x.min(b.min.x), y: a.min.y.min(b.min.y) }, max: Point { x: a.max.x.max(b.max.x), y: a.max.y.max(b.max.y) } })
    }

    /// Whether the point is inside or on the boundary.
    pub fn contains(&self, point: Point) -> Result<bool> {
        let r = self.checked("geometry::Rect::contains")?;
        Ok(r.min.x <= point.x && point.x <= r.max.x && r.min.y <= point.y && point.y <= r.max.y)
    }

    /// The rectangle as a four-point polygon, counter-clockwise from `min`. A rectangle with no
    /// width or no height is not a polygon and is refused.
    pub fn to_polygon(&self) -> Result<Polygon> {
        const WHAT: &str = "geometry::Rect::to_polygon";
        let r = self.checked(WHAT)?;
        if r.min.x == r.max.x || r.min.y == r.max.y {
            return Err(Refusal::invalid(WHAT, "a rectangle with zero width or height has no polygon"));
        }
        Ok(Polygon { points: vec![r.min, Point { x: r.max.x, y: r.min.y }, r.max, Point { x: r.min.x, y: r.max.y }] })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rect(x0: i64, y0: i64, x1: i64, y1: i64) -> Rect {
        Rect { min: Point { x: x0, y: y0 }, max: Point { x: x1, y: y1 } }
    }

    #[test]
    fn corners_in_any_order_give_the_same_rectangle() {
        let a = Point { x: 5, y: -2 };
        let b = Point { x: -1, y: 7 };
        assert_eq!(Rect::from_corners(a, b), rect(-1, -2, 5, 7));
        assert_eq!(Rect::from_corners(b, a), rect(-1, -2, 5, 7));
    }

    #[test]
    fn area_is_exact_and_refuses_overflow() {
        assert_eq!(rect(-1, -2, 5, 7).area(), Ok(54));
        assert_eq!(rect(0, 0, 0, 9).area(), Ok(0));
        // A full-range rectangle is (2^64 - 1)^2 square nanometres: more than i128 holds.
        assert_eq!(rect(i64::MIN, i64::MIN, i64::MAX, i64::MAX).area(), Err(Refusal::overflow("geometry::Rect::area")));
    }

    #[test]
    fn an_inverted_rectangle_is_refused_everywhere() {
        let bad = rect(5, 0, 0, 5);
        assert!(matches!(bad.area(), Err(Refusal::Invalid { .. })));
        assert!(matches!(bad.contains(Point::default()), Err(Refusal::Invalid { .. })));
        assert!(matches!(rect(0, 0, 1, 1).intersects(&bad), Err(Refusal::Invalid { .. })));
        assert!(matches!(bad.to_polygon(), Err(Refusal::Invalid { .. })));
    }

    #[test]
    fn touching_rectangles_intersect() {
        let a = rect(0, 0, 10, 10);
        assert_eq!(a.intersects(&rect(10, 10, 20, 20)), Ok(true));
        assert_eq!(a.intersects(&rect(5, -5, 6, 0)), Ok(true));
        assert_eq!(a.intersects(&rect(11, 0, 20, 10)), Ok(false));
        assert_eq!(a.intersects(&rect(0, 11, 10, 20)), Ok(false));
    }

    #[test]
    fn union_and_containment() {
        assert_eq!(rect(0, 0, 1, 1).union(&rect(-3, 4, -2, 5)), Ok(rect(-3, 0, 1, 5)));
        let a = rect(0, 0, 10, 10);
        assert_eq!(a.contains(Point { x: 10, y: 0 }), Ok(true));
        assert_eq!(a.contains(Point { x: 11, y: 0 }), Ok(false));
    }

    #[test]
    fn the_polygon_is_counter_clockwise_with_the_same_area() {
        let r = rect(-1, -2, 5, 7);
        let polygon = r.to_polygon();
        assert_eq!(polygon.as_ref().map(|p| p.points.len()), Ok(4));
        assert_eq!(polygon.and_then(|p| p.signed_area2()), Ok(2 * 54));
        assert!(matches!(rect(0, 0, 0, 5).to_polygon(), Err(Refusal::Invalid { .. })));
    }
}
