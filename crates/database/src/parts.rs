//! A database taken apart into plain lists and put back together: the boundary with storage.
//!
//! `from_parts` checks the references and hierarchy of data from disk or another tool (DB-005).
//! Names and shape geometry follow the same rules as the corresponding editing methods.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::ops::ControlFlow;

use crate::abstracts::check_record;
use crate::store::{check_geometry, check_name};
use crate::tables::Tables;
use crate::{Cell, CellView, Database, Instance, InstanceId, Library, LibraryId, NetId, PortId, Refusal, Result, Revision, ShapeId};

fn with_record_context(error: Refusal, record: fmt::Arguments<'_>) -> Refusal {
    match error {
        Refusal::Invalid { what, reason } => Refusal::invalid(what, format!("invalid {record} ({reason})")),
        other => other,
    }
}

/// The first two objects with an identifier, for the message about one that is used twice.
fn holders(parts: &DatabaseParts, id: u64) -> String {
    let library = |id: LibraryId| match parts.libraries.iter().find(|library| library.id == id) {
        Some(library) => format!("library {:?}", library.name),
        None => format!("a missing library {}", id.0),
    };
    let cell = |cell: &Cell| format!("cell {:?} in {}", cell.name, library(cell.library));
    let view = |view: &CellView| {
        let cell = parts.cells.iter().find(|cell| cell.id == view.cell).map_or_else(|| format!("a missing cell {}", view.cell.0), cell);
        format!("{} view {} of {cell}", view.kind, view.id.0)
    };
    let mut found = Vec::new();
    found.extend(parts.libraries.iter().filter(|library| library.id.0 == id).take(2).map(|library| format!("library {:?}", library.name)));
    found.extend(parts.cells.iter().filter(|cell| cell.id.0 == id).take(2).map(cell));
    // The names around an object can be long, so there are never more descriptions than needed.
    for here in &parts.views {
        if found.len() >= 2 {
            break;
        }
        found.extend((here.id.0 == id).then(|| view(here)));
        found.extend(here.shapes.get(&ShapeId(id)).map(|_| format!("a shape in {}", view(here))));
        found.extend(here.instances.get(&InstanceId(id)).map(|instance| format!("instance {:?} in {}", instance.name, view(here))));
        found.extend(here.nets.get(&NetId(id)).map(|net| format!("net {:?} in {}", net.name, view(here))));
        found.extend(here.ports.get(&PortId(id)).map(|port| format!("port {:?} in {}", port.name, view(here))));
    }
    found.truncate(2);
    found.join(" and by ")
}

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

impl DatabaseParts {
    /// Drop what a layout was placed for where the counter has not reached that number.
    fn forget_unknown_links(&mut self) {
        for view in &mut self.views {
            let is_unknown = |instance: &&Instance| instance.placed_for.is_some_and(|target| target.0 >= self.next_id);
            // First only read: a list that nothing changes stays shared.
            let unknown: Vec<InstanceId> = view.instances.values().filter(is_unknown).map(|instance| instance.id).collect();
            for id in unknown {
                if let Some(instance) = view.instances.get_mut(&id) {
                    instance.placed_for = None;
                }
            }
        }
    }
}

impl Database {
    /// The database as plain lists, each in id order, so the same design always gives the same parts.
    pub fn to_parts(&self) -> DatabaseParts {
        DatabaseParts {
            next_id: self.next_id,
            revision: self.revision,
            libraries: self.tables.libraries().values().map(|library| Library::clone(library)).collect(),
            cells: self.tables.cells().values().map(|cell| Cell::clone(cell)).collect(),
            views: self.tables.views().values().map(|view| CellView::clone(view)).collect(),
        }
    }

    /// Rebuild a database from its records, checking their contents and references.
    ///
    /// A layout can say that it was placed for an instance that is not there, so that never stops this. But a number that the
    /// counter has not handed out yet is left out: the next object would get it, and then it would lead to that one.
    pub fn from_parts(mut parts: DatabaseParts) -> Result<Database> {
        const WHAT: &str = "database::Database::from_parts";
        let invalid = |reason: String| Refusal::invalid(WHAT, reason);

        // Every id is unique across all kinds of object, because one counter hands them all out.
        let mut ids = BTreeSet::new();
        let mut claim =
            |id: u64| if ids.insert(id) { Ok(()) } else { Err(invalid(format!("identifier {id} is used twice, by {}", holders(&parts, id)))) };
        for library in &parts.libraries {
            claim(library.id.0)?;
            let mut cells = BTreeSet::new();
            if let Some(cell) = library.cells.iter().copied().find(|&cell| !cells.insert(cell)) {
                return Err(invalid(format!("library {:?} lists cell {cell:?} twice", library.name)));
            }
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
                check_geometry(WHAT, &shape.geometry)
                    .map_err(|error| with_record_context(error, format_args!("shape {:?} in view {:?}", shape.id, view.id)))?;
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
            check_record(WHAT, view)?;
        }
        parts.forget_unknown_links();

        let database = Database::unchecked(parts);
        if let ControlFlow::Break(first) = database.visit_dangling_references(ControlFlow::Break) {
            return Err(invalid(first));
        }
        database.check_names(WHAT)?;
        if let Some(instance) = database.tables.cyclic_instance() {
            return Err(invalid(format!("instance {:?} makes the hierarchy cyclic", instance.name)));
        }
        Ok(database)
    }

    /// The database of some records, whether they fit together or not.
    pub(crate) fn unchecked(parts: DatabaseParts) -> Database {
        let DatabaseParts { next_id, revision, libraries, cells, views } = parts;
        Database { tables: Tables::new(libraries, cells, views), next_id, revision }
    }

    /// Editable names valid and unique in their scope, and one view of each kind per cell.
    fn check_names(&self, what: &'static str) -> Result<()> {
        let duplicate = |kind: &str, name: &str| Refusal::invalid(what, format!("two {kind} are named {name:?}"));
        let mut libraries = BTreeSet::new();
        for library in self.tables.libraries().values() {
            check_name(what, &library.name).map_err(|error| with_record_context(error, format_args!("library {:?}", library.id)))?;
            if !libraries.insert(library.name.as_str()) {
                return Err(duplicate("libraries", &library.name));
            }
        }
        let mut cells = BTreeSet::new();
        for cell in self.tables.cells().values() {
            check_name(what, &cell.name)
                .map_err(|error| with_record_context(error, format_args!("cell {:?} in library {:?}", cell.id, cell.library)))?;
            if !cells.insert((cell.library, cell.name.as_str())) {
                return Err(duplicate("cells in one library", &cell.name));
            }
            let mut kinds = BTreeMap::new();
            for view in cell.views.iter().filter_map(|v| self.tables.views().get(v)) {
                if kinds.insert(format!("{:?}", view.kind), view.id).is_some() {
                    return Err(Refusal::invalid(what, format!("cell {:?} has two {:?} views", cell.name, view.kind)));
                }
            }
        }
        for view in self.tables.views().values() {
            let mut nets = BTreeSet::new();
            for net in view.nets.values() {
                check_name(what, &net.name).map_err(|error| with_record_context(error, format_args!("net {:?} in view {:?}", net.id, view.id)))?;
                if !nets.insert(net.name.as_str()) {
                    return Err(duplicate("nets in one view", &net.name));
                }
            }
            let mut ports = BTreeSet::new();
            for port in view.ports.values() {
                check_name(what, &port.name).map_err(|error| with_record_context(error, format_args!("port {:?} in view {:?}", port.id, view.id)))?;
                if !ports.insert(port.name.as_str()) {
                    return Err(duplicate("ports in one view", &port.name));
                }
            }
            let mut instances = BTreeSet::new();
            for instance in view.instances.values() {
                check_name(what, &instance.name)
                    .map_err(|error| with_record_context(error, format_args!("instance {:?} in view {:?}", instance.id, view.id)))?;
                if !instances.insert(instance.name.as_str()) {
                    return Err(duplicate("instances in one view", &instance.name));
                }
                let mut parameters = BTreeSet::new();
                for (name, _) in &instance.parameters {
                    check_name(what, name).map_err(|error| {
                        with_record_context(error, format_args!("parameter name on instance {:?} in view {:?}", instance.id, view.id))
                    })?;
                    if !parameters.insert(name.as_str()) {
                        return Err(Refusal::invalid(what, format!("instance {:?} lists parameter {name:?} twice", instance.name)));
                    }
                }
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use siliconcraft_geometry::{Path, PathEnd, Point, Polygon, Rect, Transform};
    use siliconcraft_pdk::LayerId;

    use crate::*;

    fn sample() -> Result<Database> {
        let mut db = Database::new()?;
        let lib = db.create_library("lib")?;
        let leaf = db.create_cell(lib, "leaf")?;
        let leaf_view = db.add_view(leaf, ViewKind::Layout)?;
        db.insert_shape(leaf_view, LayerId(1), Geometry::Rect(Rect { min: Point { x: 0, y: 0 }, max: Point { x: 5, y: 5 } }))?;
        db.insert_shape(leaf_view, LayerId(1), Geometry::Path(Path { points: vec![Point::default()], width: 0, end: PathEnd::Flush }))?;
        let top = db.create_cell(lib, "top")?;
        let top_view = db.add_view(top, ViewKind::Layout)?;
        let instance = db.place_instance(top_view, leaf, "l0", Transform::default())?;
        db.set_parameter(top_view, instance, "w", "2u")?;
        let net = db.create_net(top_view, "vdd")?;
        db.create_port(top_view, "vdd", net, PortDirection::Supply)?;
        Ok(db)
    }

    fn sample_instance(parts: &mut DatabaseParts) -> Result<&mut Instance> {
        parts.views.iter_mut().flat_map(|view| view.instances.values_mut()).next().ok_or_else(|| Refusal::invalid("test", "missing sample instance"))
    }

    fn assert_refused(parts: DatabaseParts, expected: &[&str]) {
        let result = Database::from_parts(parts);
        assert!(
            matches!(&result, Err(Refusal::Invalid { what: "database::Database::from_parts", reason }) if expected.iter().all(|&text| reason.contains(text))),
            "expected {expected:?}, got {result:?}"
        );
    }

    #[test]
    fn parts_round_trip_exactly() -> Result<()> {
        let db = sample()?;
        assert_eq!(Database::from_parts(db.to_parts())?, db);
        Ok(())
    }

    /// What a save writes without a copy is what the parts hold.
    #[test]
    fn records_can_be_read_in_place_in_the_order_of_the_parts() -> Result<()> {
        let db = sample()?;
        let parts = db.to_parts();
        assert!(parts.cells.len() > 1 && parts.views.len() > 1);
        assert!(db.libraries().eq(&parts.libraries));
        assert!(db.cells().eq(&parts.cells));
        assert!(db.views().eq(&parts.views));
        assert_eq!((db.next_id(), db.revision()?), (parts.next_id, parts.revision));
        // A copy shares the records, so they can be told apart from edited ones by their address.
        let copy = db.clone();
        assert!(db.views().zip(copy.views()).all(|(a, b)| std::ptr::eq(a, b)));
        Ok(())
    }

    #[test]
    fn imported_names_follow_the_editing_rules() -> Result<()> {
        let db = sample()?;
        let invalid = "is not a valid name";

        let mut parts = db.to_parts();
        let library = &mut parts.libraries[0];
        library.name.clear();
        let context = format!("library {:?}", library.id);
        assert_refused(parts, &[&context, invalid]);

        let mut parts = db.to_parts();
        let cell = &mut parts.cells[0];
        cell.name = " leading".into();
        let context = format!("cell {:?} in library {:?}", cell.id, cell.library);
        assert_refused(parts, &[&context, invalid]);

        let mut parts = db.to_parts();
        let view = &mut parts.views[1];
        let net = view.nets.values_mut().next().ok_or_else(|| Refusal::invalid("test", "missing sample net"))?;
        net.name = "trailing ".into();
        let context = format!("net {:?} in view {:?}", net.id, view.id);
        assert_refused(parts, &[&context, invalid]);

        let mut parts = db.to_parts();
        let view_id = parts.views[1].id;
        let instance = sample_instance(&mut parts)?;
        instance.name.clear();
        let context = format!("instance {:?} in view {view_id:?}", instance.id);
        assert_refused(parts, &[&context, invalid]);

        let mut parts = db.to_parts();
        let instance = sample_instance(&mut parts)?;
        instance.parameters[0].0 = " w".into();
        let context = format!("parameter name on instance {:?} in view {view_id:?}", instance.id);
        assert_refused(parts, &[&context, invalid]);

        let mut parts = db.to_parts();
        let port = parts.views[1].ports.values_mut().next().ok_or_else(|| Refusal::invalid("test", "missing sample port"))?;
        port.name = "vdd ".into();
        let context = format!("port {:?} in view {view_id:?}", port.id);
        assert_refused(parts, &[&context, invalid]);
        Ok(())
    }

    #[test]
    fn imported_shapes_follow_the_editing_rules() -> Result<()> {
        let db = sample()?;
        let origin = Point::default();
        let invalid_shapes = [
            (Geometry::Rect(Rect { min: Point { x: 1, y: 0 }, max: origin }), "inverted rectangle"),
            (Geometry::Polygon(Polygon { points: vec![origin, Point { x: 1, y: 0 }] }), "polygon with 2 points"),
            (Geometry::Path(Path { points: vec![], width: 0, end: PathEnd::Flush }), "path with no points"),
            (Geometry::Path(Path { points: vec![origin], width: -1, end: PathEnd::Flush }), "path of negative width"),
            (Geometry::Label { at: origin, text: String::new() }, "empty label"),
        ];
        for (geometry, expected) in invalid_shapes {
            let mut parts = db.to_parts();
            let view = &mut parts.views[0];
            let shape = view.shapes.values_mut().next().ok_or_else(|| Refusal::invalid("test", "missing sample shape"))?;
            shape.geometry = geometry;
            let context = format!("shape {:?} in view {:?}", shape.id, view.id);
            assert_refused(parts, &[&context, expected]);
        }
        Ok(())
    }

    #[test]
    fn imported_memberships_and_parameters_cannot_repeat() -> Result<()> {
        let db = sample()?;
        let mut parts = db.to_parts();
        let cell = parts.cells[0].id;
        parts.libraries[0].cells.push(cell);
        assert_refused(parts, &[&format!("lists cell {cell:?} twice")]);

        let mut parts = db.to_parts();
        sample_instance(&mut parts)?.parameters.push(("w".into(), "3u".into()));
        assert_refused(parts, &["lists parameter \"w\" twice"]);

        let mut parts = db.to_parts();
        let port = parts.views[1].ports.values().next().cloned().ok_or_else(|| Refusal::invalid("test", "missing sample port"))?;
        let twin = Port { id: PortId(parts.next_id), ..port };
        parts.next_id += 1;
        parts.views[1].ports.insert(twin.id, twin);
        assert_refused(parts, &["two ports in one view are named \"vdd\""]);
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
        let looping = Instance {
            id: InstanceId(500),
            name: "t0".into(),
            master: top,
            transform: Transform::default(),
            array: None,
            parameters: vec![],
            placed_for: None,
        };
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
