//! Exact Boolean operations on Manhattan regions (DESIGN_SPEC.md §7.2).

use std::collections::BTreeMap;

use crate::arith::add;
use crate::decompose::RectangleSlabs;
use crate::{Coord, Polygon, Rect, Refusal, Result, decompose_rectangles};

mod size;
#[cfg(test)]
mod tests;

pub use size::size;

/// A Manhattan region represented by canonical positive-area rectangles with disjoint interiors.
/// The space between rectangles is uncovered and may form holes or gaps between components.
/// Region booleans use positive-area coverage, so an edge or point alone creates no rectangle.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Region {
    rectangles: Vec<Rect>,
}

impl Region {
    /// Merge simple Manhattan polygons into a region. Each polygon contributes its filled interior
    /// independently of winding. Non-Manhattan edges and invalid boundaries are refused.
    pub fn from_polygons(polygons: Vec<Polygon>) -> Result<Self> {
        let mut rectangles = Vec::new();
        for polygon in polygons {
            rectangles.extend(decompose_rectangles(&polygon)?);
        }
        Ok(sweep(&rectangles, &[], |covered, _| covered))
    }

    /// Merge rectangles into a region. Zero-area rectangles contribute no coverage. Inverted
    /// bounds are refused.
    pub fn from_rectangles(mut rectangles: Vec<Rect>) -> Result<Self> {
        const WHAT: &str = "geometry::Region::from_rectangles";
        if let Some(rectangle) = rectangles.iter().find(|r| r.min.x > r.max.x || r.min.y > r.max.y) {
            return Err(Refusal::invalid(WHAT, format!("inverted rectangle {rectangle:?}")));
        }
        rectangles.retain(|r| r.min.x < r.max.x && r.min.y < r.max.y);
        Ok(sweep(&rectangles, &[], |covered, _| covered))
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

    /// Return the pieces as simple counter-clockwise polygons in rectangle order. Every polygon
    /// has no hole. Their interiors are disjoint and preserve the region's coverage.
    pub fn without_holes(&self) -> Result<Vec<Polygon>> {
        self.rectangles.iter().map(Rect::to_polygon).collect()
    }
}

/// All positive-area coverage in either region.
pub fn union(a: &Region, b: &Region) -> Result<Region> {
    Ok(sweep(a.rectangles(), b.rectangles(), |left, right| left || right))
}

/// The positive-area coverage shared by both regions. Edge or point contact gives no overlap.
pub fn intersection(a: &Region, b: &Region) -> Result<Region> {
    Ok(sweep(a.rectangles(), b.rectangles(), |left, right| left && right))
}

/// The positive-area coverage in `a` left after removing the coverage in `b`.
pub fn difference(a: &Region, b: &Region) -> Result<Region> {
    Ok(sweep(a.rectangles(), b.rectangles(), |left, right| left && !right))
}

/// The positive-area coverage in exactly one of the regions.
pub fn xor(a: &Region, b: &Region) -> Result<Region> {
    Ok(sweep(a.rectangles(), b.rectangles(), |left, right| left ^ right))
}

/// A horizontal interval that starts or ends at one sweep height.
struct IntervalChange {
    left: Coord,
    right: Coord,
    operand: usize,
    delta: isize,
}

/// Sweep positive-area rectangles using counts of each operand's coverage. Only coordinate
/// ordering is needed. Every y event and x crossing is grouped before making coverage decisions.
/// The sweep visits every active x crossing in each slab.
fn sweep(a: &[Rect], b: &[Rect], select: impl Fn(bool, bool) -> bool) -> Region {
    let mut levels: BTreeMap<Coord, Vec<IntervalChange>> = BTreeMap::new();
    for (operand, rectangles) in [a, b].into_iter().enumerate() {
        for rect in rectangles {
            for (y, delta) in [(rect.min.y, 1), (rect.max.y, -1)] {
                levels.entry(y).or_default().push(IntervalChange { left: rect.min.x, right: rect.max.x, operand, delta });
            }
        }
    }

    // Each operand has at most isize::MAX rectangles. Its deltas and live counts fit in isize.
    let mut active: BTreeMap<Coord, [isize; 2]> = BTreeMap::new();
    let mut levels = levels.into_iter().peekable();
    let mut slabs = RectangleSlabs::default();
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
        slabs.push(bottom, top, spans);
    }
    Region { rectangles: slabs.into_rectangles() }
}
