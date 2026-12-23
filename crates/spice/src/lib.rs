//! Circuit simulation: analysis setup and a native solver for linear circuits
//!
//! - Design: DESIGN_SPEC.md §4.3 and §10
//! - Milestone: M3-M5
//! - Reuse: Nothing ported. The solver is written from textbooks, never from a simulator's source (AGENTS.md). ngspice is the reference engine, and is run as a separate program.
//!
//! **Status: partly implemented.** Working, with tests: operating point, AC and
//! transient analysis of circuits of resistors, capacitors, inductors and independent sources
//! ([`simulate`], or [`build_mna`] with [`operating_point`], [`ac`] and [`transient()`]), sparse linear
//! systems ([`factor`]) and [`diagnose_convergence`]. DC sweeps and noise return
//! [`Refusal::NotImplemented`].
//!
//! The results are tested against closed forms, an independent dense solver and Kirchhoff's laws, and
//! were compared with ngspice 42 (DESIGN_SPEC.md §10.2), see below.
//!
//! # What is simulated
//!
//! Exactly the elements of the netlist and the job's sources, at their nominal values. Semiconductor
//! devices are refused by name: a transistor model that is not validated gives currents that look right
//! and are not. Removing the devices from an extracted netlist gives a result for the wires alone. All
//! elements are linear, so there is no Newton iteration, and no conductance to ground (`gmin`) is ever
//! added. Element values are read as SPICE reads them, so `1M` in a netlist is a thousandth.
//!
//! # Names and signs
//!
//! - Net `0` is ground and has no signal. The others are `v(net)`, and the currents of voltage sources
//!   and inductors are `i(element)`, all in lower case. Below the top they have the names that
//!   [`flatten`](siliconcraft_netlist::flatten) gives: `v(x1.n)`, `i(l.x1.l1)`.
//! - A current is positive when it flows into the plus (first) terminal, through the element and out of
//!   the minus terminal, as in SPICE. So a 1 V source that feeds 1 kohm has a current of -1 mA. A
//!   current source moves its value from plus through itself to minus: 1 mA from `0` to `out` makes
//!   `v(out)` positive.
//! - For the current of another element, put a voltage source of 0 V in series.
//!
//! # What a result fulfils
//!
//! - At every sample, the element currents at each net add up to 0 within 1e-12 of the sum of their
//!   magnitudes, and the voltage of each source and inductor holds as closely. On top of that, rounding
//!   is allowed at every net: up to 1e-28 of the largest sum of products such as `|va|/R` at any net. So
//!   the current of a source or an inductor is not resolved below that: with 1 V on both ends of a
//!   resistor of 1e-15 ohm, not below 1e-13 A. This is tested in about 32 digits, on the currents of the
//!   single elements, before the values are rounded to `f64`.
//! - An operating point, an AC result or the start of a transient is refused if a change of each element
//!   current by 2^-51 of itself could move a signal by more than 1e-6 of it plus 1e-12 of the largest
//!   voltage or current in the circuit, counted before anything cancels. Inputs are rounded by about
//!   that much, so rounding would decide such an answer. The same goes if what is left out of balance at
//!   the nets could move a signal by more than 1e-6 of it plus 1e-9 of that largest. The movement is an
//!   estimate that can be a few times too low.
//! - A transient follows the true waveform within its [`Accuracy`]; see [`transient()`].
//!
//! Equal inputs give equal bytes on one platform and toolchain. The functions `sin`, `cos` and `powf`
//! come from the platform and can differ in the last digits elsewhere.
//!
//! # Compared with ngspice
//!
//! `tests/against_ngspice/main.rs` runs 72 circuits in both programs and says how to run it. It needs an
//! installed ngspice, so CI does not run it. 32 circuits are made by hand and 40 are random, of up to 13 nets,
//! with every element and every kind of source. All voltages and all currents of voltage sources and
//! inductors were compared, with these largest differences:
//!
//! | Analysis | Difference | Allowed |
//! | --- | --- | --- |
//! | Operating point, and AC up to 1 THz | 1.6e-12 of the value | 1e-11, and 1e-12 of the largest value in the circuit |
//! | Transient, default [`Accuracy`] | 6.3e-4 of the signal's peak | 1e-3 and 1 uV or 1 pA, as documented |
//! | The same, signals that can jump | 1.3e-3 | 2e-3 |
//! | Transient, relative accuracy 1e-5 | 7.6e-6 | 2e-5, half of it for ngspice |
//! | The same, signals that can jump | 1.1e-4 | 2e-4 |
//!
//! ngspice took at least 20,000 steps, with a relative tolerance of 1e-7 but for one circuit that it only
//! solves with its default tolerances. Its own results moved by at most 2.2e-5 with twice the step or with
//! another integration rule. Signals that can jump moved by 1.5e-4 with twice the step and by 7.7e-5 with the other
//! rule, so up to 7.7e-5 of their differences comes from ngspice. In one circuit three signals differed by more than
//! 1e-11 in the AC analysis, at most frequencies from 5 MHz up and by up to 1.6e-9. A solution in 60 digits shows that
//! ngspice is the one that is off there. In the circuits made by hand, each of 274 planted faults, such as an element, a
//! source or its times wrong by 1%, was noticed.
//!
//! Not compared: larger circuits, runs of hundreds of clock cycles, other versions of ngspice, and anything
//! that this crate refuses.
//!
//! # Where ngspice differs
//!
//! The same input can have another meaning in ngspice 42:
//!
//! - A pulse edge of 0 takes one output step there, and is refused here. A pulse width of 0 is the stop time
//!   there, and here a pulse of its two edges. A pulse longer than its period is cut off by the next one
//!   there, and refused here.
//! - A piecewise linear source whose first point is after 0 holds that value from 0 there. Here it needs a point
//!   at 0.
//! - A DC value beside a waveform sets the operating point there, but not the start of a transient. Here
//!   both use the waveform at time 0.
//! - With `uic`, elements without an initial value start at 0 there. Here they start at their DC value.
//! - A decade grid that does not end on a whole step gets fewer and longer steps there: one point for each decade
//!   from 1 kHz to 90 kHz gives the two ends only. A decade grid shorter than one step does not end there until the
//!   memory is full. An octave grid that does not end on a whole step leaves out the stop frequency there. Here the
//!   last step is shorter.
//! - A circuit without a single answer, such as a net between two capacitors, gives numbers and warnings
//!   there. Here it is refused.
//! - Where a sine source starts late across a capacitor, the default trapezoidal rule of ngspice gives a
//!   current that is off by a fifth of its peak or more, up and down at every step. Its Gear rule does not, and agrees with this crate.
//!
//! The sign of a current, the phase in degrees and the value of a sine before its delay are the same. ngspice
//! also adds no conductance to ground where a circuit can be solved without.
//!
//! # Limits
//!
//! Every number in a job or netlist is 0 or between 1e-30 and 1e30 in magnitude. A circuit has at most
//! 2^20 devices and sources, and its factors at most 2^23 entries. A transient has at most 2^20 steps,
//! repeats included, and 2^20 source corners. The results of a job hold at most 2^26 numbers (512 MiB).
//! Whatever can be counted is counted before the work starts.
//!
//! Each source corner takes about 45 steps, so a clock runs for some 5,000 cycles and not more.
//!
//! Time has no limit, and a run cannot be interrupted. A ladder of 10,000 stages is solved in a fraction
//! of a second, but a square mesh fills the factors: 90,000 nets took 37 s for one solution, and
//! an AC analysis needs one for each frequency.

use siliconcraft_netlist::Netlist;
pub use siliconcraft_refusal::{Refusal, Result};
use siliconcraft_waveform::WaveformSet;

mod ac;
mod circuit;
mod dc;
mod source;
mod sparse;
mod structure;
mod transient;
mod value;
mod wide;

pub use ac::ac;
pub use circuit::{Mna, build_mna};
pub use dc::operating_point;
pub use sparse::{Factors, Scalar, SparseMatrix, factor};
pub use structure::Problem;
pub use transient::transient;

use circuit::Stop;
use structure::MAX_PROBLEMS;

/// The most of each that a job may need.
#[derive(Debug, Clone, Copy)]
struct Limits {
    /// Devices and sources of the flattened circuit.
    elements: usize,
    /// Entries of the two factors of a matrix.
    factor_entries: usize,
    /// Numbers in the results of a job. A complex sample counts twice.
    values: usize,
    /// Tried steps of a transient, repeats included.
    steps: usize,
    /// Corners of the sources in a transient.
    corners: usize,
    /// How often a transient is repeated with smaller steps when its accumulated error is too large.
    repeats: usize,
}

const LIMITS: Limits = Limits { elements: 1 << 20, factor_entries: 1 << 23, values: 1 << 26, steps: 1 << 20, corners: 1 << 20, repeats: 4 };

/// What to simulate. All numbers are in SI base units.
#[derive(Debug, Clone, PartialEq)]
pub struct SimulationJob {
    pub netlist: Netlist,
    /// The subcircuit to simulate. The devices outside every subcircuit then play no part, so a load in
    /// a testbench there is not simulated. `None` simulates those devices, with the subcircuits they
    /// place.
    pub top: Option<String>,
    pub sources: Vec<Source>,
    /// Each gives one [`WaveformSet`], in this order.
    pub analyses: Vec<Analysis>,
    /// Refused when set: there is no corner data yet.
    pub corner: Option<String>,
    /// `None` or 27. Any other is refused: there is no data on temperature effects yet.
    pub temperature_c: Option<f64>,
    /// Refused when set: there is no mismatch data yet.
    pub monte_carlo_runs: Option<u32>,
}

/// An independent source. Netlists cannot hold sources yet, so a job lists them.
#[derive(Debug, Clone, PartialEq)]
pub struct Source {
    /// Starts with `V` or `I`, in agreement with `kind`. No device or other source has the same name,
    /// letter case aside.
    pub name: String,
    pub kind: SourceKind,
    /// A net of the flattened circuit, such as `out`, `X1.n` or `0`, in any letter case. A device, a
    /// port of the top or another source must use it too.
    pub plus: String,
    /// As `plus`.
    pub minus: String,
    /// In volts or amperes. The value at time 0 is also the DC value.
    pub value: SourceValue,
    /// `None` is 0 in an AC analysis.
    pub ac: Option<AcStimulus>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SourceKind {
    Voltage,
    Current,
}

/// The amplitude of a source in an AC analysis.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct AcStimulus {
    /// In volts or amperes, not negative.
    pub magnitude: f64,
    /// From -360 to 360.
    pub phase_degrees: f64,
}

/// The value of a source over time, in volts or amperes. Times are in seconds. No shape has jumps.
#[derive(Debug, Clone, PartialEq)]
pub enum SourceValue {
    Dc(f64),
    /// `initial` until `delay`, a straight line to `pulsed` over `rise`, `pulsed` for `width`, a
    /// straight line back over `fall`, and so again after each `period`. `rise` and `fall` are above 0,
    /// and `rise + width + fall` is at most `period`. `None` gives one pulse.
    Pulse {
        initial: f64,
        pulsed: f64,
        delay: f64,
        rise: f64,
        width: f64,
        fall: f64,
        period: Option<f64>,
    },
    /// Straight lines through (time, value) points. The first time is 0, times increase strictly, and the
    /// last value holds.
    PiecewiseLinear(Vec<(f64, f64)>),
    /// `offset` until `delay`, then `offset + amplitude * sin(2 pi frequency_hz (t - delay))`.
    Sine {
        offset: f64,
        amplitude: f64,
        frequency_hz: f64,
        delay: f64,
    },
}

/// An analysis and its settings.
#[derive(Debug, Clone, PartialEq)]
pub enum Analysis {
    /// See [`operating_point`].
    OperatingPoint,
    /// See [`ac()`].
    Ac(FrequencyGrid),
    /// See [`transient()`].
    Transient(TransientSetup),
    /// TODO(M3): Not implemented; refused with [`Refusal::NotImplemented`].
    DcSweep { source: String, start: f64, stop: f64, step: f64 },
    /// TODO(M5): Not implemented; refused with [`Refusal::NotImplemented`].
    Noise { output: String, input_source: String, grid: FrequencyGrid },
}

/// The frequencies of an analysis; [`FrequencyGrid::frequencies`] lists them.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum FrequencyGrid {
    Decade {
        points_per_decade: u32,
        start_hz: f64,
        stop_hz: f64,
    },
    Octave {
        points_per_octave: u32,
        start_hz: f64,
        stop_hz: f64,
    },
    Linear {
        /// Counts both ends.
        points: u32,
        start_hz: f64,
        stop_hz: f64,
    },
}

/// The settings of a transient analysis.
#[derive(Debug, Clone, PartialEq)]
pub struct TransientSetup {
    /// In seconds.
    pub stop: f64,
    /// The longest step, in seconds. `None` leaves it to the error control.
    pub max_step: Option<f64>,
    /// Held while the starting operating point is solved, then released. **Every capacitor and inductor
    /// that is not listed starts at its DC value, not at 0**: an inductor in series with a charged
    /// capacitor starts with the current that the capacitor drives through the resistance.
    pub initial: Vec<InitialCondition>,
    pub accuracy: Accuracy,
}

impl TransientSetup {
    /// A run to `stop` seconds from the operating point, with the default accuracy.
    pub fn new(stop: f64) -> Self {
        Self { stop, max_step: None, initial: Vec::new(), accuracy: Accuracy::default() }
    }
}

/// The voltage of a capacitor from its first to its second terminal, or the current through an
/// inductor from its first to its second terminal, at time 0.
#[derive(Debug, Clone, PartialEq)]
pub struct InitialCondition {
    /// The name in the flattened circuit, such as `C1` or `L.X1.L1`, in any letter case.
    pub element: String,
    /// In volts or amperes.
    pub value: f64,
}

/// How closely a transient follows the true waveform: within `relative` times the signal's largest
/// magnitude plus `voltage` or `current`. [`transient()`] says which signals this covers.
///
/// A signal smaller than `voltage` or `current` is not resolved: crosstalk of a few microvolts needs a
/// smaller `voltage` than the default.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Accuracy {
    /// From 1e-9 to 1e-2.
    pub relative: f64,
    /// In volts, above 0.
    pub voltage: f64,
    /// In amperes, above 0.
    pub current: f64,
}

impl Default for Accuracy {
    /// 1e-3, 1 uV and 1 pA.
    fn default() -> Self {
        Self { relative: 1e-3, voltage: 1e-6, current: 1e-12 }
    }
}

const SIMULATE: &str = "spice::simulate";

/// Run the analyses of a job and return one result for each, in order, or refuse the whole job.
///
/// Everything that can be checked without solving is checked for all analyses before the first one
/// runs. The refusal of an analysis starts with its position and kind, such as `analysis 2 (AC)`.
///
/// Refused besides what the analyses and [`build_mna`] refuse: an empty list of analyses, a corner,
/// Monte Carlo runs, and a temperature other than 27 degrees Celsius.
pub fn simulate(job: &SimulationJob) -> Result<Vec<WaveformSet>> {
    simulate_within(job, &LIMITS)
}

fn simulate_within(job: &SimulationJob, limits: &Limits) -> Result<Vec<WaveformSet>> {
    let SimulationJob { netlist, top, sources, analyses, corner, temperature_c, monte_carlo_runs } = job;
    if let Some(corner) = corner {
        return Err(Refusal::unsupported(SIMULATE, format!("corner {corner:?}: there is no corner data yet")));
    }
    if monte_carlo_runs.is_some() {
        return Err(Refusal::unsupported(SIMULATE, "Monte Carlo runs: there is no mismatch data yet"));
    }
    if let Some(temperature) = temperature_c.filter(|temperature| *temperature != 27.0) {
        return Err(Refusal::unsupported(SIMULATE, format!("{temperature:?} degrees Celsius: there is no data on temperature effects, only 27")));
    }
    if analyses.is_empty() {
        return Err(Refusal::invalid(SIMULATE, "the job has no analyses"));
    }
    let mna = circuit::build_within(netlist, top.as_deref(), sources, limits)?;

    let mut values = limits.values;
    for (index, analysis) in analyses.iter().enumerate() {
        check(&mna, analysis, limits, &mut values).map_err(|refusal| locate(refusal, index, analysis))?;
    }
    let mut results = Vec::new();
    for (index, analysis) in analyses.iter().enumerate() {
        results.push(run(&mna, analysis, limits, &mut values).map_err(|refusal| locate(refusal, index, analysis))?);
    }
    Ok(results)
}

/// Check what needs no solving, and take the numbers the analysis will store from `values` where they can
/// be counted. Nothing else is kept, because a job can have many analyses: the source corners of one
/// transient take up to 25 MB.
fn check(mna: &Mna, analysis: &Analysis, limits: &Limits, values: &mut usize) -> Result<()> {
    match analysis {
        Analysis::OperatingPoint => {
            dc::check(mna)?;
            let left = values.checked_sub(mna.unknowns().len());
            *values = left.ok_or_else(|| Refusal::unsupported(SIMULATE, format!("the job needs more than {} numbers", limits.values)))?;
        }
        Analysis::Ac(grid) => {
            let each = ac::values_per_frequency(mna);
            let frequencies = grid.frequencies_within(*values / each)?;
            ac::check(mna, &frequencies, *values)?;
            *values -= frequencies.len() * each;
        }
        Analysis::Transient(setup) => {
            transient::Plan::new(mna, setup, limits)?;
        }
        Analysis::DcSweep { .. } | Analysis::Noise { .. } => return Err(unimplemented(analysis)),
    }
    Ok(())
}

/// Run an analysis that passed [`check`]. `values` is the room left for a transient.
fn run(mna: &Mna, analysis: &Analysis, limits: &Limits, values: &mut usize) -> Result<WaveformSet> {
    match analysis {
        Analysis::OperatingPoint => dc::solve(mna, limits),
        Analysis::Ac(grid) => ac::solve(mna, &grid.frequencies()?, limits),
        Analysis::Transient(setup) => transient::Plan::new(mna, setup, limits)?.run(mna, limits, values),
        Analysis::DcSweep { .. } | Analysis::Noise { .. } => Err(unimplemented(analysis)),
    }
}

/// TODO(M3-M5): The analyses that nobody has implemented yet.
fn unimplemented(analysis: &Analysis) -> Refusal {
    match analysis {
        Analysis::Noise { .. } => Refusal::not_implemented("spice::Analysis::Noise", "§4.3"),
        _ => Refusal::not_implemented("spice::Analysis::DcSweep", "§4.3"),
    }
}

/// Say which analysis of a job a refusal is about.
fn locate(refusal: Refusal, index: usize, analysis: &Analysis) -> Refusal {
    let kind = match analysis {
        Analysis::OperatingPoint => "operating point",
        Analysis::Ac(_) => "AC",
        Analysis::Transient(_) => "transient",
        Analysis::DcSweep { .. } => "DC sweep",
        Analysis::Noise { .. } => "noise",
    };
    let place = |reason| format!("analysis {} ({kind}): {reason}", index + 1);
    match refusal {
        Refusal::Unsupported { reason, .. } => Refusal::unsupported(SIMULATE, place(reason)),
        Refusal::Invalid { reason, .. } => Refusal::invalid(SIMULATE, place(reason)),
        other => other,
    }
}

/// The problems that make an analysis refuse this circuit, at most 16, and fewer once the loops among
/// them name 65,536 elements. Empty means that the checks below pass.
///
/// Structural problems come first, and are all that is reported when there are any. Otherwise the
/// operating point, the start of the transient or every frequency of the AC analysis is solved, and the
/// unknowns that rounding decides are listed. The steps of a transient are not run, so it can still
/// be refused for its step or error limits.
///
/// Refused: settings that are wrong in themselves, such as a frequency grid without points or a circuit
/// without a source, analyses that pass a limit, and those that are not implemented.
pub fn diagnose_convergence(mna: &Mna, analysis: &Analysis) -> Result<Vec<Problem>> {
    const WHAT: &str = "spice::diagnose_convergence";
    let mut problems = Vec::new();
    // Whether there is room for more problems: a grid can have millions of frequencies.
    let mut collect = |stop: Stop| match stop {
        Stop::Problem(problem) => {
            problems.push(problem);
            Ok(problems.len() < MAX_PROBLEMS)
        }
        Stop::Limit(_) => Err(stop.refusal(WHAT, "")),
    };
    match analysis {
        Analysis::OperatingPoint => {
            let held = dc::unheld(mna);
            let structural = dc::structure(mna, &held);
            if !structural.is_empty() {
                return Ok(structural);
            }
            dc::check(mna)?;
            dc::start(mna, &held, &LIMITS).map(|_| true).or_else(&mut collect)?;
        }
        Analysis::Ac(grid) => {
            let frequencies = grid.frequencies_within(LIMITS.values / ac::values_per_frequency(mna))?;
            let (_, structural) = ac::structure_at(mna, &frequencies);
            if !structural.is_empty() {
                return Ok(structural);
            }
            ac::check(mna, &frequencies, LIMITS.values)?;
            for frequency in frequencies {
                if !ac::solve_at(mna, frequency, &LIMITS).map(|_| true).or_else(&mut collect)? {
                    break;
                }
            }
        }
        Analysis::Transient(setup) => {
            let structural = transient::problems(mna, setup)?;
            if !structural.is_empty() {
                return Ok(structural);
            }
            transient::Plan::new(mna, setup, &LIMITS)?;
            transient::try_start(mna, setup, &LIMITS)?.map(|_| true).or_else(&mut collect)?;
        }
        Analysis::DcSweep { .. } | Analysis::Noise { .. } => return Err(unimplemented(analysis)),
    }
    Ok(problems)
}

#[cfg(test)]
mod testing;
#[cfg(test)]
mod tests;
