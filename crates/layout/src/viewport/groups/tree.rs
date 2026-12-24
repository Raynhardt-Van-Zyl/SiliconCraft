//! A packed tree over items that are sorted by place, eight children to a node.

use std::ops::Range;

use super::{Summary, WideRect};
use crate::Result;

const FANOUT: usize = 8;

/// The nodes over a list of items. Children are consecutive, so a node needs no links to them.
#[derive(Debug, Clone, Default)]
pub(super) struct Tree {
    /// Level by level, the parents of the items first and the root last.
    nodes: Vec<Summary>,
    /// Where each level starts.
    levels: Vec<usize>,
    items: usize,
}

pub(super) enum Child {
    Item(usize),
    Node(Summary),
}

pub(super) enum Children {
    Items(Range<usize>),
    Nodes(Range<usize>),
}

/// The items in the order of the tree: in columns from left to right, and upwards in each. `None` if there
/// are more than a `u32` can number.
pub(super) fn packed_order(boxes: &[WideRect]) -> Option<Vec<u32>> {
    let centre = |position: u32, axis: usize| {
        let bounds = &boxes[position as usize];
        // Twice the centre. Bounds are far below the i128 range, and wrapping would only cost speed.
        (bounds.min[axis].wrapping_add(bounds.max[axis]), position)
    };
    let mut order: Vec<u32> = (0..u32::try_from(boxes.len()).ok()?).collect();
    order.sort_unstable_by_key(|&position| centre(position, 0));
    let column = boxes.len().div_ceil(FANOUT).isqrt().max(1) * FANOUT;
    for column in order.chunks_mut(column) {
        column.sort_unstable_by_key(|&position| centre(position, 1));
    }
    Some(order)
}

impl Tree {
    /// How many nodes a tree over so many items has.
    pub(super) fn nodes_for(items: usize) -> u128 {
        let mut level = items.div_ceil(FANOUT);
        let mut nodes = level as u128;
        while level > 1 {
            level = level.div_ceil(FANOUT);
            nodes += level as u128;
        }
        nodes
    }

    pub(super) fn build(items: usize, mut summary: impl FnMut(&mut dyn Iterator<Item = Child>) -> Result<Summary>) -> Result<Self> {
        let mut tree = Self { nodes: Vec::new(), levels: Vec::new(), items };
        let mut below = 0..items;
        while !below.is_empty() && (tree.levels.is_empty() || below.len() > 1) {
            let start = tree.nodes.len();
            for first in below.clone().step_by(FANOUT) {
                let children = first..(first + FANOUT).min(below.end);
                let node = if tree.levels.is_empty() {
                    summary(&mut children.map(Child::Item))?
                } else {
                    summary(&mut children.map(|child| Child::Node(tree.nodes[child])))?
                };
                tree.nodes.push(node);
            }
            tree.levels.push(start);
            below = start..tree.nodes.len();
        }
        Ok(tree)
    }

    pub(super) fn root_position(&self) -> Option<usize> {
        self.nodes.len().checked_sub(1)
    }

    pub(super) fn root(&self) -> Option<Summary> {
        self.nodes.last().copied()
    }

    pub(super) fn node(&self, position: usize) -> &Summary {
        &self.nodes[position]
    }

    pub(super) fn children(&self, position: usize) -> Children {
        let level = self.levels.partition_point(|&start| start <= position) - 1;
        let first = (position - self.levels[level]) * FANOUT;
        match level.checked_sub(1) {
            None => Children::Items(first..(first + FANOUT).min(self.items)),
            Some(below) => {
                let (start, end) = (self.levels[below], self.levels[level]);
                Children::Nodes(start + first..(start + first + FANOUT).min(end))
            }
        }
    }
}
