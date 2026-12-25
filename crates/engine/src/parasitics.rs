//! What the wires of a layout add to the circuit of its schematic (DESIGN_SPEC.md §4.4 and §12.1).
//!
//! [`siliconcraft_pex`] calculates a value for each net of the layout. Which net of the schematic that is can only a matching
//! LVS say, and so this is in the engine. `docs/adr/0009-parasitic-extraction.md` has the reasons.

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use siliconcraft_database::Provenance;
use siliconcraft_lvs::{self as lvs, BodyKind, Verdict};
use siliconcraft_netlist::{DeviceInstance, Netlist, Subcircuit, SubcircuitInstance, flatten};
use siliconcraft_pdk::{DeviceKind, SpiceDefinition, Technology};
use siliconcraft_pex::{self as pex, Header, Mode, Parasitics, Wires};
use siliconcraft_storage as storage;

use crate::{CompareOptions, Extraction, LayerId, LvsReport, LvsSource, Refusal, Result, Session, ViewId, net_key, quoted};

/// What a value is, for every place that shows one.
pub const WIRE_CAPACITANCE: &str = "Capacitance of each wire as if it were alone above the substrate. It shows which nets have the most wire \
                                    and roughly what the wires cost, and it is neither an upper nor a lower bound.";
/// What no value has in it, for every place that shows one.
pub const NOT_IN_WIRE_CAPACITANCE: &str = "Not counted: coupling between wires, shielding by wires beside, over and under a wire, contacts and \
                                           vias, the resistance of wires, junctions and wells. A wire above a well counts as one above the \
                                           substrate, so the current of each supply is not right. The values are the same at every \
                                           process corner and temperature.";
/// The parameters of a transistor that give the capacitance of its junctions.
const JUNCTIONS: [&str; 4] = ["ad", "as", "pd", "ps"];
/// The most groups of nets that the header of a file names.
const GROUPS: usize = 20;

/// The wires of a layout, with what they are in the schematic of the same cell.
///
/// A snapshot of one revision, which [`Wires::provenance`] names.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LayoutWires {
    pub extraction: Extraction,
    /// By net of [`Extraction::connectivity`]. A net without an entry in `names` is on no net of the schematic.
    pub wires: Wires,
    /// `None` if there was no schematic to compare with.
    pub comparison: Option<LvsReport>,
    /// The net of the flat schematic for each net of the connectivity, by its number. Empty unless the layout matches.
    ///
    /// These pairs are the whole mapping of the comparison and must stay together. The schematic with the capacitors is then
    /// the circuit of the layout with the capacitors, whatever pairing the comparison chose where the circuit is symmetric.
    pub names: BTreeMap<usize, String>,
    /// Groups of more than one net of the schematic that the comparison does not tell apart, in the order of the flat
    /// schematic. The values in a group may be exchanged. That does not say that they can be exchanged without a difference.
    pub alike: Vec<Vec<String>>,
    /// The name in the layout of the net that the substrate is on, with a match or without. A p-type well is one piece of
    /// silicon with the substrate, so its taps say so where the substrate has none of its own.
    pub layout_substrate: String,
    /// The net of the schematic that the substrate is on, where the other end of every capacitor goes. `None` if the layout
    /// matches and the schematic has no such net: then it is node 0. `None` too without a match.
    pub substrate: Option<String>,
    /// How many transistors of the flat schematic do not give all of `ad`, `as`, `pd` and `ps`, and how many there are. A
    /// simulation has the capacitance of a junction only if the schematic gives it or the model works it out.
    pub without_junctions: (usize, usize),
    /// What a file or a simulation needs, or why there is none.
    pub annotation: std::result::Result<Annotation, Blocker>,
}

/// The circuit of a schematic, and what the wires of its layout add to it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Annotation {
    /// The flat schematic as its only subcircuit. Every transistor is an `M` device, also one that the package declares as a
    /// subcircuit and that a simulator needs as an `X` line. That one is still called `X.X1.XMP`.
    pub circuit: Netlist,
    /// One capacitor for each net with a value, to the substrate.
    pub parasitics: Parasitics,
}

/// Why the values of a layout go into no file and no simulation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Blocker {
    /// The cell has no schematic, so there is no circuit to add them to.
    NoSchematic,
    /// The layout does not match its schematic, or nothing shows that it does, so no value has a certain net.
    NotMatched,
    /// Nets of the schematic have wire on these layers, for which the package declares no value.
    NotCovered(Vec<LayerId>),
    /// No net of the schematic has a wire that counts.
    NoWire,
}

/// The circuit that takes the place of a drawn cell in a simulation, with what to say about it.
#[cfg(not(target_family = "wasm"))]
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct WiredCell {
    pub(crate) circuit: Subcircuit,
    pub(crate) wires: SimulatedWires,
    /// The devices below the cell whose names a simulator spells in another way than in the hierarchy: the path in lower case,
    /// such as `x1.mn`, with the device of the flat circuit, such as `M.X1.MN`.
    pub(crate) moved: BTreeMap<String, String>,
}

/// What was added to the drawn cell of a simulation.
#[cfg(not(target_family = "wasm"))]
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SimulatedWires {
    /// Where the values of the package come from.
    pub source: String,
    pub capacitors: usize,
    /// The exact sum of the capacitors, as a canonical decimal.
    pub total_femtofarads: String,
    /// As [`LayoutWires::substrate`].
    pub substrate: Option<String>,
    /// The nets of the flat cell that got no capacitor: that of the substrate, and those with only diffusion and gate over active.
    pub ideal_nets: Vec<String>,
    /// Other drawn cells that the testbench places itself. They have no wires.
    pub ideal_cells: Vec<String>,
    /// As [`LayoutWires::alike`].
    pub alike: Vec<Vec<String>>,
    /// As [`LayoutWires::without_junctions`].
    pub without_junctions: (usize, usize),
    /// The names of the layers with shapes that took no part, as [`siliconcraft_lvs::LayoutScope::unread_layers`] says.
    pub unread_layers: Vec<String>,
}

impl Annotation {
    /// The exact sum of all capacitors, as a canonical decimal.
    pub fn total_femtofarads(&self) -> Result<String> {
        pex::sum_capacitances(self.parasitics.nets.iter().map(|net| net.total_capacitance.as_str()))
    }
}

impl Session {
    /// Calculate the capacitance of the wires of a layout view to the substrate, and find out which nets of a schematic they
    /// are. Both include unsaved edits and everything placed under them.
    ///
    /// The value is that of [`siliconcraft_pex::extract`], whose documentation says what is in it and what is not. `options` are
    /// those of the comparison. The electrical rules are not checked.
    ///
    /// A layout that does not match, or a schematic that is not there, is no refusal: the values are still those of the layout,
    /// and [`LayoutWires::annotation`] says what is missing.
    ///
    /// # Refusals
    ///
    /// - A package that declares no capacitance of wires, before anything else is looked at.
    /// - What [`Self::extract_layout_netlist`], the [netlist](Self::schematic_netlist) of the schematic,
    ///   [`siliconcraft_lvs::correspond`], [`siliconcraft_pex::extract`] and [`flatten`] refuse.
    pub fn extract_wires(&self, layout: ViewId, schematic: Option<ViewId>, options: &CompareOptions) -> Result<LayoutWires> {
        const WHAT: &str = "engine::Session::extract_wires";
        let technology = self.technology()?;
        pex::declared_capacitances(technology)?;
        let drawn = schematic.map(|schematic| self.drawn_circuit(WHAT, schematic)).transpose()?;
        let extraction = self.extract_layout_netlist(layout)?;
        let wires = pex::extract(&self.database, extraction.connectivity(), technology, Mode::CapacitanceOnly)?;
        let layout_substrate = substrate_net(&extraction, technology).to_owned();
        let mut result = LayoutWires {
            extraction,
            layout_substrate,
            wires,
            comparison: None,
            names: BTreeMap::new(),
            alike: Vec::new(),
            substrate: None,
            without_junctions: (0, 0),
            annotation: Err(Blocker::NoSchematic),
        };
        let Some((netlist, top)) = drawn else { return Ok(result) };
        let (report, links) = lvs::correspond(&result.extraction, LvsSource { netlist: &netlist, top: &top }, options)?;
        let circuit = flat_circuit(netlist, &top, &self.library_transistors()?)?;
        result.without_junctions = without_junctions(&circuit);
        result.annotation = Err(Blocker::NotMatched);
        let mut is_match = false;
        if let Verdict::Matched(mapping) = &report.verdict {
            is_match = true;
            let mapped: BTreeMap<String, &String> = mapping.nets.iter().map(|pair| (net_key(&pair.layout), &pair.schematic)).collect();
            let schematic_net = |layout: &str| mapped.get(&net_key(layout)).map(|name| (*name).clone());
            let nets = 0..result.wires.nets.len();
            result.names = nets.filter_map(|net| Some((net, schematic_net(result.extraction.net_name(net)?)?))).collect();
            result.substrate = schematic_net(&result.layout_substrate);
            let groups = links.net_groups().iter().map(|group| &group.schematic).filter(|group| group.len() > 1);
            result.alike = in_circuit_order(groups, &circuit);
        }
        result.comparison = Some(report);
        if is_match {
            result.annotation = self.annotation(&result, circuit)?;
        }
        Ok(result)
    }

    /// Write the capacitances of [`Self::extract_wires`] to a new SPEF file. An existing file is refused and left as it is. Returns
    /// the number of bytes.
    ///
    /// Refused, with the reason, if [`LayoutWires::annotation`] has none. The values are checked first: added to the circuit of
    /// the schematic, they give one capacitor for each net that has a value, and the text reads back as the same values. The
    /// header has the revision that they belong to, and says what they are and what is not in them.
    pub fn export_spef_file(&self, wires: &LayoutWires, destination: &Path) -> Result<usize> {
        const WHAT: &str = "engine::Session::export_spef_file";
        let annotation = wires.annotation.as_ref().map_err(|blocker| self.blocked(WHAT, blocker))?;
        with_capacitors(WHAT, annotation, wires.substrate.as_deref())?;
        let text = pex::write_spef(&annotation.parasitics)?;
        if pex::read_spef(&text)? != annotation.parasitics {
            return Err(Refusal::invalid(WHAT, "the file would not read back as the values that were calculated"));
        }
        storage::publish_export(&self.dir, destination, text.as_bytes())?;
        Ok(text.len())
    }

    /// The netlist of a schematic view, and the name of its cell in it.
    fn drawn_circuit(&self, what: &'static str, schematic: ViewId) -> Result<(Netlist, String)> {
        self.check_schematic(what, schematic)?;
        let cell = self.database.cell(self.database.view(schematic)?.cell)?;
        let devices = siliconcraft_schematic::device_table(&self.technology()?.devices);
        Ok((siliconcraft_schematic::to_netlist(&self.database, cell.id, &devices)?, cell.name.clone()))
    }

    /// The names, in lower case, of the subcircuits that the package declares as one transistor each.
    fn library_transistors(&self) -> Result<BTreeSet<String>> {
        let devices = self.technology()?.devices.iter();
        let devices = devices.filter(|device| matches!(device.kind, DeviceKind::Nmos | DeviceKind::Pmos));
        let devices = devices.filter(|device| device.spice_definition == SpiceDefinition::Subcircuit);
        Ok(devices.map(|device| device.spice_model.to_ascii_lowercase()).collect())
    }

    /// The parasitics for the flat schematic of a layout that matches it.
    fn annotation(&self, wires: &LayoutWires, circuit: Subcircuit) -> Result<std::result::Result<Annotation, Blocker>> {
        let named = || wires.names.iter().filter_map(|(&net, name)| Some((name, wires.wires.nets.get(net)?)));
        let layers = named().flat_map(|(_, net)| &net.layers);
        let uncovered: BTreeSet<LayerId> = layers.filter(|wire| wire.femtofarads.is_none()).map(|wire| wire.layer).collect();
        if !uncovered.is_empty() {
            return Ok(Err(Blocker::NotCovered(uncovered.into_iter().collect())));
        }
        let values = named().filter_map(|(name, net)| Some((name.clone(), net.femtofarads.clone()?))).collect::<Vec<_>>();
        let mut header = Header::new(&circuit.name);
        header.design_flow = design_flow(wires);
        header.design_flow.extend(self.unread_note(&wires.extraction.scope().unread_layers));
        let parasitics = pex::lumped(&circuit, header, wires.substrate.as_deref(), &values)?;
        if parasitics.nets.is_empty() {
            return Ok(Err(Blocker::NoWire));
        }
        Ok(Ok(Annotation { circuit: Netlist { subcircuits: vec![circuit], ..Netlist::default() }, parasitics }))
    }

    /// The name of a layer, or its number if the package has none.
    fn layer_name(&self, id: LayerId) -> String {
        let found = self.technology.iter().flat_map(|technology| &technology.layers).find(|layer| layer.id == id);
        found.map_or_else(|| format!("layer {}", id.0), |layer| layer.name.clone())
    }

    /// What the header of a file says about layers that took no part. It cannot hold a double quote, so a layer with one in its
    /// name has its number there.
    fn unread_note(&self, layers: &[LayerId]) -> Option<String> {
        let name = |id: &LayerId| Some(self.layer_name(*id)).filter(|name| !name.contains('"')).unwrap_or_else(|| format!("layer {}", id.0));
        let shown = layers.iter().take(GROUPS).map(name).collect::<Vec<_>>().join(", ");
        let more = layers.len().saturating_sub(GROUPS);
        let more = if more > 0 { format!(" and {more} more") } else { String::new() };
        (!layers.is_empty()).then(|| format!("Layers with shapes that took no part: {shown}{more}."))
    }

    /// Why nothing can be done with these values, with what to do about it.
    fn blocked(&self, what: &'static str, blocker: &Blocker) -> Refusal {
        let reason = match blocker {
            Blocker::NoSchematic => "the cell has no schematic, so no net of the layout has a certain counterpart. Draw one with the command \
                                     schematic"
                .to_owned(),
            Blocker::NotMatched => "the layout does not match its schematic, or was not understood as a whole, so no net of the layout has a \
                                    certain counterpart. Write the schematic to a file with the command schematic netlist, and compare the \
                                    layout with it with the command lvs"
                .to_owned(),
            Blocker::NotCovered(layers) => {
                let layers = layers.iter().map(|&id| quoted(&self.layer_name(id))).collect::<Vec<_>>().join(", ");
                format!(
                    "nets of the schematic have wire on {layers}, for which the package declares no capacitance. A part of the wires would \
                     be missing without a word"
                )
            }
            Blocker::NoWire => "no net of the schematic has a wire that counts, so there is nothing to add".to_owned(),
        };
        Refusal::unsupported(what, reason)
    }

    /// The drawn cell of a simulation with the capacitance of its wires, from the layout of the same cell.
    #[cfg(not(target_family = "wasm"))]
    pub(crate) fn wired_cell(&self, what: &'static str, schematic: ViewId, options: &CompareOptions) -> Result<WiredCell> {
        let cell = self.database.cell(self.database.view(schematic)?.cell)?;
        let layout = self.database.find_view(cell.id, crate::ViewKind::Layout)?;
        let layout = layout.ok_or_else(|| {
            Refusal::invalid(what, format!("the cell {} has no layout, whose wires would be added to its schematic", quoted(&cell.name)))
        })?;
        let wires = self.extract_wires(layout, Some(schematic), options)?;
        let annotation = wires.annotation.as_ref().map_err(|blocker| {
            let refusal = self.blocked(what, blocker);
            match refusal {
                Refusal::Unsupported { reason, .. } => Refusal::unsupported(what, format!("the wires of the layout cannot be added: {reason}")),
                other => other,
            }
        })?;
        let pex::Annotated { netlist, ideal_nets, .. } = with_capacitors(what, annotation, wires.substrate.as_deref())?;
        let circuit = netlist.subcircuits.into_iter().next().unwrap_or_default();
        let circuit = with_library_lines(circuit);
        let devices = circuit.devices.iter().filter(|device| device.element == 'M').map(|device| &device.name);
        let moved = devices.chain(circuit.instances.iter().map(|instance| &instance.name)).filter_map(|name| {
            let (_, path) = name.split_once('.')?;
            Some((path.to_ascii_lowercase(), name.clone()))
        });
        let simulated = SimulatedWires {
            source: wires.wires.declared.source.clone(),
            capacitors: annotation.parasitics.nets.len(),
            total_femtofarads: annotation.total_femtofarads()?,
            substrate: wires.substrate.clone(),
            ideal_nets,
            ideal_cells: Vec::new(),
            alike: wires.alike.clone(),
            without_junctions: wires.without_junctions,
            unread_layers: wires.extraction.scope().unread_layers.iter().map(|&layer| self.layer_name(layer)).collect(),
        };
        Ok(WiredCell { moved: moved.collect(), circuit, wires: simulated })
    }
}

/// The name in the layout of the net that the substrate is on, as [`LayoutWires::layout_substrate`] says. The well of an NMOS
/// device is p-type. If such wells are on several nets, the extraction has a finding, and none of them is taken here.
fn substrate_net<'a>(extraction: &'a Extraction, technology: &Technology) -> &'a str {
    let substrate = &extraction.scope().substrate;
    if substrate.taps > 0 {
        return &substrate.net;
    }
    let transistors = technology.devices.iter().filter(|device| device.kind == DeviceKind::Nmos);
    let p_wells: BTreeSet<LayerId> = transistors.filter_map(|device| device.layout.as_ref()?.well).collect();
    let wells = extraction.bodies().iter().filter(|body| matches!(body.kind, BodyKind::Well(layer) if p_wells.contains(&layer)));
    let mut nets = wells.flat_map(|body| &body.tap_nets);
    match nets.next() {
        Some(first) if nets.all(|net| net == first) => first,
        _ => &substrate.net,
    }
}

/// The schematic as one flat circuit in which every transistor is an `M` device. The model library describes each of the
/// subcircuits in `library` as one transistor, so there is nothing in the netlist to flatten. Its device has the name that the
/// `X` line would have: what is `XMP` in the cell `X1` is `X.X1.XMP`.
fn flat_circuit(mut netlist: Netlist, top: &str, library: &BTreeSet<String>) -> Result<Subcircuit> {
    for circuit in &mut netlist.subcircuits {
        let is_transistor = |instance: &SubcircuitInstance| library.contains(&instance.subcircuit.to_ascii_lowercase());
        let (transistors, others): (Vec<_>, Vec<_>) = std::mem::take(&mut circuit.instances).into_iter().partition(is_transistor);
        circuit.instances = others;
        circuit.devices.extend(transistors.into_iter().map(|SubcircuitInstance { name, subcircuit, connections, parameters }| DeviceInstance {
            name,
            element: 'M',
            terminals: connections,
            value: None,
            model: Some(subcircuit),
            stimulus: None,
            parameters,
        }));
    }
    let mut circuit = flatten(&netlist, top)?;
    for device in circuit.devices.iter_mut().filter(|device| is_library_line(device)) {
        if let Some(path) = device.name.strip_prefix("M.") {
            device.name = format!("X.{path}");
        }
    }
    Ok(circuit)
}

/// Whether a transistor of [`flat_circuit`] is an `X` line for a simulator. The letter of its name in the cell tells, and not
/// the model, because a `.model` can have the name of a subcircuit.
fn is_library_line(device: &DeviceInstance) -> bool {
    device.element == 'M' && device.name.rsplit('.').next().is_some_and(|name| name.starts_with(['X', 'x']))
}

/// Undo what [`flat_circuit`] did to the transistors of the model library, as a simulator needs them.
#[cfg(not(target_family = "wasm"))]
fn with_library_lines(mut circuit: Subcircuit) -> Subcircuit {
    let (transistors, others): (Vec<_>, Vec<_>) = std::mem::take(&mut circuit.devices).into_iter().partition(is_library_line);
    circuit.devices = others;
    circuit.instances.extend(transistors.into_iter().map(|DeviceInstance { name, terminals, model, parameters, .. }| SubcircuitInstance {
        name,
        subcircuit: model.unwrap_or_default(),
        connections: terminals,
        parameters,
    }));
    circuit
}

/// How many transistors of a flat circuit do not give all of the parameters in [`JUNCTIONS`], and how many there are.
fn without_junctions(circuit: &Subcircuit) -> (usize, usize) {
    let transistors = || circuit.devices.iter().filter(|device| device.element == 'M');
    let gives = |device: &DeviceInstance, name: &str| device.parameters.iter().any(|(given, _)| given.eq_ignore_ascii_case(name));
    (transistors().filter(|device| !JUNCTIONS.iter().all(|name| gives(device, name))).count(), transistors().count())
}

/// Every net of a flat circuit once, in the order of its first use, ports first.
fn nets(circuit: &Subcircuit) -> Vec<&String> {
    let mut seen = BTreeSet::new();
    let all = circuit.ports.iter().chain(circuit.devices.iter().flat_map(|device| &device.terminals));
    all.filter(|net| seen.insert(net_key(net))).collect()
}

/// Groups of nets, each and all in the order of a circuit. The order of the comparison follows the layout, in which shapes can
/// have any order.
fn in_circuit_order<'a>(groups: impl Iterator<Item = &'a Vec<String>>, circuit: &Subcircuit) -> Vec<Vec<String>> {
    let place: BTreeMap<String, usize> = nets(circuit).into_iter().map(|net| net_key(net)).zip(0..).collect();
    let at = |net: &String| place.get(&net_key(net)).copied();
    let mut groups: Vec<Vec<String>> = groups.cloned().collect();
    groups.iter_mut().for_each(|group| group.sort_by_key(at));
    groups.sort_by_key(|group| group.first().and_then(at));
    groups
}

/// Add the capacitors to the circuit, and check that exactly the nets without one stay as they were.
fn with_capacitors(what: &'static str, Annotation { circuit, parasitics }: &Annotation, substrate: Option<&str>) -> Result<pex::Annotated> {
    let top = circuit.subcircuits.first().ok_or_else(|| Refusal::invalid(what, "there is no circuit to add the capacitors to"))?;
    let annotated = pex::back_annotate(circuit, &top.name, parasitics, substrate.unwrap_or("0"))?;
    let added = annotated.netlist.subcircuits.first().map(|circuit| circuit.devices.get(top.devices.len()..).unwrap_or_default()).unwrap_or_default();
    let ground = net_key(substrate.unwrap_or("0"));
    let mut wired = BTreeSet::new();
    let goes_to_ground = added.iter().all(|capacitor| match &capacitor.terminals[..] {
        [net, other] => capacitor.element == 'C' && net_key(other) == ground && wired.insert(net_key(net)),
        _ => false,
    });
    let ideal: Vec<&String> = nets(top).into_iter().filter(|net| !wired.contains(&net_key(net))).collect();
    let is_ideal =
        annotated.ideal_nets.iter().map(|net| net_key(net)).collect::<BTreeSet<_>>() == ideal.into_iter().map(|net| net_key(net)).collect();
    if !goes_to_ground || added.len() != parasitics.nets.len() || !is_ideal || !annotated.total_differences.is_empty() {
        return Err(Refusal::invalid(what, "the capacitors do not fit the circuit of the schematic, so nothing was made of them"));
    }
    Ok(annotated)
}

/// The notes in the header of a SPEF file: how its values were made, and what somebody who uses them has to know.
fn design_flow(wires: &LayoutWires) -> Vec<String> {
    let Provenance { revision, pdk, tool, tool_version } = &wires.wires.provenance;
    let mut notes = vec![
        "PIN_CAP NONE".to_owned(),
        format!("REVISION {}", revision.0),
        format!("PDK {} {} (SHA-256 {})", pdk.name, pdk.version, pdk.sha256),
        format!("TOOL {tool} {tool_version}"),
        format!("VALUES {}", wires.wires.declared.source),
        WIRE_CAPACITANCE.to_owned(),
        NOT_IN_WIRE_CAPACITANCE.to_owned(),
        match &wires.substrate {
            Some(net) => format!("Every capacitor goes to the net {net}, on which the substrate is."),
            None => "Every capacitor goes to node 0, because no net of the schematic is that of the substrate.".to_owned(),
        },
    ];
    let (without, all) = wires.without_junctions;
    if without > 0 {
        notes.push(junctions_text(without, all));
    }
    notes.extend(wires.comparison.as_ref().and_then(|report| not_compared_text(&report.options)));
    notes.extend(wires.alike.iter().take(GROUPS).map(|group| alike_text(group)));
    if wires.alike.len() > GROUPS {
        notes.push(format!("{} more groups of nets are not told apart.", wires.alike.len() - GROUPS));
    }
    notes
}

/// What to say about nets that the comparison does not tell apart. A long group is cut.
pub fn alike_text(group: &[String]) -> String {
    let shown = group.iter().take(GROUPS).map(String::as_str).collect::<Vec<_>>();
    let names = match &shown[..] {
        [first, second] if group.len() == 2 => format!("{first} and {second}"),
        [others @ .., last] if group.len() == shown.len() => format!("{} and {last}", others.join(", ")),
        _ => format!("{} and {} more", shown.join(", "), group.len() - shown.len()),
    };
    format!("The comparison does not tell {names} apart, so their values may be exchanged.")
}

/// What to say if the comparison left out something that can make a difference between nets which it does not tell apart.
/// `None` if it compared everything.
pub fn not_compared_text(options: &CompareOptions) -> Option<String> {
    let ignored = options.parameters.iter().filter(|rule| rule.check == lvs::Check::Ignored);
    let ignored = ignored.map(|rule| rule.other_end().map_or_else(|| rule.parameter.clone(), |other| format!("{} and {other}", rule.parameter)));
    let merged = options.reduction.parallel_transistors == lvs::ParallelTransistors::AddWidths;
    let left_out: Vec<String> = ignored.chain(merged.then(|| "the width of each merged transistor".to_owned())).collect();
    let what = left_out.join(", ");
    (!what.is_empty()).then(|| format!("Not compared: {what}. So the choice between nets that are not told apart can change the result."))
}

/// What to say if `without` of `all` transistors do not give the sizes of their junctions.
pub fn junctions_text(without: usize, all: usize) -> String {
    format!(
        "{without} of {all} transistors do not give all of ad, as, pd and ps. Unless the model works them out, a simulation lacks the capacitance \
         of their junctions."
    )
}
