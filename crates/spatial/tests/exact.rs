use std::collections::{BTreeMap, btree_map::Entry as MapEntry};

use proptest::prelude::*;
use siliconcraft_geometry::{Point, Rect};
use siliconcraft_spatial::{Entry, RTree, Refusal, Result};

fn point(x: i64, y: i64) -> Point {
    Point { x, y }
}

fn rect(x0: i64, y0: i64, x1: i64, y1: i64) -> Rect {
    Rect { min: point(x0, y0), max: point(x1, y1) }
}

#[test]
fn closed_intersections_and_nearest_ties_follow_key_order() -> Result<()> {
    let entries = vec![
        Entry { key: 9, bbox: rect(-5, 0, -1, 0) },
        Entry { key: 2, bbox: rect(1, 0, 1, 0) },
        Entry { key: 1, bbox: rect(-1, -3, 1, -2) },
        Entry { key: 7, bbox: rect(1, -1, 2, 1) },
        Entry { key: 4, bbox: rect(1, 0, 1, 0) },
    ];

    let bulk = RTree::bulk_load(entries.clone())?;
    let reversed = RTree::bulk_load(entries.iter().rev().cloned().collect())?;
    let mut inserted = RTree::default();
    for entry in entries {
        inserted.insert(entry)?;
    }

    for tree in [bulk, reversed, inserted] {
        assert_eq!(tree.query(&rect(-1, 0, 1, 0))?, [2, 4, 7, 9]);
        assert_eq!(tree.query(&rect(2, 1, 3, 2))?, [7]); // Corner contact.
        assert!(tree.nearest(point(0, 0), 0)?.is_empty());
        assert_eq!(tree.nearest(point(0, 0), 2)?, [2, 4]);
        assert_eq!(tree.nearest(point(0, 0), usize::MAX)?, [2, 4, 7, 9, 1]);
    }
    Ok(())
}

#[test]
fn rejected_entries_and_queries_leave_existing_keys_and_bounds_intact() -> Result<()> {
    let original = Entry { key: 12, bbox: rect(-4, -4, 4, 4) };
    let duplicate = Entry { key: 12, bbox: rect(20, 20, 24, 24) };
    let inverted = Entry { key: 1, bbox: rect(0, 4, 0, 2) };
    let mut tree = RTree::bulk_load(vec![original.clone()])?;

    assert!(matches!(RTree::bulk_load(vec![original.clone(), duplicate.clone()]), Err(Refusal::Invalid { .. })));
    assert!(matches!(RTree::bulk_load(vec![original, inverted.clone()]), Err(Refusal::Invalid { .. })));
    assert!(matches!(tree.insert(duplicate.clone()), Err(Refusal::Invalid { .. })));
    assert!(matches!(tree.insert(inverted.clone()), Err(Refusal::Invalid { .. })));
    assert!(matches!(tree.query(&inverted.bbox), Err(Refusal::Invalid { .. })));
    assert_eq!(tree.len()?, 1);
    assert_eq!(tree.query(&rect(0, 0, 0, 0))?, [12]);
    assert!(tree.query(&duplicate.bbox)?.is_empty());

    assert!(tree.remove(&12)?);
    assert!(!tree.remove(&12)?);
    assert!(tree.is_empty()?);
    assert!(tree.nearest(point(0, 0), 5)?.is_empty());
    tree.insert(duplicate)?;
    assert!(tree.query(&rect(0, 0, 0, 0))?.is_empty());
    assert_eq!(tree.query(&rect(20, 20, 20, 20))?, [12]);
    Ok(())
}

#[test]
fn nearest_orders_distances_across_the_full_coordinate_range() -> Result<()> {
    let (lo, hi) = (i64::MIN, i64::MAX);
    let tree = RTree::bulk_load(vec![
        Entry { key: 1, bbox: rect(hi, hi, hi, hi) },
        Entry { key: 4, bbox: rect(hi, hi - 1, hi, hi - 1) },
        Entry { key: 5, bbox: rect(hi, lo + 7, hi, lo + 7) },
        Entry { key: 7, bbox: rect(hi, lo, hi, lo) },
        Entry { key: 8, bbox: rect(lo, lo, hi, hi) },
        Entry { key: 9, bbox: rect(lo + 1, lo + 1, lo + 1, lo + 1) },
    ])?;

    assert_eq!(tree.query(&rect(lo, lo, hi, hi))?, [1, 4, 5, 7, 8, 9]);
    assert_eq!(tree.nearest(point(lo, lo), 1)?, [8]);
    // Keys 7 and 5 exceed i128::MAX and differ by only 49.
    // Keys 4 and 1 also exceed u128::MAX, so the carry changes their rank.
    assert_eq!(tree.nearest(point(lo, lo), 5)?, [8, 9, 7, 5, 4]);
    assert_eq!(tree.nearest(point(lo, lo), 6)?, [8, 9, 7, 5, 4, 1]);
    Ok(())
}

fn boxes() -> impl Strategy<Value = Rect> {
    (-25i64..=25, -25i64..=25, 0i64..=10, 0i64..=10).prop_map(|(x, y, width, height)| rect(x, y, x + width, y + height))
}

#[derive(Debug)]
enum Edit {
    Insert(u8, Rect),
    Remove(u8),
}

fn edits() -> impl Strategy<Value = Edit> {
    prop_oneof![3 => (0u8..24, boxes()).prop_map(|(key, bbox)| Edit::Insert(key, bbox)), 2 => (0u8..24).prop_map(Edit::Remove)]
}

fn intersect(a: &Rect, b: &Rect) -> bool {
    let x = a.min.x.max(b.min.x)..=a.max.x.min(b.max.x);
    let y = a.min.y.max(b.min.y)..=a.max.y.min(b.max.y);
    !x.is_empty() && !y.is_empty()
}

fn distance_squared(area: &Rect, point: Point) -> i128 {
    // The generator uses small coordinates, so this linear oracle needs no carry.
    let x = (point.x - area.max.x).max(area.min.x - point.x).max(0);
    let y = (point.y - area.max.y).max(area.min.y - point.y).max(0);
    i128::from(x).pow(2) + i128::from(y).pow(2)
}

proptest! {
    #[test]
    fn successive_edits_match_linear_box_queries(
        steps in prop::collection::vec((edits(), boxes(), -30i64..=30, -30i64..=30, 0usize..28), 1..80)
    ) {
        let mut tree = RTree::default();
        let mut model = BTreeMap::new();

        for (edit, query, x, y, count) in steps {
            match edit {
                Edit::Insert(key, bbox) => {
                    let result = tree.insert(Entry { key, bbox });
                    match model.entry(key) {
                        MapEntry::Occupied(_) => {
                            prop_assert!(matches!(&result, Err(Refusal::Invalid { .. })), "duplicate key {key} yielded {result:?}");
                        }
                        MapEntry::Vacant(entry) => {
                            result?;
                            entry.insert(bbox);
                        }
                    }
                }
                Edit::Remove(key) => prop_assert_eq!(tree.remove(&key)?, model.remove(&key).is_some()),
            }

            let hits: Vec<_> = model.iter().filter(|(_, bbox)| intersect(bbox, &query)).map(|(&key, _)| key).collect();
            let q = point(x, y);
            let mut ordered: Vec<_> = model.iter().map(|(&key, bbox)| (distance_squared(bbox, q), key)).collect();
            ordered.sort_unstable();
            let nearest: Vec<_> = ordered.into_iter().take(count).map(|(_, key)| key).collect();

            prop_assert_eq!(tree.len()?, model.len());
            prop_assert_eq!(tree.is_empty()?, model.is_empty());
            prop_assert_eq!(tree.query(&query)?, hits);
            prop_assert_eq!(tree.nearest(q, count)?, nearest);
        }
    }
}
