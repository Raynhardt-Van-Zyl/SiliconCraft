//! The headless engine every interface drives: sessions, commands, queries, events and saves
//!
//! - Design: DESIGN_SPEC.md §5
//! - Milestone: M0
//! - Reuse: Follow PCBCraft's `pcbcraft-engine` Session (tangency-labs/pcbcraft crates/engine): one session type that the app, CLI and MCP server share.
//!
//! Sessions open native project folders and route all changes through the shared command history.
//! Undo, redo and audit history last for the lifetime of an open session. A session can also combine
//! layers, align shapes and snap them to the manufacturing grid, each as one undoable transaction.
//! It runs the native design rule checks, extracts the nets and the transistors of a layout, and compares them
//! with a netlist, all with the verified PDK.
//! It imports and exports layouts as GDSII and OASIS, and the abstracts of cells as LEF.
//!
//! It draws schematics too: devices of the PDK, wires, labels, ports and symbols, each edit as one undoable
//! transaction that connects only what was asked for. A `SchematicDraft` makes several edits one step. It checks
//! the electrical rules of a schematic hierarchy and writes its netlist for ngspice.
//!
//! [`Session::cross_probe`] leads from an instance or net of a schematic to its place in a layout, and from a point or
//! a shape of the layout back. The links come from one comparison and are stored nowhere. [`CrossProbe`] says when
//! they are out of date.
//! [`Session::place_layouts`] generates and places the layout of schematic instances, and stores in each placed cell which
//! instance it is for. Whatever uses that record compares it with the drawing first.
//! [`merge_projects`] combines the designs of two Git branches in the project folder that Git has merged.
//!
//! `Session::simulate` runs a drawn cell in a testbench with an installed ngspice and a corner of the verified PDK.
//! It is not part of a build for the browser, which cannot start another program.
//!
//! [`Session::extract_wires`] gives the capacitance that each wire of a layout has to the substrate, with the net of the
//! schematic that it is on. [`Session::export_spef_file`] writes the values, and a simulation can have them.
//!
//! A project that was made without a PDK package can get one later, if its design fits: `package.rs` says what is
//! compared.

use std::collections::BTreeMap;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::mpsc::{self, Receiver, Sender};

use siliconcraft_commands::{AuditEntry, ChangeSet, History, LayoutDefinition, LayoutPlacement, Preview};
pub use siliconcraft_commands::{Command, Origin, Transaction, UndoReach};
pub use siliconcraft_connectivity::{
    Connectivity, DanglingCut, ExtractedNet, LooseEnds, NameCoverage, Open, PlacedLabel, PlacedShape, Short, Status as NetStatus, UnattachedLabel,
    UnattachedReason, UncoveredPin,
};
pub use siliconcraft_database::{
    CellId, Database, Geometry, Instance, InstanceId, LayoutLink, PathStep, Port, PortDirection, PortId, Shape, ShapeId, ViewId, ViewKind,
};
use siliconcraft_database::{Library, LibraryId, Revision, SCHEMA_VERSION};
use siliconcraft_drc as drc;
pub use siliconcraft_drc::{DrcReport, Exemption, RuleCoverage, Status as DrcStatus, UnsupportedRule, Violation};
pub use siliconcraft_formats::{GdsLimits, LefLayer, UnsupportedRecord};
use siliconcraft_formats::{GdsOptions, ImportReport, encode_gds, read_gds};
pub use siliconcraft_geometry::{Point, Rotation, Transform};
use siliconcraft_layout::boolean_layers;
pub use siliconcraft_layout::{AlignEdge, BooleanOp, HierarchySpatialIndex, PlacedShapeBounds, ViewSpatialIndex};
pub use siliconcraft_lvs::{Basis, CompareOptions, Extraction, LvsReport, NetPlace, Source as LvsSource};
pub use siliconcraft_netlist::{is_ground, net_key, parse_spice_number};
use siliconcraft_pdk::{self as pdk, PdkLock, Technology};
pub use siliconcraft_pdk::{GdsLayer, LayerId};
pub use siliconcraft_pex::{LayerWire, NetWires, Wires};
pub use siliconcraft_refusal::{Refusal, Result};
pub use siliconcraft_schematic::{
    Anchor, Device, ErcHierarchy, ErcObject, ErcReport, ErcRule, ErcStatus, ErcViolation, Item, Loose, NetName, Nets, PinRef, PlacedPin,
    SchematicNet, SchematicNetPlace, Symbol, SymbolPin,
};
use siliconcraft_storage::{self as storage, ProjectIdentity, ProjectManifest, SavedDesign};
pub use siliconcraft_waveform::{Crossing, Derivation, Edge, Measurement, Quantity, Signal, Sweep, Values, WaveformSet, add_derived, measure};

/// The most shapes one layer boolean adds. Each takes about a hundred bytes in the design and more on its way
/// there, as a command, so this is far below the limit on the rectangles of a region.
const MAX_BOOLEAN_SHAPES: usize = 1 << 20;

/// What to tell someone who needs the technology of a project that has none. All programs show this. It names the
/// command line because no other program adds one. From Rust, [`Session::add_package`] does.
const NO_PACKAGE: &str = "the project has no PDK package. Add one with siliconcraft-cli add-package <project folder> --pdk <package folder>";

const OPEN_WITH_PDK: &str = "engine::Session::open_with_pdk";

mod cross_probe;
mod lef;
mod lvs;
mod merging;
mod nets;
mod oasis;
mod package;
mod parasitics;
mod placing;
mod schematics;
mod shapes;
#[cfg(not(target_family = "wasm"))]
mod simulation;
#[cfg(test)]
mod tests;

pub use cross_probe::{
    Contradiction, CrossProbe, DeviceLink, DrawnDevice, InstanceAnswer, LinkCheck, MAX_CHECK_STEPS, MAX_LISTED, MAX_PROBE_HITS, MeantPlace,
    NetCounterpart, NetLink, NoLink, PlaceAnswer, PlacedDevice, PlacedNet,
};
pub use lef::{LefExport, LefImport};
pub use merging::{
    CellName, Change, CheckAgain, DroppedLink, FileConflict, IdRun, LinkLoss, MergeProblem, MergeRequest, Merged, Place, ProjectMerge, Side, Version,
    ViewName, merge_projects,
};
pub use package::{OffGridLayout, PackageFit, UncheckedLayout, UsedLayer};
#[cfg(not(target_family = "wasm"))]
pub use parasitics::SimulatedWires;
pub use parasitics::{Annotation, Blocker, LayoutWires, NOT_IN_WIRE_CAPACITANCE, WIRE_CAPACITANCE, alike_text, junctions_text, not_compared_text};
pub use placing::{
    CellFrom, MAX_COMPARED, MAX_GENERATED_SHAPES, MAX_PIN_ISLANDS, MAX_PLACED, PinMetal, PlaceReport, PlaceRequest, PlacedLayout, PresentLayout,
    PresentState, Which,
};
pub use schematics::{PinTouch, Placement, SchematicDraft, SchematicErc, SchematicNetlist, SchematicObject};
#[cfg(not(target_family = "wasm"))]
pub use simulation::{PreparedSimulation, Simulation, SimulationJob, read_derivations};

/// Something that happened in a session, for the UI, the MCP server and result invalidation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Event {
    Changed(ChangeSet),
    /// The project folder now holds the design of this revision, which [`Session::saved_revision`] gives too. A
    /// save that fails after its commit also sends this, because its design is saved all the same.
    Saved {
        revision: Revision,
    },
    /// The project has this package from now on, and the session has its technology loaded. The design is the same, so
    /// results that need no package stay right.
    PackageAdded {
        lock: PdkLock,
    },
    /// Cells directly touched by a change. Consumers can also use the revision in [`Event::Changed`]
    /// to invalidate results that depend on other cells in the design.
    ResultsStale {
        cells: Vec<CellId>,
    },
}

/// A one-screen summary of an open project.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProjectSummary {
    pub name: String,
    pub revision: Revision,
    pub technology: Option<PdkLock>,
    pub libraries: Vec<String>,
}

/// What the import of a layout file added to the design, and what the file said that the design does not.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LayoutImport {
    pub changes: ChangeSet,
    /// What the design represents in another way than the file did, with the same geometry.
    pub warnings: Vec<String>,
    /// Kinds of optional record in the file that have no place in the design, with how often each occurs.
    pub not_kept: Vec<UnsupportedRecord>,
}

/// Append the result of a layer boolean to the same layout view as its inputs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LayerBooleanEdit {
    pub view: ViewId,
    pub left: LayerId,
    pub right: LayerId,
    pub operation: BooleanOp,
    pub output: LayerId,
}

/// An open project with a validated design and a session-local command history.
#[derive(Debug)]
pub struct Session {
    dir: PathBuf,
    project: ProjectIdentity,
    technology: Option<Technology>,
    /// The folder of the package that `technology` was loaded from.
    #[cfg_attr(target_family = "wasm", allow(dead_code))]
    package: Option<PathBuf>,
    database: Database,
    /// What the project folder holds, as far as this session knows.
    saved: SavedDesign,
    history: History,
    subscribers: Vec<Sender<Event>>,
    /// Tells this session from every other one, for results that only hold in it.
    identity: Arc<()>,
}

impl Session {
    /// Create a project in a new or empty folder and bind an installed PDK when supplied.
    pub fn create(dir: &Path, name: &str, package: Option<&Path>) -> Result<Session> {
        let technology = package.map(pdk::load).transpose()?;
        let dir = absolute_dir("engine::Session::create", dir)?;
        let manifest = ProjectManifest {
            name: name.to_owned(),
            schema_version: SCHEMA_VERSION,
            created_with: format!("SiliconCraft {}", env!("CARGO_PKG_VERSION")),
        };
        match (technology, package) {
            (Some(technology), Some(package)) => {
                storage::create_with_technology(&dir, &manifest, &technology.lock)?;
                Self::open_project(dir)?.with_technology(technology, package)
            }
            _ => {
                storage::create(&dir, &manifest)?;
                Self::open_project(dir)
            }
        }
    }

    /// Open and validate a project folder. Any saved PDK lock is available in [`Self::summary`].
    pub fn open(dir: &Path) -> Result<Session> {
        Self::open_project(absolute_dir("engine::Session::open", dir)?)
    }

    /// Open the project and load the supplied package if it matches the recorded lock. A project that has no package is
    /// refused before this one is read: [`Self::add_package`] adds one.
    pub fn open_with_pdk(dir: &Path, package: &Path) -> Result<Session> {
        let session = Self::open(dir)?;
        session.recorded_lock()?;
        session.with_technology(pdk::load(package)?, package)
    }

    fn with_technology(mut self, technology: Technology, package: &Path) -> Result<Self> {
        if let Some(difference) = package::other_package(self.recorded_lock()?, &technology.lock, package) {
            let reason = format!("{difference}. Open the project with its own package, unchanged. It cannot change to another one");
            return Err(Refusal::invalid(OPEN_WITH_PDK, reason));
        }
        self.package = Some(absolute_dir(OPEN_WITH_PDK, package)?);
        self.technology = Some(technology);
        Ok(self)
    }

    fn recorded_lock(&self) -> Result<&PdkLock> {
        self.project.technology().ok_or_else(|| Refusal::unsupported(OPEN_WITH_PDK, NO_PACKAGE))
    }

    fn open_project(dir: PathBuf) -> Result<Session> {
        let (project, database, _) = storage::load_with_technology(&dir)?;
        Ok(Self {
            dir,
            project,
            technology: None,
            package: None,
            saved: SavedDesign::new(database.clone()),
            database,
            history: History::default(),
            subscribers: Vec::new(),
            identity: Arc::new(()),
        })
    }

    /// Commit a transaction through the shared command path. A transaction that changes nothing
    /// publishes no event.
    pub fn execute(&mut self, transaction: Transaction) -> Result<ChangeSet> {
        let base = transaction.base;
        let changes = self.history.commit(&mut self.database, transaction)?;
        if changes.revision != base {
            self.publish_changes(&changes);
        }
        Ok(changes)
    }

    /// Evaluate the input layers at `base` and append the result as shapes on the output layer.
    ///
    /// Adds unassigned rectangles by increasing bottom coordinate, then left coordinate, in one
    /// undoable transaction. Either input layer may also be the output layer. An empty result
    /// returns an empty change set at the current revision. A result of more than 2^20 rectangles is
    /// refused: crossing wires can make far more rectangles than there are wires.
    pub fn apply_layer_boolean(&mut self, edit: LayerBooleanEdit, base: Revision, origin: Origin) -> Result<ChangeSet> {
        self.apply_layer_boolean_within(MAX_BOOLEAN_SHAPES, edit, base, origin)
    }

    fn apply_layer_boolean_within(&mut self, limit: usize, edit: LayerBooleanEdit, base: Revision, origin: Origin) -> Result<ChangeSet> {
        const WHAT: &str = "engine::Session::apply_layer_boolean";
        self.check_base(WHAT, "the layer boolean", base)?;
        let result = boolean_layers(&self.database, edit.view, edit.left, edit.right, edit.operation)?;
        if result.is_empty() {
            return Ok(ChangeSet { revision: base, ..ChangeSet::default() });
        }
        let count = result.rectangles().len();
        if count > limit {
            return Err(Refusal::unsupported(WHAT, format!("the result has {count} rectangles, more than the limit of {limit} new shapes")));
        }
        let commands = result
            .rectangles()
            .iter()
            .map(|&rect| Command::AddShape { view: edit.view, layer: edit.output, geometry: Geometry::Rect(rect) })
            .collect();
        let label = format!("Layer boolean {:?} into layer {}", edit.operation, edit.output.0);
        self.execute(Transaction { label, origin, base, commands })
    }

    /// Refuse a request that was written against another revision of the design.
    fn check_base(&self, what: &'static str, request: &str, base: Revision) -> Result<()> {
        let current = self.database.revision()?;
        if base != current {
            let reason = format!("{request} was written against revision {}, and the design is at revision {}", base.0, current.0);
            return Err(Refusal::conflict(what, reason));
        }
        Ok(())
    }

    /// Validate a proposed transaction and report what it would change.
    pub fn preview(&self, transaction: &Transaction) -> Result<Preview> {
        self.history.preview(&self.database, transaction)
    }

    /// Undo the last transaction as a user action.
    pub fn undo(&mut self) -> Result<Option<ChangeSet>> {
        self.undo_as(Origin::Person)
    }

    /// Redo the last undone transaction as a user action.
    pub fn redo(&mut self) -> Result<Option<ChangeSet>> {
        self.redo_as(Origin::Person)
    }

    /// Undo the last transaction and record in the audit log who asked for it.
    pub fn undo_as(&mut self, origin: Origin) -> Result<Option<ChangeSet>> {
        let changes = self.history.undo(&mut self.database, origin)?;
        if let Some(changes) = &changes {
            self.publish_changes(changes);
        }
        Ok(changes)
    }

    /// Redo the last undone transaction and record in the audit log who asked for it.
    pub fn redo_as(&mut self, origin: Origin) -> Result<Option<ChangeSet>> {
        let changes = self.history.redo(&mut self.database, origin)?;
        if let Some(changes) = &changes {
            self.publish_changes(changes);
        }
        Ok(changes)
    }

    /// How many edits can be undone and made again, and how many were dropped to limit the memory of undo.
    pub fn undo_reach(&self) -> UndoReach {
        self.history.reach()
    }

    /// Every commit, undo and redo since opening the project, oldest first.
    pub fn audit_log(&self) -> Result<Vec<AuditEntry>> {
        self.history.audit_log()
    }

    /// Read-only access to the current design, including unsaved edits.
    pub fn database(&self) -> Result<&Database> {
        Ok(&self.database)
    }

    /// Build a reusable shape bounds snapshot for a layout view at the current revision,
    /// including unsaved edits.
    pub fn layout_spatial_index(&self, view: ViewId) -> Result<ViewSpatialIndex> {
        ViewSpatialIndex::build(&self.database, view)
    }

    /// Build a reusable viewport snapshot of the layout and its reachable placements at the
    /// current revision, including unsaved edits.
    pub fn layout_hierarchy_spatial_index(&self, view: ViewId) -> Result<HierarchySpatialIndex> {
        HierarchySpatialIndex::build(&self.database, view)
    }

    /// The loaded and verified technology. Lock metadata is available in [`Self::summary`].
    pub fn technology(&self) -> Result<&Technology> {
        self.technology.as_ref().ok_or_else(|| Refusal::unsupported("engine::Session::technology", self.why_no_technology()))
    }

    /// Why a session has no technology, and what to do about it.
    fn why_no_technology(&self) -> String {
        match self.project.technology() {
            Some(lock) => {
                let name = package_name(lock);
                format!("the technology of the project is not loaded: open the project with its installed PDK package, --pdk <folder> of {name}")
            }
            None => NO_PACKAGE.to_owned(),
        }
    }

    /// The layout view of an exact cell in the named library.
    pub fn find_layout(&self, library: &str, cell: &str) -> Result<ViewId> {
        const WHAT: &str = "engine::Session::find_layout";
        let library_id = self.library_named(WHAT, library)?.id;
        let id = self.database.find_cell(library_id, cell)?;
        self.database
            .find_view(id, ViewKind::Layout)?
            .ok_or_else(|| Refusal::invalid(WHAT, format!("cell {cell:?} in library {library:?} has no layout view")))
    }

    /// Check a layout view, including unsaved edits, against the rules of the verified technology.
    /// The report names the rules it could not check and the revision it describes.
    pub fn run_drc(&self, view: ViewId) -> Result<DrcReport> {
        drc::run(&self.database, view, self.technology()?, drc::Engine::Native)
    }

    /// Which rules of the verified technology [`Self::run_drc`] checks, what those leave out because the package allows
    /// it, and why it doesn't check the others. Every report has the same coverage. This needs no layout.
    pub fn drc_coverage(&self) -> Result<RuleCoverage> {
        Ok(drc::coverage(self.technology()?))
    }

    /// Summarise the current design and its recorded technology lock.
    pub fn summary(&self) -> Result<ProjectSummary> {
        Ok(ProjectSummary {
            name: self.project.manifest().name.clone(),
            revision: self.database.revision()?,
            technology: self.project.technology().cloned(),
            libraries: self.database.libraries().map(|library| library.name.clone()).collect(),
        })
    }

    /// Append layouts from a GDSII stream to the named project library in one undoable transaction.
    ///
    /// The result lists every kind of optional record in the stream that the design could not keep. Show
    /// it to the person who asked for the import: the audit log and the design do not record it. The
    /// library name and the dates that every stream carries are not kept, and are not in the list.
    pub fn import_gds<R: Read>(
        &mut self,
        library: &str,
        input: R,
        layer_map: &BTreeMap<GdsLayer, LayerId>,
        base: Revision,
        origin: Origin,
    ) -> Result<LayoutImport> {
        self.import_layouts("engine::Session::import_gds", "GDSII", library, base, origin, |incoming, library| {
            read_gds(input, incoming, library, layer_map)
        })
    }

    /// Append the layouts that `read` adds to a library of an empty database.
    fn import_layouts(
        &mut self,
        what: &'static str,
        format: &str,
        library: &str,
        base: Revision,
        origin: Origin,
        read: impl FnOnce(&mut Database, LibraryId) -> Result<ImportReport>,
    ) -> Result<LayoutImport> {
        let library_id = self.import_target(what, library, base)?;
        let (layouts, report) = decode_layouts(what, read)?;
        let changes = self.execute(Transaction {
            label: format!("Import {format} into {library:?}"),
            origin,
            base,
            commands: vec![Command::AppendLayouts { library: library_id, layouts }],
        })?;
        Ok(LayoutImport { changes, warnings: report.warnings, not_kept: report.unsupported })
    }

    /// Encode one layout cell and its reachable masters on the native 1 nm GDSII grid.
    /// The library and cell names select an exact cell in this session's design. `limits` selects the
    /// record sizes, names and layer numbers the stream may use.
    pub fn export_gds(
        &self,
        library: &str,
        cell: &str,
        gds_library: &str,
        layer_map: BTreeMap<LayerId, GdsLayer>,
        limits: GdsLimits,
    ) -> Result<Vec<u8>> {
        let library = self.library_named("engine::Session::export_gds", library)?;
        let cell = self.database.find_cell(library.id, cell)?;
        encode_gds(
            &self.database,
            &GdsOptions { library_name: gds_library.to_owned(), top_cells: vec![cell], db_units_per_user_unit: 1000, layer_map, limits },
        )
    }

    /// Publish a validated GDSII export to a new file without changing the native project.
    /// Returns the number of bytes published.
    pub fn export_gds_file(
        &self,
        library: &str,
        cell: &str,
        gds_library: &str,
        layer_map: BTreeMap<LayerId, GdsLayer>,
        limits: GdsLimits,
        destination: &Path,
    ) -> Result<usize> {
        let bytes = self.export_gds(library, cell, gds_library, layer_map, limits)?;
        storage::publish_export(&self.dir, destination, &bytes)?;
        Ok(bytes.len())
    }

    /// Save the current design. Refuses if another program has saved something else since this session opened the
    /// project or last saved it.
    ///
    /// A file error can come before or after the design is committed. Its message and [`Self::saved_revision`] tell
    /// which. In both cases the session can go on editing, undo and redo, and save again: the next save first
    /// finishes what this one left undone.
    pub fn save(&mut self) -> Result<Revision> {
        let earlier = self.saved.revision()?;
        let result = storage::save_checked(&self.dir, &self.project, &mut self.saved, &self.database);
        let revision = self.saved.revision()?;
        if result.is_ok() || (revision != earlier && self.saved.opens()) {
            self.publish(Event::Saved { revision });
        }
        result
    }

    /// The revision that the project folder holds, as far as this session knows: the one last loaded or saved. The
    /// design has unsaved changes when it is at another one.
    ///
    /// After a save that failed this is the new revision if the design is saved all the same. If the last save could
    /// not find that out, this is the earlier revision until the next save, which does. It is the earlier one too
    /// while another program's change keeps the save from being finished.
    pub fn saved_revision(&self) -> Result<Revision> {
        self.saved.revision()
    }

    /// Receive subsequent successful changes and saves in order.
    pub fn subscribe(&mut self) -> Result<Receiver<Event>> {
        let (sender, receiver) = mpsc::channel();
        self.subscribers.push(sender);
        Ok(receiver)
    }

    /// The library that an import adds to, before any input is read.
    fn import_target(&self, what: &'static str, library: &str, base: Revision) -> Result<LibraryId> {
        let current = self.database.revision()?;
        if base != current {
            let reason = format!("the import was written against revision {}, and the design is at revision {}", base.0, current.0);
            return Err(Refusal::conflict(what, reason));
        }
        let target = self.library_named(what, library)?;
        if target.read_only {
            return Err(Refusal::invalid(what, format!("library {library:?} is read-only")));
        }
        Ok(target.id)
    }

    fn library_named(&self, what: &'static str, name: &str) -> Result<&Library> {
        self.database.libraries().find(|candidate| candidate.name == name).ok_or_else(|| Refusal::invalid(what, format!("no library named {name:?}")))
    }

    fn publish_changes(&mut self, changes: &ChangeSet) {
        self.publish(Event::Changed(changes.clone()));
        if !changes.cells.is_empty() {
            self.publish(Event::ResultsStale { cells: changes.cells.clone() });
        }
    }

    fn publish(&mut self, event: Event) {
        self.subscribers.retain(|sender| sender.send(event.clone()).is_ok());
    }
}

/// The layouts of a file, ready to append, and what the import reported about them.
fn decode_layouts(
    what: &'static str,
    read: impl FnOnce(&mut Database, LibraryId) -> Result<ImportReport>,
) -> Result<(Vec<LayoutDefinition>, ImportReport)> {
    // Decode without copying the caller's project. History stages only the final append.
    let mut incoming = Database::new()?;
    let library = incoming.create_library("import")?;
    let report = read(&mut incoming, library)?;
    let indices: BTreeMap<_, _> = report.cells.iter().enumerate().map(|(index, &cell)| (cell, index)).collect();
    let layouts = report
        .cells
        .iter()
        .map(|&cell_id| {
            let cell = incoming.cell(cell_id)?;
            let view_id = incoming.find_view(cell_id, ViewKind::Layout)?.ok_or_else(|| Refusal::invalid(what, "the imported cell has no layout"))?;
            let view = incoming.view(view_id)?;
            let shapes = view.shapes.values().map(|shape| (shape.layer, shape.geometry.clone())).collect();
            let placements = view
                .instances
                .values()
                .map(|instance| {
                    let master =
                        *indices.get(&instance.master).ok_or_else(|| Refusal::invalid(what, "the imported placement references an unknown cell"))?;
                    Ok(LayoutPlacement { name: instance.name.clone(), master, transform: instance.transform, array: instance.array })
                })
                .collect::<Result<Vec<_>>>()?;
            Ok(LayoutDefinition { name: cell.name.clone(), shapes, placements })
        })
        .collect::<Result<Vec<_>>>()?;
    Ok((layouts, report))
}

/// The name and the version of a package, each in quotes, because both can have spaces. A lock is a file of the project,
/// so they can hold anything.
fn package_name(lock: &PdkLock) -> String {
    format!("{:?} version {:?}", lock.name, lock.version)
}

/// Text from a design, a package or a testbench, cut if it is long.
fn quoted(text: &str) -> String {
    match text.char_indices().nth(60) {
        Some((end, _)) => format!("{:?}...", &text[..end]),
        None => format!("{text:?}"),
    }
}

/// The most characters of a reason that a report has beside very many objects.
const REASON: usize = 1000;

/// Why something was refused. A reason can quote names of any length, and this one is kept for each of many objects.
fn short_reason(refusal: Refusal) -> String {
    let mut reason = schematics::reason(refusal);
    if let Some((end, _)) = reason.char_indices().nth(REASON) {
        reason.truncate(end);
        reason.push_str("...");
    }
    reason
}

fn absolute_dir(what: &'static str, dir: &Path) -> Result<PathBuf> {
    std::path::absolute(dir).map_err(|error| Refusal::io(what, format!("{}: {error}", dir.display())))
}
