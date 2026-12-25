//! From a schematic instance or net to its place in the layout, and back (DESIGN_SPEC.md §4.1 and §4.2).
//!
//! Nothing in a project links the two. [`Session::cross_probe`] compares them once, and every lookup after that reads
//! the result. A link is a group that the comparison cannot tell apart, never one of several possible pairs.
//! `docs/adr/0007-cross-probing.md` has the reasons.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::sync::Arc;

use siliconcraft_database::{Instance, Provenance, Shape};
use siliconcraft_geometry::{AngleClass, Rect, Slab, Slabs, decompose_rectangles};
use siliconcraft_lvs::{self as lvs, Correspondence, ExtractedDevice, Linked, Side, Unlinked};
use siliconcraft_schematic::{self as schematic, MAX_PATH_STEPS, NetlistNames};
use siliconcraft_spatial::{Entry, RTree};

use crate::{
    Basis, CompareOptions, Extraction, Geometry, InstanceId, LayerId, LvsReport, LvsSource, NetName, NetPlace, PathStep, PlacedShape, Point, Refusal,
    Result, SchematicNetPlace, Session, Transform, ViewId, ViewKind,
};

/// The most devices and nets of both sides together in one answer. Every device under an asked instance counts too.
pub const MAX_LISTED: usize = 1 << 18;
/// The most channels, shapes and groups of shapes whose bounding boxes one lookup looks at.
pub const MAX_PROBE_HITS: usize = 1 << 22;

mod shapes;

use shapes::ShapeIndex;

/// What one lookup may take.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Limits {
    pub(crate) listed: usize,
    pub(crate) hits: usize,
    /// The instances in the paths of all schematic objects of one answer.
    pub(crate) steps: usize,
}

const LIMITS: Limits = Limits { listed: MAX_LISTED, hits: MAX_PROBE_HITS, steps: MAX_PATH_STEPS };

/// A finished comparison of a layout with a schematic, for lookups in both directions.
///
/// It belongs to the session and the revision that it was made in. After an edit in any cell, an undo or a redo,
/// every lookup refuses it as a [conflict](Refusal::Conflict): make a new one with [`Session::cross_probe`]. Saving
/// changes no revision and keeps it usable. It holds the whole [`Extraction`], so keep one and not many.
#[derive(Debug)]
pub struct CrossProbe {
    /// Held, so that no other session can get the same address.
    session: Arc<()>,
    layout: ViewId,
    schematic: ViewId,
    extraction: Extraction,
    report: LvsReport,
    links: Correspondence,
    names: NetlistNames,
    shapes: ShapeIndex,
    /// The channel of each transistor, by its position in the extraction.
    channels: RTree<usize>,
    pub(crate) limits: Limits,
}

impl CrossProbe {
    /// The revision and the PDK that both sides were read at.
    pub fn provenance(&self) -> &Provenance {
        self.extraction.provenance()
    }

    /// The layout and the schematic.
    pub fn views(&self) -> (ViewId, ViewId) {
        (self.layout, self.schematic)
    }

    /// The report of the comparison, with the options that every link holds under. Its mapping is one possible
    /// pairing and has arbitrary choices where the circuit is symmetric, so it is not a source of links.
    /// [`LvsReport::ground_ports`] is empty, because no drawn cell with such a port gets a netlist.
    pub fn report(&self) -> &LvsReport {
        &self.report
    }

    /// The transistors and nets of the layout. A layout net of an answer has its shapes here, in
    /// [`Extraction::connectivity`].
    pub fn extraction(&self) -> &Extraction {
        &self.extraction
    }

    /// What all links rest on.
    pub fn basis(&self) -> Basis {
        self.links.basis()
    }
}

/// A transistor of the layout.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlacedDevice {
    /// Its name in the extraction, after the lower left corner of its channel.
    pub name: String,
    /// The PDK device that it was recognised as.
    pub device: String,
    pub active: LayerId,
    pub gate: LayerId,
    /// The active under the gate, exact and in the coordinates of the top layout. This is not the outline of the
    /// device: contacts, source, drain and implants are around it.
    pub channel: Rect,
}

impl From<&ExtractedDevice> for PlacedDevice {
    fn from(device: &ExtractedDevice) -> Self {
        let ExtractedDevice { name, device, active, gate, channel, .. } = device;
        Self { name: name.clone(), device: device.clone(), active: *active, gate: *gate, channel: *channel }
    }
}

/// A device of the schematic.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DrawnDevice {
    /// The instances from the top schematic down, with the device last.
    pub path: Vec<InstanceId>,
    /// The PDK device.
    pub device: String,
    /// How many channels a layout has to have for it: its `m`, times its gate fingers. `None` if the comparison does not
    /// say, as [`Correspondence::channels`] explains.
    pub channels: Option<u64>,
}

/// Transistors of both sides that belong together as a group. Each inner list is one device of the comparison: the
/// transistors that were merged into it, or a single one.
///
/// With one on each side, no other pair is possible. In a larger group the comparison cannot tell the members apart,
/// so the counterpart of each is one of the other side. It does not say that they can be exchanged. Groups depend
/// on each other: if `M1` is one of `{a, b}` and `M2` one of `{c, d}`, not every combination has to be possible.
///
/// A transistor of the layout is one channel, and an instance of the schematic can stand for several. So the lengths of
/// the two lists say nothing about how much is drawn, unless the values agree. [`Self::channels`] and
/// [`Self::is_whole`] do.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DeviceLink {
    pub basis: Basis,
    /// How many places of the layout were not understood. If there are any, nothing is certain.
    pub findings: usize,
    /// The bulk was not compared, because the taps in the layout do not decide which net it is on.
    pub bulk_open: bool,
    /// The sides have different PDK devices, or not as many of each, or different ones were merged into one. A comparison
    /// does not see that: devices can share a model, and [`Basis::Connections`] ignores models.
    pub other_type: bool,
    /// In the order of the extraction.
    pub layout: Vec<Vec<PlacedDevice>>,
    /// In the order of the netlist.
    pub schematic: Vec<Vec<DrawnDevice>>,
}

impl DeviceLink {
    /// Whether it comes from a layout that matches as a whole, with the same PDK devices.
    pub fn is_match(&self) -> bool {
        self.basis == Basis::Match && self.findings == 0 && !self.other_type
    }

    /// How many channels the layout has here, and how many all instances here ask for together. That is not known if one of
    /// them does not say.
    pub fn channels(&self) -> (u64, Option<u64>) {
        let drawn = self.layout.iter().map(|merged| merged.len() as u64).sum();
        (drawn, self.schematic.iter().flatten().try_fold(0_u64, |sum, device| sum.checked_add(device.channels?)))
    }

    /// Whether the layout is known to have all channels of these instances and no more.
    ///
    /// - With [`Basis::NamedNets`] all members are on the same nets, so both sides need the same number together.
    /// - Otherwise they can be on different ones, where a channel too many does not stand for one that is missing elsewhere.
    ///   Nothing says which is which, so every member of both sides needs the same number.
    /// - If a number is not known, the values still agree with [`Basis::Match`] and [`Basis::ExceptPorts`]. So the added
    ///   widths do, and it is all there. A comparison that ignores `m` or `w` says as little about it here as anywhere.
    pub fn is_whole(&self) -> bool {
        if self.basis == Basis::NamedNets {
            let (drawn, asked) = self.channels();
            return asked == Some(drawn);
        }
        let of_one = |merged: &Vec<DrawnDevice>| merged.iter().try_fold(0_u64, |sum, device| sum.checked_add(device.channels?));
        let asked: Option<Vec<u64>> = self.schematic.iter().map(of_one).collect();
        let is_equal = match asked {
            Some(asked) => {
                let mut each = self.layout.iter().map(|merged| merged.len() as u64).chain(asked);
                let first = each.next();
                each.all(|channels| Some(channels) == first)
            }
            None => self.basis != Basis::Connections,
        };
        self.layout.len() == self.schematic.len() && is_equal
    }

    /// Whether a match leaves one instance and what is drawn for it, which can be several merged fingers.
    pub fn is_certain(&self) -> bool {
        self.is_match() && self.is_whole() && matches!(&self.schematic[..], [only] if only.len() == 1)
    }
}

/// Why something has no counterpart. Only the first two are statements about the design.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NoLink {
    /// The other side has no device of this model: it is not drawn, or is extra in the layout.
    NoneOfModel,
    /// The other side has `same_model` devices of the model, and none with these connections.
    NoneConnectedAlike { same_model: usize },
    /// The technology says of no layout that it is this device. If it is drawn, it was read as wires or not at all.
    NotExtracted,
    /// It took no part in the comparison, such as a piece of metal or a wire without a device.
    NotCompared,
    /// What is known does not decide it.
    Undetermined,
}

impl From<Unlinked> for NoLink {
    fn from(reason: Unlinked) -> Self {
        match reason {
            Unlinked::NoneOfModel => Self::NoneOfModel,
            Unlinked::NoneConnectedAlike { same_model } => Self::NoneConnectedAlike { same_model },
            Unlinked::NotCompared => Self::NotCompared,
            Unlinked::Undetermined => Self::Undetermined,
        }
    }
}

/// Where a device or a placed cell of the schematic is in the layout.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InstanceAnswer {
    /// The groups with a device under the asked instance, each once, by its first such device in the netlist.
    pub links: Vec<DeviceLink>,
    /// The devices without a counterpart, in the order of the netlist.
    pub unlinked: Vec<(DrawnDevice, NoLink)>,
    /// Around the channels of all groups that belong to the asked instance alone. `None` if there are none.
    pub bounds: Option<Rect>,
    /// Whether `bounds` is known to be around all transistors of the asked instance and no others: each of its devices has
    /// a counterpart, and each group belongs to it alone and [is whole](DeviceLink::is_whole).
    pub complete: bool,
}

impl InstanceAnswer {
    /// Whether the layout matches, and the transistors here are those of the asked instance and all of them.
    pub fn is_certain(&self) -> bool {
        self.complete && self.links.iter().all(DeviceLink::is_match)
    }
}

/// A net of the layout.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlacedNet {
    /// Its name in the extraction, as its label spells it if it has one.
    pub name: String,
    /// Where it is. Its shapes are in [`CrossProbe::extraction`]. `None` for a port of the view that is on no net of
    /// its own: no label puts it on one, or the net has another name as well and is shown by that. Both are findings.
    pub place: Option<NetPlace>,
    /// Around what conducts, without the parts of a shape that are on other nets. `None` for a port without a place,
    /// and for a well or the substrate whose taps do not say which net it is on.
    pub bounds: Option<Rect>,
}

/// Nets of both sides that belong together as a group. What is said about groups of [`DeviceLink`] holds here too.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NetLink {
    pub basis: Basis,
    pub findings: usize,
    /// By number in the extraction.
    pub layout: Vec<PlacedNet>,
    /// The outermost place of each net.
    pub schematic: Vec<SchematicNetPlace>,
}

impl NetLink {
    /// Whether the layout matches and leaves one net on each side.
    pub fn is_certain(&self) -> bool {
        self.basis == Basis::Match && self.findings == 0 && self.layout.len() == 1 && self.schematic.len() == 1
    }
}

/// The counterpart of a net.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NetCounterpart {
    /// The nets of one group share it, so an answer with all of them is no longer than the group.
    Link(Arc<NetLink>),
    None(NoLink),
}

impl NetCounterpart {
    pub fn is_certain(&self) -> bool {
        matches!(self, Self::Link(link) if link.is_certain())
    }
}

/// What a point or a placed shape of the layout belongs to. Empty lists say that there is nothing.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlaceAnswer {
    /// The transistors whose channels are there, in the order of the extraction.
    pub here: Vec<PlacedDevice>,
    /// Their groups, each once.
    pub links: Vec<DeviceLink>,
    /// Those without a counterpart.
    pub unlinked: Vec<(PlacedDevice, NoLink)>,
    /// The nets by number, each with the layers that it has there.
    pub nets: Vec<(Vec<LayerId>, PlacedNet, NetCounterpart)>,
}

impl PlaceAnswer {
    /// Whether something is there, and all of it has one certain counterpart.
    pub fn is_certain(&self) -> bool {
        let is_empty = self.here.is_empty() && self.nets.is_empty();
        let all_nets = self.nets.iter().all(|(_, _, counterpart)| counterpart.is_certain());
        !is_empty && self.unlinked.is_empty() && self.links.iter().all(DeviceLink::is_certain) && all_nets
    }
}

/// Counts what goes into one answer before it is built.
struct Budget {
    what: &'static str,
    limits: Limits,
    listed: usize,
    steps: usize,
}

impl Budget {
    fn new(what: &'static str, probe: &CrossProbe) -> Self {
        Self { what, limits: probe.limits, listed: 0, steps: 0 }
    }

    /// Count names of the layout.
    fn list(&mut self, count: usize) -> Result<()> {
        self.listed = self.listed.saturating_add(count);
        if self.listed > self.limits.listed {
            let reason = format!("the answer has {} devices and nets or more, above the limit of {}", self.listed, self.limits.listed);
            return Err(Refusal::unsupported(self.what, reason));
        }
        Ok(())
    }

    /// Count flat names of the schematic. The path of each has as many instances as the name has dots, or one more for a
    /// device at the top.
    fn list_paths<'n>(&mut self, names: impl ExactSizeIterator<Item = &'n String>) -> Result<()> {
        self.list(names.len())?;
        for name in names {
            self.steps = self.steps.saturating_add(name.bytes().filter(|&byte| byte == b'.').count().max(1));
        }
        if self.steps > self.limits.steps {
            let reason = format!("the paths in the answer have {} instances together, above the limit of {}", self.steps, self.limits.steps);
            return Err(Refusal::unsupported(self.what, reason));
        }
        Ok(())
    }
}

/// Whether the sides of a group can differ in their PDK devices, whatever their models. In a group with as many compared
/// devices on both sides, each PDK device has to be there as often. In every group each needs as many channels, if the
/// sides have as many in all: `m=2` of one device stands for two of its channels. If something is missing or extra, only
/// a device that one side does not have at all counts. One that was merged from several PDK devices does not say how
/// much of each it has.
fn have_other_types(layout: &[Vec<PlacedDevice>], schematic: &[Vec<DrawnDevice>]) -> bool {
    let mut types: [Vec<BTreeSet<&str>>; 2] = [
        layout.iter().map(|merged| merged.iter().map(|device| device.device.as_str()).collect()).collect(),
        schematic.iter().map(|merged| merged.iter().map(|device| device.device.as_str()).collect()).collect(),
    ];
    if types.iter().flatten().any(|merged| merged.len() > 1) {
        return true;
    }
    if layout.len() == schematic.len() {
        types.iter_mut().for_each(|side| side.sort_unstable());
        if types[0] != types[1] {
            return true;
        }
    }
    let mut drawn: BTreeMap<&str, u64> = BTreeMap::new();
    layout.iter().flatten().for_each(|device| *drawn.entry(&device.device).or_default() += 1);
    let asked = schematic.iter().flatten().try_fold(BTreeMap::new(), |mut asked: BTreeMap<&str, u64>, device| {
        let count = asked.entry(&device.device).or_default();
        *count = count.checked_add(device.channels?)?;
        Some(asked)
    });
    let total = |counts: &BTreeMap<&str, u64>| counts.values().map(|&count| u128::from(count)).sum::<u128>();
    match asked {
        Some(asked) if total(&asked) == total(&drawn) => asked != drawn,
        _ => {
            let [drawn, asked] = types.map(|side| side.into_iter().flatten().collect::<BTreeSet<_>>());
            drawn != asked
        }
    }
}

impl CrossProbe {
    /// The link of a group of devices.
    fn device_link(&self, session: &Session, budget: &mut Budget, group: usize) -> Result<DeviceLink> {
        let group = self.links.device_groups().get(group).ok_or_else(|| Refusal::invalid(budget.what, format!("there is no group {group}")))?;
        for merged in &group.layout {
            budget.list(merged.len())?;
        }
        for merged in &group.schematic {
            budget.list_paths(merged.iter())?;
        }
        let placed = |name: &String| self.transistor(budget.what, name).map(PlacedDevice::from);
        let layout = group.layout.iter().map(|merged| merged.iter().map(placed).collect()).collect::<Result<Vec<Vec<_>>>>()?;
        let drawn = |name: &String| {
            let path = self.names.device_path(name).ok_or_else(|| no_object(budget.what, "device", name))?;
            session.drawn_device(self, name, path)
        };
        let schematic = group.schematic.iter().map(|merged| merged.iter().map(drawn).collect()).collect::<Result<Vec<Vec<_>>>>()?;
        Ok(DeviceLink {
            basis: self.links.basis(),
            findings: self.links.findings(),
            bulk_open: group.bulk_open,
            other_type: have_other_types(&layout, &schematic),
            layout,
            schematic,
        })
    }

    fn transistor(&self, what: &'static str, name: &str) -> Result<&ExtractedDevice> {
        self.extraction.device(name).ok_or_else(|| Refusal::invalid(what, format!("the layout has no transistor {name:?}")))
    }

    fn placed_net(&self, name: &str) -> Result<PlacedNet> {
        let place = self.extraction.net(name);
        let bounds = match place {
            Some(NetPlace::Conductors(net)) => Some(self.extraction.connectivity().net_bounds(net)?),
            _ => None,
        };
        Ok(PlacedNet { name: name.to_owned(), place, bounds })
    }

    /// The counterpart of a net by its flat name. `known` has the groups that are in the answer already.
    fn net_link(&self, budget: &mut Budget, known: &mut HashMap<usize, Arc<NetLink>>, side: Side, name: &str) -> Result<NetCounterpart> {
        let at = match self.links.net(side, name) {
            Linked::Group(at) => at,
            Linked::None(reason) => return Ok(NetCounterpart::None(reason.into())),
        };
        if let Some(link) = known.get(&at) {
            return Ok(NetCounterpart::Link(Arc::clone(link)));
        }
        let group = self.links.net_groups().get(at).ok_or_else(|| no_object(budget.what, "group of nets for", name))?;
        budget.list(group.layout.len())?;
        budget.list_paths(group.schematic.iter())?;
        let drawn = |name: &String| self.names.net_place(name).ok_or_else(|| no_object(budget.what, "net", name));
        let link = Arc::new(NetLink {
            basis: self.links.basis(),
            findings: self.links.findings(),
            layout: group.layout.iter().map(|name| self.placed_net(name)).collect::<Result<_>>()?,
            schematic: group.schematic.iter().map(drawn).collect::<Result<_>>()?,
        });
        known.insert(at, Arc::clone(&link));
        Ok(NetCounterpart::Link(link))
    }

    /// The answer for these transistors of the layout, and these nets with their layers.
    fn place_answer(
        &self,
        session: &Session,
        what: &'static str,
        devices: impl ExactSizeIterator<Item = usize>,
        nets: BTreeMap<usize, Vec<LayerId>>,
    ) -> Result<PlaceAnswer> {
        let mut budget = Budget::new(what, self);
        budget.list(devices.len() + nets.len())?;
        let mut answer = PlaceAnswer { here: Vec::new(), links: Vec::new(), unlinked: Vec::new(), nets: Vec::new() };
        let mut seen = HashSet::new();
        for device in devices.filter_map(|at| self.extraction.devices().get(at)) {
            match self.links.device(Side::Layout, &device.name) {
                Linked::Group(group) if seen.insert(group) => answer.links.push(self.device_link(session, &mut budget, group)?),
                Linked::Group(_) => {}
                Linked::None(reason) => answer.unlinked.push((device.into(), reason.into())),
            }
            answer.here.push(device.into());
        }
        let mut known = HashMap::new();
        for (net, layers) in nets {
            let name = self.extraction.net_name(net).ok_or_else(|| Refusal::invalid(what, format!("the layout has no net {net}")))?;
            answer.nets.push((layers, self.placed_net(name)?, self.net_link(&mut budget, &mut known, Side::Layout, name)?));
        }
        Ok(answer)
    }

    fn check_hits(&self, what: &'static str, hits: usize) -> Result<()> {
        if hits > self.limits.hits {
            let reason = format!("more than {} shapes or channels have their bounding box there, which is the limit of one lookup", self.limits.hits);
            return Err(Refusal::unsupported(what, reason));
        }
        Ok(())
    }
}

impl Session {
    /// Compare a layout with a schematic once, and keep what leads from one to the other. Both include unsaved edits
    /// and everything placed under them, and they need not be views of one cell.
    ///
    /// The circuits do not have to match. Every link says what it rests on ([`Basis`]), and a layout that is half
    /// drawn has links where its labels support them. What a link says holds under `options`: with fingers merged by
    /// width, nothing was said about how many there are or the width of one of them.
    ///
    /// An extracted transistor is one gate finger. So an instance with several fingers, or an `m` above 1, matches its
    /// drawn channels only if `options` merge parallel transistors. Without that its fingers are found by the names of
    /// their nets.
    ///
    /// The electrical rules are not checked. Everything that [`Self::extract_layout_netlist`], the
    /// [netlist](siliconcraft_schematic::to_netlist) of the schematic and [`siliconcraft_lvs::compare_layout`] refuse
    /// is refused here.
    ///
    /// So a schematic is refused if a net or a port in any of its cells is called `0` or `gnd`, the names of the
    /// [ground](siliconcraft_netlist::is_ground). A layout net with such a label is linked to a net with another name, such
    /// as `VSS`, if the connections agree, and to none if only names are left.
    pub fn cross_probe(&self, layout: ViewId, schematic: ViewId, options: &CompareOptions) -> Result<CrossProbe> {
        const WHAT: &str = "engine::Session::cross_probe";
        self.check_schematic(WHAT, schematic)?;
        let cell = self.database.cell(self.database.view(schematic)?.cell)?;
        let devices = schematic::device_table(&self.technology()?.devices);
        let (netlist, names) = schematic::to_netlist_with_names(&self.database, cell.id, &devices)?;
        let extraction = self.extract_layout_netlist(layout)?;
        #[cfg(test)]
        COMPARISONS.set(COMPARISONS.get() + 1);
        let (report, links) = lvs::correspond(&extraction, LvsSource { netlist: &netlist, top: &cell.name }, options)?;
        let layers = extraction.devices().iter().flat_map(|device| [device.active, device.gate]).collect();
        let channels = extraction.devices().iter().enumerate().map(|(key, device)| Entry { bbox: device.channel, key });
        Ok(CrossProbe {
            session: Arc::clone(&self.identity),
            layout,
            schematic,
            shapes: ShapeIndex::build(&self.database, layout, &layers)?,
            channels: RTree::bulk_load(channels.collect())?,
            extraction,
            report,
            links,
            names,
            limits: LIMITS,
        })
    }

    /// Refuse a comparison that says nothing about the design as it is now.
    fn check_current(&self, what: &'static str, probe: &CrossProbe) -> Result<()> {
        if !Arc::ptr_eq(&self.identity, &probe.session) {
            return Err(Refusal::conflict(what, "the comparison was made in another session, or before the project was opened again"));
        }
        let (made, now) = (probe.provenance().revision, self.database.revision()?);
        if made != now {
            let reason = format!("the comparison is out of date: it was made at revision {}, and the design is at revision {}", made.0, now.0);
            return Err(Refusal::conflict(what, reason));
        }
        Ok(())
    }

    /// Where a device or a placed cell of the schematic is in the layout. The path has the instances from the top
    /// schematic down, and an empty one stands for the whole schematic.
    ///
    /// # Refusals
    ///
    /// - A probe of another session or revision, before anything else is looked at.
    /// - A path that leads nowhere, with the step.
    /// - More than [`MAX_LISTED`] devices under the instance or in the answer, and more than [`MAX_PATH_STEPS`]
    ///   instances in their paths. Both are counted before the list is made.
    pub fn probe_instance(&self, probe: &CrossProbe, path: &[InstanceId]) -> Result<InstanceAnswer> {
        const WHAT: &str = "engine::Session::probe_instance";
        self.check_current(WHAT, probe)?;
        let mut budget = Budget::new(WHAT, probe);
        let mut answer = InstanceAnswer { links: Vec::new(), unlinked: Vec::new(), bounds: None, complete: true };
        let (mut seen, mut groups) = (HashSet::new(), Vec::new());
        for device in probe.names.devices_under(path, probe.limits.listed)? {
            let name = probe.names.device_name(&device)?;
            match probe.links.device(Side::Schematic, &name) {
                Linked::Group(group) => {
                    if seen.insert(group) {
                        groups.push(group);
                    }
                }
                Linked::None(reason) => {
                    budget.list(1)?;
                    let device = self.drawn_device(probe, &name, device)?;
                    let is_extracted = !probe.extraction.scope().unrecognised.iter().any(|other| other.device == device.device);
                    answer.unlinked.push((device, if is_extracted { reason.into() } else { NoLink::NotExtracted }));
                }
            }
        }
        answer.complete = answer.unlinked.is_empty() && !groups.is_empty();
        for group in groups {
            let link = probe.device_link(self, &mut budget, group)?;
            let is_own = link.schematic.iter().flatten().all(|device| device.path.starts_with(path));
            answer.complete &= is_own && link.is_whole();
            if is_own {
                for device in link.layout.iter().flatten() {
                    answer.bounds = around(answer.bounds, device.channel)?;
                }
            }
            answer.links.push(link);
        }
        Ok(answer)
    }

    /// The outermost place of a net in the schematic, and where it is in the layout. A port of a placed cell is the
    /// net outside, so the place can be further out than the asked one.
    ///
    /// The refusals are those of [`Self::probe_instance`], and a net that is not in its schematic.
    pub fn probe_net(&self, probe: &CrossProbe, net: &SchematicNetPlace) -> Result<(SchematicNetPlace, NetCounterpart)> {
        const WHAT: &str = "engine::Session::probe_net";
        self.check_current(WHAT, probe)?;
        let place = probe.names.outermost(net)?;
        let counterpart = probe.net_link(&mut Budget::new(WHAT, probe), &mut HashMap::new(), Side::Schematic, &probe.names.net_name(&place)?)?;
        Ok((place, counterpart))
    }

    /// The transistors whose channels have this point of the layout, and the nets that conduct there, boundaries
    /// included. All of them are given, and none is chosen as the one that was meant.
    pub fn probe_point(&self, probe: &CrossProbe, at: Point) -> Result<PlaceAnswer> {
        const WHAT: &str = "engine::Session::probe_point";
        self.check_current(WHAT, probe)?;
        let mut nets: BTreeMap<usize, Vec<LayerId>> = BTreeMap::new();
        for layer in self.technology()?.layers.iter().filter(|layer| layer.conducting) {
            for net in probe.extraction.connectivity().nets_at(layer.id, at)? {
                nets.entry(net).or_default().push(layer.id);
            }
        }
        let devices = probe.channels.query(&Rect { min: at, max: at })?;
        probe.check_hits(WHAT, devices.len())?;
        probe.place_answer(self, WHAT, devices.into_iter(), nets)
    }

    /// The transistors that a placed conductor or cut forms the channel of, and the nets that it is on. Active that
    /// lies wholly under a gate is on no net.
    ///
    /// # Refusals
    ///
    /// - A probe of another session or revision.
    /// - A shape that is not in the layout at this path and on this layer.
    /// - A shape on a layer that takes no part in connectivity, such as an implant or a well, and a label. Ask for the
    ///   point instead.
    /// - More than [`MAX_PROBE_HITS`] channels around its pieces, or more than [`MAX_LISTED`] objects.
    pub fn probe_shape(&self, probe: &CrossProbe, shape: &PlacedShape) -> Result<PlaceAnswer> {
        const WHAT: &str = "engine::Session::probe_shape";
        self.check_current(WHAT, probe)?;
        let (drawn, to_top) = self.placed_shape(WHAT, probe.layout, &shape.path, shape.shape)?;
        if drawn.layer != shape.layer {
            return Err(Refusal::invalid(WHAT, format!("shape {} is on layer {} and not on {}", shape.shape.0, drawn.layer.0, shape.layer.0)));
        }
        let technology = self.technology()?;
        let takes_part = technology.layers.iter().any(|layer| layer.id == shape.layer && layer.conducting)
            || technology.vias.iter().any(|via| via.cut == shape.layer);
        if !takes_part || matches!(drawn.geometry, Geometry::Label { .. }) {
            let kind = if takes_part { "is a label" } else { "neither conducts nor joins layers" };
            let reason = format!("shape {} on layer {} {kind}, so it is on no net of its own; ask for a point instead", shape.shape.0, shape.layer.0);
            return Err(Refusal::unsupported(WHAT, reason));
        }
        let nets = probe.extraction.connectivity().nets_of(shape)?;
        let (mut hits, mut devices) = (0, BTreeSet::new());
        let pieces = pieces(&drawn.geometry, &to_top)?;
        for (piece, bounds) in pieces.boxes().enumerate() {
            let near = probe.channels.query(&bounds)?;
            hits += near.len();
            probe.check_hits(WHAT, hits)?;
            devices.extend(near.into_iter().filter(|&at| {
                let device = probe.extraction.devices().get(at);
                device.is_some_and(|device| [device.active, device.gate].contains(&shape.layer) && pieces.overlap(piece, &device.channel))
            }));
        }
        probe.place_answer(self, WHAT, devices.into_iter(), nets.into_iter().map(|net| (net, vec![shape.layer])).collect())
    }

    /// The placed shapes that form the channel of a transistor of the layout: those on its gate layer and its active
    /// layer that share area with the channel, by path and then by shape. A shape that only touches it is not one.
    ///
    /// The work depends on what is around the channel, and hardly on the size of the layout or of a polygon over many
    /// channels. A lookup that takes more than [`MAX_PROBE_HITS`] steps is refused. A probe of another session or revision
    /// and an unknown transistor are refused too.
    pub fn channel_shapes(&self, probe: &CrossProbe, transistor: &str) -> Result<Vec<PlacedShape>> {
        const WHAT: &str = "engine::Session::channel_shapes";
        self.check_current(WHAT, probe)?;
        let device = probe.transistor(WHAT, transistor)?;
        let found = probe.shapes.sharing_area(&device.channel, [device.active, device.gate], probe.limits.hits)?;
        found.ok_or_else(|| {
            let most = probe.limits.hits;
            Refusal::unsupported(WHAT, format!("too much is around the channel of {transistor:?} for one lookup, which takes {most} steps at most"))
        })
    }

    /// The path of instances with these names, from the open schematic down. Names are exact.
    ///
    /// A name that is not placed there is refused with the names before it, and so is a step into a device.
    /// [`Self::instances_on_path`] leads back, with column and row 0 in each step.
    pub fn find_schematic_path(&self, schematic: ViewId, names: &[&str]) -> Result<Vec<InstanceId>> {
        self.follow_names("engine::Session::find_schematic_path", schematic, names).map(|(path, _)| path)
    }

    /// The place of a net, given the names of the instances down to its cell and its own name. Names are exact.
    ///
    /// The refusals are those of [`Self::find_schematic_path`], and a net that is not in that cell, with the names
    /// before it. This needs no [`CrossProbe`], so a wrong name can be told before the comparison is made.
    pub fn find_schematic_net(&self, schematic: ViewId, names: &[&str], net: &str) -> Result<SchematicNetPlace> {
        const WHAT: &str = "engine::Session::find_schematic_net";
        let (path, view) = self.follow_names(WHAT, schematic, names)?;
        let nets = self.schematic_nets(inside(WHAT, view, names, net)?)?.nets;
        // The names of a conflict are drawn too. What is wrong with them is for the netlist to say.
        let is_there = nets.iter().any(|found| match &found.name {
            NetName::Conflict(names) => names.iter().any(|name| name == net),
            NetName::Named(name) | NetName::Generated(name) => name == net,
        });
        if !is_there {
            return Err(Refusal::invalid(WHAT, format!("there is no net {net:?} in {}", place_of(names))));
        }
        Ok(SchematicNetPlace { path, net: net.to_owned() })
    }

    /// The instances with these names from the schematic down, and the schematic of the last one if it has one.
    fn follow_names(&self, what: &'static str, schematic: ViewId, names: &[&str]) -> Result<(Vec<InstanceId>, Option<ViewId>)> {
        self.check_schematic(what, schematic)?;
        let mut view = Some(schematic);
        let mut path = Vec::with_capacity(names.len());
        for (at, name) in names.iter().enumerate() {
            let here = inside(what, view, &names[..at], name)?;
            let instance = self.database.view(here)?.instances.values().find(|instance| instance.name == **name);
            let missing = || Refusal::invalid(what, format!("there is no instance {name:?} in {}", place_of(&names[..at])));
            let instance = instance.ok_or_else(missing)?;
            path.push(instance.id);
            view = self.database.find_view(instance.master, ViewKind::Schematic)?;
        }
        Ok((path, view))
    }

    /// The PDK device with this flat name, at the end of a path of the schematic. Its cell has the name of the device.
    fn drawn_device(&self, probe: &CrossProbe, name: &str, path: Vec<InstanceId>) -> Result<DrawnDevice> {
        let steps: Vec<_> = path.iter().map(|&instance| PathStep { instance, column: 0, row: 0 }).collect();
        let instances = self.instances_on_path(probe.schematic, &steps)?;
        let last = instances.last().ok_or_else(|| Refusal::invalid("engine::Session::cross_probe", "an empty path leads to no device"))?;
        Ok(DrawnDevice { device: self.database.cell(last.master)?.name.clone(), channels: probe.links.channels(name), path })
    }

    /// A shape as it is drawn in the cell that a path of the layout leads to, and how that cell is placed at the top.
    fn placed_shape(&self, what: &'static str, layout: ViewId, path: &[PathStep], shape: crate::ShapeId) -> Result<(&Shape, Transform)> {
        let instances = self.instances_on_path(layout, path)?;
        let mut to_top = Transform::default();
        for (instance, step) in instances.iter().zip(path) {
            to_top = element(what, instance, step)?.compose(&to_top)?;
        }
        let view = match instances.last() {
            Some(instance) => self.database.find_view(instance.master, ViewKind::Layout)?,
            None => Some(layout),
        };
        let found = view.map(|view| self.database.view(view)).transpose()?.and_then(|view| view.shapes.get(&shape));
        let found = found.ok_or_else(|| Refusal::invalid(what, format!("there is no shape {} at the path {path:?}", shape.0)))?;
        Ok((found, to_top))
    }
}

/// What the names of instances from the schematic down lead to.
fn place_of(names: &[&str]) -> String {
    if names.is_empty() { "the schematic".to_owned() } else { format!("{:?}", names.join("/")) }
}

/// The schematic that these names lead to, in which `name` is looked for.
fn inside(what: &'static str, view: Option<ViewId>, names: &[&str], name: &str) -> Result<ViewId> {
    view.ok_or_else(|| Refusal::invalid(what, format!("{} has no schematic, so {name:?} is not in it", place_of(names))))
}

/// How one element of an instance is placed in the cell around it.
fn element(what: &'static str, instance: &Instance, step: &PathStep) -> Result<Transform> {
    let Some(array) = instance.array else { return Ok(instance.transform) };
    // Two products of 96 bits and a coordinate cannot leave i128.
    let shifted = |origin: i64, column_pitch: i64, row_pitch: i64| {
        let shift = i128::from(step.column) * i128::from(column_pitch) + i128::from(step.row) * i128::from(row_pitch);
        i64::try_from(i128::from(origin) + shift).map_err(|_| Refusal::overflow(what))
    };
    let Point { x, y } = instance.transform.offset;
    let offset = Point { x: shifted(x, array.column_pitch.x, array.row_pitch.x)?, y: shifted(y, array.column_pitch.y, array.row_pitch.y)? };
    Ok(Transform { offset, ..instance.transform })
}

/// What a drawn shape divides into.
#[derive(Debug)]
enum Pieces {
    Rectangles(Vec<Rect>),
    /// Of a polygon with a sloped edge.
    Slabs(Vec<Slab>),
}

impl Pieces {
    /// The boxes around the pieces, in their order.
    fn boxes(&self) -> impl Iterator<Item = Rect> {
        let (rectangles, slabs) = match self {
            Self::Rectangles(rectangles) => (&rectangles[..], &[][..]),
            Self::Slabs(slabs) => (&[][..], &slabs[..]),
        };
        rectangles.iter().copied().chain(slabs.iter().map(Slab::bounds))
    }

    /// Whether the piece at a position shares area with a rectangle, and not only an edge.
    fn overlap(&self, piece: usize, area: &Rect) -> bool {
        match self {
            Self::Rectangles(rectangles) => rectangles.get(piece).is_some_and(|rect| overlap(rect, area)),
            Self::Slabs(slabs) => slabs.get(piece).zip(Slab::from_rect(area)).is_some_and(|(slab, area)| slab.overlaps(&area)),
        }
    }
}

/// The pieces of a drawn shape, where it is placed.
fn pieces(geometry: &Geometry, to_top: &Transform) -> Result<Pieces> {
    #[cfg(test)]
    OUTLINES.set(OUTLINES.get() + 1);
    let rectangles = match geometry {
        Geometry::Rect(rect) => vec![*rect],
        Geometry::Polygon(polygon) if polygon.angle_class()? != AngleClass::Manhattan => {
            return Ok(Pieces::Slabs(Slabs::new(polygon)?.placed(to_top)?));
        }
        Geometry::Polygon(polygon) => decompose_rectangles(polygon)?,
        Geometry::Path(path) => decompose_rectangles(&path.to_polygon()?)?,
        Geometry::Label { .. } => Vec::new(),
    };
    let place = |rect: Rect| Ok(Rect::from_corners(to_top.apply(rect.min)?, to_top.apply(rect.max)?));
    Ok(Pieces::Rectangles(rectangles.into_iter().map(place).collect::<Result<_>>()?))
}

/// Whether two rectangles share area, and not only an edge.
fn overlap(a: &Rect, b: &Rect) -> bool {
    a.min.x.max(b.min.x) < a.max.x.min(b.max.x) && a.min.y.max(b.min.y) < a.max.y.min(b.max.y)
}

fn around(bounds: Option<Rect>, rect: Rect) -> Result<Option<Rect>> {
    bounds.map_or(Ok(rect), |bounds| bounds.union(&rect)).map(Some)
}

/// A flat name that leads to no drawn object. The netlist and its names come from one pass, so this is a fault here
/// and not in the design, and saying so is better than an answer without it.
fn no_object(what: &'static str, kind: &str, name: &str) -> Refusal {
    Refusal::invalid(what, format!("there is no {kind} {name:?} in the schematic that was compared"))
}

#[cfg(test)]
std::thread_local! {
    /// How many comparisons this thread has made for a probe.
    pub(crate) static COMPARISONS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    /// How many shapes this thread has divided into pieces for a probe.
    pub(crate) static OUTLINES: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}
