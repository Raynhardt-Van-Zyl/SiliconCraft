//! From names in a flattened netlist to drawn objects, and back.

use std::collections::HashMap;

use siliconcraft_database::InstanceId;
use siliconcraft_netlist::net_key;

use crate::{Refusal, Result, folded};

const WHAT: &str = "schematic::NetlistNames";
/// The most instance ids in the paths of one list: 2^24, which take 128 MiB. A chain of nested cells reaches this
/// with far fewer devices than a wide design.
pub const MAX_PATH_STEPS: usize = 1 << 24;
/// The letter of a transistor, which a flattened name starts with. A subcircuit of the model library counts as one.
const TRANSISTOR: char = 'M';

/// A net of one placed schematic: the instances from the top schematic down, and the name of the net in the last
/// one's cell. An empty path is a net of the top.
///
/// A port of a placed cell is one net with what its pin is connected to outside. [`NetlistNames::outermost`] gives
/// the place that stands for all of them.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct SchematicNetPlace {
    pub path: Vec<InstanceId>,
    /// As it is drawn, or as [`nets`](crate::nets()) generates it.
    pub net: String,
}

/// How the names of a [flattened](siliconcraft_netlist::flatten) netlist belong to drawn objects.
///
/// - A path is the instances from the top schematic down. Schematics have no arrays, so ids are enough.
/// - A device at the top has the name of its line, such as `M1` for the instance `1` of a transistor. Below the top
///   that is `M.X1.X2.M1`: the letter of its element, the lines of the instances around it, and its own line.
/// - A device that the model library defines as a subcircuit counts as a transistor, as LVS reads it. Its line starts
///   with `X`, so `P` in `X1` is `M.X1.XP`.
/// - A net below the top that is no port is `X1.X2.net`.
///
/// Names have no dots of their own, so a flat name has one reading. Letter case does not count in one.
///
/// A port of a placed cell is on the net that its pin is connected to, whatever the port is called. That is how
/// [`flatten_as_drawn`](siliconcraft_netlist::flatten_as_drawn) reads a port `gnd` on the net `vss`, while a simulator puts
/// it on the ground. No drawn cell gets that far: [`to_netlist`](crate::to_netlist) refuses every net and port with a
/// name of the ground.
///
/// This has one table for each cell, however often the cell is placed. It is for the netlist it came with: after an
/// edit, a path can lead somewhere else or nowhere.
#[derive(Debug, Clone)]
pub struct NetlistNames {
    /// Each after those it places, so the top is the last.
    cells: Vec<NamedCell>,
}

/// The lines and nets of the subcircuit of one cell.
#[derive(Debug, Clone, Default)]
pub(crate) struct NamedCell {
    instances: HashMap<InstanceId, Line>,
    /// By the name of the line in lower case.
    lines: HashMap<String, InstanceId>,
    /// The devices with an element line, and those that are subcircuits of the library. Flattening puts them in this
    /// order, and all that is in placed cells after them.
    elements: Vec<InstanceId>,
    library: Vec<InstanceId>,
    circuits: Vec<InstanceId>,
    /// The position of each port in the subcircuit.
    ports: HashMap<String, usize>,
    /// The name of every net, by its [`net_key`].
    nets: HashMap<String, String>,
    /// The devices in it and in all cells under it, and the instance ids that their paths have together.
    devices: u128,
    steps: u128,
}

/// The line of one instance.
#[derive(Debug, Clone)]
struct Line {
    name: String,
    /// The letter that the flattened name of a device starts with.
    letter: char,
    /// For a placed cell, its position and the net at each of its ports.
    circuit: Option<(usize, Vec<String>)>,
}

impl NamedCell {
    pub(crate) fn new(ports: impl Iterator<Item = String>, nets: impl Iterator<Item = String>) -> Self {
        Self { ports: ports.zip(0..).collect(), nets: nets.map(|net| (net_key(&net), net)).collect(), ..Self::default() }
    }

    fn add(&mut self, instance: InstanceId, line: Line) {
        self.lines.insert(folded(&line.name), instance);
        self.instances.insert(instance, line);
    }

    /// Add a device with an element line.
    pub(crate) fn add_element(&mut self, instance: InstanceId, name: String, letter: char) {
        self.elements.push(instance);
        self.add(instance, Line { name, letter, circuit: None });
    }

    /// Add a device that is a subcircuit of the model library.
    pub(crate) fn add_library(&mut self, instance: InstanceId, name: String) {
        self.library.push(instance);
        self.add(instance, Line { name, letter: TRANSISTOR, circuit: None });
    }

    /// Add a placed cell, given its position among the cells and the nets at its ports.
    pub(crate) fn add_circuit(&mut self, instance: InstanceId, name: String, cell: usize, connections: Vec<String>) {
        self.circuits.push(instance);
        self.add(instance, Line { name, letter: TRANSISTOR, circuit: Some((cell, connections)) });
    }

    /// The position of the cell that an instance places, with the nets at its ports. `None` for a device.
    fn circuit(&self, instance: InstanceId) -> Option<&(usize, Vec<String>)> {
        self.instances.get(&instance)?.circuit.as_ref()
    }

    /// The devices of the cell itself, in the order of the flattened netlist.
    fn own_devices(&self) -> impl Iterator<Item = InstanceId> {
        self.elements.iter().chain(&self.library).copied()
    }
}

impl NetlistNames {
    /// From the cells of a hierarchy, each after those it places.
    pub(crate) fn new(mut cells: Vec<NamedCell>) -> Self {
        for at in 0..cells.len() {
            let own = (cells[at].elements.len() + cells[at].library.len()) as u128;
            let (mut devices, mut steps) = (own, own);
            for &instance in &cells[at].circuits {
                if let Some(inner) = cells[at].circuit(instance).and_then(|(cell, _)| cells.get(*cell)) {
                    devices = devices.saturating_add(inner.devices);
                    steps = steps.saturating_add(inner.steps).saturating_add(inner.devices);
                }
            }
            (cells[at].devices, cells[at].steps) = (devices, steps);
        }
        Self { cells }
    }

    /// The cells on the way down a path, starting with the top, and the line of a device if the path ends at one.
    fn follow(&self, path: &[InstanceId]) -> Result<(Vec<&NamedCell>, Option<&Line>)> {
        let mut cells: Vec<&NamedCell> = Vec::with_capacity(path.len() + 1);
        cells.extend(self.cells.last());
        for (at, instance) in path.iter().enumerate() {
            let step = || format!("step {} of the path, instance {},", at + 1, instance.0);
            let here = cells.last().ok_or_else(|| Refusal::invalid(WHAT, "there is no top schematic"))?;
            let line = here.instances.get(instance).ok_or_else(|| Refusal::invalid(WHAT, format!("{} is not placed there", step())))?;
            match line.circuit.as_ref().and_then(|(cell, _)| self.cells.get(*cell)) {
                Some(inner) => cells.push(inner),
                None if at + 1 == path.len() => return Ok((cells, Some(line))),
                None => return Err(Refusal::invalid(WHAT, format!("{} is a device, and nothing is inside it", step()))),
            }
        }
        Ok((cells, None))
    }

    /// The names of the lines on a path, each with a dot after it.
    fn prefix(cells: &[&NamedCell], path: &[InstanceId]) -> String {
        let lines = cells.iter().zip(path).filter_map(|(cell, instance)| cell.instances.get(instance));
        lines.flat_map(|line| [line.name.as_str(), "."]).collect()
    }

    /// The flat name of a device. A path that leads nowhere or to a placed cell is refused.
    pub fn device_name(&self, path: &[InstanceId]) -> Result<String> {
        match self.follow(path)? {
            (_, Some(line)) if path.len() == 1 => Ok(line.name.clone()),
            (cells, Some(line)) => Ok(format!("{}.{}{}", line.letter, Self::prefix(&cells, &path[..path.len() - 1]), line.name)),
            (_, None) => Err(Refusal::invalid(WHAT, format!("the path {path:?} ends in a schematic and not at a device"))),
        }
    }

    /// The instance of a flat device name in any case.
    pub fn device_path(&self, name: &str) -> Option<Vec<InstanceId>> {
        let mut words = name.split('.');
        let last = words.next_back()?;
        // The first word is the letter, unless the device is at the top.
        let letter = words.next();
        let (cell, mut path) = self.placed_cell(words)?;
        let instance = *cell.lines.get(&folded(last))?;
        let line = cell.instances.get(&instance).filter(|line| line.circuit.is_none())?;
        let fits = match letter {
            Some(letter) => !path.is_empty() && letter.eq_ignore_ascii_case(line.letter.encode_utf8(&mut [0; 4])),
            None => true,
        };
        path.push(instance);
        fits.then_some(path)
    }

    /// The cell that these lines lead to, and the path.
    fn placed_cell<'n>(&self, lines: impl Iterator<Item = &'n str>) -> Option<(&NamedCell, Vec<InstanceId>)> {
        let mut cell = self.cells.last()?;
        let mut path = Vec::new();
        for line in lines {
            let instance = *cell.lines.get(&folded(line))?;
            path.push(instance);
            cell = self.cells.get(cell.circuit(instance)?.0)?;
        }
        Some((cell, path))
    }

    /// The paths of all devices under a placed cell, or of the one device that the path leads to, in the order of the
    /// flattened netlist. An empty path is the whole schematic.
    ///
    /// They are counted before the first is made. More than `most` are refused with their number, and so are paths of
    /// more than [`MAX_PATH_STEPS`] instances together.
    pub fn devices_under(&self, path: &[InstanceId], most: usize) -> Result<Vec<Vec<InstanceId>>> {
        self.devices_within(path, most, MAX_PATH_STEPS)
    }

    fn devices_within(&self, path: &[InstanceId], most: usize, most_steps: usize) -> Result<Vec<Vec<InstanceId>>> {
        let (cells, device) = self.follow(path)?;
        let (count, steps) = match (device, cells.last()) {
            (None, Some(cell)) => (cell.devices, cell.steps.saturating_add(cell.devices.saturating_mul(path.len() as u128))),
            _ => (1, path.len() as u128),
        };
        if count > most as u128 {
            return Err(Refusal::unsupported(WHAT, format!("there are {count} devices under this path, more than the limit of {most}")));
        }
        if steps > most_steps as u128 {
            let reason = format!("the paths of the {count} devices have {steps} instances together, more than the limit of {most_steps}");
            return Err(Refusal::unsupported(WHAT, reason));
        }
        let Some(cell) = cells.last().filter(|_| device.is_none()) else {
            return Ok(vec![path.to_vec()]);
        };
        let mut found = Vec::with_capacity(count as usize);
        // A cell without a device under it is not entered, so the work is in proportion to the paths.
        let mut pending = vec![(*cell, path.to_vec())];
        while let Some((cell, path)) = pending.pop() {
            let inside = |instance: InstanceId| path.iter().copied().chain([instance]).collect::<Vec<_>>();
            found.extend(cell.own_devices().map(inside));
            let circuits = cell.circuits.iter().rev().filter_map(|&instance| Some((self.cells.get(cell.circuit(instance)?.0)?, instance)));
            pending.extend(circuits.filter(|(inner, _)| inner.devices > 0).map(|(inner, instance)| (inner, inside(instance))));
        }
        Ok(found)
    }

    /// Follow the ports of placed cells outwards to the outermost place of the same net. A net that is not a port of
    /// its cell is that place already. A path that leads nowhere and a net that is not in its cell are refused.
    pub fn outermost(&self, net: &SchematicNetPlace) -> Result<SchematicNetPlace> {
        self.outermost_cells(net).map(|(place, _)| place)
    }

    fn outermost_cells(&self, net: &SchematicNetPlace) -> Result<(SchematicNetPlace, Vec<&NamedCell>)> {
        let (mut cells, device) = self.follow(&net.path)?;
        if device.is_some() {
            return Err(Refusal::invalid(WHAT, format!("the path {:?} ends at a device, which has no nets inside", net.path)));
        }
        let mut place = net.clone();
        if cells.last().and_then(|cell| cell.nets.get(&net_key(&net.net))).is_none_or(|spelled| *spelled != net.net) {
            return Err(Refusal::invalid(WHAT, format!("there is no net {:?} in the schematic at the path {:?}", net.net, net.path)));
        }
        while let ([.., outer, inner], Some(&instance)) = (&cells[..], place.path.last()) {
            let Some(&port) = inner.ports.get(&place.net) else { break };
            let Some(outside) = outer.circuit(instance).and_then(|(_, connections)| connections.get(port)) else { break };
            place.net.clone_from(outside);
            place.path.pop();
            cells.pop();
        }
        Ok((place, cells))
    }

    /// The flat name of a net, which is that of its outermost place. A net with wires only has a name here and is in no
    /// netlist. The refusals are those of [`Self::outermost`].
    pub fn net_name(&self, net: &SchematicNetPlace) -> Result<String> {
        let (SchematicNetPlace { path, net }, cells) = self.outermost_cells(net)?;
        Ok(Self::prefix(&cells, &path) + &net)
    }

    /// The outermost place of a flat net name in any case.
    pub fn net_place(&self, name: &str) -> Option<SchematicNetPlace> {
        let mut words = name.split('.');
        let last = words.next_back()?;
        let (cell, path) = self.placed_cell(words)?;
        let net = cell.nets.get(&net_key(last))?;
        // Inside a placed cell, a port has the name of the net outside.
        (path.is_empty() || !cell.ports.contains_key(net)).then(|| SchematicNetPlace { path, net: net.clone() })
    }
}

#[cfg(test)]
mod tests;
