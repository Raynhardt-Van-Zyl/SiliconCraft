//! Recognising MOS transistors in layout geometry and writing them as a netlist.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;

use siliconcraft_connectivity::{Connectivity, ExtractedNet, PlacedShape, Separation, extract_separated};
use siliconcraft_database::{Database, Geometry, Provenance, ViewId, ViewKind};
use siliconcraft_geometry::{Point, Rect, Transform};
use siliconcraft_netlist::{DeviceInstance, Netlist, Subcircuit, SubcircuitInstance, is_ground, is_name};
use siliconcraft_pdk::{DeviceDef, DeviceKind, LayerId, SizeLimits, SpiceDefinition, Technology};

use crate::circuit::{folded, locate};
use crate::{FingerCount, Refusal, Result};

use bodies::Wells;
pub use bodies::{Body, BodyKind};
use diffusion::{Channel, Diffusion, Divided, Shape, divide};
pub use finding::{Finding, Place, Problem};
pub use names::PortSource;
use names::{Names, compare_folded, linked_names, loose_labels};
use roles::Roles;

mod bodies;
mod diffusion;
mod finding;
mod islands;
mod names;
mod roles;

const WHAT: &str = "lvs::extract_netlist";

/// The most rectangles of merged geometry that one extraction indexes, and what its result may repeat.
#[derive(Debug, Clone, Copy)]
struct Limits {
    /// In the channels of all active layers together. No layout has more transistors than that.
    channels: usize,
    /// In the diffusion around them.
    diffusion: usize,
    /// In the wells of all layers together.
    wells: usize,
    /// Bytes of names and lists, with [`ITEM_BYTES`] for each. A net name is on every device of the net, and a
    /// label can be long, so the numbers above do not bound them.
    lists: usize,
}

const LIMITS: Limits = Limits { channels: 1 << 18, diffusion: 1 << 21, wells: 1 << 18, lists: 1 << 30 };
/// About what one name takes besides its text. A layer in a list takes less.
const ITEM_BYTES: usize = 64;

/// What the names and lists of one extraction may still take.
struct Room {
    left: usize,
    limit: usize,
}

impl Room {
    fn new(limit: usize) -> Self {
        Self { left: limit, limit }
    }

    /// Take the room for some items with this much text, before they are made. `last` says what they are about.
    fn take(&mut self, items: usize, text: usize, last: impl FnOnce() -> String) -> Result<()> {
        let bytes = items.saturating_mul(ITEM_BYTES).saturating_add(text);
        self.left = self.left.checked_sub(bytes).ok_or_else(|| {
            let reason = format!("the names and layer lists take more than the limit of {} bytes, counted up to {}", self.limit, last());
            Refusal::unsupported(WHAT, reason)
        })?;
        Ok(())
    }
}

/// What was not understood so far, and the room that is left for the result.
struct Findings {
    all: Vec<Finding>,
    room: Room,
}

impl Findings {
    fn add(&mut self, problem: Problem, places: Vec<Place>) -> Result<()> {
        let (items, text) = problem.size();
        self.room.take(items, text, || format!("the finding{}", places.first().map(|place| format!(" at {}", at(place))).unwrap_or_default()))?;
        self.all.push(Finding { problem, places });
        Ok(())
    }
}

/// Say which layers an operation on their geometry refused. Such operations know only rectangles.
fn on<T>(place: fmt::Arguments<'_>, result: Result<T>) -> Result<T> {
    result.map_err(|refusal| locate(refusal, WHAT, &format!("{place}: ")))
}

/// One transistor found in the layout. Each finger is one.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExtractedDevice {
    /// Its name in the netlist, after the lower left corner of its channel: `M_100_n120` is at (100, -120).
    /// A device that the model library defines as a subcircuit starts with `X`: `XM_100_n120`.
    pub name: String,
    /// The device of the technology.
    pub device: String,
    pub active: LayerId,
    pub gate: LayerId,
    /// The active under the gate, in the extracted view's coordinates.
    pub channel: Rect,
    /// Across the current, in nanometres. A side of a rectangle can be longer than the largest coordinate.
    pub width: u64,
    /// Along the current.
    pub length: u64,
    /// The position of its bulk in [`Extraction::bodies`].
    pub body: usize,
}

/// What a net name stands for in the layout.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NetPlace {
    /// This net of [`Extraction::connectivity`].
    Conductors(usize),
    /// This one of [`Extraction::bodies`], whose taps do not say which net it is on.
    Body(usize),
}

/// A device that the technology declares without a layout, so that no layout can show it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Unrecognised {
    pub device: String,
    pub kind: DeviceKind,
}

/// Names that nets have from labels of the view on `layer`, because the technology says that `layer` belongs to
/// `conductor`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LinkedNames {
    pub layer: LayerId,
    pub conductor: LayerId,
    /// Each name once, in the order of its lower case. A name that a label on a conductor's own layer gives the same
    /// net is not here, in whatever letter case, and neither is `0` if such a label has `gnd`. But `gnd` is here if such a
    /// label only has `0`: in a view without ports of its own, the net is a port because of the name `gnd` alone.
    pub names: Vec<String>,
}

/// What a verdict about this layout does not cover, and what it rests on. None of it prevents a match.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LayoutScope {
    /// Transistors outside every well take the net of its taps as their bulk.
    pub substrate: Body,
    pub ports: PortSource,
    /// Every declared device without a layout. One that is drawn is read as wires, or not at all.
    pub unrecognised: Vec<Unrecognised>,
    /// For each device that was found, the parameters it declares besides `w`, `l` and the number of fingers. The layout
    /// netlist does not give them.
    pub not_given: Vec<(String, Vec<String>)>,
    /// Each model of a device that was found and that several declared devices use, with all of them. The
    /// netlist only has the model, so a comparison cannot tell these devices apart.
    pub shared_models: Vec<(String, Vec<String>)>,
    /// Declared layers with a shape on them that took no part. One of them can change what a device is. A pin or
    /// label layer that belongs to a conductor is not here: its shapes were compared with that conductor.
    pub unread_layers: Vec<LayerId>,
    /// Pieces of diffusion that nothing connects to and that are beside no channel, such as fill.
    pub idle_diffusion: usize,
    /// Pieces of diffusion under the layers of a source and drain that are beside no channel and abut a tap of the well or
    /// substrate they are in. Each is a junction with both sides on one net, so it is no device. This rests on
    /// [`BulkTap::abutted_min`](siliconcraft_pdk::BulkTap), which says that the surface of the diffusion connects the two.
    pub shorted_junctions: usize,
    /// Wells with no transistor and no connected tap. Nothing says which net they are on. [`Extraction::bodies`]
    /// has their places.
    pub idle_wells: usize,
    /// Labels of the view on layers that neither conduct nor belong to a conductor. They name nothing.
    pub labels_not_read: usize,
    /// The layers other than a conductor's own that names came from, by layer. If the technology links one of them
    /// to the wrong conductor, those names are wrong.
    pub linked_names: Vec<LinkedNames>,
}

/// The transistors of one layout view and everything placed under it, as a netlist.
///
/// An owned snapshot of one design revision, which stays usable after the design changes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Extraction {
    netlist: Netlist,
    top: String,
    cell: String,
    findings: Vec<Finding>,
    devices: Vec<ExtractedDevice>,
    /// The position of each device by its name in lower case.
    device_names: BTreeMap<String, usize>,
    net_names: Vec<String>,
    /// All nets, by name without regard to case.
    net_order: Vec<usize>,
    bodies: Vec<Body>,
    /// All bodies, by the name of their net without regard to case. A layout can have a net for each of very many wells.
    body_order: Vec<usize>,
    connectivity: Connectivity,
    scope: LayoutScope,
    device_subcircuits: Vec<String>,
    finger_counts: Vec<FingerCount>,
}

impl Extraction {
    /// The extracted view, whose coordinates every place here uses.
    pub fn view(&self) -> ViewId {
        self.connectivity.view()
    }

    /// The design revision and the PDK that this was made from.
    pub fn provenance(&self) -> &Provenance {
        self.connectivity.provenance()
    }

    /// Everything that was not understood. Channels and diffusion come first, by place, then sizes, bodies, names,
    /// labels, cuts, rectangles without area and pins. The last four are in path and shape order, as in
    /// [`Self::connectivity`].
    pub fn findings(&self) -> &[Finding] {
        &self.findings
    }

    /// Whether the netlist has every transistor of the layout, on nets that are certain.
    pub fn is_complete(&self) -> bool {
        self.findings.is_empty()
    }

    /// The netlist: one flat subcircuit named [`Self::top`], which is the title as well. CDL has no title, so clear
    /// it before writing CDL. Refused while there are findings, because a
    /// device could be missing from it or be on a net that is not its own.
    pub fn netlist(&self) -> Result<&Netlist> {
        match self.findings.first() {
            None => Ok(&self.netlist),
            Some(first) => {
                let count = self.findings.len();
                let place = first.places.first().map(|place| format!(" at {}", at(place))).unwrap_or_default();
                let reason = format!("the layout is not fully understood. The first of {count} findings{place}: {}", first.problem);
                Err(Refusal::unsupported("lvs::Extraction::netlist", reason))
            }
        }
    }

    /// The netlist of what was understood, findings or not. It is for display: a comparison with it proves
    /// nothing while there are findings. [`compare_layout`](crate::compare_layout) takes them into account.
    pub fn partial_netlist(&self) -> &Netlist {
        &self.netlist
    }

    /// The name of the subcircuit in the netlist: the name of the cell, unless that cannot stand there.
    pub fn top(&self) -> &str {
        &self.top
    }

    /// The name of the cell in the design.
    pub fn cell(&self) -> &str {
        &self.cell
    }

    /// The transistors, by the lower edge of their channels, then the left edge.
    pub fn devices(&self) -> &[ExtractedDevice] {
        &self.devices
    }

    /// The transistor with this name in the netlist, in any case.
    pub fn device(&self, name: &str) -> Option<&ExtractedDevice> {
        self.device_number(name).map(|at| &self.devices[at])
    }

    /// The position in [`Self::devices`] of the transistor with this name in the netlist, in any case.
    pub(crate) fn device_number(&self, name: &str) -> Option<usize> {
        self.device_names.get(&folded(name)).copied()
    }

    /// The name of a net of [`Self::connectivity`] in the netlist.
    pub fn net_name(&self, net: usize) -> Option<&str> {
        self.net_names.get(net).map(String::as_str)
    }

    /// What a net name of the netlist stands for, in any case. A body whose taps are on one net has the name of
    /// that net, which leads to its conductors. `0` and `gnd` both stand for the net that has either name: a comparison
    /// calls it `0` if it is no port.
    pub fn net(&self, name: &str) -> Option<NetPlace> {
        let find = |name: &str| self.net_order.binary_search_by(|&net| compare_folded(&self.net_names[net], name)).ok();
        let found = if is_ground(name) { find("0").or_else(|| find("gnd")) } else { find(name) };
        let conductors = found.map(|at| NetPlace::Conductors(self.net_order[at]));
        conductors.or_else(|| {
            let found = self.body_order.binary_search_by(|&body| compare_folded(&self.bodies[body].net, name)).ok();
            found.map(|at| NetPlace::Body(self.body_order[at]))
        })
    }

    /// The substrate, then every well: by layer, then by its first rectangle from below.
    pub fn bodies(&self) -> &[Body] {
        &self.bodies
    }

    /// The nets, with the active layers cut under every gate.
    pub fn connectivity(&self) -> &Connectivity {
        &self.connectivity
    }

    pub fn scope(&self) -> &LayoutScope {
        &self.scope
    }

    /// The models of the technology that are subcircuits and stand for one transistor each.
    pub(crate) fn device_subcircuits(&self) -> &[String] {
        &self.device_subcircuits
    }

    /// How the technology counts the fingers of its transistor models.
    pub(crate) fn finger_counts(&self) -> &[FingerCount] {
        &self.finger_counts
    }
}

/// A place in words, for refusals.
fn at(place: &Place) -> String {
    let Rect { min, max } = place.area;
    format!("({}, {}) to ({}, {}) on layer {}", min.x, min.y, max.x, max.y, place.layer.0)
}

/// A transistor before its nets have names.
struct Found<'a> {
    device: &'a DeviceDef,
    active: LayerId,
    gate: LayerId,
    channel: Channel,
    /// Drain, gate and source.
    nets: [usize; 3],
    body: usize,
}

/// Recognise the MOS transistors of a layout view and everything placed under it.
///
/// The crate documentation says what is a device, how it is measured, what its bulk is and what is reported. The
/// result holds an incomplete netlist and the reasons, rather than a refusal, if some of the layout is not
/// understood.
///
/// # Refusals
///
/// - What [`extract_separated`] refuses: geometry without an exact Manhattan outline on a conducting or
///   cut layer or on the pin or label layer of a conductor, and a placed cell without a layout. Such geometry on
///   an implant, well or marker layer is refused as well. The refusal names the shape.
/// - A technology in which no device has a layout. An empty netlist would look like a finished extraction.
/// - A technology in which a layer has two roles over all devices, such as an implant that is a marker
///   elsewhere, or in which an active or gate layer does not conduct or an implant, well or marker layer does.
/// - A technology in which the source and drain of a device have the layers of a declared tap.
/// - More than 2^18 rectangles of merged active under gates, 2^21 of merged active outside them, or 2^18 of
///   merged wells. They are counted before any device is made. The limits of [`extract_separated`] and of
///   [`merged_layer`](siliconcraft_layout::merged_layer) hold as well.
/// - Names and layer lists of more than 1 GiB, counting 64 bytes for each on top of its text. A long label names
///   a net on each of its devices again.
pub fn extract_netlist(database: &Database, view: ViewId, technology: &Technology) -> Result<Extraction> {
    extract_within(database, view, technology, LIMITS)
}

fn extract_within(database: &Database, view: ViewId, technology: &Technology, limits: Limits) -> Result<Extraction> {
    let top = database.view(view)?;
    if top.kind != ViewKind::Layout {
        return Err(Refusal::invalid(WHAT, format!("{view:?} is a {:?} view, expected a layout", top.kind)));
    }
    let roles = Roles::read(technology)?;
    let mut divided = divide(database, view, &roles, limits)?;
    let mut wells = Wells::read(database, view, &roles, limits)?;
    let gates = roles.gates();
    let separations: Vec<_> = roles.actives().iter().flat_map(|&conductor| gates.iter().map(move |&by| Separation { conductor, by })).collect();
    let connectivity = extract_separated(database, view, technology, &separations)?;
    let mut findings = Findings { all: Vec::new(), room: Room::new(limits.lists) };
    divided.cover(database, view, &roles, &mut findings.room)?;

    let found = recognise(&divided, &roles, &connectivity, &mut wells, &mut findings)?;
    let Beside { idle: idle_diffusion, shorted: shorted_junctions } = read_diffusion(&divided, &roles, &connectivity, &mut wells, &mut findings)?;
    drop(divided);
    findings.all.sort_by_key(|finding| finding.places.first().map(by_place));
    for found in &found {
        size_findings(found, &mut findings)?;
    }

    let mut named = Vec::new();
    let names = Names::new(&connectivity, top, &mut named);
    let bodies = name_bodies(&wells, &names, &mut findings)?;
    let Findings { all: mut findings, mut room } = findings;
    findings.append(&mut named);
    let labels_not_read = loose_labels(&connectivity, &mut findings);
    for cut in connectivity.dangling_cuts() {
        let area = around(connectivity.rectangles_of(&cut.cut)?);
        findings.push(Finding { problem: Problem::DanglingCut, places: area.map(|area| Place { layer: cut.cut.layer, area }).into_iter().collect() });
    }
    for shape in connectivity.without_area() {
        let area = placed_box(database, view, shape)?;
        findings.push(Finding { problem: Problem::WithoutArea, places: vec![Place { layer: shape.layer, area }] });
    }
    for pin in connectivity.uncovered_pins() {
        let problem = Problem::UncoveredPin { conductor: pin.conductor, gap: pin.gap };
        findings.push(Finding { problem, places: vec![Place { layer: pin.pin.layer, area: pin.bounds }] });
    }

    let cell = database.cell(top.cell)?.name.clone();
    let is_subcircuit =
        |device: &&DeviceDef| matches!(device.kind, DeviceKind::Nmos | DeviceKind::Pmos) && device.spice_definition == SpiceDefinition::Subcircuit;
    let device_subcircuits: BTreeSet<_> = technology.devices.iter().filter(is_subcircuit).map(|device| device.spice_model.clone()).collect();
    let is_free = |name: &str| !device_subcircuits.iter().any(|model| model.eq_ignore_ascii_case(name));
    let top_name = if is_name(&cell) && is_free(&cell) {
        cell.clone()
    } else {
        let mut name = "layout_cell".to_owned();
        while !is_free(&name) {
            name.push('_');
        }
        name
    };

    let mut circuit = Subcircuit { name: top_name.clone(), ports: names.ports, ..Subcircuit::default() };
    let mut devices = Vec::with_capacity(found.len());
    for found in &found {
        let [drain, gate, source] = found.nets.map(|net| &names.nets[net]);
        let nets = [drain, gate, source, &bodies[found.body].net];
        let repeated = nets.into_iter().chain([&found.device.name, &found.device.spice_model]);
        // Its own name comes on top three times, and so do the names and values of two parameters.
        room.take(13, repeated.map(String::len).sum(), || {
            format!("the transistor at {}", at(&Place { layer: found.active, area: found.channel.area }))
        })?;
        let device = extracted(found);
        let nets = nets.map(String::clone).to_vec();
        let parameters = parameters(found);
        let (name, model) = (device.name.clone(), found.device.spice_model.clone());
        match found.device.spice_definition {
            SpiceDefinition::Model => {
                circuit.devices.push(DeviceInstance {
                    name,
                    element: 'M',
                    terminals: nets,
                    value: None,
                    model: Some(model),
                    stimulus: None,
                    parameters,
                });
            }
            SpiceDefinition::Subcircuit => circuit.instances.push(SubcircuitInstance { name, subcircuit: model, connections: nets, parameters }),
        }
        devices.push(device);
    }

    let recognised: BTreeSet<&str> = found.iter().map(|found| found.device.name.as_str()).collect();
    let scope = LayoutScope {
        substrate: bodies[0].clone(),
        ports: names.source,
        unrecognised: technology.devices.iter().filter(|device| device.layout.is_none()).map(unrecognised).collect(),
        not_given: technology.devices.iter().filter(|device| recognised.contains(&*device.name)).filter_map(not_given).collect(),
        shared_models: shared_models(technology, &recognised),
        unread_layers: unread_layers(database, view, technology, &roles)?,
        idle_diffusion,
        shorted_junctions,
        idle_wells: bodies.iter().filter(|body| body.kind != BodyKind::Substrate && body.taps == 0 && body.devices == 0).count(),
        labels_not_read,
        linked_names: linked_names(&connectivity),
    };
    let mut net_order: Vec<usize> = (0..names.nets.len()).collect();
    net_order.sort_unstable_by(|&a, &b| compare_folded(&names.nets[a], &names.nets[b]));
    let mut body_order: Vec<usize> = (0..bodies.len()).collect();
    body_order.sort_unstable_by(|&a, &b| compare_folded(&bodies[a].net, &bodies[b].net));
    Ok(Extraction {
        netlist: Netlist { title: top_name.clone(), subcircuits: vec![circuit], ..Netlist::default() },
        top: top_name,
        cell,
        findings,
        device_names: devices.iter().zip(0..).map(|(device, at)| (folded(&device.name), at)).collect(),
        devices,
        net_names: names.nets,
        net_order,
        bodies,
        body_order,
        connectivity,
        scope,
        device_subcircuits: device_subcircuits.into_iter().collect(),
        finger_counts: finger_counts(technology),
    })
}

/// The order of places: from below, then from the left.
fn by_place(place: &Place) -> (Point, LayerId, Point) {
    let Rect { min, max } = place.area;
    (Point { x: min.y, y: min.x }, place.layer, max)
}

/// Make one device or one finding of every channel, and count the devices of each body.
fn recognise<'a>(
    divided: &Divided,
    roles: &Roles<'a>,
    connectivity: &Connectivity,
    wells: &mut Wells,
    findings: &mut Findings,
) -> Result<Vec<Found<'a>>> {
    let mut all = Vec::new();
    for diffusion in &divided.diffusions {
        let active = diffusion.layer;
        let conductors = Conductors::of(diffusion, roles);
        let net = |layer: LayerId, corner: Point| {
            let net = connectivity.net_on_square(layer, corner)?;
            net.ok_or_else(|| Refusal::invalid(WHAT, format!("layer {} has no conductor at {corner:?}, where its merged area is", layer.0)))
        };
        let end_net = |piece: usize| diffusion.pieces.rectangles_of(piece).first().map_or(Ok(0), |rect| net(active, rect.min));
        for number in 0..diffusion.channel_count() {
            let problem = match diffusion.shape(number) {
                Shape::NotRectangle => Problem::ChannelNotRectangle,
                Shape::SeveralGates(gates) => Problem::SeveralGates { gates },
                Shape::Sides { full, partial } => Problem::ChannelSides { full, partial },
                Shape::Good { gate, channel, beside } => {
                    let mut cover = diffusion.cover(number, &beside);
                    // No piece shows a well that ends where an implant does, and there the source or drain touches another body.
                    cover.part.extend(beside.iter().filter_map(|&piece| conductors.crossed.get(&diffusion.conductors[piece])).flatten());
                    cover.part.sort_unstable();
                    cover.part.dedup();
                    if let Some(other) = diffusion.meets(number, &beside) {
                        Problem::DiffusionLayersMeet { other }
                    } else if !cover.part.is_empty() || beside.len() > channel.ends.len() {
                        // An implant that ends along a side of the channel divides the diffusion there, and covers a part.
                        Problem::PartlyCovered { by: cover.part }
                    } else {
                        match roles.devices_with(active, gate, &cover.whole)[..] {
                            [] => Problem::NoSuchDevice { covers: cover.whole },
                            [known] => {
                                // The source is at the lower coordinate. A comparison may exchange the two.
                                let [source, drain] = channel.ends;
                                let corner = channel.area.min;
                                let body = wells.body_at(known.layout.well, corner)?;
                                wells.bodies[body].devices += 1;
                                let nets = [end_net(drain)?, net(gate, corner)?, end_net(source)?];
                                all.push(Found { device: known.device, active, gate, channel, nets, body });
                                continue;
                            }
                            ref several => Problem::SeveralDevices { devices: several.iter().map(|known| known.device.name.clone()).collect() },
                        }
                    }
                }
            };
            findings.add(problem, vec![Place { layer: active, area: diffusion.channel_bounds(number) }])?;
        }
    }
    all.sort_by_key(|found| by_place(&Place { layer: found.active, area: found.channel.area }));
    Ok(all)
}

/// How much of the diffusion beside no channel is no tap and no finding.
struct Beside {
    /// Conductors that nothing connects to.
    idle: usize,
    /// Pieces that a tap beside them shorts to their body.
    shorted: usize,
}

/// Read the diffusion beside no channel: taps, junctions that a tap shorts, what cannot be explained, and what nothing
/// connects to, which is only counted.
///
/// A tap may abut other diffusion if the technology says how large it has to be there. Then the pieces were divided at
/// the edges of implants, and a conductor can have several. The rules for its pieces beside no channel are:
///
/// - One under exactly the layers of a tap is a tap if it holds the square that the technology asks for. A smaller one is
///   reported, because a sliver of implant over a source would tie the body to it.
/// - One under exactly the layers of a source and drain has to share an edge with such a tap in the same body.
/// - Everything else is reported.
fn read_diffusion(divided: &Divided, roles: &Roles<'_>, connectivity: &Connectivity, wells: &mut Wells, findings: &mut Findings) -> Result<Beside> {
    let (mut idle, mut shorted) = (0, 0);
    // Whether anything besides diffusion of its own layer is on a net, or a label names it.
    let is_connected = |net: &ExtractedNet| {
        let layer = net.shapes.first().map(|shape| shape.layer);
        net.naming_labels().next().is_some() || net.shapes.iter().any(|shape| Some(shape.layer) != layer)
    };
    let is_connected: Vec<bool> = connectivity.nets().iter().map(is_connected).collect();
    for diffusion in &divided.diffusions {
        let conductors = Conductors::of(diffusion, roles);
        let mut is_idle = BTreeSet::new();
        // The body of each tap that abuts something, and the pieces that need one beside them.
        let mut abutted: BTreeMap<usize, usize> = BTreeMap::new();
        let mut junctions = Vec::new();
        for piece in (0..diffusion.pieces.len()).filter(|&piece| !diffusion.beside_channel[piece]) {
            let Some(corner) = diffusion.pieces.rectangles_of(piece).first().map(|rect| rect.min) else {
                continue;
            };
            let conductor = diffusion.conductors[piece];
            // A transistor connects what abuts its source, with or without metal.
            let net = connectivity.net_on_square(diffusion.layer, corner)?;
            let Some(net) = net.filter(|&net| is_connected[net] || conductors.has_channel[conductor]) else {
                is_idle.insert(conductor);
                continue;
            };
            let place = Place { layer: diffusion.layer, area: diffusion.pieces.bounds(piece) };
            let cover = diffusion.piece_cover(piece);
            // Markers are about devices, and a generated guard ring has none.
            let without_markers = |layers: &[LayerId]| layers.iter().copied().filter(|&layer| !roles.is_marker(layer)).collect::<Vec<_>>();
            let (whole, part) = (without_markers(&cover.whole), without_markers(&cover.part));
            let divided_by = conductors.divided_by.get(&conductor);
            let problem = if let Some(other) = diffusion.piece_meets[piece] {
                Problem::DiffusionLayersMeet { other }
            } else if !part.is_empty() {
                Problem::PartlyCovered { by: part }
            } else {
                let body = || wells.body_at(whole.iter().copied().find(|&layer| roles.is_well(layer)), corner);
                match (roles.tap(diffusion.layer, &whole), divided_by) {
                    (Some(_), None) => {
                        let body = body()?;
                        wells.bodies[body].add_tap(net, place);
                        continue;
                    }
                    (Some(min), Some(layers)) => {
                        if min.map(|min| diffusion.holds_square(piece, min)).transpose()? == Some(true) {
                            let body = body()?;
                            wells.bodies[body].add_tap(net, place);
                            abutted.insert(piece, body);
                            continue;
                        }
                        Problem::PartlyCovered { by: layers.clone() }
                    }
                    (None, Some(_)) if cover.part.is_empty() && roles.is_source(diffusion.layer, &cover.whole) => {
                        junctions.push((piece, body()?, whole, place));
                        continue;
                    }
                    (None, _) => Problem::UnexplainedDiffusion { covers: whole },
                }
            };
            findings.add(problem, vec![place])?;
        }
        idle += is_idle.len();
        for (piece, body, covers, place) in junctions {
            if diffusion.abutting(piece)?.iter().any(|beside| abutted.get(beside) == Some(&body)) {
                shorted += 1;
            } else {
                findings.add(Problem::UnexplainedDiffusion { covers }, vec![place])?;
            }
        }
    }
    Ok(Beside { idle, shorted })
}

/// What the pieces of each conductor have in common.
struct Conductors {
    /// Whether a piece of it is beside a channel.
    has_channel: Vec<bool>,
    /// For each conductor of several pieces, the layers that cover some of them and not others. They are the implants that
    /// divide it, and others that end at the same edges.
    divided_by: BTreeMap<usize, Vec<LayerId>>,
    /// For each conductor of several pieces, the wells that cover a part of it.
    crossed: BTreeMap<usize, BTreeSet<LayerId>>,
}

impl Conductors {
    fn of(diffusion: &Diffusion, roles: &Roles<'_>) -> Self {
        let mut has_channel = vec![false; diffusion.conductors.iter().max().map_or(0, |last| last + 1)];
        // The number of pieces of each conductor, and of those that each layer covers. Layers that cover a part of a piece
        // did not divide it.
        let mut pieces = vec![0_usize; has_channel.len()];
        for (piece, &conductor) in diffusion.conductors.iter().enumerate() {
            has_channel[conductor] |= diffusion.beside_channel[piece];
            pieces[conductor] += 1;
        }
        let mut covered: BTreeMap<usize, BTreeMap<LayerId, usize>> = BTreeMap::new();
        let mut crossed: BTreeMap<usize, BTreeSet<LayerId>> = BTreeMap::new();
        for (piece, &conductor) in diffusion.conductors.iter().enumerate().filter(|(_, conductor)| pieces[**conductor] > 1) {
            let (layers, cover) = (covered.entry(conductor).or_default(), diffusion.piece_cover(piece));
            cover.whole.iter().for_each(|&layer| *layers.entry(layer).or_default() += 1);
            crossed.entry(conductor).or_default().extend(cover.part.iter().filter(|&&layer| roles.is_well(layer)));
        }
        for (&conductor, layers) in &covered {
            let ends = layers.iter().filter(|&(&layer, &count)| count < pieces[conductor] && roles.is_well(layer));
            crossed.entry(conductor).or_default().extend(ends.map(|(&layer, _)| layer));
        }
        let divided = |(conductor, layers): (usize, BTreeMap<LayerId, usize>)| {
            (conductor, layers.into_iter().filter(|&(_, count)| count < pieces[conductor]).map(|(layer, _)| layer).collect())
        };
        Self { divided_by: covered.into_iter().map(divided).collect(), crossed, has_channel }
    }
}

/// What the netlist would not show about the size of a device.
fn size_findings(found: &Found<'_>, findings: &mut Findings) -> Result<()> {
    let Found { device, channel: Channel { area, width, length, .. }, active, .. } = found;
    let Some(layout) = &device.layout else {
        return Ok(());
    };
    let is_inside = |size: u64, limits: SizeLimits| {
        let size = i128::from(size);
        size >= i128::from(limits.min) && limits.max.is_none_or(|max| size <= i128::from(max))
    };
    let places = || vec![Place { layer: *active, area: *area }];
    if !is_inside(*width, layout.width) || !is_inside(*length, layout.length) {
        findings.add(Problem::OutsideLimits { device: device.name.clone(), width: *width, length: *length }, places())?;
    }
    for (size, limits) in [("w", layout.width), ("l", layout.length)] {
        let is_declared = device.parameters.iter().any(|name| name.eq_ignore_ascii_case(size));
        if !is_declared && limits.max != Some(limits.min) {
            findings.add(Problem::SizeNotInNetlist { device: device.name.clone(), size }, places())?;
        }
    }
    Ok(())
}

/// Give every body the net of its taps, or a net of its own if they do not decide it.
fn name_bodies(wells: &Wells, names: &Names, findings: &mut Findings) -> Result<Vec<Body>> {
    let name = |net: &usize| names.nets[*net].clone();
    let place = |body: usize| match (wells.bodies[body].kind, wells.bodies[body].place) {
        (BodyKind::Well(layer), Some(area)) => Some(Place { layer, area }),
        _ => None,
    };
    let mut bodies = Vec::with_capacity(wells.bodies.len());
    for (number, body) in wells.bodies.iter().enumerate() {
        // Its own net is one of these, or has a short name.
        let text = body.taps.keys().map(|&net| names.nets[net].len()).sum::<usize>();
        findings.room.take(2 * body.taps.len() + 1, 2 * text, || {
            place(number).map_or_else(|| "the taps of the substrate".to_owned(), |place| format!("the taps of the well at {}", at(&place)))
        })?;
        let tap_nets: Vec<String> = body.taps.keys().map(name).collect();
        if body.taps.is_empty() && body.devices > 0 {
            findings.add(Problem::BodyWithoutTap { body: number }, place(number).into_iter().collect())?;
        } else if tap_nets.len() > 1 {
            findings.add(Problem::TapsDisagree { body: number, nets: tap_nets.clone() }, body.taps.values().copied().collect())?;
        }
        let net = match (body.net(), body.kind) {
            (Some(net), _) => name(&net),
            (None, BodyKind::Substrate) => names.free("_substrate".to_owned()),
            (None, BodyKind::Well(layer)) => names.free(format!("_well{}_{}_{}", layer.0, signed(body.corner.x), signed(body.corner.y))),
        };
        bodies.push(Body { kind: body.kind, place: body.place, net, tap_nets, taps: body.tap_count, devices: body.devices });
    }
    for (joined, nets) in wells.not_isolated()? {
        let places = joined.iter().filter_map(|&body| place(body)).collect();
        findings.add(Problem::BodiesNotIsolated { bodies: joined, nets: nets.iter().map(name).collect() }, places)?;
    }
    Ok(bodies)
}

/// A coordinate as a part of a name, where a minus sign would read as an operator.
fn signed(coordinate: i64) -> String {
    if coordinate < 0 { format!("n{}", coordinate.unsigned_abs()) } else { coordinate.to_string() }
}

fn extracted(found: &Found<'_>) -> ExtractedDevice {
    let Channel { area, width, length, .. } = found.channel;
    let prefix = if found.device.spice_definition == SpiceDefinition::Subcircuit { "X" } else { "" };
    ExtractedDevice {
        name: format!("{prefix}M_{}_{}", signed(area.min.x), signed(area.min.y)),
        device: found.device.name.clone(),
        active: found.active,
        gate: found.gate,
        channel: area,
        width,
        length,
        body: found.body,
    }
}

/// The declared parameters that a layout gives, in declared order and spelling. A netlist is in metres, and
/// `300n` is exactly 300 nm.
fn parameters(found: &Found<'_>) -> Vec<(String, String)> {
    let size = |name: &str| match name {
        name if name.eq_ignore_ascii_case("w") => Some(found.channel.width),
        name if name.eq_ignore_ascii_case("l") => Some(found.channel.length),
        _ => None,
    };
    found.device.parameters.iter().filter_map(|name| Some((name.clone(), format!("{}n", size(name)?)))).collect()
}

fn unrecognised(device: &DeviceDef) -> Unrecognised {
    Unrecognised { device: device.name.clone(), kind: device.kind }
}

/// How each model counts its fingers, once for all devices that share it.
fn finger_counts(technology: &Technology) -> Vec<FingerCount> {
    let counted = technology.devices.iter().filter_map(|device| {
        let parameter = device.finger_count.clone()?;
        Some((folded(&device.spice_model), FingerCount { model: device.spice_model.clone(), parameter }))
    });
    counted.collect::<BTreeMap<_, _>>().into_values().collect()
}

/// The fingers of a layout are devices of their own, so their number is not missing.
fn not_given(device: &DeviceDef) -> Option<(String, Vec<String>)> {
    let is_given = |name: &&String| name.eq_ignore_ascii_case("w") || name.eq_ignore_ascii_case("l") || device.finger_count.as_ref() == Some(*name);
    let others: Vec<_> = device.parameters.iter().filter(|name| !is_given(name)).cloned().collect();
    (!others.is_empty()).then(|| (device.name.clone(), others))
}

/// The models that the netlist has and that do not say which device they came from.
fn shared_models(technology: &Technology, recognised: &BTreeSet<&str>) -> Vec<(String, Vec<String>)> {
    let mut models: BTreeMap<String, Vec<&DeviceDef>> = BTreeMap::new();
    for device in &technology.devices {
        models.entry(folded(&device.spice_model)).or_default().push(device);
    }
    let shared = models.into_values().filter(|devices| devices.len() > 1 && devices.iter().any(|device| recognised.contains(&*device.name)));
    shared.map(|devices| (devices[0].spice_model.clone(), devices.iter().map(|device| device.name.clone()).collect())).collect()
}

/// The declared layers that hold a shape with area somewhere in the placed hierarchy, and that neither
/// connectivity nor recognition reads.
fn unread_layers(database: &Database, view: ViewId, technology: &Technology, roles: &Roles<'_>) -> Result<Vec<LayerId>> {
    let is_read = |layer: LayerId| {
        let is_wiring = technology.layers.iter().any(|declared| declared.id == layer && (declared.conducting || declared.conductor.is_some()));
        is_wiring || roles.has_role(layer) || technology.vias.iter().any(|via| via.cut == layer)
    };
    let mut drawn = BTreeSet::new();
    let hierarchy = database.hierarchy(view)?;
    // Every cell comes after all the cells that place it. Empty arrays place nothing.
    let mut placed: BTreeSet<_> = hierarchy.first().map(|&(cell, _)| cell).into_iter().collect();
    for (cell, _) in hierarchy {
        let Some(layout) = database.find_view(cell, ViewKind::Layout)?.filter(|_| placed.contains(&cell)) else {
            continue;
        };
        let layout = database.view(layout)?;
        for shape in layout.shapes.values() {
            let has_area = match &shape.geometry {
                Geometry::Rect(rect) => rect.min.x != rect.max.x && rect.min.y != rect.max.y,
                Geometry::Polygon(_) | Geometry::Path(_) => true,
                Geometry::Label { .. } => false,
            };
            if has_area {
                drawn.insert(shape.layer);
            }
        }
        let is_there = |instance: &&siliconcraft_database::Instance| instance.array.is_none_or(|array| array.columns != 0 && array.rows != 0);
        placed.extend(layout.instances.values().filter(is_there).map(|instance| instance.master));
    }
    Ok(drawn.into_iter().filter(|&layer| !is_read(layer)).collect())
}

/// The box around some rectangles.
fn around(rectangles: &[Rect]) -> Option<Rect> {
    rectangles.iter().copied().reduce(|a, b| Rect {
        min: Point { x: a.min.x.min(b.min.x), y: a.min.y.min(b.min.y) },
        max: Point { x: a.max.x.max(b.max.x), y: a.max.y.max(b.max.y) },
    })
}

/// The box around one placed shape in the extracted view's coordinates.
fn placed_box(database: &Database, view: ViewId, shape: &PlacedShape) -> Result<Rect> {
    let lost = || Refusal::invalid(WHAT, format!("shape {} is not at the path {:?}", shape.shape.0, shape.path));
    let mut here = database.view(view)?;
    let mut to_top = Transform::default();
    for step in &shape.path {
        let instance = here.instances.get(&step.instance).ok_or_else(lost)?;
        let mut element = instance.transform;
        if let Some(array) = instance.array {
            // Two 96-bit products and a coordinate cannot leave i128.
            let shifted = |origin: i64, column: i64, row: i64| {
                let sum = i128::from(origin) + i128::from(step.column) * i128::from(column) + i128::from(step.row) * i128::from(row);
                i64::try_from(sum).map_err(|_| Refusal::overflow(WHAT))
            };
            let Point { x, y } = element.offset;
            element.offset =
                Point { x: shifted(x, array.column_pitch.x, array.row_pitch.x)?, y: shifted(y, array.column_pitch.y, array.row_pitch.y)? };
        }
        to_top = element.compose(&to_top)?;
        let master = database.find_view(instance.master, ViewKind::Layout)?.ok_or_else(lost)?;
        here = database.view(master)?;
    }
    let area = here.shapes.get(&shape.shape).ok_or_else(lost)?.geometry.bounding_box()?;
    Ok(Rect::from_corners(to_top.apply(area.min)?, to_top.apply(area.max)?))
}

#[cfg(test)]
mod tests;
