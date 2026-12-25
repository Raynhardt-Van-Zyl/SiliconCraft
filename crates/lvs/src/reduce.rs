//! Merge devices that are equal to one device, exactly and without rules from a PDK.

use std::collections::{BTreeMap, HashMap, HashSet};

use siliconcraft_netlist::{DeviceInstance, Subcircuit};

use crate::circuit::{Globals, POLAR, Rules, Value, check_device, end_parameter, folded, positional};
use crate::fingers::{FingerRules, set, several_channels, split};
use crate::flat::flat;
use crate::number::{Number, Sum};
use crate::{Result, Source};

/// What to merge. The default merges nothing.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Reduction {
    pub parallel_transistors: ParallelTransistors,
    /// Add capacitors between the same two nets.
    pub parallel_capacitors: bool,
    /// Add resistors in a chain, through nets that nothing else is connected to.
    pub series_resistors: bool,
}

/// What to do with `M` devices of one model whose gate, bulk and two ends are on the same nets.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ParallelTransistors {
    #[default]
    Keep,
    /// Merge transistors that are equal in everything but `m`, and add up `m`. This is exact for every
    /// model, because `m` is by definition the number of equal devices in parallel.
    AddMultipliers,
    /// Merge transistors of equal `l`, and add up their widths. This also turns `m` into width: `w=1u m=2`
    /// becomes `w=2u`. It is exact as far as current is proportional to drawn width. Models that correct the
    /// width of each finger differ slightly.
    AddWidths,
}

/// A flattened circuit with devices merged.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Reduced {
    pub circuit: Subcircuit,
    /// What was merged, in the order of `circuit`.
    pub merges: Vec<Merge>,
}

/// One device of the result that stands for others.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Merge {
    /// Its name, which is that of the first device it was made from.
    pub device: String,
    /// The devices it was made from. A single one had its `m` turned into width or capacitance.
    pub from: Vec<String>,
}

/// Flatten a circuit and merge devices that are electrically equal to one.
///
/// Flattening comes first, with every port on the net that its instance gives it, and works out every parameter and expression for each instance, so nothing is merged by
/// the text of an expression. Values are added exactly, whatever their size, and nothing is rounded. A merged device
/// keeps the name, place and orientation of its first device. The rules are chosen one by one in [`Reduction`]:
///
/// - Parallel transistors, as [`ParallelTransistors`] says. Sources and drains may be exchanged. Adding widths
///   also adds `ad`, `as`, `pd` and `ps` at each net. Any other parameter than those, `w`, `l` and `m` rules it
///   out, because its meaning after a merge depends on the model. `nf` is one of them.
/// - Parallel capacitors add up, `m` times each.
/// - Series resistors add up, if the net between them is no port, is not global by a `.global` card or a name such
///   as `0`, `gnd` or `vdd!`, and connects nothing else.
///
/// These stay as they are:
///
/// - resistors and capacitors with a model or with parameters other than `m`, since how their value adds up
///   is a rule of the PDK, and resistors with an `m` other than 1;
/// - parallel resistors and series capacitors, whose value need not be a finite decimal;
/// - transistors in series, even with a common gate, because the net between them matters;
/// - diodes, bipolar transistors and inductors;
/// - widths, capacitances and resistances that are words or outside the limits of
///   [`parse_spice_number`](siliconcraft_netlist::parse_spice_number), widths that are not positive, and widths and
///   capacitances with an `m` that is not a positive whole number;
/// - devices whose sum needs more than 36 digits, such as `1e35` and `0.5`. Then all devices that would be one stay
///   apart, a whole chain of resistors too, so that the result does not depend on their order.
///
/// # Refusals
///
/// - What [`flatten_as_drawn`](siliconcraft_netlist::flatten_as_drawn) refuses, such as an expression with an undefined name or
///   without an exact decimal as its result.
/// - A netlist with `.include` files, because they are not read and could give a net inside the circuit another
///   connection, and an instance of a subcircuit with nothing in it, for the same reason.
/// - A word that has a value only in a circuit further out, and the model of an `M`, `Q` or `D` with the name of a
///   parameter, as in the documentation of this crate: two devices with that word could differ.
/// - An independent source in the circuit, and a model that is defined inside a subcircuit.
pub fn reduce(source: Source<'_>, rules: &Reduction) -> Result<Reduced> {
    const WHAT: &str = "lvs::reduce";
    let checks = Rules::default();
    reduce_side(source, rules, &FingerRules::default(), &checks, &Globals::new([source.netlist]), WHAT, "").map(|side| side.reduced)
}

/// One side of a comparison, flat and reduced.
pub(crate) struct ReducedSide {
    pub(crate) reduced: Reduced,
    /// The devices with several fingers, and how many.
    pub(crate) fingers: Vec<(String, u64)>,
    /// What [`several_channels`] says of the devices before any was merged.
    pub(crate) channels: HashMap<String, Option<u64>>,
}

/// Flatten and reduce a circuit, without the parameters that `checks` ignores and with a device for the fingers of each
/// transistor that `fingers` counts. `place` starts the reason of a refusal.
pub(crate) fn reduce_side(
    source: Source<'_>,
    rules: &Reduction,
    fingers: &FingerRules,
    checks: &Rules,
    globals: &Globals,
    what: &'static str,
    place: &str,
) -> Result<ReducedSide> {
    let mut circuit = flat(source, checks, what, place)?;
    circuit.devices.iter().try_for_each(|device| check_device(device, what, place))?;
    let several = split(&mut circuit, fingers, checks, what, place)?;
    let channels = several_channels(&circuit, fingers, checks);
    let mut merger = Merger { from: (0..circuit.devices.len()).map(|device| vec![device]).collect(), changed: Vec::new(), circuit, checks, globals };
    match rules.parallel_transistors {
        ParallelTransistors::Keep => {}
        ParallelTransistors::AddMultipliers => merger.add_multipliers(),
        ParallelTransistors::AddWidths => merger.add_widths(),
    }
    if rules.parallel_capacitors {
        merger.add_capacitors();
    }
    if rules.series_resistors {
        merger.add_resistors();
    }
    Ok(ReducedSide { reduced: merger.finish(), fingers: several, channels })
}

struct Merger<'r> {
    circuit: Subcircuit,
    /// Which parameters to ignore.
    checks: &'r Rules,
    globals: &'r Globals,
    /// For each device, those it stands for. Empty if another device stands for it.
    from: Vec<Vec<usize>>,
    /// The devices that stand for others or were rewritten.
    changed: Vec<usize>,
}

/// Take `m` out of the values. It is 1 if it is not given.
fn take_multiplier(values: &mut BTreeMap<String, Value>) -> Option<Number> {
    match values.remove("m") {
        None => Some(Number::ONE),
        Some(Value::Number(m)) if m.is_positive() => Some(m),
        Some(_) => None,
    }
}

/// Take `m` out of the values if it is a whole number, which can be multiplied into other values.
fn take_whole_multiplier(values: &mut BTreeMap<String, Value>) -> Option<Number> {
    take_multiplier(values).filter(|m| m.is_whole())
}

fn is_only(values: &BTreeMap<String, Value>, names: &[&str]) -> bool {
    values.iter().all(|(name, value)| names.contains(&name.as_str()) && matches!(value, Value::Number(_)))
}

fn number(values: &BTreeMap<String, Value>, name: &str) -> Option<Number> {
    match values.get(name)? {
        Value::Number(number) => Some(*number),
        Value::Text(_) => None,
    }
}

/// The exact sum of values, each times a whole multiplier, as text. There is none if it does not fit a decimal.
fn total(terms: impl IntoIterator<Item = (Number, Number)>) -> Option<String> {
    let mut sum = Sum::default();
    terms.into_iter().for_each(|(value, multiplier)| sum.add(value, multiplier));
    sum.decimal()
}

fn unset(device: &mut DeviceInstance, name: &str) {
    device.parameters.retain(|(other, _)| !other.eq_ignore_ascii_case(name));
}

/// Give a resistor or capacitor its value by position.
fn set_value(device: &mut DeviceInstance, text: String) {
    if let Some(name) = positional(device.element) {
        unset(device, name);
    }
    device.value = Some(text);
}

/// A transistor in width reduction: its values, multiplier, and the ends in the order of their nets and values.
struct Finger {
    device: usize,
    values: BTreeMap<String, Value>,
    multiplier: Number,
    /// Which end, 0 for the drain and 1 for the source, comes first and second.
    ends: [usize; 2],
}

const AREAS: [&str; 2] = ["ad", "as"];
const PERIMETERS: [&str; 2] = ["pd", "ps"];

impl Merger<'_> {
    /// The values of a device by folded name, unless one is given twice. Ignored ones are left out. If the value that
    /// adds up is ignored, so is the sum, and it is 1 for every device.
    fn values(&self, device: &DeviceInstance) -> Option<BTreeMap<String, Value>> {
        let mut values = BTreeMap::new();
        let ignored = |name: &str| self.checks.ignores(device.element, name);
        let by_position = device.value.iter().filter_map(|value| Some((positional(device.element)?.to_owned(), value)));
        let by_name = device.parameters.iter().map(|(name, value)| (folded(name), value));
        for (name, text) in by_position.chain(by_name).filter(|(name, _)| !ignored(name)) {
            if values.insert(name, Value::read(text)).is_some() {
                return None;
            }
        }
        let added = if device.element == 'M' { Some("w") } else { positional(device.element) };
        values.extend(added.filter(|name| ignored(name)).map(|name| (name.to_owned(), Value::Number(Number::ONE))));
        Some(values)
    }

    fn devices(&self, element: char) -> impl Iterator<Item = (usize, &DeviceInstance)> {
        self.circuit.devices.iter().enumerate().filter(move |(_, device)| device.element == element)
    }

    /// Let the first device of a group stand for all of it.
    fn merge(&mut self, group: &[usize]) {
        let Some((&first, others)) = group.split_first() else { return };
        for &other in others {
            let from = std::mem::take(&mut self.from[other]);
            self.from[first].extend(from);
        }
        self.changed.push(first);
    }

    fn add_multipliers(&mut self) {
        /// The net of one end and the parameters that belong to it.
        type End<'a> = (&'a str, BTreeMap<String, Value>);
        type Key<'a> = (Option<String>, [&'a str; 2], bool, [End<'a>; 2], BTreeMap<String, Value>);
        let mut groups: BTreeMap<Key<'_>, Vec<(usize, Number)>> = BTreeMap::new();
        for (index, device) in self.devices('M') {
            let Some(mut values) = self.values(device) else { continue };
            let Some(multiplier) = take_multiplier(&mut values) else { continue };
            let [drain, gate, source, bulk] = [0, 1, 2, 3].map(|terminal| device.terminals[terminal].as_str());
            let turnable = !POLAR.iter().any(|name| values.contains_key(*name));
            let mut ends = [(drain, BTreeMap::new()), (source, BTreeMap::new())];
            let mut shared = BTreeMap::new();
            for (name, value) in values {
                match end_parameter('M', &name) {
                    (name, Some(end)) => ends[end].1.insert(name, value),
                    (name, None) => shared.insert(name, value),
                };
            }
            if turnable {
                ends.sort();
            }
            let model = device.model.as_deref().map(folded);
            groups.entry((model, [gate, bulk], turnable, ends, shared)).or_default().push((index, multiplier));
        }
        let groups: Vec<_> = groups.into_values().filter(|group| group.len() > 1).collect();
        for group in groups {
            if let Some(text) = total(group.iter().map(|&(_, multiplier)| (multiplier, Number::ONE))) {
                set(&mut self.circuit.devices[group[0].0], "m", text);
                self.merge(&group.iter().map(|(device, _)| *device).collect::<Vec<_>>());
            }
        }
    }

    fn add_widths(&mut self) {
        type Key<'a> = (Option<String>, [&'a str; 2], [(&'a str, bool, bool); 2], Option<Number>);
        let mut groups: BTreeMap<Key<'_>, Vec<Finger>> = BTreeMap::new();
        for (index, device) in self.devices('M') {
            let Some(mut values) = self.values(device) else { continue };
            let Some(multiplier) = take_whole_multiplier(&mut values) else { continue };
            if !is_only(&values, &["w", "l", "ad", "as", "pd", "ps"]) || !number(&values, "w").is_some_and(Number::is_positive) {
                continue;
            }
            let end = |end: usize| (device.terminals[2 * end].as_str(), values.contains_key(AREAS[end]), values.contains_key(PERIMETERS[end]));
            // With both ends on one net, their values decide, so that the sums do not depend on how each is turned.
            let order = |place: usize| (end(place), values.get(AREAS[place]), values.get(PERIMETERS[place]));
            let ends = if order(1) < order(0) { [1, 0] } else { [0, 1] };
            let model = device.model.as_deref().map(folded);
            let key = (model, [device.terminals[1].as_str(), device.terminals[3].as_str()], ends.map(end), number(&values, "l"));
            groups.entry(key).or_default().push(Finger { device: index, values, multiplier, ends });
        }
        let groups: Vec<_> = groups.into_values().filter(|group| group.len() > 1 || group[0].multiplier != Number::ONE).collect();
        for group in groups {
            let sum = |name: &dyn Fn(&Finger) -> &'static str| {
                total(group.iter().filter_map(|finger| Some((number(&finger.values, name(finger))?, finger.multiplier))))
            };
            let first = &group[0];
            let mut texts = vec![("w", sum(&|_| "w"))];
            for (place, names) in [(0, AREAS), (1, AREAS), (0, PERIMETERS), (1, PERIMETERS)] {
                let name = names[first.ends[place]];
                if first.values.contains_key(name) {
                    texts.push((name, sum(&|finger| names[finger.ends[place]])));
                }
            }
            let texts: Option<Vec<_>> = texts.into_iter().map(|(name, text)| Some((name, text?))).collect();
            let Some(texts) = texts else { continue };
            let device = &mut self.circuit.devices[first.device];
            texts.into_iter().for_each(|(name, text)| set(device, name, text));
            unset(device, "m");
            self.merge(&group.iter().map(|finger| finger.device).collect::<Vec<_>>());
        }
    }

    fn add_capacitors(&mut self) {
        let mut groups: BTreeMap<[&str; 2], Vec<(usize, Number, Number)>> = BTreeMap::new();
        for (index, device) in self.devices('C').filter(|(_, device)| device.model.is_none()) {
            let Some(mut values) = self.values(device) else { continue };
            let Some(multiplier) = take_whole_multiplier(&mut values) else { continue };
            let Some(value) = number(&values, "c").filter(|_| values.len() == 1) else { continue };
            let mut nets = [device.terminals[0].as_str(), device.terminals[1].as_str()];
            nets.sort_unstable();
            groups.entry(nets).or_default().push((index, value, multiplier));
        }
        let groups: Vec<_> = groups.into_values().filter(|group| group.len() > 1 || group[0].2 != Number::ONE).collect();
        for group in groups {
            let Some(text) = total(group.iter().map(|&(_, value, multiplier)| (value, multiplier))) else { continue };
            let device = &mut self.circuit.devices[group[0].0];
            set_value(device, text);
            unset(device, "m");
            self.merge(&group.iter().map(|&(device, ..)| device).collect::<Vec<_>>());
        }
    }

    fn add_resistors(&mut self) {
        // The nets, each with the number of terminals on it and the devices of the first two.
        let mut numbers: HashMap<&str, usize> = HashMap::new();
        let mut nets: Vec<(&str, usize, [usize; 2])> = Vec::new();
        for (index, device) in self.circuit.devices.iter().enumerate() {
            for net in &device.terminals {
                let number = *numbers.entry(net).or_insert_with(|| {
                    nets.push((net, 0, [0; 2]));
                    nets.len() - 1
                });
                let (_, count, devices) = &mut nets[number];
                if let Some(place) = devices.get_mut(*count) {
                    *place = index;
                }
                *count += 1;
            }
        }
        // For each resistor that can be merged, its value and the nets of its ends. In the end those are the ends of its chain.
        let mut resistors: BTreeMap<usize, (Number, [usize; 2])> = BTreeMap::new();
        for (index, device) in self.devices('R').filter(|(_, device)| device.model.is_none()) {
            let Some(mut values) = self.values(device) else { continue };
            let plain = take_multiplier(&mut values) == Some(Number::ONE) && values.len() == 1;
            if let Some(value) = number(&values, "r").filter(|_| plain) {
                resistors.insert(index, (value, [0, 1].map(|end| numbers[device.terminals[end].as_str()])));
            }
        }

        let ports: HashSet<&str> = self.circuit.ports.iter().map(String::as_str).collect();
        let mut stands_for: Vec<usize> = (0..self.circuit.devices.len()).collect();
        for (net, &(name, count, devices)) in nets.iter().enumerate() {
            if count != 2 || self.globals.has(name) || ports.contains(name) {
                continue;
            }
            let [a, b] = devices.map(|device| leader(&mut stands_for, device));
            let (first, second) = (a.min(b), a.max(b));
            // At the last net of a ring of resistors, both ends belong to one.
            if first == second {
                continue;
            }
            let (Some(&(value, ends)), Some(&(_, [near, far]))) = (resistors.get(&first), resistors.get(&second)) else { continue };
            let far = if near == net { far } else { near };
            resistors.insert(first, (value, ends.map(|end| if end == net { far } else { end })));
            stands_for[second] = first;
        }

        let mut groups: BTreeMap<usize, Vec<usize>> = BTreeMap::new();
        for device in 0..stands_for.len() {
            groups.entry(leader(&mut stands_for, device)).or_default().push(device);
        }
        let mut merged = Vec::new();
        for (first, group) in groups.into_iter().filter(|(_, group)| group.len() > 1) {
            // A chain merges as a whole or not at all, so that the result does not depend on the order of its resistors.
            let values = group.iter().map(|device| resistors.get(device).map(|&(value, _)| (value, Number::ONE)));
            let sum = values.collect::<Option<Vec<_>>>().and_then(total);
            if let (Some(text), Some((_, ends))) = (sum, resistors.get(&first)) {
                merged.push((group, text, ends.map(|end| nets[end].0.to_owned())));
            }
        }
        for (group, text, ends) in merged {
            let device = &mut self.circuit.devices[group[0]];
            set_value(device, text);
            device.terminals = ends.into();
            self.merge(&group);
        }
    }

    fn finish(mut self) -> Reduced {
        self.changed.sort_unstable();
        let name = |device: &usize| self.circuit.devices[*device].name.clone();
        let merge = |device: &usize| Merge { device: name(device), from: self.from[*device].iter().map(name).collect() };
        let merges = self.changed.iter().map(merge).collect();
        let mut from = self.from.iter();
        self.circuit.devices.retain(|_| from.next().is_some_and(|from| !from.is_empty()));
        Reduced { circuit: self.circuit, merges }
    }
}

/// The device that stands for this one, with the path to it shortened.
fn leader(stands_for: &mut [usize], mut device: usize) -> usize {
    while stands_for[device] != device {
        stands_for[device] = stands_for[stands_for[device]];
        device = stands_for[device];
    }
    device
}

#[cfg(test)]
mod tests;
