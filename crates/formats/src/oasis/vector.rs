use super::WHAT;
use crate::{Refusal, Result};

/// A position or a displacement, in steps of the grid of a file.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(super) struct Vector {
    pub(super) x: i128,
    pub(super) y: i128,
}

impl Vector {
    /// The displacement of a length in one of eight directions: first along the axes, then between them.
    pub(super) fn towards(direction: u128, length: i128) -> Self {
        let (x, y) = match direction {
            0 => (length, 0),
            1 => (0, length),
            2 => (-length, 0),
            3 => (0, -length),
            4 => (length, length),
            5 => (-length, length),
            6 => (-length, -length),
            _ => (length, -length),
        };
        Self { x, y }
    }

    /// The direction and the length, if this goes in one of the eight directions.
    pub(super) fn directed(self) -> Option<(u128, u128)> {
        let (x, y) = (self.x, self.y);
        let direction = match () {
            () if y == 0 => 2 * u128::from(x < 0),
            () if x == 0 => 1 + 2 * u128::from(y < 0),
            () if x == y => 4 + 2 * u128::from(x < 0),
            () if x.checked_neg() == Some(y) => 5 + 2 * u128::from(x > 0),
            () => return None,
        };
        Some((direction, x.unsigned_abs().max(y.unsigned_abs())))
    }

    pub(super) fn plus(self, other: Self) -> Result<Self> {
        let sum = |a: i128, b: i128| a.checked_add(b).ok_or(Refusal::overflow(WHAT));
        Ok(Self { x: sum(self.x, other.x)?, y: sum(self.y, other.y)? })
    }

    pub(super) fn times(self, factor: i128) -> Result<Self> {
        let product = |a: i128| a.checked_mul(factor).ok_or(Refusal::overflow(WHAT));
        Ok(Self { x: product(self.x)?, y: product(self.y)? })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_direction_and_a_length_give_the_displacement_back() {
        let expected = [(5, 0), (0, 5), (-5, 0), (0, -5), (5, 5), (-5, 5), (-5, -5), (5, -5)];
        for (direction, (x, y)) in (0..).zip(expected) {
            let vector = Vector { x, y };
            assert_eq!(Vector::towards(direction, 5), vector);
            assert_eq!(vector.directed(), Some((direction, 5)));
        }
        assert_eq!(Vector::default().directed(), Some((0, 0)));
        assert_eq!(Vector { x: 2, y: 1 }.directed(), None);
        assert_eq!(Vector { x: i128::MIN, y: 1 }.directed(), None);
    }
}
