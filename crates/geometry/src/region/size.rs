//! Growing and shrinking Manhattan regions (DESIGN_SPEC.md §7.2).

use std::collections::btree_map::Entry;
use std::collections::{BTreeMap, BTreeSet};
use std::ops::Bound;

use super::Region;
use crate::arith::coord;
use crate::{Coord, CornerStyle, Point, Rect, Refusal, Result};

#[cfg(test)]
mod tests;

const WHAT: &str = "geometry::size";

/// Grow (positive) or shrink (negative) a region by `delta` nanometres. Zero returns the region.
///
/// With [`CornerStyle::Square`] the result is exact:
///
/// - Growing covers every point within `delta` of the region along both x and y (the Minkowski sum
///   with a closed square of half side `delta`). A gap up to and including `2 * delta` wide closes,
///   so parts merge and holes fill. A wider gap keeps its width less `2 * delta`.
/// - Shrinking is the dual, the complement of the grown complement. It keeps the points whose closed
///   square of half side `-delta` lies in the region, and everything outside the coordinate range
///   counts as uncovered. A part exactly `2 * -delta` wide or narrower vanishes: at that width only a
///   line is left, and a region holds positive area only.
///
/// Growing past the coordinate range is refused as an overflow. Shrinking never overflows.
///
/// [`CornerStyle::Octagonal`] and [`CornerStyle::Round`] are refused for every delta: their corners
/// are not axis-aligned, and a region holds only axis-aligned rectangles.
///
/// Sizing takes O(n log n) for a region of n rectangles, whatever the delta: gaps close along x before
/// anything grows along y, so grown rectangles never pile up on each other.
pub fn size(region: &Region, delta: Coord, corners: CornerStyle) -> Result<Region> {
    let shape = match corners {
        CornerStyle::Square => None,
        CornerStyle::Octagonal => Some("octagonal corners have 45-degree edges"),
        CornerStyle::Round => Some("round corners have curved edges"),
    };
    if let Some(shape) = shape {
        return Err(Refusal::unsupported(WHAT, format!("{shape}, and a region holds only axis-aligned rectangles")));
    }
    if delta == 0 {
        return Ok(region.clone());
    }
    // A square is the sum of a horizontal and a vertical segment, so each axis is sized on its own.
    // Dropping the lines and points that shrinking along x leaves behind changes no area: where a
    // whole neighbourhood survives both steps, it stood on positive area after the first.
    let across = resize_spans(region.rectangles(), delta)?;
    let both = resize_spans(&transposed(&across), delta)?;
    // Back to the canonical form of a region.
    Ok(Region { rectangles: resize_spans(&transposed(&both), 0)? })
}

/// Move the left and right end of every maximal horizontal span outwards by `delta`, merging the
/// spans that then meet and dropping those left without width. The input rectangles need disjoint
/// interiors. So do the results, which are canonical: ordered by bottom, then left, each as wide as
/// its span and as tall as the span lasts. Zero rearranges the input into that form.
///
/// The sweep goes up through the heights where rectangles begin or end, and looks only at the span
/// ends next to a change, so it takes O(n log n) for n rectangles however many are side by side.
fn resize_spans(rectangles: &[Rect], delta: Coord) -> Result<Vec<Rect>> {
    // Each rectangle adds its left end (1) and right end (-1) at its bottom and takes them away at its
    // top. Ends of rectangles that touch cancel out.
    let mut levels: BTreeMap<Coord, Vec<(Coord, i64)>> = BTreeMap::new();
    for rect in rectangles {
        levels.entry(rect.min.y).or_default().extend([(rect.min.x, 1), (rect.max.x, -1)]);
        levels.entry(rect.max.y).or_default().extend([(rect.min.x, -1), (rect.max.x, 1)]);
    }

    let mut ends = Ends::default();
    // The ends left after closing every gap (growing) or dropping every span (shrinking) of at most
    // twice delta, before they move.
    let mut kept = Ends::default();
    // The spans between kept ends: the left end, with the right end and the index of the result.
    let mut open: BTreeMap<Coord, (Coord, usize)> = BTreeMap::new();
    let mut resized: Vec<Rect> = Vec::new();
    for (y, changes) in levels {
        let mut touched = BTreeSet::new();
        for (x, change) in changes {
            ends.set(x, ends.at(x) + change);
            touched.insert(x);
        }
        // A change can give the ends on either side of it another partner.
        let nearby: BTreeSet<Coord> = touched.iter().flat_map(|&x| [ends.before(x), Some(x), ends.after(x)]).flatten().collect();
        let mut moved = Vec::new();
        for x in nearby {
            let side = if ends.is_narrow(x, delta) { 0 } else { ends.at(x) };
            if side != kept.at(x) {
                kept.set(x, side);
                moved.push(x);
            }
        }

        // Every span that ended or began at this height contains a moved end.
        for x in &moved {
            if let Some((&left, &(right, index))) = open.range(..=x).next_back()
                && *x <= right
            {
                resized[index].max.y = y;
                open.remove(&left);
            }
        }
        for x in moved {
            let left = if kept.at(x) == 1 { Some(x) } else { kept.before(x).filter(|&left| kept.at(left) == 1) };
            let Some((left, right)) = left.and_then(|left| Some((left, kept.after(left)?))) else {
                continue;
            };
            if let Entry::Vacant(entry) = open.entry(left) {
                entry.insert((right, resized.len()));
                let (min, max) = (coord(WHAT, i128::from(left) - i128::from(delta))?, coord(WHAT, i128::from(right) + i128::from(delta))?);
                resized.push(Rect { min: Point { x: min, y }, max: Point { x: max, y } });
            }
        }
    }
    Ok(resized)
}

/// The ends of disjoint spans along a line: 1 where a span starts and -1 where it ends, in turn.
#[derive(Default)]
struct Ends(BTreeMap<Coord, i64>);

impl Ends {
    fn at(&self, x: Coord) -> i64 {
        self.0.get(&x).copied().unwrap_or(0)
    }

    fn set(&mut self, x: Coord, side: i64) {
        if side == 0 {
            self.0.remove(&x);
        } else {
            self.0.insert(x, side);
        }
    }

    fn before(&self, x: Coord) -> Option<Coord> {
        self.0.range(..x).next_back().map(|(&x, _)| x)
    }

    fn after(&self, x: Coord) -> Option<Coord> {
        self.0.range((Bound::Excluded(x), Bound::Unbounded)).next().map(|(&x, _)| x)
    }

    /// Whether the part that `delta` narrows at this end, the gap outside it when growing or the span
    /// inside it when shrinking, is at most twice delta wide.
    fn is_narrow(&self, x: Coord, delta: Coord) -> bool {
        let part_is_after = (self.at(x) == 1) == (delta < 0);
        let other = if part_is_after { self.after(x) } else { self.before(x) };
        other.is_some_and(|other| u128::from(x.abs_diff(other)) <= 2 * u128::from(delta.unsigned_abs()))
    }
}

/// The rectangles with x and y exchanged.
fn transposed(rectangles: &[Rect]) -> Vec<Rect> {
    let swap = |point: Point| Point { x: point.y, y: point.x };
    rectangles.iter().map(|rect| Rect { min: swap(rect.min), max: swap(rect.max) }).collect()
}
