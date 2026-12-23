//! Which parts of a line a changing set of intervals covers.

use crate::effort::look;

/// How the intervals laid on a node, and on the nodes below it, cover its part of the line. A positive
/// number counts the intervals laid on the node itself, which cover all of it. Otherwise it is one of
/// the states below, and tells what the intervals further down cover together.
type Cover = i64;

const NOTHING: Cover = 0;
const SOME: Cover = -1;
const ALL: Cover = -2;

/// The covered parts of a line of `width` cells under intervals that come and go.
///
/// This is a segment tree: an interval is laid on the O(log n) largest nodes that it fills. Laying or
/// lifting one takes O((g + 1) log n) for the g gaps that it closes or opens, however many intervals
/// are around.
pub(super) struct Coverage {
    /// A power of two. The children of node i are 2i and 2i + 1, the root is node 1 and the cells are
    /// the last `width` nodes.
    width: usize,
    nodes: Vec<Cover>,
    /// The parts whose coverage the last call changed, from left to right. None touches the next.
    changed: Vec<(usize, usize)>,
}

impl Coverage {
    pub(super) fn new(cells: usize) -> Self {
        let width = cells.next_power_of_two();
        Self { width, nodes: vec![NOTHING; 2 * width], changed: Vec::new() }
    }

    /// Lay one more interval over the cells `from..to`, and return the parts of it that nothing covered.
    pub(super) fn lay(&mut self, from: usize, to: usize) -> &[(usize, usize)] {
        self.shift(from, to, 1)
    }

    /// Take away one of the intervals laid over `from..to`, and return the parts that nothing covers now.
    pub(super) fn lift(&mut self, from: usize, to: usize) -> &[(usize, usize)] {
        self.shift(from, to, -1)
    }

    fn shift(&mut self, from: usize, to: usize, by: i64) -> &[(usize, usize)] {
        self.changed.clear();
        self.shift_below(1, (0, self.width), (from, to), by, false);
        &self.changed
    }

    /// `hidden` tells that an interval on a node further up covers this one.
    fn shift_below(&mut self, node: usize, (start, end): (usize, usize), interval: (usize, usize), by: i64, hidden: bool) {
        look();
        let own = self.nodes[node].max(0);
        if interval.0 <= start && end <= interval.1 {
            // While another interval lies on the node, there are no gaps to collect.
            let left = own + by;
            if left == 0 {
                self.nodes[node] = self.cover_below(node);
            }
            if !hidden {
                self.collect_gaps(node, (start, end));
            }
            if left > 0 {
                self.nodes[node] = left;
            }
            return;
        }
        let middle = start + (end - start) / 2;
        let hidden = hidden || own > 0;
        if interval.0 < middle {
            self.shift_below(2 * node, (start, middle), interval, by, hidden);
        }
        if middle < interval.1 {
            self.shift_below(2 * node + 1, (middle, end), interval, by, hidden);
        }
        if own == 0 {
            self.nodes[node] = self.cover_below(node);
        }
    }

    /// What the intervals below a node cover together.
    fn cover_below(&self, node: usize) -> Cover {
        if node >= self.width {
            return NOTHING;
        }
        match (self.nodes[2 * node], self.nodes[2 * node + 1]) {
            (NOTHING, NOTHING) => NOTHING,
            (left, right) if left != NOTHING && left != SOME && right != NOTHING && right != SOME => ALL,
            _ => SOME,
        }
    }

    /// Add the parts of a node that neither an interval on it nor one further down covers.
    fn collect_gaps(&mut self, node: usize, (start, end): (usize, usize)) {
        look();
        match self.nodes[node] {
            NOTHING => match self.changed.last_mut() {
                Some(last) if last.1 == start => last.1 = end,
                _ => self.changed.push((start, end)),
            },
            SOME => {
                let middle = start + (end - start) / 2;
                self.collect_gaps(2 * node, (start, middle));
                self.collect_gaps(2 * node + 1, (middle, end));
            }
            _ => {}
        }
    }
}
