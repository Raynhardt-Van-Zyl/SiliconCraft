//! Exact spatial indexes for layout bounds.
//!
//! - Design: DESIGN_SPEC.md §7.3
//! - Milestone: M1

use std::cmp::Reverse;
use std::collections::{BTreeMap, BinaryHeap};

use siliconcraft_geometry::{Point, Rect};
pub use siliconcraft_refusal::{Refusal, Result};

/// One indexed item: its bounding box and the caller's key.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entry<K> {
    pub bbox: Rect,
    pub key: K,
}

/// An incremental spatial index over closed bounding boxes.
///
/// The tree is a balanced binary bounding volume hierarchy. Each key is unique, while
/// different keys may have identical bounds. Zero-width and zero-height boxes are allowed.
#[derive(Debug, Clone)]
pub struct RTree<K> {
    root: Option<usize>,
    nodes: Vec<Node<K>>,
    free: Vec<usize>,
    leaves: BTreeMap<K, usize>,
}

#[derive(Debug, Clone)]
struct Node<K> {
    parent: Option<usize>,
    bbox: Rect,
    height: usize,
    contents: Contents<K>,
}

#[derive(Debug, Clone)]
enum Contents<K> {
    Leaf(K),
    Branch([usize; 2]),
    Vacant,
}

impl<K> Node<K> {
    fn children(&self) -> Option<[usize; 2]> {
        match self.contents {
            Contents::Branch(children) => Some(children),
            _ => None,
        }
    }
}

impl<K> Default for RTree<K> {
    fn default() -> Self {
        Self { root: None, nodes: Vec::new(), free: Vec::new(), leaves: BTreeMap::new() }
    }
}

impl<K> RTree<K> {
    /// Number of entries.
    pub fn len(&self) -> Result<usize> {
        Ok(self.leaves.len())
    }

    /// Whether the tree is empty.
    pub fn is_empty(&self) -> Result<bool> {
        Ok(self.leaves.is_empty())
    }
}

impl<K: Clone + Ord> RTree<K> {
    /// Build a balanced tree in bulk. Refuses duplicate keys and inverted boxes.
    pub fn bulk_load(mut entries: Vec<Entry<K>>) -> Result<Self> {
        const WHAT: &str = "spatial::RTree::bulk_load";
        for entry in &entries {
            validate(WHAT, &entry.bbox)?;
        }
        entries.sort_unstable_by(|a, b| a.key.cmp(&b.key));
        if entries.windows(2).any(|entries| entries[0].key == entries[1].key) {
            return Err(Refusal::invalid(WHAT, "duplicate key"));
        }

        let mut tree = Self::default();
        let mut leaves: Vec<_> = entries.into_iter().map(|entry| tree.add_leaf(entry)).collect();
        if !leaves.is_empty() {
            tree.root = Some(tree.build_balanced(&mut leaves));
        }
        Ok(tree)
    }

    /// Insert one entry. Refuses a duplicate key or inverted box before changing the tree.
    pub fn insert(&mut self, entry: Entry<K>) -> Result<()> {
        const WHAT: &str = "spatial::RTree::insert";
        validate(WHAT, &entry.bbox)?;
        if self.leaves.contains_key(&entry.key) {
            return Err(Refusal::invalid(WHAT, "duplicate key"));
        }

        let sibling = self.root.map(|root| self.choose_leaf(root, &entry.bbox));
        let leaf = self.add_leaf(entry);
        if let Some(sibling) = sibling {
            let parent = self.nodes[sibling].parent;
            let branch = self.add_branch([sibling, leaf]);
            self.replace_child(parent, sibling, branch);
            self.repair_upward(parent);
        } else {
            self.root = Some(leaf);
        }
        Ok(())
    }

    /// Remove the entry with this key. Returns whether it was present.
    pub fn remove(&mut self, key: &K) -> Result<bool> {
        let Some(leaf) = self.leaves.remove(key) else {
            return Ok(false);
        };
        if let Some(parent) = self.nodes[leaf].parent
            && let Some(children) = self.nodes[parent].children()
        {
            let sibling = children[usize::from(children[0] == leaf)];
            let ancestor = self.nodes[parent].parent;
            self.replace_child(ancestor, parent, sibling);
            self.release(parent);
            self.repair_upward(ancestor);
        } else {
            self.root = None;
        }
        self.release(leaf);
        Ok(true)
    }

    /// Keys whose boxes overlap or touch the area, in ascending key order.
    pub fn query(&self, area: &Rect) -> Result<Vec<K>> {
        validate("spatial::RTree::query", area)?;
        let mut pending: Vec<_> = self.root.into_iter().collect();
        let mut found = Vec::new();
        while let Some(id) = pending.pop() {
            let node = &self.nodes[id];
            if node.bbox.intersects(area)? {
                match &node.contents {
                    Contents::Leaf(key) => found.push(key.clone()),
                    Contents::Branch(children) => pending.extend(children),
                    Contents::Vacant => {}
                }
            }
        }
        found.sort_unstable();
        Ok(found)
    }

    /// Up to `count` keys ordered by exact squared Euclidean distance to their boxes, then key.
    /// The distance is zero inside a box or on its boundary.
    pub fn nearest(&self, point: Point, count: usize) -> Result<Vec<K>> {
        let count = count.min(self.leaves.len());
        let Some(root) = self.root.filter(|_| count > 0) else {
            return Ok(Vec::new());
        };
        let mut pending = BinaryHeap::from([Reverse((squared_distance(point, &self.nodes[root].bbox), root))]);
        let mut best: BinaryHeap<(_, &K)> = BinaryHeap::new();
        while let Some(Reverse((distance, id))) = pending.pop() {
            // Equal lower bounds can still yield a better key at the same distance.
            if best.len() == count && best.peek().is_some_and(|&(worst, _)| distance > worst) {
                break;
            }
            match &self.nodes[id].contents {
                Contents::Leaf(key) if best.len() < count => best.push((distance, key)),
                Contents::Leaf(key) => {
                    let candidate = (distance, key);
                    if let Some(mut worst) = best.peek_mut()
                        && candidate < *worst
                    {
                        *worst = candidate;
                    }
                }
                Contents::Branch(children) => {
                    pending.extend(children.iter().map(|&child| Reverse((squared_distance(point, &self.nodes[child].bbox), child))));
                }
                Contents::Vacant => {}
            }
        }
        Ok(best.into_sorted_vec().into_iter().map(|(_, key)| key.clone()).collect())
    }

    fn allocate(&mut self, node: Node<K>) -> usize {
        if let Some(id) = self.free.pop() {
            self.nodes[id] = node;
            id
        } else {
            let id = self.nodes.len();
            self.nodes.push(node);
            id
        }
    }

    fn release(&mut self, id: usize) {
        self.nodes[id].contents = Contents::Vacant;
        self.free.push(id);
    }

    fn add_leaf(&mut self, entry: Entry<K>) -> usize {
        let key = entry.key.clone();
        let id = self.allocate(Node { parent: None, bbox: entry.bbox, height: 0, contents: Contents::Leaf(entry.key) });
        self.leaves.insert(key, id);
        id
    }

    fn branch(&self, children: [usize; 2], parent: Option<usize>) -> Node<K> {
        let [left, right] = children.map(|child| &self.nodes[child]);
        Node { parent, bbox: union(&left.bbox, &right.bbox), height: 1 + left.height.max(right.height), contents: Contents::Branch(children) }
    }

    fn add_branch(&mut self, children: [usize; 2]) -> usize {
        let id = self.allocate(self.branch(children, None));
        for child in children {
            self.nodes[child].parent = Some(id);
        }
        id
    }

    fn set_children(&mut self, id: usize, children: [usize; 2]) {
        self.nodes[id] = self.branch(children, self.nodes[id].parent);
        for child in children {
            self.nodes[child].parent = Some(id);
        }
    }

    fn replace_child(&mut self, parent: Option<usize>, old: usize, new: usize) {
        if let Some(parent) = parent {
            if let Some(mut children) = self.nodes[parent].children() {
                children[usize::from(children[0] != old)] = new;
                self.set_children(parent, children);
            }
        } else {
            self.nodes[new].parent = None;
            self.root = Some(new);
        }
    }

    /// The input is nonempty. Splitting at the median bounds the initial height, even for
    /// identical boxes. Doubled centre coordinates retain the exact order without division.
    fn build_balanced(&mut self, leaves: &mut [usize]) -> usize {
        if let [leaf] = leaves {
            return *leaf;
        }
        let bbox = leaves[1..].iter().fold(self.nodes[leaves[0]].bbox, |acc, &leaf| union(&acc, &self.nodes[leaf].bbox));
        let vertical = bbox.min.y.abs_diff(bbox.max.y) > bbox.min.x.abs_diff(bbox.max.x);
        let middle = leaves.len() / 2;
        leaves.select_nth_unstable_by_key(middle, |&leaf| {
            let rect = self.nodes[leaf].bbox;
            let x = i128::from(rect.min.x) + i128::from(rect.max.x);
            let y = i128::from(rect.min.y) + i128::from(rect.max.y);
            if vertical { (y, x, leaf) } else { (x, y, leaf) }
        });
        let (left, right) = leaves.split_at_mut(middle);
        let children = [self.build_balanced(left), self.build_balanced(right)];
        self.add_branch(children)
    }

    fn choose_leaf(&self, mut current: usize, bbox: &Rect) -> usize {
        while let Some([left, right]) = self.nodes[current].children() {
            let cost = |id: usize| {
                let node = &self.nodes[id];
                let expanded = half_perimeter(&union(&node.bbox, bbox));
                (expanded - half_perimeter(&node.bbox), expanded, node.height, id)
            };
            current = if cost(left) <= cost(right) { left } else { right };
        }
        current
    }

    fn repair_upward(&mut self, mut pending: Option<usize>) {
        while let Some(id) = pending {
            let root = self.rebalance(id);
            pending = self.nodes[root].parent;
        }
    }

    fn rebalance(&mut self, id: usize) -> usize {
        let Some(children) = self.nodes[id].children() else {
            return id;
        };
        self.set_children(id, children);
        let [left, right] = children.map(|child| self.nodes[child].height);
        if left.abs_diff(right) <= 1 {
            return id;
        }

        let heavy = usize::from(right > left);
        let child = children[heavy];
        if let Some(grandchildren) = self.nodes[child].children()
            && self.nodes[grandchildren[heavy]].height < self.nodes[grandchildren[1 - heavy]].height
        {
            self.promote(child, 1 - heavy);
        }
        self.promote(id, heavy)
    }

    /// Bring one child up a level, moving its inner subtree to the demoted branch.
    fn promote(&mut self, id: usize, side: usize) -> usize {
        let Some(mut children) = self.nodes[id].children() else {
            return id;
        };
        let promoted = children[side];
        let Some(mut grandchildren) = self.nodes[promoted].children() else {
            return id;
        };
        let parent = self.nodes[id].parent;
        children[side] = grandchildren[1 - side];
        grandchildren[1 - side] = id;
        self.set_children(id, children);
        self.set_children(promoted, grandchildren);
        self.replace_child(parent, id, promoted);
        promoted
    }
}

fn validate(what: &'static str, bbox: &Rect) -> Result<()> {
    if bbox.min.x > bbox.max.x || bbox.min.y > bbox.max.y {
        return Err(Refusal::invalid(what, format!("inverted bounding box {bbox:?}")));
    }
    Ok(())
}

fn union(a: &Rect, b: &Rect) -> Rect {
    Rect { min: Point { x: a.min.x.min(b.min.x), y: a.min.y.min(b.min.y) }, max: Point { x: a.max.x.max(b.max.x), y: a.max.y.max(b.max.y) } }
}

fn half_perimeter(bbox: &Rect) -> u128 {
    u128::from(bbox.min.x.abs_diff(bbox.max.x)) + u128::from(bbox.min.y.abs_diff(bbox.max.y))
}

fn squared_distance(point: Point, bbox: &Rect) -> (bool, u128) {
    let x = u128::from(point.x.abs_diff(point.x.clamp(bbox.min.x, bbox.max.x)));
    let y = u128::from(point.y.abs_diff(point.y.clamp(bbox.min.y, bbox.max.y)));
    // Each squared gap fits in u128. Their sum can have a 129th bit, compared first.
    let (low, high) = (x * x).overflowing_add(y * y);
    (high, low)
}

#[cfg(test)]
mod tests;
