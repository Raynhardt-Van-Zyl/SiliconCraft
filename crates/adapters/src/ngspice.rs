//! Simulation with ngspice in batch mode.

use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::fmt;
use std::path::{Path, PathBuf};

use siliconcraft_netlist::{Dialect, Netlist, Subcircuit, is_ground, parse_spice_number, write};
use siliconcraft_waveform::{Quantity, Values, WaveformSet, read_ngspice_raw};

use crate::cards::{self, Definitions, Role, Text};
use crate::files::{self, FileRecord, Workdir};
use crate::log::{Notice, quoted, shown};
use crate::record::{self, Job};
use crate::{Refusal, Result, RunOptions, Tool, ToolRun, ToolVersion};

pub(crate) const WHAT: &str = "adapters::run_ngspice";
/// The first line of the file. ngspice gives some titles a meaning, so the netlist's own stays out.
const TITLE: &str = "SiliconCraft";
const CIRCUIT: &str = "circuit.cir";
const RAW: &str = "result.raw";
/// The most bytes that are read from all files of models together.
const MODELS_LIMIT: u64 = 256 << 20;
/// The most sections of a file of models that a refusal lists.
const SECTIONS_SHOWN: usize = 20;

/// One analysis. Values are SPICE numbers in base units, such as `10n` or `1e-8`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Analysis {
    OperatingPoint,
    /// Step a voltage or current source of the circuit from `start` up to `stop`. The last point is
    /// the last whole step that is not above `stop`.
    DcSweep {
        source: String,
        start: String,
        stop: String,
        step: String,
    },
    /// Small-signal analysis over logarithmically spaced frequencies, at least one step apart.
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

/// The analysis as a card, with its numbers as they were given. They can be as long as a circuit file allows.
impl fmt::Display for Analysis {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        match self {
            Self::OperatingPoint => f.write_str(".op"),
            Self::DcSweep { source, start, stop, step } => write!(f, ".dc {source} {start} {stop} {step}"),
            Self::Ac { points_per_decade, start_hz, stop_hz } => write!(f, ".ac dec {points_per_decade} {start_hz} {stop_hz}"),
            Self::Transient { step, stop, max_step: None } => write!(f, ".tran {step} {stop}"),
            Self::Transient { step, stop, max_step: Some(max_step) } => write!(f, ".tran {step} {stop} 0 {max_step}"),
        }
    }
}

/// A file with `.model`, `.subckt` and `.param` cards.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ModelFile {
    pub path: PathBuf,
    /// The SHA-256 that the content must have, if somebody has checked the file already. Another content is
    /// refused, so that a file that has changed since then is not used.
    pub sha256: Option<String>,
    /// The `.lib` section to use, such as `tt`. A file that has sections needs one.
    pub section: Option<String>,
}

/// What to simulate.
#[derive(Debug, Clone, Copy)]
pub struct NgspiceJob<'a> {
    /// The circuit. It may not have includes. Decide which of those files the design may read, and
    /// pass them as `models`.
    pub netlist: &'a Netlist,
    /// More cards for the circuit, such as sources, `.ic`, `.options` and `.save`. A [`Netlist`] can hold most of
    /// them itself. An AC analysis has no currents for `savecurrents`, so it is refused with that option.
    pub testbench: &'a str,
    pub models: &'a [ModelFile],
    pub analysis: &'a Analysis,
}

/// A job that has passed every check, and what a run of it needs.
struct Checked {
    plan: Plan,
    circuit: String,
    /// The signals that the circuit asks for by name.
    saved: Vec<String>,
    /// Each file of models: the name of its copy, where it came from, and what is in it.
    models: Vec<(String, FileRecord, Vec<u8>)>,
}

impl Checked {
    fn new(job: &NgspiceJob) -> Result<Self> {
        let plan = Plan::new(job.analysis)?;
        let mut models = Vec::new();
        let mut lines = String::new();
        let mut room = MODELS_LIMIT;
        for (number, model) in (1..).zip(job.models) {
            let bytes = files::read(WHAT, &model.path, room)?;
            room -= bytes.len() as u64;
            let sha256 = files::sha256(&bytes);
            if model.sha256.as_ref().is_some_and(|expected| !expected.eq_ignore_ascii_case(&sha256)) {
                return Err(Refusal::conflict(WHAT, format!("{} has changed since it was checked", model.path.display())));
            }
            let name = format!("models-{number}.spice");
            lines.push_str(&include(model, &bytes, &name)?);
            models.push((name, FileRecord { path: files::absolute(WHAT, &model.path)?.0, sha256 }, bytes));
        }
        let places: Vec<String> = job.models.iter().map(|model| model.path.display().to_string()).collect();
        let texts = job.models.iter().zip(&models).zip(&places);
        let texts: Vec<Text<'_>> = texts.map(|((model, (_, _, bytes)), place)| Text { bytes, section: model.section.as_deref(), place }).collect();
        let (circuit, saved, defined) = circuit(job, &texts, &lines, &plan.card)?;
        let texts = job.models.iter().zip(&models).map(|(model, (_, _, bytes))| (model, bytes.as_slice()));
        refuse_second_meanings(&defined, job.netlist, texts)?;
        Ok(Self { plan, circuit, saved, models })
    }
}

/// Check a job as [`run_ngspice`] does before it starts the program: the analysis, the circuit and the files of
/// models. This needs no ngspice, so a mistake can be shown to somebody who has not installed it yet. A run checks
/// everything again, because the files can change in between.
pub fn check_ngspice(job: &NgspiceJob) -> Result<()> {
    Checked::new(job).map(drop)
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
/// code models, numerical models, compiled Verilog-A and any card not on the list are refused with
/// their line number. So are files of models that name further files.
///
/// A few lines can still ask for more time, memory and disk space than there is. The limits in
/// [`RunOptions`] end such a run.
///
/// A name can have one meaning. Refused are a model, a subcircuit, a parameter and an option that a file of
/// models gives a value and the circuit or another of these files does too: ngspice would use one of them
/// without saying which. So is a net that a file of models makes global and a subcircuit of the netlist has as a
/// net of its own, unless the netlist makes it global as well, and the same the other way round. And so is a parameter
/// of a subcircuit of the circuit that places others, if a file of models has one of that name outside its
/// subcircuits: ngspice 42 would use the value of the circuit in the devices of the library.
///
/// `gnd` is another name for the ground `0`, as [`is_ground`] says. ngspice 42 puts it in place of the word before it reads the
/// circuit, and does so with the port `gnd` of a subcircuit too. Such a port is on the ground whatever the instance says.
/// Refused is an instance that connects another net to one, or to a port `0`, wherever the subcircuit is defined: a
/// library cell with the ports `VDD` and `GND` cannot be placed on a supply `vss`. Refused as well are a model, a
/// subcircuit, a parameter and a function with the name `gnd`.
///
/// # What ngspice reads in another way than it is written
///
/// ngspice 42 splits the cards that name nets by rules of its own and says nothing about what it leaves out. To it
/// `.subckt s a,b` has one port, and `.subckt s a w=1 b` has no port `b`. What it was measured to take for another circuit is
/// refused, with the card, the word and how to write it:
/// - on `.subckt`, a comma without a blank beside it, a port behind the first parameter or attached to it, a port that
///   stands twice, more than one pair of brackets, and `*` or `/` as a word;
/// - on an instance, a bracket attached to its name, as in `X1(a b) s`, brackets inside brackets, one inside the list with a
///   blank, a comma or `gnd` beside it, and a `params:` that is attached to a parameter but is not the first one;
/// - on both, `params:` among the names, a name in single quotes or braces, a value such as `1 + 1` that is not in braces, and
///   any other word behind a parameter that belongs to none;
/// - an instance with another number of nets than its subcircuit has ports;
/// - an instance that connects another net to a port with the name of a net on a `.global` card;
/// - on `.global`, a comma or bracket attached to a name, on `.ic` and `.nodeset`, a voltage without a value, and a model of a
///   resistor, capacitor or inductor with a name that reads as a value, such as `1m`;
/// - a value such as `4-2` or `4/2` without braces, on `.model` and for a resistor, capacitor or inductor, and the gain `{3}-1`
///   of a controlled source;
/// - a comment that starts inside quotes, also in those that started on the line above, or with a `;` attached to a quote, and a
///   line that starts with `;`, after which ngspice loses the `+` lines;
/// - a subcircuit that is placed and defined twice in one place, also if that is in two branches of an `.if`, because ngspice uses
///   the first one whatever the condition is;
/// - a subcircuit that places itself.
///
/// Tabs, commas with a blank, one pair of brackets, continued lines, comments, `params:` in front of the parameters and `.ends`
/// with any name are read as they are written, and pass. Only on a `.lib` or `.options` card has a comment to be on a line of its
/// own, because it could name a file or an option to another reader.
///
/// A subcircuit that is defined inside another one is known only there, and there it comes before one of that name outside.
///
/// Four things are not noticed, and ngspice has no message for them. It ignores a parameter on an instance that the subcircuit
/// does not have. It uses a subcircuit that is defined only in a branch of an `.if` that does not count. Of two models with one
/// name in one file, or in the netlist and the testbench, it uses the first. And it takes two numbers behind the nets of a
/// controlled source, as in `3 -1` or `3- 1`, for the coefficients of a polynomial.
///
/// This is not a sandbox. ngspice itself, the start-up file of its installation, `tool` and
/// [`RunOptions::environment`] are trusted, and so is the caller's choice of `models`.
/// If that start-up file sets `no_auto_gnd`, ngspice takes `gnd` for an ordinary net, and nothing here finds that out.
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
///   from its first to its last point, or one with a value that is not a finite number;
/// - has no value for a signal that a `.save` card names. ngspice leaves it out without a word, or
///   writes zeros for a device that does not exist.
///
/// # Random values
///
/// A circuit with random values, such as `agauss` in a `.param`, gives another result in every run
/// unless `.options seed=<number>` is set. One with a `trnoise` source does so even then, as tried
/// with ngspice 42. The record of the run does not say so.
pub fn run_ngspice(tool: &ToolVersion, job: &NgspiceJob, workdir: &Path, options: &RunOptions) -> Result<(WaveformSet, ToolRun)> {
    tool.check(WHAT, Tool::Ngspice)?;
    record::check_options(WHAT, options)?;
    let Checked { plan, circuit, saved, models } = Checked::new(job)?;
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
    let refuse = |reason: String| run.refuse(WHAT, &format!("exited normally, but {} {reason}", raw.display()));
    let mut plots = read_ngspice_raw(&bytes).map_err(|refusal| refuse(format!("cannot be used: {refusal}")))?;
    let count = plots.len();
    let Some(mut waveforms) = plots.pop().filter(|_| count == 1) else {
        return Err(refuse(format!("has {count} plots instead of one")));
    };
    plan.check(&waveforms).map_err(refuse)?;
    if let Some(name) = missing_signal(&saved, &waveforms) {
        return Err(refuse(format!("lacks {}, which a .save card asks for", quoted(name))));
    }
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
        None => {
            let mut names = sections.iter().take(SECTIONS_SHOWN).map(|name| shown(name)).collect::<Vec<_>>().join(", ");
            if sections.len() > SECTIONS_SHOWN {
                names.push_str(&format!(" and {} more", sections.len() - SECTIONS_SHOWN));
            }
            Err(Refusal::invalid(WHAT, format!("{place} has the sections {names}; name one")))
        }
        Some(section) if sections.contains(&section.to_ascii_lowercase()) => Ok(format!(".lib {name} {section}\n")),
        Some(section) => Err(Refusal::invalid(WHAT, format!("{place} has no section {section:?}"))),
    }
}

/// Refuse a name that means one thing in a file of models and another in the circuit or in a second file.
fn refuse_second_meanings<'a>(own: &Definitions, netlist: &Netlist, models: impl Iterator<Item = (&'a ModelFile, &'a [u8])>) -> Result<()> {
    // The ground is one net everywhere, whether or not somebody says so.
    let own_globals = own.globals.iter().filter(|net| !is_ground(net)).cloned().collect();
    let mut known: BTreeMap<(cards::Kind, String), &Path> = BTreeMap::new();
    for (model, bytes) in models {
        let place = model.path.display();
        let found = cards::definitions(bytes, model.section.as_deref(), &own_globals)?;
        if let Some(net) = found.nets.difference(&found.globals).next() {
            let net = quoted(net);
            let reason = format!("the circuit makes {net} one net in every subcircuit, but {place} has a subcircuit with that name in it; rename it");
            return Err(Refusal::invalid(WHAT, reason));
        }
        for name in found.names {
            if name.0 == cards::Kind::Parameter && own.passed_on.contains(&name.1) {
                let name = quoted(&name.1);
                let reason = format!(
                    "{place} defines the parameter {name}, and a subcircuit of the circuit that places others has a parameter of that name, \
                     which ngspice would use in the devices of {place} too; rename it"
                );
                return Err(Refusal::invalid(WHAT, reason));
            }
            let other =
                if own.names.contains(&name) { Some("the circuit".to_owned()) } else { known.get(&name).map(|path| path.display().to_string()) };
            if let Some(other) = other {
                let (kind, name) = (name.0.name(), quoted(&name.1));
                let reason = format!("{other} and {place} both define {kind} {name}, and ngspice would use one of them without saying which");
                return Err(Refusal::invalid(WHAT, reason));
            }
            known.insert(name, &model.path);
        }
        for global in found.globals.difference(&own.globals).filter(|net| !is_ground(net)) {
            if let Some(circuit) = netlist.subcircuits.iter().find(|circuit| nets(circuit).any(|net| net.eq_ignore_ascii_case(global))) {
                let (net, circuit) = (quoted(global), quoted(&circuit.name));
                let reason = format!("{place} makes {net} one net in every subcircuit, but {circuit} has a net of its own with that name; rename it");
                return Err(Refusal::invalid(WHAT, reason));
            }
        }
    }
    Ok(())
}

/// Every net that a subcircuit names, some of them more than once.
fn nets(circuit: &Subcircuit) -> impl Iterator<Item = &String> {
    let devices = circuit.devices.iter().flat_map(|device| &device.terminals);
    circuit.ports.iter().chain(devices).chain(circuit.instances.iter().flat_map(|instance| &instance.connections))
}

/// The text of the circuit file, the signals that it asks for by name, and what the circuit defines itself. `includes` are the
/// lines that read the files of models, and `models` is what is in them.
fn circuit(job: &NgspiceJob, models: &[Text<'_>], includes: &str, analysis: &str) -> Result<(String, Vec<String>, Definitions)> {
    if let Some(path) = job.netlist.includes.first() {
        let reason = format!("the netlist includes {}; pass the file in `models` instead, once you know that the design may read it", quoted(path));
        return Err(Refusal::unsupported(WHAT, reason));
    }
    let netlist = write(job.netlist, Dialect::Ngspice)?;
    // The first line is the title, and the last is `.end`.
    let netlist = netlist.split_once('\n').map_or("", |(_, cards)| cards);
    let netlist = netlist.strip_suffix(".end\n").unwrap_or(netlist);
    let mut saved = cards::check_written(netlist, "the netlist")?;
    saved.extend(cards::check(job.testbench.as_bytes(), Role::Circuit, "the testbench")?);
    let own = [(netlist.as_bytes(), "the netlist"), (job.testbench.as_bytes(), "the testbench")];
    let own = own.map(|(bytes, place)| Text { bytes, section: None, place });
    cards::refuse_misconnected(&[&own[..], models].concat())?;
    let no_nets = BTreeSet::new();
    let mut defined = cards::definitions(netlist.as_bytes(), None, &no_nets)?;
    let testbench = cards::definitions(job.testbench.as_bytes(), None, &no_nets)?;
    defined.names.extend(testbench.names);
    defined.globals.extend(testbench.globals);
    defined.passed_on.extend(testbench.passed_on);
    Ok((format!("{TITLE}\n{includes}{netlist}{}\n{analysis}\n.end\n", job.testbench), saved, defined))
}

/// The first of the saved signals that a plot does not have. A name without a function, such as
/// `out`, is found as `v(out)`.
fn missing_signal<'a>(saved: &'a [String], plot: &WaveformSet) -> Option<&'a str> {
    // These stand for more than one signal, or the sweep.
    const NOT_SIGNALS: [&str; 4] = ["all", "allv", "time", "frequency"];
    // The ground has no signal, since it is 0 V.
    let is_known = |name: &str| {
        let net = name.strip_prefix("v(").and_then(|name| name.strip_suffix(')')).unwrap_or(name);
        is_ground(net) || NOT_SIGNALS.contains(&name)
    };
    let mut names = HashSet::new();
    for signal in &plot.signals {
        let name = signal.name.to_ascii_lowercase();
        // The current of a source is not found by the name of the source: that may be a node as well.
        let inner = name.strip_prefix("v(").or_else(|| name.strip_prefix("i(").filter(|name| name.starts_with('@')));
        names.extend(inner.and_then(|name| name.strip_suffix(')')).map(str::to_owned));
        names.insert(name);
    }
    saved.iter().map(String::as_str).find(|name| !is_known(name) && !names.contains(*name))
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
    const PROBLEMS: [&str; 14] = [
        "aborted",
        "converge",
        // Find a model, or set the temperature: it goes on with another one.
        "could not",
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
        // A device or parameter to save that does not exist. Its values are written as zeros.
        "unrecognized variable",
    ];
    const WARNINGS: [&str; 4] = ["ignored", "unknown", "unrecognized", "warning"];
    let contains = |phrases: &[&str]| phrases.iter().any(|phrase| line.contains(phrase));
    // "Gmin stepping failed" is one method out of several. "Failed at time step 5" is the end.
    let one_method = contains(&["gmin step", "source step", "stepping"]);
    let failed = line.contains("failed") && !one_method;
    if failed || has_word(&line, "error") || contains(&PROBLEMS) {
        Notice::Problem
    } else if one_method || contains(&WARNINGS) {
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
    /// The same for its end, for each of the ways it can end.
    last: Vec<(f64, f64)>,
}

/// How far apart two numbers may be that went through a raw file or a simulator's arithmetic,
/// relative to the size of a step.
const ROUNDING: f64 = 1e-6;
/// How far the number of steps in a sweep may be off, relative to its size, because it is calculated
/// from rounded numbers.
const COUNTING: f64 = 1e-12;
/// How far before its stop time a transient may end, relative to the stop time. SPICE does not take
/// a last step that is a tiny part of the longest step.
const TRANSIENT_END: f64 = 1e-4;

impl Plan {
    fn new(analysis: &Analysis) -> Result<Self> {
        let invalid = |reason: &str| Refusal::invalid(WHAT, format!("the analysis {}: {reason}", quoted(&analysis.to_string())));
        let number = |text: &str| -> Result<(String, f64)> {
            let exact = parse_spice_number(text)?;
            let value = exact.parse().map_err(|_| invalid("a value is out of range"))?;
            Ok((exact, value))
        };
        match analysis {
            Analysis::OperatingPoint => Ok(Self { card: ".op".to_owned(), kind: Kind::OperatingPoint, first: (0.0, 0.0), last: Vec::new() }),
            Analysis::DcSweep { source, start, stop, step } => {
                let name = source.strip_prefix(['V', 'v', 'I', 'i']);
                if !name.is_some_and(|name| !name.is_empty() && name.bytes().all(|byte| byte.is_ascii_alphanumeric() || byte == b'_')) {
                    return Err(invalid("the source is not the name of a V or I element"));
                }
                let ((start, low), (_, high), (step, by)) = (number(start)?, number(stop)?, number(step)?);
                if low >= high || by <= 0.0 {
                    return Err(invalid("it needs a start below its stop, and a positive step"));
                }
                // The last point is on the grid of steps, not always on the stop value. Half a step
                // tells it from the one before, however rounding adds up on the way.
                let end = low + by * ((high - low) / by * (1.0 + COUNTING)).floor();
                let first = (low - by * ROUNDING, low + by * ROUNDING);
                let last = vec![(end - by / 2.0, end + by / 2.0)];
                // For the same reason the card ends between two points. With an end at the last one,
                // ngspice leaves it out when its sum of steps comes out a little above it.
                Ok(Self { card: format!(".dc {source} {start} {} {step}", end + by / 2.0), kind: Kind::Dc, first, last })
            }
            Analysis::Ac { points_per_decade, start_hz, stop_hz } => {
                let ((start, low), (stop, high)) = (number(start_hz)?, number(stop_hz)?);
                if *points_per_decade == 0 || low <= 0.0 || low >= high {
                    return Err(invalid("it needs a start above 0 and below its stop, and at least one point per decade"));
                }
                // The last point is on the grid of steps, or at the stop frequency if the simulator
                // spreads the points to reach it. It can be a little above it, but not half a step.
                let density = f64::from(*points_per_decade);
                let steps = (high / low).log10() * density;
                if steps < 1.0 {
                    // ngspice would divide by the number of steps, 0, and never come to an end.
                    return Err(invalid("its stop is less than one step above its start"));
                }
                let end = low * 10_f64.powf((steps * (1.0 + COUNTING)).floor() / density);
                let first = (low * (1.0 - ROUNDING), low * (1.0 + ROUNDING));
                let last = vec![(end * (1.0 - ROUNDING), end * (1.0 + ROUNDING)), (high * (1.0 - ROUNDING), high * 10_f64.powf(0.5 / density))];
                Ok(Self { card: format!(".ac dec {points_per_decade} {start} {stop}"), kind: Kind::Ac, first, last })
            }
            Analysis::Transient { step, stop, max_step } => {
                let ((step, by), (stop, high)) = (number(step)?, number(stop)?);
                let max_step = max_step.as_deref().map(number).transpose()?;
                if by <= 0.0 || by > high || max_step.as_ref().is_some_and(|(_, value)| *value <= 0.0) {
                    return Err(invalid("it needs a positive step that is not above its stop, and a positive longest step"));
                }
                let max_step = max_step.map(|(text, _)| format!(" 0 {text}")).unwrap_or_default();
                let last = vec![(high * (1.0 - TRANSIENT_END), high * (1.0 + TRANSIENT_END))];
                Ok(Self { card: format!(".tran {step} {stop}{max_step}"), kind: Kind::Transient, first: (0.0, by * ROUNDING), last })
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
            let ends = self.last.iter().any(|&range| within(last, range));
            if !within(first, self.first) || !ends || sweep.values.iter().any(|value| !value.is_finite()) {
                return Err(format!("covers {first:e} to {last:e}, which is not all of {:?}", self.card));
            }
            if !sweep.values.is_sorted() {
                return Err(format!("has a sweep that goes back, which {:?} does not", self.card));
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
