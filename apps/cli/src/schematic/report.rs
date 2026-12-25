//! What the `schematic` commands print. Names and values come from the design, so they are quoted and cut
//! in text and complete in JSON.

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use serde_json::{Value, json};
use siliconcraft_engine::{
    CellId, Database, Device, ErcObject, ErcStatus, ErcViolation, Geometry, Instance, InstanceId, Item, Loose, NetName, Nets, PinRef, PlacedPin,
    Point, Port, PortDirection, PortId, Refusal, Result, SchematicErc, SchematicNet, Session, Shape, Transform, ViewId, ViewKind,
};

use super::{ORIENTATIONS, SchematicAction, SchematicRequest};
use crate::nets::{JSON_LISTS, LISTED, Lists, object, plain, quoted, section};

const ERC_SCOPE: &str = "Not checked: parameter values, voltages, which supply a bulk is on, and whether a bidirectional pin really drives its net";

pub(super) fn direction_name(direction: PortDirection) -> &'static str {
    match direction {
        PortDirection::Input => "input",
        PortDirection::Output => "output",
        PortDirection::InOut => "in_out",
        PortDirection::Supply => "supply",
        PortDirection::Ground => "ground",
    }
}

fn place(at: Point) -> String {
    format!("({}, {})", at.x, at.y)
}

pub(crate) fn orientation(transform: &Transform) -> &'static str {
    let found = ORIENTATIONS.iter().find(|&&(_, mirror_x, rotation)| (mirror_x, rotation) == (transform.mirror_x, transform.rotation));
    found.map_or("", |&(name, ..)| name)
}

/// At most [`LISTED`] of `total` items on one line, and how many more there are.
fn some_of(items: impl Iterator<Item = String>, total: usize) -> String {
    let shown = items.take(LISTED).collect::<Vec<_>>().join(", ");
    if total > LISTED { format!("{shown} and {} more", total - LISTED) } else { shown }
}

/// A net name in quotes, or all the names of a net that has several.
fn net_name(net: &SchematicNet) -> String {
    match &net.name {
        NetName::Named(name) | NetName::Generated(name) => quoted(name),
        NetName::Conflict(names) => format!("with the names {}", some_of(names.iter().map(|name| quoted(name)), names.len())),
    }
}

/// One schematic, for reports about it.
struct Sheet<'a> {
    database: &'a Database,
    library: &'a str,
    cell: &'a str,
    view: ViewId,
    /// The devices of the PDK, if it is loaded.
    devices: &'a BTreeMap<&'a str, Device>,
}

impl Sheet<'_> {
    fn of_cell(&self) -> String {
        format!("cell {} of library {}", quoted(self.cell), quoted(self.library))
    }

    fn instance_name(&self, id: InstanceId) -> String {
        let placed = self.database.view(self.view).ok().and_then(|view| view.instances.get(&id));
        placed.map_or_else(|| format!("instance {}", id.0), |instance| plain(&instance.name))
    }

    fn pin(&self, PinRef { instance, pin }: &PinRef) -> String {
        format!("{}.{}", self.instance_name(*instance), plain(pin))
    }

    fn port_name(&self, id: PortId) -> &str {
        self.database.view(self.view).ok().and_then(|view| view.ports.get(&id)).map_or("", |port| &port.name)
    }

    fn net_text(&self, net: &SchematicNet) -> String {
        let pins = net.pins.iter().map(|pin| self.pin(&pin.pin));
        let ports = net.ports.iter().map(|&port| format!("port {}", plain(self.port_name(port))));
        let total = net.pins.len() + net.ports.len();
        let members = if total == 0 { "no pin and no port".to_owned() } else { some_of(pins.chain(ports), total) };
        format!("Net {}: {members}", net_name(net))
    }

    fn net_json(&self, net: &SchematicNet) -> Value {
        let (names, generated) = match &net.name {
            NetName::Named(name) => (vec![name.as_str()], false),
            NetName::Generated(name) => (vec![name.as_str()], true),
            NetName::Conflict(names) => (names.iter().map(String::as_str).collect(), false),
        };
        let pins = net.pins.iter().map(|pin| self.pin_json(&pin.pin, pin.at));
        json!({
            "names": names,
            "name_is_generated": generated,
            "pins": pins.collect::<Vec<_>>(),
            "ports": net.ports.iter().map(|&port| self.port_name(port)).collect::<Vec<_>>(),
            "shapes": net.shapes.iter().map(|shape| shape.0).collect::<Vec<_>>(),
        })
    }

    fn pin_json(&self, PinRef { instance, pin }: &PinRef, at: Point) -> Value {
        let placed = self.database.view(self.view).ok().and_then(|view| view.instances.get(instance));
        json!({ "instance": placed.map(|instance| &instance.name), "pin": pin, "at": [at.x, at.y] })
    }

    /// The cell that an instance places, with its library.
    fn master(&self, instance: &Instance) -> Result<(&str, &str)> {
        let cell = self.database.cell(instance.master)?;
        Ok((&self.database.library(cell.library)?.name, &cell.name))
    }

    /// The parameters that a placed device needs and does not have. Unknown for a cell that is not a device
    /// of the loaded PDK and has no schematic.
    fn missing(&self, instance: &Instance) -> Result<Option<Vec<&str>>> {
        if self.database.find_view(instance.master, ViewKind::Schematic)?.is_some() {
            return Ok(Some(Vec::new()));
        }
        let device = self.devices.get(self.database.cell(instance.master)?.name.as_str());
        Ok(device.map(|device| device.missing_parameters(instance)))
    }

    fn instance_text(&self, instance: &Instance) -> Result<String> {
        let (library, cell) = self.master(instance)?;
        let at = format!("{} {}", place(instance.transform.offset), orientation(&instance.transform));
        let mut text = format!("{} (ID {}): cell {} of library {} at {at}", plain(&instance.name), instance.id.0, quoted(cell), quoted(library));
        if !instance.parameters.is_empty() {
            let values = instance.parameters.iter().map(|(name, value)| format!("{}={}", plain(name), plain(value)));
            text += &format!(", {}", some_of(values, instance.parameters.len()));
        }
        let missing = self.missing(instance)?.unwrap_or_default();
        if !missing.is_empty() {
            text += &format!(", still needs: {}", some_of(missing.iter().map(|name| plain(name)), missing.len()));
        }
        Ok(text)
    }

    fn instance_json(&self, instance: &Instance) -> Result<Value> {
        let (library, cell) = self.master(instance)?;
        let parameters = instance.parameters.iter().map(|(name, value)| json!({ "name": name, "value": value }));
        Ok(json!({
            "id": instance.id.0,
            "kind": "instance",
            "name": instance.name,
            "library": library,
            "cell": cell,
            "at": [instance.transform.offset.x, instance.transform.offset.y],
            "orientation": orientation(&instance.transform),
            "parameters": parameters.collect::<Vec<_>>(),
            "missing_parameters": self.missing(instance)?,
        }))
    }

    /// The ports in the order of the subcircuit's nodes.
    fn port_order(&self) -> Result<String> {
        let ports = &self.database.view(self.view)?.ports;
        Ok(if ports.is_empty() { "none".to_owned() } else { some_of(ports.values().map(|port| plain(&port.name)), ports.len()) })
    }
}

fn shape_text(kind: ViewKind, shape: &Shape) -> String {
    let what = match Item::from_shape(kind, shape) {
        Ok(Item::Wire(wire)) => format!("wire from {} to {}", place(wire.from), place(wire.to)),
        Ok(Item::Junction(at)) => format!("dot at {}", place(at)),
        Ok(Item::Label { at, name }) => format!("label {} at {}", quoted(&name), place(at)),
        Ok(Item::Pin { at, name }) => format!("pin {} at {}", quoted(&name), place(at)),
        Ok(Item::Graphic(Geometry::Label { at, text })) => format!("text {} at {}, only drawn", quoted(&text), place(at)),
        Ok(Item::Graphic(_)) => "graphic, only drawn".to_owned(),
        Err(refusal) => format!("cannot be read: {}", bounded(&refusal.to_string(), IN_A_REPORT)),
    };
    format!("ID {}: {what}", shape.id.0)
}

fn shape_json(kind: ViewKind, shape: &Shape) -> Value {
    let point = |at: Point| json!([at.x, at.y]);
    let mut entry = match Item::from_shape(kind, shape) {
        Ok(Item::Wire(wire)) => json!({ "kind": "wire", "from": point(wire.from), "to": point(wire.to) }),
        Ok(Item::Junction(at)) => json!({ "kind": "dot", "at": point(at) }),
        Ok(Item::Label { at, name }) => json!({ "kind": "label", "at": point(at), "name": name }),
        Ok(Item::Pin { at, name }) => json!({ "kind": "pin", "at": point(at), "name": name }),
        Ok(Item::Graphic(Geometry::Label { at, text })) => json!({ "kind": "text", "at": point(at), "text": text }),
        Ok(Item::Graphic(_)) => json!({ "kind": "graphic" }),
        Err(refusal) => json!({ "kind": "unreadable", "layer": shape.layer.0, "reason": refusal.to_string() }),
    };
    entry["id"] = json!(shape.id.0);
    entry
}

fn port_json(port: &Port) -> Value {
    json!({ "id": port.id.0, "name": port.name, "direction": direction_name(port.direction) })
}

/// A label or a dot that does nothing.
fn loose_json(loose: &Loose) -> Value {
    json!({ "id": loose.shape.0, "at": [loose.at.x, loose.at.y], "reason": loose.reason.to_string() })
}

/// The most characters of a refusal or a violation that is a part of a report.
const IN_A_REPORT: usize = 1000;
/// The most characters of the reason why a command was refused. It is all that the command prints, and the
/// refusal of a wire has a reason for each bend.
const ALONE: usize = 4000;

/// A refusal or a violation can quote names from the design, which can be long or many.
fn bounded(text: &str, length: usize) -> String {
    match text.char_indices().nth(length) {
        Some((end, _)) => format!("{}...", &text[..end]),
        None => text.to_owned(),
    }
}

/// The refusal of a command, with a reason that is not too long to read.
pub(crate) fn bounded_refusal(mut refusal: Refusal) -> Refusal {
    if let Refusal::Unsupported { reason, .. }
    | Refusal::Invalid { reason, .. }
    | Refusal::Conflict { reason, .. }
    | Refusal::Io { reason, .. }
    | Refusal::Tool { reason, .. } = &mut refusal
    {
        *reason = bounded(reason, ALONE);
    }
    refusal
}

fn devices(session: &Session) -> BTreeMap<&str, Device> {
    let declared = session.technology().map(|technology| technology.devices.as_slice()).unwrap_or_default();
    declared.iter().map(|device| (device.name.as_str(), Device::from_pdk(device))).collect()
}

/// What an action did, up to the name of the cell.
fn title(action: &SchematicAction) -> String {
    let count = |number: usize| if number == 1 { "1 object".to_owned() } else { format!("{number} objects") };
    match action {
        SchematicAction::Create => "Created the schematic of".to_owned(),
        SchematicAction::Device { name, device, .. } => format!("Placed device {} of {} in", quoted(name), quoted(device)),
        SchematicAction::Place { name, master, .. } => format!("Placed instance {} of {} in", quoted(name), quoted(master)),
        SchematicAction::Move { name, .. } => format!("Moved {} in", quoted(name)),
        SchematicAction::Set { name, .. } => format!("Set the parameters of {} in", quoted(name)),
        SchematicAction::Wire { .. } => "Drew a wire in".to_owned(),
        SchematicAction::Label { name, .. } => format!("Added label {} in", quoted(name)),
        SchematicAction::Junction { .. } => "Added a junction in".to_owned(),
        SchematicAction::Port { name, .. } => format!("Added port {} in", quoted(name)),
        SchematicAction::Remove { instances, ports, shapes } => format!("Removed {} from", count(instances.len() + ports.len() + shapes.len())),
        SchematicAction::Symbol { .. } => "Drew the symbol of".to_owned(),
        SchematicAction::List | SchematicAction::Erc | SchematicAction::Netlist { .. } => "Read the schematic of".to_owned(),
    }
}

/// The word for an action on the command line.
fn action_name(action: &SchematicAction) -> &'static str {
    match action {
        SchematicAction::Create => "create",
        SchematicAction::Device { .. } => "device",
        SchematicAction::Place { .. } => "place",
        SchematicAction::Move { .. } => "move",
        SchematicAction::Set { .. } => "set",
        SchematicAction::Wire { .. } => "wire",
        SchematicAction::Label { .. } => "label",
        SchematicAction::Junction { .. } => "junction",
        SchematicAction::Port { .. } => "port",
        SchematicAction::Remove { .. } => "remove",
        SchematicAction::Symbol { .. } => "symbol",
        SchematicAction::List => "list",
        SchematicAction::Erc => "erc",
        SchematicAction::Netlist { .. } => "netlist",
    }
}

/// The design before an edit.
pub(super) struct Before {
    pub(super) database: Database,
    /// Absent if the schematic is new or could not be read.
    pub(super) nets: Option<Nets>,
}

/// The nets that an edit was about: those with a new object or a pin of `part`, and what is left of a net
/// that lost an object.
fn edited_nets<'n>(before: Option<&Nets>, now: &'n Nets, created: &BTreeSet<u64>, part: Option<InstanceId>) -> Vec<&'n SchematicNet> {
    // One counter numbers the objects of all kinds.
    fn others(net: &SchematicNet) -> impl Iterator<Item = u64> {
        net.ports.iter().map(|port| port.0).chain(net.shapes.iter().map(|shape| shape.0))
    }
    let kept_pins: BTreeSet<&PinRef> = now.nets.iter().flat_map(|net| &net.pins).map(|pin| &pin.pin).collect();
    let kept: BTreeSet<u64> = now.nets.iter().flat_map(others).collect();
    let cut = before.into_iter().flat_map(|before| &before.nets);
    let cut = cut.filter(|net| net.pins.iter().any(|pin| !kept_pins.contains(&pin.pin)) || others(net).any(|id| !kept.contains(&id)));
    let (mut cut_pins, mut cut_others) = (BTreeSet::new(), created.clone());
    for net in cut {
        cut_pins.extend(net.pins.iter().map(|pin| &pin.pin));
        cut_others.extend(others(net));
    }
    let is_edited = |net: &&SchematicNet| {
        let of_part = |pin: &PinRef| Some(pin.instance) == part || created.contains(&pin.instance.0) || cut_pins.contains(pin);
        net.pins.iter().any(|pin| of_part(&pin.pin)) || others(net).any(|id| cut_others.contains(&id))
    };
    now.nets.iter().filter(is_edited).collect()
}

/// What an edit changed. The session is saved already.
pub(super) fn edit(session: &Session, before: &Before, request: &SchematicRequest, part: Option<InstanceId>) -> Result<String> {
    let SchematicRequest { library, cell, action, json, .. } = request;
    let database = session.database()?;
    let revision = database.revision()?;
    let view = session.find_schematic(library, cell)?;
    let devices = devices(session);
    let sheet = Sheet { database, library, cell, view, devices: &devices };
    // The symbol is another view of the cell.
    let edited = if matches!(action, SchematicAction::Symbol { .. }) { ViewKind::Symbol } else { ViewKind::Schematic };
    let edited = database.find_view(database.view(view)?.cell, edited)?.unwrap_or(view);
    let now = database.view(edited)?;
    let is_empty = before.database.view(edited).is_err();
    let old = if is_empty { None } else { Some(before.database.view(edited)?) };
    let created: Vec<&Shape> = now.shapes.values().filter(|shape| old.is_none_or(|old| !old.shapes.contains_key(&shape.id))).collect();
    let placed: Vec<&Instance> =
        now.instances.values().filter(|placed| Some(placed.id) == part || old.is_none_or(|old| !old.instances.contains_key(&placed.id))).collect();
    let ports: Vec<_> = now.ports.values().filter(|port| old.is_none_or(|old| !old.ports.contains_key(&port.id))).collect();
    let removed: Vec<&Shape> = old.into_iter().flat_map(|old| old.shapes.values()).filter(|shape| !now.shapes.contains_key(&shape.id)).collect();
    let is_changed = before.database.revision()? != revision;

    let ids = created.iter().map(|shape| shape.id.0).chain(ports.iter().map(|port| port.id.0));
    let ids: BTreeSet<u64> = ids.chain(placed.iter().map(|placed| placed.id.0)).collect();
    // An unreadable schematic can be edited to repair it, and it has no nets until that is done.
    let nets = if edited == view { Some(session.schematic_nets(view)) } else { None };
    let touched = match &nets {
        Some(Ok(nets)) if is_changed || part.is_some() => edited_nets(before.nets.as_ref(), nets, &ids, part),
        _ => Vec::new(),
    };
    if *json {
        let mut lists = Lists { room: JSON_LISTS, left_out: BTreeMap::new() };
        let arrays = [
            ("nets", lists.array("nets", touched, |_, net| Ok(sheet.net_json(net).to_string()))?),
            ("instances", lists.array("instances", placed, |_, placed| Ok(sheet.instance_json(placed)?.to_string()))?),
            ("created_shapes", lists.array("created_shapes", created, |_, shape| Ok(shape_json(now.kind, shape).to_string()))?),
            ("removed_shapes", lists.array("removed_shapes", removed, |_, shape| Ok(shape_json(now.kind, shape).to_string()))?),
            ("created_ports", lists.array("created_ports", ports, |_, port| Ok(port_json(port).to_string()))?),
            ("ports", lists.array("ports", now.ports.values(), |_, port| Ok(json!(port.name).to_string()))?),
        ];
        let members = json!({
            "library": library,
            "cell": cell,
            "action": action_name(action),
            "changed": is_changed,
            "unreadable": nets.and_then(Result::err).map(|refusal| refusal.to_string()),
            "left_out": lists.left_out,
            "revision": revision.0,
        });
        return Ok(object(&members, &arrays));
    }

    let done = if is_changed { title(action) } else { "Nothing to change in".to_owned() };
    let mut lines = vec![format!("{done} {} at revision {}", sheet.of_cell(), revision.0)];
    let text = |shape: &&Shape| Ok(shape_text(now.kind, shape));
    if edited != view {
        // They were made in the order of the ports.
        let pins: Vec<&Shape> = now.shapes.values().filter(|shape| matches!(Item::from_shape(now.kind, shape), Ok(Item::Pin { .. }))).collect();
        section(&mut lines, "Symbol", &pins, text)?;
        return Ok(lines.join("\n"));
    }
    section(&mut lines, "Instances", &placed, |placed| sheet.instance_text(placed))?;
    section(&mut lines, "Added", &created, text)?;
    section(&mut lines, "Removed", &removed, text)?;
    let changes_ports = !ports.is_empty() || old.is_some_and(|old| old.ports.len() != now.ports.len());
    if changes_ports {
        lines.push(format!("Ports in netlist order: {}", sheet.port_order()?));
    }
    section(&mut lines, "Nets", &touched, |net| Ok(sheet.net_text(net)))?;
    if let Some(Err(refusal)) = &nets {
        lines.push(format!("The schematic still cannot be read: {}", bounded(&refusal.to_string(), IN_A_REPORT)));
    }
    Ok(lines.join("\n"))
}

/// Everything in a schematic, and whether all of it could be read.
pub(super) fn list(session: &Session, request: &SchematicRequest) -> Result<(String, bool)> {
    let SchematicRequest { library, cell, json, .. } = request;
    let database = session.database()?;
    let view_id = session.find_schematic(library, cell)?;
    let view = database.view(view_id)?;
    let devices = devices(session);
    let sheet = Sheet { database, library, cell, view: view_id, devices: &devices };
    let revision = database.revision()?.0;
    let read = session.schematic_nets(view_id);
    let nets = read.as_ref().map(|found| found.nets.as_slice()).unwrap_or_default();
    let loose = read.as_ref().map(|found| found.loose.as_slice()).unwrap_or_default();
    if *json {
        let mut lists = Lists { room: JSON_LISTS, left_out: BTreeMap::new() };
        let arrays = [
            ("instances", lists.array("instances", view.instances.values(), |_, placed| Ok(sheet.instance_json(placed)?.to_string()))?),
            ("nets", lists.array("nets", nets, |_, net| Ok(sheet.net_json(net).to_string()))?),
            ("shapes", lists.array("shapes", view.shapes.values(), |_, shape| Ok(shape_json(view.kind, shape).to_string()))?),
            ("ports", lists.array("ports", view.ports.values(), |_, port| Ok(port_json(port).to_string()))?),
            ("without_effect", lists.array("without_effect", loose, |_, loose| Ok(loose_json(loose).to_string()))?),
        ];
        let members = json!({
            "library": library,
            "cell": cell,
            "unreadable": read.as_ref().err().map(ToString::to_string),
            "counts": {
                "instances": view.instances.len(),
                "ports": view.ports.len(),
                "nets": read.as_ref().ok().map(|found| found.nets.len()),
                "shapes": view.shapes.len(),
            },
            "left_out": lists.left_out,
            "revision": revision,
        });
        return Ok((object(&members, &arrays), read.is_ok()));
    }

    let mut lines = vec![format!("Schematic of {} at revision {revision}", sheet.of_cell())];
    let known = if read.is_ok() { nets.len().to_string() } else { "unknown".to_owned() };
    lines.push(format!("{} instance(s), {} port(s), {known} net(s), {} shape(s)", view.instances.len(), view.ports.len(), view.shapes.len()));
    if let Err(refusal) = &read {
        lines.push(format!("The nets are unknown: {}", bounded(&refusal.to_string(), IN_A_REPORT)));
    }
    let mut pins_of: BTreeMap<InstanceId, Vec<(&PlacedPin, &SchematicNet)>> = BTreeMap::new();
    for net in nets {
        for pin in &net.pins {
            pins_of.entry(pin.pin.instance).or_default().push((pin, net));
        }
    }
    let on_net = |&(pin, net): &(&PlacedPin, &SchematicNet)| {
        // The list of nets has the other names.
        let net = match &net.name {
            NetName::Named(name) | NetName::Generated(name) => quoted(name),
            NetName::Conflict(names) => {
                let first = names.first().map(|name| quoted(name)).unwrap_or_default();
                format!("{first} and {} more names", names.len().saturating_sub(1))
            }
        };
        format!("{} at {} on {net}", plain(&pin.pin.pin), place(pin.at))
    };
    section(&mut lines, "Instances", &view.instances.values().collect::<Vec<_>>(), |placed| {
        let mut text = sheet.instance_text(placed)?;
        if let Some(pins) = pins_of.get(&placed.id) {
            text += &format!("\n    pins {}", some_of(pins.iter().map(on_net), pins.len()));
        }
        Ok(text)
    })?;
    section(&mut lines, "Ports in netlist order", &view.ports.values().collect::<Vec<_>>(), |port| {
        Ok(format!("{} (ID {}): {}", plain(&port.name), port.id.0, direction_name(port.direction)))
    })?;
    section(&mut lines, "Nets", nets, |net| Ok(sheet.net_text(net)))?;
    // What stops the schematic from being read comes first, so that it is among those that are listed.
    let mut shapes: Vec<&Shape> = view.shapes.values().collect();
    shapes.sort_by_cached_key(|shape| Item::from_shape(view.kind, shape).is_ok());
    section(&mut lines, "Shapes", &shapes, |shape| Ok(shape_text(view.kind, shape)))?;
    section(&mut lines, "Labels and dots that do nothing", loose, |loose| {
        Ok(format!("ID {} at {}: {}", loose.shape.0, place(loose.at), loose.reason))
    })?;
    Ok((lines.join("\n"), read.is_ok()))
}

fn status_name(status: ErcStatus) -> &'static str {
    match status {
        ErcStatus::NotVerified => "not_verified",
        ErcStatus::Failed => "failed",
        ErcStatus::PassedCheckedRules => "passed_checked_rules",
    }
}

/// The names of the library and the cell with this ID.
fn cell_names(database: &Database, cell: CellId) -> Result<(&str, &str)> {
    let cell = database.cell(cell)?;
    Ok((&database.library(cell.library)?.name, &cell.name))
}

/// Each violation with the view it is in.
fn violations(erc: &SchematicErc) -> Vec<(ViewId, &ErcViolation)> {
    erc.found.reports.iter().flat_map(|report| report.violations.iter().map(|violation| (report.view, violation))).collect()
}

/// The verdict of a check, what is wrong, and what was not looked at.
pub(crate) fn erc_lines(database: &Database, erc: &SchematicErc) -> Result<Vec<String>> {
    let found = &erc.found;
    let violations = violations(erc);
    let mut lines = vec![match found.status() {
        ErcStatus::NotVerified => "ERC not verified: a schematic is empty or missing".to_owned(),
        ErcStatus::Failed => format!("ERC failed: {} violation(s) in {} schematic(s)", violations.len(), found.reports.len()),
        ErcStatus::PassedCheckedRules => format!("ERC passed the checked rules in {} schematic(s)", found.reports.len()),
    }];
    let no_devices = BTreeMap::new();
    section(&mut lines, "Violations", &violations, |&(view, violation)| {
        let (library, cell) = cell_names(database, database.view(view)?.cell)?;
        let sheet = Sheet { database, library, cell, view, devices: &no_devices };
        let shapes = &database.view(view)?.shapes;
        let object = |object: &ErcObject| match object {
            ErcObject::Shape(id) => shapes.get(id).map_or_else(String::new, |shape| shape_text(ViewKind::Schematic, shape)),
            ErcObject::Instance(id) => format!("instance {}", sheet.instance_name(*id)),
            ErcObject::Pin(pin) => format!("pin {}", sheet.pin(pin)),
            ErcObject::Port(id) => format!("port {}", plain(sheet.port_name(*id))),
        };
        let at = violation.at.map(|at| format!(" at {}", place(at))).unwrap_or_default();
        let objects = some_of(violation.objects.iter().map(object), violation.objects.len());
        Ok(format!("{} in cell {}{at}: {}: {objects}", violation.rule.id(), quoted(cell), bounded(&violation.message, IN_A_REPORT)))
    })?;
    let named = |&cell: &CellId| cell_names(database, cell).map(|(library, cell)| format!("{} of library {}", quoted(cell), quoted(library)));
    section(&mut lines, "Schematics without any instance", &found.empty, named)?;
    section(&mut lines, "Placed cells that have no schematic and are not devices of the PDK", &found.undrawn, named)?;
    lines.push(ERC_SCOPE.to_owned());
    Ok(lines)
}

pub(crate) fn erc_json(database: &Database, lists: &mut Lists, erc: &SchematicErc) -> Result<String> {
    let found = &erc.found;
    let violation = |_: &mut Lists, (view, violation): (ViewId, &ErcViolation)| {
        let (library, cell) = cell_names(database, database.view(view)?.cell)?;
        let view = database.view(view)?;
        let instance_name = |id: InstanceId| view.instances.get(&id).map(|instance| &instance.name);
        let objects = violation.objects.iter().map(|object| match object {
            ErcObject::Shape(id) => view.shapes.get(id).map(|shape| shape_json(ViewKind::Schematic, shape)).unwrap_or_default(),
            ErcObject::Instance(id) => json!({ "kind": "instance", "id": id.0, "name": instance_name(*id) }),
            ErcObject::Pin(pin) => json!({ "kind": "pin", "instance": instance_name(pin.instance), "pin": pin.pin }),
            ErcObject::Port(id) => json!({ "kind": "port", "id": id.0, "name": view.ports.get(id).map(|port| &port.name) }),
        });
        let entry = json!({
            "rule": violation.rule.id(),
            "library": library,
            "cell": cell,
            "at": violation.at.map(|at| [at.x, at.y]),
            "message": violation.message,
            "objects": objects.collect::<Vec<_>>(),
        });
        Ok(entry.to_string())
    };
    let named =
        |_: &mut Lists, &cell: &CellId| cell_names(database, cell).map(|(library, cell)| json!({ "library": library, "cell": cell }).to_string());
    let checked = |_: &mut Lists, view: ViewId| {
        let (library, cell) = cell_names(database, database.view(view)?.cell)?;
        Ok(json!({ "library": library, "cell": cell }).to_string())
    };
    let violations = violations(erc);
    let count = violations.len();
    let arrays = [
        ("violations", lists.array("violations", violations, violation)?),
        ("schematics", lists.array("schematics", found.reports.iter().map(|report| report.view), checked)?),
        ("without_instances", lists.array("without_instances", &found.empty, named)?),
        ("without_schematic", lists.array("without_schematic", &found.undrawn, named)?),
    ];
    let rules: BTreeSet<&str> = found.reports.iter().flat_map(|report| &report.checked).map(|rule| rule.id()).collect();
    let members = json!({
        "status": status_name(found.status()),
        "violation_count": count,
        "checked_rules": rules,
        "not_checked": ERC_SCOPE,
    });
    Ok(object(&members, &arrays))
}

fn provenance_lines(erc: &SchematicErc) -> [String; 2] {
    let (lock, provenance) = (&erc.provenance.pdk, &erc.provenance);
    [format!("Technology {} {} (SHA-256 {})", lock.name, lock.version, lock.sha256), format!("Tool {} {}", provenance.tool, provenance.tool_version)]
}

/// The members that name what a result came from.
fn provenance_json(erc: &SchematicErc, request: &SchematicRequest, left_out: &BTreeMap<&'static str, usize>) -> Value {
    let provenance = &erc.provenance;
    json!({
        "library": request.library,
        "cell": request.cell,
        "left_out": left_out,
        "revision": provenance.revision.0,
        "technology": provenance.pdk,
        "tool": { "name": provenance.tool, "version": provenance.tool_version },
    })
}

/// The check of a schematic and those under it, and whether all passed.
pub(super) fn erc(session: &Session, request: &SchematicRequest) -> Result<(String, bool)> {
    let database = session.database()?;
    let erc = session.run_erc(session.find_schematic(&request.library, &request.cell)?)?;
    let passed = erc.found.status() == ErcStatus::PassedCheckedRules;
    if request.json {
        let mut lists = Lists { room: JSON_LISTS, left_out: BTreeMap::new() };
        let found = erc_json(database, &mut lists, &erc)?;
        return Ok((object(&provenance_json(&erc, request, &lists.left_out), &[("erc", found)]), passed));
    }
    let revision = erc.provenance.revision.0;
    let mut lines = vec![format!("ERC of cell {} of library {} at revision {revision}", quoted(&request.cell), quoted(&request.library))];
    lines.extend(erc_lines(database, &erc)?);
    let rules: BTreeSet<&str> = erc.found.reports.iter().flat_map(|report| &report.checked).map(|rule| rule.id()).collect();
    lines.push(format!("Checked rules {}", rules.into_iter().collect::<Vec<_>>().join(", ")));
    lines.extend(provenance_lines(&erc));
    Ok((lines.join("\n"), passed))
}

/// Write a netlist, and say what is in it and whether the check passed.
pub(super) fn netlist(session: &Session, request: &SchematicRequest, file: &Path) -> Result<(String, bool)> {
    let database = session.database()?;
    let written = session.export_netlist_file(session.find_schematic(&request.library, &request.cell)?, file)?;
    let (erc, netlist) = (&written.erc, &written.netlist);
    let passed = erc.found.status() == ErcStatus::PassedCheckedRules;
    let ports = netlist.subcircuits.iter().find(|found| found.name == request.cell).map(|found| found.ports.as_slice()).unwrap_or_default();
    let defined: BTreeSet<&str> = netlist.subcircuits.iter().map(|found| found.name.as_str()).collect();
    let used = netlist.subcircuits.iter().flat_map(|found| {
        let models = found.devices.iter().filter_map(|device| device.model.as_deref());
        models.chain(found.instances.iter().map(|instance| instance.subcircuit.as_str()).filter(|name| !defined.contains(name)))
    });
    let models: BTreeSet<&str> = used.collect();
    if request.json {
        let mut lists = Lists { room: JSON_LISTS, left_out: BTreeMap::new() };
        let found = erc_json(database, &mut lists, erc)?;
        let mut members = provenance_json(erc, request, &lists.left_out);
        members["file"] = json!(file.to_str());
        members["bytes"] = json!(written.text.len());
        members["ports"] = json!(ports);
        members["subcircuits"] = json!(netlist.subcircuits.iter().map(|found| &found.name).collect::<Vec<_>>());
        members["models_needed"] = json!(models);
        return Ok((object(&members, &[("erc", found)]), passed));
    }
    let names = |names: &mut dyn Iterator<Item = &str>, total| if total == 0 { "none".to_owned() } else { some_of(names.map(plain), total) };
    let revision = erc.provenance.revision.0;
    let mut lines = vec![
        format!(
            "Wrote the netlist of cell {} of library {} at revision {revision} to {}",
            quoted(&request.cell),
            quoted(&request.library),
            file.display()
        ),
        format!("Ports in order: {}", names(&mut ports.iter().map(String::as_str), ports.len())),
        format!("The file only defines {} subcircuit(s). It has no models, sources or analyses", netlist.subcircuits.len()),
        format!("Models to load from the PDK: {}", names(&mut models.iter().copied(), models.len())),
    ];
    lines.extend(erc_lines(database, erc)?);
    lines.extend(provenance_lines(erc));
    Ok((lines.join("\n"), passed))
}
