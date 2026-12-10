//! Wires (DESIGN_SPEC.md §7).

use crate::arith::{add, coord, delta};
use crate::{Path, Refusal, Result};

impl Path {
    /// The centreline length in nanometres. Non-Manhattan segments are refused until lengths are
    /// defined for them (a diagonal's length is irrational).
    pub fn length(&self) -> Result<i64> {
        const WHAT: &str = "geometry::Path::length";
        let mut total = 0i128;
        for pair in self.points.windows(2) {
            let (dx, dy) = delta(pair[0], pair[1]);
            if dx != 0 && dy != 0 {
                return Err(Refusal::unsupported(WHAT, format!("non-Manhattan segment from {:?} to {:?}", pair[0], pair[1])));
            }
            total = add(WHAT, total, dx.abs() + dy.abs())?;
        }
        coord(WHAT, total)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{PathEnd, Point};

    fn path(points: &[(i64, i64)]) -> Path {
        Path { points: points.iter().map(|&(x, y)| Point { x, y }).collect(), width: 100, end: PathEnd::Flush }
    }

    #[test]
    fn manhattan_length() {
        assert_eq!(path(&[(0, 0), (500, 0), (500, -300), (-100, -300)]).length(), Ok(1400));
        assert_eq!(path(&[(7, 7)]).length(), Ok(0));
        assert_eq!(path(&[]).length(), Ok(0));
    }

    #[test]
    fn diagonals_and_overflow_are_refused() {
        assert!(matches!(path(&[(0, 0), (3, 4)]).length(), Err(Refusal::Unsupported { .. })));
        assert_eq!(path(&[(i64::MIN, 0), (i64::MAX, 0)]).length(), Err(Refusal::overflow("geometry::Path::length")));
    }
}
