//! Which cells contain which, and whether one more placement would make a cell contain itself.
//!
//! Searching everything below a master for each placement takes quadratic time in a deep hierarchy.
//! Every cell therefore has a level, and no cell is on a higher level than a cell it places. A master
//! on a higher level than the cell that places it cannot contain that cell, so most placements need no
//! search. The others need a search upwards within one level. If that takes too many steps, the master
//! goes up a level instead, with what it contains. This follows the two-way search in M. A. Bender,
//! J. T. Fineman, S. Gilbert and R. E. Tarjan, "A New Approach to Incremental Cycle Detection and
//! Related Problems", ACM Transactions on Algorithms 12(2). The levels only save time. The answer is
//! that of a full search whatever they are, as long as no cell is above one that it places.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use super::Tables;
use super::bytes::map_beside;
use crate::shared_map::Keys;
use crate::{CellId, Instance, InstanceId, SharedMap, ViewId};

/// How many placements a search upwards follows before it gives up. A new level needs a search that gave
/// up, through this many placements of cells on the level below. While nothing is removed there are
/// therefore few levels: at most one for each 256 distinct placements made since loading. A placement
/// takes up to 256 steps to search, and is followed again each time the cell with it goes up a level.
/// More steps for the search would mean fewer levels. The two are even at 65,536 distinct placements.
///
/// Removing placements and making them again can use the same 256 for one level after another. Each
/// placement then takes at most one walk over everything below its master, like a full search.
const SEARCH_LIMIT: usize = 256;

/// The place of a cell in the hierarchy, over all of its views.
#[derive(Clone, Default)]
pub(crate) struct Nesting {
    /// Not above the level of any cell it places. Its value depends on the order of the edits and means
    /// nothing else. A placement adds one level at most, so it cannot overflow.
    level: u64,
    /// The cells it places, with how many instances place each.
    masters: SharedMap<CellId, u64>,
    /// The cells that place it.
    parents: SharedMap<CellId, ()>,
}

impl Nesting {
    /// About how many bytes this takes beside the place of the cell in the other design.
    pub(super) fn bytes_beside(&self, other: Option<&Self>) -> usize {
        let Self { level: _, masters, parents } = self;
        let masters = map_beside(masters, other.map(|other| &other.masters), |_, _| 0);
        masters.saturating_add(map_beside(parents, other.map(|other| &other.parents), |_, ()| 0))
    }
}

/// A placement that keeps the hierarchy free of cycles, and the cells it puts on another level.
pub(crate) struct Allowed {
    parent: CellId,
    master: CellId,
    level: u64,
    raised: BTreeSet<CellId>,
}

impl Tables {
    fn nesting(&self, cell: CellId) -> Option<&Nesting> {
        self.cells.get(&cell).map(|cell| &cell.derived)
    }

    fn nesting_mut(&mut self, cell: CellId) -> Option<&mut Nesting> {
        self.cells.get_mut(&cell).map(|cell| &mut Arc::make_mut(cell).derived)
    }

    fn masters(&self, cell: CellId) -> impl Iterator<Item = CellId> + '_ {
        self.nesting(cell).into_iter().flat_map(|nesting| nesting.masters.keys().copied())
    }

    /// Check a placement of `master` in a view of `parent`. `None` if the master is the parent or
    /// contains it.
    pub(crate) fn allow_placement(&self, parent: CellId, master: CellId) -> Option<Allowed> {
        self.allow_within(SEARCH_LIMIT, parent, master)
    }

    fn allow_within(&self, search_limit: usize, parent: CellId, master: CellId) -> Option<Allowed> {
        let (above, below) = (self.nesting(parent)?, self.nesting(master)?);
        let settled = Allowed { parent, master, level: below.level, raised: BTreeSet::new() };
        if above.level < below.level || above.masters.contains_key(&master) {
            return Some(settled);
        }

        let mut level = above.level;
        let mut containing = BTreeSet::from([parent]);
        // A master that places nothing contains nothing, so there is no need to know more.
        if !below.masters.is_empty() {
            match self.containing(search_limit, parent, above.level) {
                Some(all) => containing = all,
                None => level += 1,
            }
        }
        if containing.contains(&master) {
            return None;
        }
        if below.level == level {
            return Some(settled);
        }

        // Raise the master to this level, and everything it contains. This walk finds the parent if the
        // master contains it, because levels never fall on the way down, so no cell between the two is on
        // a higher level than the parent. If the search upwards was complete, the walk passes the cells
        // below the level of the parent, and the first one on it is in `containing`. If the search gave up,
        // the master goes above the parent, so the walk passes every cell and comes to the parent itself.
        let mut raised = BTreeSet::from([master]);
        let mut pending = vec![master];
        while let Some(cell) = pending.pop() {
            for next in self.masters(cell) {
                if containing.contains(&next) {
                    return None;
                }
                if self.nesting(next).is_some_and(|nesting| nesting.level < level) && raised.insert(next) {
                    pending.push(next);
                }
            }
        }
        Some(Allowed { level, raised, ..settled })
    }

    /// The cell, which is on this level, and the cells on the level that contain it. `None` if finding
    /// them takes more steps than the limit.
    fn containing(&self, limit: usize, cell: CellId, level: u64) -> Option<BTreeSet<CellId>> {
        let mut found = BTreeSet::from([cell]);
        let mut pending = vec![cell];
        let mut steps = 0;
        while let Some(cell) = pending.pop() {
            for &parent in self.nesting(cell).into_iter().flat_map(|nesting| nesting.parents.keys()) {
                if steps == limit {
                    return None;
                }
                steps += 1;
                if self.nesting(parent).is_some_and(|nesting| nesting.level == level) && found.insert(parent) {
                    pending.push(parent);
                }
            }
        }
        Some(found)
    }

    /// Add an instance of the master in a view of the parent.
    pub(crate) fn add_instance(&mut self, view: ViewId, instance: Instance, allowed: Allowed) {
        let Allowed { parent, master, level, raised } = allowed;
        for cell in raised {
            if let Some(nesting) = self.nesting_mut(cell) {
                nesting.level = level;
            }
        }
        if let Some(nesting) = self.nesting_mut(parent) {
            match nesting.masters.get_mut(&master) {
                Some(count) => *count += 1,
                None => {
                    nesting.masters.insert(master, 1);
                }
            }
        }
        // A record that says so already is left alone, because changing a shared record copies it.
        if self.nesting(master).is_some_and(|nesting| !nesting.parents.contains_key(&parent))
            && let Some(nesting) = self.nesting_mut(master)
        {
            nesting.parents.insert(parent, ());
        }
        if let Some(view) = self.view_mut(view) {
            view.add_instance(instance);
        }
    }

    /// Remove an instance. The levels stay as they are, because fewer placements need no other ones.
    pub(crate) fn remove_instance(&mut self, view: ViewId, instance: InstanceId) -> Option<Instance> {
        let view = self.view_mut(view)?;
        let parent = view.cell;
        let removed = view.remove_instance(instance)?;
        if let Some(nesting) = self.nesting_mut(parent)
            && let Some(count) = nesting.masters.get_mut(&removed.master)
        {
            *count -= 1;
            if *count == 0 {
                nesting.masters.remove(&removed.master);
                if let Some(nesting) = self.nesting_mut(removed.master) {
                    nesting.parents.remove(&parent);
                }
            }
        }
        Some(removed)
    }

    /// Work out the nesting of tables that have none yet, with every cell on one level.
    pub(super) fn nest_all(&mut self) {
        let mut masters: BTreeMap<CellId, BTreeMap<CellId, u64>> = BTreeMap::new();
        for view in self.views.values() {
            let masters = masters.entry(view.cell).or_default();
            for instance in view.instances.values() {
                *masters.entry(instance.master).or_default() += 1;
            }
        }
        for (cell, masters) in masters {
            for &master in masters.keys() {
                if let Some(nesting) = self.nesting_mut(master) {
                    nesting.parents.insert(cell, ());
                }
            }
            if let Some(nesting) = self.nesting_mut(cell) {
                nesting.masters = masters.into_iter().collect();
            }
        }
    }

    /// The first instance whose master is or contains the cell it is in. Only tables read from elsewhere
    /// can have one.
    pub(crate) fn cyclic_instance(&self) -> Option<&Instance> {
        let groups = self.mutually_containing();
        let together = |cell, master| groups.get(&cell) == groups.get(&master);
        if !self.cells.keys().any(|&cell| self.masters(cell).any(|master| together(cell, master))) {
            return None;
        }
        self.views.values().find_map(|view| view.instances.values().find(|instance| together(view.cell, instance.master)))
    }

    /// For each cell, the number of its group: the cells that contain it and that it contains. In a
    /// hierarchy without cycles every cell is on its own. This is H. N. Gabow's path-based search for
    /// strong components, without recursion.
    fn mutually_containing(&self) -> BTreeMap<CellId, usize> {
        let mut groups = BTreeMap::new();
        // The cells in the order they were found, those without a group yet, and the first cell of each
        // group that is still growing.
        let mut found: BTreeMap<CellId, usize> = BTreeMap::new();
        let (mut ungrouped, mut firsts) = (Vec::new(), Vec::new());
        for &start in self.cells.keys() {
            let mut entered = Some(start).filter(|start| !found.contains_key(start));
            let mut path: Vec<(CellId, usize, Keys<'_, CellId, u64>)> = Vec::new();
            loop {
                if let Some((cell, nesting)) = entered.take().and_then(|cell| Some((cell, self.nesting(cell)?))) {
                    let number = found.len();
                    found.insert(cell, number);
                    ungrouped.push(cell);
                    firsts.push(number);
                    path.push((cell, number, nesting.masters.keys()));
                }
                let Some((cell, number, masters)) = path.last_mut() else {
                    break;
                };
                if let Some(&master) = masters.next() {
                    match found.get(&master) {
                        None => entered = Some(master),
                        // A master still without a group contains this cell, and so does all in between.
                        Some(&earlier) if !groups.contains_key(&master) => firsts.truncate(firsts.partition_point(|&first| first <= earlier)),
                        Some(_) => {}
                    }
                } else {
                    if firsts.last() == Some(number) {
                        firsts.pop();
                        while let Some(member) = ungrouped.pop() {
                            groups.insert(member, *number);
                            if member == *cell {
                                break;
                            }
                        }
                    }
                    path.pop();
                }
            }
        }
        groups
    }
}

#[cfg(test)]
mod tests;
