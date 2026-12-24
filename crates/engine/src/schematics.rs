//! Drawing schematics and symbols, and checking and netlisting them (DESIGN_SPEC.md §4.1, ADR 0003).
//!
//! Each edit is tried on a copy of the design first, and `siliconcraft-schematic` compares the nets of the
//! two. The edit is then committed as one undoable transaction, or refused with nothing changed. The rules
//! are in that crate. The steps of each edit are in `draft`. This file commits them and names results.

use std::path::Path;

use siliconcraft_commands::{Created, Draft};
use siliconcraft_database::Provenance;
use siliconcraft_netlist::{self as netlist, Dialect, Netlist};
use siliconcraft_pdk::DeviceDef;
use siliconcraft_schematic as schematic;
use siliconcraft_storage as storage;

use crate::{
    Anchor, CellId, ChangeSet, Command, ErcHierarchy, ErcViolation, InstanceId, Nets, Origin, PortDirection, PortId, Refusal, Result, Revision,
    Session, ShapeId, Symbol, SymbolPin, Transform, ViewId, ViewKind,
};

mod draft;

pub use draft::SchematicDraft;

/// What to do when a pin of a placed or moved part touches a wire, a pin or a label.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PinTouch {
    /// Refuse the edit and name both. A pin that moves along its own net is accepted.
    Refuse,
    /// Connect them.
    Connect,
}

impl PinTouch {
    fn asked(self, instance: InstanceId) -> schematic::Asked<'static> {
        match self {
            Self::Refuse => schematic::Asked::Nothing,
            Self::Connect => schematic::Asked::Pins(instance),
        }
    }
}

/// How to place a part in a schematic.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Placement {
    pub name: String,
    pub transform: Transform,
    pub touch: PinTouch,
}

/// Something that can be removed from a schematic.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum SchematicObject {
    Instance(InstanceId),
    Port(PortId),
    /// A wire, a junction dot, a label or a graphic, and any shape that has no meaning in a schematic.
    Shape(ShapeId),
}

/// The electrical rule check of a schematic hierarchy.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SchematicErc {
    pub found: ErcHierarchy,
    pub provenance: Provenance,
}

/// A netlist of a schematic hierarchy, with the check of the same revision.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SchematicNetlist {
    /// The title names the cell, the revision and the PDK lock. It starts with an asterisk, so that it is a
    /// comment in a file that includes the text.
    pub netlist: Netlist,
    /// The netlist for ngspice, to be included in another file. It has no models and no sources, and no `.end`,
    /// which would cut off what comes after it there.
    pub text: String,
    pub erc: SchematicErc,
    pub provenance: Provenance,
}

/// The one object of a kind that a command created.
fn created<T>(objects: Vec<Created>, pick: impl Fn(Created) -> Option<T>) -> Result<T> {
    objects.into_iter().find_map(pick).ok_or_else(|| Refusal::invalid("engine::schematics::created", "a command did not create what it is for"))
}

/// Editing schematics and symbols.
///
/// Every method takes the revision that the edit was written against and refuses any other. It then changes
/// the design in one undoable transaction, or refuses and changes nothing. An edit to what is there already
/// gives an empty change set at that revision. A view that [`siliconcraft_schematic::nets()`] cannot read is
/// refused with the reason, except by [`Session::remove_from_schematic`], which can repair it.
///
/// [`siliconcraft_schematic::check_edit`] says which connections and which faults are refused.
/// [`Session::execute`] knows none of these rules.
impl Session {
    /// An empty schematic for a cell, which is made if the library does not have it.
    ///
    /// The name must be one that a netlist can have, and not that of a device of the locked PDK or of a
    /// subcircuit that one of them uses, in any case. A cell cannot be renamed, so this is checked now, and a
    /// project with a PDK lock must be open with its package. A cell that has a schematic is refused.
    pub fn create_schematic(&mut self, library: &str, cell: &str, base: Revision, origin: Origin) -> Result<ChangeSet> {
        const WHAT: &str = "engine::Session::create_schematic";
        self.check_base(WHAT, "the new schematic", base)?;
        let Some(devices) = self.known_devices() else {
            let lock = self.technology_lock.as_ref().map(|lock| lock.name.as_str()).unwrap_or_default();
            let reason = format!("the name {cell:?} cannot be checked against the devices of PDK {lock:?}; open the project with its installed PDK");
            return Err(Refusal::unsupported(WHAT, reason));
        };
        schematic::check_cell_name(cell, devices)?;
        let library_id = self.library_named(WHAT, library)?.id;
        let mut draft = Draft::new(&self.database)?;
        let id = match self.database.find_cell(library_id, cell) {
            Ok(id) if self.database.find_view(id, ViewKind::Schematic)?.is_some() => {
                return Err(Refusal::invalid(WHAT, format!("cell {cell:?} in library {library:?} already has a schematic")));
            }
            Ok(id) => id,
            Err(_) => {
                let made = draft.run(Command::CreateCell { library: library_id, name: cell.to_owned() })?;
                created(made, |object| if let Created::Cell(id) = object { Some(id) } else { None })?
            }
        };
        draft.run(Command::AddView { cell: id, kind: ViewKind::Schematic })?;
        self.execute(draft.into_transaction(format!("Create schematic {cell:?}"), origin)?)
    }

    /// Place a device of the verified package.
    ///
    /// The cell of the device is in the library that has the name of the package. The first use of a device
    /// makes the cell with the symbol of [`siliconcraft_schematic::device_symbol`], and the library if need
    /// be, in the same transaction. A cell that is there already must have exactly the terminals of the
    /// device and no schematic. It is never changed, so its symbol can be redrawn.
    ///
    /// Parameters must have the exact names the package declares, and plain numbers that SPICE and SI read
    /// alike. One that is required may be missing here. The netlist refuses the instance until it is set.
    ///
    /// The name must be one that a netlist can tell from those that are there: a transistor `1` is `M1` in it.
    pub fn add_device(
        &mut self,
        view: ViewId,
        device: &str,
        parameters: &[(String, String)],
        placement: Placement,
        base: Revision,
        origin: Origin,
    ) -> Result<ChangeSet> {
        self.edit_schematic("engine::Session::add_device", "the new device", view, base, origin, |draft| {
            draft.add_device(device, parameters, &placement).map(drop)
        })
    }

    /// Place a cell, which needs a symbol. It may be the cell of a device, if it has exactly its terminals and no
    /// schematic. It may also be a cell that has no schematic yet, and the netlist is refused until it has one.
    ///
    /// Its name and that of the instance must be ones that a netlist can have beside those that are there, as
    /// [`siliconcraft_schematic::check_placed`] says. If the project has a PDK lock and is open without its
    /// package, the netlist line of a device is unknown. Its name and its terminals are then not compared.
    pub fn add_instance(&mut self, view: ViewId, master: CellId, placement: Placement, base: Revision, origin: Origin) -> Result<ChangeSet> {
        self.edit_schematic("engine::Session::add_instance", "the new instance", view, base, origin, |draft| {
            draft.add_instance(master, &placement).map(drop)
        })
    }

    /// Move an instance to a new place and orientation. Wires and labels stay where they are, so pins can come
    /// off their nets. Junction dots that then join nothing are removed in the same transaction. A label
    /// that would name nothing refuses the move.
    pub fn move_schematic_instance(
        &mut self,
        view: ViewId,
        instance: InstanceId,
        transform: Transform,
        touch: PinTouch,
        base: Revision,
        origin: Origin,
    ) -> Result<ChangeSet> {
        self.edit_schematic("engine::Session::move_schematic_instance", "the move", view, base, origin, |draft| {
            draft.move_schematic_instance(instance, transform, touch)
        })
    }

    /// Set parameters of a placed device of the verified package: all of the values or none.
    /// [`Session::add_device`] says which names and values are accepted.
    pub fn set_device_parameters(
        &mut self,
        view: ViewId,
        instance: InstanceId,
        values: &[(String, String)],
        base: Revision,
        origin: Origin,
    ) -> Result<ChangeSet> {
        self.edit_schematic("engine::Session::set_device_parameters", "the parameters", view, base, origin, |draft| {
            draft.set_device_parameters(instance, values)
        })
    }

    /// Draw a wire between two places, with one bend if they are not on one line. The bend goes where it
    /// connects nothing else. If neither of the two does, the refusal says what is in the way of each: draw
    /// two wires through a free point instead.
    ///
    /// Afterwards the nets at the two ends are one, and no other net has changed. Dots are added in the same
    /// transaction wherever the drawing needs them to show what the wire joins.
    pub fn draw_wire(&mut self, view: ViewId, from: &Anchor, to: &Anchor, base: Revision, origin: Origin) -> Result<ChangeSet> {
        self.edit_schematic("engine::Session::draw_wire", "the wire", view, base, origin, |draft| draft.draw_wire(from, to))
    }

    /// Name the net at a place. If another net has the name already, the two become one.
    pub fn add_net_label(&mut self, view: ViewId, name: &str, at: &Anchor, base: Revision, origin: Origin) -> Result<ChangeSet> {
        self.edit_schematic("engine::Session::add_net_label", "the label", view, base, origin, |draft| draft.add_net_label(name, at))
    }

    /// Put a dot where wires cross, or where a pin is on a wire, and connect everything there.
    pub fn add_junction(&mut self, view: ViewId, at: &Anchor, base: Revision, origin: Origin) -> Result<ChangeSet> {
        self.edit_schematic("engine::Session::add_junction", "the junction", view, base, origin, |draft| draft.add_junction(at))
    }

    /// Give the cell a port on the net at a place: its net record, the port and a label, in one transaction.
    /// A net record with the name is used again, and no label is added if the net has one with the name.
    ///
    /// Ports are in the order they were made, and so are the nodes of the subcircuit in a netlist. A port that
    /// is removed and added again is the last one.
    pub fn add_port(&mut self, view: ViewId, name: &str, direction: PortDirection, at: &Anchor, base: Revision, origin: Origin) -> Result<ChangeSet> {
        self.edit_schematic("engine::Session::add_port", "the port", view, base, origin, |draft| draft.add_port(name, direction, at))
    }

    /// Remove instances, ports and shapes from a schematic: all of them or none. A net may fall apart.
    ///
    /// Junction dots that then join nothing are removed too. A label that would name nothing refuses the
    /// removal, unless it is among the objects. A port leaves its net record and its labels.
    ///
    /// A view that cannot be read is not checked, so that whatever makes it unreadable can be removed.
    pub fn remove_from_schematic(&mut self, view: ViewId, objects: &[SchematicObject], base: Revision, origin: Origin) -> Result<ChangeSet> {
        self.edit_schematic("engine::Session::remove_from_schematic", "the removal", view, base, origin, |draft| draft.remove_from_schematic(objects))
    }

    /// Make the symbol of a cell from the ports of its schematic, as
    /// [`siliconcraft_schematic::generate_symbol`] does.
    ///
    /// If the cell has that symbol already, nothing changes. Any other symbol is replaced only with `replace`.
    /// Then every schematic that places the cell must keep exactly its connections: pins that stay may not
    /// come off what they touch, and a new pin may touch nothing. The refusal names the schematic and an
    /// instance in it. A first symbol is not checked in this way, because without one a schematic that places
    /// the cell has no nets to keep.
    pub fn generate_symbol(&mut self, cell: CellId, replace: bool, base: Revision, origin: Origin) -> Result<ChangeSet> {
        self.check_base("engine::Session::generate_symbol", "the symbol", base)?;
        let mut draft = Draft::new(&self.database)?;
        draft::make_symbol(&self.database, &mut draft, cell, replace)?;
        self.execute(draft.into_transaction(draft::symbol_label(&self.database.cell(cell)?.name), origin)?)
    }

    /// Several edits of one schematic as one undoable step. The draft is tried on a copy of the design, so the
    /// session changes only when [`Session::execute`] gets its transaction.
    pub fn draft_schematic(&self, view: ViewId, base: Revision) -> Result<SchematicDraft<'_>> {
        const WHAT: &str = "engine::Session::draft_schematic";
        self.check_base(WHAT, "the draft", base)?;
        self.check_schematic(WHAT, view)?;
        SchematicDraft::new(self, view)
    }

    /// The schematic view of an exact cell in the named library.
    pub fn find_schematic(&self, library: &str, cell: &str) -> Result<ViewId> {
        const WHAT: &str = "engine::Session::find_schematic";
        let library_id = self.library_named(WHAT, library)?.id;
        let id = self.database.find_cell(library_id, cell)?;
        self.database
            .find_view(id, ViewKind::Schematic)?
            .ok_or_else(|| Refusal::invalid(WHAT, format!("cell {cell:?} in library {library:?} has no schematic")))
    }

    /// The nets of a schematic view, including unsaved edits, as [`siliconcraft_schematic::nets()`] traces
    /// them.
    pub fn schematic_nets(&self, view: ViewId) -> Result<Nets> {
        schematic::nets(&self.database, view)
    }

    /// What stops the netlist of a schematic in the drawing itself: the violations of the electrical rules that
    /// leave a net or an instance without a certain name. It needs no package.
    ///
    /// None does not promise a netlist. [`Session::schematic_netlist`] also looks at the parameters, at the
    /// symbols and at the cells below.
    pub fn netlist_faults(&self, view: ViewId) -> Result<Vec<ErcViolation>> {
        let mut found = schematic::erc(&self.database, view)?.violations;
        found.retain(|violation| violation.rule.stops_netlist());
        Ok(found)
    }

    /// The symbol of a cell, including unsaved edits.
    pub fn symbol(&self, cell: CellId) -> Result<Symbol> {
        schematic::symbol(&self.database, cell)
    }

    /// The pins of the part that [`Session::add_device`] places for a device of the verified package, before it is
    /// turned and moved. They are those of its cell, or those that the first use would give it.
    pub fn device_pins(&self, device: &str) -> Result<Vec<SymbolPin>> {
        let technology = self.technology()?;
        let declared = technology.device(device)?;
        let library = self.database.libraries().find(|library| library.name == technology.lock.name);
        let symbol = match library.and_then(|library| self.database.find_cell(library.id, device).ok()) {
            Some(cell) => {
                schematic::check_device_cell(&self.database, cell, declared)?;
                schematic::symbol(&self.database, cell)?
            }
            // The ID is not in the pins.
            None => schematic::device_symbol(CellId(0), declared)?,
        };
        Ok(symbol.pins)
    }

    /// Check the electrical rules in a schematic and every schematic under it, including unsaved edits. A
    /// placed cell without a schematic must be a device of the verified package.
    ///
    /// The provenance names the revision and the PDK lock. [`siliconcraft_schematic::erc()`] lists what is
    /// not checked.
    pub fn run_erc(&self, view: ViewId) -> Result<SchematicErc> {
        let devices = schematic::device_table(&self.technology()?.devices);
        let found = schematic::erc_hierarchy(&self.database, view, &devices)?;
        Ok(SchematicErc { found, provenance: self.schematic_provenance()? })
    }

    /// The netlist of a schematic and every schematic under it for ngspice, including unsaved edits, with
    /// the devices of the verified package. [`siliconcraft_schematic::to_netlist`] says what is refused.
    ///
    /// The electrical rules are checked too. A violation does not stop the netlist, so look at the status.
    pub fn schematic_netlist(&self, view: ViewId) -> Result<SchematicNetlist> {
        const WHAT: &str = "engine::Session::schematic_netlist";
        self.check_schematic(WHAT, view)?;
        let devices = schematic::device_table(&self.technology()?.devices);
        let cell = self.database.view(view)?.cell;
        let provenance = self.schematic_provenance()?;
        let mut netlist = schematic::to_netlist(&self.database, cell, &devices)?;
        let lock = &provenance.pdk;
        // Only the first line of the main file is a title in SPICE. In an included file it is a card.
        netlist.title = format!(
            "* {}, revision {}, PDK {} {} (SHA-256 {})",
            self.database.cell(cell)?.name,
            provenance.revision.0,
            lock.name,
            lock.version,
            lock.sha256
        );
        let mut text = netlist::write(&netlist, Dialect::Ngspice)?;
        // It is the last line of the main file, and there it would end that one.
        text.truncate(text.strip_suffix(".end\n").unwrap_or(&text).len());
        let found = schematic::erc_hierarchy(&self.database, view, &devices)?;
        let erc = SchematicErc { found, provenance: provenance.clone() };
        Ok(SchematicNetlist { netlist, text, erc, provenance })
    }

    /// Write [`Session::schematic_netlist`] to a new file. An existing file is refused and left as it is.
    pub fn export_netlist_file(&self, view: ViewId, destination: &Path) -> Result<SchematicNetlist> {
        let result = self.schematic_netlist(view)?;
        storage::publish_export(&self.dir, destination, result.text.as_bytes())?;
        Ok(result)
    }

    /// The devices of the verified package, none for a project without a PDK, or nothing if the package of the
    /// project is not open.
    fn known_devices(&self) -> Option<&[DeviceDef]> {
        match (&self.technology, &self.technology_lock) {
            (Some(technology), _) => Some(&technology.devices),
            (None, None) => Some(&[]),
            (None, Some(_)) => None,
        }
    }

    fn schematic_provenance(&self) -> Result<Provenance> {
        Ok(Provenance {
            revision: self.database.revision()?,
            pdk: self.technology()?.lock.clone(),
            tool: "siliconcraft-schematic".to_owned(),
            tool_version: env!("CARGO_PKG_VERSION").to_owned(),
        })
    }

    /// One edit of a schematic as one undoable step.
    fn edit_schematic(
        &mut self,
        what: &'static str,
        request: &str,
        view: ViewId,
        base: Revision,
        origin: Origin,
        edit: impl FnOnce(&mut SchematicDraft<'_>) -> Result<()>,
    ) -> Result<ChangeSet> {
        self.check_base(what, request, base)?;
        self.check_schematic(what, view)?;
        let mut draft = SchematicDraft::new(self, view)?;
        edit(&mut draft)?;
        let transaction = draft.into_transaction(None, origin)?;
        self.execute(transaction)
    }

    fn check_schematic(&self, what: &'static str, view: ViewId) -> Result<()> {
        let kind = self.database.view(view)?.kind;
        if kind == ViewKind::Schematic { Ok(()) } else { Err(Refusal::invalid(what, format!("{view:?} is a {kind:?} view, expected a schematic"))) }
    }
}
