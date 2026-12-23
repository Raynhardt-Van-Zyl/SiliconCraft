//! A fixed index of rectangles that finds the ones near a place.
//!
//! `siliconcraft_spatial::RTree` can change after it is built, but it splits a set of shapes across the
//! longer side of their bounds. For long wires side by side that separates nothing, and a query near a wire
//! end then visits thousands of them. This index splits where the halves cover the least area, and a query
//! reports how much it visited, so that a check can count it.

use std::ops::Range;

use siliconcraft_geometry::{Point, Rect};

#[cfg(test)]
mod tests;

/// Most shapes that a node lists without splitting them again.
const LEAF: usize = 8;

/// A binary tree over shapes. A shape may have no extent, such as a corner.
#[derive(Debug)]
pub(crate) struct Index {
    /// The shapes in tree order, with their positions in the input.
    shapes: Vec<(Rect, usize)>,
    /// Every node is followed by its lower half and what belongs to that.
    nodes: Vec<Node>,
}

#[derive(Debug)]
struct Node {
    bounds: Rect,
    shapes: Range<usize>,
    /// The node with the upper half. `None` if the node lists its shapes itself.
    upper: Option<usize>,
}

impl Index {
    pub(crate) fn new(shapes: impl IntoIterator<Item = Rect>) -> Self {
        let mut index = Self { shapes: shapes.into_iter().enumerate().map(|(position, shape)| (shape, position)).collect(), nodes: Vec::new() };
        index.add_node(0..index.shapes.len());
        index
    }

    /// Each level halves the shapes, so the depth is at most the number of bits in their count.
    fn add_node(&mut self, range: Range<usize>) {
        let Some(bounds) = bounds(&self.shapes[range.clone()]) else {
            return;
        };
        let node = self.nodes.len();
        self.nodes.push(Node { bounds, shapes: range.clone(), upper: None });
        if range.len() <= LEAF {
            return;
        }
        let shapes = &mut self.shapes[range.clone()];
        let middle = shapes.len() / 2;
        let mut split = |vertical: bool| {
            // Doubled centres keep the exact order. The position makes it unambiguous.
            shapes.select_nth_unstable_by_key(middle, |&(shape, position)| {
                let (low, high) = if vertical { (shape.min.y, shape.max.y) } else { (shape.min.x, shape.max.x) };
                (i128::from(low) + i128::from(high), position)
            });
            let (lower, upper) = shapes.split_at(middle);
            area(lower).saturating_add(area(upper))
        };
        let across = split(false);
        if across < split(true) {
            split(false);
        }
        let middle = range.start + middle;
        self.add_node(range.start..middle);
        self.nodes[node].upper = Some(self.nodes.len());
        self.add_node(middle..range.end);
    }

    /// Collect the positions of all shapes that overlap or touch an area, in no particular order. Returns
    /// how many nodes and shapes it looked at.
    pub(crate) fn near(&self, area: &Rect, found: &mut Vec<usize>) -> usize {
        found.clear();
        self.visit(area, |position| {
            found.push(position);
            true
        })
    }

    /// Whether any shape overlaps or touches an area, and how many nodes and shapes it looked at.
    pub(crate) fn any(&self, area: &Rect) -> (bool, usize) {
        let mut any = false;
        let visited = self.visit(area, |_| {
            any = true;
            false
        });
        (any, visited)
    }

    /// Pass on the positions of the shapes that overlap or touch an area, as long as `more` returns true.
    fn visit(&self, area: &Rect, mut more: impl FnMut(usize) -> bool) -> usize {
        let mut visited = 0;
        let mut pending = if self.nodes.is_empty() { Vec::new() } else { vec![0] };
        while let Some(position) = pending.pop() {
            let node = &self.nodes[position];
            visited += 1;
            if !touch(&node.bounds, area) {
                continue;
            }
            if let Some(upper) = node.upper {
                pending.extend([upper, position + 1]);
                continue;
            }
            visited += node.shapes.len();
            let mut touching = self.shapes[node.shapes.clone()].iter().filter(|(shape, _)| touch(shape, area));
            if !touching.all(|&(_, position)| more(position)) {
                break;
            }
        }
        visited
    }
}

/// Whether two closed rectangles overlap or touch.
fn touch(a: &Rect, b: &Rect) -> bool {
    a.min.x <= b.max.x && b.min.x <= a.max.x && a.min.y <= b.max.y && b.min.y <= a.max.y
}

fn bounds(shapes: &[(Rect, usize)]) -> Option<Rect> {
    shapes.iter().map(|&(shape, _)| shape).reduce(|a, b| Rect {
        min: Point { x: a.min.x.min(b.min.x), y: a.min.y.min(b.min.y) },
        max: Point { x: a.max.x.max(b.max.x), y: a.max.y.max(b.max.y) },
    })
}

/// The area of the bounds. Each side is below 2^64, so the product fits.
fn area(shapes: &[(Rect, usize)]) -> u128 {
    bounds(shapes).map_or(0, |all| u128::from(all.min.x.abs_diff(all.max.x)) * u128::from(all.min.y.abs_diff(all.max.y)))
}
