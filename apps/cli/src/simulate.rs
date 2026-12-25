//! Simulating a drawn cell with ngspice.
//!
//! The arguments and measurements are read here, ngspice is found, and the folder of the run is made and cleared
//! away. The engine joins the testbench with the drawn cell and checks both.

use std::collections::BTreeMap;
use std::ffi::OsStr;
use std::path::{Path, PathBuf};
use std::time::Duration;

use siliconcraft_adapters::{RunOptions, TemporaryFolder, Tool, ToolVersion, detect};
use siliconcraft_engine::{CompareOptions, Derivation, Refusal, Result, Session, Simulation, SimulationJob, add_derived, read_derivations};
use siliconcraft_lvs::ParallelTransistors;

use crate::lvs::{parse_ignored, parse_merge};
use crate::nets::{listing, quoted};
use crate::pex::{check_new_file, compare_options};
use crate::schematic::report::bounded_refusal;
use crate::{VERSION, option_value, pdk_required};

mod measurement;
mod report;
#[cfg(test)]
mod tests;

pub use measurement::AskedMeasurement;
use measurement::Measured;

const WHAT: &str = "cli::simulate";

/// How long ngspice may take to print its version. A program that waits for something else is not ngspice.
const DETECTION: Duration = Duration::from_secs(60);
const DEFAULT_TIMEOUT: u64 = 600;
/// The most bytes of a result. That is 2^24 values, which is also the most that a file of waveforms holds.
const MOST_RESULT_BYTES: u64 = 128 << 20;

const USAGE: &str = "\
Usage
  siliconcraft-cli simulate <dir> <cell> --library <name> --pdk <dir> --testbench <file>
      [--corner <name>] [--derive \"<name> = <expression>\"]... [--measure \"<measurement>\"]...
      [--parasitics [--merge <multipliers|widths>] [--ignore <parameter>]...]
      [--waveforms <new file>] [--ngspice <program>] [--timeout <seconds>]
      [--run-folder <new folder>] [--json]
  siliconcraft-cli simulate --help

Simulates the schematic of a cell with ngspice, which you install yourself. The design does not change.

The testbench is a SPICE file with a title in its first line. It places the cell by name in an X line, with a
net for each port in the order that schematic netlist prints, and has the sources and one analysis: .op, .dc,
.ac dec or .tran. It can have .save, .ic, .param, .options and models of its own. The netlist of the cell and
the models of the corner are added, so it needs no .include and may have none: it cannot start a program or
read a file. Random values, such as agauss in a .param, differ from run to run unless .options has a seed.
--corner names a process corner of the PDK package. It can be left out if the package has one.

--measure takes a measurement from the result and can be repeated. Signals have the names of ngspice, such as
v(out), i(vdd) or v(x1.n1), and numbers are SPICE numbers, such as 0.9, 900m or 1n:
";

const USAGE_END: &str = "\
Each is printed with every digit and its unit. Between two samples a signal is a straight line. In .ac the
signals are complex numbers, so only bandwidth can be measured on them. Derive their magnitude, level or phase
to measure that.

--derive calculates a signal from others for each point of the sweep, and can be repeated. --measure can use its
name, and so can a later --derive:
  --derive \"gain = v(out)/v(in)\" --derive \"level = db20(gain)\" --measure \"bandwidth gain\"
  numbers    0.9, 900m, 1e-9, 1meg or pi. Leave units out. 1M is refused, because it is a thousandth in SPICE.
  signals    v(out), i(vdd), time, frequency. A name with + - * / ^ or a comma in it goes in single quotes, such
             as 'v(net-1)', and 'v(v-sweep)' for the voltage that .dc sweeps.
  operators  + - * / and ^ for powers, in the usual order, and parentheses. -2^2 and 2^3^2 are refused.
  functions  abs(x), re(x), im(x), phase_deg(x), unwrapped_phase_deg(x), db20(x) for voltages and currents,
             db10(x) for powers, sqrt(x), exp(x), ln(x), log10(x), min(a, b), max(a, b), deriv(x), the slope
             over the sweep, and integ(x), the area from its start.
A name has letters, digits and _. It is in lower case, as the names of ngspice are. No unit is shown where a
number in the expression could have one of its own, as in v(out)/50. A derived signal is exact at the points of
the sweep only. Between them it is a straight line, which is not the product or quotient of two lines: a smaller
step of the sweep makes that error smaller.

--parasitics adds the capacitance that the wires of the cell's layout have to the substrate, from the values
that the PDK package declares for each layer. Without it all wires are ideal. There is no coupling between wires
in it and no resistance, and the help of siliconcraft-cli says at pex what else is not. The layout has to match
the schematic, or there is no simulation. --merge and --ignore are those of lvs, for this comparison. A
schematic that gives ad, as, pd or ps needs --ignore ad and --ignore pd, because lvs does not get them from a
layout. All nets keep their names. A device in a cell inside the cell gets a longer one: @m.x1.x2.mn[id] becomes
@m.x1.m.x2.mn[id], and a .save card with the old name is refused.

--waveforms writes the result to a new file as comma-separated values, one line for each point and every number
as exact as ngspice wrote it, with the derived signals behind the others. It never replaces a file. A result can
have up to 128 MiB.

ngspice is the program given with --ngspice, or in the environment variable SILICONCRAFT_NGSPICE, or the first
one in PATH. On Windows it must be the console program, ngspice_con.exe. It is stopped after 600 seconds unless
--timeout says otherwise, and when it takes more than 4 GiB of memory.
The files of the run go to a new folder in the system's temporary folder. It is removed when the simulation
went well, and kept with its log when ngspice failed. --run-folder names a new or empty folder instead, which
is always kept.

simulate exits with 0 when the cell was simulated, the check of the electrical rules passed and every signal
could be derived and every measurement taken. It exits with 2 when one of these is not so. It prints the result
all the same and says which. It exits with 1 when there is no result.
";

/// A command of `simulate`.
#[derive(Debug, Clone, PartialEq)]
pub enum SimulateCommand {
    Help,
    Version,
    Run(Box<SimulateRequest>),
}

/// What to simulate, and what to do with the result.
#[derive(Debug, Clone, PartialEq)]
pub struct SimulateRequest {
    pub dir: PathBuf,
    pub cell: String,
    pub library: String,
    pub pdk: PathBuf,
    pub testbench: PathBuf,
    pub corner: Option<String>,
    /// Signals to calculate from the result, in this order.
    pub derivations: Vec<Derivation>,
    pub measurements: Vec<AskedMeasurement>,
    /// A new file for the waveforms.
    pub waveforms: Option<PathBuf>,
    /// The program to run, or nothing to look for it.
    pub ngspice: Option<PathBuf>,
    pub timeout: Duration,
    /// A new or empty folder for the files of the run, or nothing for a temporary one.
    pub run_folder: Option<PathBuf>,
    /// Add the wires of the layout, with these options for its comparison with the schematic.
    pub parasitics: Option<Wires>,
    pub json: bool,
}

/// How the layout is compared with the schematic before its wires are added.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Wires {
    /// Which parallel transistors to merge on both sides.
    pub merge: ParallelTransistors,
    /// Parameters of MOS transistors that are not compared.
    pub ignore: Vec<String>,
}

fn invalid(reason: impl Into<String>) -> Refusal {
    Refusal::invalid(WHAT, reason)
}

/// The reason of a refusal without its origin.
fn reason_of(refusal: Refusal) -> String {
    match refusal {
        Refusal::Unsupported { reason, .. }
        | Refusal::Invalid { reason, .. }
        | Refusal::Conflict { reason, .. }
        | Refusal::Io { reason, .. }
        | Refusal::Tool { reason, .. } => reason,
        other => other.to_string(),
    }
}

/// Add what to do about it to a refusal.
fn advised(mut refusal: Refusal, advice: &str) -> Refusal {
    if let Refusal::Unsupported { reason, .. }
    | Refusal::Invalid { reason, .. }
    | Refusal::Conflict { reason, .. }
    | Refusal::Io { reason, .. }
    | Refusal::Tool { reason, .. } = &mut refusal
    {
        reason.push('\n');
        reason.push_str(advice);
    }
    refusal
}

/// Parse the arguments after `simulate`.
pub(crate) fn parse<'a>(mut args: impl Iterator<Item = &'a OsStr>) -> Result<SimulateCommand> {
    const OPTIONS: [&str; 12] = [
        "--library",
        "--pdk",
        "--testbench",
        "--corner",
        "--derive",
        "--measure",
        "--merge",
        "--ignore",
        "--waveforms",
        "--ngspice",
        "--timeout",
        "--run-folder",
    ];
    /// Those that can be repeated.
    const LISTS: [&str; 3] = ["--derive", "--measure", "--ignore"];
    let mut options: BTreeMap<&str, Vec<&OsStr>> = BTreeMap::new();
    let mut positional: Vec<&OsStr> = Vec::new();
    let (mut json, mut parasitics, mut positional_only) = (false, false, false);
    while let Some(arg) = args.next() {
        let text = if positional_only { None } else { arg.to_str() };
        match text {
            Some("--") => positional_only = true,
            Some("--help" | "-h") => return Ok(SimulateCommand::Help),
            Some("--version") => return Ok(SimulateCommand::Version),
            Some("--json") => json = true,
            Some("--parasitics") => parasitics = true,
            Some(text) if text.starts_with("--library=") => {
                options.entry("--library").or_default().push(OsStr::new(&text["--library=".len()..]));
            }
            Some(text) if text.starts_with('-') => {
                let option = OPTIONS.into_iter().find(|option| *option == text);
                let option = option.ok_or_else(|| invalid(format!("unexpected option {} of simulate. Use --help for usage.", quoted(text))))?;
                options.entry(option).or_default().push(option_value(&mut args, option)?);
            }
            _ => positional.push(arg),
        }
    }
    if positional.first().is_some_and(|word| *word == "help") {
        return Ok(SimulateCommand::Help);
    }
    if let Some((option, _)) = options.iter().find(|(option, values)| values.len() > 1 && !LISTS.contains(option)) {
        return Err(invalid(format!("{option} is given more than once")));
    }
    let [dir, cell] = positional[..] else { return Err(invalid("simulate takes <dir> <cell>. Use --help for usage.")) };

    let one = |option: &str| options.get(option).and_then(|values| values.first().copied());
    let text_of = |value: &OsStr, what: &str| value.to_str().map(str::to_owned).ok_or_else(|| invalid(format!("{what} must be valid UTF-8")));
    let text = |option: &str| one(option).map(|value| text_of(value, option)).transpose();
    let required = |option: &str, why: &str| invalid(format!("{option} is required {why}"));
    let timeout = match text("--timeout")? {
        None => DEFAULT_TIMEOUT,
        Some(seconds) => {
            let parsed = seconds.parse().ok().filter(|seconds| *seconds > 0);
            parsed.ok_or_else(|| invalid(format!("--timeout {} must be a whole number of seconds above 0", quoted(&seconds))))?
        }
    };
    let derivations = options.get("--derive").into_iter().flatten().map(|value| text_of(value, "--derive")).collect::<Result<Vec<_>>>()?;
    let derivations =
        read_derivations(derivations.iter().map(String::as_str)).map_err(|refusal| invalid(format!("--derive {}", reason_of(refusal))))?;
    let measurements = options.get("--measure").into_iter().flatten().map(|value| AskedMeasurement::parse(&text_of(value, "--measure")?));
    if let Some(option) = ["--merge", "--ignore"].into_iter().find(|option| !parasitics && options.contains_key(option)) {
        return Err(invalid(format!("{option} says how the layout is compared with the schematic, so it needs --parasitics")));
    }
    let mut wires = Wires { merge: text("--merge")?.map(|value| parse_merge(&value)).transpose()?.unwrap_or_default(), ignore: Vec::new() };
    for value in options.get("--ignore").into_iter().flatten() {
        wires.ignore.push(parse_ignored(&text_of(value, "--ignore")?, &wires.ignore)?);
    }
    Ok(SimulateCommand::Run(Box::new(SimulateRequest {
        dir: PathBuf::from(dir),
        cell: text_of(cell, "the cell name")?,
        library: text("--library")?.ok_or_else(|| required("--library", "to select the cell's library"))?,
        pdk: one("--pdk").map(PathBuf::from).ok_or_else(|| pdk_required(WHAT, "for the devices and models of the project's PDK"))?,
        testbench: one("--testbench").map(PathBuf::from).ok_or_else(|| required("--testbench", "for the sources and the analysis"))?,
        corner: text("--corner")?,
        derivations,
        measurements: measurements.collect::<Result<_>>()?,
        waveforms: one("--waveforms").map(PathBuf::from),
        ngspice: one("--ngspice").map(PathBuf::from),
        timeout: Duration::from_secs(timeout),
        run_folder: one("--run-folder").map(PathBuf::from),
        parasitics: parasitics.then_some(wires),
        json,
    })))
}

/// Run a command. The report, and whether the check passed and every signal could be derived and every measurement taken.
pub(crate) fn run(command: &SimulateCommand) -> Result<(String, bool)> {
    match command {
        SimulateCommand::Help => Ok((format!("{USAGE}{}{USAGE_END}", measurement::FORMS).trim_end().to_owned(), true)),
        SimulateCommand::Version => Ok((VERSION.to_owned(), true)),
        SimulateCommand::Run(request) => simulate(request),
    }
}

/// Where the files of a run go.
enum Folder {
    Temporary(TemporaryFolder),
    Given(PathBuf),
}

impl Folder {
    fn new(given: Option<&Path>) -> Result<Self> {
        match given {
            Some(path) => std::path::absolute(path).map(Self::Given).map_err(|error| Refusal::io(WHAT, format!("{}: {error}", path.display()))),
            None => TemporaryFolder::new().map(Self::Temporary),
        }
    }

    fn path(&self) -> &Path {
        match self {
            Self::Temporary(folder) => folder.path(),
            Self::Given(path) => path,
        }
    }

    /// Leave a temporary folder where it is too.
    fn keep(self) -> PathBuf {
        match self {
            Self::Temporary(folder) => folder.keep(),
            Self::Given(path) => path,
        }
    }
}

/// What came out of a run, and what was made of it.
struct Outcome<'a> {
    result: &'a Simulation,
    /// How many signals ngspice wrote. The derived ones are behind them.
    written: usize,
    derived: Vec<Derived<'a>>,
    measured: Vec<(&'a AskedMeasurement, Measured)>,
    /// The folder of the run if it is still there.
    kept: Option<&'a Path>,
    /// How the layout was compared with the schematic, if its wires were added.
    options: Option<&'a CompareOptions>,
}

/// A signal that was asked for, and the reason if there is none.
type Derived<'a> = (&'a Derivation, std::result::Result<(), String>);

fn simulate(request: &SimulateRequest) -> Result<(String, bool)> {
    let session = Session::open_with_pdk(&request.dir, &request.pdk)?;
    // What is wrong with the request is said before anything runs, and before ngspice has to be installed.
    if let Some(file) = &request.waveforms {
        check_new_file(WHAT, "--waveforms", file)?;
    }
    if let Some(folder) = &request.run_folder
        && folder.read_dir().is_ok_and(|mut entries| entries.next().is_some())
    {
        return Err(invalid(format!("{} is not empty. --run-folder needs a new or empty folder.", folder.display())));
    }
    let corners = &session.technology()?.corners;
    if request.corner.is_none() && corners.len() > 1 {
        let names = listing(corners.iter().map(|corner| quoted(&corner.name)));
        return Err(invalid(format!("the PDK package has several process corners. Name one with --corner: {names}")));
    }
    let view = session.find_schematic(&request.library, &request.cell).map_err(bounded_refusal)?;
    let technology = session.technology()?;
    let wires = request.parasitics.as_ref().map(|wires| compare_options(WHAT, wires.merge, &wires.ignore, technology)).transpose()?;
    let job = SimulationJob { view, testbench: &request.testbench, corner: request.corner.as_deref(), parasitics: wires.as_ref() };
    let prepared = session.prepare_simulation(&job).map_err(bounded_refusal)?;
    prepared.check_derivations(&request.derivations).map_err(|refusal| invalid(format!("--derive {}", reason_of(refusal))))?;

    let tool = find_ngspice(request.ngspice.as_deref())?;
    let options = RunOptions { timeout: request.timeout, max_output_bytes: MOST_RESULT_BYTES, ..RunOptions::default() };
    let folder = Folder::new(request.run_folder.as_deref())?;
    let mut result = match prepared.run(&tool, folder.path(), &options) {
        Ok(result) => result,
        Err(refusal) => return Err(failed(bounded_refusal(refusal), folder, request.timeout)),
    };
    let written = result.waveforms.signals.len();
    let answers = add_derived(&mut result.waveforms, &request.derivations);
    let derived: Vec<_> = request.derivations.iter().zip(answers.into_iter().map(|answer| answer.map_err(reason_of))).collect();
    let measured = request.measurements.iter().map(|asked| (asked, asked.take(&result.waveforms, &derived))).collect();
    if let Some(file) = &request.waveforms
        && let Err(refusal) = session.export_waveforms_file(&result.waveforms, file)
    {
        let advice = format!("The simulation went well, but its waveforms are not written. Its files are kept in {}", folder.keep().display());
        return Err(advised(bounded_refusal(refusal), &advice));
    }
    let kept = request.run_folder.is_some().then(|| folder.path());
    report::simulation(session.database()?, request, &Outcome { result: &result, written, derived, measured, kept, options: wires.as_ref() })
}

/// What to say on Windows whenever ngspice is not there or is not what was given.
const ON_WINDOWS: &str = "On Windows give the console program, ngspice_con.exe: ngspice.exe opens a window. \
                          An ngspice inside WSL cannot be given here. Build siliconcraft-cli inside WSL and run it there.";

fn find_ngspice(given: Option<&Path>) -> Result<ToolVersion> {
    let given = given.map(|path| std::path::absolute(path).map_err(|error| Refusal::io(WHAT, format!("{}: {error}", path.display())))).transpose()?;
    let options = RunOptions { timeout: DETECTION, ..RunOptions::default() };
    detect(Tool::Ngspice, given.as_deref(), &options).map_err(|refusal| {
        let advice = "Install ngspice (https://ngspice.sourceforge.io), and give its program with --ngspice if it is not in PATH.";
        let advice = if cfg!(windows) { format!("{advice}\n{ON_WINDOWS}") } else { advice.to_owned() };
        advised(bounded_refusal(refusal), &advice)
    })
}

/// A run without a result. Its folder is kept if ngspice ran, because the log is in it.
fn failed(refusal: Refusal, folder: Folder, timeout: Duration) -> Refusal {
    let Refusal::Tool { reason, .. } = &refusal else {
        return refusal;
    };
    let mut advice = String::new();
    if reason.contains("timed out: it did not finish") {
        advice = format!("Raise --timeout, which is {} seconds, or simulate less: a larger step or a shorter time.\n", timeout.as_secs());
    } else if reason.contains("grew beyond") || reason.contains("wrote more than") {
        advice = "Name the signals that you need in a .save card, or simulate less: a larger step or a shorter time.\n".to_owned();
    } else if reason.contains("bytes of memory") {
        advice = format!("Simulate a smaller circuit: ngspice may take {} GiB of memory.\n", RunOptions::default().max_memory_bytes >> 30);
    }
    if matches!(folder, Folder::Temporary(_)) {
        advice.push_str("The folder of this run is kept so that you can look at it. Remove it when you are done.\n");
    }
    // A folder that was given is never removed.
    folder.keep();
    if advice.is_empty() { refusal } else { advised(refusal, advice.trim_end()) }
}
