//! PDK devices in schematics: the table a netlist needs, their symbols and what their names rule out.

use std::collections::{BTreeSet, HashMap};

use siliconcraft_database::{CellId, Database, Geometry, Instance, InstanceId, PortDirection, ViewId, ViewKind};
use siliconcraft_geometry::{Coord, Point, Rect};
use siliconcraft_pdk::{DeviceDef, DeviceKind, SpiceDefinition};

use crate::item::check_name;
use crate::netlisting::{CIRCUIT_LETTER, check_value, element_name, one_element, undeclared};
use crate::symbol::read_symbol;
use crate::{Device, DeviceLine, DeviceParameter, Element, PIN_PITCH, Refusal, Result, Symbol, SymbolPin, Wire, folded, locate};

impl Device {
    /// The netlist side of a device that a PDK package declares. The model name, the order of the terminals
    /// and the parameters are those of the package. A device that the package defines with `.model` gets the
    /// element line of its kind, with no value by position, and one that it defines as a subcircuit gets an
    /// `X` line.
    pub fn from_pdk(device: &DeviceDef) -> Device {
        let element = match device.kind {
            DeviceKind::Nmos | DeviceKind::Pmos => Element::M,
            DeviceKind::Npn | DeviceKind::Pnp => Element::Q,
            DeviceKind::Resistor => Element::R,
            DeviceKind::Capacitor => Element::C,
            DeviceKind::Diode => Element::D,
            DeviceKind::Inductor => Element::L,
        };
        let line = match device.spice_definition {
            SpiceDefinition::Model => DeviceLine::Element { element, model: Some(device.spice_model.clone()), value: None },
            SpiceDefinition::Subcircuit => DeviceLine::Subcircuit { name: device.spice_model.clone() },
        };
        let parameters = device.parameters.iter().map(|name| DeviceParameter { name: name.clone(), required: device.requires(name) }).collect();
        Device { cell: device.name.clone(), line, terminals: device.terminals.clone(), parameters }
    }

    /// Whether [`to_netlist`](crate::to_netlist) would take this value for this parameter of an instance: the
    /// device declares the name, in the same case, and the value is a number that SPICE and SI read alike. A device that
    /// becomes an instance of a subcircuit takes no `MIL`, which simulators differ on there.
    pub fn check_parameter(&self, name: &str, value: &str) -> Result<()> {
        const WHAT: &str = "schematic::Device::check_parameter";
        if !self.parameter_names().any(|declared| declared == name) {
            return Err(undeclared(self, name, WHAT));
        }
        check_value(value, &self.line, WHAT).map_err(|refusal| locate(refusal, format_args!("parameter {name:?}")))
    }

    /// The parameters that the instance still has to set before it can be netlisted.
    pub fn missing_parameters(&self, instance: &Instance) -> Vec<&str> {
        let may_be_left_out = |name: &str| self.parameters.iter().any(|parameter| parameter.name == name && !parameter.required);
        let is_set = |name: &str| instance.parameters.iter().any(|(set, _)| set == name);
        self.parameter_names().filter(|name| !may_be_left_out(name) && !is_set(name)).collect()
    }

    /// Every parameter an instance may set: the one that is written by position, then the others.
    pub(crate) fn parameter_names(&self) -> impl Iterator<Item = &str> {
        let by_position = match &self.line {
            DeviceLine::Element { value, .. } => value.as_deref(),
            DeviceLine::Subcircuit { .. } => None,
        };
        by_position.into_iter().chain(self.parameters.iter().map(|parameter| parameter.name.as_str()))
    }
}

/// The device table that [`to_netlist`](crate::to_netlist) needs, from the devices of a PDK package.
pub fn device_table(devices: &[DeviceDef]) -> Vec<Device> {
    devices.iter().map(Device::from_pdk).collect()
}

/// The symbol that a device gets when its cell is made. It is a box with the kind of the device in it and a
/// line to each pin, and the pins are [`PIN_PITCH`] from the origin.
///
/// The drain or collector of an NMOS or NPN device is on top, and the source or emitter of a PMOS or PNP
/// device is, so that current runs downwards in all of them. The gate or base is on the left and the bulk
/// or substrate on the right. A device with two terminals has the first one on top. The gate or base is an
/// input, and every other pin is bidirectional.
///
/// A terminal name longer than [`MAX_NAME`](crate::MAX_NAME), and a device with a number of terminals that
/// its kind does not have, are refused.
pub fn device_symbol(cell: CellId, device: &DeviceDef) -> Result<Symbol> {
    use PortDirection::{InOut, Input};
    const WHAT: &str = "schematic::device_symbol";
    const HALF: Coord = PIN_PITCH / 2;
    const TOP: Point = Point { x: 0, y: PIN_PITCH };
    const LEFT: Point = Point { x: -PIN_PITCH, y: 0 };
    const BOTTOM: Point = Point { x: 0, y: -PIN_PITCH };
    const RIGHT: Point = Point { x: PIN_PITCH, y: 0 };

    let (text, least, places): (&str, usize, &[(Point, PortDirection)]) = match device.kind {
        DeviceKind::Nmos => ("nmos", 4, &[(TOP, InOut), (LEFT, Input), (BOTTOM, InOut), (RIGHT, InOut)]),
        DeviceKind::Pmos => ("pmos", 4, &[(BOTTOM, InOut), (LEFT, Input), (TOP, InOut), (RIGHT, InOut)]),
        DeviceKind::Npn => ("npn", 3, &[(TOP, InOut), (LEFT, Input), (BOTTOM, InOut), (RIGHT, InOut)]),
        DeviceKind::Pnp => ("pnp", 3, &[(BOTTOM, InOut), (LEFT, Input), (TOP, InOut), (RIGHT, InOut)]),
        DeviceKind::Resistor => ("resistor", 2, &[(TOP, InOut), (BOTTOM, InOut)]),
        DeviceKind::Capacitor => ("capacitor", 2, &[(TOP, InOut), (BOTTOM, InOut)]),
        DeviceKind::Diode => ("diode", 2, &[(TOP, InOut), (BOTTOM, InOut)]),
        DeviceKind::Inductor => ("inductor", 2, &[(TOP, InOut), (BOTTOM, InOut)]),
    };
    let about = |refusal| locate(refusal, format_args!("device {:?}", device.name));
    if !(least..=places.len()).contains(&device.terminals.len()) {
        let reason = format!("a symbol of the kind {text} has {least} to {} pins, not {}", places.len(), device.terminals.len());
        return Err(about(Refusal::invalid(WHAT, reason)));
    }
    let mut pins = Vec::with_capacity(device.terminals.len());
    let mut graphics = vec![Geometry::Rect(Rect { min: Point { x: -HALF, y: -HALF }, max: Point { x: HALF, y: HALF } })];
    for (name, &(at, direction)) in device.terminals.iter().zip(places) {
        check_name(name, WHAT).map_err(|refusal| about(locate(refusal, format_args!("terminal {name:?}"))))?;
        // Half way from the origin to the pin is the edge of the box.
        graphics.push(Geometry::Path(Wire { from: Point { x: at.x / 2, y: at.y / 2 }, to: at }.path()));
        pins.push(SymbolPin { name: name.clone(), at, direction });
    }
    graphics.push(Geometry::Label { at: Point::default(), text: text.to_owned() });
    Ok(Symbol { cell, pins, graphics })
}

/// Whether the cell can stand for the device in a netlist: it has no schematic, and a readable symbol whose
/// pins have exactly the names of the terminals. Where the pins are does not matter.
pub fn check_device_cell(database: &Database, cell: CellId, device: &DeviceDef) -> Result<()> {
    const WHAT: &str = "schematic::check_device_cell";
    let name = &database.cell(cell)?.name;
    let refuse = |reason: String| Err(Refusal::invalid(WHAT, reason));
    if *name != device.name {
        return refuse(format!("cell {name:?} does not have the name of device {:?}", device.name));
    }
    if database.find_view(cell, ViewKind::Schematic)?.is_some() {
        return refuse(format!("cell {name:?} has a schematic, so it is not the PDK device of that name"));
    }
    let symbol = read_symbol(database, cell, WHAT)?;
    let pins: BTreeSet<&str> = symbol.pins.iter().map(|pin| pin.name.as_str()).collect();
    let terminals: BTreeSet<&str> = device.terminals.iter().map(String::as_str).collect();
    if pins != terminals {
        let extra: Vec<_> = pins.difference(&terminals).collect();
        let missing: Vec<_> = terminals.difference(&pins).collect();
        return refuse(format!(
            "the symbol of cell {name:?} does not have the terminals of the device: pins too many {extra:?}, missing {missing:?}"
        ));
    }
    Ok(())
}

/// Whether a cell with this name can have a schematic. [`to_netlist`](crate::to_netlist) needs a name of 1 to
/// [`MAX_NAME`](crate::MAX_NAME) ASCII letters, digits and underscores. A device of the PDK, or a subcircuit
/// that one of them uses, with the same name in any case would leave the netlist with two things of one name.
/// Nothing reads the model library, so other names in it are not known here.
pub fn check_cell_name(name: &str, devices: &[DeviceDef]) -> Result<()> {
    const WHAT: &str = "schematic::check_cell_name";
    check_name(name, WHAT)?;
    for device in devices {
        if name.eq_ignore_ascii_case(&device.name) {
            return Err(Refusal::invalid(WHAT, format!("{name:?} is the name of the PDK device {:?}, so give the cell another name", device.name)));
        }
        if device.spice_definition == SpiceDefinition::Subcircuit && name.eq_ignore_ascii_case(&device.spice_model) {
            let reason = format!(
                "{name:?} is the subcircuit {:?} of the model library, which device {:?} uses, so give the cell another name",
                device.spice_model, device.name
            );
            return Err(Refusal::invalid(WHAT, reason));
        }
    }
    Ok(())
}

/// Whether a netlist can hold a newly placed instance beside what `before` has. An instance or a cell cannot be
/// renamed, so this is checked when it is placed. Refused are:
///
/// - An instance of a cell that has the name of a device and cannot stand for it, as [`check_device_cell`] says.
/// - One that brings a cell whose name is not 1 to [`MAX_NAME`](crate::MAX_NAME) ASCII letters, digits and
///   underscores.
/// - An instance whose line would get the name of another line of the view, in any case.
///   [`to_netlist`](crate::to_netlist) says how lines are named: a transistor `1` is `M1`, as `M1` is.
/// - One that brings a cell with a schematic whose name differs only in case from that of another cell under
///   the view, or is the same in another library.
///
/// Without `devices` the letter and the terminals of a cell that has no schematic are unknown. Such instances are
/// left out, and so are names that clashed before.
pub fn check_placed(before: &Database, after: &Database, view: ViewId, instance: InstanceId, devices: Option<&[DeviceDef]>) -> Result<()> {
    const WHAT: &str = "schematic::check_placed";
    let letters: Option<HashMap<&str, char>> =
        devices.map(|devices| devices.iter().map(|device| (device.name.as_str(), Device::from_pdk(device).letter())).collect());
    let line = |placed: &Instance| -> Result<Option<String>> {
        let letter = if after.find_view(placed.master, ViewKind::Schematic)?.is_some() {
            Some(CIRCUIT_LETTER)
        } else {
            let name = after.cell(placed.master)?.name.as_str();
            // A cell that is not a device needs a schematic before it can be in a netlist.
            letters.as_ref().map(|letters| letters.get(name).copied().unwrap_or(CIRCUIT_LETTER))
        };
        Ok(letter.map(|letter| element_name(letter, &placed.name)))
    };
    let instances = &after.view(view)?.instances;
    let Some(new) = instances.get(&instance) else {
        return Err(Refusal::invalid(WHAT, format!("{view:?} has no {instance:?}")));
    };
    let master = &after.cell(new.master)?.name;
    if let Some(device) = devices.unwrap_or_default().iter().find(|device| device.name == *master) {
        check_device_cell(after, new.master, device)?;
    }
    if let Some(name) = line(new)? {
        for other in instances.values().filter(|other| other.id != instance) {
            if let Some(taken) = line(other)?.filter(|taken| taken.eq_ignore_ascii_case(&name)) {
                return Err(Refusal::invalid(WHAT, one_element((&other.name, &taken), (&new.name, &name))));
            }
        }
    }

    // The cells that would be subcircuits, by name.
    let mut circuits: HashMap<String, CellId> = HashMap::new();
    let mut known = BTreeSet::new();
    for (cell, _) in before.hierarchy(view)? {
        known.insert(cell);
        if before.find_view(cell, ViewKind::Schematic)?.is_some() {
            circuits.insert(folded(&before.cell(cell)?.name), cell);
        }
    }
    for (cell, _) in after.hierarchy(view)? {
        if known.contains(&cell) {
            continue;
        }
        let name = &after.cell(cell)?.name;
        check_name(name, WHAT).map_err(|refusal| locate(refusal, format_args!("{cell:?}")))?;
        if after.find_view(cell, ViewKind::Schematic)?.is_none() {
            continue;
        }
        if let Some(&other) = circuits.get(&folded(name)) {
            let text = |cell: CellId| -> Result<String> {
                let cell = after.cell(cell)?;
                Ok(format!("{:?} of library {:?}", cell.name, after.library(cell.library)?.name))
            };
            let reason = format!("cells {} and {} would be subcircuits with one name in SPICE", text(other)?, text(cell)?);
            return Err(Refusal::invalid(WHAT, reason));
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests;
