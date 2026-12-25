//! What `simulate` prints. Names come from the design, the testbench and ngspice, so they are quoted and cut in text
//! and complete in JSON.

use std::collections::BTreeMap;

use serde_json::{Value, json};
use siliconcraft_adapters::FileRecord;
use siliconcraft_engine::{
    CompareOptions, Database, ErcStatus, NOT_IN_WIRE_CAPACITANCE, Quantity, Result, Signal, SimulatedWires, Simulation, Values, WIRE_CAPACITANCE,
    alike_text, junctions_text, not_compared_text,
};

use super::measurement::{AskedMeasurement, Measured, exact};
use super::{Derived, Outcome, SimulateRequest};
use crate::lvs::{merge_name, rules_json};
use crate::nets::{JSON_LISTS, LISTED, Lists, listing, object, plain, quoted, section};
use crate::pex::rounded;
use crate::schematic::report::{erc_json, erc_lines};

/// The version of ngspice that the project has been tried with.
const TRIED: &str = "42";

/// What the simulated wires are, in every report.
const IDEAL_WIRES: &str = "Without the capacitance of wires";
const WIRES: &str = "With wire capacitance to the substrate, no coupling and no wire resistance";

/// The value of a signal in a result without a sweep.
fn only_value(signal: &Signal) -> Option<f64> {
    if let Values::Real(values) = &signal.values { values.first().copied() } else { None }
}

/// The report, and whether the check of the electrical rules passed, every signal was derived and every measurement taken.
pub(super) fn simulation(database: &Database, request: &SimulateRequest, outcome: &Outcome) -> Result<(String, bool)> {
    let done = outcome.derived.iter().all(|(_, answer)| answer.is_ok()) && outcome.measured.iter().all(|(_, value)| value.is_ok());
    let passed = done && outcome.result.erc.found.status() == ErcStatus::PassedCheckedRules;
    let render = if request.json { in_json } else { in_text };
    Ok((render(database, request, outcome)?, passed))
}

/// The derived signal with a name. It is behind those of ngspice, of which none has the name.
fn derived_signal<'a>(outcome: &Outcome<'a>, name: &str) -> Option<&'a Signal> {
    outcome.result.waveforms.signals[outcome.written..].iter().find(|signal| signal.name == name)
}

/// What the values of a derived signal are.
fn kind(signal: &Signal) -> String {
    let unit = match (&signal.quantity, signal.quantity.unit()) {
        (_, Some(unit)) => format!("in {unit}"),
        (Quantity::Ratio, _) => "a number without a unit".to_owned(),
        _ => "in a unit that the expression does not say".to_owned(),
    };
    if matches!(signal.values, Values::Complex(_)) { format!("complex, {unit}") } else { unit }
}

/// What the wires of the layout added, or that there is nothing of them. It stands behind the measurements, which depend on it.
fn wires_text(wires: Option<&SimulatedWires>, options: Option<&CompareOptions>) -> Vec<String> {
    let Some(wires) = wires else { return vec![IDEAL_WIRES.to_owned()] };
    let SimulatedWires { source, capacitors, total_femtofarads, substrate, ideal_nets, ideal_cells, alike, without_junctions, unread_layers } = wires;
    let names = |names: &[String]| listing(names.iter().map(|name| quoted(name)));
    let to = match substrate {
        Some(net) => format!("each to {}, on which the substrate is", quoted(net)),
        None => "each to node 0, because no net of the schematic is that of the substrate".to_owned(),
    };
    let mut lines =
        vec![format!("{WIRES}: {capacitors} capacitor(s) with {} fF together, {to}", rounded(total_femtofarads)), format!("  {WIRE_CAPACITANCE}")];
    lines.push(format!("  Values of the package from: {source}"));
    if !ideal_nets.is_empty() {
        let why = "because the substrate is on them or they have only diffusion and gate over active";
        lines.push(format!("  Nets without a capacitor, {why}: {}", names(ideal_nets)));
    }
    if !ideal_cells.is_empty() {
        lines.push(format!("  The testbench places other drawn cells, which were simulated without their wires: {}", names(ideal_cells)));
    }
    if !unread_layers.is_empty() {
        lines.push(format!("  Layers with shapes that took no part: {}", listing(unread_layers.iter().map(|name| plain(name)))));
    }
    lines.extend(alike.iter().take(LISTED).map(|group| format!("  {}", alike_text(group))));
    if alike.len() > LISTED {
        lines.push(format!("  {} more groups of nets are not told apart. Use --json to list them", alike.len() - LISTED));
    }
    lines.extend(options.and_then(not_compared_text).map(|text| format!("  {text}")));
    let (without, all) = *without_junctions;
    lines.push(match without {
        0 => format!("  All of the {all} transistors give ad, as, pd and ps"),
        _ => format!("  {}", junctions_text(without, all)),
    });
    lines.push(format!("  {NOT_IN_WIRE_CAPACITANCE}"));
    lines
}

/// The same as a member of the JSON report.
fn wires_json(lists: &mut Lists, wires: &SimulatedWires, options: Option<&CompareOptions>) -> Result<String> {
    let SimulatedWires { source, capacitors, total_femtofarads, substrate, ideal_nets, ideal_cells, alike, without_junctions, unread_layers } = wires;
    let name = |_: &mut Lists, name: &String| Ok(json!(name).to_string());
    let arrays = [
        ("ideal_nets", lists.array("ideal_nets", ideal_nets, name)?),
        ("ideal_cells", lists.array("ideal_cells", ideal_cells, name)?),
        ("nets_not_told_apart", lists.array("nets_not_told_apart", alike, |_, group| Ok(json!(group).to_string()))?),
    ];
    let members = json!({
        "meaning": WIRE_CAPACITANCE,
        "not_counted": NOT_IN_WIRE_CAPACITANCE,
        "values_from": source,
        "capacitors": capacitors,
        "total_femtofarads": total_femtofarads,
        "other_end": substrate.as_deref().unwrap_or("0"),
        "transistors": { "count": without_junctions.1, "without_all_of_ad_as_pd_ps": without_junctions.0 },
        "merge": options.map(|options| merge_name(options.reduction.parallel_transistors)),
        "parameter_rules": options.map(|options| rules_json(&options.parameters)),
        "not_compared": options.and_then(not_compared_text),
        "unread_layers": unread_layers,
    });
    Ok(object(&members, &arrays))
}

fn in_text(database: &Database, request: &SimulateRequest, outcome: &Outcome) -> Result<String> {
    let Outcome { result, written, derived, measured, kept, options } = outcome;
    let Simulation { waveforms, run, corner, analysis, testbench, erc, parasitics, provenance } = result;
    let (cell, library) = (quoted(&request.cell), quoted(&request.library));
    let signals = &waveforms.signals[..*written];
    let same_wires = if parasitics.is_some() { ". The wires have the same values at every corner" } else { "" };
    let mut lines = vec![
        format!("Simulated cell {cell} of library {library} at revision {} with ngspice {}", provenance.revision.0, provenance.tool_version),
        format!("Testbench {}: {}", request.testbench.display(), quoted(&waveforms.title)),
        format!("Corner {}: section {} of {}{same_wires}", quoted(&corner.name), quoted(&corner.section), quoted(&corner.model_library)),
        format!("Analysis {}", printable(&analysis.to_string())),
    ];
    match &waveforms.sweep {
        Some(sweep) => {
            let end = |value: Option<&f64>| value.map(|value| exact(*value, sweep.quantity.unit().as_deref())).unwrap_or_default();
            let (points, first, last) = (sweep.values.len(), end(sweep.values.first()), end(sweep.values.last()));
            lines.push(format!("{points} point(s) of {} from {first} to {last}", quoted(&sweep.name)));
            lines.push(format!("{} signal(s): {}", signals.len(), listing(signals.iter().map(|signal| quoted(&signal.name)))));
        }
        None => section(&mut lines, "Operating point", signals, |signal| {
            let value = only_value(signal).map(|value| exact(value, signal.quantity.unit().as_deref())).unwrap_or_default();
            Ok(format!("{} = {value}", quoted(&signal.name)))
        })?,
    }
    if !derived.is_empty() {
        lines.push("Derived signals".to_owned());
        lines.extend(derived.iter().map(|(derivation, answer)| {
            let asked = printable(&derivation.to_string());
            match (answer, derived_signal(outcome, derivation.name())) {
                (Err(reason), _) => format!("  {asked}: not derived, {}", printable(reason)),
                (_, Some(signal)) => match only_value(signal).filter(|_| waveforms.sweep.is_none()) {
                    Some(value) => format!("  {asked} = {}", exact(value, signal.quantity.unit().as_deref())),
                    None => format!("  {asked}, {}", kind(signal)),
                },
                _ => format!("  {asked}"),
            }
        }));
    }
    if !measured.is_empty() {
        // All of them: whoever asks for a value gets it.
        lines.push("Measured".to_owned());
        lines.extend(measured.iter().map(|(asked, value)| match value {
            Ok((value, unit)) => format!("  {} = {}", printable(&asked.text), exact(*value, unit.as_deref())),
            Err(reason) => format!("  {}: not measured, {}", printable(&asked.text), printable(reason)),
        }));
    }
    lines.extend(wires_text(parasitics.as_ref(), *options));
    section(&mut lines, "Warnings of ngspice", &run.warnings, |warning| Ok(quoted(warning)))?;
    if provenance.tool_version != TRIED {
        lines.push(format!("SiliconCraft has been tried with ngspice {TRIED} only, so look twice at what this version gives"));
    }
    lines.extend(erc_lines(database, erc)?);
    if let Some(file) = &request.waveforms {
        lines.push(format!("Wrote the waveforms to {}", file.display()));
    }
    if let Some(folder) = kept {
        lines.push(format!("The files of the run are in {}", folder.display()));
    }
    lines.push(format!("Technology {} {} (SHA-256 {})", provenance.pdk.name, provenance.pdk.version, provenance.pdk.sha256));
    lines.push(format!("Tool ngspice {}, {} (SHA-256 {})", provenance.tool_version, run.tool.executable.display(), run.tool.sha256));
    lines.push(format!("Testbench SHA-256 {}", testbench.sha256));
    if let Some(circuit) = run.inputs.first() {
        lines.push(format!("Circuit file SHA-256 {}", circuit.sha256));
    }
    if let Some(library) = run.inputs.last() {
        lines.push(format!("Model library SHA-256 {}", library.sha256));
    }
    Ok(lines.join("\n"))
}

/// Text that is not a name, without control characters and not longer than a few lines.
fn printable(text: &str) -> String {
    const LENGTH: usize = 1000;
    let mut shown: String = text.chars().take(LENGTH).map(|c| if c.is_control() { ' ' } else { c }).collect();
    if shown.len() < text.len() {
        shown.push_str("...");
    }
    shown
}

fn in_json(database: &Database, request: &SimulateRequest, outcome: &Outcome) -> Result<String> {
    let Outcome { result, written, derived, measured, kept, options } = outcome;
    let Simulation { waveforms, run, corner, analysis, testbench, erc, parasitics, provenance } = result;
    let mut lists = Lists { room: JSON_LISTS, left_out: BTreeMap::new() };
    let file = |file: &FileRecord| json!({ "path": file.path, "sha256": file.sha256 });
    let measurement = |_: &mut Lists, (asked, value): &(&AskedMeasurement, Measured)| {
        Ok(match value {
            Ok((value, unit)) => json!({ "measure": asked.text, "value": value, "unit": unit }),
            Err(reason) => json!({ "measure": asked.text, "value": null, "reason": reason }),
        }
        .to_string())
    };
    // The one value of a signal belongs to an operating point. A sweep has too many for this report.
    let has_values = waveforms.sweep.is_none();
    let signal = |_: &mut Lists, signal: &Signal| {
        let mut entry = json!({ "name": signal.name, "unit": signal.quantity.unit() });
        if has_values {
            entry["value"] = json!(only_value(signal));
        }
        Ok(entry.to_string())
    };
    let derivation = |_: &mut Lists, (derivation, answer): &Derived| {
        let mut entry = json!({ "name": derivation.name(), "expression": derivation.expression().text(), "unit": null });
        if let Err(reason) = answer {
            entry["reason"] = json!(reason);
        } else if let Some(signal) = derived_signal(outcome, derivation.name()) {
            // Without a unit it is a number, or the expression does not say.
            entry["unit"] = json!(signal.quantity.unit());
            entry["unit_is_known"] = json!(signal.quantity.unit().is_some() || signal.quantity == Quantity::Ratio);
            entry["complex"] = json!(matches!(signal.values, Values::Complex(_)));
            if has_values {
                entry["value"] = json!(only_value(signal));
            }
        }
        Ok(entry.to_string())
    };
    let wires = parasitics.as_ref().map(|wires| wires_json(&mut lists, wires, *options)).transpose()?;
    let arrays = [
        ("parasitics", wires.unwrap_or_else(|| "null".to_owned())),
        ("derived", lists.array("derived", derived, derivation)?),
        ("measurements", lists.array("measurements", measured, measurement)?),
        ("signals", lists.array("signals", &waveforms.signals[..*written], signal)?),
        ("warnings", lists.array("warnings", &run.warnings, |_, warning| Ok(json!(warning).to_string()))?),
        ("erc", erc_json(database, &mut lists, erc)?),
    ];
    let sweep = waveforms.sweep.as_ref().map(|sweep| {
        let ends = (sweep.values.first(), sweep.values.last());
        json!({ "name": sweep.name, "unit": sweep.quantity.unit(), "points": sweep.values.len(), "first": ends.0, "last": ends.1 })
    });
    let members: Value = json!({
        "library": request.library,
        "cell": request.cell,
        "revision": provenance.revision.0,
        "technology": provenance.pdk,
        "tool": {
            "name": provenance.tool,
            "version": provenance.tool_version,
            "executable": run.tool.executable,
            "sha256": run.tool.sha256,
            "arguments": run.arguments,
        },
        "corner": { "name": corner.name, "model_library": corner.model_library, "section": corner.section },
        "testbench": { "path": testbench.path, "sha256": testbench.sha256, "title": waveforms.title },
        "analysis": analysis.to_string(),
        "wires": if parasitics.is_some() { WIRES } else { IDEAL_WIRES },
        "sweep": sweep,
        "inputs": run.inputs.iter().map(file).collect::<Vec<_>>(),
        "outputs": run.outputs.iter().map(file).collect::<Vec<_>>(),
        // A name can hold what is not text. The others in the report have been checked for that.
        "waveforms": request.waveforms.as_ref().map(|file| file.display().to_string()),
        "run_folder": kept,
        "left_out": lists.left_out,
    });
    Ok(object(&members, &arrays))
}
