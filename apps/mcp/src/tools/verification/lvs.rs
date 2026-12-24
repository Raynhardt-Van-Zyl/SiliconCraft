//! The comparison of a layout with a schematic of the project or with the text of a netlist.
//!
//! Only a proven match reads as one. A layout that was not understood as a whole is incomplete, whatever the rest
//! of it compares to, and a comparison that found no answer is undecided.

use std::collections::{BTreeMap, BTreeSet};

use serde_json::{Map, Value, json};
use siliconcraft_database::{Database, ViewId};
use siliconcraft_engine::{CompareOptions, Extraction, LayerId, LvsReport, LvsSource, Refusal, Result, Session};
use siliconcraft_geometry::Rect;
use siliconcraft_lvs::{
    Body, Finding, GroundPort, LayoutScope, LinkedNames, Mismatch, NetPlace, NetRef, Pair, ParallelTransistors, Place, PortSource, Reduction, Side,
    Unrecognised, Verdict,
};
use siliconcraft_netlist::{Dialect, Netlist, parse};

use super::super::args::Args;
use super::super::queries::list_by_position;
use super::super::reply::{MAX_TEXT_CHARS, Reply, point, put_list, put_text, rect, text};
use super::super::schematics::{erc_status_name, schematic_view};
use super::nets::{labels_in_placed_cells, layers_without_conductor, placed_shape};
use super::{Check, Project};
use size::{LIMITS, Limits, check_size};

mod size;

const WHAT: &str = "mcp::run_lvs";
/// The longest netlist that a call can have, in characters. A message holds four times as many bytes, and parsing
/// takes about forty times the memory of the text.
pub(in super::super) const MAX_NETLIST: usize = 256 * 1024;
/// The most bytes of a list in the part of an answer that every page has, and in an entry.
const PART: usize = 1024;
/// The same for the layers that names came from.
const LINKED: usize = 3 * PART;

const SCOPE: &str = "Only MOS transistors are recognised, and drawn resistors and other devices are read as wires or not at all. No \
                     comparison with a reference LVS tool has been made, and this is not a sign-off result.";

/// Added if a name comes from a layer that belongs to a conductor.
const LINKED_SCOPE: &str = "Names from other layers are wrong if the PDK gives such a layer the wrong conductor, and then the result can be too.";

/// Added if a port `gnd` is on another net than the ground.
const GROUND_SCOPE: &str = "A port gnd on another net was taken as connected to it, but ngspice connects it to the ground instead.";

/// What the layout is compared with.
#[derive(PartialEq, Eq)]
enum Other {
    Schematic(ViewId),
    Netlist { text: String, top: String },
}

/// The last comparison, for the pages after the first.
pub(super) struct Compared {
    view: ViewId,
    other: Other,
    merge: ParallelTransistors,
    layout: Extraction,
    report: LvsReport,
    /// What the answer says about the other side.
    described: Value,
    /// How many ports the other side has.
    ports: usize,
    /// The layers of the labels of the layout that name nothing for want of a conductor, and what to declare.
    without_conductor: Option<Value>,
}

pub(super) fn run(project: &mut Project, args: Args) -> Result<Reply> {
    let view = ViewId(args.id("view_id")?);
    let revision = project.session.database()?.revision()?;
    let other = other_side(args)?;
    let merge = match args.text_if_given("merge_parallel")? {
        Some("widths") => ParallelTransistors::AddWidths,
        Some(_) => ParallelTransistors::AddMultipliers,
        None => ParallelTransistors::Keep,
    };
    let same = |last: &Compared| (last.view, last.merge, last.layout.provenance().revision) == (view, merge, revision) && last.other == other;
    if !project.checks.lvs.as_ref().is_some_and(same) {
        let compared = compare(&project.session, view, other, merge, LIMITS)?;
        let (mismatches, omitted) = differences(&compared.report.verdict);
        let results = vec![
            ("compared_with", compared.described.clone()),
            ("not_understood_count", json!(compared.layout.findings().len())),
            ("difference_count", json!(mismatches.len() + omitted)),
        ];
        project.checks.finished(view, Check::Lvs, revision, status_name(&compared.report.verdict), results);
        project.checks.lvs = Some(compared);
    }
    let Some(compared) = &project.checks.lvs else {
        return Err(Refusal::invalid(WHAT, "the comparison left no result"));
    };
    let mut reply = project.answer()?;
    compared.describe(&mut reply);
    let (mismatches, _) = differences(&compared.report.verdict);
    let problems = compared.layout.findings().iter().map(Problem::NotUnderstood).chain(mismatches.iter().map(Problem::Difference));
    list_by_position(&mut reply, args, "problems", problems, |problem| match problem {
        Problem::NotUnderstood(finding) => show_finding(finding),
        Problem::Difference(mismatch) => compared.show_difference(&project.session, mismatch),
    })?;
    Ok(reply)
}

enum Problem<'a> {
    NotUnderstood(&'a Finding),
    Difference(&'a Mismatch),
}

fn other_side(args: Args) -> Result<Other> {
    match (args.id_if_given("schematic_view_id")?, args.text_if_given("netlist")?, args.text_if_given("top")?) {
        (Some(view), None, None) => Ok(Other::Schematic(ViewId(view))),
        (None, Some(text), Some(top)) => Ok(Other::Netlist { text: text.to_owned(), top: top.to_owned() }),
        _ => Err(Refusal::invalid(WHAT, "give either schematic_view_id, or both netlist and top")),
    }
}

/// `limits` are for the other side.
fn compare(session: &Session, view: ViewId, other: Other, merge: ParallelTransistors, limits: Limits) -> Result<Compared> {
    let written;
    let parsed;
    let (netlist, top, described) = match &other {
        Other::Schematic(schematic) => {
            let database = session.database()?;
            let cell = cell_name(database, *schematic)?;
            written = session.schematic_netlist(*schematic)?;
            let erc = erc_status_name(written.erc.found.status());
            (&written.netlist, cell, json!({"schematic_view_id": schematic.0, "cell": text(cell), "erc_status": erc}))
        }
        Other::Netlist { text: netlist, top } => {
            parsed = parse(netlist, Dialect::Ngspice)?;
            if let Some(file) = parsed.includes.first() {
                let reason = format!("the netlist includes the file {file:?}. No file is read here: pass a netlist that has everything in it");
                return Err(Refusal::unsupported(WHAT, reason));
            }
            (&parsed, top.as_str(), json!({"netlist_title": text(&parsed.title), "top": text(top)}))
        }
    };
    check_size(netlist, top, limits)?;
    let options = CompareOptions { reduction: Reduction { parallel_transistors: merge, ..Reduction::default() }, ..CompareOptions::default() };
    let (layout, report) = session.run_lvs(view, LvsSource { netlist, top }, &options)?;
    let ports = port_count(netlist, top);
    // Labels inside placed cells name nothing in a comparison, whatever their layer.
    let own = layout.connectivity().unattached_labels().iter().filter(|label| label.label.placed.path.is_empty());
    let without_conductor = layers_without_conductor(session, own)?;
    Ok(Compared { view, other, merge, layout, report, described, ports, without_conductor })
}

fn cell_name(database: &Database, schematic: ViewId) -> Result<&str> {
    Ok(&database.cell(schematic_view(database, schematic)?.cell)?.name)
}

fn port_count(netlist: &Netlist, top: &str) -> usize {
    netlist.subcircuits.iter().find(|circuit| circuit.name.eq_ignore_ascii_case(top)).map_or(0, |circuit| circuit.ports.len())
}

fn status_name(verdict: &Verdict) -> &'static str {
    match verdict {
        Verdict::Matched(_) => "matched",
        Verdict::Mismatched { .. } => "mismatched",
        Verdict::Undecided { .. } => "undecided",
        Verdict::Incomplete { .. } => "incomplete",
    }
}

/// The verdict about what was understood, which is the whole one if everything was.
fn understood(verdict: &Verdict) -> &Verdict {
    if let Verdict::Incomplete { found, .. } = verdict { found } else { verdict }
}

/// The differences, and how many more the comparison did not keep.
fn differences(verdict: &Verdict) -> (&[Mismatch], usize) {
    if let Verdict::Mismatched { mismatches, omitted } = understood(verdict) { (mismatches, *omitted) } else { (&[], 0) }
}

/// The verdict in words that cannot be taken for a match when it is none.
fn meaning(verdict: &Verdict) -> String {
    match verdict {
        Verdict::Matched(mapping) => {
            format!("The layout matches: {} device(s) and {} net(s) correspond", mapping.devices.len(), mapping.nets.len())
        }
        Verdict::Mismatched { mismatches, omitted } => format!("The layout does not match: {} difference(s)", mismatches.len() + omitted),
        Verdict::Undecided { .. } => "Undecided, which is not a match".to_owned(),
        Verdict::Incomplete { findings, .. } => format!(
            "Incomplete: {findings} finding(s) in the layout, so this is neither a match nor a proven difference. status_of_understood_part and \
             the differences cover only what was understood, and prove nothing"
        ),
    }
}

impl Compared {
    fn describe(&self, reply: &mut Reply) {
        let Self { layout, report, .. } = self;
        let verdict = &report.verdict;
        reply.set("view_id", json!(self.view.0));
        reply.set("status", json!(status_name(verdict)));
        reply.set("matched", json!(report.matched()));
        reply.set("meaning", json!(meaning(verdict)));
        if matches!(verdict, Verdict::Incomplete { .. }) {
            reply.set("status_of_understood_part", json!(status_name(understood(verdict))));
        }
        if let Verdict::Undecided { reason } = understood(verdict) {
            reply.set_text("undecided_reason", reason);
        }
        reply.set("compared_with", self.described.clone());
        reply.provenance(layout.provenance());
        let (mismatches, omitted) = differences(verdict);
        reply.set("not_understood_count", json!(layout.findings().len()));
        reply.set("difference_count", json!(mismatches.len() + omitted));
        if omitted > 0 {
            reply.set("differences_not_listed", json!(omitted));
        }

        let mut devices: BTreeMap<&str, usize> = BTreeMap::new();
        for device in layout.devices() {
            *devices.entry(&device.device).or_default() += 1;
        }
        reply.set("layout_transistor_count", json!(layout.devices().len()));
        reply.list_cut("layout_transistors", PART, devices.iter(), |(device, count)| json!({"device": text(device), "count": count}));
        let merge = match self.merge {
            ParallelTransistors::Keep => json!("nothing"),
            by => json!({
                "by": if by == ParallelTransistors::AddWidths { "widths" } else { "multipliers" },
                "layout_result_count": report.layout_merges.len(),
                "other_result_count": report.schematic_merges.len(),
            }),
        };
        reply.set("merged_parallel", merge);
        // The layout netlist has no parameters of its own, so only the other side can have defaults.
        if !report.schematic_defaults.is_empty() {
            reply.list_cut("only_for_default_parameters", PART, report.schematic_defaults.iter(), |(name, value)| text(&format!("{name}={value}")));
        }
        if !report.text_parameters.is_empty() {
            reply.list_cut(
                "compared_as_text",
                PART,
                report.text_parameters.iter(),
                |compared| json!({"element": compared.element.to_string(), "parameter": text(&compared.parameter), "device_count": compared.devices}),
            );
        }
        if !report.fingers.is_empty() {
            // The layout netlist has a device for each finger, so all of these are on the other side. Added widths forget how
            // many there were.
            let key = match report.options.reduction.parallel_transistors {
                ParallelTransistors::AddWidths => "compared_by_total_width",
                ParallelTransistors::Keep | ParallelTransistors::AddMultipliers => "compared_finger_by_finger",
            };
            reply.list_cut(key, PART / 2, report.fingers.iter(), |fingers| json!({"device": text(&fingers.device), "finger_count": fingers.count}));
        }
        if report.model_lines > 0 {
            reply.set("m_lines_read_as_subcircuit_transistors", json!(report.model_lines));
        }
        if !report.ground_ports.is_empty() {
            reply.list_cut(
                "ports_named_gnd_on_other_nets",
                PART / 2,
                report.ground_ports.iter(),
                |GroundPort { side, subcircuit, port, instances }| {
                    let side = if *side == Side::Layout { "layout" } else { "other" };
                    json!({"side": side, "subcircuit": text(subcircuit), "port": text(port), "instance_count": instances})
                },
            );
        }
        self.describe_scope(reply);
    }

    /// What the verdict rests on in the layout, and what it does not cover. None of it prevents a match.
    fn describe_scope(&self, reply: &mut Reply) {
        // Without `..`, so that a new field cannot be left out of the answer unseen.
        let LayoutScope {
            substrate,
            ports,
            unrecognised,
            not_given,
            shared_models,
            unread_layers,
            idle_diffusion,
            shorted_junctions,
            idle_wells,
            labels_not_read,
            linked_names,
        } = self.layout.scope();
        let ports_from = match ports {
            PortSource::ViewPorts => "layout_view",
            PortSource::Labels => "labels",
        };
        let ports = port_count(self.layout.partial_netlist(), self.layout.top());
        reply.set("ports", json!({"layout": ports, "layout_ports_from": ports_from, "other": self.ports}));
        // Its taps are on that net, or a finding says which nets they are on.
        let Body { kind: _, place: _, net, tap_nets: _, taps, devices } = substrate;
        reply.set("substrate", json!({"net": text(net), "tap_count": taps, "transistor_count": devices}));
        if !linked_names.is_empty() {
            // Whether a layer belongs to its conductor can only be judged if it is shown. So all layers of a usual process
            // are, and the more there are, the fewer names each has.
            let names_room = (LINKED / linked_names.len()).saturating_sub(96).clamp(64, PART / 2);
            reply.list_cut("names_from_other_layers", LINKED, linked_names.iter(), |LinkedNames { layer, conductor, names }| {
                let mut entry = Map::new();
                entry.insert("layer_id".into(), json!(layer.0));
                entry.insert("conductor_layer_id".into(), json!(conductor.0));
                put_list(&mut entry, "names", names_room, names.iter(), |name| text(name));
                Value::Object(entry)
            });
        }

        // Half of the list that the entry is in, so that one entry with very many names is still shown.
        let with_names = |key: &str, name: &str, list: &str, names: &[String]| {
            let mut entry = Map::new();
            put_text(&mut entry, key, name);
            put_list(&mut entry, list, PART / 2, names.iter(), |name| text(name));
            Value::Object(entry)
        };
        let mut not = Map::new();
        put_list(&mut not, "unrecognised_devices", PART, unrecognised.iter(), |Unrecognised { device, kind: _ }| text(device));
        put_list(&mut not, "parameters_not_extracted", PART, not_given.iter(), |(device, parameters)| {
            with_names("device", device, "parameters", parameters)
        });
        put_list(&mut not, "models_shared_by_devices", PART, shared_models.iter(), |(model, devices)| with_names("model", model, "devices", devices));
        put_list(&mut not, "layer_ids_not_read", PART, unread_layers.iter(), |layer| json!(layer.0));
        for (key, count) in [
            ("idle_diffusion_count", *idle_diffusion),
            ("junction_shorted_by_abutting_tap_count", *shorted_junctions),
            ("idle_well_count", *idle_wells),
            ("label_on_other_layers_count", *labels_not_read),
            ("label_in_placed_cells_count", labels_in_placed_cells(self.layout.connectivity())),
        ] {
            not.insert(key.into(), json!(count));
        }
        if let Some(layers) = &self.without_conductor {
            not.insert("layers_without_conductor".into(), layers.clone());
        }
        reply.set("not_covered", Value::Object(not));
        let more = [(linked_names.is_empty(), LINKED_SCOPE), (self.report.ground_ports.is_empty(), GROUND_SCOPE)];
        let more = more.into_iter().filter(|(is_empty, _)| !is_empty).map(|(_, text)| text);
        reply.set("scope", json!(std::iter::once(SCOPE).chain(more).collect::<Vec<_>>().join(" ")));
    }

    /// One difference with its names on both sides, and where the layout devices and nets in it are.
    fn show_difference(&self, session: &Session, mismatch: &Mismatch) -> Value {
        let mut entry = Map::new();
        let mut places: Vec<Named<'_>> = Vec::new();
        let kind = match mismatch {
            Mismatch::Ports { layout, schematic } => {
                put_list(&mut entry, "only_in_layout", PART, layout.iter(), |net| net_pair(net, "layout", "other"));
                put_list(&mut entry, "only_in_other", PART, schematic.iter(), |net| net_pair(net, "other", "layout"));
                places.extend(layout.iter().map(|net| Named::Net(&net.net)));
                places.extend(schematic.iter().filter_map(|net| net.counterpart.as_deref()).map(Named::Net));
                "ports"
            }
            Mismatch::MisplacedPorts { ports } => {
                put_list(&mut entry, "nets", PART, ports.iter(), |net| net_pair(net, "layout", "other"));
                places.extend(ports.iter().map(|net| Named::Net(&net.net)));
                "misplaced_ports"
            }
            Mismatch::Devices { side, model, names, .. } => {
                if let Some(model) = model {
                    put_text(&mut entry, "model", model);
                }
                put_list(&mut entry, "names", PART, names.iter(), |name| text(name));
                if *side == Side::Layout {
                    places.extend(names.iter().map(|name| Named::Device(name)));
                    "devices_only_in_layout"
                } else {
                    "devices_only_in_other"
                }
            }
            Mismatch::Connection { layout, schematic, terminals } => {
                entry.insert("layout_net".into(), net_pair(layout, "layout", "other"));
                entry.insert("other_net".into(), net_pair(schematic, "other", "layout"));
                put_list(
                    &mut entry,
                    "terminals",
                    PART,
                    terminals.iter(),
                    |(layout, other)| json!({"layout": text(&layout.to_string()), "other": text(&other.to_string())}),
                );
                places.push(Named::Net(&layout.net));
                places.extend(terminals.iter().map(|(layout, _)| Named::Device(&layout.device)));
                "connection"
            }
            Mismatch::Model { layout, schematic, devices } => {
                put_values(&mut entry, layout.as_deref(), schematic.as_deref());
                put_devices(&mut entry, devices, &mut places);
                "model"
            }
            Mismatch::Parameter { parameter, layout, schematic, as_text, devices, .. } => {
                put_text(&mut entry, "parameter", parameter);
                put_values(&mut entry, layout.as_deref(), schematic.as_deref());
                if *as_text {
                    entry.insert("compared_as_text".into(), json!(true));
                }
                put_devices(&mut entry, devices, &mut places);
                "parameter"
            }
        };
        entry.insert("problem".into(), json!(kind));
        put_text(&mut entry, "message", &mismatch.to_string());
        // Several terminals can be of one device, and both sides can name one net.
        let mut seen = BTreeSet::new();
        places.retain(|named| seen.insert(*named));
        put_list(&mut entry, "layout_places", 2 * PART, places.into_iter(), |named| self.place(session, *named));
        Value::Object(entry)
    }

    /// Where a device or a net of the layout is, as far as it has a place.
    fn place(&self, session: &Session, named: Named<'_>) -> Value {
        let mut entry = Map::new();
        match named {
            Named::Device(name) => {
                put_text(&mut entry, "device", name);
                if let Some(device) = self.layout.device(name) {
                    entry.insert("channel".into(), place(device.active, &device.channel));
                }
                let merged = self.report.layout_merges.iter().find(|merge| merge.device == name && merge.from.len() > 1);
                if let Some(merged) = merged {
                    entry.insert("first_of_merged_count".into(), json!(merged.from.len()));
                }
            }
            Named::Net(name) => {
                put_text(&mut entry, "net", name);
                let found = self.layout.connectivity();
                match self.layout.net(name) {
                    Some(NetPlace::Conductors(net)) => {
                        if let Some(shape) = found.nets().get(net).and_then(|net| net.shapes.first()) {
                            entry.insert("first_shape".into(), placed_shape(session, found, shape));
                        }
                    }
                    Some(NetPlace::Body(body)) => {
                        let place = self.layout.bodies().get(body).and_then(|body| body.place);
                        entry.insert("body".into(), place.map_or_else(|| json!("substrate"), |place| rect(&place)));
                    }
                    None => {}
                }
            }
        }
        Value::Object(entry)
    }
}

/// Something in the layout netlist.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Named<'a> {
    Device(&'a str),
    Net(&'a str),
}

fn put_values(entry: &mut Map<String, Value>, layout: Option<&str>, other: Option<&str>) {
    for (key, value) in [("layout", layout), ("other", other)] {
        entry.insert(key.into(), value.map(text).unwrap_or_default());
    }
}

fn put_devices<'a>(entry: &mut Map<String, Value>, devices: &'a [Pair], places: &mut Vec<Named<'a>>) {
    put_list(entry, "devices", PART, devices.iter(), |pair| json!({"layout": text(&pair.layout), "other": text(&pair.schematic)}));
    places.extend(devices.iter().map(|pair| Named::Device(&pair.layout)));
}

/// A net under the name of its side, and the net it corresponds to under that of the other, or null.
fn net_pair(net: &NetRef, side: &str, other: &str) -> Value {
    json!({side: text(&net.net), other: net.counterpart.as_deref().map(text)})
}

fn place(layer: LayerId, area: &Rect) -> Value {
    json!({"layer_id": layer.0, "bounds": rect(area)})
}

/// The message names the kind of the problem and all that is known about it.
fn show_finding(Finding { problem, places }: &Finding) -> Value {
    /// The most characters of a message after a label or name that it starts with.
    const REASON: usize = 160;
    let mut entry = Map::new();
    entry.insert("problem".into(), json!("not_understood"));
    let message = problem.to_string();
    put_text(&mut entry, "message", &message);
    // Some messages start with a label and then say what is wrong with it. If the label fills all that is shown, that
    // would be missing.
    let length = message.chars().count();
    if length > MAX_TEXT_CHARS {
        entry.insert("message_end".into(), json!(message.chars().skip(length - REASON).collect::<String>()));
    }
    // As verification.extract_nets says it, and outside the message, which is cut if a label is very long.
    match problem {
        siliconcraft_lvs::Problem::UncoveredPin { conductor, gap } => {
            entry.insert("conductor_layer_id".into(), json!(conductor.0));
            entry.insert("first_gap_nm".into(), point(*gap));
        }
        siliconcraft_lvs::Problem::LooseLabel { conductor: Some(conductor), .. } => {
            entry.insert("conductor_layer_id".into(), json!(conductor.0));
        }
        _ => {}
    }
    put_list(&mut entry, "layout_places", 4 * PART, places.iter(), |Place { layer, area }| place(*layer, area));
    Value::Object(entry)
}

#[cfg(test)]
mod tests;
