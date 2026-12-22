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
        let Some(bounds) = bounds.filter(|_| items.len() > LEAF) else {
            return;
        };
        let length = |min: i64, max: i64| i128::from(max) - i128::from(min);
        let split_x = length(bounds.min.x, bounds.max.x) >= length(bounds.min.y, bounds.max.y);
        let middle = items.len() / 2;
        items.select_nth_unstable_by_key(middle, |&(rect, number)| {
            let (min, max) = if split_x { (rect.min.x, rect.max.x) } else { (rect.min.y, rect.max.y) };
            (i128::from(min) + i128::from(max), number)
        });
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
