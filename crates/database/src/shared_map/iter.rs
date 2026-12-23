//! Reading a [`SharedMap`](super::SharedMap) in the order of its keys. A map of one leaf is read without
//! an allocation.

use std::iter::{FusedIterator, Zip};
use std::ops::{Bound, RangeBounds};
use std::slice;
use std::sync::Arc;

use super::{Child, Node, child_for};

/// The leaves of a map from one of its ends.
struct Leaves<'a, K, V> {
    /// The node to enter next.
    next: Option<&'a Node<K, V>>,
    /// The children still to come of each branch on the way to the current leaf.
    above: Vec<slice::Iter<'a, Child<K, V>>>,
}

impl<'a, K, V> Leaves<'a, K, V> {
    /// The next leaf. `take` takes a child from the end of the list that this walk started at.
    fn step(&mut self, take: impl Fn(&mut slice::Iter<'a, Child<K, V>>) -> Option<&'a Child<K, V>>) -> Option<(&'a [K], &'a [V])> {
        loop {
            let node = match self.next.take() {
                Some(node) => node,
                None => match take(self.above.last_mut()?) {
                    Some((_, child)) => child,
                    None => {
                        self.above.pop();
                        continue;
                    }
                },
            };
            match node {
                Node::Leaf { keys, values } => return Some((keys, values)),
                Node::Branch(children) => self.above.push(children.iter()),
            }
        }
    }
}

impl<K, V> Clone for Leaves<'_, K, V> {
    fn clone(&self) -> Self {
        Self { next: self.next, above: self.above.clone() }
    }
}

/// A walk over a map from both ends, which stops when it has given as many items as the map has. `I` is what
/// it reads of each leaf.
struct Walk<'a, K, V, I> {
    front: (I, Leaves<'a, K, V>),
    back: (I, Leaves<'a, K, V>),
    open: fn(&'a [K], &'a [V]) -> I,
    left: usize,
}

impl<'a, K, V, I: DoubleEndedIterator> Walk<'a, K, V, I> {
    fn new(root: Option<&'a Node<K, V>>, len: usize, open: fn(&'a [K], &'a [V]) -> I) -> Self {
        let end = || (open(&[], &[]), Leaves { next: root, above: Vec::new() });
        Self { front: end(), back: end(), open, left: len }
    }

    fn next(&mut self) -> Option<I::Item> {
        let (items, leaves) = &mut self.front;
        self.left = self.left.checked_sub(1)?;
        loop {
            if let Some(item) = items.next() {
                return Some(item);
            }
            let (keys, values) = leaves.step(Iterator::next)?;
            *items = (self.open)(keys, values);
        }
    }

    fn next_back(&mut self) -> Option<I::Item> {
        let (items, leaves) = &mut self.back;
        self.left = self.left.checked_sub(1)?;
        loop {
            if let Some(item) = items.next_back() {
                return Some(item);
            }
            let (keys, values) = leaves.step(DoubleEndedIterator::next_back)?;
            *items = (self.open)(keys, values);
        }
    }
}

impl<K, V, I: Clone> Clone for Walk<'_, K, V, I> {
    fn clone(&self) -> Self {
        Self { front: self.front.clone(), back: self.back.clone(), open: self.open, left: self.left }
    }
}

type Entries<'a, K, V> = Zip<slice::Iter<'a, K>, slice::Iter<'a, V>>;

macro_rules! walks {
    ($($(#[$doc:meta])* $name:ident, $items:ty, $item:ty, $open:expr;)*) => {
        $(
            $(#[$doc])*
            pub struct $name<'a, K, V>(Walk<'a, K, V, $items>);

            impl<'a, K, V> $name<'a, K, V> {
                pub(super) fn new(root: Option<&'a Node<K, V>>, len: usize) -> Self {
                    Self(Walk::new(root, len, $open))
                }
            }

            impl<K, V> Clone for $name<'_, K, V> {
                fn clone(&self) -> Self {
                    Self(self.0.clone())
                }
            }

            impl<'a, K, V> Iterator for $name<'a, K, V> {
                type Item = $item;

                fn next(&mut self) -> Option<Self::Item> {
                    self.0.next()
                }

                fn size_hint(&self) -> (usize, Option<usize>) {
                    (self.0.left, Some(self.0.left))
                }

                /// The last item, without a walk to it.
                fn last(mut self) -> Option<Self::Item> {
                    self.next_back()
                }
            }

            impl<K, V> DoubleEndedIterator for $name<'_, K, V> {
                fn next_back(&mut self) -> Option<Self::Item> {
                    self.0.next_back()
                }
            }

            impl<K, V> ExactSizeIterator for $name<'_, K, V> {}
            impl<K, V> FusedIterator for $name<'_, K, V> {}
        )*
    };
}

walks! {
    /// The entries of a map in the order of their keys, from [`SharedMap::iter`](super::SharedMap::iter).
    Iter, Entries<'a, K, V>, (&'a K, &'a V), |keys, values| keys.iter().zip(values);
    /// The keys of a map in ascending order, from [`SharedMap::keys`](super::SharedMap::keys).
    Keys, slice::Iter<'a, K>, &'a K, |keys, _| keys.iter();
    /// The values of a map in the order of their keys, from [`SharedMap::values`](super::SharedMap::values).
    Values, slice::Iter<'a, V>, &'a V, |_, values| values.iter();
}

/// Some entries of a map in the order of their keys, from [`SharedMap::range`](super::SharedMap::range).
///
/// It is made for ranges of a few entries: it starts without an allocation, and searches from the root for each
/// leaf after the first.
pub struct Range<'a, K, V> {
    root: Option<&'a Node<K, V>>,
    /// The entries of the current leaf that are still to come.
    entries: Entries<'a, K, V>,
    /// The highest key of the current leaf.
    last: Option<&'a K>,
    /// Where the range ends. `None` once it has ended.
    end: Option<Bound<K>>,
}

/// The first leaf at or below a node.
fn first_leaf<K, V>(mut node: &Node<K, V>) -> Option<(&[K], &[V])> {
    loop {
        match node {
            Node::Leaf { keys, values } => return Some((keys, values)),
            Node::Branch(children) => node = &children.first()?.1,
        }
    }
}

/// The leaf after the one that has this key.
fn leaf_after<'a, K: Ord, V>(mut node: &'a Node<K, V>, key: &K) -> Option<(&'a [K], &'a [V])> {
    let mut after = None;
    while let Node::Branch(children) = node {
        let at = child_for(children, key);
        after = children.get(at + 1).map(|(_, child)| &**child).or(after);
        node = &children.get(at)?.1;
    }
    first_leaf(after?)
}

impl<'a, K: Ord + Clone, V> Range<'a, K, V> {
    pub(super) fn new(root: Option<&'a Node<K, V>>, range: impl RangeBounds<K>) -> Self {
        let start = range.start_bound();
        let mut node = root;
        while let Some(Node::Branch(children)) = node {
            let at = match start {
                Bound::Included(key) | Bound::Excluded(key) => child_for(children, key),
                Bound::Unbounded => 0,
            };
            node = children.get(at).map(|(_, child)| &**child);
        }
        let (keys, values) = node.and_then(first_leaf).unwrap_or_default();
        let before = keys.partition_point(|key| match start {
            Bound::Included(start) => key < start,
            Bound::Excluded(start) => key <= start,
            Bound::Unbounded => false,
        });
        Self { root, entries: keys[before..].iter().zip(&values[before..]), last: keys.last(), end: Some(range.end_bound().cloned()) }
    }
}

impl<'a, K: Ord, V> Iterator for Range<'a, K, V> {
    type Item = (&'a K, &'a V);

    fn next(&mut self) -> Option<Self::Item> {
        let end = self.end.as_ref()?;
        loop {
            if let Some((key, value)) = self.entries.next() {
                let inside = match end {
                    Bound::Included(end) => key <= end,
                    Bound::Excluded(end) => key < end,
                    Bound::Unbounded => true,
                };
                if inside {
                    return Some((key, value));
                }
                break;
            }
            let Some((keys, values)) = self.root.zip(self.last).and_then(|(root, last)| leaf_after(root, last)) else {
                break;
            };
            self.entries = keys.iter().zip(values);
            self.last = keys.last();
        }
        self.end = None;
        None
    }
}

impl<K: Ord, V> FusedIterator for Range<'_, K, V> {}

/// The values of a map to change them, from [`SharedMap::values_mut`](super::SharedMap::values_mut).
pub struct ValuesMut<'a, K, V> {
    root: Option<&'a mut Arc<Node<K, V>>>,
    /// The children still to come of each branch on the way to the current leaf.
    above: Vec<slice::IterMut<'a, Child<K, V>>>,
    values: slice::IterMut<'a, V>,
}

impl<'a, K, V> ValuesMut<'a, K, V> {
    pub(super) fn new(root: Option<&'a mut Arc<Node<K, V>>>) -> Self {
        Self { root, above: Vec::new(), values: [].iter_mut() }
    }
}

impl<'a, K: Clone, V: Clone> Iterator for ValuesMut<'a, K, V> {
    type Item = &'a mut V;

    fn next(&mut self) -> Option<&'a mut V> {
        loop {
            if let Some(value) = self.values.next() {
                return Some(value);
            }
            let node = match self.root.take() {
                Some(root) => root,
                None => match self.above.last_mut()?.next() {
                    Some((_, child)) => child,
                    None => {
                        self.above.pop();
                        continue;
                    }
                },
            };
            match Arc::make_mut(node) {
                Node::Leaf { values, .. } => self.values = values.iter_mut(),
                Node::Branch(children) => self.above.push(children.iter_mut()),
            }
        }
    }
}
