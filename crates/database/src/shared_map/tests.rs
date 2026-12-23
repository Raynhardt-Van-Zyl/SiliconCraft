//! The map against a `BTreeMap`, which shares nothing with it, and its tree against the rules.

use std::collections::{BTreeMap, VecDeque};
use std::fmt::Debug;
use std::ops::Bound;

use proptest::prelude::*;
use proptest::sample::Index;

use super::*;

/// The size of an allocation as the documentation of undo states it, worked out in another way.
pub(crate) fn rounded(bytes: usize) -> usize {
    if bytes == 0 { 0 } else { bytes.next_multiple_of(16) + 16 }
}

/// A list as its address and what it takes. A list without an allocation is left out.
pub(crate) fn allocation<T>(list: &Vec<T>) -> Option<(usize, usize)> {
    let bytes = if size_of::<T>() == 0 { 0 } else { list.capacity() * size_of::<T>() };
    (bytes > 0).then(|| (list.as_ptr() as usize, rounded(bytes)))
}

/// A node, its depth, and whether it is the last of its level.
type Placed<'a, K, V> = (&'a Arc<Node<K, V>>, usize, bool);

impl<K, V, const N: usize> SharedMap<K, V, N> {
    /// Every node from the root down.
    fn nodes(&self) -> Vec<Placed<'_, K, V>> {
        let mut found: Vec<_> = self.root.iter().map(|root| (root, 0, true)).collect();
        let mut next = 0;
        while next < found.len() {
            let (node, depth, last) = found[next];
            if let Node::Branch(children) = &**node {
                found.extend(children.iter().enumerate().map(|(index, (_, child))| (child, depth + 1, last && index + 1 == children.len())));
            }
            next += 1;
        }
        found
    }

    /// Every allocation of the tree by its address, without what the values hold.
    pub(crate) fn allocations(&self) -> Vec<(usize, usize)> {
        let own = |node: &Arc<Node<K, V>>| {
            let (keys, values) = match &**node {
                Node::Leaf { keys, values } => (allocation(keys), allocation(values)),
                Node::Branch(children) => (allocation(children), None),
            };
            let node = (Arc::as_ptr(node) as usize, rounded(2 * size_of::<usize>() + size_of::<Node<K, V>>()));
            [Some(node), keys, values].into_iter().flatten()
        };
        self.nodes().into_iter().flat_map(|(node, ..)| own(node)).collect()
    }
}

impl<K: Ord + Debug, V, const N: usize> SharedMap<K, V, N> {
    /// Check the seven rules in the documentation of the module.
    pub(crate) fn assert_rules(&self) {
        fn has_room_for<T>(list: &Vec<T>, most: usize) {
            assert!(list.len() <= most, "{} entries", list.len());
            assert!(size_of::<T>() == 0 || list.capacity() <= most, "room for {}", list.capacity());
        }
        let nodes = self.nodes();
        let mut entries = 0;
        let mut leaf_depth = None;
        for &(node, depth, last) in &nodes {
            assert!(node.len() >= if last { 1 } else { N / 4 }, "{} entries in a node at depth {depth}", node.len());
            match &**node {
                Node::Leaf { keys, values } => {
                    has_room_for(keys, N);
                    has_room_for(values, N);
                    assert_eq!(keys.len(), values.len());
                    assert_eq!(*leaf_depth.get_or_insert(depth), depth);
                    entries += keys.len();
                }
                Node::Branch(children) => {
                    has_room_for(children, N);
                    assert!(depth > 0 || children.len() > 1, "a root with one child");
                    assert!(children.windows(2).all(|pair| pair[0].0 < pair[1].0), "bounds out of order");
                    for (index, (bound, child)) in children.iter().enumerate() {
                        if let Node::Branch(below) = &**child {
                            assert!(below[0].0 >= *bound, "the first bound of a branch is below its own");
                        }
                        let leaf_keys = keys_below(child);
                        assert!(leaf_keys.iter().all(|key| *key >= bound), "a key below the bound {bound:?}");
                        if let Some((next, _)) = children.get(index + 1) {
                            assert!(leaf_keys.iter().all(|key| *key < next), "a key at or above the next bound {next:?}");
                        }
                    }
                }
            }
        }
        assert_eq!(self.len, entries);
        assert_eq!(self.root.is_none(), entries == 0);
        assert!(self.root.iter().flat_map(|root| keys_below(root)).collect::<Vec<_>>().windows(2).all(|pair| pair[0] < pair[1]));
    }
}

fn keys_below<K, V>(node: &Node<K, V>) -> Vec<&K> {
    match node {
        Node::Leaf { keys, .. } => keys.iter().collect(),
        Node::Branch(children) => children.iter().flat_map(|(_, child)| keys_below(child)).collect(),
    }
}

/// The keys in each leaf.
fn leaves<V, const N: usize>(map: &SharedMap<u32, V, N>) -> Vec<Vec<u32>> {
    let nodes = map.nodes().into_iter();
    nodes.filter_map(|(node, ..)| if let Node::Leaf { keys, .. } = &**node { Some(keys.clone()) } else { None }).collect()
}

fn filled<const N: usize>(keys: impl IntoIterator<Item = u32>) -> SharedMap<u32, u32, N> {
    let mut map = SharedMap::default();
    for key in keys {
        assert_eq!(map.insert(key, key * 10), None);
        map.assert_rules();
    }
    map
}

fn assert_same<const N: usize>(map: &SharedMap<u32, u32, N>, model: &BTreeMap<u32, u32>) {
    map.assert_rules();
    assert_eq!((map.len(), map.is_empty()), (model.len(), model.is_empty()));
    assert_eq!(map.first_key_value(), model.first_key_value());
    assert!(map.iter().eq(model) && map.keys().eq(model.keys()) && map.values().eq(model.values()));
    for near in model.keys().flat_map(|&key| [key.saturating_sub(1), key, key + 1]).chain([0, u32::MAX]) {
        assert_eq!((map.get(&near), map.contains_key(&near)), (model.get(&near), model.contains_key(&near)), "{near}");
    }
}

/// What a map takes beside another one, by the addresses of every allocation of both.
fn by_address<const N: usize>(map: &SharedMap<u32, u32, N>, other: &SharedMap<u32, u32, N>) -> usize {
    let shared: BTreeMap<_, _> = other.allocations().into_iter().collect();
    map.allocations().iter().filter(|(address, _)| !shared.contains_key(address)).map(|(_, bytes)| bytes).sum()
}

fn beside<const N: usize>(map: &SharedMap<u32, u32, N>, other: &SharedMap<u32, u32, N>) -> usize {
    map.bytes_beside(other, |_, _| 0)
}

#[derive(Debug, Clone)]
enum Op {
    Insert { key: Index, value: u32 },
    InsertMany { from: Index, step: u32, count: u32 },
    Append { count: u32 },
    Replace { pick: Index, value: u32 },
    Change { key: Index, value: u32 },
    ChangeAll { by: u32 },
    Remove { pick: Index },
    RemoveMissing { key: Index },
    RemoveMany { from: Index, count: usize },
    RemoveLast { count: usize },
    Retain { every: u32 },
    Collect,
    Keep,
    Return { kept: Index },
}

fn any_op(most: u32) -> impl Strategy<Value = Op> {
    let pick = any::<Index>;
    prop_oneof![
        3 => (pick(), any::<u32>()).prop_map(|(key, value)| Op::Insert { key, value }),
        2 => (pick(), 1u32..5, 1..most).prop_map(|(from, step, count)| Op::InsertMany { from, step, count }),
        2 => (1..most).prop_map(|count| Op::Append { count }),
        1 => (pick(), any::<u32>()).prop_map(|(pick, value)| Op::Replace { pick, value }),
        1 => (pick(), any::<u32>()).prop_map(|(key, value)| Op::Change { key, value }),
        1 => (1u32..9).prop_map(|by| Op::ChangeAll { by }),
        3 => pick().prop_map(|pick| Op::Remove { pick }),
        1 => pick().prop_map(|key| Op::RemoveMissing { key }),
        3 => (pick(), 1..2 * most as usize).prop_map(|(from, count)| Op::RemoveMany { from, count }),
        1 => (1..2 * most as usize).prop_map(|count| Op::RemoveLast { count }),
        1 => (2u32..9).prop_map(|every| Op::Retain { every }),
        1 => Just(Op::Collect),
        3 => Just(Op::Keep),
        1 => pick().prop_map(|kept| Op::Return { kept }),
    ]
}

/// Edit a map and a `BTreeMap` in the same way, and check them against each other after each edit. Every copy
/// that was kept meanwhile has to stay as it was.
fn follow_the_model<const N: usize>(start: u32, ops: Vec<Op>) {
    let mut map: SharedMap<u32, u32, N> = (0..start).map(|index| (index * 3, index)).collect();
    let mut model: BTreeMap<u32, u32> = (0..start).map(|index| (index * 3, index)).collect();
    let mut kept = vec![(map.clone(), model.clone())];
    assert_same(&map, &model);
    for op in ops {
        let keys: Vec<u32> = model.keys().copied().collect();
        let beyond = keys.last().map_or(0, |last| last + 1);
        let any_key = |key: Index| key.index(beyond as usize + 5) as u32;
        let picked = |pick: Index, count: usize| {
            let first = if keys.is_empty() { 0 } else { pick.index(keys.len()) };
            keys[first..keys.len().min(first + count)].to_vec()
        };
        match op {
            Op::Insert { key, value } => assert_eq!(map.insert(any_key(key), value), model.insert(any_key(key), value)),
            Op::InsertMany { from, step, count } => {
                let entries = (0..count).map(|index| (any_key(from) + index * step, index));
                map.extend(entries.clone());
                model.extend(entries);
            }
            Op::Append { count } => {
                for key in beyond..beyond + count {
                    assert_eq!((map.insert(key, key), model.insert(key, key)), (None, None));
                }
            }
            Op::Replace { pick, value } => {
                let before = leaves(&map);
                for key in picked(pick, 1) {
                    assert_eq!(map.insert(key, value), model.insert(key, value));
                }
                assert_eq!(leaves(&map), before, "a new value moves no other");
            }
            Op::Change { key, value } => {
                let (held, expected) = (map.get_mut(&any_key(key)), model.get_mut(&any_key(key)));
                assert_eq!(held, expected);
                held.into_iter().chain(expected).for_each(|held| *held = value);
            }
            Op::ChangeAll { by } => map.values_mut().chain(model.values_mut()).for_each(|value| *value = value.wrapping_mul(by)),
            Op::Remove { pick } => {
                for key in picked(pick, 1) {
                    assert_eq!(map.remove(&key), model.remove(&key));
                }
            }
            Op::RemoveMissing { key } => {
                let missing = (any_key(key)..).find(|key| !model.contains_key(key)).unwrap_or(u32::MAX);
                assert_eq!(map.remove(&missing), None);
            }
            Op::RemoveMany { from, count } => {
                for key in picked(from, count) {
                    assert_eq!(map.remove(&key), model.remove(&key));
                    map.assert_rules();
                }
            }
            Op::RemoveLast { count } => {
                for key in keys.iter().rev().take(count) {
                    assert_eq!(map.remove(key), model.remove(key));
                    map.assert_rules();
                }
            }
            Op::Retain { every } => {
                map.retain(|key, value| key % every != 0 || value % 2 == 0);
                model.retain(|key, value| key % every != 0 || *value % 2 == 0);
            }
            Op::Collect => map = map.iter().map(|(&key, &value)| (key, value)).collect(),
            Op::Keep => kept.push((map.clone(), model.clone())),
            Op::Return { kept: pick } => (map, model) = kept[pick.index(kept.len())].clone(),
        }
        assert_same(&map, &model);
        let (last, _) = &kept[kept.len() - 1];
        assert_eq!((beside(&map, last), beside(last, &map)), (by_address(&map, last), by_address(last, &map)));
    }
    assert_eq!((format!("{map:?}"), format!("{map:#?}")), (format!("{model:?}"), format!("{model:#?}")));
    for (copy, expected) in &kept {
        assert_same(copy, expected);
        assert_eq!(*copy == map, *expected == model);
        assert_eq!(beside(copy, &map), by_address(copy, &map));
    }
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(200))]

    #[test]
    fn a_map_with_4_entries_in_a_node_follows_the_model(start in 0u32..60, ops in prop::collection::vec(any_op(20), 1..40)) {
        follow_the_model::<4>(start, ops);
    }

    #[test]
    fn a_map_with_8_entries_in_a_node_follows_the_model(start in 0u32..200, ops in prop::collection::vec(any_op(50), 1..30)) {
        follow_the_model::<8>(start, ops);
    }
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(60))]

    #[test]
    fn a_map_with_32_entries_in_a_node_follows_the_model(start in prop_oneof![0u32..100, 900u32..1500], ops in prop::collection::vec(any_op(300), 1..20)) {
        follow_the_model::<32>(start, ops);
    }
}

/// Take items from both ends in the order of `ends`, and compare each with a list.
fn assert_ends<T: PartialEq + Debug>(mut walk: impl DoubleEndedIterator<Item = T> + ExactSizeIterator + Clone, ends: &[bool]) {
    let mut expected: VecDeque<T> = walk.clone().collect();
    assert_eq!(walk.clone().last(), walk.clone().next_back());
    for &back in ends {
        assert_eq!((walk.len(), walk.size_hint()), (expected.len(), (expected.len(), Some(expected.len()))));
        let (item, next) = if back { (walk.next_back(), expected.pop_back()) } else { (walk.next(), expected.pop_front()) };
        assert_eq!(item, next);
    }
    assert!(walk.rev().eq(expected.into_iter().rev()));
}

proptest! {
    #[test]
    fn a_map_can_be_read_from_both_ends(keys in prop::collection::btree_set(0u32..200, 0..80), ends in prop::collection::vec(any::<bool>(), 0..90)) {
        let map: SharedMap<u32, u32, 4> = keys.iter().map(|&key| (key, key + 1)).collect();
        prop_assert!(map.iter().map(|(&key, &value)| (key, value)).eq(keys.iter().map(|&key| (key, key + 1))));
        assert_ends(map.iter(), &ends);
        assert_ends(map.keys(), &ends);
        assert_ends(map.values(), &ends);
    }

    /// Every pair of bounds, also those for which a `BTreeMap` panics.
    #[test]
    fn a_range_has_the_entries_between_its_bounds(
        keys in prop::collection::btree_set(0u32..60, 0..40),
        removed in prop::collection::vec(0u32..60, 0..20),
        start in 0u32..62,
        end in 0u32..62,
    ) {
        let mut map: SharedMap<u32, (), 4> = keys.iter().map(|&key| (key, ())).collect();
        // A removed first key leaves a bound below the keys of its leaf.
        map.retain(|key, ()| !removed.contains(key));
        for from in [Bound::Included(start), Bound::Excluded(start), Bound::Unbounded] {
            for to in [Bound::Included(end), Bound::Excluded(end), Bound::Unbounded] {
                let after = |key: u32| match from { Bound::Included(start) => key >= start, Bound::Excluded(start) => key > start, Bound::Unbounded => true };
                let before = |key: u32| match to { Bound::Included(end) => key <= end, Bound::Excluded(end) => key < end, Bound::Unbounded => true };
                let expected = keys.iter().copied().filter(|key| !removed.contains(key) && after(*key) && before(*key));
                let mut range = map.range((from, to));
                prop_assert!(range.by_ref().map(|(&key, ())| key).eq(expected), "{:?} to {:?}", from, to);
                prop_assert_eq!(range.next(), None, "it stays at its end");
            }
        }
    }
}

#[test]
fn an_insertion_fills_nodes_in_order_and_halves_them_otherwise() {
    assert_eq!(leaves(&filled::<4>(1..=5)), [vec![1, 2, 3, 4], vec![5]]);
    assert_eq!(leaves(&filled::<4>((1..=5).rev())), [vec![1, 2, 3], vec![4, 5]]);
    let full = leaves(&filled::<32>(0..1000));
    assert_eq!(full.iter().map(Vec::len).collect::<Vec<_>>(), [vec![32; 31], vec![8]].concat());
    // A branch that is full keeps all children but the last.
    let deep = filled::<4>(0..100);
    let branches: Vec<_> =
        deep.nodes().into_iter().filter(|(node, _, last)| matches!(***node, Node::Branch(_)) && !last).map(|(node, ..)| node.len()).collect();
    assert!(branches.len() > 8 && branches.iter().all(|&len| len == 3), "{branches:?}");
}

#[test]
fn a_removal_joins_a_small_node_with_its_neighbour() {
    let mut map = filled::<4>(1..=5);
    let mut remove = |key, expected: &[&[u32]]| {
        assert_eq!(map.remove(&key), Some(key * 10));
        map.assert_rules();
        assert_eq!(leaves(&map), expected);
    };
    remove(5, &[&[1, 2], &[3, 4]]);
    remove(4, &[&[1, 2], &[3]]);
    remove(3, &[&[1, 2]]);
    remove(1, &[&[2]]);
    remove(2, &[]);

    let mut map = filled::<8>(1..=17);
    assert_eq!(map.remove(&17), Some(170));
    assert_eq!(leaves(&map), [(1..=8).collect(), vec![9, 10, 11, 12], vec![13, 14, 15, 16]]);
    (1..=6).for_each(|key| assert_eq!(map.remove(&key), Some(key * 10)));
    assert_eq!(leaves(&map), [vec![7, 8], vec![9, 10, 11, 12], vec![13, 14, 15, 16]]);
    assert_eq!(map.remove(&7), Some(70));
    assert_eq!(leaves(&map), [vec![8, 9, 10, 11, 12], vec![13, 14, 15, 16]]);
    map.assert_rules();
}

#[test]
fn the_order_of_the_edits_cannot_be_seen() {
    let upwards = filled::<4>(0..300);
    let downwards = filled::<4>((0..300).rev());
    // 7 and 300 have no common divisor, so this visits every key once.
    let mixed = filled::<4>((0..300).map(|index| index * 7 % 300));
    let mut through_removals = filled::<4>(0..500);
    through_removals.retain(|&key, _| key < 300);
    let expected = format!("{upwards:?}");
    for other in [downwards, mixed, through_removals] {
        assert_ne!(leaves(&other), leaves(&upwards));
        assert!(other == upwards && upwards == other);
        assert_eq!(format!("{other:?}"), expected);
    }
    let mut other = upwards.clone();
    assert!(other == upwards);
    other.values_mut().last().into_iter().for_each(|value| *value += 1);
    assert!(other != upwards);
    other.remove(&299);
    assert!(other != upwards);
}

#[test]
fn collecting_a_key_again_keeps_the_last_value() {
    let map: SharedMap<u32, char> = [(2, 'a'), (1, 'b'), (2, 'c'), (1, 'd'), (2, 'e')].into_iter().collect();
    assert_eq!(format!("{map:?}"), "{1: 'd', 2: 'e'}");
    assert_eq!((map.len(), SharedMap::<u32, char>::new().len()), (2, 0));
    // Enough entries for a sort that is not stable to mix up those of one key.
    let many: SharedMap<u32, u32> = (0..700).map(|index| (index * 5 % 7, index)).collect();
    let model: BTreeMap<u32, u32> = (0..700).map(|index| (index * 5 % 7, index)).collect();
    assert!(many.iter().eq(&model), "{many:?}");
}

/// A node with two `u64` lists has 48 bytes. Each block is rounded up to 16 and takes 16 more.
#[test]
fn the_bytes_of_a_map_are_those_of_the_nodes_it_does_not_share() {
    assert_eq!([0, 1, 16, 17, 104].map(block), [0, 32, 32, 48, 128]);
    let bytes = |a: &SharedMap<u64, u64, 32>, b: &SharedMap<u64, u64, 32>| a.bytes_beside(b, |_, _| 0);
    let mut map = SharedMap::<u64, u64, 32>::default();
    map.extend([(1, 10), (2, 20)]);
    let mut copy = map.clone();
    assert_eq!((bytes(&map, &copy), bytes(&copy, &map)), (0, 0));
    copy.insert(2, 21);
    let node = block(16 + size_of::<Node<u64, u64>>());
    // The original has room for four entries, and the copy for the two that it has.
    assert_eq!((bytes(&map, &copy), bytes(&copy, &map)), (node + 48 + 48, node + 32 + 32));
    assert_eq!(node, 80);
    let nothing = SharedMap::default();
    assert_eq!((bytes(&map, &nothing), bytes(&nothing, &map)), (176, 0));
    // What the values hold counts for the entries of those nodes.
    assert_eq!(map.bytes_beside(&nothing, |&key, &value| (key + value) as usize), 176 + 11 + 22);
    assert_eq!(map.bytes_beside(&map.clone(), |_, _| 1000), 0);
}

/// Without an entry for it, an edit has nothing to copy.
#[test]
fn an_edit_that_finds_nothing_copies_nothing() {
    let map = filled::<4>((0..100).map(|index| index * 2));
    let mut copy = map.clone();
    assert_eq!(copy.get_mut(&31), None);
    assert_eq!((copy.remove(&31), copy.remove(&999)), (None, None));
    copy.retain(|_, _| true);
    let _ = copy.values_mut();
    assert_eq!((beside(&copy, &map), beside(&map, &copy)), (0, 0));
    assert!(copy.root.as_ref().zip(map.root.as_ref()).is_some_and(|(a, b)| Arc::ptr_eq(a, b)));

    // An edit copies one path, and later edits of the same leaf copy nothing more.
    let depth = map.nodes().last().map_or(0, |&(_, depth, _)| depth + 1);
    let not_shared = |copy: &SharedMap<u32, u32, 4>| {
        let shared: Vec<_> = map.nodes().into_iter().map(|(node, ..)| Arc::as_ptr(node)).collect();
        copy.nodes().into_iter().filter(|(node, ..)| !shared.contains(&Arc::as_ptr(node))).count()
    };
    assert_eq!((depth, not_shared(&copy)), (4, 0));
    copy.values_mut().next().into_iter().for_each(|value| *value = 7);
    assert_eq!(not_shared(&copy), depth);
    copy.insert(0, 8);
    copy.insert(2, 9);
    assert_eq!(not_shared(&copy), depth);
    copy.values_mut().for_each(|value| *value = 7);
    assert_eq!(not_shared(&copy), map.nodes().len());
    assert_eq!(map, filled::<4>((0..100).map(|index| index * 2)));

    // Entries added at the end share every full leaf.
    let mut longer = map.clone();
    (200..230).for_each(|key| assert_eq!(longer.insert(key, key), None));
    let copied: Vec<_> = leaves(&longer).into_iter().filter(|keys| keys[0] < 196).collect();
    assert!(not_shared(&longer) < 20 && leaves(&map).starts_with(&copied), "{} nodes", not_shared(&longer));
}

/// Lists of `()` have no allocation and room without end.
#[test]
fn a_map_without_values_is_a_set() {
    let set: SharedMap<(u64, u64), (), 4> = (0..50).map(|index| ((index % 7, index), ())).collect();
    set.assert_rules();
    assert_eq!(set.range((3, 0)..=(3, u64::MAX)).map(|(&(_, id), ())| id).collect::<Vec<_>>(), [3, 10, 17, 24, 31, 38, 45]);
    let bytes: usize = set.allocations().iter().map(|(_, bytes)| bytes).sum();
    assert_eq!(set.bytes_beside(&SharedMap::default(), |_, ()| 0), bytes);
}
