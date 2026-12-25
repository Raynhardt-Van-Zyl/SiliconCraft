//! The comparison of two netlists.

use std::collections::{BTreeMap, BTreeSet, HashMap};

use siliconcraft_database::Provenance;
use siliconcraft_netlist::net_key;

use crate::align::{Pairing, align};
use crate::circuit::{Circuit, Globals, Kinds, Rules, Value, name_at_end, parameter_differences};
use crate::explain::{differences, size};
use crate::fingers::FingerRules;
use crate::flat::{ground_ports, model_lines, with_transistors};
use crate::partition::{Partition, Refined};
use crate::problem::{Level, Problem};
use crate::reduce::reduce_side;
use crate::search::{Guide, Loose, Outcome, search};
use crate::verify::is_isomorphism;
use crate::{
    CompareOptions, Fingers, LvsReport, Mapping, Merge, Mismatch, Pair, ParallelTransistors, Refusal, Result, Side, Source, TextParameter, Verdict,
};

pub(crate) const WHAT: &str = "lvs::compare";

/// How many connections a search may follow where refinement leaves a choice.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Effort {
    pub(crate) fixed: u64,
    /// More for each terminal in the circuits.
    pub(crate) per_terminal: u64,
}
pub(crate) const EFFORT: Effort = Effort { fixed: 1 << 26, per_terminal: 64 };
/// The most entries in one report.
const MAX_MISMATCHES: usize = 100;

/// Decide whether two netlists describe the same circuit.
///
/// Both sides are flattened, so they may divide the circuit into subcircuits in different ways, with different
/// parameters. Devices outside every subcircuit, as in a testbench, are not part of either top. What has to
/// agree, and how parameters are read, is in the crate documentation. Nothing is merged unless
/// [`CompareOptions::reduction`] asks for it.
///
/// # Method
///
/// Devices and nets are sorted into classes that are refined until every device of a class has the same
/// connections to every class. If the two sides then have different numbers in a class, the circuits
/// differ. Where a class still holds several devices or nets, as in a memory array, the search pairs two of
/// them, refines again, and goes back if that fails.
///
/// The search stops after 2^26 followed connections, plus 64 for every terminal. The verdict is then
/// [`Undecided`](Verdict::Undecided). That takes a circuit with much symmetry that the other side nearly
/// shares. The verdict is also undecided if a tolerance links values that are not all within it of each
/// other, such as 1.00k, 1.04k and 1.08k at 5 %, and the search finds no pairing of them that fits.
///
/// A match or a short report takes seconds for 100,000 devices. Describing two large circuits that have
/// little in common takes far longer. `flatten` limits each side to 1 GiB of names and values. At that size, a
/// comparison can need several GiB and some minutes.
///
/// # Refusals
///
/// The reason names the side, and the device or instance if there is one.
///
/// - What [`flatten_as_drawn`](siliconcraft_netlist::flatten_as_drawn) refuses, except for faults in values that are
///   ignored. This includes a value that cannot be worked out exactly, a parameter that a subcircuit does not have, and a
///   subcircuit that is not defined. So a device that a PDK describes in a file of its own, called by an `X`
///   line, needs that subcircuit in the netlist, or a transistor its name in
///   [`CompareOptions::device_subcircuits`].
/// - A netlist that defines a subcircuit listed there, gives it another number of connections than 4, or has a
///   `.model` card with its name and an `M` with that model.
/// - A transistor of a model in [`CompareOptions::finger_counts`] whose number of fingers is not a whole number from 1, whose
///   width per finger is no exact decimal, such as `w=1u ng=3`, or that has several fingers and a parameter of its drain or
///   source, such as `ad`, that is not ignored.
/// - A netlist with `.include` files, because they are not read and could change the circuit.
/// - An instance of a subcircuit with nothing in it, which flattening would drop.
/// - A word that has a value only in a circuit further out, and the model of an `M`, `Q` or `D` with the name of a
///   parameter.
/// - An independent source in either circuit. Those of a testbench, outside every subcircuit, do no harm.
/// - A model that is defined inside a subcircuit.
/// - Two circuits without devices, because a match would say nothing.
/// - Contradicting parameter rules, or a tolerance of 1,000,000 ppm or more.
pub fn compare(layout: Source<'_>, schematic: Source<'_>, options: &CompareOptions) -> Result<LvsReport> {
    compare_within(layout, schematic, options, None, EFFORT)
}

fn compare_within(layout: Source<'_>, schematic: Source<'_>, options: &CompareOptions, labelled: Option<bool>, effort: Effort) -> Result<LvsReport> {
    compare_and(layout, schematic, options, labelled, effort, |_| ()).map(|(report, ())| report)
}

/// A finished comparison, while the circuits it was made from are still there.
pub(crate) struct Compared<'c, 'a> {
    pub(crate) problem: &'c Problem<'a>,
    pub(crate) decision: &'c Decision,
    /// What was merged on each side.
    pub(crate) merges: [&'c [Merge]; 2],
    /// [`several_channels`](crate::fingers::several_channels) of the schematic. Nothing if widths are added up: one
    /// width can be drawn as any number of channels then.
    pub(crate) channels: Option<&'c HashMap<String, Option<u64>>>,
    pub(crate) effort: Effort,
}

/// Compare two circuits, and let `read` take what else it needs from the comparison.
///
/// `labelled` is for a layout whose labels are its ports. They do not say whether the ground is one, so it is if it is a
/// port of the schematic. The value says whether a net of the layout is labelled as the ground: a net `0` without a
/// device is not in its netlist. It is nothing for a layout that knows whether the ground is one of its ports.
pub(crate) fn compare_and<T>(
    layout: Source<'_>,
    schematic: Source<'_>,
    options: &CompareOptions,
    labelled: Option<bool>,
    effort: Effort,
    read: impl FnOnce(&Compared<'_, '_>) -> T,
) -> Result<(LvsReport, T)> {
    let rules = Rules::new(&options.parameters, WHAT)?;
    let finger_rules = FingerRules::new(&options.finger_counts, WHAT)?;
    let (layout_defaults, schematic_defaults) = (defaults(layout), defaults(schematic));
    let globals = Globals::new([layout.netlist, schematic.netlist]);
    let prepared = |source: Source<'_>, side: Side| {
        let place = format!("{side}: ");
        let netlist = with_transistors(source.netlist, &options.device_subcircuits, WHAT, &place)?;
        reduce_side(Source { netlist: &netlist, ..source }, &options.reduction, &finger_rules, &rules, &globals, WHAT, &place)
    };
    let sources = [(layout, Side::Layout), (schematic, Side::Schematic)];
    let (layout, schematic) = (prepared(layout, Side::Layout)?, prepared(schematic, Side::Schematic)?);
    let fingers = [(Side::Layout, layout.fingers), (Side::Schematic, schematic.fingers)];
    let fingers = fingers.into_iter().flat_map(|(side, devices)| devices.into_iter().map(move |(device, count)| Fingers { side, device, count }));
    let channels = (options.reduction.parallel_transistors != ParallelTransistors::AddWidths).then_some(&schematic.channels);
    let (layout, schematic) = (layout.reduced, schematic.reduced);
    let ground_ports = sources.iter().flat_map(|&(source, side)| ground_ports(source, side)).collect();
    let model_lines = sources.iter().map(|&(source, _)| model_lines(source, &options.device_subcircuits)).sum();
    if layout.circuit.devices.is_empty() && schematic.circuit.devices.is_empty() {
        return Err(Refusal::invalid(WHAT, "neither circuit has a device, so there is nothing to compare"));
    }

    let mut kinds = Kinds::default();
    let mut number = |circuit, side| Circuit::new(circuit, side, &mut kinds, &rules, &globals);
    let mut circuits = [number(&layout.circuit, Side::Layout)?, number(&schematic.circuit, Side::Schematic)?];
    if let Some(has_ground) = labelled {
        let [layout, schematic] = &mut circuits;
        if let Some(other) = schematic.named.get(&net_key("0")) {
            if has_ground {
                layout.add_ground();
            }
            if let Some(ground) = layout.named.get_mut(&net_key("0")) {
                ground.port = other.port;
            }
        }
    }
    let problem = Problem::new(circuits, kinds, rules);
    let decision = decide(&problem, effort);
    let more = read(&Compared { problem: &problem, decision: &decision, merges: [&layout.merges, &schematic.merges], channels, effort });
    let text_parameters = text_parameters(&problem);
    let provenance = options.design.as_ref().map(|design| Provenance {
        revision: design.revision,
        pdk: design.pdk.clone(),
        tool: "SiliconCraft native LVS".to_owned(),
        tool_version: env!("CARGO_PKG_VERSION").to_owned(),
    });
    let report = LvsReport {
        tops: Pair { layout: layout.circuit.name.clone(), schematic: schematic.circuit.name.clone() },
        verdict: decision.verdict,
        layout_defaults,
        schematic_defaults,
        options: options.clone(),
        text_parameters,
        ground_ports,
        model_lines,
        fingers: fingers.collect(),
        layout_merges: layout.merges,
        schematic_merges: schematic.merges,
        provenance,
        layout: None,
    };
    Ok((report, more))
}

/// The parameters that the top declares, as they are written.
fn defaults(source: Source<'_>) -> Vec<(String, String)> {
    let top = source.netlist.subcircuits.iter().find(|circuit| circuit.name.eq_ignore_ascii_case(source.top));
    top.map(|top| top.parameters.clone()).unwrap_or_default()
}

/// A verdict, and what the search for it says about which parts can belong together.
pub(crate) struct Decision {
    pub(crate) verdict: Verdict,
    /// The cells of [`Outcome::Found`], if the circuits match or differ in nothing but the names of ports.
    pub(crate) cells: Option<[Vec<u32>; 2]>,
    /// The [`net_key`] of each layout port that is connected as another schematic net is.
    pub(crate) misplaced: BTreeSet<String>,
}

fn decide(problem: &Problem<'_>, effort: Effort) -> Decision {
    let without_cells = |verdict: Verdict| Decision { verdict, cells: None, misplaced: BTreeSet::new() };
    let undecided = |reason: &str| without_cells(Verdict::Undecided { reason: reason.to_owned() });
    let outcome = correspondence(problem, Level::Exact, true, effort);
    // Circuits with different ports differ, whatever the search says about their insides.
    let same_ports = problem.have_same_ports();
    match outcome {
        Outcome::Found { image, guessed, cells } => {
            let (devices, nets) = by_kind(problem, &image);
            if is_isomorphism(problem, &devices, &nets) {
                Decision { cells: Some(cells), ..without_cells(Verdict::Matched(mapping(problem, &devices, &nets))) }
            } else if same_ports && guessed {
                undecided(if problem.loose { LOOSE } else { DEFECT })
            } else {
                let found = differences(problem, &Pairing::complete(&devices, &nets));
                let only_ports = !found.is_empty() && found.iter().all(|mismatch| matches!(mismatch, Mismatch::Ports { .. }));
                Decision { cells: only_ports.then_some(cells), ..mismatched(found) }
            }
        }
        Outcome::Impossible { guessed: true } if same_ports && problem.loose => undecided(LOOSE),
        Outcome::Stopped if same_ports => undecided(if problem.loose { LOOSE_LIMIT } else { LIMIT }),
        Outcome::Impossible { .. } | Outcome::Stopped => mismatched(explain(problem, effort)),
    }
}

const LOOSE: &str = "a tolerance links values that are not all within it of each other, and the search found no pairing of them that fits; \
                     a smaller tolerance avoids this";
const LIMIT: &str = "the circuits have so much symmetry that the search for a mapping reached its limit; ports, or different models on \
                     symmetric parts, reduce the search";
const LOOSE_LIMIT: &str = "the search for a mapping reached its limit, because a tolerance links values that are not all within it of each \
                           other and the circuits have much symmetry; a smaller tolerance reduces the search";
const DEFECT: &str = "the search ended without a mapping that passes the check and without a difference to show; please report this as a defect";

fn mismatched(mut mismatches: Vec<Mismatch>) -> Decision {
    if mismatches.is_empty() {
        // No claim without something to show for it.
        return Decision { verdict: Verdict::Undecided { reason: DEFECT.to_owned() }, cells: None, misplaced: BTreeSet::new() };
    }
    let misplaced = mismatches.iter().filter_map(|mismatch| if let Mismatch::MisplacedPorts { ports } = mismatch { Some(ports) } else { None });
    let misplaced = misplaced.flatten().filter(|port| port.counterpart.is_some()).map(|port| net_key(&port.net)).collect();
    let omitted = mismatches.len().saturating_sub(MAX_MISMATCHES);
    mismatches.truncate(MAX_MISMATCHES);
    Decision { verdict: Verdict::Mismatched { mismatches, omitted }, cells: None, misplaced }
}

/// The cells of [`Outcome::Found`] if the names of some layout nets had not been used. Every pairing that uses them
/// stays within these larger cells.
pub(crate) fn cells_without(problem: &Problem<'_>, level: Level, is_left_out: impl Fn(u32) -> bool) -> Option<[Vec<u32>; 2]> {
    let graphs = problem.graphs(level == Level::Exact);
    let mut partition = Partition::new(&graphs, &problem.colours_where(level, |net| !is_left_out(net)))?;
    (partition.refine() == Refined::Stable).then(|| partition.cells())
}

/// The cells of [`Outcome::Found`] when values and models do not count, if all connections agree then.
pub(crate) fn connected_alike(problem: &Problem<'_>, effort: Effort) -> Option<[Vec<u32>; 2]> {
    let Outcome::Found { image, cells, .. } = correspondence(problem, Level::Element, true, effort) else {
        return None;
    };
    let (devices, nets) = by_kind(problem, &image);
    let is_about_connections =
        |mismatch: &Mismatch| matches!(mismatch, Mismatch::Connection { .. } | Mismatch::Devices { .. } | Mismatch::MisplacedPorts { .. });
    let found = differences(problem, &Pairing::complete(&devices, &nets));
    (!found.iter().any(is_about_connections)).then_some(cells)
}

/// Look for a pairing in which connections agree, and devices agree as far as `level` asks. Without
/// `anchored`, ports may correspond to nets with other names.
fn correspondence(problem: &Problem<'_>, level: Level, anchored: bool, effort: Effort) -> Outcome {
    let exact = level == Level::Exact;
    let graphs = problem.graphs(exact);
    let Some(partition) = Partition::new(&graphs, &problem.colours(level, anchored)) else {
        return Outcome::Impossible { guessed: false };
    };
    let same_name = problem.same_names();
    let prefer = (!exact).then(|| problem.colours(Level::Exact, true));
    let value_order = (exact && problem.loose).then(|| problem.value_order());
    let layout_devices = problem.device_count(0) as u32;
    let close = |a: u32, b: u32| {
        let fits = |turned: bool| parameter_differences(problem.kind(0, a), problem.kind(1, b), turned, &problem.rules).is_empty();
        a >= layout_devices || fits(false) || (problem.kind(0, a).turnable && fits(true))
    };
    let guide =
        Guide { same_name: &same_name, prefer: prefer.as_ref(), loose: value_order.as_ref().map(|value_order| Loose { value_order, close: &close }) };
    let terminals = graphs.iter().map(|graph| graph.terminal_count() as u64).sum::<u64>();
    search(partition, &guide, effort.fixed.saturating_add(terminals.saturating_mul(effort.per_terminal)))
}

/// Describe the differences of two circuits that do not correspond. If they do after leaving out one kind of
/// information, only that differs: parameters, then models, then port names. Otherwise a connection or
/// a device differs, and [`align`] pairs as much as it can around the difference.
fn explain(problem: &Problem<'_>, effort: Effort) -> Vec<Mismatch> {
    for (level, anchored) in [(Level::Merged, true), (Level::Element, true), (Level::Exact, false)] {
        if let Outcome::Found { image, .. } = correspondence(problem, level, anchored, effort) {
            let (devices, nets) = by_kind(problem, &image);
            return differences(problem, &Pairing::complete(&devices, &nets));
        }
    }
    let [anchored, free] = [true, false].map(|anchored| differences(problem, &align(problem, anchored)));
    let total = |mismatches: &[Mismatch]| mismatches.iter().map(size).sum::<usize>();
    if total(&free) < total(&anchored) { free } else { anchored }
}

/// Split the images of all vertices into those of devices and of nets, each counted from 0. A complete
/// pairing means that both sides have the same number of devices.
fn by_kind(problem: &Problem<'_>, image: &[u32]) -> (Vec<u32>, Vec<u32>) {
    let (devices, nets) = image.split_at(problem.device_count(0));
    let first_net = problem.device_count(1) as u32;
    (devices.to_vec(), nets.iter().map(|net| net - first_net).collect())
}

fn mapping(problem: &Problem<'_>, devices: &[u32], nets: &[u32]) -> Mapping {
    let [layout, schematic] = &problem.circuits;
    let pair = |layout: &str, schematic: &str| Pair { layout: layout.to_owned(), schematic: schematic.to_owned() };
    let devices = devices.iter().zip(0..).map(|(&image, device)| pair(layout.device_name(device), schematic.device_name(image)));
    let nets = nets.iter().zip(0..).map(|(&image, net)| pair(layout.net_name(net), schematic.net_name(image)));
    Mapping { devices: devices.collect(), nets: nets.collect() }
}

fn text_parameters(problem: &Problem<'_>) -> Vec<TextParameter> {
    let mut uses = vec![0; problem.kinds.len()];
    problem.circuits.iter().flat_map(|circuit| &circuit.devices).for_each(|(kind, _)| uses[*kind as usize] += 1);
    let mut counts: BTreeMap<(char, String), usize> = BTreeMap::new();
    for (kind, uses) in problem.kinds.iter().zip(uses) {
        let per_end = (0..2).flat_map(|end| kind.ends[end].iter().map(move |parameter| (name_at_end(&parameter.name, end), parameter)));
        let shared = kind.shared.iter().map(|parameter| (parameter.name.as_str(), parameter));
        for (name, _) in shared.chain(per_end).filter(|(_, parameter)| matches!(parameter.value, Value::Text(_))) {
            *counts.entry((kind.element, name.to_owned())).or_default() += uses;
        }
    }
    counts.into_iter().map(|((element, parameter), devices)| TextParameter { element, parameter, devices }).collect()
}

#[cfg(test)]
mod tests;
