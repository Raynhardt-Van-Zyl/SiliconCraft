//! The authoritative design database: libraries, cells, views, instances, shapes, nets and revisions
//!
//! - Design: DESIGN_SPEC.md §6
//! - Milestone: M0
//! - Reuse: Study PCBCraft's identity and net registry design (tangency-labs/pcbcraft docs/design/net-identity.md, object-queries.md); port with attribution.
//!
//! **Status: architectural skeleton.** The types below are the proposed design. Every function
//! returns [`Refusal::NotImplemented`] until someone implements it: pick one, read its spec
//! section, and send a PR with tests (CONTRIBUTING.md, "Finding work").
#![allow(unused_variables)] // Stub parameters. Remove once this crate's functions are implemented.

use siliconcraft_geometry::{Path, Point, Polygon, Rect, Transform};
use siliconcraft_pdk::{LayerId, PdkLock};
pub use siliconcraft_refusal::{Refusal, Result};

macro_rules! ids {
    ($($(#[$doc:meta])* $name:ident),* $(,)?) => {
        $(
            $(#[$doc])*
            #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
            pub struct $name(pub u64);
        )*
    };
}

ids!(
    /// A library: a named set of cells.
    LibraryId,
    /// A cell.
    CellId,
    /// One view of a cell (schematic, layout, ...).
    ViewId,
    /// A placed cell or device.
    InstanceId,
    /// A shape in a layout or schematic view.
    ShapeId,
    /// A net.
    NetId,
    /// A port of a cell.
    PortId,
);

/// The current native schema version (DB-008).
pub const SCHEMA_VERSION: u32 = 1;

/// A committed revision. Every transaction makes a new one, and derived results name the revision
/// they were made from (DB-010).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Default)]
pub struct Revision(pub u64);

/// The kinds of view a cell can have (DESIGN_SPEC.md §6.1).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ViewKind {
    Schematic,
    Symbol,
    Layout,
    Abstract,
    Behavioural,
    ExtractedNetlist,
}

/// The geometry of one shape.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Geometry {
    Rect(Rect),
    Polygon(Polygon),
    Path(Path),
    Label { at: Point, text: String },
}

/// A shape on a layer, optionally tied to an intended net.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Shape {
    pub id: ShapeId,
    pub layer: LayerId,
    pub geometry: Geometry,
    pub net: Option<NetId>,
}

/// A regular array of instances (GDSII AREF).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ArraySpec {
    pub columns: u32,
    pub rows: u32,
    pub column_pitch: Point,
    pub row_pitch: Point,
}

/// A placed cell or device, with its parameters.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Instance {
    pub id: InstanceId,
    pub name: String,
    pub master: CellId,
    pub transform: Transform,
    pub array: Option<ArraySpec>,
    pub parameters: Vec<(String, String)>,
}

/// Port directions.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum PortDirection {
    Input,
    Output,
    InOut,
    Supply,
    Ground,
}

/// A net: intended connectivity, kept apart from extracted connectivity until verified (§6.2).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Net {
    pub id: NetId,
    pub name: String,
    pub global: bool,
}

/// A cell's port.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Port {
    pub id: PortId,
    pub name: String,
    pub net: NetId,
    pub direction: PortDirection,
}

/// One view of a cell.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CellView {
    pub id: ViewId,
    pub kind: ViewKind,
    pub shapes: Vec<Shape>,
    pub instances: Vec<Instance>,
    pub nets: Vec<Net>,
    pub ports: Vec<Port>,
}

/// A cell and its views.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Cell {
    pub id: CellId,
    pub name: String,
    pub views: Vec<CellView>,
}

/// A library of cells. PDK and IP libraries are read-only.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Library {
    pub id: LibraryId,
    pub name: String,
    pub cells: Vec<Cell>,
    pub read_only: bool,
}

/// Where a derived result came from: stored with every simulation and verification result (DB-007).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Provenance {
    pub revision: Revision,
    pub pdk: PdkLock,
    pub tool: String,
    pub tool_version: String,
}

/// The authoritative design. Owned by the engine and changed only through `siliconcraft-commands`.
/// Representation is open (arena with typed ids is the likely choice); record it in an ADR.
#[derive(Debug, Clone, Default)]
pub struct Database {
    _todo: (),
}

impl Database {
    /// TODO(M0): An empty database at revision 0.
    pub fn new() -> Result<Self> {
        Err(Refusal::not_implemented("database::Database::new", "§6"))
    }

    /// TODO(M0): Create a library.
    pub fn create_library(&mut self, name: &str) -> Result<LibraryId> {
        Err(Refusal::not_implemented("database::Database::create_library", "§6"))
    }

    /// TODO(M0): Create a cell in a library. Names are unique per library.
    pub fn create_cell(&mut self, library: LibraryId, name: &str) -> Result<CellId> {
        Err(Refusal::not_implemented("database::Database::create_cell", "§6"))
    }

    /// TODO(M0): Add a view to a cell; one view per kind.
    pub fn add_view(&mut self, cell: CellId, kind: ViewKind) -> Result<ViewId> {
        Err(Refusal::not_implemented("database::Database::add_view", "§6"))
    }

    /// TODO(M0): Add a shape to a view.
    pub fn insert_shape(&mut self, view: ViewId, layer: LayerId, geometry: Geometry) -> Result<ShapeId> {
        Err(Refusal::not_implemented("database::Database::insert_shape", "§6"))
    }

    /// TODO(M0): Remove a shape.
    pub fn remove_shape(&mut self, view: ViewId, shape: ShapeId) -> Result<Shape> {
        Err(Refusal::not_implemented("database::Database::remove_shape", "§6"))
    }

    /// TODO(M0): Place an instance of a cell. Refuse a placement that makes the hierarchy cyclic.
    pub fn place_instance(&mut self, view: ViewId, master: CellId, name: &str, transform: Transform) -> Result<InstanceId> {
        Err(Refusal::not_implemented("database::Database::place_instance", "§6"))
    }

    /// TODO(M0): Remove an instance.
    pub fn remove_instance(&mut self, view: ViewId, instance: InstanceId) -> Result<Instance> {
        Err(Refusal::not_implemented("database::Database::remove_instance", "§6"))
    }

    /// TODO(M0): Create a net in a view.
    pub fn create_net(&mut self, view: ViewId, name: &str) -> Result<NetId> {
        Err(Refusal::not_implemented("database::Database::create_net", "§6"))
    }

    /// TODO(M0): A cell by id.
    pub fn cell(&self, id: CellId) -> Result<&Cell> {
        Err(Refusal::not_implemented("database::Database::cell", "§6"))
    }

    /// TODO(M0): A cell by library and name.
    pub fn find_cell(&self, library: LibraryId, name: &str) -> Result<CellId> {
        Err(Refusal::not_implemented("database::Database::find_cell", "§6"))
    }

    /// TODO(M0): A view by id.
    pub fn view(&self, id: ViewId) -> Result<&CellView> {
        Err(Refusal::not_implemented("database::Database::view", "§6"))
    }

    /// TODO(M0): The current revision.
    pub fn revision(&self) -> Result<Revision> {
        Err(Refusal::not_implemented("database::Database::revision", "§6"))
    }

    /// TODO(M0): Every reference that points at nothing; empty when the database is consistent (DB-005).
    pub fn dangling_references(&self) -> Result<Vec<String>> {
        Err(Refusal::not_implemented("database::Database::dangling_references", "§6"))
    }

    /// TODO(M0): Cells used under `top`, each with its depth, without flattening (DB-001).
    pub fn hierarchy(&self, top: CellId) -> Result<Vec<(CellId, usize)>> {
        Err(Refusal::not_implemented("database::Database::hierarchy", "§6"))
    }

    /// TODO(M0): All shapes of a view with instances expanded. Explicit and costly: prefer hierarchical queries.
    pub fn flatten(&self, view: ViewId) -> Result<Vec<Shape>> {
        Err(Refusal::not_implemented("database::Database::flatten", "§6"))
    }

    /// TODO(M0): Bounding box of a view including its instances.
    pub fn bounding_box(&self, view: ViewId) -> Result<Rect> {
        Err(Refusal::not_implemented("database::Database::bounding_box", "§6"))
    }
}
