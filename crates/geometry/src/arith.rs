//! Exact integer helpers shared by the geometry operations.
//!
//! Coordinates are `i64`. Differences of two coordinates need 65 bits and products of two
//! differences need up to 130, so everything widens to `i128` and every multiplication is checked.

use crate::{Coord, Point, Refusal, Result};

/// `a * b`, or an overflow refusal naming `what`.
pub(crate) fn mul(what: &'static str, a: i128, b: i128) -> Result<i128> {
    a.checked_mul(b).ok_or(Refusal::overflow(what))
}

/// `a + b`, or an overflow refusal naming `what`.
pub(crate) fn add(what: &'static str, a: i128, b: i128) -> Result<i128> {
    a.checked_add(b).ok_or(Refusal::overflow(what))
}

/// Narrow an exact intermediate back to a coordinate, refusing if it does not fit.
pub(crate) fn coord(what: &'static str, value: i128) -> Result<Coord> {
    Coord::try_from(value).map_err(|_| Refusal::overflow(what))
}

/// `b - a` per axis, widened.
pub(crate) fn delta(a: Point, b: Point) -> (i128, i128) {
    (i128::from(b.x) - i128::from(a.x), i128::from(b.y) - i128::from(a.y))
}

/// Twice the signed area of the triangle `o, a, b`: positive when `o -> a -> b` turns
/// counter-clockwise, zero when the three points are collinear.
pub(crate) fn cross(what: &'static str, o: Point, a: Point, b: Point) -> Result<i128> {
    let (ax, ay) = delta(o, a);
    let (bx, by) = delta(o, b);
    mul(what, ax, by)?.checked_sub(mul(what, ay, bx)?).ok_or(Refusal::overflow(what))
}

/// The dot product of `a - o` and `b - o`.
pub(crate) fn dot(what: &'static str, o: Point, a: Point, b: Point) -> Result<i128> {
    let (ax, ay) = delta(o, a);
    let (bx, by) = delta(o, b);
    add(what, mul(what, ax, bx)?, mul(what, ay, by)?)
}

/// The squared distance between two points.
pub(crate) fn distance_squared(what: &'static str, a: Point, b: Point) -> Result<i128> {
    let (dx, dy) = delta(a, b);
    add(what, mul(what, dx, dx)?, mul(what, dy, dy)?)
}

/// Whether `p`, already known to be collinear with `a` and `b`, lies between them (inclusive).
pub(crate) fn within_box(p: Point, a: Point, b: Point) -> bool {
    a.x.min(b.x) <= p.x && p.x <= a.x.max(b.x) && a.y.min(b.y) <= p.y && p.y <= a.y.max(b.y)
}

/// Whether `p` lies on the closed segment `a`-`b`.
pub(crate) fn on_segment(what: &'static str, p: Point, a: Point, b: Point) -> Result<bool> {
    Ok(cross(what, a, b, p)? == 0 && within_box(p, a, b))
}
