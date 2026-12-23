//! Creating, finding, changing and removing design objects (DESIGN_SPEC.md §6).
//!
//! Setting a value an object already has changes nothing, so the revision stays and results derived
//! from the design stay valid. That holds for every method here that replaces a value.

use std::collections::BTreeMap;
use std::collections::btree_map::Entry;

use siliconcraft_geometry::Transform;
use siliconcraft_pdk::LayerId;

use crate::{
    ArraySpec, Cell, CellId, CellView, Database, Geometry, Instance, InstanceId, Library, LibraryId, Net, NetId, Port, PortDirection, PortId,
    Refusal, Result, Revision, Shape, ShapeId, ViewId, ViewKind,
};

/// Names must be non-empty and free of surrounding whitespace, so they round-trip through every format.
pub(super) fn check_name(what: &'static str, name: &str) -> Result<()> {
    if name.is_empty() || name.trim() != name {
        return Err(Refusal::invalid(what, format!("{name:?} is not a valid name: it must be non-empty with no leading or trailing spaces")));
    }
    Ok(())
}

pub(super) fn check_geometry(what: &'static str, geometry: &Geometry) -> Result<()> {
    let problem = match geometry {
        Geometry::Rect(r) if r.min.x > r.max.x || r.min.y > r.max.y => Some("an inverted rectangle".to_string()),
        Geometry::Polygon(p) if p.points.len() < 3 => Some(format!("a polygon with {} points", p.points.len())),
        Geometry::Path(p) if p.points.is_empty() => Some("a path with no points".to_string()),
        Geometry::Path(p) if p.width < 0 => Some(format!("a path of negative width {}", p.width)),
        Geometry::Label { text, .. } if text.is_empty() => Some("an empty label".to_string()),
        _ => None,
    };
    match problem {
        Some(problem) => Err(Refusal::invalid(what, problem)),
        None => Ok(()),
    }
}

impl Revision {
    fn next(self, what: &'static str) -> Result<Self> {
        self.0.checked_add(1).map(Self).ok_or(Refusal::overflow(what))
    }
}

/// Put `value` in place of what is stored. Returns the old value and the revision afterwards, which
/// is only a new one if the two differ.
fn replace<T: PartialEq>(what: &'static str, revision: Revision, stored: &mut T, value: T) -> Result<(T, Revision)> {
    let revision = if *stored == value { revision } else { revision.next(what)? };
    Ok((std::mem::replace(stored, value), revision))
}

impl Database {
    /// An empty database at revision 0.
    pub fn new() -> Result<Self> {
        Ok(Self::default())
    }

    /// Reserve both counters for an edit that creates an object.
    fn allocate(&mut self, what: &'static str) -> Result<u64> {
        let id = self.next_id;
        let next_id = id.checked_add(1).ok_or(Refusal::overflow(what))?;
        let revision = self.revision.next(what)?;
        self.next_id = next_id;
        self.revision = revision;
        Ok(id)
    }

    /// The current revision. Edits are refused once the revision counter reaches its limit.
    pub fn revision(&self) -> Result<Revision> {
        Ok(self.revision)
    }

    /// Every library, in creation order.
    pub fn libraries(&self) -> impl Iterator<Item = &Library> {
        self.libraries.values()
    }

    /// A library by id.
    pub fn library(&self, id: LibraryId) -> Result<&Library> {
        self.libraries.get(&id).ok_or_else(|| Refusal::invalid("database::Database::library", format!("no library {id:?}")))
    }

    /// A cell by id.
    pub fn cell(&self, id: CellId) -> Result<&Cell> {
        self.cells.get(&id).ok_or_else(|| Refusal::invalid("database::Database::cell", format!("no cell {id:?}")))
    }

    /// A view by id.
    pub fn view(&self, id: ViewId) -> Result<&CellView> {
        self.views.get(&id).ok_or_else(|| Refusal::invalid("database::Database::view", format!("no view {id:?}")))
    }

    /// A cell's view of one kind, if it has one.
    pub fn find_view(&self, cell: CellId, kind: ViewKind) -> Result<Option<ViewId>> {
        Ok(self.cell(cell)?.views.iter().copied().find(|v| self.views.get(v).is_some_and(|view| view.kind == kind)))
    }

    /// A cell by library and name.
    pub fn find_cell(&self, library: LibraryId, name: &str) -> Result<CellId> {
        self.library(library)?
            .cells
            .iter()
            .copied()
            .find(|c| self.cells.get(c).is_some_and(|cell| cell.name == name))
            .ok_or_else(|| Refusal::invalid("database::Database::find_cell", format!("no cell named {name:?} in {library:?}")))
    }

    /// Create a library. Library names are unique.
    pub fn create_library(&mut self, name: &str) -> Result<LibraryId> {
        const WHAT: &str = "database::Database::create_library";
        check_name(WHAT, name)?;
        if self.libraries.values().any(|l| l.name == name) {
            return Err(Refusal::invalid(WHAT, format!("a library named {name:?} already exists")));
        }
        let id = LibraryId(self.allocate(WHAT)?);
        self.libraries.insert(id, Library { id, name: name.to_string(), cells: Vec::new(), read_only: false });
        Ok(id)
    }

    /// Mark a library read-only (PDK and IP libraries) or editable again.
    pub fn set_read_only(&mut self, library: LibraryId, read_only: bool) -> Result<()> {
        const WHAT: &str = "database::Database::set_read_only";
        let entry = self.libraries.get_mut(&library).ok_or_else(|| Refusal::invalid(WHAT, format!("no library {library:?}")))?;
        self.revision = replace(WHAT, self.revision, &mut entry.read_only, read_only)?.1;
        Ok(())
    }

    /// Refuses changes inside a read-only library.
    fn editable_library(&self, what: &'static str, library: LibraryId) -> Result<()> {
        let entry = self.libraries.get(&library).ok_or_else(|| Refusal::invalid(what, format!("no library {library:?}")))?;
        if entry.read_only {
            return Err(Refusal::invalid(what, format!("library {:?} is read-only", entry.name)));
        }
        Ok(())
    }

    /// The view, checked to exist and to belong to an editable library.
    fn editable_view(&mut self, what: &'static str, view: ViewId) -> Result<&mut CellView> {
        let cell = self.views.get(&view).ok_or_else(|| Refusal::invalid(what, format!("no view {view:?}")))?.cell;
        let library = self.cells.get(&cell).ok_or_else(|| Refusal::invalid(what, format!("view {view:?} has no cell")))?.library;
        self.editable_library(what, library)?;
        self.views.get_mut(&view).ok_or_else(|| Refusal::invalid(what, format!("no view {view:?}")))
    }

    /// Create a cell in a library. Names are unique per library.
    pub fn create_cell(&mut self, library: LibraryId, name: &str) -> Result<CellId> {
        const WHAT: &str = "database::Database::create_cell";
        check_name(WHAT, name)?;
        self.editable_library(WHAT, library)?;
        if self.find_cell(library, name).is_ok() {
            return Err(Refusal::invalid(WHAT, format!("a cell named {name:?} already exists in this library")));
        }
        let id = CellId(self.allocate(WHAT)?);
        self.cells.insert(id, Cell { id, library, name: name.to_string(), views: Vec::new() });
        if let Some(entry) = self.libraries.get_mut(&library) {
            entry.cells.push(id);
        }
        Ok(id)
    }

    /// Add a view to a cell; one view per kind.
    pub fn add_view(&mut self, cell: CellId, kind: ViewKind) -> Result<ViewId> {
        const WHAT: &str = "database::Database::add_view";
        let library = self.cell(cell)?.library;
        self.editable_library(WHAT, library)?;
        if self.find_view(cell, kind)?.is_some() {
            return Err(Refusal::invalid(WHAT, format!("the cell already has a {kind:?} view")));
        }
        let id = ViewId(self.allocate(WHAT)?);
        self.views.insert(
            id,
            CellView { id, cell, kind, shapes: BTreeMap::new(), instances: BTreeMap::new(), nets: BTreeMap::new(), ports: BTreeMap::new() },
        );
        if let Some(entry) = self.cells.get_mut(&cell) {
            entry.views.push(id);
        }
        Ok(id)
    }

    /// Add a shape to a view. The geometry is checked for basic validity (an inverted rectangle,
    /// a polygon of fewer than three points, an empty path or label is refused).
    pub fn insert_shape(&mut self, view: ViewId, layer: LayerId, geometry: Geometry) -> Result<ShapeId> {
        const WHAT: &str = "database::Database::insert_shape";
        check_geometry(WHAT, &geometry)?;
        self.editable_view(WHAT, view)?;
        let id = ShapeId(self.allocate(WHAT)?);
        self.editable_view(WHAT, view)?.shapes.insert(id, Shape { id, layer, geometry, net: None });
        Ok(id)
    }

    /// Replace a shape's geometry, keeping its id, layer and net. Returns the old geometry. The checks
    /// are those of [`Self::insert_shape`].
    pub fn set_shape_geometry(&mut self, view: ViewId, shape: ShapeId, geometry: Geometry) -> Result<Geometry> {
        const WHAT: &str = "database::Database::set_shape_geometry";
        check_geometry(WHAT, &geometry)?;
        let revision = self.revision;
        let (old, revision) = replace(WHAT, revision, &mut self.editable_shape(WHAT, view, shape)?.geometry, geometry)?;
        self.revision = revision;
        Ok(old)
    }

    /// Move a shape to another layer, keeping its id, geometry and net. Returns the old layer.
    pub fn set_shape_layer(&mut self, view: ViewId, shape: ShapeId, layer: LayerId) -> Result<LayerId> {
        const WHAT: &str = "database::Database::set_shape_layer";
        let revision = self.revision;
        let (old, revision) = replace(WHAT, revision, &mut self.editable_shape(WHAT, view, shape)?.layer, layer)?;
        self.revision = revision;
        Ok(old)
    }

    fn editable_shape(&mut self, what: &'static str, view: ViewId, shape: ShapeId) -> Result<&mut Shape> {
        let shapes = &mut self.editable_view(what, view)?.shapes;
        shapes.get_mut(&shape).ok_or_else(|| Refusal::invalid(what, format!("no shape {shape:?} in {view:?}")))
    }

    /// Remove a shape, returning it. The net it was on stays.
    pub fn remove_shape(&mut self, view: ViewId, shape: ShapeId) -> Result<Shape> {
        const WHAT: &str = "database::Database::remove_shape";
        let revision = self.revision;
        let Entry::Occupied(entry) = self.editable_view(WHAT, view)?.shapes.entry(shape) else {
            return Err(Refusal::invalid(WHAT, format!("no shape {shape:?} in {view:?}")));
        };
        let next_revision = revision.next(WHAT)?;
        let removed = entry.remove();
        self.revision = next_revision;
        Ok(removed)
    }

    /// Place an instance of a cell. Instance names are unique per view. A placement that would make
    /// the hierarchy cyclic (a cell containing itself, directly or not) is refused.
    pub fn place_instance(&mut self, view: ViewId, master: CellId, name: &str, transform: Transform) -> Result<InstanceId> {
        self.place("database::Database::place_instance", view, master, name, transform, None)
    }

    /// Place an array of instances with positive row and column counts. Pitches are expressed in
    /// the parent view's coordinates. The array occupies one instance ID and revision.
    pub fn place_array_instance(&mut self, view: ViewId, master: CellId, name: &str, transform: Transform, array: ArraySpec) -> Result<InstanceId> {
        const WHAT: &str = "database::Database::place_array_instance";
        if array.columns == 0 || array.rows == 0 {
            return Err(Refusal::invalid(WHAT, "an instance array needs positive row and column counts"));
        }
        self.place(WHAT, view, master, name, transform, Some(array))
    }

    fn place(
        &mut self,
        what: &'static str,
        view: ViewId,
        master: CellId,
        name: &str,
        transform: Transform,
        array: Option<ArraySpec>,
    ) -> Result<InstanceId> {
        check_name(what, name)?;
        self.cell(master)?;
        let parent = self.view(view)?.cell;
        if self.reaches(master, parent) {
            return Err(Refusal::invalid(what, format!("placing {master:?} in {parent:?} would make the hierarchy cyclic")));
        }
        if self.editable_view(what, view)?.instances.values().any(|i| i.name == name) {
            return Err(Refusal::invalid(what, format!("an instance named {name:?} already exists in this view")));
        }
        let id = InstanceId(self.allocate(what)?);
        let instance = Instance { id, name: name.to_string(), master, transform, array, parameters: Vec::new() };
        self.editable_view(what, view)?.instances.insert(id, instance);
        Ok(id)
    }

    /// Whether `to` is `from` or is placed anywhere under it, through instances in any view.
    pub(crate) fn reaches(&self, from: CellId, to: CellId) -> bool {
        let mut stack = vec![from];
        let mut seen = std::collections::BTreeSet::new();
        while let Some(cell) = stack.pop() {
            if cell == to {
                return true;
            }
            if !seen.insert(cell) {
                continue;
            }
            for view in self.cells.get(&cell).map(|c| c.views.as_slice()).unwrap_or_default() {
                if let Some(view) = self.views.get(view) {
                    stack.extend(view.instances.values().map(|i| i.master));
                }
            }
        }
        false
    }

    /// Remove an instance, returning it.
    pub fn remove_instance(&mut self, view: ViewId, instance: InstanceId) -> Result<Instance> {
        const WHAT: &str = "database::Database::remove_instance";
        let revision = self.revision;
        let Entry::Occupied(entry) = self.editable_view(WHAT, view)?.instances.entry(instance) else {
            return Err(Refusal::invalid(WHAT, format!("no instance {instance:?} in {view:?}")));
        };
        let next_revision = revision.next(WHAT)?;
        let removed = entry.remove();
        self.revision = next_revision;
        Ok(removed)
    }

    /// Move an instance to a new placement, returning the old one.
    pub fn move_instance(&mut self, view: ViewId, instance: InstanceId, transform: Transform) -> Result<Transform> {
        const WHAT: &str = "database::Database::move_instance";
        let revision = self.revision;
        let entry = self
            .editable_view(WHAT, view)?
            .instances
            .get_mut(&instance)
            .ok_or_else(|| Refusal::invalid(WHAT, format!("no instance {instance:?} in {view:?}")))?;
        let (old, revision) = replace(WHAT, revision, &mut entry.transform, transform)?;
        self.revision = revision;
        Ok(old)
    }

    /// Set an instance parameter, returning its previous value. Parameters keep the order they were
    /// first set in.
    pub fn set_parameter(&mut self, view: ViewId, instance: InstanceId, name: &str, value: &str) -> Result<Option<String>> {
        const WHAT: &str = "database::Database::set_parameter";
        check_name(WHAT, name)?;
        let revision = self.revision;
        let entry = self
            .editable_view(WHAT, view)?
            .instances
            .get_mut(&instance)
            .ok_or_else(|| Refusal::invalid(WHAT, format!("no instance {instance:?} in {view:?}")))?;
        let (old, revision) = match entry.parameters.iter_mut().find(|(n, _)| n == name) {
            Some((_, existing)) => {
                let (old, revision) = replace(WHAT, revision, existing, value.to_string())?;
                (Some(old), revision)
            }
            None => {
                let revision = revision.next(WHAT)?;
                entry.parameters.push((name.to_string(), value.to_string()));
                (None, revision)
            }
        };
        self.revision = revision;
        Ok(old)
    }

    /// Tie a shape to one of its view's nets, or untie it with `None`. Returns the previous net.
    pub fn assign_net(&mut self, view: ViewId, shape: ShapeId, net: Option<NetId>) -> Result<Option<NetId>> {
        const WHAT: &str = "database::Database::assign_net";
        let revision = self.revision;
        let here = self.editable_view(WHAT, view)?;
        if let Some(net) = net.filter(|n| !here.nets.contains_key(n)) {
            return Err(Refusal::invalid(WHAT, format!("no net {net:?} in {view:?}")));
        }
        let entry = here.shapes.get_mut(&shape).ok_or_else(|| Refusal::invalid(WHAT, format!("no shape {shape:?} in {view:?}")))?;
        let (old, revision) = replace(WHAT, revision, &mut entry.net, net)?;
        self.revision = revision;
        Ok(old)
    }

    /// Return to an earlier state of this database, for undo and redo. The identifier counter keeps its
    /// highest value and the revision moves forward, so neither an id nor a revision is ever repeated.
    pub fn restore(&mut self, mut earlier: Database) -> Result<()> {
        earlier.revision = self.revision.next("database::Database::restore")?;
        earlier.next_id = self.next_id.max(earlier.next_id);
        *self = earlier;
        Ok(())
    }

    /// Create a net in a view. Net names are unique per view.
    pub fn create_net(&mut self, view: ViewId, name: &str) -> Result<NetId> {
        const WHAT: &str = "database::Database::create_net";
        check_name(WHAT, name)?;
        if self.editable_view(WHAT, view)?.nets.values().any(|n| n.name == name) {
            return Err(Refusal::invalid(WHAT, format!("a net named {name:?} already exists in this view")));
        }
        let id = NetId(self.allocate(WHAT)?);
        self.editable_view(WHAT, view)?.nets.insert(id, Net { id, name: name.to_string(), global: false });
        Ok(id)
    }

    /// Create a port on one of the view's own nets. Port names are unique per view, and several ports
    /// may share a net.
    pub fn create_port(&mut self, view: ViewId, name: &str, net: NetId, direction: PortDirection) -> Result<PortId> {
        const WHAT: &str = "database::Database::create_port";
        check_name(WHAT, name)?;
        let here = self.editable_view(WHAT, view)?;
        if !here.nets.contains_key(&net) {
            return Err(Refusal::invalid(WHAT, format!("no net {net:?} in {view:?}")));
        }
        if here.ports.values().any(|p| p.name == name) {
            return Err(Refusal::invalid(WHAT, format!("a port named {name:?} already exists in this view")));
        }
        let id = PortId(self.allocate(WHAT)?);
        self.editable_view(WHAT, view)?.ports.insert(id, Port { id, name: name.to_string(), net, direction });
        Ok(id)
    }

    /// Remove a port, returning it. The net it was on stays.
    pub fn remove_port(&mut self, view: ViewId, port: PortId) -> Result<Port> {
        const WHAT: &str = "database::Database::remove_port";
        let revision = self.revision;
        let Entry::Occupied(entry) = self.editable_view(WHAT, view)?.ports.entry(port) else {
            return Err(Refusal::invalid(WHAT, format!("no port {port:?} in {view:?}")));
        };
        let next_revision = revision.next(WHAT)?;
        let removed = entry.remove();
        self.revision = next_revision;
        Ok(removed)
    }

    /// Every reference that points at nothing; empty when the database is consistent (DB-005).
    /// The editing methods cannot create one, so this guards data read from disk or another tool.
    pub fn dangling_references(&self) -> Result<Vec<String>> {
        let mut found = Vec::new();
        for library in self.libraries.values() {
            for cell in &library.cells {
                if self.cells.get(cell).is_none_or(|c| c.library != library.id) {
                    found.push(format!("library {:?} lists cell {cell:?}, which is not in it", library.name));
                }
            }
        }
        for cell in self.cells.values() {
            if self.libraries.get(&cell.library).is_none_or(|l| !l.cells.contains(&cell.id)) {
                found.push(format!("cell {:?} names library {:?}, which does not list it", cell.name, cell.library));
            }
            for view in &cell.views {
                if self.views.get(view).is_none_or(|v| v.cell != cell.id) {
                    found.push(format!("cell {:?} lists view {view:?}, which is not its own", cell.name));
                }
            }
        }
        for view in self.views.values() {
            if self.cells.get(&view.cell).is_none_or(|c| !c.views.contains(&view.id)) {
                found.push(format!("view {:?} names cell {:?}, which does not list it", view.id, view.cell));
            }
            for instance in view.instances.values() {
                if !self.cells.contains_key(&instance.master) {
                    found.push(format!("instance {:?} in view {:?} places missing cell {:?}", instance.name, view.id, instance.master));
                }
            }
            for shape in view.shapes.values() {
                if let Some(net) = shape.net.filter(|n| !view.nets.contains_key(n)) {
                    found.push(format!("shape {:?} in view {:?} is on missing net {net:?}", shape.id, view.id));
                }
            }
            for port in view.ports.values().filter(|p| !view.nets.contains_key(&p.net)) {
                found.push(format!("port {:?} in view {:?} is on missing net {:?}", port.name, view.id, port.net));
            }
        }
        let in_views = self.views.values().flat_map(|v| {
            v.shapes.keys().map(|i| i.0).chain(v.instances.keys().map(|i| i.0)).chain(v.nets.keys().map(|i| i.0)).chain(v.ports.keys().map(|i| i.0))
        });
        let highest =
            self.libraries.keys().map(|i| i.0).chain(self.cells.keys().map(|i| i.0)).chain(self.views.keys().map(|i| i.0)).chain(in_views).max();
        if highest.is_some_and(|h| h >= self.next_id) {
            found.push(format!("the identifier counter {} is not above every identifier in use", self.next_id));
        }
        Ok(found)
    }
}
