//! Exact integer helpers shared by the geometry operations.
//!
//! Coordinates are `i64`. Differences of two coordinates need 65 bits and products of two
//! differences need up to 130, so everything widens to `i128` and every multiplication is checked.
//! [`turn`] needs only the sign of a difference of products, which is exact for every input.

use std::cmp::Ordering;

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
/// counter-clockwise, zero when the three points are collinear. The tests compare [`turn`] and areas with it.
#[cfg(test)]
pub(crate) fn cross(what: &'static str, o: Point, a: Point, b: Point) -> Result<i128> {
    let (ax, ay) = delta(o, a);
    let (bx, by) = delta(o, b);
    mul(what, ax, by)?.checked_sub(mul(what, ay, bx)?).ok_or(Refusal::overflow(what))
}

/// Which way `o -> a -> b` turns: `Greater` counter-clockwise, `Less` clockwise and `Equal` when the
/// three points are collinear. This is the sign of the triangle's area, and it can't overflow: a coordinate
/// difference has a magnitude of at most `2^64 - 1`, so the magnitude of each product fits `u128`.
pub(crate) fn turn(o: Point, a: Point, b: Point) -> Ordering {
    // (p.x - o.x) * (q.y - o.y) as a sign and a magnitude. The magnitude is 0 when the sign is.
    let product = |p: Point, q: Point| {
        let sign = delta(o, p).0.signum() * delta(o, q).1.signum();
        (sign, u128::from(p.x.abs_diff(o.x)) * u128::from(q.y.abs_diff(o.y)))
    };
    let (left, right) = (product(a, b), product(b, a));
    left.0.cmp(&right.0).then_with(|| if left.0 < 0 { right.1.cmp(&left.1) } else { left.1.cmp(&right.1) })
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
pub(crate) fn on_segment(p: Point, a: Point, b: Point) -> bool {
    turn(a, b, p) == Ordering::Equal && within_box(p, a, b)
}

#[cfg(test)]
mod tests {
    use proptest::prelude::*;

    use super::*;

    const LO: i64 = i64::MIN;
    const HI: i64 = i64::MAX;

    const fn p(x: i64, y: i64) -> Point {
        Point { x, y }
    }

    /// The products reach `(2^64 - 1)^2`, where [`cross`] has to refuse.
    #[test]
    fn turns_are_exact_across_the_whole_range() {
        let (low, high) = (p(LO, LO), p(HI, HI));
        assert!(cross("test", low, p(HI, LO), high).is_err());
        assert_eq!(turn(low, p(HI, LO), high), Ordering::Greater);
        assert_eq!(turn(low, high, p(HI - 1, HI)), Ordering::Greater);
        assert_eq!(turn(low, high, p(HI, HI - 1)), Ordering::Less);
        assert_eq!(turn(low, high, p(0, 0)), Ordering::Equal);
        assert_eq!(turn(p(LO, HI), p(HI, LO), p(0, -1)), Ordering::Equal);
        assert_eq!(turn(p(LO, HI), p(HI, LO), p(0, 0)), Ordering::Greater);
        assert_eq!(turn(p(LO, HI), p(HI, LO), p(-1, -1)), Ordering::Less);
    }

    proptest! {
        #[test]
        fn a_turn_is_the_sign_of_the_cross_product(points in prop::array::uniform3((any::<i64>(), any::<i64>())), shift in 0u32..63) {
            let [o, a, b] = points.map(|(x, y)| p(x >> shift, y >> shift));
            if let Ok(area) = cross("test", o, a, b) {
                prop_assert_eq!(turn(o, a, b), area.cmp(&0));
            }
            prop_assert_eq!(turn(a, b, o), turn(o, a, b));
            prop_assert_eq!(turn(o, b, a), turn(o, a, b).reverse());
        }
    }
}
