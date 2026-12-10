//! Commands and transactions: every change by a person, script or agent, with undo, redo and audit
//!
//! - Design: DESIGN_SPEC.md §14.2
//! - Milestone: M0
//! - Reuse: Port the command, session and undo design of PCBCraft's `pcbcraft-engine` (tangency-labs/pcbcraft crates/engine/src/command_api, edits.rs) with attribution.
//!
//! **Status: architectural skeleton.** The types below are the proposed design. Every function
//! returns [`Refusal::NotImplemented`] until someone implements it: pick one, read its spec
//! section, and send a PR with tests (CONTRIBUTING.md, "Finding work").
#![allow(unused_variables)] // Stub parameters. Remove once this crate's functions are implemented.

use siliconcraft_database::{CellId, Database, Geometry, InstanceId, LibraryId, NetId, Revision, ShapeId, ViewId, ViewKind};
use siliconcraft_geometry::Transform;
use siliconcraft_pdk::LayerId;
pub use siliconcraft_refusal::{Refusal, Result};

/// Every change to a design. Each variant's name is its MCP tool name (DESIGN_SPEC.md §14.1).
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum Command {
    CreateLibrary { name: String },
    CreateCell { library: LibraryId, name: String },
    AddView { cell: CellId, kind: ViewKind },
    AddShape { view: ViewId, layer: LayerId, geometry: Geometry },
    RemoveShape { view: ViewId, shape: ShapeId },
    PlaceInstance { view: ViewId, master: CellId, name: String, transform: Transform },
    MoveInstance { view: ViewId, instance: InstanceId, transform: Transform },
    SetParameter { view: ViewId, instance: InstanceId, name: String, value: String },
    CreateNet { view: ViewId, name: String },
    AssignNet { view: ViewId, shape: ShapeId, net: Option<NetId> },
}

/// Who made a change: shown in history and the audit log.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Origin {
    Person,
    Agent { client: String },
    Script { name: String },
}

/// What a caller may do (DESIGN_SPEC.md §14.2).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Permission {
    ReadOnly,
    Edit,
}

/// Commands applied together or not at all. `base` is the revision they were written against;
/// committing onto a newer revision is a concurrent modification and is refused.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Transaction {
    pub label: String,
    pub origin: Origin,
    pub base: Revision,
    pub commands: Vec<Command>,
}

/// What a committed transaction changed: drives undo, result invalidation and the audit log.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChangeSet {
    pub revision: Revision,
    pub cells: Vec<CellId>,
    pub views: Vec<ViewId>,
}

/// The result of a dry run: what would change, and warnings.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Preview {
    pub changes: ChangeSet,
    pub warnings: Vec<String>,
}

/// One audit log entry.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AuditEntry {
    pub revision: Revision,
    pub label: String,
    pub origin: Origin,
}

/// Undo and redo stacks and the audit log for one session.
#[derive(Debug, Clone, Default)]
pub struct History {
    _todo: (),
}

impl Command {
    /// TODO(M0): The command's stable name, such as `layout.create_polygon`.
    pub fn name(&self) -> Result<&'static str> {
        Err(Refusal::not_implemented("commands::Command::name", "§14.2"))
    }

    /// TODO(M0): The permission it needs.
    pub fn permission(&self) -> Result<Permission> {
        Err(Refusal::not_implemented("commands::Command::permission", "§14.2"))
    }

    /// TODO(M0): Check the command against the database without changing it.
    pub fn validate(&self, database: &Database) -> Result<()> {
        Err(Refusal::not_implemented("commands::Command::validate", "§14.2"))
    }
}

impl History {
    /// TODO(M0): An empty history.
    pub fn new() -> Result<Self> {
        Err(Refusal::not_implemented("commands::History::new", "§14.2"))
    }

    /// TODO(M0): Apply a transaction atomically and record it for undo.
    pub fn commit(&mut self, database: &mut Database, transaction: Transaction) -> Result<ChangeSet> {
        Err(Refusal::not_implemented("commands::History::commit", "§14.2"))
    }

    /// TODO(M0): What a transaction would change, without changing anything.
    pub fn preview(&self, database: &Database, transaction: &Transaction) -> Result<Preview> {
        Err(Refusal::not_implemented("commands::History::preview", "§14.2"))
    }

    /// TODO(M0): Undo the last transaction; `None` when there is nothing to undo.
    pub fn undo(&mut self, database: &mut Database) -> Result<Option<ChangeSet>> {
        Err(Refusal::not_implemented("commands::History::undo", "§14.2"))
    }

    /// TODO(M0): Redo the last undone transaction.
    pub fn redo(&mut self, database: &mut Database) -> Result<Option<ChangeSet>> {
        Err(Refusal::not_implemented("commands::History::redo", "§14.2"))
    }

    /// TODO(M0): Every committed transaction, oldest first.
    pub fn audit_log(&self) -> Result<Vec<AuditEntry>> {
        Err(Refusal::not_implemented("commands::History::audit_log", "§14.2"))
    }
}
