//! Commands and transactions: every change by a person, script or agent, with undo, redo and audit
//!
//! - Design: DESIGN_SPEC.md §14.2
//! - Milestone: M0
//! - Reuse: follows the session and undo design of PCBCraft's `pcbcraft-engine` (`Session` in
//!   crates/engine/src/authoring.rs, revision 94de587): whole-state snapshots for undo, an expected
//!   revision on every change, previews that touch nothing, identifiers and revisions that undo never
//!   rewinds. No code is copied; see ATTRIBUTION.md.
//!
//! **Status: implemented for M0.** A [`Transaction`] applies all of its commands or none. It names the
//! revision it was written against, and a transaction written against an older revision is refused as
//! a [`Refusal::Conflict`]. One that changes nothing, such as moving an instance to where it already is,
//! leaves the revision, the history and the audit log as they were. [`History`] keeps undo and redo as
//! snapshots of the whole database, which is simple and exact. Snapshots share the cells and views that
//! did not change between them, and an edited view is copied whole. So many edits of a very large view can
//! undo fewer transactions than [`UNDO_LIMIT`]. A [`Draft`] tries commands on a copy as a transaction
//! grows, so that a later command can name what an earlier one created.

use std::collections::BTreeSet;

use siliconcraft_database::{
    AbstractDefinition, AbstractPin, ArraySpec, Cell, CellId, CellView, Database, Geometry, Instance, InstanceId, LaterPort, LibraryId, Net, NetId,
    Port, PortDirection, PortId, Revision, Shape, ShapeId, ViewId, ViewKind,
};
use siliconcraft_geometry::{Point, Transform};
use siliconcraft_pdk::LayerId;
pub use siliconcraft_refusal::{Refusal, Result};

mod draft;
#[cfg(test)]
mod tests;

pub use draft::Draft;

/// How many transactions [`History`] can undo. Older ones are dropped.
pub const UNDO_LIMIT: usize = 200;

/// About how many bytes the snapshots for undo may take. Older ones are dropped beyond it, but never
/// the last, so the last transaction can always be undone. Editing a view of a million rectangles takes
/// about 200 MB for each step, because an edited view is copied whole.
const UNDO_BYTES: usize = 1 << 30;

/// Every change to a design. Each variant's [`Command::name`] is its MCP tool name (DESIGN_SPEC.md §14.1).
///
/// The commands that set one value of a shape or an instance keep its id and everything else about it.
/// Setting a value that is already there changes nothing. Array pitches are in the parent view's
/// coordinates. A port is on a net of its own view, and removing a shape or a port keeps its net.
///
/// [`Command::AppendAbstracts`] adds an abstract view to the cell of each name, and creates the cells that
/// the library does not have. It refuses a cell that has an abstract already.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum Command {
    CreateLibrary { name: String },
    CreateCell { library: LibraryId, name: String },
    AddView { cell: CellId, kind: ViewKind },
    AddShape { view: ViewId, layer: LayerId, geometry: Geometry },
    AppendLayouts { library: LibraryId, layouts: Vec<LayoutDefinition> },
    AppendAbstracts { library: LibraryId, abstracts: Vec<AbstractDefinition> },
    SetShapeGeometry { view: ViewId, shape: ShapeId, geometry: Geometry },
    SetShapeLayer { view: ViewId, shape: ShapeId, layer: LayerId },
    RemoveShape { view: ViewId, shape: ShapeId },
    PlaceInstance { view: ViewId, master: CellId, name: String, transform: Transform },
    PlaceArray { view: ViewId, master: CellId, name: String, transform: Transform, array: ArraySpec },
    MoveInstance { view: ViewId, instance: InstanceId, transform: Transform },
    RemoveInstance { view: ViewId, instance: InstanceId },
    SetParameter { view: ViewId, instance: InstanceId, name: String, value: String },
    CreateNet { view: ViewId, name: String },
    AssignNet { view: ViewId, shape: ShapeId, net: Option<NetId> },
    CreatePort { view: ViewId, name: String, net: NetId, direction: PortDirection },
    RemovePort { view: ViewId, port: PortId },
}

/// A new layout cell and its contents, ready to append to a library.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LayoutDefinition {
    pub name: String,
    pub shapes: Vec<(LayerId, Geometry)>,
    pub placements: Vec<LayoutPlacement>,
}

/// A placement within a batch of new layout cells.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LayoutPlacement {
    pub name: String,
    /// Index of the master in `Command::AppendLayouts::layouts`.
    pub master: usize,
    pub transform: Transform,
    pub array: Option<ArraySpec>,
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
///
/// A command names objects by id, so to use an object that the same transaction creates, build it with a
/// [`Draft`], which hands out the ids that the commit will create.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Transaction {
    pub label: String,
    pub origin: Origin,
    pub base: Revision,
    pub commands: Vec<Command>,
}

/// An object a transaction created, in the order its commands ran.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Created {
    Library(LibraryId),
    Cell(CellId),
    View(ViewId),
    Shape(ShapeId),
    Instance(InstanceId),
    Net(NetId),
    Port(PortId),
}

/// What a committed transaction changed: drives undo, result invalidation and the audit log.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ChangeSet {
    /// The revision the database is at afterwards.
    pub revision: Revision,
    /// Cells whose content changed, sorted. Results derived from them are stale (DB-010).
    pub cells: Vec<CellId>,
    /// Views whose content changed, sorted.
    pub views: Vec<ViewId>,
    /// Objects created, in command order. Empty for undo and redo.
    pub created: Vec<Created>,
}

/// The result of a dry run: what would change, and warnings.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Preview {
    pub changes: ChangeSet,
    pub warnings: Vec<String>,
}

/// What an audit entry records.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AuditAction {
    Commit,
    Undo,
    Redo,
}

/// One audit log entry.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AuditEntry {
    pub revision: Revision,
    pub action: AuditAction,
    pub label: String,
    pub origin: Origin,
}

/// One undoable step: the state to return to, and what the original transaction touched.
#[derive(Debug, Clone)]
struct Step {
    label: String,
    state: Database,
    /// What `state` takes, from [`snapshot_bytes`].
    bytes: usize,
    cells: Vec<CellId>,
    views: Vec<ViewId>,
}

/// Undo and redo stacks and the audit log for one session. Every change to the database should go
/// through one `History`, which refuses to undo over changes it did not make.
#[derive(Debug, Clone)]
pub struct History {
    undo: Vec<Step>,
    redo: Vec<Step>,
    audit: Vec<AuditEntry>,
    /// The revision this history last left the database at.
    current: Option<Revision>,
    /// About how many bytes `undo` may take after a commit.
    undo_bytes: usize,
}

impl Default for History {
    fn default() -> Self {
        Self { undo: Vec::new(), redo: Vec::new(), audit: Vec::new(), current: None, undo_bytes: UNDO_BYTES }
    }
}

/// About how many bytes a snapshot takes that differs from the next one in these cells and views. The two
/// share everything else, for which each has a pointer.
fn snapshot_bytes(database: &Database, cells: &[CellId], views: &[ViewId]) -> usize {
    // The nodes of a map are about half full when its keys were added in order.
    const fn entry<T>() -> usize {
        2 * size_of::<T>()
    }
    let shared = |count: usize| count * entry::<(u64, usize)>();
    let mut bytes = 0;
    for library in database.libraries() {
        // A library is copied when it gets a cell: its list of cells, and the index of their names.
        bytes += shared(1) + library.cells.len() * (size_of::<CellId>() + entry::<(u64, CellId)>());
        let placed = library.cells.iter().filter_map(|&cell| database.cell(cell).ok());
        bytes += placed.map(|cell| shared(1 + cell.views.len())).sum::<usize>();
    }
    bytes += cells.iter().filter_map(|&cell| database.cell(cell).ok()).map(|cell| entry::<Cell>() + cell.name.len()).sum::<usize>();
    for view in views.iter().filter_map(|&view| database.view(view).ok()) {
        bytes += entry::<CellView>();
        bytes += view.shapes.len() * entry::<Shape>() + view.instances.len() * entry::<Instance>();
        bytes += view.nets.len() * entry::<Net>() + view.ports.len() * entry::<Port>();
        for shape in view.shapes.values() {
            bytes += match &shape.geometry {
                Geometry::Rect(_) => 0,
                Geometry::Polygon(polygon) => polygon.points.len() * size_of::<Point>(),
                Geometry::Path(path) => path.points.len() * size_of::<Point>(),
                Geometry::Label { text, .. } => text.len(),
            };
        }
        for instance in view.instances.values() {
            let parameters = instance.parameters.iter().map(|(name, value)| size_of::<(String, String)>() + name.len() + value.len());
            bytes += instance.name.len() + parameters.sum::<usize>();
        }
        bytes += view.nets.values().map(|net| net.name.len()).chain(view.ports.values().map(|port| port.name.len())).sum::<usize>();
        if let Some(info) = &view.abstract_info {
            bytes += info.pins.len() * size_of::<AbstractPin>() + info.later_ports.len() * size_of::<LaterPort>();
            bytes += info.foreign.as_ref().map_or(0, String::len) + info.sites.iter().map(|site| size_of::<String>() + site.len()).sum::<usize>();
        }
    }
    bytes
}

/// Say which of several commands was refused. An overflow has no reason to add it to.
fn about_command(index: usize, commands: &[Command], refusal: Refusal) -> Refusal {
    let Some(name) = commands.get(index).filter(|_| commands.len() > 1).and_then(|command| command.name().ok()) else {
        return refusal;
    };
    let named = |reason: String| format!("command {} of {} ({name}): {reason}", index + 1, commands.len());
    match refusal {
        Refusal::Invalid { what, reason } => Refusal::invalid(what, named(reason)),
        Refusal::Unsupported { what, reason } => Refusal::unsupported(what, named(reason)),
        other => other,
    }
}

/// Cells and views a command touches, gathered across a transaction.
#[derive(Default)]
struct Touched {
    cells: BTreeSet<CellId>,
    views: BTreeSet<ViewId>,
    created: Vec<Created>,
}

impl Touched {
    fn view(&mut self, database: &Database, view: ViewId) -> Result<()> {
        self.cells.insert(database.view(view)?.cell);
        self.views.insert(view);
        Ok(())
    }

    fn extend(&mut self, other: Touched) {
        self.cells.extend(other.cells);
        self.views.extend(other.views);
        self.created.extend(other.created);
    }

    fn into_changes(self, revision: Revision) -> ChangeSet {
        ChangeSet { revision, cells: self.cells.into_iter().collect(), views: self.views.into_iter().collect(), created: self.created }
    }
}

impl Command {
    /// The command's stable name, such as `layout.create_shape`: its MCP tool name and audit name.
    pub fn name(&self) -> Result<&'static str> {
        Ok(match self {
            Command::CreateLibrary { .. } => "library.create",
            Command::CreateCell { .. } => "library.create_cell",
            Command::AddView { .. } => "cell.add_view",
            Command::AddShape { .. } => "layout.create_shape",
            Command::AppendLayouts { .. } => "layout.append",
            Command::AppendAbstracts { .. } => "abstract.append",
            Command::SetShapeGeometry { .. } => "layout.set_shape_geometry",
            Command::SetShapeLayer { .. } => "layout.set_shape_layer",
            Command::RemoveShape { .. } => "layout.remove_shape",
            Command::PlaceInstance { .. } => "cell.place_instance",
            Command::PlaceArray { .. } => "cell.place_array",
            Command::MoveInstance { .. } => "cell.move_instance",
            Command::RemoveInstance { .. } => "cell.remove_instance",
            Command::SetParameter { .. } => "cell.set_parameter",
            Command::CreateNet { .. } => "net.create",
            Command::AssignNet { .. } => "net.assign_shape",
            Command::CreatePort { .. } => "port.create",
            Command::RemovePort { .. } => "port.remove",
        })
    }

    /// The permission it needs. Every command changes the design, so all need [`Permission::Edit`].
    pub fn permission(&self) -> Result<Permission> {
        Ok(Permission::Edit)
    }

    /// Check the command against the database without changing it: it runs on a copy.
    pub fn validate(&self, database: &Database) -> Result<()> {
        self.apply(&mut database.clone(), &mut Touched::default())
    }

    fn apply(&self, database: &mut Database, touched: &mut Touched) -> Result<()> {
        match self {
            Command::CreateLibrary { name } => {
                touched.created.push(Created::Library(database.create_library(name)?));
            }
            Command::CreateCell { library, name } => {
                let cell = database.create_cell(*library, name)?;
                touched.cells.insert(cell);
                touched.created.push(Created::Cell(cell));
            }
            Command::AddView { cell, kind } => {
                let view = database.add_view(*cell, *kind)?;
                touched.cells.insert(*cell);
                touched.views.insert(view);
                touched.created.push(Created::View(view));
            }
            Command::AddShape { view, layer, geometry } => {
                touched.created.push(Created::Shape(database.insert_shape(*view, *layer, geometry.clone())?));
                touched.view(database, *view)?;
            }
            Command::AppendLayouts { library, layouts } => append_layouts(database, *library, layouts, touched)?,
            Command::AppendAbstracts { library, abstracts } => append_abstracts(database, *library, abstracts, touched)?,
            Command::SetShapeGeometry { view, shape, geometry } => {
                database.set_shape_geometry(*view, *shape, geometry.clone())?;
                touched.view(database, *view)?;
            }
            Command::SetShapeLayer { view, shape, layer } => {
                database.set_shape_layer(*view, *shape, *layer)?;
                touched.view(database, *view)?;
            }
            Command::RemoveShape { view, shape } => {
                database.remove_shape(*view, *shape)?;
                touched.view(database, *view)?;
            }
            Command::PlaceInstance { view, master, name, transform } => {
                touched.created.push(Created::Instance(database.place_instance(*view, *master, name, *transform)?));
                touched.view(database, *view)?;
            }
            Command::PlaceArray { view, master, name, transform, array } => {
                touched.created.push(Created::Instance(database.place_array_instance(*view, *master, name, *transform, *array)?));
                touched.view(database, *view)?;
            }
            Command::MoveInstance { view, instance, transform } => {
                database.move_instance(*view, *instance, *transform)?;
                touched.view(database, *view)?;
            }
            Command::RemoveInstance { view, instance } => {
                database.remove_instance(*view, *instance)?;
                touched.view(database, *view)?;
            }
            Command::SetParameter { view, instance, name, value } => {
                database.set_parameter(*view, *instance, name, value)?;
                touched.view(database, *view)?;
            }
            Command::CreateNet { view, name } => {
                touched.created.push(Created::Net(database.create_net(*view, name)?));
                touched.view(database, *view)?;
            }
            Command::AssignNet { view, shape, net } => {
                database.assign_net(*view, *shape, *net)?;
                touched.view(database, *view)?;
            }
            Command::CreatePort { view, name, net, direction } => {
                touched.created.push(Created::Port(database.create_port(*view, name, *net, *direction)?));
                touched.view(database, *view)?;
            }
            Command::RemovePort { view, port } => {
                database.remove_port(*view, *port)?;
                touched.view(database, *view)?;
            }
        }
        Ok(())
    }
}

fn append_layouts(database: &mut Database, library: LibraryId, layouts: &[LayoutDefinition], touched: &mut Touched) -> Result<()> {
    const WHAT: &str = "commands::append_layouts";
    if layouts.is_empty() {
        return Err(Refusal::invalid(WHAT, "a layout batch must contain at least one cell"));
    }

    // Create the definitions first so a placement can reference any master in the batch.
    let mut allocated = Vec::with_capacity(layouts.len());
    for layout in layouts {
        let cell = database.create_cell(library, &layout.name)?;
        let view = database.add_view(cell, ViewKind::Layout)?;
        touched.cells.insert(cell);
        touched.views.insert(view);
        touched.created.extend([Created::Cell(cell), Created::View(view)]);
        allocated.push((cell, view));
    }
    for (layout, &(_, view)) in layouts.iter().zip(&allocated) {
        for (layer, geometry) in &layout.shapes {
            touched.created.push(Created::Shape(database.insert_shape(view, *layer, geometry.clone())?));
        }
        for placement in &layout.placements {
            let &(master, _) = allocated.get(placement.master).ok_or_else(|| {
                Refusal::invalid(
                    WHAT,
                    format!("placement {:?} in {:?} has an unknown layout master index {}", placement.name, layout.name, placement.master),
                )
            })?;
            let instance = match placement.array {
                Some(array) => database.place_array_instance(view, master, &placement.name, placement.transform, array)?,
                None => database.place_instance(view, master, &placement.name, placement.transform)?,
            };
            touched.created.push(Created::Instance(instance));
        }
    }
    Ok(())
}

fn append_abstracts(database: &mut Database, library: LibraryId, abstracts: &[AbstractDefinition], touched: &mut Touched) -> Result<()> {
    if abstracts.is_empty() {
        return Err(Refusal::invalid("commands::append_abstracts", "a batch of abstracts must contain at least one cell"));
    }
    for definition in abstracts {
        let is_new = database.find_cell(library, &definition.name).is_err();
        let id = database.append_abstract(library, definition)?;
        let view = database.view(id)?;
        touched.cells.insert(view.cell);
        touched.views.insert(id);
        touched.created.extend(is_new.then_some(Created::Cell(view.cell)));
        touched.created.push(Created::View(id));
        // Objects get their ids in the order in which they are created.
        let nets = view.nets.keys().map(|&net| (net.0, Created::Net(net)));
        let ports = view.ports.keys().map(|&port| (port.0, Created::Port(port)));
        let shapes = view.shapes.keys().map(|&shape| (shape.0, Created::Shape(shape)));
        let mut created: Vec<_> = nets.chain(ports).chain(shapes).collect();
        created.sort_unstable_by_key(|&(id, _)| id);
        touched.created.extend(created.into_iter().map(|(_, object)| object));
    }
    Ok(())
}

impl History {
    /// An empty history.
    pub fn new() -> Result<Self> {
        Ok(Self::default())
    }

    /// Whether there is a transaction to undo.
    pub fn can_undo(&self) -> bool {
        !self.undo.is_empty()
    }

    /// Whether there is an undone transaction to redo.
    pub fn can_redo(&self) -> bool {
        !self.redo.is_empty()
    }

    /// Apply a transaction to a copy of the database: the copy and what changed, or the first refusal.
    fn plan(database: &Database, transaction: &Transaction) -> Result<(Database, ChangeSet)> {
        const WHAT: &str = "commands::History::commit";
        let current = database.revision()?;
        if transaction.base != current {
            return Err(Refusal::conflict(
                WHAT,
                format!(
                    "{:?} was written against revision {}, and the design is now at revision {}",
                    transaction.label, transaction.base.0, current.0
                ),
            ));
        }
        let mut next = database.clone();
        let mut touched = Touched::default();
        for (index, command) in transaction.commands.iter().enumerate() {
            let before = next.revision()?;
            let mut step = Touched::default();
            command.apply(&mut next, &mut step).map_err(|refusal| about_command(index, &transaction.commands, refusal))?;
            // A command that set a value the object already had makes no result stale.
            if next.revision()? != before {
                touched.extend(step);
            }
        }
        let revision = next.revision()?;
        Ok((next, touched.into_changes(revision)))
    }

    /// Refuse to undo or redo over changes made to the database outside this history.
    fn check_current(&self, what: &'static str, database: &Database) -> Result<()> {
        let revision = database.revision()?;
        match self.current {
            Some(expected) if expected != revision => Err(Refusal::conflict(
                what,
                format!("the design changed outside this history: expected revision {}, found {}", expected.0, revision.0),
            )),
            _ => Ok(()),
        }
    }

    /// Apply a transaction atomically and record it for undo. A refused command leaves the database,
    /// the history and the audit log as they were. So does a transaction that changes nothing, because
    /// it is empty or sets only values that are already there: its change set is empty, at the
    /// revision it was written against.
    pub fn commit(&mut self, database: &mut Database, transaction: Transaction) -> Result<ChangeSet> {
        let (next, changes) = Self::plan(database, &transaction)?;
        if changes.revision == transaction.base {
            return Ok(changes);
        }
        // Changes made outside this history make its older steps unsafe to return to.
        if self.current.is_some_and(|expected| Some(expected) != database.revision().ok()) {
            self.undo.clear();
            self.redo.clear();
        }
        let before = std::mem::replace(database, next);
        let bytes = snapshot_bytes(&before, &changes.cells, &changes.views);
        self.undo.push(Step { label: transaction.label.clone(), state: before, bytes, cells: changes.cells.clone(), views: changes.views.clone() });
        let mut kept: usize = self.undo.iter().map(|step| step.bytes).sum();
        while self.undo.len() > UNDO_LIMIT || (self.undo.len() > 1 && kept > self.undo_bytes) {
            kept -= self.undo.remove(0).bytes;
        }
        self.redo.clear();
        self.current = Some(changes.revision);
        self.audit.push(AuditEntry { revision: changes.revision, action: AuditAction::Commit, label: transaction.label, origin: transaction.origin });
        Ok(changes)
    }

    /// What a transaction would change, without changing anything.
    pub fn preview(&self, database: &Database, transaction: &Transaction) -> Result<Preview> {
        let (_, changes) = Self::plan(database, transaction)?;
        let mut warnings = Vec::new();
        if transaction.commands.is_empty() {
            warnings.push("the transaction has no commands".to_string());
        } else if changes.revision == transaction.base {
            warnings.push("the transaction changes nothing: the design already has these values".to_string());
        }
        Ok(Preview { changes, warnings })
    }

    /// Move one step between the stacks: the shared body of undo and redo.
    fn travel(&mut self, database: &mut Database, origin: Origin, action: AuditAction) -> Result<Option<ChangeSet>> {
        let what = match action {
            AuditAction::Redo => "commands::History::redo",
            _ => "commands::History::undo",
        };
        self.check_current(what, database)?;
        let (from, to) = match action {
            AuditAction::Redo => (&mut self.redo, &mut self.undo),
            _ => (&mut self.undo, &mut self.redo),
        };
        // A restore consumes its snapshot, so check the revision limit before taking a step.
        if !from.is_empty() && database.revision()?.0 == u64::MAX {
            return Err(Refusal::overflow(what));
        }
        let Some(step) = from.pop() else {
            return Ok(None);
        };
        let now = database.clone();
        database.restore(step.state)?;
        let revision = database.revision()?;
        let bytes = snapshot_bytes(&now, &step.cells, &step.views);
        to.push(Step { label: step.label.clone(), state: now, bytes, cells: step.cells.clone(), views: step.views.clone() });
        self.current = Some(revision);
        self.audit.push(AuditEntry { revision, action, label: step.label, origin });
        Ok(Some(ChangeSet { revision, cells: step.cells, views: step.views, created: Vec::new() }))
    }

    /// Undo the last transaction; `None` when there is nothing to undo. The revision moves forward
    /// and identifiers are not reused, so results derived before the undo stay distinguishable.
    pub fn undo(&mut self, database: &mut Database, origin: Origin) -> Result<Option<ChangeSet>> {
        self.travel(database, origin, AuditAction::Undo)
    }

    /// Redo the last undone transaction; `None` when there is nothing to redo.
    pub fn redo(&mut self, database: &mut Database, origin: Origin) -> Result<Option<ChangeSet>> {
        self.travel(database, origin, AuditAction::Redo)
    }

    /// Every commit, undo and redo, oldest first.
    pub fn audit_log(&self) -> Result<Vec<AuditEntry>> {
        Ok(self.audit.clone())
    }
}
