//! Manhattan placement transforms (DESIGN_SPEC.md §7).
//!
//! A transform maps `p` to `R(rotation) * M^mirror_x * p + offset`, where `M` mirrors about the
//! x axis. The algebra, used by [`Transform::compose`] and [`Transform::inverse`]:
//! `M * R(a) = R(-a) * M`, and both `M` and `R(a)` are exact on integers.

use crate::arith::coord;
use crate::{Point, Refusal, Result, Rotation, Transform};

impl Rotation {
    /// Counter-clockwise quarter turns, 0 to 3.
    pub const fn quarter_turns(self) -> u8 {
        match self {
            Rotation::R0 => 0,
            Rotation::R90 => 1,
            Rotation::R180 => 2,
            Rotation::R270 => 3,
        }
    }

    /// The rotation of `turns` counter-clockwise quarter turns, taken modulo 4.
    pub const fn from_quarter_turns(turns: u8) -> Rotation {
        match turns % 4 {
            0 => Rotation::R0,
            1 => Rotation::R90,
            2 => Rotation::R180,
            _ => Rotation::R270,
        }
    }
}

impl Transform {
    /// The mirror and rotation applied to `point`, without the offset, exact in `i128`.
    fn linear(&self, point: Point) -> (i128, i128) {
        let x = i128::from(point.x);
        let y = if self.mirror_x { -i128::from(point.y) } else { i128::from(point.y) };
        match self.rotation {
            Rotation::R0 => (x, y),
            Rotation::R90 => (-y, x),
            Rotation::R180 => (-x, -y),
            Rotation::R270 => (y, -x),
        }
    }

    /// Apply the transform to a point. A result outside the coordinate range is refused.
    pub fn apply(&self, point: Point) -> Result<Point> {
        const WHAT: &str = "geometry::Transform::apply";
        let (x, y) = self.linear(point);
        Ok(Point { x: coord(WHAT, x + i128::from(self.offset.x))?, y: coord(WHAT, y + i128::from(self.offset.y))? })
    }

    /// This transform followed by `then`, as one transform (hierarchy flattening):
    /// `self.compose(then).apply(p) == then.apply(self.apply(p))`.
    pub fn compose(&self, then: &Transform) -> Result<Transform> {
        let own = self.rotation.quarter_turns();
        // Mirroring after a rotation reverses that rotation's direction.
        let own = if then.mirror_x { 4 - own } else { own };
        Ok(Transform {
            mirror_x: self.mirror_x != then.mirror_x,
            rotation: Rotation::from_quarter_turns(then.rotation.quarter_turns() + own),
            offset: then.apply(self.offset).map_err(|_| Refusal::overflow("geometry::Transform::compose"))?,
        })
    }

    /// The inverse transform: `self.inverse().apply(self.apply(p)) == p`.
    pub fn inverse(&self) -> Result<Transform> {
        const WHAT: &str = "geometry::Transform::inverse";
        // (R(a) M)^-1 = M R(-a) = R(a) M, and R(a)^-1 = R(-a).
        let turns = self.rotation.quarter_turns();
        let linear = Transform {
            mirror_x: self.mirror_x,
            rotation: Rotation::from_quarter_turns(if self.mirror_x { turns } else { 4 - turns }),
            offset: Point::default(),
        };
        let (x, y) = linear.linear(self.offset);
        Ok(Transform { offset: Point { x: coord(WHAT, -x)?, y: coord(WHAT, -y)? }, ..linear })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const fn p(x: i64, y: i64) -> Point {
        Point { x, y }
    }

    /// All eight Manhattan orientations, each with a non-trivial offset.
    fn all_transforms() -> Vec<Transform> {
        let mut all = Vec::new();
        for mirror_x in [false, true] {
            for turns in 0..4 {
                all.push(Transform { mirror_x, rotation: Rotation::from_quarter_turns(turns), offset: p(7, -3) });
            }
        }
        all
    }

    const SAMPLES: [Point; 4] = [p(0, 0), p(1, 0), p(3, 5), p(-11, 2)];

    #[test]
    fn known_orientations() {
        let at = |mirror_x, rotation| Transform { mirror_x, rotation, offset: p(0, 0) };
        assert_eq!(at(false, Rotation::R90).apply(p(1, 0)), Ok(p(0, 1)));
        assert_eq!(at(false, Rotation::R270).apply(p(1, 0)), Ok(p(0, -1)));
        assert_eq!(at(true, Rotation::R0).apply(p(1, 2)), Ok(p(1, -2)));
        // GDSII order: mirror first, then rotate.
        assert_eq!(at(true, Rotation::R90).apply(p(1, 2)), Ok(p(2, 1)));
        assert_eq!(Transform::default().apply(p(4, 5)), Ok(p(4, 5)));
    }

    #[test]
    fn composition_matches_applying_in_turn() -> Result<()> {
        for a in all_transforms() {
            for b in all_transforms() {
                let b = Transform { offset: p(-2, 9), ..b };
                let ab = a.compose(&b)?;
                for s in SAMPLES {
                    assert_eq!(ab.apply(s)?, b.apply(a.apply(s)?)?, "{a:?} then {b:?} at {s:?}");
                }
            }
        }
        Ok(())
    }

    #[test]
    fn the_inverse_undoes_the_transform() -> Result<()> {
        for t in all_transforms() {
            let inverse = t.inverse()?;
            assert_eq!(t.compose(&inverse)?, Transform::default(), "{t:?}");
            assert_eq!(inverse.compose(&t)?, Transform::default(), "{t:?}");
            for s in SAMPLES {
                assert_eq!(inverse.apply(t.apply(s)?)?, s, "{t:?} at {s:?}");
            }
        }
        Ok(())
    }

    #[test]
    fn leaving_the_coordinate_range_is_refused() {
        let flip = Transform { rotation: Rotation::R180, ..Transform::default() };
        assert_eq!(flip.apply(p(i64::MIN, 0)), Err(Refusal::overflow("geometry::Transform::apply")));
        let shift = Transform { offset: p(1, 0), ..Transform::default() };
        assert_eq!(shift.apply(p(i64::MAX, 0)), Err(Refusal::overflow("geometry::Transform::apply")));
        // Negating i64::MIN does not fit, but adding the offset back brings it in range.
        let back = Transform { rotation: Rotation::R180, offset: p(-1, 0), ..Transform::default() };
        assert_eq!(back.apply(p(i64::MIN, 0)), Ok(p(i64::MAX, 0)));
    }
}
