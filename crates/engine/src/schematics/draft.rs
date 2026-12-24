//! Edits of one schematic on a copy of the design, one after another. The session's own methods make one each.

use std::collections::{BTreeMap, BTreeSet};

use siliconcraft_commands::{Created, Draft};
use siliconcraft_database::{CellView, LibraryId, NetId};
use siliconcraft_pdk::DeviceDef;
use siliconcraft_schematic as schematic;

use super::{PinTouch, Placement, SchematicObject, created};
use crate::{
    Anchor, CellId, Command, Database, Device, Geometry, Instance, InstanceId, Item, Origin, Point, PortDirection, Refusal, Result, Session, Symbol,
    Transaction, Transform, ViewId, ViewKind,
};

/// The most devices that the refusal of an unknown one lists.
const DEVICES_LISTED: usize = 20;

/// Edits of one schematic that are committed together as one undoable step.
///
/// Every method does what the method of [`Session`] with its name does, and refuses the same. It works on the
/// result of the edits before it, so a wire can start at a pin of an instance that the draft has placed. A
/// refused edit leaves the draft as it was.
///
/// Nothing reaches the session until [`Session::execute`] gets the transaction of
/// [`SchematicDraft::into_transaction`]. The design is then the same as after the single edits, with the same
/// ids and at the same revision, because every command counts as one.
///
/// Each edit traces the nets of the whole schematic, so a draft of many edits takes as long as they do.
#[derive(Debug, Clone)]
pub struct SchematicDraft<'a> {
    session: &'a Session,
    view: ViewId,
    draft: Draft,
    labels: Vec<String>,
}

impl<'a> SchematicDraft<'a> {
    /// The caller has checked that the view is a schematic.
    pub(super) fn new(session: &'a Session, view: ViewId) -> Result<Self> {
        Ok(Self { session, view, draft: Draft::new(&session.database)?, labels: Vec::new() })
    }
}

impl SchematicDraft<'_> {
    /// The design with the edits so far.
    pub fn design(&self) -> &Database {
        self.draft.design()
    }

    /// The schematic with the edits so far.
    pub fn view(&self) -> Result<&CellView> {
        self.design().view(self.view)
    }

    /// The edits so far as one transaction, written against the revision the draft was made at. Without a label
    /// it gets the one of its only edit, or one that says how many there are.
    pub fn into_transaction(self, label: Option<String>, origin: Origin) -> Result<Transaction> {
        let label = label.unwrap_or_else(|| match <[String; 1]>::try_from(self.labels) {
            Ok([label]) => label,
            Err(labels) => format!("Make {} edits of a schematic", labels.len()),
        });
        self.draft.into_transaction(label, origin)
    }

    /// Make one edit on a copy of the draft. It gets the design as it was before.
    fn edit<T>(&mut self, label: String, edit: impl FnOnce(&Database, &mut Draft) -> Result<T>) -> Result<T> {
        let mut draft = self.draft.clone();
        let made = edit(self.draft.design(), &mut draft)?;
        self.draft = draft;
        self.labels.push(label);
        Ok(made)
    }

    fn instance(&self, what: &'static str, instance: InstanceId) -> Result<&Instance> {
        self.view()?.instances.get(&instance).ok_or_else(|| Refusal::invalid(what, format!("{:?} has no {instance:?}", self.view)))
    }

    /// [`Session::add_device`]
    pub fn add_device(&mut self, device: &str, parameters: &[(String, String)], placement: &Placement) -> Result<InstanceId> {
        const WHAT: &str = "engine::Session::add_device";
        let technology = self.session.technology()?;
        let Some(declared) = technology.devices.iter().find(|declared| declared.name == device) else {
            let names: Vec<&str> = technology.devices.iter().take(DEVICES_LISTED).map(|device| device.name.as_str()).collect();
            let more = technology.devices.len() - names.len();
            let more = if more > 0 { format!(" and {more} more") } else { String::new() };
            return Err(Refusal::invalid(WHAT, format!("PDK {:?} has no device {device:?}, only {names:?}{more}", technology.lock.name)));
        };
        schematic::check_instance_name(&placement.name)?;
        check_parameters(WHAT, &Device::from_pdk(declared), parameters)?;

        let view = self.view;
        self.edit(format!("Place device {:?} of {device:?}", placement.name), |before, draft| {
            let master = device_cell(draft, &technology.lock.name, declared)?;
            let instance = place(draft, view, master, placement)?;
            for (name, value) in parameters {
                draft.run(Command::SetParameter { view, instance, name: name.clone(), value: value.clone() })?;
            }
            schematic::check_edit(before, draft.design(), view, placement.touch.asked(instance))?;
            schematic::check_placed(before, draft.design(), view, instance, Some(&technology.devices))?;
            Ok(instance)
        })
    }

    /// [`Session::add_instance`]
    pub fn add_instance(&mut self, master: CellId, placement: &Placement) -> Result<InstanceId> {
        schematic::check_instance_name(&placement.name)?;
        let cell = &self.design().cell(master)?.name;
        let label = format!("Place instance {:?} of {cell:?}", placement.name);
        let (view, devices) = (self.view, self.session.known_devices());
        self.edit(label, |before, draft| {
            let instance = place(draft, view, master, placement)?;
            schematic::check_edit(before, draft.design(), view, placement.touch.asked(instance))?;
            schematic::check_placed(before, draft.design(), view, instance, devices)?;
            Ok(instance)
        })
    }

    /// [`Session::move_schematic_instance`]
    pub fn move_schematic_instance(&mut self, instance: InstanceId, transform: Transform, touch: PinTouch) -> Result<()> {
        const WHAT: &str = "engine::Session::move_schematic_instance";
        let view = self.view;
        self.edit(format!("Move instance {:?}", self.instance(WHAT, instance)?.name), |before, draft| {
            draft.run(Command::MoveInstance { view, instance, transform })?;
            drop_loose_dots(WHAT, before, draft, view)?;
            schematic::check_edit(before, draft.design(), view, touch.asked(instance))
        })
    }

    /// [`Session::set_device_parameters`]
    pub fn set_device_parameters(&mut self, instance: InstanceId, values: &[(String, String)]) -> Result<()> {
        const WHAT: &str = "engine::Session::set_device_parameters";
        let placed = self.instance(WHAT, instance)?;
        let technology = self.session.technology()?;
        let cell = &self.design().cell(placed.master)?.name;
        let refuse = |reason: &str| Refusal::invalid(WHAT, format!("instance {:?} places cell {cell:?}, {reason}", placed.name));
        if self.design().find_view(placed.master, ViewKind::Schematic)?.is_some() {
            return Err(refuse("which has a schematic, and such cells have no parameters"));
        }
        let declared = technology.devices.iter().find(|device| device.name == *cell);
        let declared = declared.ok_or_else(|| refuse(&format!("which is not a device of PDK {:?}", technology.lock.name)))?;
        check_parameters(WHAT, &Device::from_pdk(declared), values)?;

        let view = self.view;
        self.edit(format!("Set {} parameter(s) of {:?}", values.len(), placed.name), |before, draft| {
            schematic::nets(before, view)?;
            for (name, value) in values {
                draft.run(Command::SetParameter { view, instance, name: name.clone(), value: value.clone() })?;
            }
            Ok(())
        })
    }

    /// [`Session::draw_wire`]
    pub fn draw_wire(&mut self, from: &Anchor, to: &Anchor) -> Result<()> {
        const WHAT: &str = "engine::Session::draw_wire";
        let view = self.view;
        let (from, to) = (from.resolve(self.design(), view)?, to.resolve(self.design(), view)?);
        self.edit(format!("Draw a wire from {} to {}", place_text(from), place_text(to)), |before, draft| {
            let routes = schematic::wire_routes(before, view, from, to)?;
            let mut refusals = Vec::with_capacity(routes.len());
            for route in routes {
                let mut attempt = draft.clone();
                for &wire in &route {
                    add_item(&mut attempt, view, &Item::Wire(wire))?;
                }
                for at in schematic::missing_dots(attempt.design(), view, &route)? {
                    add_item(&mut attempt, view, &Item::Junction(at))?;
                }
                match schematic::check_edit(before, attempt.design(), view, schematic::Asked::Wire { from, to }) {
                    Ok(()) => {
                        *draft = attempt;
                        return Ok(());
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
        })
    }

    /// [`Session::add_net_label`]
    pub fn add_net_label(&mut self, name: &str, at: &Anchor) -> Result<()> {
        let view = self.view;
        let at = at.resolve(self.design(), view)?;
        self.edit(format!("Label a net {name:?}"), |before, draft| {
            add_item(draft, view, &Item::Label { at, name: name.to_owned() })?;
            schematic::check_edit(before, draft.design(), view, schematic::Asked::Label { at, name })
        })
    }

    /// [`Session::add_junction`]
    pub fn add_junction(&mut self, at: &Anchor) -> Result<()> {
        let view = self.view;
        let at = at.resolve(self.design(), view)?;
        self.edit(format!("Add a junction at {}", place_text(at)), |before, draft| {
            add_item(draft, view, &Item::Junction(at))?;
            schematic::check_edit(before, draft.design(), view, schematic::Asked::Junction(at))
        })
    }

    /// [`Session::add_port`]
    pub fn add_port(&mut self, name: &str, direction: PortDirection, at: &Anchor) -> Result<()> {
        let view = self.view;
        let at = at.resolve(self.design(), view)?;
        // Checks the name before a net record takes it.
        let label = Item::Label { at, name: name.to_owned() };
        label.to_shape()?;
        self.edit(format!("Add port {name:?}"), |before, draft| {
            create_ports(draft, view, [(name, direction)])?;
            if schematic::needs_label(before, view, at, name)? {
                add_item(draft, view, &label)?;
            }
            schematic::check_edit(before, draft.design(), view, schematic::Asked::Label { at, name })
        })
    }

    /// [`Session::remove_from_schematic`]
    pub fn remove_from_schematic(&mut self, objects: &[SchematicObject]) -> Result<()> {
        const WHAT: &str = "engine::Session::remove_from_schematic";
        if objects.is_empty() {
            return Err(Refusal::invalid(WHAT, "nothing is named to be removed"));
        }
        let view = self.view;
        self.edit(format!("Remove {} object(s) from a schematic", objects.len()), |before, draft| {
            let mut seen = BTreeSet::new();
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
            if schematic::nets(before, view).is_ok() {
                drop_loose_dots(WHAT, before, draft, view)?;
            }
            Ok(())
        })
    }

    /// [`Session::generate_symbol`] for the cell of the schematic.
    pub fn generate_symbol(&mut self, replace: bool) -> Result<()> {
        let cell = self.design().view(self.view)?.cell;
        let label = symbol_label(&self.design().cell(cell)?.name);
        self.edit(label, |before, draft| make_symbol(before, draft, cell, replace))
    }
}

pub(super) fn symbol_label(cell: &str) -> String {
    format!("Make the symbol of {cell:?}")
}

/// Give a cell the symbol of its ports, unless it has that one.
pub(super) fn make_symbol(before: &Database, draft: &mut Draft, cell: CellId, replace: bool) -> Result<()> {
    const WHAT: &str = "engine::Session::generate_symbol";
    let symbol: Symbol = schematic::generate_symbol(before, cell)?;
    let stored = before.find_view(cell, ViewKind::Symbol)?;
    let view = match stored {
        Some(_) if schematic::symbol(before, cell).is_ok_and(|stored| stored == symbol) => return Ok(()),
        Some(_) if !replace => {
            let name = &before.cell(cell)?.name;
            return Err(Refusal::invalid(WHAT, format!("cell {name:?} has another symbol, which is only replaced on request")));
        }
        Some(view) => {
            let old = before.view(view)?;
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
    store_symbol(draft, view, &symbol)?;
    // An old view can hold net records that make any symbol in it unreadable.
    schematic::symbol(draft.design(), cell)?;
    if stored.is_some() { schematic::check_symbol_edit(before, draft.design(), cell) } else { Ok(()) }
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
pub(crate) fn reason(refusal: Refusal) -> String {
    match refusal {
        Refusal::Invalid { reason, .. } | Refusal::Unsupported { reason, .. } => reason,
        other => other.to_string(),
    }
}

/// Remove the dots that the commands so far left without effect. A label they left on nothing is refused.
fn drop_loose_dots(what: &'static str, before: &Database, draft: &mut Draft, view: ViewId) -> Result<()> {
    let loosened = schematic::loosened(before, draft.design(), view)?;
    if let Some(&label) = loosened.labels.first() {
        let name = match before.view(view)?.shapes.get(&label).map(|shape| &shape.geometry) {
            Some(Geometry::Label { at, text }) => format!(" {text:?} at {}", place_text(*at)),
            _ => String::new(),
        };
        let count = loosened.labels.len();
        let more = if count > 1 { format!(", and {} more labels too", count - 1) } else { String::new() };
        return Err(Refusal::invalid(what, format!("label {}{name} would be on nothing{more}; remove it as well", label.0)));
    }
    loosened.dots.into_iter().try_for_each(|shape| draft.run(Command::RemoveShape { view, shape }).map(drop))
}

fn place(draft: &mut Draft, view: ViewId, master: CellId, placement: &Placement) -> Result<InstanceId> {
    let made = draft.run(Command::PlaceInstance { view, master, name: placement.name.clone(), transform: placement.transform })?;
    created(made, |object| if let Created::Instance(id) = object { Some(id) } else { None })
}

fn place_text(at: Point) -> String {
    format!("({}, {})", at.x, at.y)
}
