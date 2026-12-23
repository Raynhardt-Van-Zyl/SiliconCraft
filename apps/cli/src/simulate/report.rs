//! What `simulate` prints. Names come from the design, the testbench and ngspice, so they are quoted and cut in text
//! and complete in JSON.

use std::collections::BTreeMap;
use std::path::Path;

use serde_json::{Value, json};
use siliconcraft_adapters::{Analysis, FileRecord};
use siliconcraft_engine::{Database, ErcStatus, Result, Signal, Simulation, Values};

use super::SimulateRequest;
use super::measurement::{AskedMeasurement, Measured, exact};
use crate::nets::{JSON_LISTS, Lists, listing, object, quoted, section};
use crate::schematic::report::{erc_json, erc_lines};

/// The version of ngspice that the project has been tried with.
const TRIED: &str = "42";

/// The analysis as a card.
fn card(analysis: &Analysis) -> String {
    match analysis {
        Analysis::OperatingPoint => ".op".to_owned(),
        Analysis::DcSweep { source, start, stop, step } => format!(".dc {source} {start} {stop} {step}"),
        Analysis::Ac { points_per_decade, start_hz, stop_hz } => format!(".ac dec {points_per_decade} {start_hz} {stop_hz}"),
        Analysis::Transient { step, stop, max_step: None } => format!(".tran {step} {stop}"),
        Analysis::Transient { step, stop, max_step: Some(max_step) } => format!(".tran {step} {stop} 0 {max_step}"),
    }
}

/// The value of a signal in a result without a sweep.
fn only_value(signal: &Signal) -> Option<f64> {
    if let Values::Real(values) = &signal.values { values.first().copied() } else { None }
}

/// The report, and whether the check of the electrical rules passed and every measurement was taken. `kept` is the
/// folder of the run if it is still there.
pub(super) fn simulation(
    database: &Database,
    request: &SimulateRequest,
    result: &Simulation,
    measured: &[(&AskedMeasurement, Measured)],
    kept: Option<&Path>,
) -> Result<(String, bool)> {
    let passed = result.erc.found.status() == ErcStatus::PassedCheckedRules && measured.iter().all(|(_, value)| value.is_ok());
    let render = if request.json { in_json } else { in_text };
    Ok((render(database, request, result, measured, kept)?, passed))
}

fn in_text(
    database: &Database,
    request: &SimulateRequest,
    result: &Simulation,
    measured: &[(&AskedMeasurement, Measured)],
    kept: Option<&Path>,
) -> Result<String> {
    let Simulation { waveforms, run, corner, analysis, testbench, erc, provenance } = result;
    let (cell, library) = (quoted(&request.cell), quoted(&request.library));
    let signals = &waveforms.signals;
    let mut lines = vec![
        format!("Simulated cell {cell} of library {library} at revision {} with ngspice {}", provenance.revision.0, provenance.tool_version),
        format!("Testbench {}: {}", request.testbench.display(), quoted(&waveforms.title)),
        format!("Corner {}: section {} of {}", quoted(&corner.name), quoted(&corner.section), quoted(&corner.model_library)),
        format!("Analysis {}", card(analysis)),
    ];
    match &waveforms.sweep {
        Some(sweep) => {
            let end = |value: Option<&f64>| value.map(|value| exact(*value, sweep.quantity.unit())).unwrap_or_default();
            let (points, first, last) = (sweep.values.len(), end(sweep.values.first()), end(sweep.values.last()));
            lines.push(format!("{points} point(s) of {} from {first} to {last}", quoted(&sweep.name)));
            lines.push(format!("{} signal(s): {}", signals.len(), listing(signals.iter().map(|signal| quoted(&signal.name)))));
        }
        None => section(&mut lines, "Operating point", signals, |signal| {
            let value = only_value(signal).map(|value| exact(value, signal.quantity.unit())).unwrap_or_default();
            Ok(format!("{} = {value}", quoted(&signal.name)))
        })?,
    }
    if !measured.is_empty() {
        // All of them: whoever asks for a value gets it.
        lines.push("Measured".to_owned());
        lines.extend(measured.iter().map(|(asked, value)| match value {
            Ok((value, unit)) => format!("  {} = {}", printable(&asked.text), exact(*value, *unit)),
            Err(reason) => format!("  {}: not measured, {}", printable(&asked.text), printable(reason)),
        }));
    }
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

fn in_json(
    database: &Database,
    request: &SimulateRequest,
    result: &Simulation,
    measured: &[(&AskedMeasurement, Measured)],
    kept: Option<&Path>,
) -> Result<String> {
    let Simulation { waveforms, run, corner, analysis, testbench, erc, provenance } = result;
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
    let arrays = [
        ("measurements", lists.array("measurements", measured, measurement)?),
        ("signals", lists.array("signals", &waveforms.signals, signal)?),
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
        "analysis": card(analysis),
        "sweep": sweep,
        "inputs": run.inputs.iter().map(file).collect::<Vec<_>>(),
        "outputs": run.outputs.iter().map(file).collect::<Vec<_>>(),
        "waveforms": request.waveforms,
        "run_folder": kept,
        "left_out": lists.left_out,
    });
    Ok(object(&members, &arrays))
}
