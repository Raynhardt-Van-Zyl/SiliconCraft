//! Rectangle contact, and an index that hands out each rectangle once.
//!
//! `siliconcraft-spatial` answers closed-box queries, which also report rectangles that only meet
//! at a point. Tracing a net needs the exact contact rules below, and it has to forget rectangles
//! it has reached: thousands of coincident shapes would otherwise be compared pair by pair.

use siliconcraft_geometry::{Coord, Point, Rect};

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

/// The coordinate of one side of a rectangle.
type Edge = fn(&Rect) -> Coord;

/// The number of grid points in the closed box around the items. Unlike the area, it still tells
/// boxes apart when the items are points on a line. The whole plane counts as the largest number.
fn points_around(items: &[(Rect, usize)]) -> u128 {
    let side = |min: Coord, max: Coord| u128::from(max.abs_diff(min)) + 1;
    around(items.iter().map(|&(rect, _)| rect)).map_or(0, |rect| side(rect.min.x, rect.max.x).saturating_mul(side(rect.min.y, rect.max.y)))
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
            tree.build(0, tree.items.len(), 0);
        }
        tree
    }

    fn build(&mut self, start: usize, end: usize, depth: usize) {
        let index = self.nodes.len();
        let items = &mut self.items[start..end];
        let bounds = around(items.iter().map(|&(rect, _)| rect));
        self.nodes.push(Node { bounds, start, end, second: None });
        if items.len() <= LEAF {
            return;
        }
        // Halve the items by the position of one side. The side that leaves the smallest boxes suits
        // lookups shaped like the items. Centres would not do: those of long wires can be spread
        // along the wires, or mixed between wires of both directions, and then every box covers
        // everything. Every other level takes the sides in turn, so that a lookup of another shape,
        // such as a flat cut between tall wires, cannot meet every box either.
        let middle = items.len() / 2;
        let mut halve = |edge: Edge| {
            items.select_nth_unstable_by_key(middle, |&(rect, number)| (edge(&rect), number));
            let (first, second) = items.split_at(middle);
            points_around(first).saturating_add(points_around(second))
        };
        let edges: [Edge; 4] = [|rect| rect.min.x, |rect| rect.max.x, |rect| rect.min.y, |rect| rect.max.y];
        let in_turn = edges[depth / 2 % 4];
        let edge = if depth.is_multiple_of(2) { edges.into_iter().min_by_key(|&edge| halve(edge)).unwrap_or(in_turn) } else { in_turn };
        halve(edge);
        self.build(start, start + middle, depth + 1);
        self.nodes[index].second = Some(self.nodes.len());
        self.build(start + middle, end, depth + 1);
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

    /// Add the number of every remaining item that satisfies the condition to `found`, and stop once it
    /// holds more than `most`.
    pub(crate) fn list(&self, condition: impl Fn(&Rect) -> bool, most: usize, found: &mut Vec<usize>) {
        let mut pending = if self.nodes.is_empty() { Vec::new() } else { vec![0] };
        while let Some(index) = pending.pop() {
            let node = &self.nodes[index];
            if found.len() > most || !node.bounds.is_some_and(|bounds| condition(&bounds)) {
                continue;
            }
            if let Some(second) = node.second {
                pending.extend([second, index + 1]);
            } else {
                found.extend(self.items[node.start..node.end].iter().filter(|(rect, _)| condition(rect)).map(|&(_, number)| number));
            }
        }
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

/// The box around the rectangles.
pub(crate) fn around(rects: impl Iterator<Item = Rect>) -> Option<Rect> {
    rects.reduce(|a, b| Rect {
        min: Point { x: a.min.x.min(b.min.x), y: a.min.y.min(b.min.y) },
        max: Point { x: a.max.x.max(b.max.x), y: a.max.y.max(b.max.y) },
    })
}

#[cfg(test)]
mod tests {
    use std::cell::Cell;

    use super::*;

    const BITS: u32 = 12;
    const WIRES: i64 = 1 << BITS;

    fn rect(left: i64, bottom: i64, right: i64, top: i64) -> Rect {
        Rect { min: Point { x: left, y: bottom }, max: Point { x: right, y: top } }
    }

    fn turned(rect: Rect) -> Rect {
        let turn = |at: Point| Point { x: at.y, y: at.x };
        Rect { min: turn(rect.min), max: turn(rect.max) }
    }

    /// The number with its bits in reverse, which nested arrays of pairs can place as well.
    fn reversed(number: i64) -> i64 {
        (0..BITS).filter(|bit| number & (1 << bit) != 0).map(|bit| WIRES >> (bit + 1)).sum()
    }

    fn index(rects: &[Rect]) -> Tree {
        Tree::new(rects.iter().enumerate().map(|(index, &rect)| (rect, index)).collect())
    }

    /// Look up a rectangle and count the comparisons.
    fn assert_quick(name: &str, tree: &Tree, touches: impl Fn(&Rect) -> bool, expected: Option<usize>) {
        let compared = Cell::new(0);
        let found = tree.find(|rect| {
            compared.set(compared.get() + 1);
            touches(rect)
        });
        assert_eq!(found, expected, "{name}");
        assert!(compared.get() < 200, "{name}: {} comparisons in {} rectangles", compared.get(), tree.items.len());
    }

    #[test]
    fn parallel_wires_in_any_order_are_found_without_visiting_them_all() {
        // An odd factor permutes the tracks.
        let track = |index: i64| 2 * (index * 2_654_435_761 % WIRES);
        // Equal lengths, so the wires differ only across their direction, where they span less.
        let aligned: Vec<_> = (0..WIRES).map(|index| rect(0, track(index), 4 * WIRES, track(index) + 1)).collect();
        // Their ends and centres spread much further than the tracks and say nothing about them.
        let left = |index| reversed(track(index) / 2) << 20;
        let staggered: Vec<_> = (0..WIRES).map(|index| rect(left(index), track(index), left(index) + (WIRES << 21), track(index) + 1)).collect();
        for (name, wires) in [("aligned", aligned), ("staggered", staggered)] {
            for wires in [wires.iter().copied().map(turned).collect(), wires] {
                let tree = index(&wires);
                wires.iter().enumerate().for_each(|(number, wire)| assert_quick(name, &tree, |rect| connect(wire, rect), Some(number)));
            }
        }
    }

    #[test]
    fn small_shapes_between_long_crossing_wires_are_found_without_visiting_the_wires() {
        // Every wire crosses the whole area, and the centres of both directions are mixed.
        let long = 16 * WIRES;
        let wire = |index: i64| rect(4 * reversed(index) - long, 4 * index + 3, 4 * reversed(index) + long, 4 * index + 4);
        let squares = (0..WIRES).map(|index| (4 * index + 1, 4 * reversed(index) + 1)).map(|(x, y)| rect(x, y, x + 1, y + 1));
        let rects: Vec<_> = squares.clone().chain((0..WIRES).flat_map(|index| [wire(index), turned(wire(index))])).collect();
        let tree = index(&rects);
        squares.enumerate().for_each(|(number, square)| assert_quick("crossing", &tree, |rect| connect(&square, rect), Some(number)));
    }

    #[test]
    fn a_flat_cut_between_tall_wires_is_told_apart_from_all_of_them() {
        // The cut has the ends of every wire along its edges and covers none.
        let wires = |bottom: i64| (0..WIRES).map(move |index| rect(4 * index, bottom, 4 * index + 1, bottom + (1 << 40)));
        let tree = index(&wires(1).chain(wires(-1 - (1 << 40))).collect::<Vec<_>>());
        let cut = rect(0, -1, 4 * WIRES, 1);
        assert_quick("flat", &tree, |rect| overlap(&cut, rect), None);
    }

    #[test]
    fn boxes_as_large_as_the_plane_are_indexed() {
        let plane = rect(i64::MIN, i64::MIN, i64::MAX, i64::MAX);
        let along_edge = |step: i64| rect(i64::MAX - 2 * step - 1, i64::MIN, i64::MAX - 2 * step, i64::MIN + 1);
        let mut tree = index(&(0..32).map(along_edge).chain([plane; 32]).collect::<Vec<_>>());
        let mut taken = Vec::new();
        tree.take(|other| meet(&rect(0, 0, 0, 0), other), &mut taken);
        taken.sort_unstable();
        assert_eq!(taken, (32..64).collect::<Vec<_>>());
        assert_eq!(tree.find(|rect| overlap(&along_edge(31), rect)), Some(31));
    }

    #[test]
    fn taken_rectangles_are_not_visited_again() {
        // All on one place, but for the last.
        let other = rect(8, 0, 9, 1);
        let mut tree = index(&[rect(0, 0, 1, 1); WIRES as usize].into_iter().chain([other]).collect::<Vec<_>>());
        let mut taken = Vec::new();
        tree.take(|other| overlap(&rect(0, 0, 1, 1), other), &mut taken);
        assert_eq!(taken.len(), WIRES as usize);
        assert_quick("taken", &tree, |rect| meet(&other, rect), Some(WIRES as usize));
        assert_quick("taken", &tree, |other| meet(&rect(0, 0, 8, 8), other), Some(WIRES as usize));
        assert_quick("taken", &tree, |other| overlap(&rect(0, 0, 8, 8), other), None);
    }

    #[test]
    fn points_on_a_line_are_told_apart() {
        let points: Vec<_> = (0..WIRES).map(|index| rect(0, reversed(index), 0, reversed(index))).collect();
        for points in [points.iter().copied().map(turned).collect(), points] {
            let tree = index(&points);
            points.iter().enumerate().for_each(|(number, point)| assert_quick("points", &tree, |rect| meet(point, rect), Some(number)));
        }
    }
}
