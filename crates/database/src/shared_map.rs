//! An ordered map whose copies share what they have in common.
//!
//! [`SharedMap`] is a tree with all entries in its leaves (a B+ tree) and every node behind an [`Arc`]. A
//! copy takes one pointer. An edit copies the nodes from the root to one leaf that other copies still use,
//! and works in place on nodes that no other copy has. So a step of undo keeps a few small nodes of a large
//! view, and not the view.
//!
//! The rules of the tree, for nodes of at most `N` entries:
//!
//! 1. The keys ascend strictly over the whole map.
//! 2. All leaves are at the same depth.
//! 3. No node has more than `N` entries, or room for more.
//! 4. A node has at least `N / 4` entries. The root and the last node of each level can have fewer.
//! 5. A root with children has at least two, and an empty map has no root.
//! 6. The length of the map is the number of its entries.
//! 7. Each child has a bound in its branch. Its keys are at or above that bound and below the next one, and
//!    the first bound of a branch is not below the bound that the branch has itself.
//!
//! A map of 2^64 entries would be 22 nodes deep, so nothing here depends on the size of a design for its use of
//! the stack.

use std::fmt;
use std::mem;
use std::ops::RangeBounds;
use std::sync::Arc;

mod iter;
#[cfg(test)]
pub(crate) mod tests;

pub use iter::{Iter, Keys, Range, Values, ValuesMut};

/// The most entries in a node. The unit tests of this crate use small nodes, so that small designs have deep
/// trees.
///
/// A copied leaf copies its shapes with all their points, and a deeper tree is slower to search.
const NODE: usize = if cfg!(test) { 4 } else { 32 };

/// An ordered map whose copies share every node that no edit has touched. It reads like a `BTreeMap`: in the
/// order of its keys, whatever the order in which they were added.
///
/// `N` is the most entries in a node, at least 4. Only tests choose it.
///
/// There is no `Index`, because `map[&key]` would have to panic without the key. Use [`SharedMap::get`].
pub struct SharedMap<K, V, const N: usize = NODE> {
    root: Option<Arc<Node<K, V>>>,
    len: usize,
}

#[derive(Clone)]
enum Node<K, V> {
    /// The keys in ascending order, and their values at the same positions.
    Leaf { keys: Vec<K>, values: Vec<V> },
    /// The nodes below, each with its bound.
    Branch(Vec<Child<K, V>>),
}

type Child<K, V> = (K, Arc<Node<K, V>>);

impl<K, V> Node<K, V> {
    fn empty() -> Self {
        Self::Leaf { keys: Vec::new(), values: Vec::new() }
    }

    fn len(&self) -> usize {
        match self {
            Self::Leaf { keys, .. } => keys.len(),
            Self::Branch(children) => children.len(),
        }
    }

    /// The first entry in or below this node.
    fn first(&self) -> Option<(&K, &V)> {
        let mut node = self;
        loop {
            match node {
                Self::Leaf { keys, values } => return keys.first().zip(values.first()),
                Self::Branch(children) => node = &children.first()?.1,
            }
        }
    }

    /// The bytes of the node itself, without what its values hold.
    fn bytes(&self) -> usize {
        let lists = match self {
            Self::Leaf { keys, values } => list_block(keys).saturating_add(list_block(values)),
            Self::Branch(children) => list_block(children),
        };
        shared_block::<Self>().saturating_add(lists)
    }
}

/// About how much an allocation of this many bytes takes: what allocators round it up to, and their own
/// record of it.
pub(crate) fn block(bytes: usize) -> usize {
    if bytes == 0 { 0 } else { bytes.div_ceil(16).saturating_add(1).saturating_mul(16) }
}

/// The allocation of a list, with the room it does not use. A list of nothing but `()` has no allocation.
pub(crate) fn list_block<T>(list: &Vec<T>) -> usize {
    block(list.capacity().saturating_mul(size_of::<T>()))
}

/// The allocation of a value behind an [`Arc`], which has two counters.
pub(crate) fn shared_block<T>() -> usize {
    block(2 * size_of::<usize>() + size_of::<T>())
}

/// The child that has a key, if any has: the last whose bound is not above it.
fn child_for<K: Ord, V>(children: &[Child<K, V>], key: &K) -> usize {
    children.partition_point(|(bound, _)| bound <= key).saturating_sub(1)
}

/// Put an item in a list, which gets room for twice as many when it is full, and for `most` at most. The usual
/// growth would give a copied list of 20 items room for 40.
fn put<T>(list: &mut Vec<T>, at: usize, item: T, most: usize) {
    if list.len() == list.capacity() {
        let room = list.len().saturating_mul(2).min(most).max(4);
        list.reserve_exact(room.saturating_sub(list.len()));
    }
    list.insert(at, item);
}

/// Move everything to the left if that is at most `most` items. Otherwise each list gets half of them, the
/// smaller half to the left.
fn even_out<T>(left: &mut Vec<T>, right: &mut Vec<T>, most: usize) {
    let count = left.len() + right.len();
    let to_left = if count <= most { count } else { count / 2 };
    let mut all = mem::take(left).into_iter().chain(mem::take(right));
    left.reserve_exact(to_left);
    left.extend(all.by_ref().take(to_left));
    right.reserve_exact(count - to_left);
    right.extend(all);
}

/// Take the second half off a full node. `append` says that the entry to come is above all others in the map:
/// then the node stays as full as it can be, so that a map built in order has full nodes.
fn split<K: Clone, V: Clone>(full: &mut Arc<Node<K, V>>, key: &K, append: bool) -> Child<K, V> {
    if append && matches!(**full, Node::Leaf { .. }) {
        return (key.clone(), Arc::new(Node::empty()));
    }
    match Arc::make_mut(full) {
        Node::Leaf { keys, values } => {
            let half = keys.len() / 2;
            let (keys, values) = (keys.split_off(half), values.split_off(half));
            (keys.first().unwrap_or(key).clone(), Arc::new(Node::Leaf { keys, values }))
        }
        Node::Branch(children) => {
            let stay = if append { children.len() - 1 } else { children.len() / 2 };
            let moved = children.split_off(stay);
            (moved.first().map_or(key, |(bound, _)| bound).clone(), Arc::new(Node::Branch(moved)))
        }
    }
}

/// Join a child with its right neighbour, or share out their entries if they are too many for one node.
fn join<K: Clone, V: Clone>(children: &mut Vec<Child<K, V>>, left: usize, most: usize) {
    let Some([(_, here), (bound, next)]) = children.get_mut(left..left + 2) else {
        return;
    };
    match (Arc::make_mut(here), Arc::make_mut(next)) {
        (Node::Leaf { keys, values }, Node::Leaf { keys: next_keys, values: next_values }) => {
            even_out(keys, next_keys, most);
            even_out(values, next_values, most);
            if let Some(first) = next_keys.first() {
                *bound = first.clone();
            }
        }
        (Node::Branch(below), Node::Branch(next_below)) => {
            even_out(below, next_below, most);
            if let Some((first, _)) = next_below.first() {
                *bound = first.clone();
            }
        }
        // All leaves are at the same depth, so neighbours are of the same kind.
        _ => {}
    }
    if next.len() == 0 {
        children.remove(left + 1);
    }
}

impl<K, V> SharedMap<K, V> {
    /// An empty map. It allocates nothing.
    pub fn new() -> Self {
        Self::default()
    }
}

impl<K, V, const N: usize> SharedMap<K, V, N> {
    /// How many entries it has.
    pub fn len(&self) -> usize {
        self.len
    }

    /// Whether it has no entries.
    pub fn is_empty(&self) -> bool {
        self.len == 0
    }

    /// The entry with the lowest key.
    pub fn first_key_value(&self) -> Option<(&K, &V)> {
        self.root.as_deref()?.first()
    }

    fn last_key(&self) -> Option<&K> {
        let mut node = self.root.as_deref()?;
        loop {
            match node {
                Node::Leaf { keys, .. } => return keys.last(),
                Node::Branch(children) => node = &children.last()?.1,
            }
        }
    }

    /// The entries in the order of their keys.
    pub fn iter(&self) -> Iter<'_, K, V> {
        Iter::new(self.root.as_deref(), self.len)
    }

    /// The keys in ascending order.
    pub fn keys(&self) -> Keys<'_, K, V> {
        Keys::new(self.root.as_deref(), self.len)
    }

    /// The values in the order of their keys.
    pub fn values(&self) -> Values<'_, K, V> {
        Values::new(self.root.as_deref(), self.len)
    }
}

impl<K: Ord, V, const N: usize> SharedMap<K, V, N> {
    /// The value of a key.
    pub fn get(&self, key: &K) -> Option<&V> {
        let mut node = self.root.as_deref()?;
        loop {
            match node {
                Node::Leaf { keys, values } => return values.get(keys.binary_search(key).ok()?),
                Node::Branch(children) => node = &children.get(child_for(children, key))?.1,
            }
        }
    }

    /// Whether it has an entry with this key.
    pub fn contains_key(&self, key: &K) -> bool {
        self.get(key).is_some()
    }

    /// The entries with keys in a range, in ascending order. A range that ends before it starts has none.
    pub fn range(&self, range: impl RangeBounds<K>) -> Range<'_, K, V>
    where
        K: Clone,
    {
        Range::new(self.root.as_deref(), range)
    }

    /// Whether the search for this key passes this very node.
    fn passes(&self, key: &K, wanted: &Arc<Node<K, V>>) -> bool {
        let mut next = self.root.as_ref();
        while let Some(node) = next {
            if Arc::ptr_eq(node, wanted) {
                return true;
            }
            next = match &**node {
                Node::Leaf { .. } => None,
                Node::Branch(children) => children.get(child_for(children, key)).map(|(_, child)| child),
            };
        }
        false
    }

    /// About how many bytes the nodes take that `other` does not have, with what `held` says for each entry in
    /// them.
    ///
    /// If the other map has a node too, its search for a key in that node leads there. The bound of the node
    /// would not do, because it can be another one in each map.
    pub(crate) fn bytes_beside(&self, other: &Self, mut held: impl FnMut(&K, &V) -> usize) -> usize {
        let mut bytes = 0usize;
        let mut pending: Vec<_> = self.root.iter().collect();
        while let Some(node) = pending.pop() {
            if node.first().is_some_and(|(key, _)| other.passes(key, node)) {
                continue;
            }
            bytes = bytes.saturating_add(node.bytes());
            match &**node {
                Node::Leaf { keys, values } => {
                    bytes = keys.iter().zip(values).fold(bytes, |bytes, (key, value)| bytes.saturating_add(held(key, value)));
                }
                Node::Branch(children) => pending.extend(children.iter().map(|(_, child)| child)),
            }
        }
        bytes
    }
}

impl<K: Ord + Clone, V: Clone, const N: usize> SharedMap<K, V, N> {
    /// Set the value of a key and return the one it had.
    pub fn insert(&mut self, key: K, value: V) -> Option<V> {
        const { assert!(N >= 4, "a node needs room for at least four entries") };
        let append = self.last_key().is_none_or(|last| *last < key);
        if !append && let Some(held) = self.get_mut(&key) {
            return Some(mem::replace(held, value));
        }

        let root = self.root.get_or_insert_with(|| Arc::new(Node::empty()));
        if root.len() == N {
            // The walk below splits the old root, as it does with every other full node on its way.
            let bound = match &**root {
                Node::Leaf { keys, .. } => keys.first(),
                Node::Branch(children) => children.first().map(|(bound, _)| bound),
            };
            let bound = bound.unwrap_or(&key).clone();
            let mut above = Vec::with_capacity(4);
            above.push((bound, mem::replace(root, Arc::new(Node::empty()))));
            *root = Arc::new(Node::Branch(above));
        }
        let mut node = Arc::make_mut(root);
        loop {
            match node {
                Node::Leaf { keys, values } => {
                    let at = keys.partition_point(|held| *held < key);
                    put(keys, at, key, N);
                    put(values, at, value, N);
                    self.len += 1;
                    return None;
                }
                Node::Branch(children) => {
                    let mut at = child_for(children, &key);
                    if children[at].0 > key {
                        children[at].0 = key.clone();
                    }
                    if children[at].1.len() == N {
                        let (bound, second) = split(&mut children[at].1, &key, append);
                        let after = bound <= key;
                        put(children, at + 1, (bound, second), N);
                        at += usize::from(after);
                    }
                    node = Arc::make_mut(&mut children[at].1);
                }
            }
        }
    }

    /// Remove a key and return its value. Nothing is copied if there is no such key.
    pub fn remove(&mut self, key: &K) -> Option<V> {
        if !self.contains_key(key) {
            return None;
        }
        let mut node = Arc::make_mut(self.root.as_mut()?);
        let removed = loop {
            match node {
                Node::Leaf { keys, values } => {
                    let at = keys.binary_search(key).ok()?;
                    keys.remove(at);
                    break values.remove(at);
                }
                Node::Branch(children) => {
                    let mut at = child_for(children, key);
                    // A node that could become too small gets entries of its neighbour before the walk enters it.
                    if children[at].1.len() <= N / 4 {
                        let left = if at + 1 < children.len() { at } else { at.saturating_sub(1) };
                        join(children, left, N);
                        at = child_for(children, key);
                    }
                    node = Arc::make_mut(&mut children[at].1);
                }
            }
        };
        self.len -= 1;
        // Joining can leave the root with one child, which then takes its place.
        while let Some(Node::Branch(children)) = self.root.as_mut().map(Arc::make_mut)
            && children.len() == 1
        {
            self.root = children.pop().map(|(_, child)| child);
        }
        if self.len == 0 {
            self.root = None;
        }
        Some(removed)
    }

    /// The value of a key, to change it. Nothing is copied if there is no such key.
    pub fn get_mut(&mut self, key: &K) -> Option<&mut V> {
        if !self.contains_key(key) {
            return None;
        }
        let mut node = Arc::make_mut(self.root.as_mut()?);
        loop {
            match node {
                Node::Leaf { keys, values } => return values.get_mut(keys.binary_search(key).ok()?),
                Node::Branch(children) => {
                    let at = child_for(children, key);
                    node = Arc::make_mut(&mut children.get_mut(at)?.1);
                }
            }
        }
    }

    /// The values in the order of their keys, to change them. It copies every shared node that it comes to,
    /// so use [`Self::get_mut`] to change a few of many values.
    pub fn values_mut(&mut self) -> ValuesMut<'_, K, V> {
        ValuesMut::new(self.root.as_mut())
    }

    /// Remove the entries that `keep` is false for. Nothing is copied if it is true for all.
    pub fn retain(&mut self, mut keep: impl FnMut(&K, &V) -> bool) {
        let unwanted: Vec<K> = self.iter().filter(|(key, value)| !keep(key, value)).map(|(key, _)| key.clone()).collect();
        for key in &unwanted {
            self.remove(key);
        }
    }
}

/// A copy shares every node with the original.
impl<K, V, const N: usize> Clone for SharedMap<K, V, N> {
    fn clone(&self) -> Self {
        Self { root: self.root.clone(), len: self.len }
    }
}

impl<K, V, const N: usize> Default for SharedMap<K, V, N> {
    fn default() -> Self {
        Self { root: None, len: 0 }
    }
}

/// Maps are equal when their entries are, however their trees came about. One node is always equal to itself,
/// because an [`Eq`] value is.
impl<K: Eq, V: Eq, const N: usize> PartialEq for SharedMap<K, V, N> {
    fn eq(&self, other: &Self) -> bool {
        let same_root = self.root.as_ref().zip(other.root.as_ref()).is_some_and(|(a, b)| Arc::ptr_eq(a, b));
        self.len == other.len && (same_root || self.iter().eq(other))
    }
}

impl<K: Eq, V: Eq, const N: usize> Eq for SharedMap<K, V, N> {}

impl<K: fmt::Debug, V: fmt::Debug, const N: usize> fmt::Debug for SharedMap<K, V, N> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_map().entries(self).finish()
    }
}

/// The last of several values for one key is kept, as in every map of the standard library.
impl<K: Ord + Clone, V: Clone, const N: usize> FromIterator<(K, V)> for SharedMap<K, V, N> {
    fn from_iter<I: IntoIterator<Item = (K, V)>>(entries: I) -> Self {
        let mut entries: Vec<_> = entries.into_iter().collect();
        // In order, every entry is appended, which is faster and gives full nodes. The sort is stable.
        entries.sort_by(|(a, _), (b, _)| a.cmp(b));
        let mut map = Self::default();
        map.extend(entries);
        map
    }
}

impl<K: Ord + Clone, V: Clone, const N: usize> Extend<(K, V)> for SharedMap<K, V, N> {
    fn extend<I: IntoIterator<Item = (K, V)>>(&mut self, entries: I) {
        for (key, value) in entries {
            self.insert(key, value);
        }
    }
}

impl<'a, K, V, const N: usize> IntoIterator for &'a SharedMap<K, V, N> {
    type Item = (&'a K, &'a V);
    type IntoIter = Iter<'a, K, V>;

    fn into_iter(self) -> Iter<'a, K, V> {
        self.iter()
    }
}
