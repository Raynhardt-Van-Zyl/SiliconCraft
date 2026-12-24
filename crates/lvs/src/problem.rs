//! Two circuits as a graph problem: which devices are of one class, and which nets are anchored by name.

use std::collections::BTreeMap;

use siliconcraft_netlist::net_key;

use crate::circuit::{Circuit, Kind, Kinds, Parameter, Rules, Value, ends, folded};
use crate::number::Number;
use crate::partition::Graph;

/// How much of a device has to agree before it can correspond.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Level {
    /// The model and every parameter within its tolerance.
    Exact,
    /// As `Exact`, but classes that one side has more of than the other are one class for each element.
    Merged,
    /// The element and its terminal count.
    Element,
}

/// Everything a comparison works on. Side 0 is the layout and side 1 the schematic.
pub(crate) struct Problem<'a> {
    pub(crate) circuits: [Circuit<'a>; 2],
    pub(crate) kinds: Vec<Kind>,
    pub(crate) rules: Rules,
    /// Pairs of nets that both sides give the same port or global name.
    pub(crate) common: Vec<(u32, u32)>,
    /// For each kind, the class of devices that could correspond within the tolerances.
    exact: Vec<u32>,
    /// For each kind, the labels of its two ends. Ends with different parameters differ.
    end_labels: Vec<[u32; 2]>,
    /// The number of classes in `exact`.
    classes: u32,
    /// Whether a class holds a layout and a schematic value that are not within tolerance of each other.
    /// Being within a tolerance is not transitive, so chains of close values share a class.
    pub(crate) loose: bool,
    /// For each kind, its place when kinds are sorted by their values.
    value_order: Vec<u32>,
}

/// Labels of terminals with a fixed role are the terminal's position, and labels of ends that can change
/// places start here. This is the only such label if their parameters do not count.
pub(crate) const END_LABELS: u32 = 4;

impl<'a> Problem<'a> {
    pub(crate) fn new(circuits: [Circuit<'a>; 2], kinds: Kinds<'a>, rules: Rules) -> Self {
        let kinds = kinds.list;
        let mut used = vec![[false; 2]; kinds.len()];
        for (side, circuit) in circuits.iter().enumerate() {
            circuit.devices.iter().for_each(|(kind, _)| used[*kind as usize][side] = true);
        }
        let chains = Chains::new(&kinds, &used, &rules);

        let mut end_classes = BTreeMap::new();
        let mut classes = BTreeMap::new();
        let mut end_labels = Vec::with_capacity(kinds.len());
        let mut exact = Vec::with_capacity(kinds.len());
        for kind in &kinds {
            let mut label = |end: usize| {
                let next = END_LABELS + end_classes.len() as u32;
                *end_classes.entry(chains.class(kind.element, &kind.ends[end])).or_insert(next)
            };
            let labels = [label(0), label(1)];
            // Which end has which label matters only when the ends cannot change places.
            let fixed = (!kind.turnable).then_some(labels);
            let model = kind.model.as_deref().map(folded);
            let next = classes.len() as u32;
            let class = (kind.element, kind.terminals, model, chains.class(kind.element, &kind.shared), fixed);
            exact.push(*classes.entry(class).or_insert(next));
            end_labels.push(labels);
        }

        let mut by_value: Vec<usize> = (0..kinds.len()).collect();
        by_value.sort_by_key(|&kind| {
            let kind = &kinds[kind];
            let parameters = kind.shared.iter().chain(&kind.ends[0]).chain(&kind.ends[1]);
            (kind.element, parameters.map(|parameter| (&parameter.name, &parameter.value)).collect::<Vec<_>>())
        });
        let mut value_order = vec![0; kinds.len()];
        by_value.iter().enumerate().for_each(|(place, &kind)| value_order[kind] = place as u32);

        let [layout, schematic] = &circuits;
        let common = layout.named.iter().filter_map(|(name, named)| Some((named.net, schematic.named.get(name)?.net))).collect();
        let (classes, loose) = (classes.len() as u32, chains.loose);
        Self { circuits, kinds, rules, common, exact, end_labels, classes, loose, value_order }
    }

    /// Whether both sides have the same port names and the same global names.
    pub(crate) fn have_same_ports(&self) -> bool {
        let [layout, schematic] = self.circuits.each_ref().map(|circuit| circuit.named.iter().map(|(name, named)| (name, named.port)));
        layout.eq(schematic)
    }

    pub(crate) fn device_count(&self, side: usize) -> usize {
        self.circuits[side].devices.len()
    }

    pub(crate) fn kind(&self, side: usize, device: u32) -> &Kind {
        &self.kinds[self.circuits[side].devices[device as usize].0 as usize]
    }

    /// The nets of a device.
    pub(crate) fn nets(&self, side: usize, device: u32) -> &[u32] {
        let (kind, nets) = &self.circuits[side].devices[device as usize];
        &nets[..self.kinds[*kind as usize].terminals]
    }

    /// The class of every device, equal for devices that agree at this level.
    pub(crate) fn device_classes(&self, level: Level) -> [Vec<u32>; 2] {
        let mut difference = vec![0_i64; self.classes as usize];
        for (side, sign) in [(0, 1), (1, -1)] {
            self.circuits[side].devices.iter().for_each(|(kind, _)| difference[self.exact[*kind as usize] as usize] += sign);
        }
        let class = |kind: u32| {
            let (exact, Kind { element, terminals, .. }) = (self.exact[kind as usize], &self.kinds[kind as usize]);
            if level == Level::Exact || (level == Level::Merged && difference[exact as usize] == 0) {
                return exact;
            }
            self.classes + *element as u32 * 8 + *terminals as u32
        };
        self.circuits.each_ref().map(|circuit| circuit.devices.iter().map(|(kind, _)| class(*kind)).collect())
    }

    /// A colour for every vertex. With `anchored`, nets of one name have a colour to themselves.
    pub(crate) fn colours(&self, level: Level, anchored: bool) -> [Vec<u32>; 2] {
        self.colours_where(level, |_| anchored)
    }

    /// A colour for every vertex. Of the nets with one name, those have a colour to themselves for which `anchored`
    /// holds, given the layout net.
    pub(crate) fn colours_where(&self, level: Level, anchored: impl Fn(u32) -> bool) -> [Vec<u32>; 2] {
        let mut colours = self.device_classes(level);
        let plain = colours.iter().flatten().max().map_or(0, |&class| class + 1);
        for (side, colours) in colours.iter_mut().enumerate() {
            let devices = colours.len();
            colours.resize(devices + self.circuits[side].nets.len(), plain);
            for (index, pair) in self.common.iter().enumerate().filter(|(_, pair)| anchored(pair.0)) {
                colours[devices + [pair.0, pair.1][side] as usize] = plain + 1 + index as u32;
            }
        }
        colours
    }

    /// Both circuits as graphs. Ends that can change places have equal labels, apart from their
    /// parameters if `exact`.
    pub(crate) fn graphs(&self, exact: bool) -> [Graph; 2] {
        [0, 1].map(|side| {
            let terminals: Vec<Vec<(u32, u32)>> = (0..self.device_count(side) as u32).map(|device| self.terminals(side, device, exact)).collect();
            Graph::new(terminals.iter().map(Vec::as_slice), self.circuits[side].nets.len())
        })
    }

    fn terminals(&self, side: usize, device: u32, exact: bool) -> Vec<(u32, u32)> {
        let kind = self.circuits[side].devices[device as usize].0 as usize;
        let mut terminals: Vec<_> = self.nets(side, device).iter().zip(0..).map(|(&net, position)| (net, position)).collect();
        if let Some(ends) = ends(self.kinds[kind].element).filter(|_| self.kinds[kind].turnable || !exact) {
            for (end, terminal) in ends.into_iter().enumerate() {
                terminals[terminal].1 = if exact { self.end_labels[kind][end] } else { END_LABELS };
            }
        }
        terminals
    }

    /// For every vertex, its place when devices are sorted by their values, and then by position.
    pub(crate) fn value_order(&self) -> [Vec<u32>; 2] {
        [0, 1].map(|side| {
            let devices = &self.circuits[side].devices;
            let mut sorted: Vec<usize> = (0..devices.len()).collect();
            sorted.sort_by_key(|&device| self.value_order[devices[device].0 as usize]);
            let mut order: Vec<u32> = (0..(devices.len() + self.circuits[side].nets.len()) as u32).collect();
            sorted.iter().enumerate().for_each(|(place, &device)| order[device] = place as u32);
            order
        })
    }

    /// For every layout vertex, a schematic vertex with the same name.
    pub(crate) fn same_names(&self) -> Vec<Option<u32>> {
        let [layout, schematic] = &self.circuits;
        let positions = |names: &mut dyn Iterator<Item = String>| names.zip(0..).collect::<BTreeMap<String, u32>>();
        let devices = positions(&mut schematic.source.devices.iter().map(|device| folded(&device.name)));
        let nets = positions(&mut schematic.nets.iter().map(|net| net_key(net)));
        let first_net = schematic.devices.len() as u32;
        let same_device = layout.source.devices.iter().map(|device| devices.get(&folded(&device.name)).copied());
        same_device.chain(layout.nets.iter().map(|net| nets.get(&net_key(net)).map(|net| first_net + net))).collect()
    }
}

/// A parameter list with each number replaced by the chain it belongs to.
type ParameterClass = Vec<(String, std::result::Result<usize, String>)>;

/// The numbers of each parameter, cut into chains of values that a tolerance links.
///
/// Devices in different classes never correspond, because every value between a layout value `a` and a
/// schematic value `b` within the tolerance `t` of it is in their chain. Take neighbours `x < y` between
/// them, all positive. If `b` is the smaller one, `y - x <= a - b <= t b <= t y`. Otherwise
/// `x >= a >= (1 - t) b >= (1 - t) y`, so `y - x <= t y`. Either way `x` and `y` are linked. Negative values
/// mirror this, and `t < 1` keeps `a` and `b` on one side of zero.
struct Chains {
    /// The first value of each chain, by element and parameter.
    starts: BTreeMap<(char, String), Vec<Number>>,
    loose: bool,
}

impl Chains {
    fn new(kinds: &[Kind], used: &[[bool; 2]], rules: &Rules) -> Self {
        let mut numbers: BTreeMap<(char, String), Vec<(Number, usize)>> = BTreeMap::new();
        for (kind, used) in kinds.iter().zip(used) {
            for parameter in kind.shared.iter().chain(&kind.ends[0]).chain(&kind.ends[1]) {
                if let Value::Number(value) = parameter.value {
                    let list = numbers.entry((kind.element, parameter.name.clone())).or_default();
                    list.extend((0..2).filter(|&side| used[side]).map(|side| (value, side)));
                }
            }
        }

        let mut chains = Self { starts: BTreeMap::new(), loose: false };
        for ((element, parameter), mut values) in numbers {
            let ppm = rules.ppm(element, &parameter);
            values.sort_unstable();
            let mut starts = Vec::new();
            for chain in values.chunk_by(|(a, _), (b, _)| a.is_within(*b, ppm) || b.is_within(*a, ppm)) {
                starts.push(chain[0].0);
                let of = |side: usize| chain.iter().filter(move |value| value.1 == side).map(|value| value.0);
                // The limits of a tolerance grow with the value, so the extremes decide for all pairs.
                if let (Some(low), Some(high), Some(first), Some(last)) = (of(0).min(), of(0).max(), of(1).min(), of(1).max()) {
                    chains.loose |= !low.is_within(last, ppm) || !high.is_within(first, ppm);
                }
            }
            chains.starts.insert((element, parameter), starts);
        }
        chains
    }

    fn class(&self, element: char, parameters: &[Parameter]) -> ParameterClass {
        let class = |parameter: &Parameter| match &parameter.value {
            Value::Number(value) => {
                let starts = self.starts.get(&(element, parameter.name.clone()));
                Ok(starts.map_or(0, |starts| starts.partition_point(|start| start <= value)))
            }
            Value::Text(text) => Err(text.clone()),
        };
        parameters.iter().map(|parameter| (parameter.name.clone(), class(parameter))).collect()
    }
}

#[cfg(test)]
mod tests;
