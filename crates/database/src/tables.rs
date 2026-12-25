//! The tables of a database, with what is derived from them so that edits stay fast in a large design.
//!
//! Each object is stored in a [`Record`] beside its derived data: an index of names, or how a cell is
//! nested. Only this module can change the tables, and every change it offers updates the derived data
//! with them. The derived data is never saved, and it takes no part in comparing or printing a design.
//!
//! Copies of a database share their tables, records and what is in them, and an edit first copies what it
//! changes, if it is shared. The tables and the lists in the records are [`SharedMap`]s, so that is a record
//! and a few small nodes for each list that changes. A snapshot for undo costs no more than that.
//!
//! The records also stay behind pointers of their own, so that a save can tell by the address of a view
//! that it did not change.

use std::collections::BTreeMap;
use std::fmt;
use std::ops::Deref;
use std::sync::Arc;

use siliconcraft_geometry::Transform;

use crate::{Cell, CellId, CellView, Instance, InstanceId, Library, LibraryId, Net, NetId, Port, PortId, Shape, ShapeId, SharedMap, ViewId};

mod bytes;
mod names;
mod nesting;

use names::Names;
use nesting::Nesting;

/// An object of the design and what is derived from it. It reads, compares and prints as the object.
#[derive(Clone)]
pub(crate) struct Record<T, D> {
    object: T,
    derived: D,
}

impl<T, D> Deref for Record<T, D> {
    type Target = T;

    fn deref(&self) -> &T {
        &self.object
    }
}

impl<T: PartialEq, D> PartialEq for Record<T, D> {
    fn eq(&self, other: &Self) -> bool {
        self.object == other.object
    }
}

impl<T: Eq, D> Eq for Record<T, D> {}

impl<T: fmt::Debug, D> fmt::Debug for Record<T, D> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.object.fmt(f)
    }
}

/// A library, with the names of its cells.
pub(crate) type LibraryRecord = Record<Library, Names>;
/// A cell, with its place in the hierarchy.
pub(crate) type CellRecord = Record<Cell, Nesting>;
/// A view, with the names of its instances, nets and ports. They need no index each, because an
/// identifier belongs to one kind of object.
pub(crate) type ViewRecord = Record<CellView, Names>;

impl ViewRecord {
    fn new(view: CellView) -> Self {
        let instances = view.instances.values().map(|instance| (instance.name.as_str(), instance.id.0));
        let nets = view.nets.values().map(|net| (net.name.as_str(), net.id.0));
        let ports = view.ports.values().map(|port| (port.name.as_str(), port.id.0));
        Self { derived: instances.chain(nets).chain(ports).collect(), object: view }
    }

    pub(crate) fn has_instance_named(&self, name: &str) -> bool {
        self.instance_named(name).is_some()
    }

    pub(crate) fn instance_named(&self, name: &str) -> Option<&Instance> {
        self.derived.ids(name).filter_map(|id| self.instances.get(&InstanceId(id))).find(|instance| instance.name == name)
    }

    pub(crate) fn has_net_named(&self, name: &str) -> bool {
        self.derived.ids(name).any(|id| self.nets.get(&NetId(id)).is_some_and(|net| net.name == name))
    }

    pub(crate) fn has_port_named(&self, name: &str) -> bool {
        self.derived.ids(name).any(|id| self.ports.get(&PortId(id)).is_some_and(|port| port.name == name))
    }

    /// The shapes, to edit freely: nothing is derived from them.
    pub(crate) fn shapes_mut(&mut self) -> &mut SharedMap<ShapeId, Shape> {
        &mut self.object.shapes
    }

    /// Drop what the record of an abstract says about a shape that is gone or on another net.
    pub(crate) fn forget_shape(&mut self, shape: ShapeId) {
        if let Some(info) = &mut self.object.abstract_info {
            info.forget_shape(shape);
        }
    }

    pub(crate) fn transform_mut(&mut self, instance: InstanceId) -> Option<&mut Transform> {
        self.object.instances.get_mut(&instance).map(|instance| &mut instance.transform)
    }

    pub(crate) fn parameters_mut(&mut self, instance: InstanceId) -> Option<&mut Vec<(String, String)>> {
        self.object.instances.get_mut(&instance).map(|instance| &mut instance.parameters)
    }

    pub(crate) fn add_net(&mut self, net: Net) {
        self.derived.insert(&net.name, net.id.0);
        self.object.nets.insert(net.id, net);
    }

    pub(crate) fn add_port(&mut self, port: Port) {
        self.derived.insert(&port.name, port.id.0);
        self.object.ports.insert(port.id, port);
    }

    pub(crate) fn remove_port(&mut self, id: PortId) -> Option<Port> {
        let port = self.object.ports.remove(&id)?;
        self.derived.remove(&port.name, id.0);
        if let Some(info) = &mut self.object.abstract_info {
            info.forget_port(id);
        }
        Some(port)
    }

    fn add_instance(&mut self, instance: Instance) {
        self.derived.insert(&instance.name, instance.id.0);
        self.object.instances.insert(instance.id, instance);
    }

    fn remove_instance(&mut self, id: InstanceId) -> Option<Instance> {
        let instance = self.object.instances.remove(&id)?;
        self.derived.remove(&instance.name, id.0);
        Some(instance)
    }
}

/// Every object of a design by its identifier.
#[derive(Clone, Default, PartialEq, Eq)]
pub(crate) struct Tables {
    libraries: SharedMap<LibraryId, Arc<LibraryRecord>>,
    cells: SharedMap<CellId, Arc<CellRecord>>,
    views: SharedMap<ViewId, Arc<ViewRecord>>,
}

impl Tables {
    /// Tables of any objects, even ones that contradict each other, so that they can be checked.
    pub(crate) fn new(libraries: Vec<Library>, cells: Vec<Cell>, views: Vec<CellView>) -> Self {
        let cells: BTreeMap<_, _> = cells.into_iter().map(|cell| (cell.id, cell)).collect();
        let named = |library: Library| {
            let names = library.cells.iter().filter_map(|id| cells.get(id).map(|cell| (cell.name.as_str(), id.0))).collect();
            (library.id, Arc::new(Record { object: library, derived: names }))
        };
        let mut tables = Self {
            libraries: libraries.into_iter().map(named).collect(),
            cells: cells.into_iter().map(|(id, cell)| (id, Arc::new(Record { object: cell, derived: Nesting::default() }))).collect(),
            views: views.into_iter().map(|view| (view.id, Arc::new(ViewRecord::new(view)))).collect(),
        };
        tables.nest_all();
        tables
    }

    pub(crate) fn libraries(&self) -> &SharedMap<LibraryId, Arc<LibraryRecord>> {
        &self.libraries
    }

    pub(crate) fn cells(&self) -> &SharedMap<CellId, Arc<CellRecord>> {
        &self.cells
    }

    pub(crate) fn views(&self) -> &SharedMap<ViewId, Arc<ViewRecord>> {
        &self.views
    }

    pub(crate) fn find_cell(&self, library: LibraryId, name: &str) -> Option<CellId> {
        let mut ids = self.libraries.get(&library)?.derived.ids(name).map(CellId);
        ids.find(|id| self.cells.get(id).is_some_and(|cell| cell.name == name))
    }

    /// Add a library without cells.
    pub(crate) fn add_library(&mut self, id: LibraryId, name: String) {
        let library = Library { id, name, cells: Vec::new(), read_only: false };
        self.libraries.insert(id, Arc::new(Record { object: library, derived: Names::default() }));
    }

    pub(crate) fn read_only_mut(&mut self, library: LibraryId) -> Option<&mut bool> {
        self.libraries.get_mut(&library).map(|library| &mut Arc::make_mut(library).object.read_only)
    }

    /// Add a cell without views to its library.
    pub(crate) fn add_cell(&mut self, id: CellId, library: LibraryId, name: String) {
        if let Some(entry) = self.libraries.get_mut(&library) {
            let entry = Arc::make_mut(entry);
            entry.derived.insert(&name, id.0);
            let cells = &mut entry.object.cells;
            if cells.len() == cells.capacity() {
                // A list that was just copied is full. The usual growth would double it for one cell, and undo
                // keeps the list with the room it does not use.
                cells.reserve_exact(cells.len() / 8 + 4);
            }
            cells.push(id);
        }
        let cell = Cell { id, library, name, views: Vec::new() };
        self.cells.insert(id, Arc::new(Record { object: cell, derived: Nesting::default() }));
    }

    /// Add a view without instances to its cell.
    pub(crate) fn add_view(&mut self, view: CellView) {
        let (id, cell) = (view.id, view.cell);
        self.views.insert(id, Arc::new(ViewRecord::new(view)));
        if let Some(entry) = self.cells.get_mut(&cell) {
            Arc::make_mut(entry).object.views.push(id);
        }
    }

    /// The view, to edit everything except which instances it has.
    pub(crate) fn view_mut(&mut self, view: ViewId) -> Option<&mut ViewRecord> {
        self.views.get_mut(&view).map(Arc::make_mut)
    }
}

#[cfg(test)]
mod tests;
