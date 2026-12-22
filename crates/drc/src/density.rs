//! Density: how much of a square window a layer covers.

use std::ops::Range;

use siliconcraft_geometry::{Coord, Point, Rect, Region};

use crate::places::refuse_above_limit;
use crate::{Refusal, Result};

#[cfg(test)]
mod tests;

const WHAT: &str = "drc::check_density";

/// Most windows one check may place.
const MAX_WINDOWS: i128 = 1 << 20;

/// Most pairs of a rectangle and a window that it overlaps.
const MAX_WINDOW_PAIRS: i128 = 1 << 26;

/// A window whose density is outside the limits, with the area that the layer covers in it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DensityWindow {
    pub window: Rect,
    pub covered_nm2: i128,
}

/// Windows of which the region covers less than `min_percent` or more than `max_percent`.
///
/// The windows are squares with side `window` inside `extent`. Along each axis they start at the low
/// end of the extent and every `step` after it while they fit, and one more ends at the high end if the
/// last does not reach it. A density equal to a limit passes. Area outside the extent is ignored.
///
/// Only these windows are checked. A window at another position can still be outside the limits, by less
/// the smaller the step is. The results are ordered from the bottom up and then from left to right.
///
/// The check is exact. It is refused above 2^20 windows or 2^26 overlaps of a rectangle and a window,
/// before any window is built.
pub fn check_density(region: &Region, extent: &Rect, window: Coord, step: Coord, min_percent: u8, max_percent: u8) -> Result<Vec<DensityWindow>> {
    if min_percent > max_percent || max_percent > 100 {
        let reason = format!("the limits must satisfy 0 <= minimum <= maximum <= 100, not {min_percent} and {max_percent} percent");
        return Err(Refusal::invalid(WHAT, reason));
    }
    if step <= 0 || step > window {
        // A larger step would leave area between the windows that no window looks at.
        let reason = format!("the step must be positive and no longer than the window, not {step} nm for a window of {window} nm");
        return Err(Refusal::invalid(WHAT, reason));
    }
    let across = Windows::new(extent.min.x, extent.max.x, window, step)?;
    let up = Windows::new(extent.min.y, extent.max.y, window, step)?;
    let count = across.count().saturating_mul(up.count());
    if count > MAX_WINDOWS {
        return Err(Refusal::unsupported(WHAT, format!("the extent needs {count} windows, more than the limit of {MAX_WINDOWS}")));
    }
    refuse_above_limit(WHAT, &[region])?;
    let pairs = region.rectangles().iter().fold(0i128, |total, rect| {
        let (columns, rows) = (across.overlapping(rect.min.x, rect.max.x), up.overlapping(rect.min.y, rect.max.y));
        total + length(columns) * length(rows)
    });
    if pairs > MAX_WINDOW_PAIRS {
        let reason = format!("the rectangles overlap the windows {pairs} times, more than the limit of {MAX_WINDOW_PAIRS}");
        return Err(Refusal::unsupported(WHAT, reason));
    }

    // Both counts are at most 2^20 here.
    let (columns, rows) = (across.count() as usize, up.count() as usize);
    let mut covered = vec![0i128; columns * rows];
    for rect in region.rectangles() {
        for row in up.overlapping(rect.min.y, rect.max.y).into_iter().flatten() {
            let height = up.overlap(row, rect.min.y, rect.max.y);
            for column in across.overlapping(rect.min.x, rect.max.x).into_iter().flatten() {
                // The rectangles are disjoint, so the sum stays below the window's area.
                covered[row as usize * columns + column as usize] += height * across.overlap(column, rect.min.x, rect.max.x);
            }
        }
    }

    let area = i128::from(window) * i128::from(window);
    // Splitting the area keeps the products below 2^126.
    let (hundredth, rest) = (area / 100, area % 100);
    let (min, max) = (i128::from(min_percent), i128::from(max_percent));
    let least = hundredth * min + (rest * min + 99) / 100;
    let most = hundredth * max + rest * max / 100;
    let mut outside = Vec::new();
    for (index, &covered_nm2) in covered.iter().enumerate() {
        if covered_nm2 < least || covered_nm2 > most {
            let ((left, right), (bottom, top)) = (across.place(index % columns)?, up.place(index / columns)?);
            let window = Rect { min: Point { x: left, y: bottom }, max: Point { x: right, y: top } };
            outside.push(DensityWindow { window, covered_nm2 });
        }
    }
    Ok(outside)
}

fn length(ranges: [Range<i128>; 2]) -> i128 {
    ranges.into_iter().map(|range| range.end - range.start).sum()
}

/// The windows along one axis. All numbers are far below the range of `i128`.
struct Windows {
    low: i128,
    high: i128,
    window: i128,
    step: i128,
    /// Windows at whole steps from the low end.
    regular: i128,
    /// Whether one more window is needed to reach the high end.
    flush: bool,
}

impl Windows {
    fn new(low: Coord, high: Coord, window: Coord, step: Coord) -> Result<Self> {
        let [low, high, window, step] = [low, high, window, step].map(i128::from);
        let room = high - low - window;
        if room < 0 {
            let reason = format!("the extent from {low} to {high} nm is shorter than the window of {window} nm");
            return Err(Refusal::invalid(WHAT, reason));
        }
        Ok(Self { low, high, window, step, regular: room / step + 1, flush: room % step != 0 })
    }

    fn count(&self) -> i128 {
        self.regular + i128::from(self.flush)
    }

    fn start(&self, index: i128) -> i128 {
        if index < self.regular { self.low + index * self.step } else { self.high - self.window }
    }

    /// The indices of the windows that overlap a span with positive length.
    fn overlapping(&self, from: Coord, to: Coord) -> [Range<i128>; 2] {
        let (from, to) = (i128::from(from), i128::from(to));
        // The first window that ends after `from`, and the first that does not start before `to`.
        let first = ((from - self.window - self.low).div_euclid(self.step) + 1).clamp(0, self.regular);
        let end = (to - self.low + self.step - 1).div_euclid(self.step).clamp(first, self.regular);
        let flush = self.flush && from < self.high && self.high - self.window < to;
        [first..end, self.regular..self.regular + i128::from(flush)]
    }

    fn overlap(&self, index: i128, from: Coord, to: Coord) -> i128 {
        let start = self.start(index);
        i128::from(to).min(start + self.window) - i128::from(from).max(start)
    }

    fn place(&self, index: usize) -> Result<(Coord, Coord)> {
        let start = self.start(index as i128);
        // Every window lies inside the extent.
        let coord = |value| Coord::try_from(value).map_err(|_| Refusal::overflow(WHAT));
        Ok((coord(start)?, coord(start + self.window)?))
    }
}
