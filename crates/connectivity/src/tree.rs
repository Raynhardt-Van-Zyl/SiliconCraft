//! Rectangle contact, and an index that hands out each rectangle once.
//!
//! `siliconcraft-spatial` answers closed-box queries, which also report rectangles that only meet
//! at a point. Tracing a net needs the exact contact rules below, and it has to forget rectangles
//! it has reached: thousands of coincident shapes would otherwise be compared pair by pair.

use siliconcraft_geometry::{Point, Rect};

/// The most items in one leaf.
const LEAF: usize = 8;

/// Whether two closed boxes share at least a point.
pub(crate) fn meet(a: &Rect, b: &Rect) -> bool {
    a.min.x <= b.max.x && b.min.x <= a.max.x && a.min.y <= b.max.y && b.min.y <= a.max.y
}

/// Whether two rectangles share positive area.
pub(crate) fn overlap(a: &Rect, b: &Rect) -> bool {
    overlap_in_x(a, b) && overlap_in_y(a, b)
}

/// Whether two rectangles of positive area share area or an edge of positive length.
pub(crate) fn connect(a: &Rect, b: &Rect) -> bool {
    meet(a, b) && (overlap_in_x(a, b) || overlap_in_y(a, b))
}

fn overlap_in_x(a: &Rect, b: &Rect) -> bool {
    a.min.x < b.max.x && b.min.x < a.max.x
}

fn overlap_in_y(a: &Rect, b: &Rect) -> bool {
    a.min.y < b.max.y && b.min.y < a.max.y
}

/// Whether the rectangle covers the plane next to `at`, on the chosen side in each direction.
pub(crate) fn covers_beside(rect: &Rect, at: Point, right: bool, above: bool) -> bool {
    let side = |min: i64, at: i64, max: i64, after: bool| if after { min <= at && at < max } else { min < at && at <= max };
    side(rect.min.x, at.x, rect.max.x, right) && side(rect.min.y, at.y, rect.max.y, above)
}

/// A static bounding volume hierarchy over rectangles, each with the caller's number. Splitting at
/// the median bounds its depth by the logarithm of its size.
///
/// Every query takes a condition that, when it holds for a rectangle, also holds for each box
/// around it. The contact rules above all have this property.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub(crate) struct Tree {
    items: Vec<(Rect, usize)>,
    nodes: Vec<Node>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Node {
    /// Around the remaining items. `None` once every item below has been taken.
    bounds: Option<Rect>,
    start: usize,
    end: usize,
    /// The second child. The first child follows its parent directly. `None` in a leaf.
    second: Option<usize>,
}

impl Tree {
    pub(crate) fn new(items: Vec<(Rect, usize)>) -> Self {
        let mut tree = Self { nodes: Vec::with_capacity(items.len() / 2), items };
        if !tree.items.is_empty() {
            tree.build(0, tree.items.len());
        }
        tree
    }

    fn build(&mut self, start: usize, end: usize) {
        let index = self.nodes.len();
        let items = &mut self.items[start..end];
        let bounds = around(items.iter().map(|&(rect, _)| rect));
        self.nodes.push(Node { bounds, start, end, second: None });
        if items.len() <= LEAF {
            return;
        }
        // Twice the centre, which is exact. Split where the centres spread furthest: long parallel
        // wires reach furthest along their direction, where a split would not separate them.
        let centre = |rect: &Rect| {
            let twice = |min: i64, max: i64| i128::from(min) + i128::from(max);
            [twice(rect.min.x, rect.max.x), twice(rect.min.y, rect.max.y)]
        };
        let spread = |axis: usize| {
            let along = items.iter().map(|(rect, _)| centre(rect)[axis]);
            along.clone().max().zip(along.min()).map_or(0, |(max, min)| max - min)
        };
        let axis = usize::from(spread(0) < spread(1));
        let middle = items.len() / 2;
        items.select_nth_unstable_by_key(middle, |&(rect, number)| (centre(&rect)[axis], number));
        self.build(start, start + middle);
        self.nodes[index].second = Some(self.nodes.len());
        self.build(start + middle, end);
    }

    /// The number of one remaining item that satisfies the condition.
    pub(crate) fn find(&self, condition: impl Fn(&Rect) -> bool) -> Option<usize> {
        let mut pending = if self.nodes.is_empty() { Vec::new() } else { vec![0] };
        while let Some(index) = pending.pop() {
            let node = &self.nodes[index];
            if !node.bounds.is_some_and(|bounds| condition(&bounds)) {
                continue;
            }
            if let Some(second) = node.second {
                pending.extend([second, index + 1]);
            } else if let Some(&(_, number)) = self.items[node.start..node.end].iter().find(|(rect, _)| condition(rect)) {
                return Some(number);
            }
        }
        None
    }

    /// Remove every item that satisfies the condition and add its number to `taken`.
    pub(crate) fn take(&mut self, condition: impl Fn(&Rect) -> bool, taken: &mut Vec<usize>) {
        if !self.nodes.is_empty() {
            self.take_below(0, &condition, taken);
        }
    }

    fn take_below(&mut self, index: usize, condition: &impl Fn(&Rect) -> bool, taken: &mut Vec<usize>) {
        let Node { bounds, start, mut end, second } = self.nodes[index];
        if !bounds.is_some_and(|bounds| condition(&bounds)) {
            return;
        }
        let bounds = if let Some(second) = second {
            self.take_below(index + 1, condition, taken);
            self.take_below(second, condition, taken);
            around([index + 1, second].into_iter().filter_map(|child| self.nodes[child].bounds))
        } else {
            let mut next = start;
            while next < end {
                if condition(&self.items[next].0) {
                    taken.push(self.items[next].1);
                    end -= 1;
                    self.items.swap(next, end);
                } else {
                    next += 1;
                }
            }
            around(self.items[start..end].iter().map(|&(rect, _)| rect))
        };
        self.nodes[index] = Node { bounds, start, end, second };
    }
}

fn around(rects: impl Iterator<Item = Rect>) -> Option<Rect> {
    rects.reduce(|a, b| Rect {
        min: Point { x: a.min.x.min(b.min.x), y: a.min.y.min(b.min.y) },
        max: Point { x: a.max.x.max(b.max.x), y: a.max.y.max(b.max.y) },
    })
}

#[cfg(test)]
mod tests {
    use std::cell::Cell;

    use super::*;

    #[test]
    fn parallel_wires_in_any_order_are_found_without_visiting_them_all() {
        // Equal lengths, so the wires differ only across their direction, where they span less.
        const WIRES: i64 = 1 << 12;
        for upright in [false, true] {
            let wire = |track: i64| {
                let (min, max) = (Point { x: 0, y: 2 * track }, Point { x: 4 * WIRES, y: 2 * track + 1 });
                let turn = |at: Point| if upright { Point { x: at.y, y: at.x } } else { at };
                Rect { min: turn(min), max: turn(max) }
            };
            // An odd factor permutes the tracks.
            let tree = Tree::new((0..WIRES).map(|index| (wire(index * 2_654_435_761 % WIRES), index as usize)).collect());
            for index in 0..WIRES {
                let compared = Cell::new(0);
                let probe = wire(index * 2_654_435_761 % WIRES);
                let found = tree.find(|rect| {
                    compared.set(compared.get() + 1);
                    connect(&probe, rect)
                });
                assert_eq!(found, Some(index as usize));
                assert!(compared.get() < 100, "{} comparisons for one of {WIRES} wires", compared.get());
            }
        }
    }
}
