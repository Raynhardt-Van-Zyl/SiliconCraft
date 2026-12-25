//! The levels against a full search, for placements in any order and any limit of the search.

use proptest::prelude::*;
use siliconcraft_geometry::Transform;

use super::*;
use crate::{Cell, CellView, LibraryId, ViewKind};

impl Nesting {
    pub(crate) fn allocations(&self) -> Vec<(usize, usize)> {
        self.masters.assert_rules();
        self.parents.assert_rules();
        [self.masters.allocations(), self.parents.allocations()].concat()
    }
}

impl Tables {
    /// Check the derived data of the hierarchy against the instances in the tables.
    pub(crate) fn assert_nesting(&self) {
        let mut placed: BTreeMap<(CellId, CellId), u64> = BTreeMap::new();
        for view in self.views.values() {
            for instance in view.instances.values() {
                *placed.entry((view.cell, instance.master)).or_default() += 1;
            }
        }
        let count = |of: fn(&Nesting) -> usize| -> usize { self.cells.values().map(|cell| of(&cell.derived)).sum() };
        assert_eq!((count(|nesting| nesting.masters.len()), count(|nesting| nesting.parents.len())), (placed.len(), placed.len()));
        for (&(parent, master), count) in &placed {
            let (above, below) = (self.nesting(parent).unwrap(), self.nesting(master).unwrap());
            assert_eq!(above.masters.get(&master), Some(count), "{parent:?} places {master:?}");
            assert!(below.parents.contains_key(&parent), "{master:?} is placed by {parent:?}");
            assert!(above.level <= below.level, "{parent:?} is above {master:?} that it places");
        }
    }
}

fn view_of(cell: CellId) -> ViewId {
    ViewId(1000 + cell.0)
}

fn instance(id: u64, master: CellId) -> Instance {
    Instance {
        id: InstanceId(id),
        name: format!("i{id}"),
        master,
        transform: Transform::default(),
        array: None,
        parameters: Vec::new(),
        placed_for: None,
    }
}

/// Cells numbered from 0, each with a layout and the instances listed as (cell, master).
fn tables(cells: u64, placed: &[(u64, u64)]) -> Tables {
    let ids = || (0..cells).map(CellId);
    let views = ids().map(|cell| {
        let inside = placed.iter().zip(5000..).filter(|((parent, _), _)| *parent == cell.0);
        let instances = inside.map(|(&(_, master), id)| (InstanceId(id), instance(id, CellId(master)))).collect();
        CellView { instances, ..CellView::empty(view_of(cell), cell, ViewKind::Layout) }
    });
    let cells = ids().map(|id| Cell { id, library: LibraryId(0), name: format!("c{}", id.0), views: vec![view_of(id)] });
    Tables::new(Vec::new(), cells.collect(), views.collect())
}

/// Whether `from` is or contains `to`, by a search of everything below it.
fn contains(placed: &[(u64, u64)], from: u64, to: u64) -> bool {
    let (mut pending, mut seen) = (vec![from], BTreeSet::new());
    while let Some(cell) = pending.pop() {
        if cell == to {
            return true;
        }
        if seen.insert(cell) {
            pending.extend(placed.iter().filter(|(parent, _)| *parent == cell).map(|&(_, master)| master));
        }
    }
    false
}

proptest! {
    #[test]
    fn a_placement_is_allowed_exactly_when_it_makes_no_cycle(
        limit in 0usize..5,
        loaded in 0usize..20,
        edits in prop::collection::vec((any::<prop::sample::Index>(), 0u64..9, 0u64..9), 1..60),
    ) {
        let mut tables = tables(9, &[]);
        let mut placed: Vec<(u64, (u64, u64))> = Vec::new();
        for (step, (pick, parent, master)) in edits.into_iter().enumerate() {
            if step == loaded {
                // Loading forgets the levels.
                let views = tables.views.values().map(|view| CellView::clone(view)).collect();
                tables = Tables::new(Vec::new(), tables.cells.values().map(|cell| Cell::clone(cell)).collect(), views);
            }
            if pick.index(4) == 0 && !placed.is_empty() {
                let (id, (parent, master)) = placed.swap_remove(pick.index(placed.len()));
                let removed = tables.remove_instance(view_of(CellId(parent)), InstanceId(id));
                prop_assert_eq!(removed.map(|instance| instance.master), Some(CellId(master)));
            } else {
                let pairs: Vec<_> = placed.iter().map(|&(_, pair)| pair).collect();
                let allowed = tables.allow_within(limit, CellId(parent), CellId(master));
                prop_assert_eq!(allowed.is_some(), !contains(&pairs, master, parent), "{} in {} with {:?}", master, parent, pairs);
                if let Some(allowed) = allowed {
                    let id = 5000 + step as u64;
                    tables.add_instance(view_of(CellId(parent)), instance(id, CellId(master)), allowed);
                    placed.push((id, (parent, master)));
                }
            }
            tables.assert_nesting();
        }
        prop_assert_eq!(tables.remove_instance(view_of(CellId(0)), InstanceId(1)), None);
        tables.assert_nesting();
    }

    #[test]
    fn the_first_instance_in_a_cycle_is_found(placed in prop::collection::vec((0u64..8, 0u64..8), 0..14)) {
        let tables = tables(8, &placed);
        // Views are visited in the order of their cells, and the instances of each in their own order.
        let mut order: Vec<_> = placed.iter().zip(5000..).collect();
        order.sort_by_key(|&(&(parent, _), id)| (parent, id));
        let expected = order.into_iter().find(|&(&(parent, master), _)| contains(&placed, master, parent));
        prop_assert_eq!(tables.cyclic_instance().map(|instance| instance.id), expected.map(|(_, id)| InstanceId(id)));
    }
}

/// Enough cells for searches that reach the limit, in an order without a pattern.
#[test]
fn a_large_hierarchy_placed_in_no_order_gives_up_long_searches_and_stays_exact() {
    const CELLS: u64 = 1200;
    let mut tables = tables(CELLS, &[]);
    let mut masters: BTreeMap<u64, Vec<u64>> = BTreeMap::new();
    let (mut state, mut refused) = (1u64, 0);
    for step in 0..6000 {
        let mut random = |below: u64| {
            state = state.wrapping_mul(0x5851_f42d_4c95_7f2d).wrapping_add(0x1405_7b7e_f767_814f);
            (state >> 33) % below
        };
        // Most placements put a cell a little further on. The others can close a cycle.
        let parent = random(CELLS - 10);
        let (parent, master) = if step % 5 == 4 { (random(CELLS), random(CELLS)) } else { (parent, parent + 1 + random(9)) };
        let (mut pending, mut seen) = (vec![master], BTreeSet::new());
        while let Some(cell) = pending.pop() {
            if seen.insert(cell) {
                pending.extend(masters.get(&cell).into_iter().flatten());
            }
        }
        let allowed = tables.allow_placement(CellId(parent), CellId(master));
        assert_eq!(allowed.is_some(), !seen.contains(&parent), "step {step}: {master} in {parent}");
        match allowed {
            Some(allowed) => {
                tables.add_instance(view_of(CellId(parent)), instance(5000 + step, CellId(master)), allowed);
                masters.entry(parent).or_default().push(master);
            }
            None => refused += 1,
        }
    }
    tables.assert_nesting();
    assert!(refused > 100, "only {refused} placements closed a cycle");
    let levels: BTreeSet<_> = tables.cells.values().map(|cell| cell.derived.level).collect();
    assert!(levels.len() > 2, "no search reached the limit: {levels:?}");
}

/// Two placements made and removed in turn raise a level every second time, because 300 cells place one
/// of the two and every search from it gives up. The answers stay exact, and no level rises by more than one.
#[test]
fn placements_made_again_after_removal_stay_exact_as_levels_rise() -> crate::Result<()> {
    const EDITS: u64 = 600;
    let (popular, other) = (CellId(0), CellId(1));
    let mut placed: Vec<(u64, u64)> = (4..304).map(|parent| (parent, popular.0)).collect();
    placed.extend([(popular.0, 2), (other.0, 2), (2, 3)]);
    let mut tables = tables(304, &placed);
    let highest = |tables: &Tables| tables.cells.values().map(|cell| cell.derived.level).max();
    for step in 0..EDITS {
        let (parent, master) = if step % 2 == 0 { (popular, other) } else { (other, popular) };
        let before = highest(&tables);
        let allowed = tables.allow_placement(parent, master).ok_or_else(|| crate::Refusal::invalid("test", format!("step {step} is refused")))?;
        tables.add_instance(view_of(parent), instance(9000 + step, master), allowed);
        assert!(tables.allow_placement(master, parent).is_none(), "step {step} would close a cycle");
        tables.assert_nesting();
        assert!(highest(&tables) <= before.map(|level| level + 1), "step {step}");
        tables.remove_instance(view_of(parent), InstanceId(9000 + step));
    }
    assert!(highest(&tables) > Some(EDITS / 3), "the levels hardly rose: {:?}", highest(&tables));
    Ok(())
}
