//! The authoritative design database: libraries, cells, views, instances, shapes, nets, ports and revisions
//!
//! - Design: DESIGN_SPEC.md §6
//! - Milestone: M0
//! - Reuse: Study PCBCraft's identity and net registry design (tangency-labs/pcbcraft docs/design/net-identity.md, object-queries.md); port with attribution.
//!
//! **Status: implemented for M0.** Libraries, cells, views, shapes, instances, nets and ports can be
//! created and queried. Shapes and instances can be changed under the same id, and shapes, instances
//! and ports can be removed. Hierarchy, flattening and bounding boxes work without flattening the
//! stored design, however deep it is nested. Edits take about logarithmic time. Copies share what they
//! have in common: an edit copies a few small nodes of the view that it changes, however large that is
//! ([`shared_map`]). An abstract view is added whole, to a cell that exists or a new one, and read back as a
//! definition without identifiers (`docs/adr/0005-abstract-views.md`). Two designs that went on from a common
//! one can be merged, view by view ([`merge`], `docs/adr/0008-merging-branches.md`). A cell can be placed in a layout
//! for an instance of the schematic, and the layout then records which one it is ([`LayoutLink`],
//! `docs/adr/0010-layout-of-an-instance.md`). The representation is recorded in
//! `docs/adr/0001-design-database-representation.md`. Serialisation lives in `siliconcraft-storage`; transactions, undo
//! and redo in `siliconcraft-commands`.

use std::fmt;

use serde::{Deserialize, Serialize};
use siliconcraft_geometry::{Path, Point, Polygon, Rect, Transform};
use siliconcraft_pdk::{LayerId, PdkLock};
pub use siliconcraft_refusal::{Refusal, Result};

mod abstracts;
mod hierarchy;
pub mod merge;
mod parts;
mod placed_for;
pub mod shared_map;
mod store;
mod tables;
#[cfg(test)]
mod tests;

pub use abstracts::{
    AbstractDefinition, AbstractInfo, AbstractPin, CellClass, LaterPort, PinAttributes, PinDefinition, PinDirection, PinShape, PinUse, Symmetry,
};
pub use hierarchy::{FlatShape, PathStep};
pub use parts::DatabaseParts;
pub use placed_for::LayoutLink;
pub use shared_map::SharedMap;
use tables::Tables;

macro_rules! ids {
    ($($(#[$doc:meta])* $name:ident),* $(,)?) => {
        $(
            $(#[$doc])*
            ///
            /// Identifiers come from one counter per database, are never reused, and survive save and
            /// load (DB-002).
            #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
            #[serde(transparent)]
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

/// A committed revision. Every transaction that changes the design makes a new one, and derived
/// results name the revision they were made from (DB-010).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Default, Serialize, Deserialize)]
#[serde(transparent)]
pub struct Revision(pub u64);

/// The kinds of view a cell can have (DESIGN_SPEC.md §6.1).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ViewKind {
    Schematic,
    Symbol,
    Layout,
    Abstract,
    Behavioural,
    ExtractedNetlist,
}

/// The kind as a word in a message.
impl fmt::Display for ViewKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Schematic => "schematic",
            Self::Symbol => "symbol",
            Self::Layout => "layout",
            Self::Abstract => "abstract",
            Self::Behavioural => "behavioural",
            Self::ExtractedNetlist => "extracted netlist",
        })
    }
}

/// The geometry of one shape.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Geometry {
    Rect(Rect),
    Polygon(Polygon),
    Path(Path),
    Label { at: Point, text: String },
}

impl Geometry {
    /// Exact bounds in the geometry's own coordinates. A label contributes its anchor and a
    /// path contributes its supported outline, including its width and end extensions.
    pub fn bounding_box(&self) -> Result<Rect> {
        match self {
            Self::Rect(r) if r.min.x > r.max.x || r.min.y > r.max.y => {
                Err(Refusal::invalid("database::Geometry::bounding_box", "an inverted rectangle"))
            }
            Self::Rect(r) => Ok(*r),
            Self::Polygon(p) => p.bounding_box(),
            Self::Path(p) => p.to_polygon()?.bounding_box(),
            Self::Label { at, .. } => Ok(Rect { min: *at, max: *at }),
        }
    }
}

/// A shape on a layer, optionally tied to an intended net.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Shape {
    pub id: ShapeId,
    pub layer: LayerId,
    pub geometry: Geometry,
    pub net: Option<NetId>,
}

/// A regular array of instances (GDSII AREF).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ArraySpec {
    pub columns: u32,
    pub rows: u32,
    pub column_pitch: Point,
    pub row_pitch: Point,
}

/// A placed cell or device, with its parameters.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Instance {
    pub id: InstanceId,
    pub name: String,
    pub master: CellId,
    pub transform: Transform,
    pub array: Option<ArraySpec>,
    pub parameters: Vec<(String, String)>,
    /// In a layout: the instance in the schematic of the same cell that this one was placed for. It says what was meant
    /// and proves nothing. Read it through [`Database::layout_link`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub placed_for: Option<InstanceId>,
}

/// Port directions.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PortDirection {
    Input,
    Output,
    InOut,
    Supply,
    Ground,
}

/// A net: intended connectivity, kept apart from extracted connectivity until verified (§6.2).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Net {
    pub id: NetId,
    pub name: String,
    pub global: bool,
}

/// A cell's port.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Port {
    pub id: PortId,
    pub name: String,
    pub net: NetId,
    pub direction: PortDirection,
}

/// One view of a cell. Its contents are keyed by identifier, so they iterate in creation order.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CellView {
    pub id: ViewId,
    pub cell: CellId,
    pub kind: ViewKind,
    pub shapes: SharedMap<ShapeId, Shape>,
    pub instances: SharedMap<InstanceId, Instance>,
    pub nets: SharedMap<NetId, Net>,
    pub ports: SharedMap<PortId, Port>,
    /// Only in an abstract view: what its shapes, nets and ports do not say (ADR 0005).
    pub abstract_info: Option<AbstractInfo>,
}

impl CellView {
    /// A view with nothing in it.
    pub(crate) fn empty(id: ViewId, cell: CellId, kind: ViewKind) -> Self {
        let (shapes, instances, nets, ports) = Default::default();
        Self { id, cell, kind, shapes, instances, nets, ports, abstract_info: None }
    }
}

/// A cell: a name in a library, and at most one view of each kind.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Cell {
    pub id: CellId,
    pub library: LibraryId,
    pub name: String,
    pub views: Vec<ViewId>,
}

/// A library of cells. PDK and IP libraries are read-only.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Library {
    pub id: LibraryId,
    pub name: String,
    pub cells: Vec<CellId>,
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
///
/// Flat tables keyed by typed identifiers, all in the order of their keys so that iteration, and therefore
/// serialisation, is deterministic (DB-009). Every successful change advances the revision (DB-010).
///
/// A copy takes a few pointers, whatever the size of the design, and shares everything with the original. An
/// edit of either then copies what it changes: the record of the cell or view and a few small nodes of its
/// lists. Two copies never see each other's edits. [`Database::bytes_beside`] measures what they do not share.
#[derive(Clone, PartialEq, Eq)]
pub struct Database {
    tables: Tables,
    next_id: u64,
    revision: Revision,
}

/// The design itself, without what the database derives from it.
impl fmt::Debug for Database {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Database")
            .field("libraries", self.tables.libraries())
            .field("cells", self.tables.cells())
            .field("views", self.tables.views())
            .field("next_id", &self.next_id)
            .field("revision", &self.revision)
            .finish()
    }
}

impl Default for Database {
    fn default() -> Self {
        Database { tables: Tables::default(), next_id: 1, revision: Revision(0) }
    }
}
