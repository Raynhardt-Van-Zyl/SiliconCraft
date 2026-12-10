//! A database taken apart into plain lists and put back together: the boundary with storage.
//!
//! `from_parts` is where data from disk or another tool enters, so it checks every invariant the
//! editing methods keep: unique ids, names unique in their scope, no dangling references and no
//! cyclic hierarchy (DB-005).

use std::collections::{BTreeMap, BTreeSet};

use crate::{Cell, CellView, Database, Library, Refusal, Result, Revision};

/// Everything a database holds, as lists in id order.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DatabaseParts {
    /// The next identifier to hand out: above every id in use.
    pub next_id: u64,
    pub revision: Revision,
    pub libraries: Vec<Library>,
    pub cells: Vec<Cell>,
    pub views: Vec<CellView>,
}

impl Database {
    /// The database as plain lists, each in id order, so the same design always gives the same parts.
    pub fn to_parts(&self) -> DatabaseParts {
        DatabaseParts {
            next_id: self.next_id,
            revision: self.revision,
            libraries: self.libraries.values().cloned().collect(),
            cells: self.cells.values().cloned().collect(),
            views: self.views.values().cloned().collect(),
        }
    }

    /// Rebuild a database from parts, refusing anything the editing methods could not have produced.
    pub fn from_parts(parts: DatabaseParts) -> Result<Database> {
        const WHAT: &str = "database::Database::from_parts";
        let invalid = |reason: String| Refusal::invalid(WHAT, reason);

        // Every id is unique across all kinds of object, because one counter hands them all out.
        let mut ids = BTreeSet::new();
        let mut claim = |id: u64| if ids.insert(id) { Ok(()) } else { Err(invalid(format!("identifier {id} is used twice"))) };
        for library in &parts.libraries {
            claim(library.id.0)?;
        }
        for cell in &parts.cells {
            claim(cell.id.0)?;
        }
        for view in &parts.views {
            claim(view.id.0)?;
            for (key, shape) in &view.shapes {
                if *key != shape.id {
                    return Err(invalid(format!("shape {:?} is filed under {key:?}", shape.id)));
                }
                claim(shape.id.0)?;
            }
            for (key, instance) in &view.instances {
                if *key != instance.id {
                    return Err(invalid(format!("instance {:?} is filed under {key:?}", instance.id)));
                }
                claim(instance.id.0)?;
            }
            for (key, net) in &view.nets {
                if *key != net.id {
                    return Err(invalid(format!("net {:?} is filed under {key:?}", net.id)));
                }
                claim(net.id.0)?;
            }
            for (key, port) in &view.ports {
                if *key != port.id {
                    return Err(invalid(format!("port {:?} is filed under {key:?}", port.id)));
                }
                claim(port.id.0)?;
            }
        }

        let database = Database {
            libraries: parts.libraries.into_iter().map(|l| (l.id, l)).collect(),
            cells: parts.cells.into_iter().map(|c| (c.id, c)).collect(),
            views: parts.views.into_iter().map(|v| (v.id, v)).collect(),
            next_id: parts.next_id,
            revision: parts.revision,
        };
        if let Some(first) = database.dangling_references()?.first() {
            return Err(invalid(first.clone()));
        }
        database.check_names(WHAT)?;
        for view in database.views.values() {
            for instance in view.instances.values() {
                if database.reaches(instance.master, view.cell) {
                    return Err(invalid(format!("instance {:?} makes the hierarchy cyclic", instance.name)));
                }
            }
        }
        Ok(database)
    }

    /// Names unique in their scope, and one view of each kind per cell.
    fn check_names(&self, what: &'static str) -> Result<()> {
        let duplicate = |kind: &str, name: &str| Refusal::invalid(what, format!("two {kind} are named {name:?}"));
        let mut libraries = BTreeSet::new();
        for library in self.libraries.values() {
            if !libraries.insert(library.name.as_str()) {
                return Err(duplicate("libraries", &library.name));
            }
        }
        let mut cells = BTreeSet::new();
        for cell in self.cells.values() {
            if !cells.insert((cell.library, cell.name.as_str())) {
                return Err(duplicate("cells in one library", &cell.name));
            }
            let mut kinds = BTreeMap::new();
            for view in cell.views.iter().filter_map(|v| self.views.get(v)) {
                if kinds.insert(format!("{:?}", view.kind), view.id).is_some() {
                    return Err(Refusal::invalid(what, format!("cell {:?} has two {:?} views", cell.name, view.kind)));
                }
            }
        }
        for view in self.views.values() {
            let mut nets = BTreeSet::new();
            if let Some(net) = view.nets.values().find(|n| !nets.insert(n.name.as_str())) {
                return Err(duplicate("nets in one view", &net.name));
            }
            let mut instances = BTreeSet::new();
            if let Some(instance) = view.instances.values().find(|i| !instances.insert(i.name.as_str())) {
                return Err(duplicate("instances in one view", &instance.name));
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use siliconcraft_geometry::{Point, Rect, Transform};
    use siliconcraft_pdk::LayerId;

    use crate::*;

    fn sample() -> Result<Database> {
        let mut db = Database::new()?;
        let lib = db.create_library("lib")?;
        let leaf = db.create_cell(lib, "leaf")?;
        let leaf_view = db.add_view(leaf, ViewKind::Layout)?;
        db.insert_shape(leaf_view, LayerId(1), Geometry::Rect(Rect { min: Point { x: 0, y: 0 }, max: Point { x: 5, y: 5 } }))?;
        let top = db.create_cell(lib, "top")?;
        let top_view = db.add_view(top, ViewKind::Layout)?;
        db.place_instance(top_view, leaf, "l0", Transform::default())?;
        db.create_net(top_view, "vdd")?;
        Ok(db)
    }

    #[test]
    fn parts_round_trip_exactly() -> Result<()> {
        let db = sample()?;
        assert_eq!(Database::from_parts(db.to_parts())?, db);
        Ok(())
    }

    #[test]
    fn corrupt_parts_are_refused() -> Result<()> {
        let db = sample()?;
        let refused = |parts: DatabaseParts| matches!(Database::from_parts(parts), Err(Refusal::Invalid { .. }));

        let mut parts = db.to_parts();
        parts.cells[1].id = parts.cells[0].id;
        assert!(refused(parts), "duplicate id");

        let mut parts = db.to_parts();
        parts.cells[1].name = "leaf".into();
        assert!(refused(parts), "duplicate cell name");

        let mut parts = db.to_parts();
        parts.cells.remove(0);
        assert!(refused(parts), "dangling master");

        // leaf places top, and top already places leaf.
        let mut parts = db.to_parts();
        let (top, leaf_view) = (parts.cells[1].id, parts.cells[0].views[0]);
        let looping =
            Instance { id: InstanceId(500), name: "t0".into(), master: top, transform: Transform::default(), array: None, parameters: Vec::new() };
        if let Some(view) = parts.views.iter_mut().find(|v| v.id == leaf_view) {
            view.instances.insert(looping.id, looping);
        }
        parts.next_id = 501;
        assert!(refused(parts), "cycle");

        let mut parts = db.to_parts();
        parts.next_id = 1;
        assert!(refused(parts), "counter below an id in use");
        Ok(())
    }
}
