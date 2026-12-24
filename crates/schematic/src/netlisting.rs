//! A schematic hierarchy to a netlist.

use std::collections::{BTreeMap, BTreeSet, HashMap};

use siliconcraft_database::{CellId, CellView, Database, Instance, InstanceId, ViewKind};
use siliconcraft_netlist::{DeviceInstance, Dialect, Netlist, Subcircuit, SubcircuitInstance, is_ground, parse_spice_number, write};

use crate::item::check_name;
use crate::naming::{NamedCell, NetlistNames};
use crate::nets::{Source, Sources, trace};
use crate::read::{Masters, Sheet};
use crate::{ErcObject, MAX_CONNECTIONS, MAX_PINS_PER_VIEW, Nets, Refusal, Result, Symbol, folded, locate, place};

const WHAT: &str = "schematic::to_netlist";

/// The SPICE element a device is written as.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Element {
    /// Drain, gate, source, bulk.
    M,
    /// Collector, base, emitter and, if there are four, substrate.
    Q,
    R,
    C,
    /// Anode, cathode.
    D,
    L,
}

impl Element {
    const fn letter(self) -> char {
        match self {
            Self::M => 'M',
            Self::Q => 'Q',
            Self::R => 'R',
            Self::C => 'C',
            Self::D => 'D',
            Self::L => 'L',
        }
    }
}

/// The netlist line for a device.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DeviceLine {
    /// `M`, `Q` and `D` need a model and take no value. `R`, `C` and `L` need a model or a value.
    Element {
        element: Element,
        model: Option<String>,
        /// The instance parameter written by position, without its name. Every instance must set it.
        value: Option<String>,
    },
    /// An `X` line for a subcircuit that the model library defines.
    Subcircuit { name: String },
}

/// A parameter that instances of a device may set.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DeviceParameter {
    pub name: String,
    /// Whether an instance that does not set it is refused. The netlist leaves out one that is not
    /// required and not set, and the model then uses its default.
    pub required: bool,
}

/// How a cell without a schematic is written: the netlist side of a PDK device. A design does not
/// store it, so it always comes from the PDK version in use.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Device {
    /// The exact name of the cell, which is the name of the PDK device.
    pub cell: String,
    pub line: DeviceLine,
    /// The pins of the symbol, in netlist order.
    pub terminals: Vec<String>,
    /// Written as `name=value`, in this order.
    pub parameters: Vec<DeviceParameter>,
}

/// The letter of a line that uses a subcircuit.
pub(crate) const CIRCUIT_LETTER: char = 'X';

impl Device {
    /// The letter that the name of its line starts with.
    pub(crate) fn letter(&self) -> char {
        match &self.line {
            DeviceLine::Element { element, .. } => element.letter(),
            DeviceLine::Subcircuit { .. } => CIRCUIT_LETTER,
        }
    }
}

/// The netlist of a cell's schematic and every schematic under it. `devices` says how to write the
/// placed cells that have no schematic.
///
/// # Result
///
/// - One subcircuit for each cell with a schematic, after the subcircuits it uses. Its name is the cell
///   name and its ports are those of the schematic, in the order they were made.
/// - One line for each instance. In a subcircuit the element lines come first and then the `X` lines,
///   because [`Subcircuit`] has a list of each. Both lists are in the order the instances were placed.
/// - The name of a line is the instance name, with the element letter put before it unless it starts with
///   that letter: `M1` on an `X` line is `XM1`.
/// - Every pin appears. One that connects to nothing is on a net of its own, with the name
///   [`nets`](crate::nets()) generates. Nets with no pin and no port are left out.
/// - The title is the name of the top cell, because some tools skip a blank first line. CDL has no
///   title, so clear it before writing CDL.
///
/// The model library is not in the result, and neither are sources. The netlist can be written in
/// [`Spice3`](Dialect::Spice3) and [`Ngspice`](Dialect::Ngspice).
///
/// # Refusals
///
/// Each names the cell and the object, except the limit on the whole hierarchy.
///
/// - A view that [`nets`](crate::nets()) refuses, a net with two names, and a label or dot that does
///   nothing. Other rules of [`erc`](crate::erc()) are not checked here: run it too.
/// - A net with a name of the ground, which [`is_ground`] tells: `0`, or `gnd` in any case. And names that differ only in case, among the nets or the element names of
///   one cell or among the subcircuits.
/// - A cell whose name is outside the rule in the crate documentation.
/// - A cell that has neither a schematic nor an entry in `devices`, or both; a cell with two entries; and a
///   top cell without a schematic.
/// - An entry that cannot give a line, such as a transistor without a model or a name SPICE cannot
///   read, and one for a library subcircuit that has the name of a cell in the result.
/// - A schematic with no instances, because its empty subcircuit would look finished.
/// - A symbol whose pins are not exactly the ports of the cell's schematic, or the terminals of its
///   device.
/// - A parameter that is missing or not declared, and any parameter for a cell with a schematic, because
///   such cells declare none.
/// - A value that is not a plain SPICE number, expressions included, or that SPICE and SI read
///   differently: `1M`, `5P` and `10F` are milli, pico and femto in SPICE. `K` and `m` are accepted and are
///   always kilo and milli, so `10K` is not ten kelvin and `1m` is not a metre. `3mil` is refused on a device that
///   becomes an instance of a subcircuit, because ngspice 42 reads it as milli there.
/// - More than [`MAX_PINS_PER_VIEW`] pins in one view or [`MAX_CONNECTIONS`] in all.
pub fn to_netlist(database: &Database, top: CellId, devices: &[Device]) -> Result<Netlist> {
    to_netlist_with_names(database, top, devices).map(|(netlist, _)| netlist)
}

/// The netlist of [`to_netlist`], and which drawn object each name in it stands for after flattening. The refusals are
/// the same.
pub fn to_netlist_with_names(database: &Database, top: CellId, devices: &[Device]) -> Result<(Netlist, NetlistNames)> {
    to_netlist_within(database, top, devices, MAX_CONNECTIONS)
}

fn to_netlist_within(database: &Database, top: CellId, devices: &[Device], limit: usize) -> Result<(Netlist, NetlistNames)> {
    let cells = Cells::read(database, top, devices, limit)?;
    let mut masters = cells.masters;
    let mut subcircuits = Vec::with_capacity(cells.circuits.len());
    let mut named = Vec::with_capacity(cells.circuits.len());
    let numbers: HashMap<CellId, usize> = cells.circuits.iter().zip(0..).map(|((_, view), number)| (view.cell, number)).collect();
    for &(name, view) in &cells.circuits {
        let circuit = Sheet::read(database, view.id, &mut masters, MAX_PINS_PER_VIEW, WHAT).and_then(|sheet| {
            let nets = trace(&sheet, database.revision()?);
            subcircuit(name, &sheet, &nets, &cells.kinds, &numbers)
        });
        let (circuit, names) = circuit.map_err(|refusal| locate(refusal, format_args!("cell {name:?}")))?;
        subcircuits.push(circuit);
        named.push(names);
    }
    let netlist = Netlist { title: database.cell(top)?.name.clone(), subcircuits, ..Netlist::default() };
    for dialect in [Dialect::Spice3, Dialect::Ngspice] {
        write(&netlist, dialect).map_err(|refusal| match refusal {
            Refusal::Unsupported { reason, .. } => Refusal::unsupported(WHAT, reason),
            Refusal::Invalid { reason, .. } => Refusal::invalid(WHAT, reason),
            other => other,
        })?;
    }
    Ok((netlist, NetlistNames::new(named)))
}

/// What a placed cell becomes.
enum Kind<'a> {
    /// A subcircuit of the result, with its ports in order.
    Circuit(&'a str, Vec<&'a str>),
    Device(&'a Device),
}

/// The cells under a top cell, checked against each other.
struct Cells<'a> {
    /// The cells with a schematic, each after those it places.
    circuits: Vec<(&'a str, &'a CellView)>,
    kinds: HashMap<CellId, Kind<'a>>,
    masters: Masters,
}

/// The name of the line of an instance, which starts with the letter of its element.
pub(crate) fn element_name(letter: char, instance: &str) -> String {
    if instance.starts_with([letter, letter.to_ascii_lowercase()]) { instance.to_owned() } else { format!("{letter}{instance}") }
}

/// Why two instances cannot be in one netlist, each with the name of its line.
pub(crate) fn one_element((first, first_line): (&str, &str), (second, second_line): (&str, &str)) -> String {
    format!("instances {first:?} and {second:?} would be elements {first_line:?} and {second_line:?}, one name in SPICE")
}

impl<'a> Cells<'a> {
    fn read(database: &'a Database, top: CellId, devices: &'a [Device], limit: usize) -> Result<Self> {
        let mut table = HashMap::new();
        for device in devices {
            if table.insert(device.cell.as_str(), device).is_some() {
                return Err(Refusal::invalid(WHAT, format!("the device table has {:?} twice", device.cell)));
            }
        }
        let Some(view) = database.find_view(top, ViewKind::Schematic)? else {
            let reason = format!("cell {:?} has no schematic, so it cannot be the top of a netlist", database.cell(top)?.name);
            return Err(Refusal::invalid(WHAT, reason));
        };

        let mut cells = Self { circuits: Vec::new(), kinds: HashMap::new(), masters: Masters::default() };
        let mut connections = 0_usize;
        let mut subcircuits: HashMap<String, (CellId, &str)> = HashMap::new();
        // Reversed, the hierarchy has every cell after the cells inside it.
        let order: Vec<CellId> = database.hierarchy(view)?.into_iter().rev().map(|(cell, _)| cell).collect();
        for &id in &order {
            let name = database.cell(id)?.name.as_str();
            check_name(name, WHAT).map_err(|refusal| locate(refusal, format_args!("{id:?}")))?;
            let kind = match (database.find_view(id, ViewKind::Schematic)?, table.get(name)) {
                (None, Some(device)) => {
                    check_device(device).map_err(|refusal| locate(refusal, format_args!("device {name:?}")))?;
                    Kind::Device(device)
                }
                (Some(view), None) => {
                    let view = database.view(view)?;
                    if view.instances.is_empty() {
                        return Err(Refusal::invalid(WHAT, format!("the schematic of cell {name:?} has no instances")));
                    }
                    if let Some((other, spelling)) = subcircuits.insert(folded(name), (id, name)) {
                        let reason = format!("cells {spelling:?} ({other:?}) and {name:?} ({id:?}) would be subcircuits with one name in SPICE");
                        return Err(Refusal::invalid(WHAT, reason));
                    }
                    let count = cells.masters.read(database, view, WHAT).map_err(|refusal| locate(refusal, format_args!("cell {name:?}")))?;
                    connections = connections.saturating_add(count);
                    cells.circuits.push((name, view));
                    Kind::Circuit(name, view.ports.values().map(|port| port.name.as_str()).collect())
                }
                (Some(_), Some(_)) => {
                    return Err(Refusal::invalid(WHAT, format!("cell {name:?} has a schematic and is in the device table, so it could be either")));
                }
                (None, None) => {
                    return Err(Refusal::invalid(WHAT, format!("cell {name:?} has no schematic and is not in the device table")));
                }
            };
            cells.kinds.insert(id, kind);
        }
        if connections > limit {
            return Err(Refusal::unsupported(WHAT, format!("the hierarchy has {connections} instance pins, more than the limit of {limit}")));
        }

        for id in order {
            let name = database.cell(id)?.name.as_str();
            if let Some(Kind::Device(Device { line: DeviceLine::Subcircuit { name: library }, .. })) = cells.kinds.get(&id)
                && let Some((other, spelling)) = subcircuits.get(&folded(library))
            {
                let reason =
                    format!("device {name:?} uses subcircuit {library:?} of the model library, and cell {spelling:?} ({other:?}) has that name");
                return Err(Refusal::invalid(WHAT, reason));
            }
            // Only the top cell can be without a symbol here.
            if let (Some(kind), Some(symbol)) = (cells.kinds.get(&id), cells.masters.symbol(id)) {
                check_pins(name, symbol, kind)?;
            }
        }
        Ok(cells)
    }
}

/// Check what the table says about a device before any instance uses it.
fn check_device(device: &Device) -> Result<()> {
    let refuse = |reason: String| Err(Refusal::invalid(WHAT, reason));
    let mut terminals = BTreeSet::new();
    if let Some(name) = device.terminals.iter().find(|name| !terminals.insert(name.as_str())) {
        return refuse(format!("it has terminal {name:?} twice"));
    }
    let mut parameters = BTreeSet::new();
    if let Some(parameter) = device.parameters.iter().find(|parameter| !parameters.insert(folded(&parameter.name))) {
        return refuse(format!("it has parameter {:?} twice, ignoring case", parameter.name));
    }
    let DeviceLine::Element { element, model, value } = &device.line else {
        return Ok(());
    };
    let letter = element.letter();
    let allowed: &[usize] = match element {
        Element::M => &[4],
        Element::Q => &[3, 4],
        Element::R | Element::C | Element::D | Element::L => &[2],
    };
    if !allowed.contains(&device.terminals.len()) {
        return refuse(format!("{letter} elements have {allowed:?} terminals, and the table gives {:?}", device.terminals));
    }
    let passive = matches!(element, Element::R | Element::C | Element::L);
    match (model, value) {
        (None, _) if !passive => refuse(format!("{letter} elements need a model")),
        (_, Some(value)) if !passive => refuse(format!("{letter} elements take no value by position, and the table gives {value:?}")),
        (None, None) => refuse(format!("{letter} elements need a model or a value")),
        (_, Some(value)) if parameters.contains(&folded(value)) => refuse(format!("parameter {value:?} would be written by position and by name")),
        _ => Ok(()),
    }
}

/// The pins of a symbol must be the ports or terminals behind it, whatever order they are in.
fn check_pins(cell: &str, symbol: &Symbol, kind: &Kind<'_>) -> Result<()> {
    let (wanted, source): (BTreeSet<&str>, _) = match kind {
        Kind::Circuit(_, ports) => (ports.iter().copied().collect(), "ports of its schematic"),
        Kind::Device(device) => (device.terminals.iter().map(String::as_str).collect(), "terminals of the device"),
    };
    let pins: BTreeSet<&str> = symbol.pins.iter().map(|pin| pin.name.as_str()).collect();
    if pins == wanted {
        return Ok(());
    }
    let extra: Vec<_> = pins.difference(&wanted).collect();
    let missing: Vec<_> = wanted.difference(&pins).collect();
    let reason = format!("the symbol of cell {cell:?} does not have the {source}: pins too many {extra:?}, missing {missing:?}");
    Err(Refusal::invalid(WHAT, reason))
}

/// The subcircuit of a cell, with the names in it. `numbers` has the position of each cell with a schematic.
fn subcircuit(
    name: &str,
    sheet: &Sheet<'_>,
    nets: &Nets,
    kinds: &HashMap<CellId, Kind<'_>>,
    numbers: &HashMap<CellId, usize>,
) -> Result<(Subcircuit, NamedCell)> {
    let net_of_pin = name_pins(sheet, nets)?;
    let net_of = |instance: &Instance, pin: &str| -> Result<String> {
        let net = net_of_pin.get(&(instance.id, pin)).copied().map(str::to_owned);
        net.ok_or_else(|| Refusal::invalid(WHAT, format!("instance {:?} has no pin {pin:?}", instance.name)))
    };
    let mut circuit =
        Subcircuit { name: name.to_owned(), ports: sheet.view.ports.values().map(|port| port.name.clone()).collect(), ..Subcircuit::default() };
    let mut names = NamedCell::new(circuit.ports.iter().cloned(), nets.nets.iter().filter_map(|net| net.name.single().map(str::to_owned)));
    let mut elements: HashMap<String, (&str, String)> = HashMap::new();
    for instance in sheet.view.instances.values() {
        let Some(kind) = kinds.get(&instance.master) else {
            return Err(Refusal::invalid(WHAT, format!("instance {:?} places {:?}, which is not in the hierarchy", instance.name, instance.master)));
        };
        let letter = match kind {
            Kind::Device(device) => device.letter(),
            Kind::Circuit(..) => CIRCUIT_LETTER,
        };
        let element = element_name(letter, &instance.name);
        if let Some((other, spelling)) = elements.insert(folded(&element), (&instance.name, element.clone())) {
            return Err(Refusal::invalid(WHAT, one_element((other, &spelling), (&instance.name, &element))));
        }
        match kind {
            Kind::Circuit(subcircuit, ports) => {
                if let Some((parameter, _)) = instance.parameters.first() {
                    let reason = format!("instance {:?} sets parameter {parameter:?}, and cell {subcircuit:?} declares none", instance.name);
                    return Err(Refusal::invalid(WHAT, reason));
                }
                let connections = ports.iter().map(|port| net_of(instance, port)).collect::<Result<Vec<_>>>()?;
                let number = numbers.get(&instance.master).copied();
                let number = number.ok_or_else(|| Refusal::invalid(WHAT, format!("cell {subcircuit:?} does not come before {name:?}")))?;
                names.add_circuit(instance.id, element.clone(), number, connections.clone());
                circuit.instances.push(SubcircuitInstance {
                    name: element,
                    subcircuit: (*subcircuit).to_owned(),
                    connections,
                    parameters: Vec::new(),
                });
            }
            Kind::Device(device) => {
                let nets = device.terminals.iter().map(|terminal| net_of(instance, terminal)).collect::<Result<_>>()?;
                let (value, parameters) =
                    device_parameters(device, instance).map_err(|refusal| locate(refusal, format_args!("instance {:?}", instance.name)))?;
                match &device.line {
                    DeviceLine::Element { model, .. } => {
                        names.add_element(instance.id, element.clone(), letter);
                        circuit.devices.push(DeviceInstance {
                            name: element,
                            element: letter,
                            terminals: nets,
                            value,
                            model: model.clone(),
                            parameters,
                            stimulus: None,
                        });
                    }
                    DeviceLine::Subcircuit { name } => {
                        names.add_library(instance.id, element.clone());
                        circuit.instances.push(SubcircuitInstance { name: element, subcircuit: name.clone(), connections: nets, parameters });
                    }
                }
            }
        }
    }
    Ok((circuit, names))
}

/// The net name of every pin, after refusing whatever leaves one uncertain.
fn name_pins<'n>(sheet: &Sheet<'_>, nets: &'n Nets) -> Result<HashMap<(InstanceId, &'n str), &'n str>> {
    if let Some(loose) = nets.loose.first() {
        return Err(Refusal::invalid(WHAT, format!("{:?} at {}: {}", loose.shape, place(loose.at), loose.reason)));
    }
    let sources = Sources::new(sheet, nets);
    let mut spellings: HashMap<String, (&str, String)> = HashMap::new();
    let mut pins = HashMap::with_capacity(sheet.pins.len());
    for net in &nets.nets {
        let origins: Vec<(&str, String)> = sources.names(net).into_iter().map(|source| (source.name, origin(&source))).collect();
        let Some(name) = net.name.single() else {
            let names: Vec<_> = origins.iter().map(|(name, origin)| format!("{name:?} from {origin}")).collect();
            return Err(Refusal::invalid(WHAT, format!("one net has {} names: {}", names.len(), names.join(", "))));
        };
        for (name, origin) in origins {
            if is_ground(name) {
                let reason =
                    format!("net {name:?} from {origin} is the ground of every cell to a simulator; use a port with another name, such as VSS");
                return Err(Refusal::unsupported(WHAT, reason));
            }
            if let Some((other, first)) = spellings.insert(folded(name), (name, origin.clone())) {
                return Err(Refusal::invalid(WHAT, format!("nets {other:?} from {first} and {name:?} from {origin} are one net in SPICE")));
            }
        }
        pins.extend(net.pins.iter().map(|pin| ((pin.pin.instance, pin.pin.pin.as_str()), name)));
    }
    Ok(pins)
}

/// Where a net name comes from, for a refusal.
fn origin(source: &Source<'_>) -> String {
    let object = match &source.object {
        Some(ErcObject::Shape(id)) => format!("{id:?}"),
        Some(ErcObject::Instance(id)) => format!("{id:?}"),
        Some(ErcObject::Port(id)) => format!("{id:?}"),
        Some(ErcObject::Pin(pin)) => format!("pin {:?} of {:?}", pin.pin, pin.instance),
        None => "the drawing".to_owned(),
    };
    source.at.map_or(object.clone(), |at| format!("{object} at {}", place(at)))
}

/// The value by position and the parameters by name.
type Parameters = (Option<String>, Vec<(String, String)>);

fn device_parameters(device: &Device, instance: &Instance) -> Result<Parameters> {
    let mut set: BTreeMap<&str, &str> = instance.parameters.iter().map(|(name, value)| (name.as_str(), value.as_str())).collect();
    let mut take = |name: &str, required: bool| match set.remove(name) {
        Some(value) => check_value(value, &device.line, WHAT)
            .map(|()| Some(value.to_owned()))
            .map_err(|refusal| locate(refusal, format_args!("parameter {name:?}"))),
        None if required => Err(Refusal::invalid(WHAT, format!("parameter {name:?} is not set, and device {:?} needs it", device.cell))),
        None => Ok(None),
    };
    let value = match &device.line {
        DeviceLine::Element { value: Some(name), .. } => take(name, true)?,
        _ => None,
    };
    let mut parameters = Vec::new();
    for DeviceParameter { name, required } in &device.parameters {
        parameters.extend(take(name, *required)?.map(|value| (name.clone(), value)));
    }
    if let Some(name) = set.keys().next() {
        return Err(undeclared(device, name, WHAT));
    }
    Ok((value, parameters))
}

/// The refusal of a parameter that the device does not declare, with those it does.
pub(crate) fn undeclared(device: &Device, name: &str, what: &'static str) -> Refusal {
    let names: Vec<&str> = device.parameter_names().collect();
    let has = if names.is_empty() { "none".to_owned() } else { format!("only {names:?}") };
    Refusal::invalid(what, format!("device {:?} has no parameter {name:?}, {has}", device.cell))
}

/// A value must be a number that SPICE and SI read alike, or one of them would be wrong by a factor of up
/// to 10^27 with nothing to show it. On an instance of a subcircuit, simulators have to read it alike too.
pub(crate) fn check_value(value: &str, line: &DeviceLine, what: &'static str) -> Result<()> {
    if value.starts_with(['{', '\'']) {
        return Err(Refusal::unsupported(what, format!("{value:?} is an expression, and an instance parameter must be a number")));
    }
    let decimal = parse_spice_number(value).map_err(|refusal| {
        let reason = match refusal {
            Refusal::Unsupported { reason, .. } | Refusal::Invalid { reason, .. } => reason,
            other => other.to_string(),
        };
        Refusal::unsupported(what, reason)
    })?;
    // What follows the digits and the exponent. No scale factor or unit starts with an E.
    let suffix = value.trim_start_matches(|c: char| c.is_ascii_digit() || matches!(c, '+' | '-' | '.' | 'e' | 'E'));
    let starts_with = |scale: &str| suffix.get(..3).is_some_and(|start| start.eq_ignore_ascii_case(scale));
    if starts_with("mil") && decimal != "0" && matches!(line, DeviceLine::Subcircuit { .. }) {
        let reason = "ngspice 42 reads MIL as milli on an instance of a subcircuit, and other simulators as 25.4e-6";
        return Err(Refusal::unsupported(what, format!("{reason}; write {value:?} as {decimal}")));
    }
    let mega_or_mil = starts_with("meg") || starts_with("mil");
    let (spice, instead) = match suffix.chars().next() {
        Some('M') if !mega_or_mil => ("milli and SI as mega", "m or MEG"),
        Some('P') => ("pico and SI as peta", "p"),
        Some('F') => ("femto and SI as farad", "f, or no unit"),
        _ => return Ok(()),
    };
    Err(Refusal::unsupported(what, format!("SPICE reads the capital in {value:?} as {spice}; write {instead}")))
}

#[cfg(test)]
mod tests;
