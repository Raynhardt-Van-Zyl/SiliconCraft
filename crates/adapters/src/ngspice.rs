//! Simulation with ngspice in batch mode.

use std::path::{Path, PathBuf};

use siliconcraft_netlist::{Dialect, Netlist, parse_spice_number, write};
use siliconcraft_waveform::{Quantity, Values, WaveformSet, read_ngspice_raw};

use crate::cards::{self, Role};
use crate::files::{self, FileRecord, Workdir};
use crate::log::Notice;
use crate::record::{self, Job};
use crate::{Refusal, Result, RunOptions, Tool, ToolRun, ToolVersion};

pub(crate) const WHAT: &str = "adapters::run_ngspice";
/// The first line of the file. ngspice gives some titles a meaning, so the netlist's own stays out.
const TITLE: &str = "SiliconCraft";
const CIRCUIT: &str = "circuit.cir";
const RAW: &str = "result.raw";
/// The most bytes that are read from all files of models together.
const MODELS_LIMIT: u64 = 256 << 20;

/// One analysis. Values are SPICE numbers in base units, such as `10n` or `1e-8`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Analysis {
    OperatingPoint,
    /// Step a voltage or current source of the circuit from `start` up to `stop`.
    DcSweep {
        source: String,
        start: String,
        stop: String,
        step: String,
    },
    /// Small-signal analysis over logarithmically spaced frequencies.
    Ac {
        points_per_decade: u32,
        start_hz: String,
        stop_hz: String,
    },
    /// From time 0 to `stop`. `step` is the interval for output. `max_step` limits the simulator's
    /// own time steps.
    Transient {
        step: String,
        stop: String,
        max_step: Option<String>,
    },
}

/// A file with `.model`, `.subckt` and `.param` cards.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ModelFile {
    pub path: PathBuf,
    /// The `.lib` section to use, such as `tt`. A file that has sections needs one.
    pub section: Option<String>,
}

/// What to simulate.
#[derive(Debug, Clone, Copy)]
pub struct NgspiceJob<'a> {
    /// The circuit. It may not have includes. Decide which of those files the design may read, and
    /// pass them as `models`.
    pub netlist: &'a Netlist,
    /// Cards that a [`Netlist`] has no place for: sources, `.ic`, `.options`, `.save` and so on.
    pub testbench: &'a str,
    pub models: &'a [ModelFile],
    pub analysis: &'a Analysis,
}

/// Simulate a circuit with ngspice and return the waveforms with the record of the run.
///
/// `workdir` is created, or must be empty. It keeps every file of the run: the circuit, a copy of
/// each file of models, the raw file and `tool.log`. The command is
/// `ngspice -n -b -r result.raw circuit.cir`. ngspice reads names without regard to case and gives
/// them back in lower case. The waveforms get the title of the netlist, which the circuit file does
/// not have.
///
/// # What the circuit may do
///
/// The netlist, the testbench and the files of models may come from somebody else's project. None of
/// them can make ngspice start a program, write outside `workdir` or read a file that is not in
/// `models`. Every line is checked against a list of the cards that may stand there, and ngspice
/// gets a copy of exactly the bytes that were checked. Control blocks, `*#` commands, `.include`,
/// code models, compiled Verilog-A and any card not on the list are refused with their line number.
/// So are files of models that name further files.
///
/// This is not a sandbox. ngspice itself, the start-up file of its installation, `tool` and
/// [`RunOptions::environment`] are trusted, and so is the caller's choice of `models`.
///
/// # What counts as a result
///
/// The run is refused, with the lines of the log that say why, if ngspice
/// - does not exit with code 0;
/// - reports an error, a failure to converge or a singular matrix, whatever its exit code. A line
///   that says that one method for the operating point failed is a warning, because ngspice then
///   tries the next. Warnings are in [`ToolRun::warnings`];
/// - writes no raw file, or one that is cut off or has more than one plot;
/// - writes a plot of another kind than the analysis asked for, one that does not cover the sweep
///   from start to stop, or one with a value that is not a finite number.
pub fn run_ngspice(tool: &ToolVersion, job: &NgspiceJob, workdir: &Path, options: &RunOptions) -> Result<(WaveformSet, ToolRun)> {
    tool.check(WHAT, Tool::Ngspice)?;
    record::check_options(WHAT, options)?;
    let plan = Plan::new(job.analysis)?;
    let mut models = Vec::new();
    let mut lines = String::new();
    let mut room = MODELS_LIMIT;
    for (number, model) in (1..).zip(job.models) {
        let bytes = files::read(WHAT, &model.path, room)?;
        room -= bytes.len() as u64;
        let name = format!("models-{number}.spice");
        lines.push_str(&include(model, &bytes, &name)?);
        models.push((name, FileRecord { path: files::absolute(WHAT, &model.path)?.0, sha256: files::sha256(&bytes) }, bytes));
    }
    let circuit = circuit(job, &lines, &plan.card)?;
    let title = &job.netlist.title;

    let workdir = Workdir::claim(WHAT, workdir)?;
    let mut inputs = vec![workdir.write(WHAT, CIRCUIT, circuit.as_bytes())?];
    let mut originals = Vec::new();
    for (name, original, bytes) in models {
        inputs.push(workdir.write(WHAT, &name, &bytes)?);
        originals.push(original);
    }
    let arguments = ["-n", "-b", "-r", RAW, CIRCUIT].map(str::to_owned).to_vec();
    let job = Job { what: WHAT, tool, arguments, inputs, output: RAW, classify };
    let (mut run, raw) = job.run(workdir, options)?;
    run.inputs.extend(originals);

    let bytes = files::read(WHAT, &raw, options.max_output_bytes)?;
    let refuse = |reason: String| Refusal::tool(WHAT, format!("ngspice exited normally, but {} {reason}", raw.display()));
    let mut plots = read_ngspice_raw(&bytes).map_err(|refusal| refuse(format!("cannot be used: {refusal}")))?;
    let count = plots.len();
    let Some(mut waveforms) = plots.pop().filter(|_| count == 1) else {
        return Err(refuse(format!("has {count} plots instead of one")));
    };
    plan.check(&waveforms).map_err(refuse)?;
    waveforms.title.clone_from(title);
    run.outputs.push(FileRecord { path: raw, sha256: files::sha256(&bytes) });
    Ok((waveforms, run))
}

/// Check a file of models and return the line that reads its copy.
fn include(model: &ModelFile, bytes: &[u8], name: &str) -> Result<String> {
    let place = model.path.display().to_string();
    let sections = cards::check(bytes, Role::Models, &place)?;
    match &model.section {
        None if sections.is_empty() => Ok(format!(".include {name}\n")),
        None => Err(Refusal::invalid(WHAT, format!("{place} has the sections {}; name one", sections.join(", ")))),
        Some(section) if sections.contains(&section.to_ascii_lowercase()) => Ok(format!(".lib {name} {section}\n")),
        Some(section) => Err(Refusal::invalid(WHAT, format!("{place} has no section {section:?}"))),
    }
}

/// The text of the circuit file.
fn circuit(job: &NgspiceJob, models: &str, analysis: &str) -> Result<String> {
    if let Some(path) = job.netlist.includes.first() {
        let reason = format!("the netlist includes {path:?}; pass the file in `models` instead, once you know that the design may read it");
        return Err(Refusal::unsupported(WHAT, reason));
    }
    let netlist = write(job.netlist, Dialect::Ngspice)?;
    // The first line is the title, and the last is `.end`.
    let netlist = netlist.split_once('\n').map_or("", |(_, cards)| cards);
    let netlist = netlist.strip_suffix(".end\n").unwrap_or(netlist);
    cards::check(netlist.as_bytes(), Role::Circuit, "the netlist")?;
    cards::check(job.testbench.as_bytes(), Role::Circuit, "the testbench")?;
    Ok(format!("{TITLE}\n{models}{netlist}{}\n{analysis}\n.end\n", job.testbench))
}

/// The version in the banner that `ngspice --version` prints, such as
/// `** ngspice-42 : Circuit level simulation program`.
pub(crate) fn version(text: &str) -> Option<String> {
    let mut versions = text.lines().filter_map(|line| {
        let (version, rest) = line.trim().trim_start_matches('*').trim_start().strip_prefix("ngspice-")?.split_once(' ')?;
        // Versions between two releases end with a plus sign.
        let numbers = version.strip_suffix('+').unwrap_or(version);
        (is_version(numbers) && rest.trim_start().starts_with(": Circuit level simulation program")).then(|| version.to_owned())
    });
    versions.next().filter(|_| versions.next().is_none())
}

/// Whether a text is numbers with dots between them.
pub(crate) fn is_version(text: &str) -> bool {
    text.split('.').all(|part| !part.is_empty() && part.bytes().all(|byte| byte.is_ascii_digit()))
}

/// What a line of ngspice's output says about the result.
fn classify(line: &str) -> Notice {
    let line = line.trim().to_ascii_lowercase();
    // A table of node voltages has a name from the design and a number in each row.
    if let Some((name, value)) = line.split_once([' ', '\t'])
        && !name.ends_with(':')
        && value.trim().parse::<f64>().is_ok()
    {
        return Notice::Nothing;
    }
    const PROBLEMS: [&str; 13] = [
        "aborted",
        "converge",
        "could not find",
        "fatal",
        "interrupted",
        "iteration limit",
        "no such",
        "singular",
        "timestep too small",
        "unable to find",
        "unknown device",
        "unknown model",
        "unknown subckt",
    ];
    const WARNINGS: [&str; 6] = ["gmin step", "ignored", "source step", "unknown", "unrecognized", "warning"];
    let contains = |phrases: &[&str]| phrases.iter().any(|phrase| line.contains(phrase));
    // "Gmin stepping failed" is one method out of several.
    let failed = line.contains("failed") && !line.contains("step");
    if failed || has_word(&line, "error") || contains(&PROBLEMS) {
        Notice::Problem
    } else if line.contains("failed") || contains(&WARNINGS) {
        Notice::Warning
    } else {
        Notice::Nothing
    }
}

fn has_word(line: &str, word: &str) -> bool {
    line.split(|c: char| !c.is_ascii_alphanumeric() && c != '_').any(|found| found == word)
}

/// The kind of plot that an analysis gives.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    OperatingPoint,
    Dc,
    Ac,
    Transient,
}

/// An analysis as a card, and what its plot must look like to be complete.
#[derive(Debug, Clone, PartialEq)]
struct Plan {
    card: String,
    kind: Kind,
    /// The lowest and the highest value that the sweep may start with.
    first: (f64, f64),
    /// The same for its end.
    last: (f64, f64),
}

/// How far apart two numbers may be that went through a raw file or a simulator's arithmetic,
/// relative to the size of a step.
const ROUNDING: f64 = 1e-6;
/// How far before its stop time a transient may end, relative to the stop time. SPICE does not take
/// a last step that is a tiny part of the longest step.
const TRANSIENT_END: f64 = 1e-4;

impl Plan {
    fn new(analysis: &Analysis) -> Result<Self> {
        let invalid = |reason: &str| Refusal::invalid(WHAT, format!("the analysis {analysis:?}: {reason}"));
        let number = |text: &str| -> Result<(String, f64)> {
            let exact = parse_spice_number(text)?;
            let value = exact.parse().map_err(|_| invalid("a value is out of range"))?;
            Ok((exact, value))
        };
        match analysis {
            Analysis::OperatingPoint => Ok(Self { card: ".op".to_owned(), kind: Kind::OperatingPoint, first: (0.0, 0.0), last: (0.0, 0.0) }),
            Analysis::DcSweep { source, start, stop, step } => {
                let name = source.strip_prefix(['V', 'v', 'I', 'i']);
                if !name.is_some_and(|name| !name.is_empty() && name.bytes().all(|byte| byte.is_ascii_alphanumeric() || byte == b'_')) {
                    return Err(invalid("the source is not the name of a V or I element"));
                }
                let ((start, low), (stop, high), (step, by)) = (number(start)?, number(stop)?, number(step)?);
                if low >= high || by <= 0.0 {
                    return Err(invalid("it needs a start below its stop, and a positive step"));
                }
                // The last point is on the grid of steps, not always on the stop value.
                let slack = by * (1.0 + ROUNDING);
                let first = (low - by * ROUNDING, low + by * ROUNDING);
                Ok(Self { card: format!(".dc {source} {start} {stop} {step}"), kind: Kind::Dc, first, last: (high - slack, high + slack) })
            }
            Analysis::Ac { points_per_decade, start_hz, stop_hz } => {
                let ((start, low), (stop, high)) = (number(start_hz)?, number(stop_hz)?);
                if *points_per_decade == 0 || low <= 0.0 || low >= high {
                    return Err(invalid("it needs a start above 0 and below its stop, and at least one point per decade"));
                }
                let slack = 10_f64.powf(1.0 / f64::from(*points_per_decade)) * (1.0 + ROUNDING);
                let first = (low * (1.0 - ROUNDING), low * (1.0 + ROUNDING));
                Ok(Self { card: format!(".ac dec {points_per_decade} {start} {stop}"), kind: Kind::Ac, first, last: (high / slack, high * slack) })
            }
            Analysis::Transient { step, stop, max_step } => {
                let ((step, by), (stop, high)) = (number(step)?, number(stop)?);
                let max_step = max_step.as_deref().map(number).transpose()?;
                if by <= 0.0 || by > high || max_step.as_ref().is_some_and(|(_, value)| *value <= 0.0) {
                    return Err(invalid("it needs a positive step that is not above its stop, and a positive longest step"));
                }
                let max_step = max_step.map(|(text, _)| format!(" 0 {text}")).unwrap_or_default();
                let last = (high * (1.0 - TRANSIENT_END), high * (1.0 + TRANSIENT_END));
                Ok(Self { card: format!(".tran {step} {stop}{max_step}"), kind: Kind::Transient, first: (0.0, by), last })
            }
        }
    }

    /// Check that a plot is the whole result of this analysis. The error completes "the file ...".
    fn check(&self, plot: &WaveformSet) -> std::result::Result<(), String> {
        let sweep = plot.sweep.as_ref().map(|sweep| &sweep.quantity);
        let kind = match sweep {
            None => Kind::OperatingPoint,
            Some(Quantity::Time) => Kind::Transient,
            Some(Quantity::Frequency) => Kind::Ac,
            Some(_) => Kind::Dc,
        };
        if kind != self.kind {
            return Err(format!("holds {:?}, which is not the result of {:?}", plot.analysis, self.card));
        }
        if let Some(sweep) = &plot.sweep {
            let (Some(&first), Some(&last)) = (sweep.values.first(), sweep.values.last()) else {
                return Err("holds no points".to_owned());
            };
            let within = |value: f64, (low, high): (f64, f64)| low <= value && value <= high;
            if !within(first, self.first) || !within(last, self.last) || sweep.values.iter().any(|value| !value.is_finite()) {
                return Err(format!("covers {first:e} to {last:e}, which is not all of {:?}", self.card));
            }
        }
        if plot.signals.is_empty() {
            return Err("holds no signals".to_owned());
        }
        for signal in &plot.signals {
            let finite = match &signal.values {
                Values::Real(values) if kind != Kind::Ac => values.iter().all(|value| value.is_finite()),
                Values::Complex(values) if kind == Kind::Ac => values.iter().all(|value| value.re.is_finite() && value.im.is_finite()),
                _ => return Err(format!("mixes up real and complex values in {:?}", signal.name)),
            };
            if !finite {
                return Err(format!("has a value in {:?} that is not a finite number", signal.name));
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests;
