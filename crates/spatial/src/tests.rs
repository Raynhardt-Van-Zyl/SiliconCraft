use std::collections::BTreeSet;

use super::*;

fn entry(key: usize) -> Entry<usize> {
    let x = i64::try_from(key).unwrap() * 10;
    Entry { key, bbox: Rect::from_corners(Point { x, y: -2 }, Point { x: x + 1, y: 2 }) }
}

fn assert_structure(tree: &RTree<usize>) {
    fn walk(tree: &RTree<usize>, reached: &mut BTreeSet<usize>, id: usize, parent: Option<usize>) {
        assert!(reached.insert(id), "a node is reachable by two paths");
        let node = &tree.nodes[id];
        assert_eq!(node.parent, parent);
        match node.contents {
            Contents::Leaf(key) => {
                assert_eq!(node.height, 0);
                assert_eq!(tree.leaves.get(&key), Some(&id));
                assert_eq!(node.bbox, entry(key).bbox);
            }
            Contents::Branch([left, right]) => {
                for child in [left, right] {
                    walk(tree, reached, child, Some(id));
                }
                let [left, right] = [left, right].map(|child| &tree.nodes[child]);
                assert!(left.height.abs_diff(right.height) <= 1, "unbalanced branch {id}");
                assert_eq!(node.height, 1 + left.height.max(right.height));
                assert_eq!(node.bbox, left.bbox.union(&right.bbox).unwrap());
            }
            Contents::Vacant => panic!("a vacant node is reachable"),
        }
    }

    let mut reached = BTreeSet::new();
    if let Some(root) = tree.root {
        walk(tree, &mut reached, root, None);
    }
    assert_eq!(reached.len(), (2 * tree.leaves.len()).saturating_sub(1));
    assert!(tree.leaves.values().all(|id| reached.contains(id)));
    for &id in &tree.free {
        assert!(reached.insert(id), "a free slot is reachable or listed twice");
        assert!(matches!(tree.nodes[id].contents, Contents::Vacant));
    }
    assert_eq!(reached.len(), tree.nodes.len());
}

#[test]
fn monotone_edits_stay_balanced_and_reuse_slots() -> Result<()> {
    let mut tree = RTree::default();
    for key in 0..513 {
        tree.insert(entry(key))?;
        assert_structure(&tree);
    }
    let node_count = tree.nodes.len();

    for key in (0..513).step_by(3) {
        assert!(tree.remove(&key)?);
        assert_structure(&tree);
    }
    for key in (0..513).rev().step_by(3) {
        let key = key - 2;
        tree.insert(entry(key))?;
        assert_structure(&tree);
    }
    assert_eq!(tree.nodes.len(), node_count);
    for key in (0..513).rev() {
        assert!(tree.remove(&key)?);
        assert_structure(&tree);
    }
    assert!(tree.is_empty()?);
    Ok(())
}

#[test]
fn bulk_tree_keeps_separated_boxes_in_separated_branches() -> Result<()> {
    let mut tree = RTree::bulk_load((0..1024).rev().map(entry).collect())?;
    assert_structure(&tree);

    let root = tree.root.unwrap();
    let [left, right] = tree.nodes[root].children().unwrap();
    let first = entry(0).bbox;
    assert!(tree.nodes[left].bbox.intersects(&first)?);
    assert!(!tree.nodes[right].bbox.intersects(&first)?);
    assert_eq!(tree.query(&first)?, [0]);

    for key in (0..1024).step_by(7) {
        assert!(tree.remove(&key)?);
        assert_structure(&tree);
    }
    assert_eq!(tree.nearest(Point::default(), 3)?, [1, 2, 3]);
    Ok(())
}
