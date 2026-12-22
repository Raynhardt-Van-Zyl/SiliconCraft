//! Exact Boolean operations on Manhattan regions (DESIGN_SPEC.md §7.2).

use std::collections::BTreeMap;

use crate::arith::add;
use crate::decompose::{MAX_RECTANGLES, RectangleSlabs};
use crate::{Coord, Polygon, Rect, Refusal, Result, decompose_rectangles};

mod size;
#[cfg(test)]
mod tests;

pub use size::size;

/// A Manhattan region represented by canonical positive-area rectangles with disjoint interiors.
/// The space between rectangles is uncovered and may form holes or gaps between components.
/// Region booleans use positive-area coverage, so an edge or point alone creates no rectangle.
///
/// Merging and the booleans refuse a result of more than 2^23 rectangles. A few crossing arrays of
/// wires can ask for more than any memory holds. They also refuse input that would keep them busy for
/// a very long time: more than 2^35 steps, counting every rectangle at each height where one starts or
/// ends. Two arrays of wires side by side can ask for weeks of work.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Region {
    rectangles: Vec<Rect>,
}

impl Region {
    /// Merge simple Manhattan polygons into a region. Each polygon contributes its filled interior
    /// independently of winding. Non-Manhattan edges and invalid boundaries are refused.
    pub fn from_polygons(polygons: Vec<Polygon>) -> Result<Self> {
        const WHAT: &str = "geometry::Region::from_polygons";
        let mut rectangles = Vec::new();
        for polygon in polygons {
            rectangles.extend(decompose_rectangles(&polygon)?);
        }
        sweep(WHAT, LIMITS, &rectangles, &[], |covered, _| covered)
    }

    /// Merge rectangles into a region. Zero-area rectangles contribute no coverage. Inverted
    /// bounds are refused.
    pub fn from_rectangles(mut rectangles: Vec<Rect>) -> Result<Self> {
        const WHAT: &str = "geometry::Region::from_rectangles";
        if let Some(rectangle) = rectangles.iter().find(|r| r.min.x > r.max.x || r.min.y > r.max.y) {
            return Err(Refusal::invalid(WHAT, format!("inverted rectangle {rectangle:?}")));
        }
        rectangles.retain(|r| r.min.x < r.max.x && r.min.y < r.max.y);
        sweep(WHAT, LIMITS, &rectangles, &[], |covered, _| covered)
    }

    /// The region's positive-area pieces, ordered by increasing bottom coordinate, then left.
    /// Each horizontal span is maximal in its slab and extends through adjacent slabs with the
    /// same span.
    pub fn rectangles(&self) -> &[Rect] {
        &self.rectangles
    }

    /// Whether the region has no positive-area coverage.
    pub fn is_empty(&self) -> bool {
        self.rectangles.is_empty()
    }

    /// Exact area in square nanometres. An area outside i128 returns [`Refusal::Overflow`].
    pub fn area(&self) -> Result<i128> {
        self.rectangles.iter().try_fold(0, |total, rect| add("geometry::Region::area", total, rect.area()?))
    }

    /// The bounding box of the whole region. An empty region has no bounding box.
    pub fn bounding_box(&self) -> Result<Rect> {
        let Some((&first, rest)) = self.rectangles.split_first() else {
            return Err(Refusal::invalid("geometry::Region::bounding_box", "an empty region has no bounding box"));
        };
        rest.iter().try_fold(first, |bounds, rect| bounds.union(rect))
    }

    /// Split the region into its connected islands, ordered by each island's first rectangle.
    /// Pieces belong to one island when they share an edge of positive length. Contact at a single
    /// point leaves them separate. Holes remain uncovered.
    pub fn islands(&self) -> Vec<Region> {
        // Spans are maximal within a slab, so pieces can only meet along horizontal edges. Pieces
        // that start, or end, at the same height have disjoint spans.
        let mut starting: BTreeMap<Coord, Vec<usize>> = BTreeMap::new();
        let mut ending: BTreeMap<Coord, Vec<usize>> = BTreeMap::new();
        for (index, rect) in self.rectangles.iter().enumerate() {
            starting.entry(rect.min.y).or_default().push(index);
            ending.entry(rect.max.y).or_default().push(index);
        }

        let mut parents: Vec<usize> = (0..self.rectangles.len()).collect();
        for (y, mut below) in ending {
            let Some(above) = starting.get(&y) else {
                continue;
            };
            below.sort_unstable_by_key(|&index| self.rectangles[index].min.x);
            let (mut lower, mut upper) = (0, 0);
            while let (Some(&a), Some(&b)) = (below.get(lower), above.get(upper)) {
                let (left, right) = (&self.rectangles[a], &self.rectangles[b]);
                if left.min.x.max(right.min.x) < left.max.x.min(right.max.x) {
                    let (a, b) = (root(&mut parents, a), root(&mut parents, b));
                    // The earliest rectangle stays the root.
                    parents[a.max(b)] = a.min(b);
                }
                if left.max.x <= right.max.x {
                    lower += 1;
                } else {
                    upper += 1;
                }
            }
        }

        let mut islands: BTreeMap<usize, Vec<Rect>> = BTreeMap::new();
        for (index, &rect) in self.rectangles.iter().enumerate() {
            islands.entry(root(&mut parents, index)).or_default().push(rect);
        }
        islands.into_values().map(|rectangles| Region { rectangles }).collect()
    }

    /// Return the pieces as simple counter-clockwise polygons in rectangle order. Every polygon
    /// has no hole. Their interiors are disjoint and preserve the region's coverage.
    pub fn without_holes(&self) -> Result<Vec<Polygon>> {
        self.rectangles.iter().map(Rect::to_polygon).collect()
    }
}

/// The representative of a piece's island. Halves the path walked to keep later lookups short.
fn root(parents: &mut [usize], mut index: usize) -> usize {
    while parents[index] != index {
        parents[index] = parents[parents[index]];
        index = parents[index];
    }
    index
}

/// All positive-area coverage in either region.
pub fn union(a: &Region, b: &Region) -> Result<Region> {
    sweep("geometry::union", LIMITS, a.rectangles(), b.rectangles(), |left, right| left || right)
}

/// The positive-area coverage shared by both regions. Edge or point contact gives no overlap.
pub fn intersection(a: &Region, b: &Region) -> Result<Region> {
    sweep("geometry::intersection", LIMITS, a.rectangles(), b.rectangles(), |left, right| left && right)
}

/// The positive-area coverage in `a` left after removing the coverage in `b`.
pub fn difference(a: &Region, b: &Region) -> Result<Region> {
    sweep("geometry::difference", LIMITS, a.rectangles(), b.rectangles(), |left, right| left && !right)
}

/// The positive-area coverage in exactly one of the regions.
pub fn xor(a: &Region, b: &Region) -> Result<Region> {
    sweep("geometry::xor", LIMITS, a.rectangles(), b.rectangles(), |left, right| left ^ right)
}

/// How large a sweep may get.
#[derive(Clone, Copy)]
struct Limits {
    rectangles: usize,
    /// Rectangles visited, summed over the slabs. The limit is about 20 minutes of work.
    steps: u64,
}

const LIMITS: Limits = Limits { rectangles: MAX_RECTANGLES, steps: 1 << 35 };

/// A horizontal interval that starts or ends at one sweep height.
struct IntervalChange {
    left: Coord,
    right: Coord,
    operand: usize,
    delta: isize,
}

/// Sweep positive-area rectangles using counts of each operand's coverage. Only coordinate
/// ordering is needed. Every y event and x crossing is grouped before making coverage decisions.
/// The sweep visits every active x crossing in each slab. It counts them first and refuses to start
/// beyond the limit, and it stops with a refusal when the result has too many rectangles.
fn sweep(what: &'static str, limits: Limits, a: &[Rect], b: &[Rect], select: impl Fn(bool, bool) -> bool) -> Result<Region> {
    let mut levels: BTreeMap<Coord, Vec<IntervalChange>> = BTreeMap::new();
    for (operand, rectangles) in [a, b].into_iter().enumerate() {
        for rect in rectangles {
            for (y, delta) in [(rect.min.y, 1), (rect.max.y, -1)] {
                levels.entry(y).or_default().push(IntervalChange { left: rect.min.x, right: rect.max.x, operand, delta });
            }
        }
    }

    let (mut live, mut steps) = (0_u64, 0_u64);
    for changes in levels.values() {
        // No rectangle ends before it starts, so `live` stays above zero until the last level.
        let starting = changes.iter().filter(|change| change.delta > 0).count() as u64;
        live = live.saturating_add(starting).saturating_sub(changes.len() as u64 - starting);
        steps = steps.saturating_add(live);
    }
    if steps > limits.steps {
        let reason =
            format!("combining the shapes takes {steps} steps, more than the limit of {}: work on a smaller part of the layout", limits.steps);
        return Err(Refusal::unsupported(what, reason));
    }

    // Each operand has at most isize::MAX rectangles. Its deltas and live counts fit in isize.
    let mut active: BTreeMap<Coord, [isize; 2]> = BTreeMap::new();
    let mut levels = levels.into_iter().peekable();
    let mut slabs = RectangleSlabs::new(what, limits.rectangles);
    while let Some((bottom, changes)) = levels.next() {
        for change in changes {
            for (x, delta) in [(change.left, change.delta), (change.right, -change.delta)] {
                let deltas = active.entry(x).or_default();
                deltas[change.operand] += delta;
                if *deltas == [0, 0] {
                    active.remove(&x);
                }
            }
        }
        let Some(&(top, _)) = levels.peek() else {
            break;
        };

        let mut counts = [0, 0];
        let mut start = None;
        let spans = active.iter().filter_map(|(&x, &[left, right])| {
            counts[0] += left;
            counts[1] += right;
            if select(counts[0] > 0, counts[1] > 0) {
                start.get_or_insert(x);
                None
            } else {
                start.take().map(|left| (left, x))
            }
        });
        slabs.push(bottom, top, spans)?;
    }
    Ok(Region { rectangles: slabs.into_rectangles() })
}
