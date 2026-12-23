//! Wires as geometry: which of them pass through a point.

use siliconcraft_geometry::{Coord, Point};

use crate::{Refusal, Result, Wire};

/// The wires to draw from `from` to `to`: one along a line, or else a horizontal one and then a vertical
/// one, which meet at `(to.x, from.y)`. Swapping the points gives the other bend.
///
/// The call does not see the schematic. Where the bend or an end lies on another wire or a pin, it
/// connects to it. Equal points are refused.
pub fn route_wire(from: Point, to: Point) -> Result<Vec<Wire>> {
    if from == to {
        return Err(Refusal::invalid("schematic::route_wire", format!("both ends are at {from:?}")));
    }
    let bend = Point { x: to.x, y: from.y };
    Ok([Wire { from, to: bend }, Wire { from: bend, to }].into_iter().filter(|wire| wire.from != wire.to).collect())
}

/// Where a drawing must show a dot to be read as it connects: each wire end and each of `points` that
/// wires leave in three or four directions. Sorted by `x`, then `y`.
///
/// `points` are the places of instance pins and stored dots. A pin where two wires cross connects them,
/// so leaving it out hides a connection. Labels connect nothing and do not belong in `points`.
/// Diagonal wires and wires with no length are refused.
pub fn junctions(wires: &[Wire], points: &[Point]) -> Result<Vec<Point>> {
    wires.iter().try_for_each(|wire| wire.check("schematic::junctions"))?;
    let runs = Runs::new(wires.iter().copied());
    let mut found: Vec<Point> = wires.iter().flat_map(|wire| [wire.from, wire.to]).chain(points.iter().copied()).collect();
    found.sort_unstable();
    found.dedup();
    found.retain(|&at| runs.arms(at) >= 3);
    Ok(found)
}

/// A stretch of one horizontal or vertical line covered by wires that touch or overlap.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
struct Run {
    /// The coordinate that is the same all along.
    line: Coord,
    low: Coord,
    high: Coord,
}

/// Straight wires merged into the longest stretches, so that a point is on at most one horizontal and
/// one vertical run. The wires of a run always connect, because each has an end on another.
#[derive(Debug)]
pub(crate) struct Runs {
    /// Sorted, and apart from each other.
    horizontal: Vec<Run>,
    vertical: Vec<Run>,
}

impl Runs {
    /// The wires must be horizontal or vertical, with a length.
    pub(crate) fn new(wires: impl IntoIterator<Item = Wire>) -> Self {
        let (mut horizontal, mut vertical) = (Vec::new(), Vec::new());
        for Wire { from, to } in wires {
            if from.y == to.y {
                horizontal.push(Run { line: from.y, low: from.x.min(to.x), high: from.x.max(to.x) });
            } else {
                vertical.push(Run { line: from.x, low: from.y.min(to.y), high: from.y.max(to.y) });
            }
        }
        Self { horizontal: merged(horizontal), vertical: merged(vertical) }
    }

    pub(crate) fn len(&self) -> usize {
        self.horizontal.len() + self.vertical.len()
    }

    /// The numbers, below [`len`](Self::len), of the horizontal and the vertical run through a point.
    pub(crate) fn through(&self, at: Point) -> [Option<usize>; 2] {
        let vertical = find(&self.vertical, at.x, at.y).map(|(index, _)| self.horizontal.len() + index);
        [find(&self.horizontal, at.y, at.x).map(|(index, _)| index), vertical]
    }

    /// Whether wires already lie all along this one, which is horizontal or vertical.
    pub(crate) fn cover(&self, wire: Wire) -> bool {
        let Wire { from, to } = wire;
        let (runs, line, a, b) = if from.y == to.y { (&self.horizontal, from.y, from.x, to.x) } else { (&self.vertical, from.x, from.y, to.y) };
        find(runs, line, a.min(b)).is_some_and(|(_, run)| a.max(b) <= run.high)
    }

    /// In how many directions, 0 to 4, wires leave a point.
    pub(crate) fn arms(&self, at: Point) -> usize {
        let along = |found: Option<(usize, Run)>, at: Coord| found.map_or(0, |(_, run)| usize::from(run.low < at) + usize::from(at < run.high));
        along(find(&self.horizontal, at.y, at.x), at.x) + along(find(&self.vertical, at.x, at.y), at.y)
    }
}

fn merged(mut runs: Vec<Run>) -> Vec<Run> {
    runs.sort_unstable();
    let mut merged: Vec<Run> = Vec::with_capacity(runs.len());
    for run in runs {
        match merged.last_mut() {
            // Runs that only touch are one too: a straight joint has wire on both sides.
            Some(last) if last.line == run.line && run.low <= last.high => last.high = last.high.max(run.high),
            _ => merged.push(run),
        }
    }
    merged
}

fn find(runs: &[Run], line: Coord, along: Coord) -> Option<(usize, Run)> {
    let index = runs.partition_point(|run| (run.line, run.low) <= (line, along)).checked_sub(1)?;
    let run = *runs.get(index)?;
    (run.line == line && along <= run.high).then_some((index, run))
}

#[cfg(test)]
mod tests;
