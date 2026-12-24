//! Which devices and nets of a layout and a schematic belong together, and what that rests on.
//!
//! [`Mapping`](crate::Mapping) is one possible pairing. Where a circuit is symmetric it holds arbitrary choices, so
//! nothing here comes from it. A group is a cell of the partition after refinement and before the first choice, or
//! else what the labels of the layout say by themselves.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

use siliconcraft_netlist::{is_name, net_key};

use crate::circuit::folded;
use crate::compare::{Compared, Decision, EFFORT, Effort, cells_without, connected_alike};
use crate::extract::Problem as LayoutProblem;
use crate::layout::compare_extracted;
use crate::problem::{Level, Problem};
use crate::{CompareOptions, Extraction, LvsReport, Merge, NetPlace, Result, Side, Source, Verdict};

/// What every group of one comparison rests on, the strongest first.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Basis {
    /// Devices, values, connections and port names agree.
    Match,
    /// Devices, values and connections agree. A port or global name is on one side only.
    ExceptPorts,
    /// Elements and connections agree. Values or models differ somewhere, so members of one group can differ in
    /// them.
    Connections,
    /// The circuits differ, or the comparison did not finish. Only nets with one trusted name on both sides
    /// correspond, and transistors whose terminals are all on such nets. [`correspond`] says when a name is
    /// trusted.
    NamedNets,
}

/// Compared devices that this basis does not tell apart. Each inner list is one compared device: the flat names
/// that were merged into it, or one name if nothing was merged.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DeviceGroup {
    /// In the order of [`Extraction::devices`].
    pub layout: Vec<Vec<String>>,
    /// In the order of the flat netlist.
    pub schematic: Vec<Vec<String>>,
    /// For [`Basis::NamedNets`] only: the bulk was left out, because the taps of the layout do not decide its net.
    pub bulk_open: bool,
}

/// Nets that this basis does not tell apart, by their flat names.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NetGroup {
    /// As [`Extraction::net_name`] spells them, so the ground is `gnd` if a label says so. By number in
    /// [`Extraction::connectivity`].
    pub layout: Vec<String>,
    /// As the flat netlist spells them. The ground has the name of its port at the top, or else `0`.
    pub schematic: Vec<String>,
}

/// Why something has no counterpart that can be named.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Unlinked {
    /// The other side has no device of this element and model.
    NoneOfModel,
    /// No device of the other side is on these named nets. It has `same_model` devices of the model, with those that
    /// were merged counted one by one.
    NoneConnectedAlike { same_model: usize },
    /// It took no part in the comparison.
    NotCompared,
    /// The evidence does not decide it.
    Undetermined,
}

/// Where a device or net is in a [`Correspondence`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Linked {
    /// The position of its group.
    Group(usize),
    None(Unlinked),
}

/// The devices and nets of a layout and a schematic, grouped by what one comparison cannot tell apart.
///
/// A group with one compared device on each side is the only pair that is possible on this [`Basis`]. In a larger
/// one, every true pair is within the group, but the comparison does not say which it is. That is no statement
/// that members can be exchanged: refinement can miss a difference that a longer search would find. Groups are
/// not independent either. If `M1` is one of `{a, b}` and `M2` one of `{c, d}`, not every combination has to
/// be possible.
///
/// One device can stand for several channels on the side of the schematic, and never on that of the layout. So the
/// numbers of devices in a group are the same on both sides only if the values are. [`Self::channels`] gives what can
/// be compared without that.
///
/// What a group says holds under the options of the comparison, and only for the layout that was understood:
/// look at [`Self::findings`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Correspondence {
    basis: Basis,
    findings: usize,
    device_groups: Vec<DeviceGroup>,
    net_groups: Vec<NetGroup>,
    /// By side, then by name in lower case.
    devices: [HashMap<String, Linked>; 2],
    /// By side, then by [`net_key`].
    nets: [HashMap<String, Linked>; 2],
    /// The schematic devices that do not stand for one channel. Nothing if channels were not compared.
    several_channels: Option<HashMap<String, Option<u64>>>,
}

impl Correspondence {
    pub fn basis(&self) -> Basis {
        self.basis
    }

    /// How many [findings](Extraction::findings) the extraction has. If there are any, a part of the layout was not
    /// understood, and nothing here is certain.
    pub fn findings(&self) -> usize {
        self.findings
    }

    /// In the order of their first layout device.
    pub fn device_groups(&self) -> &[DeviceGroup] {
        &self.device_groups
    }

    /// In the order of their first layout net.
    pub fn net_groups(&self) -> &[NetGroup] {
        &self.net_groups
    }

    /// The group of a device by its flat name in any case, also if it was merged into another. The position is one
    /// in [`Self::device_groups`]. A name that neither side has is [`Unlinked::NotCompared`].
    pub fn device(&self, side: Side, name: &str) -> Linked {
        self.devices[side as usize].get(&folded(name)).copied().unwrap_or(Linked::None(Unlinked::NotCompared))
    }

    /// How many channels of a layout a transistor of the schematic stands for, by its flat name in any case: its `m`,
    /// times its gate fingers if its model has [a number of them](CompareOptions::finger_counts). Each transistor of a
    /// layout is one channel.
    ///
    /// Nothing if the comparison does not say. That is so for all of them if widths are added up
    /// ([`AddWidths`](crate::ParallelTransistors::AddWidths)), because one width can be drawn as any number of channels
    /// then. It is also so for an `m` that is ignored or no whole number below 10^18, for a number of fingers that is
    /// ignored, for other elements, and for a name that the schematic does not have.
    pub fn channels(&self, name: &str) -> Option<u64> {
        let (name, several) = (folded(name), self.several_channels.as_ref()?);
        let is_there = self.devices[Side::Schematic as usize].contains_key(&name);
        several.get(&name).copied().unwrap_or(is_there.then_some(1))
    }

    /// The group of a net by its flat name in any case. `0` and `gnd` both stand for the ground, whichever of them the
    /// side has. The position is one in [`Self::net_groups`].
    pub fn net(&self, side: Side, name: &str) -> Linked {
        self.nets[side as usize].get(&net_key(name)).copied().unwrap_or(Linked::None(Unlinked::NotCompared))
    }
}

/// Compare a layout with a netlist, and say which of their devices and nets belong together. The report is the one
/// that [`compare_layout`](crate::compare_layout) gives, and so are the refusals.
///
/// # What the groups rest on
///
/// - [`Basis::Match`]: the verdict is a match, or [`Verdict::Incomplete`] with a match inside.
/// - [`Basis::ExceptPorts`]: a pairing exists that differs only in ports or global names that one side lacks, as
///   after a forgotten label.
/// - [`Basis::Connections`]: a pairing exists if values and models do not count. They never separate the members of
///   a group then, because either side may have them wrong.
/// - [`Basis::NamedNets`]: everything else. The pairs that a mismatch report shows are guesses, and are not used.
///
/// The first three are the cells of the partition after refinement and before any choice. Every possible pairing
/// keeps each device and net in its cell. Ports correspond by name in them, except those whose labels contradict each
/// other: if a name is on several nets that have transistors, or on a net with another name, extraction gives it to
/// one of them, and that would be a guess.
///
/// # Trusted names
///
/// Under [`Basis::NamedNets`], a name is trusted if both sides have it as a port or global net, a label of the view
/// puts it on a net, no net with it has another usable label name, and the mismatches do not say that it is
/// connected as another net is. Then every net with such a label counts as this net, also if one name is on several
/// pieces. `0` and `gnd` are one name, that of the ground ([`is_ground`](siliconcraft_netlist::is_ground)), so a net
/// with both labels has one name. A port `gnd` of a subcircuit that an instance connects to another net is that other
/// net here ([`LvsReport::ground_ports`]).
///
/// A transistor is identified by its model and by the names at its gate, its bulk and its two ends, whose order does
/// not count, because a layout does not say which is the source. All four have to be trusted. If the taps do not
/// decide the bulk of a layout transistor, the bulk is left out for all that agree with it in the rest
/// ([`DeviceGroup::bulk_open`]). Devices with the same identity are one group, however many there are on each side.
///
/// A transistor without a group is missing on the other side only if that can be known. For a schematic one it
/// cannot while a channel in the layout was not understood: that may be the one.
pub fn correspond(layout: &Extraction, schematic: Source<'_>, options: &CompareOptions) -> Result<(LvsReport, Correspondence)> {
    correspond_within(layout, schematic, options, EFFORT)
}

pub(crate) fn correspond_within(
    layout: &Extraction,
    schematic: Source<'_>,
    options: &CompareOptions,
    effort: Effort,
) -> Result<(LvsReport, Correspondence)> {
    let evidence = Evidence::of(layout);
    compare_extracted(layout, schematic, options, effort, |compared| Correspondence::new(compared, &evidence))
}

/// What a layout says beside its netlist.
#[derive(Default)]
pub(crate) struct Evidence<'a> {
    /// For the order of devices and nets. Without it, they stay in the order of the netlist.
    layout: Option<&'a Extraction>,
    findings: usize,
    /// Whether a finding can stand for a transistor that is not in the netlist.
    may_hide_transistors: bool,
    /// The transistors whose bulk is not decided by the taps, by name in lower case.
    open_bulks: HashSet<String>,
    /// Every net with a usable label of the view: its name in the extraction, and the [`net_key`] of each label.
    labelled: Vec<(String, BTreeSet<String>)>,
}

impl<'a> Evidence<'a> {
    fn of(layout: &'a Extraction) -> Self {
        // Bodies that are one piece of silicon and on different nets are as undecided as one with two such taps.
        let mut joined: HashSet<usize> = HashSet::new();
        for finding in layout.findings() {
            if let LayoutProblem::BodiesNotIsolated { bodies, .. } = &finding.problem {
                joined.extend(bodies);
            }
        }
        let is_open = |body: usize| layout.bodies().get(body).is_none_or(|found| found.tap_nets.len() != 1) || joined.contains(&body);
        let labels = |(number, net): (usize, &siliconcraft_connectivity::ExtractedNet)| {
            let names: BTreeSet<String> = net.naming_labels().filter(|label| is_name(&label.text)).map(|label| net_key(&label.text)).collect();
            Some((layout.net_name(number)?.to_owned(), names)).filter(|(_, names)| !names.is_empty())
        };
        Self {
            layout: Some(layout),
            findings: layout.findings().len(),
            may_hide_transistors: layout.findings().iter().any(|finding| finding.problem.may_hide_transistor()),
            open_bulks: layout.devices().iter().filter(|device| is_open(device.body)).map(|device| folded(&device.name)).collect(),
            labelled: layout.connectivity().nets().iter().enumerate().filter_map(labels).collect(),
        }
    }

    fn device_place(&self, name: &str) -> usize {
        self.layout.and_then(|layout| layout.device_number(name)).unwrap_or_default()
    }

    /// Conductors before the bodies that have a net of their own.
    fn net_place(&self, name: &str) -> (bool, usize) {
        match self.layout.and_then(|layout| layout.net(name)) {
            Some(NetPlace::Conductors(net)) => (false, net),
            Some(NetPlace::Body(body)) => (true, body),
            None => Default::default(),
        }
    }

    /// What the extraction calls a net of the compared circuit, which can have `0` for a net labelled `gnd`.
    fn net_name(&self, name: &str) -> Option<&'a str> {
        let layout = self.layout?;
        match layout.net(name)? {
            NetPlace::Conductors(net) => layout.net_name(net),
            NetPlace::Body(_) => None,
        }
    }
}

/// Compared devices by position and nets by name, each for the layout and the schematic.
#[derive(Default)]
struct Links {
    /// With whether the bulk was left out.
    devices: Vec<(bool, [Vec<u32>; 2])>,
    nets: Vec<[Vec<String>; 2]>,
    /// The devices in no group.
    alone: [Vec<(u32, Unlinked)>; 2],
}

impl Correspondence {
    fn new(compared: &Compared<'_, '_>, evidence: &Evidence<'_>) -> Self {
        let Compared { problem, decision, merges, channels, .. } = compared;
        let circuits = &problem.circuits;
        let merged = merges.map(|merges| merges.iter().map(|merge| (merge.device.as_str(), merge)).collect::<HashMap<&str, &Merge>>());
        // What a compared device was made from.
        let parts = |side: usize, device: u32| match merged[side].get(circuits[side].device_name(device)) {
            Some(merge) => merge.from.clone(),
            None => vec![circuits[side].device_name(device).to_owned()],
        };
        let (basis, cells) = basis(compared, evidence);
        let mut links = match &cells {
            Some(cells) => by_cells(problem, cells, evidence),
            None => {
                let has_open_bulk = |device: u32| parts(0, device).iter().any(|name| evidence.open_bulks.contains(&folded(name)));
                by_names(problem, decision, evidence, &has_open_bulk, &|side, device| parts(side, device).len())
            }
        };

        let place = |device: &u32| evidence.device_place(circuits[0].device_name(*device));
        links.devices.iter_mut().for_each(|(_, [layout, _])| layout.sort_by_cached_key(place));
        links.devices.sort_by_cached_key(|(_, [layout, _])| layout.first().map(place));
        links.nets.iter_mut().for_each(|[layout, _]| layout.sort_by_cached_key(|net| evidence.net_place(net)));
        links.nets.sort_by_cached_key(|[layout, _]| layout.first().map(|net| evidence.net_place(net)));

        let expanded = |side: usize, devices: Vec<u32>| devices.into_iter().map(|device| parts(side, device)).collect();
        let mut devices = [HashMap::new(), HashMap::new()];
        for (side, alone) in links.alone.into_iter().enumerate() {
            for (device, reason) in alone {
                devices[side].extend(parts(side, device).iter().map(|name| (folded(name), Linked::None(reason))));
            }
        }
        let mut device_groups = Vec::with_capacity(links.devices.len());
        for (at, (bulk_open, [layout, schematic])) in links.devices.into_iter().enumerate() {
            let group = DeviceGroup { layout: expanded(0, layout), schematic: expanded(1, schematic), bulk_open };
            for (side, members) in [&group.layout, &group.schematic].into_iter().enumerate() {
                devices[side].extend(members.iter().flatten().map(|name| (folded(name), Linked::Group(at))));
            }
            device_groups.push(group);
        }

        let all_nets = |side: usize| circuits[side].nets.iter().map(|net| (net_key(net), Linked::None(Unlinked::Undetermined))).collect();
        let mut nets: [HashMap<String, Linked>; 2] = [all_nets(0), all_nets(1)];
        let mut net_groups = Vec::with_capacity(links.nets.len());
        for (at, [layout, schematic]) in links.nets.into_iter().enumerate() {
            for (side, names) in [&layout, &schematic].into_iter().enumerate() {
                nets[side].extend(names.iter().map(|name| (net_key(name), Linked::Group(at))));
            }
            net_groups.push(NetGroup { layout, schematic });
        }
        Self { basis, findings: evidence.findings, device_groups, net_groups, devices, nets, several_channels: channels.cloned() }
    }
}

/// The strongest basis that this comparison has, with the cells unless only names are left. This searches at most
/// once more.
fn basis(compared: &Compared<'_, '_>, evidence: &Evidence<'_>) -> (Basis, Option<[Vec<u32>; 2]>) {
    let Compared { problem, decision, effort, .. } = compared;
    let (basis, cells) = match (&decision.verdict, &decision.cells) {
        (Verdict::Matched(_), Some(cells)) => (Basis::Match, cells.clone()),
        (_, Some(cells)) => (Basis::ExceptPorts, cells.clone()),
        (Verdict::Undecided { .. }, None) => return (Basis::NamedNets, None),
        (_, None) => match connected_alike(problem, *effort) {
            Some(cells) => (Basis::Connections, cells),
            None => return (Basis::NamedNets, None),
        },
    };
    let contradicted = contradicted_ports(problem, evidence);
    if contradicted.is_empty() {
        return (basis, Some(cells));
    }
    let level = if basis == Basis::Connections { Level::Element } else { Level::Exact };
    match cells_without(problem, level, |net| contradicted.contains(&net)) {
        Some(cells) => (basis, Some(cells)),
        None => (Basis::NamedNets, None),
    }
}

/// The compared layout nets whose name another compared net has a label for, and those that have another name as well.
fn contradicted_ports(problem: &Problem<'_>, evidence: &Evidence<'_>) -> HashSet<u32> {
    let layout = &problem.circuits[0];
    let compared: HashSet<String> = layout.nets.iter().map(|net| net_key(net)).collect();
    let mut contradicted = HashSet::new();
    for (net, names) in evidence.labelled.iter().map(|(net, names)| (net_key(net), names)).filter(|(net, _)| compared.contains(net)) {
        for name in names.iter().filter(|name| names.len() > 1 || **name != net) {
            contradicted.extend(layout.named.get(name).map(|named| named.net));
        }
    }
    contradicted
}

/// The devices and nets of each cell.
fn by_cells(problem: &Problem<'_>, cells: &[Vec<u32>; 2], evidence: &Evidence<'_>) -> Links {
    let mut devices = Classes::default();
    let mut nets = Classes::default();
    for (side, cells) in cells.iter().enumerate() {
        let (of_devices, of_nets) = cells.split_at(problem.device_count(side));
        of_devices.iter().zip(0..).for_each(|(&cell, device)| devices.add(cell, side, device));
        for (&cell, net) in of_nets.iter().zip(0..) {
            let name = problem.circuits[side].net_name(net);
            let spelled = if side == 0 { evidence.net_name(name) } else { None };
            nets.add(cell, side, spelled.unwrap_or(name).to_owned());
        }
    }
    Links { devices: devices.list.into_iter().map(|members| (false, members)).collect(), nets: nets.list, alone: Default::default() }
}

/// Members of both sides under one key, in the order in which the keys came up.
struct Classes<K, V> {
    index: HashMap<K, usize>,
    list: Vec<[Vec<V>; 2]>,
}

impl<K, V> Default for Classes<K, V> {
    fn default() -> Self {
        Self { index: HashMap::new(), list: Vec::new() }
    }
}

impl<K: Eq + std::hash::Hash, V> Classes<K, V> {
    fn add(&mut self, key: K, side: usize, member: V) {
        let next = self.list.len();
        let at = *self.index.entry(key).or_insert(next);
        if at == next {
            self.list.push(Default::default());
        }
        self.list[at][side].push(member);
    }
}

/// The number of a trusted name.
type Name = u32;
/// What identifies a transistor by names: the model, the gate, the two ends in order, and the bulk unless it is
/// left out.
type Key = (u32, Name, [Name; 2], Option<Name>);

/// What the labels alone say. `parts` gives the number of devices that a compared one was made from.
fn by_names(
    problem: &Problem<'_>,
    decision: &Decision,
    evidence: &Evidence<'_>,
    has_open_bulk: &dyn Fn(u32) -> bool,
    parts: &dyn Fn(usize, u32) -> usize,
) -> Links {
    let circuits = &problem.circuits;
    // Under each label name by its key, the nets with it, and whether one of them has another name too.
    let mut labels: BTreeMap<&str, (bool, Vec<&str>)> = BTreeMap::new();
    for (net, names) in &evidence.labelled {
        for name in names {
            let (is_doubtful, nets) = labels.entry(name).or_default();
            *is_doubtful |= names.len() > 1;
            nets.push(net);
        }
    }
    let is_common = |name: &str| circuits.iter().all(|circuit| circuit.named.contains_key(name));
    labels.retain(|&name, (is_doubtful, _)| !*is_doubtful && is_common(name) && !decision.misplaced.contains(name));

    let mut names: [Vec<Option<Name>>; 2] = circuits.each_ref().map(|circuit| vec![None; circuit.nets.len()]);
    let mut nets = Vec::with_capacity(labels.len());
    let mut on_layout: HashMap<String, Name> = HashMap::new();
    for (number, (name, (_, on))) in (0..).zip(labels) {
        on_layout.extend(on.iter().map(|&net| (net_key(net), number)));
        let schematic = circuits[1].named.get(name).map(|named| named.net);
        if let Some(net) = schematic {
            names[1][net as usize] = Some(number);
        }
        let schematic = schematic.map(|net| circuits[1].net_name(net).to_owned());
        nets.push([on.into_iter().map(str::to_owned).collect(), schematic.into_iter().collect()]);
    }
    names[0].iter_mut().zip(&circuits[0].nets).for_each(|(name, net)| *name = on_layout.get(&net_key(net)).copied());

    let mut models: BTreeMap<(char, Option<String>), u32> = BTreeMap::new();
    let mut model_of = Vec::with_capacity(problem.kinds.len());
    for kind in &problem.kinds {
        let next = models.len() as u32;
        model_of.push(*models.entry((kind.element, kind.model.as_deref().map(folded))).or_insert(next));
    }
    let model = |side: usize, device: u32| model_of[circuits[side].devices[device as usize].0 as usize];
    // The key without the bulk, and the name of the bulk.
    let key = |side: usize, device: u32| -> Option<(Key, Option<Name>)> {
        if problem.kind(side, device).element != 'M' {
            return None;
        }
        let &[drain, gate, source, bulk] = problem.nets(side, device) else { return None };
        let name = |net: u32| names[side][net as usize];
        let mut ends = [name(drain)?, name(source)?];
        ends.sort_unstable();
        Some(((model(side, device), name(gate)?, ends, None), name(bulk)))
    };
    let devices = |side: usize| 0..problem.device_count(side) as u32;
    let open: HashSet<Key> = devices(0).filter(|&device| has_open_bulk(device)).filter_map(|device| Some(key(0, device)?.0)).collect();
    let full_key = |side: usize, device: u32| {
        let (without_bulk, bulk) = key(side, device)?;
        let (model, gate, ends, _) = without_bulk;
        if open.contains(&without_bulk) { Some(without_bulk) } else { Some((model, gate, ends, Some(bulk?))) }
    };

    let mut counts = [vec![0_usize; models.len()], vec![0; models.len()]];
    let mut keyed: Classes<Key, u32> = Classes::default();
    let mut without_key: [Vec<u32>; 2] = Default::default();
    for side in [0, 1] {
        for device in devices(side) {
            counts[side][model(side, device) as usize] += parts(side, device);
            match full_key(side, device) {
                Some(key) => keyed.add(key, side, device),
                None => without_key[side].push(device),
            }
        }
    }
    let unlinked = |side: usize, device: u32, has_key: bool| {
        // A layout never shows an element other than a transistor, whether it is drawn or not.
        let may_be_missed = side == 1 && (evidence.may_hide_transistors || problem.kind(side, device).element != 'M');
        match counts[1 - side][model(side, device) as usize] {
            _ if may_be_missed => Unlinked::Undetermined,
            0 => Unlinked::NoneOfModel,
            same_model if has_key => Unlinked::NoneConnectedAlike { same_model },
            _ => Unlinked::Undetermined,
        }
    };
    let mut links = Links { nets, ..Links::default() };
    let left_out: HashSet<usize> = keyed.index.iter().filter(|((.., bulk), _)| bulk.is_none()).map(|(_, &at)| at).collect();
    for (at, members) in keyed.list.into_iter().enumerate() {
        if members.iter().all(|side| !side.is_empty()) {
            links.devices.push((left_out.contains(&at), members));
            continue;
        }
        for (side, members) in members.into_iter().enumerate() {
            links.alone[side].extend(members.into_iter().map(|device| (device, unlinked(side, device, true))));
        }
    }
    for (side, members) in without_key.into_iter().enumerate() {
        links.alone[side].extend(members.into_iter().map(|device| (device, unlinked(side, device, false))));
    }
    links
}

#[cfg(test)]
mod tests;
