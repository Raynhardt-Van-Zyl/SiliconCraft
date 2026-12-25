//! Shapes with sloped edges: what they divide into, where their corners are, and what looking among them may cost.
//!
//! A layout without them has no entry here, and nothing of this is asked then. The slabs of a sloped shape that are
//! rectangles are with the rectangles of the other shapes, so a sloped shape can have pieces of both kinds.

use std::cell::Cell;
use std::collections::BTreeMap;

use siliconcraft_database::{Database, ShapeId};
use siliconcraft_geometry::{Point, Rect, Side, Slab};
use siliconcraft_pdk::LayerId;

use crate::graph::Node;
use crate::{Refusal, Result};

mod gap;
mod index;

pub(crate) use gap::Gaps;
pub(crate) use index::{Query, SlabTree};

/// The most comparisons of sloped shapes in one extraction or one question that find no contact. Passing over 16 boxes of
/// an index counts as one more. At this number they take about five seconds.
pub(crate) const MAX_FRUITLESS: u64 = 1 << 26;
/// How many boxes can be passed over for the price of one comparison.
const PASSED: u64 = 16;

/// What one extraction or question may still compare without finding a contact.
pub(crate) struct Budget {
    what: &'static str,
    limit: u64,
    /// In boxes passed over.
    spent: Cell<u64>,
}

impl Budget {
    pub(crate) fn new(what: &'static str, limit: u64) -> Self {
        Self { what, limit, spent: Cell::new(0) }
    }

    /// Count comparisons without a contact and boxes passed over, on this layer.
    fn spend(&self, layer: LayerId, fruitless: u64, passed: u64) -> Result<()> {
        self.spent.set(self.spent.get().saturating_add(fruitless.saturating_mul(PASSED)).saturating_add(passed));
        if self.spent.get() > self.limit.saturating_mul(PASSED) {
            let reason = format!(
                "finding what touches the sloped shapes takes more than the limit of {} comparisons that find nothing, reached on layer {}",
                self.limit, layer.0
            );
            return Err(Refusal::unsupported(self.what, reason));
        }
        Ok(())
    }

    /// Search an index of rectangles, which asks the condition about each box it looks at. Every box counts as passed over.
    pub(crate) fn watch<T>(&self, layer: LayerId, condition: impl Fn(&Rect) -> bool, search: impl FnOnce(&dyn Fn(&Rect) -> bool) -> T) -> Result<T> {
        let asked = Cell::new(0);
        let found = search(&|rect| {
            asked.set(asked.get() + 1);
            condition(rect)
        });
        self.spend(layer, 0, asked.get())?;
        Ok(found)
    }
}

/// The placed shapes with a sloped edge, by ascending node.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub(crate) struct Slopes {
    shapes: Vec<Sloped>,
    /// The slabs of all shapes that have a sloped side.
    slabs: Vec<Slab>,
    corners: Vec<Point>,
}

/// One shape, with the ends of its slabs and corners in the lists. They start where those of the shape before end.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Sloped {
    node: Node,
    slabs: usize,
    corners: usize,
}

impl Slopes {
    pub(crate) fn is_empty(&self) -> bool {
        self.shapes.is_empty()
    }

    /// Add a shape after all others. `corners` are those of its outline, counter-clockwise.
    pub(crate) fn push(&mut self, node: Node, corners: &[Point], slabs: impl IntoIterator<Item = Slab>) {
        self.corners.extend_from_slice(corners);
        self.slabs.extend(slabs);
        self.shapes.push(Sloped { node, slabs: self.slabs.len(), corners: self.corners.len() });
    }

    /// Take a shape over from another list as this node, if it has a sloped edge there.
    pub(crate) fn copy(&mut self, node: Node, from: &Slopes, old: Node) {
        if let Some(at) = from.position(old) {
            self.push(node, from.corners_at(at), from.slabs_at(at).iter().copied());
        }
    }

    fn position(&self, node: Node) -> Option<usize> {
        self.shapes.binary_search_by_key(&node, |shape| shape.node).ok()
    }

    fn corners_at(&self, at: usize) -> &[Point] {
        &self.corners[at.checked_sub(1).map_or(0, |before| self.shapes[before].corners)..self.shapes[at].corners]
    }

    fn slabs_at(&self, at: usize) -> &[Slab] {
        &self.slabs[self.slabs_from(at)..self.shapes[at].slabs]
    }

    fn slabs_from(&self, at: usize) -> usize {
        at.checked_sub(1).map_or(0, |before| self.shapes[before].slabs)
    }

    /// The slabs of a shape that are no rectangles. A shape without a sloped edge has none.
    pub(crate) fn slabs_of(&self, node: Node) -> &[Slab] {
        self.position(node).map_or(&[], |at| self.slabs_at(at))
    }

    /// The corners of a shape with a sloped edge, counter-clockwise.
    pub(crate) fn corners_of(&self, node: Node) -> Option<&[Point]> {
        self.position(node).map(|at| self.corners_at(at))
    }

    /// The first sloped edge of a shape.
    pub(crate) fn edge_of(&self, node: Node) -> Option<Side> {
        self.slabs_of(node).iter().flat_map(Slab::sides).find(is_sloped)
    }

    pub(crate) fn nodes(&self) -> impl Iterator<Item = Node> {
        self.shapes.iter().map(|shape| shape.node)
    }

    /// The slabs of a shape by their numbers, for an index of them.
    pub(crate) fn numbered(&self, node: Node) -> impl Iterator<Item = (usize, Node)> {
        let numbers = self.position(node).map_or(0..0, |at| self.slabs_from(at)..self.shapes[at].slabs);
        numbers.map(move |slab| (slab, node))
    }

    pub(crate) fn slab(&self, number: usize) -> &Slab {
        &self.slabs[number]
    }

    /// The shape that a slab belongs to.
    pub(crate) fn owner(&self, slab: usize) -> Option<Node> {
        self.shapes.get(self.shapes.partition_point(|shape| shape.slabs <= slab)).map(|shape| shape.node)
    }
}

fn is_sloped(side: &Side) -> bool {
    let [from, to] = side.ends();
    from.x != to.x
}

/// Tell the slabs that are rectangles from those with a sloped side.
pub(crate) fn sorted(slabs: Vec<Slab>, rectangles: &mut Vec<Rect>) -> Vec<Slab> {
    let mut sloped = slabs;
    sloped.retain(|slab| match slab.as_rect() {
        Some(rect) => {
            rectangles.push(rect);
            false
        }
        None => true,
    });
    sloped
}

/// The nets at the corners of sloped conductors, on each layer by point and then by net, each once.
///
/// A corner narrower than a quadrant covers none of the four around it. So several nets can meet at a point in one
/// quadrant, and only this list has them all. Everywhere else on a polygon one of its slabs covers a quadrant.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub(crate) struct Corners(BTreeMap<LayerId, Vec<(Point, usize)>>);

impl Corners {
    /// The layer and the net of each conductor among the sloped shapes come from `on`.
    pub(crate) fn new(slopes: &Slopes, on: impl Fn(Node) -> Option<(LayerId, usize)>) -> Self {
        let mut corners: BTreeMap<LayerId, Vec<(Point, usize)>> = BTreeMap::new();
        for (at, shape) in slopes.shapes.iter().enumerate() {
            if let Some((layer, net)) = on(shape.node) {
                corners.entry(layer).or_default().extend(slopes.corners_at(at).iter().map(|&point| (point, net)));
            }
        }
        for corners in corners.values_mut() {
            corners.sort_unstable();
            corners.dedup();
        }
        Self(corners)
    }

    /// The nets with a corner at the point, in ascending order.
    pub(crate) fn nets_at(&self, layer: LayerId, at: Point) -> impl Iterator<Item = usize> {
        let corners = self.0.get(&layer).map_or(&[][..], Vec::as_slice);
        corners[corners.partition_point(|&(point, _)| point < at)..].iter().take_while(move |(point, _)| *point == at).map(|&(_, net)| net)
    }
}

/// The name of the cell that a shape is drawn in, for a refusal.
pub(crate) fn cell_of(database: &Database, shape: ShapeId) -> String {
    let view = database.views().find(|view| view.shapes.contains_key(&shape));
    view.and_then(|view| database.cell(view.cell).ok()).map(|cell| cell.name.clone()).unwrap_or_default()
}
