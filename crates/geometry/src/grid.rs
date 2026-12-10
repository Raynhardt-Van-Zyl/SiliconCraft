//! Manufacturing grid checks and checked point arithmetic (DESIGN_SPEC.md §7.1).

use crate::arith::coord;
use crate::{Coord, Point, Refusal, Result};

fn positive_grid(what: &'static str, grid: Coord) -> Result<i128> {
    if grid <= 0 {
        return Err(Refusal::invalid(what, format!("the grid must be a positive number of nanometres, not {grid}")));
    }
    Ok(i128::from(grid))
}

/// Whether a point lies on the manufacturing grid. The grid must be positive.
pub fn is_on_grid(point: Point, grid: Coord) -> Result<bool> {
    let grid = positive_grid("geometry::is_on_grid", grid)?;
    Ok(i128::from(point.x).rem_euclid(grid) == 0 && i128::from(point.y).rem_euclid(grid) == 0)
}

/// Snap a point to the nearest grid point; ties go away from zero. The grid must be positive.
pub fn snap_to_grid(point: Point, grid: Coord) -> Result<Point> {
    const WHAT: &str = "geometry::snap_to_grid";
    let grid = positive_grid(WHAT, grid)?;
    let snap = |value: Coord| -> Result<Coord> {
        let value = i128::from(value);
        let below = value.div_euclid(grid) * grid;
        let snapped = match (2 * (value - below)).cmp(&grid) {
            std::cmp::Ordering::Less => below,
            std::cmp::Ordering::Greater => below + grid,
            // Halfway: `below` is further from zero for negative values, `below + grid` for positive.
            std::cmp::Ordering::Equal if value < 0 => below,
            std::cmp::Ordering::Equal => below + grid,
        };
        coord(WHAT, snapped)
    };
    Ok(Point { x: snap(point.x)?, y: snap(point.y)? })
}

/// Checked addition of coordinates: overflow is a refusal, never a wrap.
pub fn checked_add(a: Point, b: Point) -> Result<Point> {
    const WHAT: &str = "geometry::checked_add";
    let add = |a: Coord, b: Coord| a.checked_add(b).ok_or(Refusal::overflow(WHAT));
    Ok(Point { x: add(a.x, b.x)?, y: add(a.y, b.y)? })
}

#[cfg(test)]
mod tests {
    use super::*;

    const fn p(x: Coord, y: Coord) -> Point {
        Point { x, y }
    }

    #[test]
    fn grid_membership_works_for_negative_coordinates() {
        assert_eq!(is_on_grid(p(10, -20), 5), Ok(true));
        assert_eq!(is_on_grid(p(-7, 0), 5), Ok(false));
        assert_eq!(is_on_grid(p(i64::MIN, 0), 2), Ok(true));
    }

    #[test]
    fn a_non_positive_grid_is_refused() {
        assert!(matches!(is_on_grid(p(0, 0), 0), Err(Refusal::Invalid { .. })));
        assert!(matches!(snap_to_grid(p(0, 0), -5), Err(Refusal::Invalid { .. })));
    }

    #[test]
    fn snapping_rounds_to_nearest_and_ties_away_from_zero() {
        assert_eq!(snap_to_grid(p(12, 13), 5), Ok(p(10, 15)));
        assert_eq!(snap_to_grid(p(-12, -13), 5), Ok(p(-10, -15)));
        assert_eq!(snap_to_grid(p(5, -5), 10), Ok(p(10, -10)));
        assert_eq!(snap_to_grid(p(15, -15), 10), Ok(p(20, -20)));
        assert_eq!(snap_to_grid(p(-20, 20), 10), Ok(p(-20, 20)));
    }

    #[test]
    fn snapping_past_the_coordinate_range_is_an_overflow() {
        assert_eq!(snap_to_grid(p(i64::MAX, 0), 10), Err(Refusal::overflow("geometry::snap_to_grid")));
        // i64::MAX ends in ...807, so ...800 is the last multiple of 10 that fits.
        assert_eq!(snap_to_grid(p(i64::MAX - 3, 0), 10), Ok(p(i64::MAX - 7, 0)));
    }

    #[test]
    fn checked_add_refuses_to_wrap() {
        assert_eq!(checked_add(p(1, 2), p(-3, 4)), Ok(p(-2, 6)));
        assert_eq!(checked_add(p(i64::MAX, 0), p(1, 0)), Err(Refusal::overflow("geometry::checked_add")));
    }
}
