//! Drawing schematics and symbols, and checking and netlisting them (DESIGN_SPEC.md §4.1, ADR 0003).
//!
//! Each edit is tried on a copy of the design first, and `siliconcraft-schematic` compares the nets of the
//! two. The edit is then committed as one undoable transaction, or refused with nothing changed. The rules
//! are in that crate. This file orders the steps, finds the cells of the PDK devices and names results.

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use siliconcraft_commands::{Created, Draft};
use siliconcraft_database::{LibraryId, NetId, Provenance};
use siliconcraft_netlist::{self as netlist, Dialect, Netlist};
use siliconcraft_pdk::DeviceDef;
use siliconcraft_schematic as schematic;
use siliconcraft_storage as storage;

use crate::{
    Anchor, CellId, ChangeSet, Command, Device, ErcHierarchy, InstanceId, Item, Nets, Origin, Point, PortDirection, PortId, Refusal, Result,
    Revision, Session, ShapeId, Symbol, Transform, ViewId, ViewKind,
};

/// The most devices that the refusal of an unknown one lists.
const DEVICES_LISTED: usize = 20;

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

/// Makes ports in this order, each on the net record with its name. A record that is missing is made too. No
/// command removes one, so there can be records from earlier ports.
fn create_ports<'a>(draft: &mut Draft, view: ViewId, ports: impl IntoIterator<Item = (&'a str, PortDirection)>) -> Result<()> {
    let records: BTreeMap<String, NetId> = draft.design().view(view)?.nets.values().map(|net| (net.name.clone(), net.id)).collect();
    for (name, direction) in ports {
        let net = match records.get(name) {
            Some(&net) => net,
            None => {
                let made = draft.run(Command::CreateNet { view, name: name.to_owned() })?;
                created(made, |object| if let Created::Net(id) = object { Some(id) } else { None })?
            }
        };
        draft.run(Command::CreatePort { view, name: name.to_owned(), net, direction })?;
    }
    Ok(())
}

/// Fills an empty symbol view. The ports are made in the order of the pins, because that order is kept.
fn store_symbol(draft: &mut Draft, view: ViewId, symbol: &Symbol) -> Result<()> {
    for (layer, geometry) in symbol.shapes()? {
        draft.run(Command::AddShape { view, layer, geometry })?;
    }
    create_ports(draft, view, symbol.pins.iter().map(|pin| (pin.name.as_str(), pin.direction)))
}

fn add_item(draft: &mut Draft, view: ViewId, item: &Item) -> Result<()> {
    let (layer, geometry) = item.to_shape()?;
    draft.run(Command::AddShape { view, layer, geometry }).map(drop)
}

/// The library that holds the cells of a package's devices, and what is in it for one device.
fn device_cell(draft: &mut Draft, library: &str, device: &DeviceDef) -> Result<CellId> {
    const WHAT: &str = "engine::Session::add_device";
    let about = |refusal: Refusal| match refusal {
        Refusal::Invalid { reason, .. } => Refusal::invalid(WHAT, format!("library {library:?} holds the devices of the PDK: {reason}")),
        Refusal::Unsupported { reason, .. } => Refusal::unsupported(WHAT, format!("library {library:?} holds the devices of the PDK: {reason}")),
        other => other,
    };
    let found = draft.design().libraries().find(|found| found.name == library).map(|found| found.id);
    let library_id: LibraryId = match found {
        Some(id) => id,
        None => {
            let made = draft.run(Command::CreateLibrary { name: library.to_owned() })?;
            created(made, |object| if let Created::Library(id) = object { Some(id) } else { None })?
        }
    };
    if let Ok(cell) = draft.design().find_cell(library_id, &device.name) {
        schematic::check_device_cell(draft.design(), cell, device).map_err(about)?;
        return Ok(cell);
    }
    let made = draft.run(Command::CreateCell { library: library_id, name: device.name.clone() }).map_err(about)?;
    let cell = created(made, |object| if let Created::Cell(id) = object { Some(id) } else { None })?;
    let made = draft.run(Command::AddView { cell, kind: ViewKind::Symbol })?;
    let view = created(made, |object| if let Created::View(id) = object { Some(id) } else { None })?;
    store_symbol(draft, view, &schematic::device_symbol(cell, device)?)?;
    Ok(cell)
}

/// Each value must be one that a netlist takes, and each name may occur once.
fn check_parameters(what: &'static str, device: &Device, values: &[(String, String)]) -> Result<()> {
    let mut seen = BTreeSet::new();
    for (name, value) in values {
        if !seen.insert(name) {
            return Err(Refusal::invalid(what, format!("parameter {name:?} is given twice")));
        }
        device.check_parameter(name, value)?;
    }
    Ok(())
}

/// The reason of a refusal without its origin.
fn reason(refusal: Refusal) -> String {
    match refusal {
        Refusal::Invalid { reason, .. } | Refusal::Unsupported { reason, .. } => reason,
        other => other.to_string(),
    }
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
        const WHAT: &str = "engine::Session::add_device";
        self.check_base(WHAT, "the new device", base)?;
        self.check_schematic(WHAT, view)?;
        let technology = self.technology()?;
        let Some(declared) = technology.devices.iter().find(|declared| declared.name == device) else {
            let names: Vec<&str> = technology.devices.iter().take(DEVICES_LISTED).map(|device| device.name.as_str()).collect();
            let more = technology.devices.len() - names.len();
            let more = if more > 0 { format!(" and {more} more") } else { String::new() };
            return Err(Refusal::invalid(WHAT, format!("PDK {:?} has no device {device:?}, only {names:?}{more}", technology.lock.name)));
        };
        schematic::check_instance_name(&placement.name)?;
        check_parameters(WHAT, &Device::from_pdk(declared), parameters)?;

        let mut draft = Draft::new(&self.database)?;
        let master = device_cell(&mut draft, &technology.lock.name, declared)?;
        let label = format!("Place device {:?} of {device:?}", placement.name);
        let instance = place(&mut draft, view, master, &placement)?;
        for (name, value) in parameters {
            draft.run(Command::SetParameter { view, instance, name: name.clone(), value: value.clone() })?;
        }
        schematic::check_edit(&self.database, draft.design(), view, placement.touch.asked(instance))?;
        schematic::check_placed(&self.database, draft.design(), view, instance, Some(&technology.devices))?;
        self.execute(draft.into_transaction(label, origin)?)
    }

    /// Place a cell, which needs a symbol. It may be the cell of a device, if it has exactly its terminals and no
    /// schematic. It may also be a cell that has no schematic yet, and the netlist is refused until it has one.
    ///
    /// Its name and that of the instance must be ones that a netlist can have beside those that are there, as
    /// [`siliconcraft_schematic::check_placed`] says. If the project has a PDK lock and is open without its
    /// package, the netlist line of a device is unknown. Its name and its terminals are then not compared.
    pub fn add_instance(&mut self, view: ViewId, master: CellId, placement: Placement, base: Revision, origin: Origin) -> Result<ChangeSet> {
        const WHAT: &str = "engine::Session::add_instance";
        self.check_base(WHAT, "the new instance", base)?;
        self.check_schematic(WHAT, view)?;
        schematic::check_instance_name(&placement.name)?;
        let cell = &self.database.cell(master)?.name;
        let label = format!("Place instance {:?} of {cell:?}", placement.name);
        let mut draft = Draft::new(&self.database)?;
        let instance = place(&mut draft, view, master, &placement)?;
        schematic::check_edit(&self.database, draft.design(), view, placement.touch.asked(instance))?;
        schematic::check_placed(&self.database, draft.design(), view, instance, self.known_devices())?;
        self.execute(draft.into_transaction(label, origin)?)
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
        const WHAT: &str = "engine::Session::move_schematic_instance";
        self.check_base(WHAT, "the move", base)?;
        self.check_schematic(WHAT, view)?;
        let label = format!("Move instance {:?}", self.instance_in(WHAT, view, instance)?.name);
        let mut draft = Draft::new(&self.database)?;
        draft.run(Command::MoveInstance { view, instance, transform })?;
        self.drop_loose_dots(WHAT, &mut draft, view)?;
        schematic::check_edit(&self.database, draft.design(), view, touch.asked(instance))?;
        self.execute(draft.into_transaction(label, origin)?)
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
        const WHAT: &str = "engine::Session::set_device_parameters";
        self.check_base(WHAT, "the parameters", base)?;
        self.check_schematic(WHAT, view)?;
        let placed = self.instance_in(WHAT, view, instance)?;
        let technology = self.technology()?;
        let cell = &self.database.cell(placed.master)?.name;
        let refuse = |reason: &str| Refusal::invalid(WHAT, format!("instance {:?} places cell {cell:?}, {reason}", placed.name));
        if self.database.find_view(placed.master, ViewKind::Schematic)?.is_some() {
            return Err(refuse("which has a schematic, and such cells have no parameters"));
        }
        let declared = technology.devices.iter().find(|device| device.name == *cell);
        let declared = declared.ok_or_else(|| refuse(&format!("which is not a device of PDK {:?}", technology.lock.name)))?;
        check_parameters(WHAT, &Device::from_pdk(declared), values)?;
        schematic::nets(&self.database, view)?;

        let label = format!("Set {} parameter(s) of {:?}", values.len(), placed.name);
        let mut draft = Draft::new(&self.database)?;
        for (name, value) in values {
            draft.run(Command::SetParameter { view, instance, name: name.clone(), value: value.clone() })?;
        }
        self.execute(draft.into_transaction(label, origin)?)
    }

    /// Draw a wire between two places, with one bend if they are not on one line. The bend goes where it
    /// connects nothing else. If neither of the two does, the refusal says what is in the way of each: draw
    /// two wires through a free point instead.
    ///
    /// Afterwards the nets at the two ends are one, and no other net has changed. Dots are added in the same
    /// transaction wherever the drawing needs them to show what the wire joins.
    pub fn draw_wire(&mut self, view: ViewId, from: &Anchor, to: &Anchor, base: Revision, origin: Origin) -> Result<ChangeSet> {
        const WHAT: &str = "engine::Session::draw_wire";
        self.check_base(WHAT, "the wire", base)?;
        self.check_schematic(WHAT, view)?;
        let (from, to) = (from.resolve(&self.database, view)?, to.resolve(&self.database, view)?);
        let routes = schematic::wire_routes(&self.database, view, from, to)?;
        let mut refusals = Vec::with_capacity(routes.len());
        for route in routes {
            let mut draft = Draft::new(&self.database)?;
            for &wire in &route {
                add_item(&mut draft, view, &Item::Wire(wire))?;
            }
            for at in schematic::missing_dots(draft.design(), view, &route)? {
                add_item(&mut draft, view, &Item::Junction(at))?;
            }
            match schematic::check_edit(&self.database, draft.design(), view, schematic::Asked::Wire { from, to }) {
                Ok(()) => {
                    let label = format!("Draw a wire from {} to {}", place_text(from), place_text(to));
                    return self.execute(draft.into_transaction(label, origin)?);
                }
                Err(refusal) => refusals.push((route.first().map(|wire| wire.to), refusal)),
            }
        }
        let reasons: Vec<String> = match <[_; 1]>::try_from(refusals) {
            Ok([(_, refusal)]) => return Err(refusal),
            Err(refusals) => refusals
                .into_iter()
                .map(|(bend, refusal)| format!("with the bend at {}, {}", bend.map(place_text).unwrap_or_default(), reason(refusal)))
                .collect(),
        };
        let ends = format!("no wire with one bend joins only {} and {}", place_text(from), place_text(to));
        Err(Refusal::invalid(WHAT, format!("{ends}; {}; draw two wires through a free point", reasons.join("; "))))
    }

    /// Name the net at a place. If another net has the name already, the two become one.
    pub fn add_net_label(&mut self, view: ViewId, name: &str, at: &Anchor, base: Revision, origin: Origin) -> Result<ChangeSet> {
        const WHAT: &str = "engine::Session::add_net_label";
        self.check_base(WHAT, "the label", base)?;
        self.check_schematic(WHAT, view)?;
        let at = at.resolve(&self.database, view)?;
        let mut draft = Draft::new(&self.database)?;
        add_item(&mut draft, view, &Item::Label { at, name: name.to_owned() })?;
        schematic::check_edit(&self.database, draft.design(), view, schematic::Asked::Label { at, name })?;
        self.execute(draft.into_transaction(format!("Label a net {name:?}"), origin)?)
    }

    /// Put a dot where wires cross, or where a pin is on a wire, and connect everything there.
    pub fn add_junction(&mut self, view: ViewId, at: &Anchor, base: Revision, origin: Origin) -> Result<ChangeSet> {
        const WHAT: &str = "engine::Session::add_junction";
        self.check_base(WHAT, "the junction", base)?;
        self.check_schematic(WHAT, view)?;
        let at = at.resolve(&self.database, view)?;
        let mut draft = Draft::new(&self.database)?;
        add_item(&mut draft, view, &Item::Junction(at))?;
        schematic::check_edit(&self.database, draft.design(), view, schematic::Asked::Junction(at))?;
        self.execute(draft.into_transaction(format!("Add a junction at {}", place_text(at)), origin)?)
    }

    /// Give the cell a port on the net at a place: its net record, the port and a label, in one transaction.
    /// A net record with the name is used again, and no label is added if the net has one with the name.
    ///
    /// Ports are in the order they were made, and so are the nodes of the subcircuit in a netlist. A port that
    /// is removed and added again is the last one.
    pub fn add_port(&mut self, view: ViewId, name: &str, direction: PortDirection, at: &Anchor, base: Revision, origin: Origin) -> Result<ChangeSet> {
        const WHAT: &str = "engine::Session::add_port";
        self.check_base(WHAT, "the port", base)?;
        self.check_schematic(WHAT, view)?;
        let at = at.resolve(&self.database, view)?;
        // Checks the name before a net record takes it.
        let label = Item::Label { at, name: name.to_owned() };
        label.to_shape()?;
        let mut draft = Draft::new(&self.database)?;
        create_ports(&mut draft, view, [(name, direction)])?;
        if schematic::needs_label(&self.database, view, at, name)? {
            add_item(&mut draft, view, &label)?;
        }
        schematic::check_edit(&self.database, draft.design(), view, schematic::Asked::Label { at, name })?;
        self.execute(draft.into_transaction(format!("Add port {name:?}"), origin)?)
    }

    /// Remove instances, ports and shapes from a schematic: all of them or none. A net may fall apart.
    ///
    /// Junction dots that then join nothing are removed too. A label that would name nothing refuses the
    /// removal, unless it is among the objects. A port leaves its net record and its labels.
    ///
    /// A view that cannot be read is not checked, so that whatever makes it unreadable can be removed.
    pub fn remove_from_schematic(&mut self, view: ViewId, objects: &[SchematicObject], base: Revision, origin: Origin) -> Result<ChangeSet> {
        const WHAT: &str = "engine::Session::remove_from_schematic";
        self.check_base(WHAT, "the removal", base)?;
        self.check_schematic(WHAT, view)?;
        if objects.is_empty() {
            return Err(Refusal::invalid(WHAT, "nothing is named to be removed"));
        }
        let mut seen = BTreeSet::new();
        let mut draft = Draft::new(&self.database)?;
        for &object in objects {
            if !seen.insert(object) {
                return Err(Refusal::invalid(WHAT, format!("{object:?} is named twice")));
            }
            draft.run(match object {
                SchematicObject::Instance(instance) => Command::RemoveInstance { view, instance },
                SchematicObject::Port(port) => Command::RemovePort { view, port },
                SchematicObject::Shape(shape) => Command::RemoveShape { view, shape },
            })?;
        }
        if schematic::nets(&self.database, view).is_ok() {
            self.drop_loose_dots(WHAT, &mut draft, view)?;
        }
        self.execute(draft.into_transaction(format!("Remove {} object(s) from a schematic", objects.len()), origin)?)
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
        const WHAT: &str = "engine::Session::generate_symbol";
        self.check_base(WHAT, "the symbol", base)?;
        let symbol = schematic::generate_symbol(&self.database, cell)?;
        let name = &self.database.cell(cell)?.name;
        let mut draft = Draft::new(&self.database)?;
        let stored = self.database.find_view(cell, ViewKind::Symbol)?;
        let view = match stored {
            Some(_) if schematic::symbol(&self.database, cell).is_ok_and(|stored| stored == symbol) => {
                return Ok(ChangeSet { revision: base, ..ChangeSet::default() });
            }
            Some(_) if !replace => {
                return Err(Refusal::invalid(WHAT, format!("cell {name:?} has another symbol, which is only replaced on request")));
            }
            Some(view) => {
                let old = self.database.view(view)?;
                let instances = old.instances.keys().map(|&instance| Command::RemoveInstance { view, instance });
                let ports = old.ports.keys().map(|&port| Command::RemovePort { view, port });
                let shapes = old.shapes.keys().map(|&shape| Command::RemoveShape { view, shape });
                instances.chain(ports).chain(shapes).try_for_each(|command| draft.run(command).map(drop))?;
                view
            }
            None => {
                let made = draft.run(Command::AddView { cell, kind: ViewKind::Symbol })?;
                created(made, |object| if let Created::View(id) = object { Some(id) } else { None })?
            }
        };
        store_symbol(&mut draft, view, &symbol)?;
        // An old view can hold net records that make any symbol in it unreadable.
        schematic::symbol(draft.design(), cell)?;
        if stored.is_some() {
            schematic::check_symbol_edit(&self.database, draft.design(), cell)?;
        }
        let label = format!("Make the symbol of {name:?}");
        self.execute(draft.into_transaction(label, origin)?)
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

    /// The symbol of a cell, including unsaved edits.
    pub fn symbol(&self, cell: CellId) -> Result<Symbol> {
        schematic::symbol(&self.database, cell)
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

    fn check_schematic(&self, what: &'static str, view: ViewId) -> Result<()> {
        let kind = self.database.view(view)?.kind;
        if kind == ViewKind::Schematic { Ok(()) } else { Err(Refusal::invalid(what, format!("{view:?} is a {kind:?} view, expected a schematic"))) }
    }

    fn instance_in(&self, what: &'static str, view: ViewId, instance: InstanceId) -> Result<&crate::Instance> {
        self.database.view(view)?.instances.get(&instance).ok_or_else(|| Refusal::invalid(what, format!("{view:?} has no {instance:?}")))
    }

    /// Remove the dots that the commands so far left without effect. A label they left on nothing is refused.
    fn drop_loose_dots(&self, what: &'static str, draft: &mut Draft, view: ViewId) -> Result<()> {
        let loosened = schematic::loosened(&self.database, draft.design(), view)?;
        if let Some(&label) = loosened.labels.first() {
            let name = match self.database.view(view)?.shapes.get(&label).map(|shape| &shape.geometry) {
                Some(crate::Geometry::Label { at, text }) => format!(" {text:?} at {}", place_text(*at)),
                _ => String::new(),
            };
            let count = loosened.labels.len();
            let more = if count > 1 { format!(", and {} more labels too", count - 1) } else { String::new() };
            return Err(Refusal::invalid(what, format!("label {}{name} would be on nothing{more}; remove it as well", label.0)));
        }
        loosened.dots.into_iter().try_for_each(|shape| draft.run(Command::RemoveShape { view, shape }).map(drop))
    }
}

fn place(draft: &mut Draft, view: ViewId, master: CellId, placement: &Placement) -> Result<InstanceId> {
    let made = draft.run(Command::PlaceInstance { view, master, name: placement.name.clone(), transform: placement.transform })?;
    created(made, |object| if let Created::Instance(id) = object { Some(id) } else { None })
}

fn place_text(at: Point) -> String {
    format!("({}, {})", at.x, at.y)
}
