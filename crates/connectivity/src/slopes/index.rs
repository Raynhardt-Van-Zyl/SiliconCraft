//! An index of slabs that hands out each one once, like [`Tree`](crate::tree::Tree) does for rectangles.
//!
//! A long wire at 45 degrees has a box as large as the plane around it, but it is narrow across. So the bounds here have
//! limits in both diagonal directions as well.

use siliconcraft_geometry::{Coord, Point, Rect, Slab};
use siliconcraft_pdk::LayerId;

use super::{Budget, Slopes};
use crate::Result;

/// The most items in one leaf.
const LEAF: usize = 8;

/// Limits of x, y, half of `x + y` and half of `x - y`, each rounded outwards.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Bounds {
    low: [Coord; 4],
    high: [Coord; 4],
}

impl Bounds {
    fn new(rect: Rect, diagonals: [[i128; 2]; 2]) -> Self {
        // Half of a sum or difference of two coordinates fits, but for 2^63 as an upper limit. Nothing else reaches that,
        // so the largest coordinate does as well.
        let below = |value: i128| Coord::try_from(value.div_euclid(2)).unwrap_or(Coord::MIN);
        let above = |value: i128| Coord::try_from((value + 1).div_euclid(2)).unwrap_or(Coord::MAX);
        let [[low_sum, high_sum], [low_difference, high_difference]] = diagonals;
        Self {
            low: [rect.min.x, rect.min.y, below(low_sum), below(low_difference)],
            high: [rect.max.x, rect.max.y, above(high_sum), above(high_difference)],
        }
    }

    fn of(slab: &Slab) -> Self {
        Self::new(slab.bounds(), slab.diagonals())
    }

    fn meet(&self, other: &Self) -> bool {
        (0..4).all(|at| self.low[at] <= other.high[at] && other.low[at] <= self.high[at])
    }

    fn around(&self, other: &Self) -> Self {
        Self { low: std::array::from_fn(|at| self.low[at].min(other.low[at])), high: std::array::from_fn(|at| self.high[at].max(other.high[at])) }
    }

    fn rect(&self) -> Rect {
        Rect { min: Point { x: self.low[0], y: self.low[1] }, max: Point { x: self.high[0], y: self.high[1] } }
    }

    /// The number of grid points in the box around it, or in the one that stands on a corner if that is smaller. The whole
    /// plane counts as the largest number.
    fn size(&self) -> u128 {
        let side = |at: usize| u128::from(self.high[at].abs_diff(self.low[at])) + 1;
        side(0).saturating_mul(side(1)).min(side(2).saturating_mul(side(3)).saturating_mul(2))
    }
}

fn around(bounds: impl Iterator<Item = Bounds>) -> Option<Bounds> {
    bounds.reduce(|a, b| a.around(&b))
}

/// What is looked for among the slabs.
pub(crate) struct Query {
    bounds: Bounds,
    /// The slab itself if it has a sloped side. Its box can be much larger than it is.
    sloped: Option<Slab>,
}

impl Query {
    pub(crate) fn slab(slab: &Slab) -> Self {
        Self { bounds: Bounds::of(slab), sloped: slab.as_rect().is_none().then_some(*slab) }
    }

    /// A rectangle, a line or a point.
    pub(crate) fn rect(rect: &Rect) -> Self {
        let Rect { min, max } = rect;
        let [left, bottom, right, top] = [min.x, min.y, max.x, max.y].map(i128::from);
        Self { bounds: Bounds::new(*rect, [[left + bottom, right + top], [left - top, right - bottom]]), sloped: None }
    }

    /// Whether something with these bounds can have what is looked for.
    fn may_meet(&self, bounds: &Bounds) -> bool {
        self.bounds.meet(bounds) && self.sloped.is_none_or(|slab| slab.meets(&bounds.rect()))
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Item {
    bounds: Bounds,
    slab: usize,
    node: usize,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Node {
    /// Around the remaining items. `None` once every item below has been taken.
    bounds: Option<Bounds>,
    start: usize,
    end: usize,
    /// The second child. The first child follows its parent directly. `None` in a leaf.
    second: Option<usize>,
}

/// A static bounding volume hierarchy over the slabs on one layer. Splitting at the median bounds its depth by the
/// logarithm of its size.
///
/// Every query takes a condition that only holds for a slab with a point in common with the query.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct SlabTree {
    layer: LayerId,
    items: Vec<Item>,
    nodes: Vec<Node>,
}

impl SlabTree {
    /// Index slabs by their numbers in `slopes`, each with the shape it belongs to.
    pub(crate) fn new(layer: LayerId, slopes: &Slopes, slabs: impl IntoIterator<Item = (usize, usize)>) -> Self {
        let items: Vec<_> = slabs.into_iter().map(|(slab, node)| Item { bounds: Bounds::of(slopes.slab(slab)), slab, node }).collect();
        let mut tree = Self { layer, nodes: Vec::with_capacity(items.len() / 2), items };
        if !tree.items.is_empty() {
            tree.build(0, tree.items.len(), 0);
        }
        tree
    }

    fn build(&mut self, start: usize, end: usize, depth: usize) {
        let index = self.nodes.len();
        let items = &mut self.items[start..end];
        self.nodes.push(Node { bounds: around(items.iter().map(|item| item.bounds)), start, end, second: None });
        if items.len() <= LEAF {
            return;
        }
        // Halve the items by the limit that leaves the smallest bounds, and on every other level by each limit in turn, as
        // the index of rectangles does.
        let middle = items.len() / 2;
        let mut halve = |limit: usize| {
            let key = |item: &Item| if limit < 4 { item.bounds.low[limit] } else { item.bounds.high[limit - 4] };
            items.select_nth_unstable_by_key(middle, |item| (key(item), item.slab));
            let size = |items: &[Item]| around(items.iter().map(|item| item.bounds)).map_or(0, |bounds| bounds.size());
            let (first, second) = items.split_at(middle);
            size(first).saturating_add(size(second))
        };
        let in_turn = depth / 2 % 8;
        let limit = if depth.is_multiple_of(2) { (0..8).min_by_key(|&limit| halve(limit)).unwrap_or(in_turn) } else { in_turn };
        halve(limit);
        self.build(start, start + middle, depth + 1);
        self.nodes[index].second = Some(self.nodes.len());
        self.build(start + middle, end, depth + 1);
    }

    /// The shape of one remaining slab that satisfies the condition.
    pub(crate) fn find(&self, slopes: &Slopes, budget: &Budget, query: &Query, condition: impl Fn(&Slab, usize) -> bool) -> Result<Option<usize>> {
        let mut found = None;
        self.visit(budget, query, |item| {
            let is_wanted = condition(slopes.slab(item.slab), item.node);
            if is_wanted {
                found = Some(item.node);
            }
            (is_wanted, is_wanted)
        })?;
        Ok(found)
    }

    /// Add the number of every remaining slab that satisfies the condition to `found`, and stop once it holds more than
    /// `most`.
    pub(crate) fn list(
        &self,
        slopes: &Slopes,
        budget: &Budget,
        query: &Query,
        condition: impl Fn(&Slab) -> bool,
        most: usize,
        found: &mut Vec<usize>,
    ) -> Result<()> {
        self.visit(budget, query, |item| {
            let is_wanted = condition(slopes.slab(item.slab));
            if is_wanted {
                found.push(item.slab);
            }
            (is_wanted, found.len() > most)
        })
    }

    /// Show every remaining item with bounds that meet the query to `look`, which says whether the item is wanted and
    /// whether to stop.
    fn visit(&self, budget: &Budget, query: &Query, mut look: impl FnMut(&Item) -> (bool, bool)) -> Result<()> {
        let mut pending = if self.nodes.is_empty() { Vec::new() } else { vec![0] };
        while let Some(index) = pending.pop() {
            budget.spend(self.layer, 0, 1)?;
            let node = &self.nodes[index];
            if !node.bounds.is_some_and(|bounds| query.may_meet(&bounds)) {
                continue;
            }
            if let Some(second) = node.second {
                pending.extend([second, index + 1]);
                continue;
            }
            for item in self.items[node.start..node.end].iter().filter(|item| query.bounds.meet(&item.bounds)) {
                let (is_wanted, is_enough) = look(item);
                if is_enough {
                    return Ok(());
                }
                if !is_wanted {
                    budget.spend(self.layer, 1, 0)?;
                }
            }
        }
        Ok(())
    }

    /// Remove every slab that satisfies the condition and add its shape to `taken`.
    pub(crate) fn take(
        &mut self,
        slopes: &Slopes,
        budget: &Budget,
        query: &Query,
        condition: impl Fn(&Slab) -> bool,
        taken: &mut Vec<usize>,
    ) -> Result<()> {
        if self.nodes.is_empty() { Ok(()) } else { self.take_below(0, budget, query, &|item: &Item| condition(slopes.slab(item.slab)), taken) }
    }

    fn take_below(&mut self, index: usize, budget: &Budget, query: &Query, is_wanted: &impl Fn(&Item) -> bool, taken: &mut Vec<usize>) -> Result<()> {
        let Node { bounds, start, mut end, second } = self.nodes[index];
        budget.spend(self.layer, 0, 1)?;
        if !bounds.is_some_and(|bounds| query.may_meet(&bounds)) {
            return Ok(());
        }
        let bounds = if let Some(second) = second {
            self.take_below(index + 1, budget, query, is_wanted, taken)?;
            self.take_below(second, budget, query, is_wanted, taken)?;
            around([index + 1, second].into_iter().filter_map(|child| self.nodes[child].bounds))
        } else {
            let mut next = start;
            while next < end {
                let item = &self.items[next];
                if !query.bounds.meet(&item.bounds) {
                    next += 1;
                } else if is_wanted(item) {
                    taken.push(item.node);
                    end -= 1;
                    self.items.swap(next, end);
                } else {
                    budget.spend(self.layer, 1, 0)?;
                    next += 1;
                }
            }
            around(self.items[start..end].iter().map(|item| item.bounds))
        };
        self.nodes[index] = Node { bounds, start, end, second };
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use proptest::prelude::*;
    use siliconcraft_geometry::{Polygon, Slabs};

    use super::*;

    const LAYER: LayerId = LayerId(1);

    fn budget(limit: u64) -> Budget {
        Budget::new("test", limit)
    }

    /// One shape for each triangle with a sloped edge, and the numbers of all slabs with their shapes.
    fn slopes(triangles: &[[Point; 3]]) -> (Slopes, Vec<(usize, usize)>) {
        let mut slopes = Slopes::default();
        for (node, corners) in triangles.iter().enumerate() {
            if let Ok(slabs) = Slabs::new(&Polygon { points: corners.to_vec() }) {
                slopes.push(node, corners, slabs.upright().iter().copied());
            }
        }
        let items = slopes.nodes().flat_map(|node| slopes.numbered(node)).collect();
        (slopes, items)
    }

    fn point(largest: i64) -> impl Strategy<Value = Point> {
        (-largest..=largest, -largest..=largest).prop_map(|(x, y)| Point { x, y })
    }

    /// Small triangles in a field of 128 nm, or some as large as the plane.
    fn triangles() -> impl Strategy<Value = Vec<[Point; 3]>> {
        let small = (point(64), point(9), point(9))
            .prop_map(|(at, a, b)| [at, Point { x: at.x + a.x, y: at.y + a.y }, Point { x: at.x + b.x, y: at.y + b.y }]);
        let end = || prop::sample::select(vec![Coord::MIN, Coord::MIN + 1, -1, 0, 1, Coord::MAX - 1, Coord::MAX]);
        let large = prop::array::uniform3((end(), end()).prop_map(|(x, y)| Point { x, y }));
        prop_oneof![prop::collection::vec(small, 1..120), prop::collection::vec(large, 1..40)]
    }

    proptest! {
        #![proptest_config(ProptestConfig::with_cases(400))]

        /// Whatever was taken before, the index finds the slabs that comparing all of them finds.
        #[test]
        fn the_index_finds_what_comparing_all_slabs_does(items in triangles(), queries in triangles()) {
            let (slopes, slabs) = slopes(&items);
            let (asked, others) = self::slopes(&queries);
            let budget = budget(u64::MAX);
            let (whole, mut tree) = (SlabTree::new(LAYER, &slopes, slabs.iter().copied()), SlabTree::new(LAYER, &slopes, slabs.iter().copied()));
            let mut left = slabs;
            for (at, (query, _)) in others.into_iter().enumerate() {
                let slab = asked.slab(query);
                let corner = slab.sides()[0].ends()[at % 2];
                let point = Rect { min: corner, max: corner };
                let by_point = |other: &Slab| other.contains(corner);
                let by_slab = |other: &Slab| slab.connects(other);
                let (query, rule): (_, &dyn Fn(&Slab) -> bool) = if at % 3 == 0 { (Query::rect(&point), &by_point) } else { (Query::slab(slab), &by_slab) };

                let (mut listed, mut expected) = (Vec::new(), Vec::new());
                tree.list(&slopes, &budget, &query, rule, usize::MAX, &mut listed)?;
                expected.extend(left.iter().filter(|(slab, _)| rule(slopes.slab(*slab))).map(|&(slab, _)| slab));
                listed.sort_unstable();
                prop_assert_eq!(&listed, &expected);
                let found = tree.find(&slopes, &budget, &query, |slab, _| rule(slab))?;
                prop_assert_eq!(found.is_some(), !expected.is_empty());
                prop_assert!(found.is_none_or(|node| expected.iter().any(|&slab| slopes.owner(slab) == Some(node))));
                let last = expected.last().and_then(|&slab| slopes.owner(slab));
                prop_assert_eq!(tree.find(&slopes, &budget, &query, |slab, node| Some(node) == last && rule(slab))?, last);

                let mut taken = Vec::new();
                tree.take(&slopes, &budget, &query, rule, &mut taken)?;
                taken.sort_unstable();
                let (gone, remaining): (Vec<_>, Vec<_>) = left.into_iter().partition(|(slab, _)| rule(slopes.slab(*slab)));
                prop_assert_eq!(taken, gone.iter().map(|&(_, node)| node).collect::<Vec<_>>());
                left = remaining;
            }
            prop_assert_eq!(whole.items.len(), slopes.slabs.len());
        }
    }

    /// Wires at 45 degrees whose boxes nearly coincide. Only the limits across tell them apart.
    #[test]
    fn a_wire_at_45_degrees_is_compared_with_its_neighbours_only() -> Result<()> {
        const WIRES: i64 = 1 << 10;
        let mut slopes = Slopes::default();
        for wire in 0..WIRES {
            let length = 100 * WIRES;
            let points =
                [(4 * wire, 0), (4 * wire + 2, 0), (4 * wire + 2 + length, length), (4 * wire + length, length)].map(|(x, y)| Point { x, y });
            slopes.push(wire as usize, &points, Slabs::new(&Polygon { points: points.to_vec() })?.upright().iter().copied());
        }
        let tree = SlabTree::new(LAYER, &slopes, slopes.nodes().flat_map(|node| slopes.numbered(node)));
        let budget = budget(100 * WIRES as u64);
        for wire in 0..WIRES as usize {
            let slab = slopes.slabs_of(wire)[0];
            let mut found = Vec::new();
            tree.list(&slopes, &budget, &Query::slab(&slab), |other| slab.connects(other), usize::MAX, &mut found)?;
            assert_eq!(found, [wire]);
        }
        Ok(())
    }
}
