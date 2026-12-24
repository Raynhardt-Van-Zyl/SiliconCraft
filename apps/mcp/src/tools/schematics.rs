//! The tools that read schematics, and how answers show what is in one.
//!
//! Places in a schematic are in its own units and not in nanometres, so their members have no `_nm`. A pin is
//! named as `INSTANCE.PIN` everywhere, which is also how the editing tools take it.

use std::collections::{BTreeMap, BTreeSet};

use serde_json::{Map, Value, json};
use siliconcraft_database::{CellId, CellView, Database, InstanceId, PortId, ShapeId, ViewId, ViewKind};
use siliconcraft_engine::{
    Device, ErcObject, ErcStatus, ErcViolation, Geometry, Instance, Item, NetName, Nets, PinRef, Port, Refusal, Result, SchematicNet,
    SchematicNetlist, Session, Shape, SymbolPin,
};
use siliconcraft_pdk::{DeviceDef, DeviceKind, SizeLimits, SpiceDefinition, Technology};

use super::args::{Args, choice, id, paged_by_id, paged_by_position, paged_text};
use super::queries::{after, list_by_id, list_by_position};
use super::reply::{Reply, point, put_list, put_text, text, whole};
use super::{Project, Run, Tool, cut_message};
use crate::protocol::Effect;

/// The most pins in one entry of a list of nets. Names in a schematic that can be read have at most 128
/// characters, so this leaves room for the rest of the answer.
const PINS_IN_ENTRY: usize = 32;
/// The most bytes of a list that is a part of an entry.
const PART: usize = 2 * 1024;

const OBJECT_KINDS: [&str; 3] = ["instance", "port", "shape"];

pub(super) static TOOLS: [Tool; 5] = [
    Tool {
        name: "schematic.list_objects",
        description: "What is drawn in a schematic, in ID order: instances with their cell, their parameters and the place and net of each pin, \
                      ports, wires, labels and junctions. A pin that is connected to nothing has the net null. If the nets cannot be traced, \
                      `nets_unknown` says why, and the pins are left out.",
        effect: Effect::ReadOnly,
        arguments: || paged_by_id(json!({"view_id": id("A schematic view"), "kind": choice(&OBJECT_KINDS, "Only these objects")})),
        required: &["view_id"],
        run: Run::Query(list_objects),
    },
    Tool {
        name: "schematic.list_nets",
        description: "The nets of a schematic with their pins, ports and shapes. A net with many pins takes several entries, and those after the \
                      first have `first_pin`. `generated` marks a name that no label gave. `netlist_faults` are what the drawing itself has that \
                      stops a netlist, such as a net with two names. verification.run_erc finds more.",
        effect: Effect::ReadOnly,
        arguments: || paged_by_position(json!({"view_id": id("A schematic view")})),
        required: &["view_id"],
        run: Run::Query(list_nets),
    },
    Tool {
        name: "schematic.inspect_symbol",
        description: "The pins of the symbol that stands for a cell in schematics, before it is turned and moved.",
        effect: Effect::ReadOnly,
        arguments: || paged_by_position(json!({"cell_id": id("")})),
        required: &["cell_id"],
        run: Run::Query(inspect_symbol),
    },
    Tool {
        name: "schematic.get_netlist",
        description: "The netlist of a schematic and every schematic under it, for ngspice. It only defines subcircuits, without models, sources or \
                      analyses. A long text continues at the character `next_first`. export.write_netlist writes it to a file instead. It is written \
                      in spite of violations of the electrical rules, so look at `erc_status`. Needs a project that was opened with its PDK.",
        effect: Effect::ReadOnly,
        arguments: || paged_text(json!({"view_id": id("A schematic view")})),
        required: &["view_id"],
        run: Run::Query(get_netlist),
    },
    Tool {
        name: "technology.list_devices",
        description: "The transistors and other devices of the PDK, with their parameters and the pins of their symbols. Place one with \
                      schematic.place_device. Only those with `recognised_in_layout` can be found by verification.run_lvs. If one has a \
                      `finger_count_parameter`, its `w` is the width of that many gate fingers together. Needs a project that was opened with \
                      its PDK.",
        effect: Effect::ReadOnly,
        arguments: || paged_by_position(json!({})),
        required: &[],
        run: Run::Query(list_devices),
    },
];

/// One schematic at the current revision.
pub(super) struct Sheet<'a> {
    database: &'a Database,
    view: &'a CellView,
    technology: Option<&'a Technology>,
    nets: Result<Nets>,
    /// The net of each pin of an instance, and its position there.
    pins: BTreeMap<InstanceId, Vec<(usize, usize)>>,
}

impl<'a> Sheet<'a> {
    pub fn new(session: &'a Session, view: ViewId) -> Result<Self> {
        let database = session.database()?;
        let nets = session.schematic_nets(view);
        let mut pins: BTreeMap<InstanceId, Vec<(usize, usize)>> = BTreeMap::new();
        for (net, found) in nets.iter().flat_map(|nets| nets.nets.iter().enumerate()) {
            for (position, pin) in found.pins.iter().enumerate() {
                pins.entry(pin.pin.instance).or_default().push((net, position));
            }
        }
        Ok(Self { database, view: schematic_view(database, view)?, technology: session.technology().ok(), nets, pins })
    }

    pub fn nets(&self) -> std::result::Result<&Nets, &Refusal> {
        self.nets.as_ref()
    }

    /// Why the pins of the instances are not shown, if they are not.
    pub fn say_what_is_unknown(&self, reply: &mut Reply) {
        if let Err(refusal) = &self.nets {
            reply.set("nets_unknown", json!(cut_message(&refusal.to_string())));
        }
    }

    pub fn instance(&self, instance: &Instance) -> Value {
        const PINS: usize = 4 * 1024;
        let mut entry = Map::new();
        entry.insert("kind".into(), json!("instance"));
        entry.insert("instance_id".into(), json!(instance.id.0));
        put_text(&mut entry, "name", &instance.name);
        entry.insert("master_cell_id".into(), json!(instance.master.0));
        if let Ok(cell) = self.database.cell(instance.master) {
            put_text(&mut entry, "cell", &cell.name);
        }
        entry.insert("offset".into(), point(instance.transform.offset));
        entry.insert("rotation_deg".into(), json!(90 * u16::from(instance.transform.rotation.quarter_turns())));
        entry.insert("mirror_x".into(), json!(instance.transform.mirror_x));
        if !instance.parameters.is_empty() {
            put_list(&mut entry, "parameters", PART, instance.parameters.iter(), |(name, value)| {
                let mut parameter = Map::new();
                put_text(&mut parameter, "name", name);
                put_text(&mut parameter, "value", value);
                Value::Object(parameter)
            });
        }
        let missing = self.missing(instance);
        if !missing.is_empty() {
            put_list(&mut entry, "missing_parameters", PART, missing.iter(), |name| text(name));
        }
        if let Ok(nets) = &self.nets {
            let pins = self.pins.get(&instance.id).into_iter().flatten();
            let pins = pins.filter_map(|&(net, pin)| nets.nets.get(net).and_then(|net| Some((net, net.pins.get(pin)?))));
            let mut pins: BTreeMap<&str, _> = pins.map(|(net, pin)| (pin.pin.pin.as_str(), (net, pin))).collect();
            let symbol = self.database.find_view(instance.master, ViewKind::Symbol).ok().flatten().and_then(|view| self.database.view(view).ok());
            let in_order = symbol.into_iter().flat_map(|symbol| symbol.ports.values()).filter_map(|port| pins.remove(port.name.as_str()));
            put_list(
                &mut entry,
                "pins",
                PINS,
                in_order.collect::<Vec<_>>().into_iter(),
                |(net, pin)| json!({"pin": pin.pin.pin, "at": point(pin.at), "net": net_of_pin(net)}),
            );
        }
        Value::Object(entry)
    }

    /// The parameters that a placed device of the loaded PDK still needs. A netlist is refused without them. A cell
    /// with a schematic is no device, and takes none.
    fn missing(&self, instance: &Instance) -> Vec<String> {
        if self.database.find_view(instance.master, ViewKind::Schematic).is_ok_and(|view| view.is_some()) {
            return Vec::new();
        }
        let device = self.technology.zip(self.database.cell(instance.master).ok()).and_then(|(technology, cell)| technology.device(&cell.name).ok());
        device.map(|device| Device::from_pdk(device).missing_parameters(instance).into_iter().map(str::to_owned).collect()).unwrap_or_default()
    }

    /// A net in entries of at most [`PINS_IN_ENTRY`] pins.
    fn entries<'n>(&'n self, net: &'n SchematicNet) -> impl Iterator<Item = Value> + 'n {
        (0..net.pins.len().max(1)).step_by(PINS_IN_ENTRY).map(move |first| {
            let mut entry = Map::new();
            put_net_name(&mut entry, &net.name);
            let pins = net.pins.iter().skip(first).take(PINS_IN_ENTRY);
            let pins = pins.map(|pin| json!({"pin": self.pin(&pin.pin), "at": point(pin.at)}));
            if first > 0 {
                entry.insert("first_pin".into(), json!(first));
            } else {
                put_list(&mut entry, "ports", PART, net.ports.iter(), |port| {
                    self.view.ports.get(port).map(|port| text(&port.name)).unwrap_or_default()
                });
                put_list(&mut entry, "shape_ids", PART, net.shapes.iter(), |shape| json!(shape.0));
                if net.pins.len() > PINS_IN_ENTRY {
                    entry.insert("pin_count".into(), json!(net.pins.len()));
                }
            }
            entry.insert("pins".into(), pins.collect());
            Value::Object(entry)
        })
    }

    /// A net as the answer to an edit shows it: without its shapes, and only the first pins of a large one.
    pub fn net(&self, net: &SchematicNet) -> Value {
        let mut entry = Map::new();
        put_net_name(&mut entry, &net.name);
        put_list(&mut entry, "pins", PART, net.pins.iter(), |pin| json!(self.pin(&pin.pin)));
        put_list(&mut entry, "ports", PART, net.ports.iter(), |port| self.view.ports.get(port).map(|port| text(&port.name)).unwrap_or_default());
        Value::Object(entry)
    }

    fn pin(&self, PinRef { instance, pin }: &PinRef) -> String {
        match self.view.instances.get(instance) {
            Some(instance) => format!("{}.{pin}", instance.name),
            None => pin.clone(),
        }
    }
}

/// The schematic view with this ID.
pub(super) fn schematic_view(database: &Database, view: ViewId) -> Result<&CellView> {
    let view = database.view(view)?;
    if view.kind == ViewKind::Schematic {
        return Ok(view);
    }
    Err(Refusal::invalid("mcp::schematic_view", format!("view {} is a {} view, expected a schematic", view.id.0, word(&view.kind))))
}

/// The word that the design files and the tools have for a kind or a direction.
fn word(kind: &impl serde::Serialize) -> String {
    serde_json::to_value(kind).ok().and_then(|word| word.as_str().map(str::to_owned)).unwrap_or_default()
}

fn put_net_name(entry: &mut Map<String, Value>, name: &NetName) {
    match name {
        NetName::Named(name) => put_text(entry, "name", name),
        NetName::Generated(name) => {
            put_text(entry, "name", name);
            entry.insert("generated".into(), json!(true));
        }
        NetName::Conflict(names) => put_list(entry, "conflicting_names", PART, names.iter(), |name| text(name)),
    }
}

/// The net of a pin, or null for a pin that is connected to nothing. A net with several names shows the first few, and
/// how many there are if that is not all.
fn net_of_pin(net: &SchematicNet) -> Value {
    const NAMES: usize = 4;
    match &net.name {
        NetName::Generated(_) if net.pins.len() + net.ports.len() + net.shapes.len() == 1 => Value::Null,
        NetName::Named(name) | NetName::Generated(name) => text(name),
        NetName::Conflict(names) => {
            let shown: Value = names.iter().take(NAMES).map(|name| text(name)).collect();
            if names.len() > NAMES { json!({"names": shown, "names_cut_from": names.len()}) } else { shown }
        }
    }
}

/// What a shape means in a schematic, or why it means nothing.
pub(super) fn show_item(shape: &Shape) -> Value {
    let mut entry = Map::new();
    let mut put_kind = |kind: &str| entry.insert("kind".into(), json!(kind));
    match Item::from_shape(ViewKind::Schematic, shape) {
        Ok(Item::Wire(wire)) => {
            put_kind("wire");
            entry.insert("from".into(), point(wire.from));
            entry.insert("to".into(), point(wire.to));
        }
        Ok(Item::Junction(at)) => {
            put_kind("junction");
            entry.insert("at".into(), point(at));
        }
        Ok(Item::Label { at, name }) => {
            put_kind("label");
            entry.insert("at".into(), point(at));
            put_text(&mut entry, "name", &name);
        }
        // Only a symbol has pins of its own. In a schematic one is only drawn, and names no net.
        Ok(Item::Pin { at, name }) => {
            put_kind("symbol_pin");
            entry.insert("at".into(), point(at));
            put_text(&mut entry, "name", &name);
        }
        Ok(Item::Graphic(Geometry::Label { at, text })) => {
            put_kind("text");
            entry.insert("at".into(), point(at));
            put_text(&mut entry, "text", &text);
        }
        Ok(Item::Graphic(_)) => {
            put_kind("graphic");
        }
        Err(refusal) => {
            put_kind("unreadable");
            entry.insert("layer_id".into(), json!(shape.layer.0));
            put_text(&mut entry, "reason", &refusal.to_string());
        }
    }
    entry.insert("shape_id".into(), json!(shape.id.0));
    Value::Object(entry)
}

pub(super) fn show_port(port: &Port) -> Value {
    let mut entry = Map::new();
    entry.insert("kind".into(), json!("port"));
    entry.insert("port_id".into(), json!(port.id.0));
    put_text(&mut entry, "name", &port.name);
    entry.insert("direction".into(), json!(port.direction));
    Value::Object(entry)
}

pub(super) fn show_symbol_pin(pin: &SymbolPin) -> Value {
    let mut entry = Map::new();
    put_text(&mut entry, "pin", &pin.name);
    entry.insert("at".into(), point(pin.at));
    entry.insert("direction".into(), json!(pin.direction));
    Value::Object(entry)
}

/// A place where an electrical rule is broken.
pub(super) fn show_violation(view: &CellView, violation: &ErcViolation) -> Value {
    let name_of = |id: &InstanceId| view.instances.get(id).map_or("", |instance| instance.name.as_str());
    let mut entry = Map::new();
    entry.insert("rule".into(), json!(violation.rule.id()));
    entry.insert("stops_netlist".into(), json!(violation.rule.stops_netlist()));
    if let Some(at) = violation.at {
        entry.insert("at".into(), point(at));
    }
    put_text(&mut entry, "message", &violation.message);
    put_list(&mut entry, "objects", PART, violation.objects.iter(), |object| match object {
        ErcObject::Shape(id) => view.shapes.get(id).map(show_item).unwrap_or_default(),
        ErcObject::Instance(id) => json!({"kind": "instance", "instance_id": id.0, "name": text(name_of(id))}),
        ErcObject::Pin(pin) => json!({"kind": "pin", "pin": format!("{}.{}", name_of(&pin.instance), pin.pin)}),
        ErcObject::Port(id) => view.ports.get(id).map(show_port).unwrap_or_default(),
    });
    Value::Object(entry)
}

pub(super) fn erc_status_name(status: ErcStatus) -> &'static str {
    match status {
        ErcStatus::NotVerified => "not_verified",
        ErcStatus::Failed => "failed",
        ErcStatus::PassedCheckedRules => "passed_checked_rules",
    }
}

fn list_objects(project: &mut Project, args: Args) -> Result<Reply> {
    enum Object<'a> {
        Instance(&'a Instance),
        Port(&'a Port),
        Shape(&'a Shape),
    }
    let mut reply = project.answer()?;
    let view = ViewId(args.id("view_id")?);
    let sheet = Sheet::new(&project.session, view)?;
    sheet.say_what_is_unknown(&mut reply);
    let CellView { instances, ports, shapes, .. } = sheet.view;
    reply.set("instance_count", json!(instances.len()));
    reply.set("port_count", json!(ports.len()));
    reply.set("shape_count", json!(shapes.len()));
    let kind = args.text_if_given("kind")?;
    let wanted = |name: &str| kind.is_none_or(|kind| kind == name);
    // One counter numbers the objects of all kinds, so no two have the same ID.
    let mut objects = BTreeMap::new();
    if wanted("instance") {
        objects.extend(instances.range(after(args, InstanceId)?).map(|(id, instance)| (id.0, Object::Instance(instance))));
    }
    if wanted("port") {
        objects.extend(ports.range(after(args, PortId)?).map(|(id, port)| (id.0, Object::Port(port))));
    }
    if wanted("shape") {
        objects.extend(shapes.range(after(args, ShapeId)?).map(|(id, shape)| (id.0, Object::Shape(shape))));
    }
    list_by_id(&mut reply, args, "objects", objects.into_iter(), |(id, object)| {
        let shown = match object {
            Object::Instance(instance) => sheet.instance(instance),
            Object::Port(port) => show_port(port),
            Object::Shape(shape) => show_item(shape),
        };
        (*id, shown)
    })?;
    Ok(reply)
}

fn list_nets(project: &mut Project, args: Args) -> Result<Reply> {
    const FAULTS: usize = 6 * 1024;
    let mut reply = project.answer()?;
    let view = ViewId(args.id("view_id")?);
    let sheet = Sheet::new(&project.session, view)?;
    let nets = sheet.nets().map_err(Clone::clone)?;
    let faults = project.session.netlist_faults(view)?;
    reply.set("net_count", json!(nets.nets.len()));
    reply.set("netlist_fault_count", json!(faults.len()));
    reply.list_cut("netlist_faults", FAULTS, faults.iter(), |fault| show_violation(sheet.view, fault));
    list_by_position(&mut reply, args, "nets", nets.nets.iter().flat_map(|net| sheet.entries(net)), Value::clone)?;
    Ok(reply)
}

fn inspect_symbol(project: &mut Project, args: Args) -> Result<Reply> {
    let mut reply = project.answer()?;
    let cell = project.session.database()?.cell(CellId(args.id("cell_id")?))?;
    let symbol = project.session.symbol(cell.id)?;
    reply.set("cell_id", json!(cell.id.0));
    reply.set_text("name", &cell.name);
    reply.set("pin_count", json!(symbol.pins.len()));
    list_by_position(&mut reply, args, "pins", symbol.pins.iter(), |pin| show_symbol_pin(pin))?;
    Ok(reply)
}

fn list_devices(project: &mut Project, args: Args) -> Result<Reply> {
    let mut reply = project.answer()?;
    let devices = &project.session.technology()?.devices;
    reply.set("device_count", json!(devices.len()));
    list_by_position(&mut reply, args, "devices", devices.iter(), |device| show_device(&project.session, device))?;
    Ok(reply)
}

fn show_device(session: &Session, device: &DeviceDef) -> Value {
    let mut entry = Map::new();
    put_text(&mut entry, "device", &device.name);
    let kind = match device.kind {
        DeviceKind::Nmos => "nmos",
        DeviceKind::Pmos => "pmos",
        DeviceKind::Npn => "npn",
        DeviceKind::Pnp => "pnp",
        DeviceKind::Resistor => "resistor",
        DeviceKind::Capacitor => "capacitor",
        DeviceKind::Diode => "diode",
        DeviceKind::Inductor => "inductor",
    };
    entry.insert("kind".into(), json!(kind));
    let definition = match device.spice_definition {
        SpiceDefinition::Model => "spice_model",
        SpiceDefinition::Subcircuit => "spice_subcircuit",
    };
    put_text(&mut entry, definition, &device.spice_model);
    put_list(&mut entry, "parameters", PART, device.parameters.iter(), |parameter| {
        let mut shown = Map::new();
        put_text(&mut shown, "name", parameter);
        shown.insert("required".into(), json!(device.requires(parameter)));
        Value::Object(shown)
    });
    if let Some(parameter) = &device.finger_count {
        put_text(&mut entry, "finger_count_parameter", parameter);
    }
    match session.device_pins(&device.name) {
        Ok(pins) => put_list(&mut entry, "pins", PART, pins.iter(), |pin| show_symbol_pin(pin)),
        Err(refusal) => put_text(&mut entry, "cannot_be_placed", &refusal.to_string()),
    }
    entry.insert("recognised_in_layout".into(), json!(device.layout.is_some()));
    if let Some(layout) = &device.layout {
        let limits = |SizeLimits { min, max }: SizeLimits| json!({"min_nm": whole(min.into()), "max_nm": max.map(|max| whole(max.into()))});
        entry.insert("finger_width".into(), limits(layout.width));
        entry.insert("length".into(), limits(layout.length));
    }
    Value::Object(entry)
}

fn get_netlist(project: &mut Project, args: Args) -> Result<Reply> {
    let view = ViewId(args.id("view_id")?);
    let revision = project.session.database()?.revision()?;
    if !matches!(&project.checks.netlist, Some((last, written)) if *last == view && written.provenance.revision == revision) {
        project.checks.netlist = Some((view, project.session.schematic_netlist(view)?));
    }
    let Some((_, written)) = &project.checks.netlist else {
        return Err(Refusal::invalid("mcp::get_netlist", "no netlist was written"));
    };
    let mut reply = project.answer()?;
    describe_netlist(&mut reply, project.session.database()?, view, written)?;
    reply.set("character_count", json!(written.text.chars().count()));
    if let Some(next) = reply.text_page("text", &written.text, args.first()?) {
        reply.set("next_first", json!(next));
    }
    Ok(reply)
}

/// What a netlist has and needs, and the verdict of the electrical rule check of the same revision.
pub(super) fn describe_netlist(reply: &mut Reply, database: &Database, view: ViewId, written: &SchematicNetlist) -> Result<()> {
    let circuits = &written.netlist.subcircuits;
    let cell = &database.cell(database.view(view)?.cell)?.name;
    let ports = circuits.iter().find(|circuit| circuit.name == *cell).map(|circuit| circuit.ports.as_slice()).unwrap_or_default();
    let defined: BTreeSet<&str> = circuits.iter().map(|circuit| circuit.name.as_str()).collect();
    let used = circuits.iter().flat_map(|circuit| {
        let models = circuit.devices.iter().filter_map(|device| device.model.as_deref());
        models.chain(circuit.instances.iter().map(|instance| instance.subcircuit.as_str()).filter(|name| !defined.contains(name)))
    });
    let models: BTreeSet<&str> = used.collect();
    reply.set("view_id", json!(view.0));
    reply.set_text("subcircuit", cell);
    reply.set("subcircuit_count", json!(circuits.len()));
    reply.list_cut("ports_in_order", PART, ports.iter(), |port| text(port));
    reply.list_cut("models_needed", PART, models.iter(), |model| text(model));
    let found = &written.erc.found;
    reply.set("erc_status", json!(erc_status_name(found.status())));
    reply.set("erc_violation_count", json!(found.reports.iter().map(|report| report.violations.len()).sum::<usize>()));
    reply.provenance(&written.provenance);
    Ok(())
}
