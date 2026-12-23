//! Transient analysis with TR-BDF2: a trapezoidal stage and a second-order backward difference in
//! every step (Bank and others, 1985). It is second order and L-stable, and both stages have the same
//! matrix.
//!
//! For `C x' = f(x, t) = b(t) - G x`, a step `h` from `x0` solves, with `M = G + C/(d h)`:
//!
//! - `M x_g = C x0/(d h) + f(x0, t0) + b(t0 + g h)`
//! - `M x1 = C (W x_g - (W - 1) x0)/(d h) + b(t0 + h)`
//!
//! The equations are kept as element currents, with the known part as an offset of each voltage.
//! `f(x0, t0)` stays on every row, also on rows without storage: a part of `x0` that no storage
//! element sees, such as a wrong source current, then has no effect on `x1`.

use std::collections::HashMap;

use siliconcraft_waveform::{Quantity, Sweep, Values, WaveformSet};

use crate::circuit::{Kind, Mna, Stop, Storage};
use crate::dc::{refuse_first, start, structure, unheld};
use crate::source::Timeline;
use crate::sparse::{Failure, Lu, System, Term, refine};
use crate::structure::{Groups, Problem};
use crate::value::{about, check_positive, check_range};
use crate::wide::{Arithmetic, Wide};
use crate::{Accuracy, InitialCondition, LIMITS, Limits, Refusal, Result, SourceValue, TransientSetup};

const WHAT: &str = "spice::transient";
const AT_START: &str = "at the start: ";

/// The end of the trapezoidal stage, as a fraction of the step: `2 - sqrt(2)`, with which both stages
/// share one matrix.
const G: f64 = 0.585_786_437_626_904_9;
/// `G / 2`.
const D: f64 = G / 2.0;
/// `1 / (G (2 - G))`.
const W: f64 = 1.207_106_781_186_547_5;
/// The leading local error is this times `h^3 x'''`, doubled for the estimate below:
/// `(-3 G^2 + 4 G - 2) / (12 (2 - G))`.
const K: f64 = -0.040_440_114_519_880_86;
/// On a scan of `x' = lambda x` over the closed left half plane, the true local error is at most
/// 1.5832 times the estimate.
const SAFETY: f64 = 1.6;
/// `1 / (4 G (1 - G))`: from the distance of the stage from the chord to the largest distance of the
/// parabola through the three points.
const LINE: f64 = 1.030_330_085_889_910_5;

/// The first step tried after a corner is 2^-10 of the interval to the next one, or less.
const FIRST_HALVINGS: u32 = 10;
/// The first step taken is at most this part of the stop time. The error estimate of a signal says
/// nothing about an oscillation much faster than the step when the signal starts through its middle: a
/// load ramp that ends starts one in the current of an inductor that way. Steps that double from far
/// below its period meet it while they are still short enough to see it.
const FIRST: f64 = 1.0 / (1u64 << 36) as f64;
/// The first step taken stays this many halvings away from equations that `f64` cannot solve.
const SPARE: u32 = 10;
/// The smallest step is 2^-48 of the stop time.
const SMALLEST: f64 = 1.0 / (1u64 << 48) as f64;
/// Steps in one period of a sine source, at least.
const PER_PERIOD: f64 = 64.0;

/// The voltages and currents over time, from 0 to `setup.stop`.
///
/// # The start
///
/// The run starts at the operating point with the sources at time 0. Elements in `setup.initial` are
/// held at their value while that is solved, and then released. **Every other capacitor and inductor
/// takes its DC value, not 0.**
///
/// # Steps
///
/// The method is TR-BDF2 at every step, second order and L-stable. The corners of the sources are
/// samples, and no step crosses one. Between two corners the step halves and doubles so that, for the
/// signals listed below, the estimated error stays within `accuracy.relative` times the signal's
/// largest magnitude plus `accuracy.voltage` or `accuracy.current`. That holds for the straight line
/// between two samples, at every time: half of it is for the error of the samples and half for the
/// distance between the curve and the line. The error of the samples is the one accumulated from the
/// start, not that of one step: a run whose accumulated error is too large is repeated with smaller
/// steps, at most 4 times. All of this is an estimate, not a proof.
///
/// The first step after a corner is at most 2^-36 of the stop time, and a step is at most twice the one
/// before it, so that an oscillation that starts at a corner is seen before the steps pass over it. One
/// faster than about 2^36 radians in the stop time can be missed: then run a shorter time. The first
/// step is longer in a circuit where `f64` cannot solve such a step: with time constants far above the
/// stop time, or where only inductors lead from some capacitors to ground.
///
/// So each corner takes about 45 steps, and a run with more than about 20,000 corners, such as a clock of
/// 5,000 cycles, passes the limit on steps. While a sine source is there, also during its delay, a step is
/// at most a 64th of its period.
///
/// The tolerance covers the signals that cannot jump: inductor currents, and the voltages of nets that a
/// path of resistors, capacitors and voltage sources joins to ground. When such paths join some nets to
/// each other but only inductors and current sources lead from them to ground, it covers the voltages
/// between these nets, from the first of them to each other one. Their voltages to ground, and the currents
/// of voltage sources, can jump at a corner. They fulfil Kirchhoff's laws at every sample like all others,
/// but do not control the steps, and the estimated error in the result does not count them.
///
/// # Samples
///
/// Time 0, every accepted step, every corner and the stop time. Nothing is interpolated. Where a
/// value jumps, the sample at the corner is the value just before it, and the next sample, a first step
/// later, has the value after it.
///
/// # Refusals
///
/// The structural errors of the starting operating point; initial conditions for unknown or repeated
/// elements, or for resistors and sources; no source and no initial condition; source corners closer
/// than 2^-36 of the stop time that are not equal; runs that need more than 2^20 steps, repeats
/// included, a step below 2^-48 of the stop time or more than 2^26 stored numbers; and runs that miss
/// the tolerance after 4 repeats. The message gives the time reached. No partial result is returned.
pub fn transient(mna: &Mna, setup: &TransientSetup) -> Result<WaveformSet> {
    let mut values = LIMITS.values;
    Plan::new(mna, setup, &LIMITS)?.run(mna, &LIMITS, &mut values)
}

/// A checked setup.
#[derive(Debug, Clone)]
pub(crate) struct Plan {
    stop: f64,
    accuracy: Accuracy,
    held: Vec<Option<f64>>,
    timeline: Timeline,
    /// The longest step allowed.
    longest: f64,
}

impl Plan {
    /// Everything that can be refused before solving.
    pub(crate) fn new(mna: &Mna, setup: &TransientSetup, limits: &Limits) -> Result<Self> {
        let TransientSetup { stop, max_step, initial, accuracy } = setup;
        let stop = *stop;
        check_positive(WHAT, "the stop time", stop)?;
        if let Some(step) = max_step {
            check_positive(WHAT, "the largest step", *step)?;
        }
        check_positive(WHAT, "the voltage tolerance", accuracy.voltage)?;
        check_positive(WHAT, "the current tolerance", accuracy.current)?;
        if !(1e-9..=1e-2).contains(&accuracy.relative) {
            return Err(Refusal::unsupported(WHAT, format!("the relative tolerance is {:?}, outside 1e-9 to 1e-2", accuracy.relative)));
        }
        let held = held(mna, initial)?;
        if mna.sources.is_empty() && initial.is_empty() {
            return Err(Refusal::invalid(WHAT, "the circuit has no source and no initial condition, so every result would be 0"));
        }
        refuse_first(WHAT, AT_START, structure(mna, &held))?;

        let timeline = Timeline::new(WHAT, &mna.sources, stop, limits.corners)?;
        let sines = mna.sources.iter().filter_map(|source| match source.value {
            SourceValue::Sine { frequency_hz, delay, .. } if delay < stop => Some((1.0 / (PER_PERIOD * frequency_hz), Some(&source.name))),
            _ => None,
        });
        let shortest = sines.chain(max_step.map(|step| (step, None))).min_by(|(a, _), (b, _)| a.total_cmp(b));
        let (longest, sine) = shortest.unwrap_or((f64::INFINITY, None));
        let steps = timeline.corners.windows(2).map(|pair| ((pair[1] - pair[0]) / longest).log2().ceil().max(0.0).exp2()).sum::<f64>();
        if steps > limits.steps as f64 {
            let cause = sine.map_or("the largest step".into(), |name| format!("a 64th of the period of {name:?}"));
            let (steps, limit) = (about(steps), limits.steps);
            let reason = format!("steps of at most {longest:.3e} s, {cause}, up to {stop:?} s are {steps}, more than the limit of {limit}");
            return Err(Refusal::unsupported(WHAT, reason));
        }
        Ok(Self { stop, accuracy: *accuracy, held, timeline, longest })
    }

    /// Solve the start and step to the stop time. `values` is how many numbers may be stored, and is
    /// reduced by those of the result.
    pub(crate) fn run(&self, mna: &Mna, limits: &Limits, values: &mut usize) -> Result<WaveformSet> {
        let run = Run::new(self, mna, limits)?;
        let mut strictness = 1.0;
        let mut tried = 0;
        let mut excess = f64::INFINITY;
        for _ in 0..=limits.repeats {
            let pass = run.pass(strictness, &mut tried, *values)?;
            let extremes = pass.errors.iter().zip(&pass.peaks);
            excess =
                run.covered.iter().zip(extremes).map(|(signal, (error, peak))| 2.0 * error / self.tolerance(mna, *signal, *peak)).fold(0.0, f64::max);
            if excess <= 1.0 {
                *values -= pass.times.len() * (mna.unknowns().len() + 1);
                let mut set = mna.waveforms("Transient Analysis", pass.columns.into_iter().map(Values::Real).collect());
                let (accepted, part) = (pass.times.len() - 1, excess / 2.0);
                let error = format!("estimated error at the samples at most {part:.3} of the tolerance, not counting signals that can jump");
                set.commands.push(format!("{accepted} steps, {tried} tried, {error}"));
                set.sweep = Some(Sweep { name: "time".into(), quantity: Quantity::Time, attributes: Vec::new(), values: pass.times });
                return Ok(set);
            }
            strictness /= 1.5 * excess;
        }
        let (stop, repeats) = (self.stop, limits.repeats);
        let share = "half of the tolerance, which is what the samples may have";
        let reason =
            format!("reached {stop:?} s, but the estimated error at the samples is still {excess:.3} times {share}, after {repeats} repeats");
        Err(Refusal::unsupported(WHAT, reason))
    }

    /// The error allowed for a signal with this largest magnitude.
    fn tolerance(&self, mna: &Mna, signal: Covered, peak: f64) -> f64 {
        self.accuracy.relative * peak + if signal.unknown < mna.nets.len() { self.accuracy.voltage } else { self.accuracy.current }
    }
}

/// A signal that the tolerance covers: an unknown, or the voltage between two nets.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Covered {
    unknown: usize,
    /// The net that the voltage is measured from, if not ground.
    from: Option<usize>,
}

impl Covered {
    fn of(self, values: &[f64]) -> f64 {
        values[self.unknown] - self.from.map_or(0.0, |from| values[from])
    }

    /// The magnitude of the signal in a solution.
    fn size(self, x: &[Wide<f64>]) -> f64 {
        x[self.unknown].minus(self.from.map_or(Wide::ZERO, |from| x[from])).hi.abs()
    }

    fn name(self, mna: &Mna) -> String {
        let name = |unknown: usize| &mna.unknowns()[unknown];
        self.from.map_or(name(self.unknown).clone(), |from| format!("{} - {}", name(self.unknown), name(from)))
    }
}

/// What every repeat of a run has in common.
struct Run<'a> {
    plan: &'a Plan,
    mna: &'a Mna,
    limits: &'a Limits,
    start: Vec<Wide<f64>>,
    covered: Vec<Covered>,
}

impl<'a> Run<'a> {
    fn new(plan: &'a Plan, mna: &'a Mna, limits: &'a Limits) -> Result<Self> {
        let start = start(mna, &plan.held, limits).map_err(|stop| stop.refusal(WHAT, AT_START))?;
        Ok(Self { plan, mna, limits, start, covered: covered(mna) })
    }

    /// The first step to try after a corner and the first to take, as halvings of the interval.
    ///
    /// In a step far shorter than its time constant, a large capacitor hides the resistors that tie its
    /// two nets to ground.
    fn first(&self, span: f64) -> [u32; 2] {
        let mut tried = FIRST_HALVINGS;
        while length(span, tried) > self.plan.longest {
            tried += 1;
        }
        let mut taken = tried;
        while length(span, taken) > FIRST * self.plan.stop {
            taken += 1;
        }
        let lost = |halvings| matches!(Stepper::new(self.mna, length(span, halvings), self.limits), Err(Failure::IllConditioned { .. }));
        while taken > tried && lost(taken + SPARE) {
            taken -= 1;
        }
        [tried, taken]
    }

    /// Step from 0 to the stop time. The two errors of a step may each take up `strictness` times half
    /// the tolerance. `tried` counts the steps of all repeats.
    fn pass(&self, strictness: f64, tried: &mut usize, values: usize) -> Result<Pass> {
        let Self { plan, mna, limits, start, covered } = self;
        let stop = plan.stop;
        let size = mna.unknowns().len();
        let mut pass = Pass {
            times: vec![0.0],
            columns: start.iter().map(|x| vec![x.hi + 0.0]).collect(),
            errors: vec![0.0; covered.len()],
            peaks: covered.iter().map(|signal| signal.size(start)).collect(),
        };
        let mut moment: Option<Moment> = None;
        let mut error = vec![0.0; size];
        for (index, pair) in plan.timeline.corners.windows(2).enumerate() {
            let (from, span) = (pair[0], pair[1] - pair[0]);
            let pieces = plan.timeline.pieces(index);
            let [mut halvings, first] = self.first(span);
            // The magnitudes at the end of the first step that fits. It is tried to learn how large the
            // signals become, and then taken in parts.
            let mut ahead: Option<Vec<f64>> = None;
            let mut position = 0u64;
            let mut stepper: Option<(u32, Stepper)> = None;
            while position < 1 << halvings {
                let time = from + span * fraction(position, halvings);
                let refuse = |reason: String| Refusal::unsupported(WHAT, format!("reached {time:.6e} s of {:?} s, then {reason}", stop));
                let explain = |failure: Failure| match mna.explain(failure, &[], None) {
                    // The step is named because it can be the cause: see `first`.
                    Stop::Problem(problem) => refuse(format!("in a step of {:.3e} s {problem}", length(span, halvings))),
                    Stop::Limit(reason) => refuse(reason),
                };
                if *tried >= limits.steps {
                    return Err(refuse(format!("passed the limit of {} steps, repeats included", limits.steps)));
                }
                if (pass.times.len() + 1).saturating_mul(size + 1) > values {
                    return Err(refuse(format!("passed the limit of {values} stored numbers")));
                }
                *tried += 1;
                let stepper = match &mut stepper {
                    Some((at, stepper)) if *at == halvings => stepper,
                    other => &mut other.insert((halvings, Stepper::new(mna, length(span, halvings), limits).map_err(explain)?)).1,
                };
                let at = |offset: f64| -> Vec<Wide<f64>> {
                    let fraction = (position as f64 + offset) * 0.5f64.powi(halvings as i32);
                    pieces.iter().map(|piece| piece.at(fraction)).collect()
                };
                let begin = moment.get_or_insert_with(|| {
                    let x = start.to_vec();
                    let flow = stepper.flow(mna, &x, &at(0.0));
                    Moment { x, flow }
                });
                let step = stepper.step(mna, begin, [&at(0.0), &at(G), &at(1.0)]).map_err(explain)?;

                let mut worst = (0.0, 0);
                let mut ratios = [0.0f64; 2];
                let mut fits = true;
                for (index, signal) in covered.iter().enumerate() {
                    let reached = signal.size(&step.end.x).max(ahead.as_ref().map_or(0.0, |ahead| ahead[index]));
                    let peak = pass.peaks[index].max(reached);
                    let allowed = strictness * plan.tolerance(mna, *signal, peak) / 2.0;
                    let both = [SAFETY * signal.of(&step.local).abs() / allowed, signal.of(&step.line).abs() / allowed];
                    // Written so that a NaN does not fit.
                    fits &= both[0] <= 1.0 && both[1] <= 1.0;
                    ratios = [ratios[0].max(both[0]), ratios[1].max(both[1])];
                    if both[0].max(both[1]) > worst.0 {
                        worst = (both[0].max(both[1]), index);
                    }
                }
                if !fits {
                    if length(span, halvings + 1) < SMALLEST * stop {
                        let name = covered.get(worst.1).map(|signal| format!(", for {}", signal.name(mna))).unwrap_or_default();
                        return Err(refuse(format!("a step below 2^-48 of the stop time would be needed{name}")));
                    }
                    halvings += 1;
                    position *= 2;
                    continue;
                }
                if ahead.is_none() {
                    ahead = Some(covered.iter().map(|signal| signal.size(&step.end.x)).collect());
                    if first > halvings {
                        halvings = first;
                        continue;
                    }
                }

                error = stepper.carry(&error, &step.local);
                if error.iter().any(|error| !error.is_finite()) {
                    return Err(refuse("the estimated error passed the range of f64".into()));
                }
                for (signal, (largest, peak)) in covered.iter().zip(pass.errors.iter_mut().zip(&mut pass.peaks)) {
                    *largest = largest.max(signal.of(&error).abs());
                    *peak = peak.max(signal.size(&step.end.x));
                }
                for (column, x) in pass.columns.iter_mut().zip(&step.end.x) {
                    column.push(x.hi + 0.0);
                }
                position += 1;
                pass.times.push(if position == 1 << halvings { pair[1] } else { from + span * fraction(position, halvings) });
                *begin = step.end;
                // The local error grows with the third power of the step and the line error with the second.
                let grows = 8.0 * ratios[0] <= 0.8 && 4.0 * ratios[1] <= 0.8;
                if grows && position.is_multiple_of(2) && halvings > 0 && length(span, halvings - 1) <= plan.longest {
                    halvings -= 1;
                    position /= 2;
                }
            }
        }
        Ok(pass)
    }
}

/// The part of an interval before step `position` of `2^halvings`.
fn fraction(position: u64, halvings: u32) -> f64 {
    position as f64 * 0.5f64.powi(halvings as i32)
}

/// The step after some halvings of an interval.
fn length(span: f64, halvings: u32) -> f64 {
    span * 0.5f64.powi(halvings as i32)
}

/// The samples of one run, and what its errors amount to.
#[derive(Debug, Clone)]
struct Pass {
    times: Vec<f64>,
    /// One for each unknown.
    columns: Vec<Vec<f64>>,
    /// The largest estimated error of each covered signal at a sample, accumulated from the start.
    errors: Vec<f64>,
    /// The largest magnitude of each covered signal.
    peaks: Vec<f64>,
}

/// The initial conditions by element.
fn held(mna: &Mna, initial: &[InitialCondition]) -> Result<Vec<Option<f64>>> {
    let mut held = unheld(mna);
    if initial.is_empty() {
        return Ok(held);
    }
    let positions: HashMap<_, _> = mna.elements.iter().enumerate().map(|(index, element)| (element.name.to_ascii_lowercase(), index)).collect();
    for InitialCondition { element, value } in initial {
        let invalid = |reason: &str| Refusal::invalid(WHAT, format!("the initial condition for {element:?}: {reason}"));
        let Some(&index) = positions.get(&element.to_ascii_lowercase()) else {
            return Err(invalid("there is no such element in the flattened circuit"));
        };
        if !matches!(mna.elements[index].kind, Kind::Capacitor(_) | Kind::Inductor(_)) {
            return Err(invalid("only a capacitor's voltage or an inductor's current can be given"));
        }
        check_range(WHAT, &format!("the initial condition for {element:?}"), *value)?;
        if held[index].replace(*value).is_some() {
            return Err(invalid("it is given twice"));
        }
    }
    Ok(held)
}

/// The structural problems of the start.
pub(crate) fn problems(mna: &Mna, setup: &TransientSetup) -> Result<Vec<Problem>> {
    Ok(structure(mna, &held(mna, &setup.initial)?))
}

/// Solve only the start.
pub(crate) fn try_start(mna: &Mna, setup: &TransientSetup, limits: &Limits) -> Result<std::result::Result<Vec<Wide<f64>>, Stop>> {
    Ok(start(mna, &held(mna, &setup.initial)?, limits))
}

/// The signals that cannot jump: inductor currents, and the voltages between nets that resistors,
/// capacitors and voltage sources join.
///
/// In such a group of nets the currents of inductors and current sources and the voltages of capacitors and
/// voltage sources settle every voltage, and none of these jump. Only what the whole group has against
/// ground depends on more, when the group is not joined to ground: on how fast those currents change.
fn covered(mna: &Mna) -> Vec<Covered> {
    let ground = mna.nets.len();
    let mut joined = Groups::new(ground + 1);
    for element in &mna.elements {
        if matches!(element.kind, Kind::Resistor(_) | Kind::Capacitor(_) | Kind::Voltage) {
            let [a, b] = element.terminals.map(|net| net.map_or(ground, |net| net as usize));
            joined.join(a, b);
        }
    }
    let grounded = joined.find(ground);
    let inductors = mna.elements.iter().filter(|element| matches!(element.kind, Kind::Inductor(_)));
    let currents = inductors.filter_map(|element| element.branch).map(|branch| branch as usize);
    // The root of a group is its first net, unless ground is in it.
    let nets = (0..ground).filter_map(|net| match joined.find(net) {
        root if root == grounded => Some(Covered { unknown: net, from: None }),
        root => (root != net).then_some(Covered { unknown: net, from: Some(root) }),
    });
    nets.chain(currents.map(|unknown| Covered { unknown, from: None })).collect()
}

/// The solution at one time.
#[derive(Debug, Clone)]
struct Moment {
    /// Carried in double-double, so that a circuit at rest does not see the rounding of its samples.
    x: Vec<Wide<f64>>,
    /// `f(x, t)`: what flows into the storage elements.
    flow: Vec<f64>,
}

/// One step, before it is accepted.
struct Step {
    end: Moment,
    /// The estimated error that this step adds.
    local: Vec<f64>,
    /// How far the curve lies from the straight line between the two samples, at most, with the sign of
    /// that distance.
    line: Vec<f64>,
}

/// The equations of a step of one length.
struct Stepper {
    /// `M`. Its terms are the element currents; the storage elements come last.
    system: System<f64>,
    still: usize,
    factors: Lu<f64>,
}

impl Stepper {
    fn new(mna: &Mna, step: f64, limits: &Limits) -> std::result::Result<Self, Failure> {
        let (system, still) = mna.system(Storage::Rate(1.0 / (D * step)), []);
        let factors = Lu::new(system.size, &system.terms, limits.factor_entries)?;
        Ok(Self { system, still, factors })
    }

    /// Step from a moment, with the source values there, at the stage and at the end.
    fn step(&mut self, mna: &Mna, from: &Moment, [now, stage, end]: [&[Wide<f64>]; 3]) -> std::result::Result<Step, Failure> {
        // The stage: each term without storage adds its value at the start, each with storage loses it.
        let (still, stored) = self.system.terms.split_at_mut(self.still);
        for term in still {
            term.offset = Wide::ZERO.minus(term.across(&from.x));
        }
        for term in stored {
            term.offset = term.across(&from.x);
        }
        self.system.injections = mna.injections(now.iter().zip(stage).map(|(now, stage)| now.plus(*stage))).collect();
        let middle = refine(&self.system, &self.factors, from.x.clone())?;

        let mixed: Vec<_> = from.x.iter().zip(&middle).map(|(from, middle)| from.plus(W.times_wide(middle.minus(*from)))).collect();
        let (still, stored) = self.system.terms.split_at_mut(self.still);
        for term in still {
            term.offset = Wide::ZERO;
        }
        for term in stored {
            term.offset = term.across(&mixed);
        }
        self.system.injections = mna.injections(end.iter().copied()).collect();
        let x = refine(&self.system, &self.factors, middle.clone())?;

        let flow = self.flow(mna, &x, end);
        let stage_flow = self.flow(mna, &middle, stage);
        // The divided difference of f stands for its second derivative.
        let bend = |((first, middle), last): ((&f64, &f64), &f64)| 2.0 * K / D * (first / G - middle / (G * (1.0 - G)) + last / (1.0 - G));
        let local = self.factors.solve(from.flow.iter().zip(&stage_flow).zip(&flow).map(bend).collect());
        let line = from.x.iter().zip(&middle).zip(&x).map(|((from, middle), end)| {
            let chord = G.times_wide(end.minus(*from));
            LINE * middle.minus(*from).minus(chord).hi
        });
        Ok(Step { local, line: line.collect(), end: Moment { flow, x } })
    }

    /// `f(x, t) = b(t) - G x`, for these source values.
    fn flow(&self, mna: &Mna, x: &[Wide<f64>], values: &[Wide<f64>]) -> Vec<f64> {
        let mut flow = vec![Wide::ZERO; self.system.size];
        let mut add = |rows: [Option<u32>; 2], value: Wide<f64>| {
            for (row, value) in rows.into_iter().zip([value, Wide::ZERO.minus(value)]) {
                if let Some(row) = row {
                    flow[row as usize] = flow[row as usize].plus(value);
                }
            }
        };
        for injection in mna.injections(values.iter().copied()) {
            add(injection.rows, injection.value);
        }
        for term in &self.system.terms[..self.still] {
            let [plus, minus] = term.rows;
            add([minus, plus], term.coefficient.times_wide(term.across(x)));
        }
        flow.into_iter().map(|flow| flow.hi).collect()
    }

    /// Carry an error through the same step with all sources at 0, and add that of the step itself.
    fn carry(&self, error: &[f64], local: &[f64]) -> Vec<f64> {
        let (still, stored) = self.system.terms.split_at(self.still);
        let mut right = vec![0.0; error.len()];
        add_products(&mut right, stored, error, 1.0);
        add_products(&mut right, still, error, -1.0);
        let middle = self.factors.solve(right);
        let mixed: Vec<_> = error.iter().zip(&middle).map(|(error, middle)| error + W * (middle - error)).collect();
        let mut right = vec![0.0; error.len()];
        add_products(&mut right, stored, &mixed, 1.0);
        self.factors.solve(right).into_iter().zip(local).map(|(carried, local)| carried + SAFETY * local).collect()
    }
}

/// Add `sign * A x` for the matrix `A` of some terms.
fn add_products(right: &mut [f64], terms: &[Term<f64>], x: &[f64], sign: f64) {
    for term in terms {
        let [plus, minus] = term.columns.map(|column| column.map_or(0.0, |column| x[column as usize]));
        let value = sign * term.coefficient * (plus - minus);
        for (row, value) in term.rows.into_iter().zip([value, -value]) {
            if let Some(row) = row {
                right[row as usize] += value;
            }
        }
    }
}

#[cfg(test)]
mod tests;
