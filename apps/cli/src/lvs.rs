//! Comparing the transistors of a layout cell with a netlist file.

use std::collections::{BTreeMap, BTreeSet};
use std::fs::File;
use std::io::Read;
use std::path::{Path, PathBuf};

use serde_json::{Value, json};
use siliconcraft_engine::{CompareOptions, Extraction, LayerId, LvsReport, LvsSource, Session};
use siliconcraft_geometry::Rect;
use siliconcraft_lvs::{
    Check, Finding, GroundPort, LinkedNames, Merge, Mismatch, ParallelTransistors, ParameterRule, Place, PortSource, Reduction, Side, Verdict,
};
use siliconcraft_netlist::{Dialect, Netlist, parse};
use siliconcraft_pdk::{DeviceDef, Technology};

use crate::nets::{
    JSON_LISTS, LISTED, Lists, labels_in_placed_cells, layers_json, layers_without_conductor, listing, no_conductor_text, object, quoted, section,
};
use crate::{Refusal, Result};

/// The largest netlist file that is read. Parsing takes about forty times this much memory, and a flat line for each
/// transistor that a layout can have still fits.
const NETLIST_BYTES: u64 = 16 << 20;
/// The most characters of a finding or difference that the text report shows. Names can have any length.
const LINE_LENGTH: usize = 2000;

const SCOPE: &str = "Only MOS transistors are recognised, and drawn resistors and other devices are read as wires or not at all. No \
                     comparison with a reference LVS tool has been made, and this is not a sign-off result.";
const NOT_PROVEN: &str = "What was understood of the layout compares as follows. This covers only that part and proves nothing";

/// The arguments of the `lvs` command.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LvsArgs {
    pub dir: PathBuf,
    pub cell: String,
    pub library: String,
    pub pdk: PathBuf,
    /// An ngspice netlist file.
    pub netlist: PathBuf,
    /// The subcircuit of the netlist to compare with.
    pub top: String,
    /// Which parallel transistors to merge on both sides first.
    pub merge: ParallelTransistors,
    /// Parameters of MOS transistors that are not compared. One of a source or drain covers the same one of the other.
    pub ignore: Vec<String>,
    pub json: bool,
}

/// Read the value of `--merge`.
pub(crate) fn parse_merge(value: &str) -> Result<ParallelTransistors> {
    match value {
        "multipliers" => Ok(ParallelTransistors::AddMultipliers),
        "widths" => Ok(ParallelTransistors::AddWidths),
        _ => Err(Refusal::invalid("cli::parse_args", format!("--merge {value:?} must be multipliers or widths"))),
    }
}

/// Read the value of `--ignore`, given the ones before it.
pub(crate) fn parse_ignored(value: &str, before: &[String]) -> Result<String> {
    let invalid = |reason: &str| Err(Refusal::invalid("cli::parse_args", format!("--ignore {value:?} {reason}")));
    if !siliconcraft_netlist::is_name(value) {
        return invalid("must be the name of a parameter");
    }
    if ["w", "l", "m"].iter().any(|name| name.eq_ignore_ascii_case(value)) {
        return invalid("would leave out the size or the number of transistors, which is what lvs compares");
    }
    if before.iter().any(|name| name.eq_ignore_ascii_case(value)) {
        return invalid("is given more than once");
    }
    Ok(value.to_owned())
}

/// The rules that leave the parameters of `--ignore` out of the comparison. A number of gate fingers has to count.
pub(crate) fn ignore_rules(what: &'static str, parameters: &[String], technology: &Technology) -> Result<Vec<ParameterRule>> {
    let rule = |parameter: &String| {
        let counts = |device: &&DeviceDef| device.finger_count.as_ref().is_some_and(|name| name.eq_ignore_ascii_case(parameter));
        if let Some(device) = technology.devices.iter().find(counts) {
            let reason = format!("--ignore {parameter:?} would leave out the number of gate fingers of {}", quoted(&device.name));
            return Err(Refusal::invalid(what, reason));
        }
        Ok(ParameterRule { element: 'M', parameter: parameter.clone(), check: Check::Ignored })
    };
    parameters.iter().map(rule).collect()
}

/// The parameters that were left out, each with the one that is the same for the other end of a transistor.
pub(crate) fn ignored_text(rules: &[ParameterRule]) -> String {
    let ignored = rules.iter().filter(|rule| rule.check == Check::Ignored).map(|rule| {
        let other = rule.other_end().map_or_else(String::new, |other| format!(" and {other}"));
        format!("{} {}{other}", rule.element, rule.parameter)
    });
    format!("Ignored parameters: {}", or_none(listing(ignored.collect::<Vec<_>>().into_iter())))
}

/// What a comparison leaves out or allows, as a member of a JSON report.
pub(crate) fn rules_json(rules: &[ParameterRule]) -> Value {
    let rules = rules.iter().map(|rule| {
        let ppm = if let Check::Within { ppm } = rule.check { Some(ppm) } else { None };
        let (element, ignored) = (rule.element.to_string(), rule.check == Check::Ignored);
        json!({ "element": element, "parameter": rule.parameter, "other_end": rule.other_end(), "ignored": ignored, "tolerance_ppm": ppm })
    });
    rules.collect()
}

/// A report of the comparison, and whether the layout matches the netlist.
pub(crate) fn check(args: &LvsArgs) -> Result<(String, bool)> {
    let session = Session::open_with_pdk(&args.dir, &args.pdk)?;
    let view = session.find_layout(&args.library, &args.cell)?;
    let netlist = parse(&read_netlist(&args.netlist, NETLIST_BYTES)?, Dialect::Ngspice)?;
    let options = CompareOptions {
        parameters: ignore_rules("cli::lvs", &args.ignore, session.technology()?)?,
        reduction: Reduction { parallel_transistors: args.merge, ..Reduction::default() },
        ..CompareOptions::default()
    };
    let (layout, report) = session.run_lvs(view, LvsSource { netlist: &netlist, top: &args.top }, &options)?;
    let layers = session.technology()?.layers.iter().map(|layer| (layer.id, layer.name.as_str())).collect();
    let own = layout.connectivity().unattached_labels().iter().filter(|label| label.label.placed.path.is_empty());
    let without_conductor = layers_without_conductor(&session, own)?;
    let printer = Printer { args, netlist: &netlist, layout: &layout, report: &report, layers, without_conductor };
    let output = if args.json { printer.json(JSON_LISTS)? } else { printer.text()? };
    Ok((output, report.matched()))
}

fn read_netlist(path: &Path, limit: u64) -> Result<String> {
    const WHAT: &str = "cli::lvs";
    let failed = |error: std::io::Error| Refusal::io(WHAT, format!("{}: {error}", path.display()));
    let mut bytes = Vec::new();
    // One byte more than allowed tells a longer file, whatever its length is said to be.
    File::open(path).map_err(failed)?.take(limit + 1).read_to_end(&mut bytes).map_err(failed)?;
    if bytes.len() as u64 > limit {
        return Err(Refusal::unsupported(WHAT, format!("{} has more than {limit} bytes, the limit for a netlist", path.display())));
    }
    String::from_utf8(bytes).map_err(|_| Refusal::invalid(WHAT, format!("{} is not UTF-8 text", path.display())))
}

struct Printer<'a> {
    args: &'a LvsArgs,
    netlist: &'a Netlist,
    layout: &'a Extraction,
    report: &'a LvsReport,
    layers: BTreeMap<LayerId, &'a str>,
    /// The pin and label layers whose labels name nothing because the technology gives them no conductor.
    without_conductor: Vec<LayerId>,
}

impl Printer<'_> {
    /// The verdict about the netlist of what was understood, which is the whole one if nothing was reported.
    fn found(&self) -> &Verdict {
        match &self.report.verdict {
            Verdict::Incomplete { found, .. } => found,
            verdict => verdict,
        }
    }

    /// The differences, and how many more the comparison did not list.
    fn mismatches(&self) -> (&[Mismatch], usize) {
        match self.found() {
            Verdict::Mismatched { mismatches, omitted } => (mismatches, *omitted),
            _ => (&[], 0),
        }
    }

    fn device_counts(&self) -> BTreeMap<&str, usize> {
        let mut counts = BTreeMap::new();
        for device in self.layout.devices() {
            *counts.entry(device.device.as_str()).or_default() += 1;
        }
        counts
    }

    /// The number of ports of the layout and of the schematic.
    fn port_counts(&self) -> [usize; 2] {
        let count = |netlist: &Netlist, top: &str| {
            netlist.subcircuits.iter().find(|circuit| circuit.name.eq_ignore_ascii_case(top)).map_or(0, |circuit| circuit.ports.len())
        };
        [count(self.layout.partial_netlist(), self.layout.top()), count(self.netlist, &self.args.top)]
    }

    fn layer(&self, layer: LayerId) -> String {
        self.layers.get(&layer).map_or_else(|| format!("layer {}", layer.0), |name| quoted(name))
    }

    fn place_text(&self, Place { layer, area: Rect { min, max } }: &Place) -> String {
        if min == max {
            return format!("({}, {}) nm on {}", min.x, min.y, self.layer(*layer));
        }
        format!("({}, {}) to ({}, {}) nm on {}", min.x, min.y, max.x, max.y, self.layer(*layer))
    }

    fn finding_text(&self, Finding { problem, places }: &Finding) -> String {
        let text = cut(&problem.to_string());
        if places.is_empty() { text } else { format!("{text}: {}", listing(places.iter().map(|place| self.place_text(place)))) }
    }

    /// The difference in words, and the channel of every layout device in it.
    fn mismatch_text(&self, mismatch: &Mismatch) -> String {
        let devices = layout_devices(mismatch);
        let places = devices.iter().filter_map(|name| {
            let device = self.layout.device(name)?;
            let place = self.place_text(&Place { layer: device.active, area: device.channel });
            let merge = self.report.layout_merges.iter().find(|merge| merge.device == **name && merge.from.len() > 1);
            Some(match merge {
                None => format!("\n    {} has its channel at {place}", cut(name)),
                Some(Merge { from, .. }) => {
                    format!("\n    {} stands for {} merged transistors, the first with its channel at {place}", cut(name), from.len())
                }
            })
        });
        let shown: String = places.take(LISTED).collect();
        let more = devices.len().saturating_sub(LISTED);
        let more = if more > 0 { format!("\n    and {more} more layout devices. Use --json to list them") } else { String::new() };
        format!("{}{shown}{more}", cut(&mismatch.to_string()))
    }

    fn text(&self) -> Result<String> {
        let Self { args, layout, report, .. } = self;
        let provenance = layout.provenance();
        let findings = layout.findings();
        let mut lines = vec![
            format!("LVS of cell {:?} in library {:?} at revision {}", args.cell, args.library, provenance.revision.0),
            format!("Against subcircuit {:?} of {}, whose title is {}", report.tops.schematic, args.netlist.display(), quoted(&self.netlist.title)),
        ];
        if let Verdict::Incomplete { findings: count, .. } = &report.verdict {
            lines.push(format!("Incomplete: {count} finding(s) in the layout, so this is neither a match nor a proven difference"));
            section(&mut lines, "Not understood in the layout", findings, |finding| Ok(self.finding_text(finding)))?;
            lines.push(NOT_PROVEN.to_owned());
        }
        lines.push(verdict_text(self.found()));
        let (mismatches, omitted) = self.mismatches();
        section(&mut lines, "Differences", mismatches, |mismatch| Ok(self.mismatch_text(mismatch)))?;
        if omitted > 0 {
            lines.push(format!("{omitted} more differences were found and are not listed anywhere"));
        }

        lines.push("The verdict depends on this".to_owned());
        let mut item = |text: String| lines.push(format!("  {text}"));
        item("The first line of the netlist is its title. A device on that line is not read".to_owned());
        let counts = listing(self.device_counts().into_iter().map(|(name, count)| format!("{count} of {}", quoted(name))));
        item(format!("Layout transistors, one for each finger: {}", or_none(counts)));
        let substrate = &layout.scope().substrate;
        item(format!(
            "The substrate is one net, {}, from {} connected tap(s), and the bulk of {} transistor(s)",
            quoted(&substrate.net),
            substrate.taps,
            substrate.devices
        ));
        let [here, there] = self.port_counts();
        item(match layout.scope().ports {
            PortSource::ViewPorts => format!("Ports: the {here} of the layout view, and {there} in the netlist"),
            PortSource::Labels => format!("Ports: the layout view has none, so its {here} labelled net(s) are taken. The netlist has {there}"),
        });
        linked_names_text(&layout.scope().linked_names, |layer| self.layer(layer)).for_each(&mut item);
        if here == 0 && there == 0 {
            item("Neither side has ports, so only the connections decide which net is which".to_owned());
        }
        item(match report.options.reduction.parallel_transistors {
            ParallelTransistors::Keep => "Merged: nothing. --merge combines parallel transistors".to_owned(),
            by => {
                let by = if by == ParallelTransistors::AddWidths { "widths" } else { "multipliers" };
                let (layout, netlist) = (report.layout_merges.len(), report.schematic_merges.len());
                format!("Merged: parallel transistors by their {by}, into {layout} in the layout and {netlist} in the netlist")
            }
        });
        for GroundPort { side, subcircuit, port, instances } in report.ground_ports.iter().take(LISTED) {
            let (port, subcircuit) = (quoted(port), quoted(subcircuit));
            let side = if *side == Side::Layout { "layout" } else { "netlist" };
            item(format!(
                "Port {port} of {subcircuit} in the {side} is on the net that its {instances} instance(s) give it, which is not the ground. \
                 ngspice would connect it to the ground"
            ));
        }
        if report.ground_ports.len() > LISTED {
            item(format!("{} more ports are named gnd and on another net. Use --json to list them", report.ground_ports.len() - LISTED));
        }
        let several = report.fingers.iter().map(|fingers| format!("{} with {}", quoted(&fingers.device), fingers.count));
        if !report.fingers.is_empty() {
            let how = match report.options.reduction.parallel_transistors {
                ParallelTransistors::AddWidths => "by that width and not by the number of fingers",
                ParallelTransistors::Keep | ParallelTransistors::AddMultipliers => "finger by finger",
            };
            item(format!("Netlist transistors whose w is that of several fingers, compared {how}: {}", listing(several)));
        }
        if report.model_lines > 0 {
            item(format!(
                "{} M line(s) name a transistor that the PDK declares as a subcircuit, and were read as that transistor. ngspice needs an X line",
                report.model_lines
            ));
        }
        let rules = &report.options.parameters;
        item(ignored_text(rules));
        let tolerances = rules.iter().filter_map(|rule| match rule.check {
            Check::Within { ppm } => Some(format!("{} {} within {ppm} ppm", rule.element, rule.parameter)),
            Check::Ignored => None,
        });
        item(format!("Tolerances: {}", or_none(listing(tolerances.collect::<Vec<_>>().into_iter()))));
        let defaults = |list: &[(String, String)]| or_none(listing(list.iter().map(|(name, value)| cut(&format!("{name}={value}")))));
        item(format!(
            "Default parameters: {} in the layout, {} in the netlist",
            defaults(&report.layout_defaults),
            defaults(&report.schematic_defaults)
        ));
        for text in report.text_parameters.iter().take(LISTED) {
            item(format!("{} {} is compared as text on {} device(s)", text.element, cut(&text.parameter), text.devices));
        }
        if report.text_parameters.len() > LISTED {
            item(format!("{} more parameters are compared as text. Use --json to list them", report.text_parameters.len() - LISTED));
        }

        lines.push("The verdict does not cover this".to_owned());
        let scope = layout.scope();
        let mut item = |text: String| lines.push(format!("  {text}"));
        let unrecognised = scope.unrecognised.iter().map(|device| format!("{} ({:?})", quoted(&device.device), device.kind));
        item(format!("Declared devices that cannot be recognised: {}", or_none(listing(unrecognised))));
        let not_given =
            scope.not_given.iter().map(|(device, names)| format!("{} of {}", listing(names.iter().map(|name| quoted(name))), quoted(device)));
        item(format!("Parameters that are not extracted: {}", or_none(listing(not_given))));
        let shared =
            scope.shared_models.iter().map(|(model, devices)| format!("{} for {}", quoted(model), listing(devices.iter().map(|name| quoted(name)))));
        item(format!("Models that cannot tell devices apart: {}", or_none(listing(shared))));
        item(format!("Layers with shapes that took no part: {}", or_none(listing(scope.unread_layers.iter().map(|&layer| self.layer(layer))))));
        item(format!("Pieces of diffusion that nothing connects to: {}", scope.idle_diffusion));
        item(format!("Junctions that a tap beside them shorts: {}", scope.shorted_junctions));
        item(format!("Wells with no transistor and no connected tap: {}", scope.idle_wells));
        item(format!("Labels on layers that do not conduct: {}", scope.labels_not_read));
        if !self.without_conductor.is_empty() {
            item(no_conductor_text(self.without_conductor.iter().map(|&layer| self.layer(layer))));
        }
        item(format!("Labels inside placed cells, which name nothing here: {}", labels_in_placed_cells(layout.connectivity())));

        lines.push(SCOPE.to_owned());
        lines.push(format!("Technology {} {} (SHA-256 {})", provenance.pdk.name, provenance.pdk.version, provenance.pdk.sha256));
        if let Some(provenance) = &report.provenance {
            lines.push(format!("Tool {} {}", provenance.tool, provenance.tool_version));
        }
        Ok(lines.join("\n"))
    }

    fn place_json(&self, Place { layer, area: Rect { min, max } }: &Place) -> Value {
        json!({ "layer": layer.0, "layer_name": self.layers.get(layer), "bounds_nm": [[min.x, min.y], [max.x, max.y]] })
    }

    fn device_json(&self, name: &str) -> Value {
        let device = self.layout.device(name);
        let channel = device.map(|device| self.place_json(&Place { layer: device.active, area: device.channel }));
        json!({ "name": name, "device": device.map(|device| &device.device), "channel": channel })
    }

    /// The lists stop once they hold `limit` bytes together, and `left_out` counts the rest.
    fn json(&self, limit: usize) -> Result<String> {
        let Self { args, layout, report, .. } = self;
        let mut lists = Lists { room: limit, left_out: BTreeMap::new() };
        let (mismatches, omitted) = self.mismatches();
        let (pairs, nets) = match self.found() {
            Verdict::Matched(mapping) => (&mapping.devices[..], &mapping.nets[..]),
            _ => (&[][..], &[][..]),
        };
        let merges = |lists: &mut Lists, kind, merges: &[Merge]| {
            lists.array(kind, merges, |_, merge| Ok(json!({ "device": merge.device, "from": merge.from }).to_string()))
        };
        let mut arrays = vec![
            (
                "findings",
                lists.array("findings", layout.findings(), |_, finding| {
                    let places: Vec<_> = finding.places.iter().map(|place| self.place_json(place)).collect();
                    Ok(json!({ "message": finding.problem.to_string(), "places": places }).to_string())
                })?,
            ),
            (
                "mismatches",
                lists.array("mismatches", mismatches, |lists, mismatch| {
                    let devices = lists.array("mismatch_devices", layout_devices(mismatch), |_, name| Ok(self.device_json(name).to_string()))?;
                    Ok(object(&json!({ "message": mismatch.to_string() }), &[("layout_devices", devices)]))
                })?,
            ),
            (
                "matched_devices",
                lists.array("matched_devices", pairs, |_, pair| {
                    let mut entry = self.device_json(&pair.layout);
                    entry["netlist_name"] = json!(pair.schematic);
                    Ok(entry.to_string())
                })?,
            ),
            (
                "matched_nets",
                lists.array("matched_nets", nets, |_, pair| Ok(json!({ "layout": pair.layout, "netlist": pair.schematic }).to_string()))?,
            ),
            ("layout_merges", merges(&mut lists, "layout_merges", &report.layout_merges)?),
            ("netlist_merges", merges(&mut lists, "netlist_merges", &report.schematic_merges)?),
            (
                "netlist_fingers",
                lists.array("netlist_fingers", &report.fingers, |_, fingers| {
                    Ok(json!({ "netlist_name": fingers.device, "fingers": fingers.count }).to_string())
                })?,
            ),
        ];
        let (scope, provenance) = (layout.scope(), layout.provenance());
        arrays.extend(linked_names_json(&mut lists, &scope.linked_names, &self.layers)?);
        let [layout_ports, netlist_ports] = self.port_counts();
        let undecided = if let Verdict::Undecided { reason } = self.found() { Some(reason) } else { None };
        let mut members = json!({
            "library": args.library,
            "cell": args.cell,
            "status": status(&report.verdict),
            // The same as the status, unless that is incomplete.
            "status_of_understood_part": status(self.found()),
            "undecided_reason": undecided,
            "netlist": { "file": args.netlist.to_str(), "title": self.netlist.title, "top": report.tops.schematic },
            "counts": {
                "findings": layout.findings().len(),
                "mismatches": mismatches.len(),
                "mismatches_not_listed": omitted,
                "layout_devices": layout.devices().len(),
                "layout_ports": layout_ports,
                "netlist_ports": netlist_ports,
            },
            "layout_devices_by_name": self.device_counts(),
            "substrate": {
                "net": scope.substrate.net,
                "tap_nets": scope.substrate.tap_nets,
                "taps": scope.substrate.taps,
                "devices": scope.substrate.devices,
            },
            "ports_from": match scope.ports {
                PortSource::ViewPorts => "layout_view",
                PortSource::Labels => "labels",
            },
            "merge": merge_name(report.options.reduction.parallel_transistors),
            "parameter_rules": rules_json(&report.options.parameters),
            "default_parameters": { "layout": report.layout_defaults, "netlist": report.schematic_defaults },
            "ports_named_gnd_on_other_nets": report.ground_ports.iter().map(|GroundPort { side, subcircuit, port, instances }| {
                let side = if *side == Side::Layout { "layout" } else { "netlist" };
                json!({ "side": side, "subcircuit": subcircuit, "port": port, "instances": instances })
            }).collect::<Vec<_>>(),
            "m_lines_for_subcircuits": report.model_lines,
            "parameters_compared_as_text": report.text_parameters.iter().map(|text| {
                json!({ "element": text.element.to_string(), "parameter": text.parameter, "devices": text.devices })
            }).collect::<Vec<_>>(),
            "not_covered": {
                "unrecognised_devices": scope.unrecognised.iter().map(|device| {
                    json!({ "device": device.device, "kind": format!("{:?}", device.kind) })
                }).collect::<Vec<_>>(),
                "parameters_not_extracted": scope.not_given.iter().map(|(device, names)| {
                    json!({ "device": device, "parameters": names })
                }).collect::<Vec<_>>(),
                "shared_models": scope.shared_models.iter().map(|(model, devices)| {
                    json!({ "model": model, "devices": devices })
                }).collect::<Vec<_>>(),
                "unread_layers": scope.unread_layers.iter().map(|layer| {
                    json!({ "layer": layer.0, "layer_name": self.layers.get(layer) })
                }).collect::<Vec<_>>(),
                "idle_diffusion": scope.idle_diffusion,
                "shorted_junctions": scope.shorted_junctions,
                "idle_wells": scope.idle_wells,
                "labels_on_other_layers": scope.labels_not_read,
                "labels_in_placed_cells": labels_in_placed_cells(layout.connectivity()),
            },
            "left_out": lists.left_out,
            "scope": SCOPE,
            "revision": provenance.revision.0,
            "technology": provenance.pdk,
            "tool": report.provenance.as_ref().map(|provenance| json!({ "name": provenance.tool, "version": provenance.tool_version })),
        });
        if !self.without_conductor.is_empty() {
            members["layers_without_conductor"] = layers_json(&self.layers, self.without_conductor.iter());
        }
        Ok(object(&members, &arrays))
    }
}

/// The layout devices that a difference is about, each once.
fn layout_devices(mismatch: &Mismatch) -> Vec<&str> {
    let mut names: Vec<&str> = match mismatch {
        Mismatch::Devices { side: Side::Layout, names, .. } => names.iter().map(String::as_str).collect(),
        Mismatch::Connection { terminals, .. } => terminals.iter().map(|(layout, _)| layout.device.as_str()).collect(),
        Mismatch::Model { devices, .. } | Mismatch::Parameter { devices, .. } => devices.iter().map(|pair| pair.layout.as_str()).collect(),
        Mismatch::Devices { .. } | Mismatch::Ports { .. } | Mismatch::MisplacedPorts { .. } => Vec::new(),
    };
    let mut seen = BTreeSet::new();
    names.retain(|name| seen.insert(*name));
    names
}

pub(crate) fn status(verdict: &Verdict) -> &'static str {
    match verdict {
        Verdict::Matched(_) => "matched",
        Verdict::Mismatched { .. } => "mismatched",
        Verdict::Undecided { .. } => "undecided",
        Verdict::Incomplete { .. } => "incomplete",
    }
}

pub(crate) fn verdict_text(verdict: &Verdict) -> String {
    match verdict {
        Verdict::Matched(mapping) => format!("Matched: {} device(s) and {} net(s) correspond", mapping.devices.len(), mapping.nets.len()),
        Verdict::Mismatched { mismatches, omitted } => format!("Mismatched: {} difference(s)", mismatches.len() + omitted),
        Verdict::Undecided { reason } => format!("Undecided, which is not a match: {reason}"),
        Verdict::Incomplete { findings, .. } => format!("Incomplete: {findings} finding(s) in the layout"),
    }
}

/// What parallel transistors are merged by, as `--merge` calls it.
pub(crate) fn merge_name(by: ParallelTransistors) -> &'static str {
    match by {
        ParallelTransistors::Keep => "nothing",
        ParallelTransistors::AddMultipliers => "multipliers",
        ParallelTransistors::AddWidths => "widths",
    }
}

/// The layers whose labels name nets of another layer, one on a line, and how many are left out.
pub(crate) fn linked_names_text(linked: &[LinkedNames], name: impl Fn(LayerId) -> String) -> impl Iterator<Item = String> {
    let line = move |LinkedNames { layer, conductor, names }: &LinkedNames| {
        format!("Net names from labels on {} for {}: {}", name(*layer), name(*conductor), listing(names.iter().map(|name| quoted(name))))
    };
    let more = linked.len().checked_sub(LISTED).filter(|&more| more > 0);
    linked.iter().take(LISTED).map(line).chain(more.map(|more| format!("{more} more layers give net names. Use --json to list them")))
}

/// The same with all layers, as a member of a JSON report. There is none if no layer names nets of another one.
pub(crate) fn linked_names_json(
    lists: &mut Lists,
    linked: &[LinkedNames],
    layers: &BTreeMap<LayerId, &str>,
) -> Result<Option<(&'static str, String)>> {
    const KIND: &str = "names_from_other_layers";
    let layers = linked.iter().map(|LinkedNames { layer, conductor, names }| {
        let name = |layer| layers.get(layer);
        let members = json!({ "layer": layer.0, "layer_name": name(layer), "conductor": conductor.0, "conductor_name": name(conductor) });
        Ok(object(&members, &[("names", lists.array(KIND, names, |_, name| Ok(json!(name).to_string()))?)]))
    });
    let layers = layers.collect::<Result<Vec<_>>>()?;
    Ok((!layers.is_empty()).then(|| (KIND, format!("[{}]", layers.join(",")))))
}

fn or_none(text: String) -> String {
    if text.is_empty() { "none".to_owned() } else { text }
}

/// The text without what follows its first [`LINE_LENGTH`] characters.
pub(crate) fn cut(text: &str) -> String {
    match text.char_indices().nth(LINE_LENGTH) {
        Some((end, _)) => format!("{}...", &text[..end]),
        None => text.to_owned(),
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use siliconcraft_database::{Database, Geometry, ViewKind};
    use siliconcraft_geometry::Point;

    use super::*;

    #[test]
    fn a_netlist_file_is_read_up_to_its_limit() -> Result<()> {
        let path = std::env::temp_dir().join(format!("siliconcraft-cli-netlist-{}", std::process::id()));
        let write = |bytes: &[u8]| std::fs::write(&path, bytes).map_err(|error| Refusal::io("test", error.to_string()));
        write(b"12345678")?;
        assert_eq!(read_netlist(&path, 8)?, "12345678");
        let refusal = read_netlist(&path, 7).map_err(|refusal| refusal.to_string());
        assert!(refusal.is_err_and(|text| text.contains("has more than 7 bytes")));
        write(b"title \xff")?;
        assert!(read_netlist(&path, 8).is_err_and(|refusal| refusal.to_string().contains("is not UTF-8")));
        std::fs::remove_file(&path).map_err(|error| Refusal::io("test", error.to_string()))?;
        assert!(matches!(read_netlist(&path, 8), Err(Refusal::Io { .. })));
        Ok(())
    }

    /// The package of docs/pdk-package-format.md in a new temporary folder with this name.
    pub(crate) fn documented_package(name: &str) -> Result<PathBuf> {
        let package = std::env::temp_dir().join(format!("siliconcraft-cli-{name}-{}", std::process::id()));
        let failed = |error: std::io::Error| Refusal::io("test", error.to_string());
        std::fs::create_dir_all(package.join("models")).map_err(failed)?;
        for (fence, comment) in [("```toml\n", "# "), ("```spice\n", "* ")] {
            for block in include_str!("../../../docs/pdk-package-format.md").split(fence).skip(1) {
                let text = block.split("```").next().unwrap_or_default();
                let name = text.lines().next().and_then(|line| line.strip_prefix(comment)).unwrap_or("unnamed");
                std::fs::write(package.join(name), text).map_err(failed)?;
            }
        }
        Ok(package)
    }

    /// No small layout is known that the search gives up on, so the verdict is exchanged for that one.
    #[test]
    fn an_undecided_comparison_is_no_match_and_says_why() -> Result<()> {
        let package = documented_package("lvs-package")?;
        let technology = siliconcraft_pdk::load(&package);
        std::fs::remove_dir_all(&package).map_err(|error| Refusal::io("test", error.to_string()))?;
        let technology = technology?;
        let mut database = Database::new()?;
        let library = database.create_library("analog")?;
        let cell = database.create_cell(library, "FET")?;
        let view = database.add_view(cell, ViewKind::Layout)?;
        for (layer, corners) in [(1, [0, 0, 300, 240]), (2, [100, -20, 200, 260]), (3, [-30, -30, 330, 270])] {
            let [x0, y0, x1, y1] = corners;
            let area = Rect { min: Point { x: x0, y: y0 }, max: Point { x: x1, y: y1 } };
            database.insert_shape(view, LayerId(layer), Geometry::Rect(area))?;
        }
        let layout = siliconcraft_lvs::extract_netlist(&database, view, &technology)?;
        let netlist = layout.partial_netlist();
        let mut report = siliconcraft_lvs::compare_layout(&layout, LvsSource { netlist, top: "FET" }, &CompareOptions::default())?;
        assert_eq!(status(&report.verdict), "incomplete");

        let path = PathBuf::from("fet.cir");
        let args = LvsArgs {
            dir: "project".into(),
            cell: "FET".into(),
            library: "analog".into(),
            pdk: package,
            netlist: path,
            top: "FET".into(),
            merge: ParallelTransistors::Keep,
            ignore: vec![],
            json: false,
        };
        let undecided = Verdict::Undecided { reason: "the search reached its limit".into() };
        for (verdict, whole) in [(undecided.clone(), "undecided"), (Verdict::Incomplete { findings: 1, found: Box::new(undecided) }, "incomplete")] {
            report.verdict = verdict;
            assert!(!report.matched());
            let printer = Printer { args: &args, netlist, layout: &layout, report: &report, layers: BTreeMap::new(), without_conductor: Vec::new() };
            let text = printer.text()?;
            assert!(text.contains("\nUndecided, which is not a match: the search reached its limit\n"), "{text}");
            assert_eq!(text.contains(NOT_PROVEN), whole == "incomplete");
            assert!(text.contains("  Neither side has ports, so only the connections decide which net is which"), "{text}");
            let json: Value = serde_json::from_str(&printer.json(JSON_LISTS)?).map_err(|error| Refusal::invalid("test", error.to_string()))?;
            assert_eq!((&json["status"], &json["status_of_understood_part"]), (&json!(whole), &json!("undecided")));
            assert_eq!(json["undecided_reason"], json!("the search reached its limit"));
            // Without room for a single entry, the lists are empty and counted.
            let json: Value = serde_json::from_str(&printer.json(0)?).map_err(|error| Refusal::invalid("test", error.to_string()))?;
            assert_eq!((&json["findings"], &json["left_out"]), (&json!([]), &json!({ "findings": 1 })));
        }

        // A comparison lists a limited number of differences, and then says how many there are.
        report.verdict = Verdict::Mismatched { mismatches: vec![Mismatch::MisplacedPorts { ports: vec![] }], omitted: 3 };
        let printer = Printer { args: &args, netlist, layout: &layout, report: &report, layers: BTreeMap::new(), without_conductor: Vec::new() };
        let text = printer.text()?;
        assert!(text.contains("\nMismatched: 4 difference(s)\n"), "{text}");
        assert!(text.contains("\n3 more differences were found and are not listed anywhere\n"), "{text}");
        let json: Value = serde_json::from_str(&printer.json(JSON_LISTS)?).map_err(|error| Refusal::invalid("test", error.to_string()))?;
        assert_eq!((&json["counts"]["mismatches"], &json["counts"]["mismatches_not_listed"]), (&json!(1), &json!(3)));
        Ok(())
    }

    #[test]
    fn long_lines_are_cut_at_a_character() {
        assert_eq!(cut("short"), "short");
        let long = "\u{e9}".repeat(LINE_LENGTH + 1);
        assert_eq!(cut(&long), format!("{}...", "\u{e9}".repeat(LINE_LENGTH)));
    }
}
