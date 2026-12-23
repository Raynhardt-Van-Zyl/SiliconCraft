//! Splitting the area inside a contour that may touch itself into simple polygons (DESIGN_SPEC.md §7.2).
//!
//! The work has three steps. Each one only compares points of the contour, so nothing is rounded.
//!
//! 1. [`net_sides`] adds up how often the contour runs along each line. What it runs along as often one
//!    way as the other, such as a cut line to a hole, bounds nothing and goes away.
//! 2. [`sweep::triangulate`] checks how often the contour winds around each area, and cuts the inside
//!    into triangles between its corners.
//! 3. [`pieces::join`] takes out every cut that the polygons can do without.

use std::cmp::Ordering;

use crate::arith::{turn, turn_between};
use crate::polygon::edges;
use crate::{Point, Polygon, Refusal, Result};

mod pieces;
mod sweep;
#[cfg(test)]
mod tests;

const WHAT: &str = "geometry::decompose_contour";

/// Split the area that a closed contour winds around into simple polygons that cover it exactly.
///
/// The contour may touch itself: run along a line once in each direction, as a cut line to a hole does,
/// meet itself at a point, and repeat points. The rule is:
///
/// - A line that the contour runs along as often one way as the other bounds nothing. It is left out, and
///   may cross any other line.
/// - No two of the other lines may run straight through each other where neither has a point, even if a
///   third one has a point there. The area could have a corner there, and it need not be a whole number of
///   units.
/// - The contour has to wind once, and the same way, around everything that it encloses. Its winding
///   number is 0 outside and 1 inside, or -1 if it runs clockwise. Fill rules disagree on whether an area
///   is covered that a contour winds around twice, or the other way than around the rest.
///
/// Any other contour is invalid.
///
/// The polygons have disjoint interiors. Areas that only meet at a point are separate, and an area with n
/// holes becomes at most n + 1 polygons, because each hole needs two cuts. Every cut runs between two
/// points of the contour, so every vertex is one of those points and nothing is rounded. No cut can be
/// left out: the polygons on its two sides also meet elsewhere, so together they would not be simple.
/// Of the cuts that could be, the longest are left out first, by the sum of their extents in x and y.
///
/// The polygons depend on the area alone, and not on where the contour starts, which way it runs or where
/// its cut lines are. Only the refusal of lines that run straight through each other depends on where the
/// contour has points. Each polygon is counter-clockwise from its lowest, then leftmost vertex, without
/// vertices along a straight side, and the polygons are in the order of that vertex. A contour that
/// encloses nothing gives none.
///
/// Every decision is the sign of an exact 128-bit comparison, so the full coordinate range works. For n
/// points this takes up to O(n log² n) comparisons. Like the boundary check ([`Polygon::is_simple`]), it
/// also moves up to O(√n) numbers in memory for each point.
pub fn decompose_contour(contour: &[Point]) -> Result<Vec<Polygon>> {
    let sides = net_sides(contour);
    let mut points: Vec<Point> = sides.iter().flat_map(|side| [side.low, side.high]).collect();
    points.sort_unstable_by_key(|&point| height(point));
    points.dedup();
    let (sides, cuts) = sweep::triangulate(&points, &sides)?;
    pieces::join(&points, &sides, cuts)
}

/// The order in which a line sweeps over the points: by increasing y, and from left to right along one
/// height. A line that is tilted by less than any two points can tell meets them in this order, so to the
/// sweep no two points are at one height and no side is level. Tilting changes neither what meets what
/// nor which way three points turn.
fn height(point: Point) -> (i64, i64) {
    (point.y, point.x)
}

/// A straight line that the contour runs along more often one way than the other.
struct NetSide {
    low: Point,
    high: Point,
    /// How often it runs down minus how often it runs up. The contour winds around the area on the right
    /// so much more often than around the area on the left.
    step: isize,
}

impl NetSide {
    fn ends(&self) -> (Point, Point) {
        (self.low, self.high)
    }

    /// By direction, and then from side to side for parallel lines. Sides on one line are equal.
    fn compare_lines(&self, other: &Self) -> Ordering {
        // Both directions go up, so they are less than half a turn apart.
        turn_between(self.ends(), other.ends()).then_with(|| turn(self.low, self.high, other.low))
    }
}

/// The lines along which the contour does not cancel itself out. They overlap nowhere. One ends where the
/// contour turns or where the number of times it runs there changes, but it goes on through a point
/// where only straight parts of the contour meet.
fn net_sides(contour: &[Point]) -> Vec<NetSide> {
    let mut runs: Vec<NetSide> = edges(contour)
        .filter_map(|(from, to)| match height(from).cmp(&height(to)) {
            Ordering::Less => Some(NetSide { low: from, high: to, step: -1 }),
            Ordering::Greater => Some(NetSide { low: to, high: from, step: 1 }),
            Ordering::Equal => None,
        })
        .collect();
    runs.sort_unstable_by(NetSide::compare_lines);

    // Divided at every point of the contour on the same line.
    let mut divided = Vec::with_capacity(runs.len());
    let mut changes: Vec<(Point, isize)> = Vec::new();
    for line in runs.chunk_by(|a, b| a.compare_lines(b) == Ordering::Equal) {
        changes.clear();
        changes.extend(line.iter().flat_map(|run| [(run.low, run.step), (run.high, -run.step)]));
        changes.sort_unstable_by_key(|&(point, _)| height(point));
        let mut step = 0;
        for pair in changes.windows(2) {
            let ((low, change), (high, _)) = (pair[0], pair[1]);
            step += change;
            if step != 0 && low != high {
                divided.push(NetSide { low, high, step });
            }
        }
    }

    let mut ends: Vec<Point> = divided.iter().flat_map(|side| [side.low, side.high]).collect();
    ends.sort_unstable();
    let meeting_at = |point: Point| ends.partition_point(|&end| end <= point) - ends.partition_point(|&end| end < point);
    let mut sides: Vec<NetSide> = Vec::with_capacity(divided.len());
    for side in divided {
        match sides.last_mut() {
            Some(last) if last.high == side.low && last.compare_lines(&side) == Ordering::Equal && meeting_at(side.low) == 2 => last.high = side.high,
            _ => sides.push(side),
        }
    }
    sides
}

fn invalid(reason: String) -> Refusal {
    Refusal::invalid(WHAT, reason)
}
