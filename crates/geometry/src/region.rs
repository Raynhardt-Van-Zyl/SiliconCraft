//! Exact Boolean operations on Manhattan regions (DESIGN_SPEC.md §7.2).

use std::collections::BTreeMap;

use crate::arith::add;
use crate::spans::{MAX_RECTANGLES, Spans, settle};
use crate::{Coord, Polygon, Rect, Refusal, Result, decompose_rectangles};

mod combine;
mod coverage;
mod size;
#[cfg(test)]
mod tests;

use combine::combine;
use coverage::Coverage;
pub use size::size;

/// A Manhattan region represented by canonical positive-area rectangles with disjoint interiors.
/// The space between rectangles is uncovered and may form holes or gaps between components.
/// Region booleans use positive-area coverage, so an edge or point alone creates no rectangle.
///
/// Merging and the booleans take O((n + k) log(n + k)) for n rectangles in the input and k in the
/// result, however many are side by side or on top of each other. They refuse a result of more than
/// 2^23 rectangles: a few crossing arrays of wires can ask for more than any memory holds.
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
        merge(WHAT, MAX_RECTANGLES, rectangles)
    }

    /// Merge rectangles into a region. Zero-area rectangles contribute no coverage. Inverted
    /// bounds are refused.
    pub fn from_rectangles(mut rectangles: Vec<Rect>) -> Result<Self> {
        const WHAT: &str = "geometry::Region::from_rectangles";
        if let Some(rectangle) = rectangles.iter().find(|r| r.min.x > r.max.x || r.min.y > r.max.y) {
            return Err(Refusal::invalid(WHAT, format!("inverted rectangle {rectangle:?}")));
        }
        rectangles.retain(|r| r.min.x < r.max.x && r.min.y < r.max.y);
        merge(WHAT, MAX_RECTANGLES, rectangles)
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

    /// Call `each` for every two rectangles that share an edge of positive length, with the index of the lower one in
    /// [`Region::rectangles`], that of the upper one, and the length in nanometres.
    ///
    /// Spans are maximal within a slab, so two rectangles only ever share a horizontal edge. The outline of the region,
    /// holes included, is therefore the sum of the outlines of its rectangles less twice the sum of these lengths.
    ///
    /// This takes O(n log n) for n rectangles. The calls are in the order of the height of the edges, then from left to right.
    pub fn contacts(&self, mut each: impl FnMut(usize, usize, u64)) {
        // Pieces that start, or end, at the same height have disjoint spans.
        let mut starting: BTreeMap<Coord, Vec<usize>> = BTreeMap::new();
        let mut ending: BTreeMap<Coord, Vec<usize>> = BTreeMap::new();
        for (index, rect) in self.rectangles.iter().enumerate() {
            starting.entry(rect.min.y).or_default().push(index);
            ending.entry(rect.max.y).or_default().push(index);
        }
        for (y, mut below) in ending {
            let Some(above) = starting.get(&y) else {
                continue;
            };
            below.sort_unstable_by_key(|&index| self.rectangles[index].min.x);
            let (mut lower, mut upper) = (0, 0);
            while let (Some(&a), Some(&b)) = (below.get(lower), above.get(upper)) {
                let (left, right) = (&self.rectangles[a], &self.rectangles[b]);
                let (from, to) = (left.min.x.max(right.min.x), left.max.x.min(right.max.x));
                if from < to {
                    each(a, b, from.abs_diff(to));
                }
                if left.max.x <= right.max.x {
                    lower += 1;
                } else {
                    upper += 1;
                }
            }
        }
    }

    /// Split the region into its connected islands, ordered by each island's first rectangle.
    /// Pieces belong to one island when they share an edge of positive length. Contact at a single
    /// point leaves them separate. Holes remain uncovered.
    pub fn islands(&self) -> Vec<Region> {
        let mut parents: Vec<usize> = (0..self.rectangles.len()).collect();
        self.contacts(|a, b, _| {
            let (a, b) = (root(&mut parents, a), root(&mut parents, b));
            // The earliest rectangle stays the root.
            parents[a.max(b)] = a.min(b);
        });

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
    boolean("geometry::union", a, b, |left, right| left || right)
}

/// The positive-area coverage shared by both regions. Edge or point contact gives no overlap.
pub fn intersection(a: &Region, b: &Region) -> Result<Region> {
    boolean("geometry::intersection", a, b, |left, right| left && right)
}

/// The positive-area coverage in `a` left after removing the coverage in `b`.
pub fn difference(a: &Region, b: &Region) -> Result<Region> {
    boolean("geometry::difference", a, b, |left, right| left && !right)
}

/// The positive-area coverage in exactly one of the regions.
pub fn xor(a: &Region, b: &Region) -> Result<Region> {
    boolean("geometry::xor", a, b, |left, right| left ^ right)
}

fn boolean(what: &'static str, a: &Region, b: &Region, select: impl Fn(bool, bool) -> bool) -> Result<Region> {
    Ok(Region { rectangles: combine(what, MAX_RECTANGLES, &a.rectangles, &b.rectangles, select)? })
}

/// Merge rectangles with a positive width and height that may overlap.
///
/// The line goes up from one height at which a rectangle starts or ends to the next. Rectangles that
/// start there are laid down before those that end are lifted, so a part of the line changes at most
/// once at each height, and every change starts or ends a rectangle of the result.
fn merge(what: &'static str, limit: usize, mut rectangles: Vec<Rect>) -> Result<Region> {
    let count = rectangles.len();
    rectangles.sort_unstable_by_key(|rect| rect.min.y);
    let mut ending: Vec<(Coord, usize)> = rectangles.iter().enumerate().map(|(index, rect)| (rect.max.y, index)).collect();
    ending.sort_unstable();

    // The columns between neighbouring x positions, and the ones that each rectangle spans.
    let mut positions: Vec<Coord> = Vec::new();
    let mut columns = vec![(0, 0); count];
    let mut sides: Vec<(Coord, usize)> =
        rectangles.iter().enumerate().flat_map(|(index, rect)| [(rect.min.x, index), (rect.max.x, count + index)]).collect();
    sides.sort_unstable();
    for (x, side) in sides {
        if positions.last() != Some(&x) {
            positions.push(x);
        }
        let position = positions.len() - 1;
        if side < count {
            columns[side].0 = position;
        } else {
            columns[side - count].1 = position;
        }
    }

    let mut coverage = Coverage::new(positions.len().saturating_sub(1));
    let mut spans = Spans::new(what, limit);
    let mut steps = Vec::new();
    let mut starting = rectangles.iter().zip(&columns).peekable();
    let mut ending = ending.into_iter().peekable();
    // A rectangle ends above its start, so the last height is one where a rectangle ends.
    while let Some(&(top, _)) = ending.peek() {
        let y = starting.peek().map_or(top, |(rect, _)| rect.min.y.min(top));
        steps.clear();
        while let Some((_, &(left, right))) = starting.next_if(|(rect, _)| rect.min.y == y) {
            for &(from, to) in coverage.lay(left, right) {
                steps.extend([(positions[from], 1), (positions[to], -1)]);
            }
        }
        while let Some((_, index)) = ending.next_if(|&(top, _)| top == y) {
            let (left, right) = columns[index];
            for &(from, to) in coverage.lift(left, right) {
                steps.extend([(positions[from], -1), (positions[to], 1)]);
            }
        }
        settle(&mut steps);
        spans.change(y, &steps)?;
    }
    Ok(Region { rectangles: spans.into_rectangles() })
}
