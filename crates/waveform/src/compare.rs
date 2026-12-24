//! Differences between two runs of the same analysis.

use std::borrow::Cow;
use std::collections::HashMap;

use crate::samples::{Direction, check_signal, check_sweep, describe, fraction, interpolate};
use crate::{Complex, Quantity, Refusal, Result, Signal, Values, WaveformSet};

const WHAT: &str = "waveform::compare";
/// The largest fraction of the sweep's extent that can pass for a rounded end point.
const SWEEP_ROUNDING: f64 = 1e-9;

/// How far two samples may lie apart: the larger of an absolute and a relative allowance.
///
/// The default is zero for both, which asks for equal values.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Tolerance {
    /// In the signal's own unit, the same for every signal.
    pub absolute: f64,
    /// A fraction of the larger of the two magnitudes at the compared point. On its own it allows
    /// almost nothing where a signal passes through zero.
    pub relative: f64,
}

impl Tolerance {
    fn allows(&self, a: Complex, b: Complex) -> f64 {
        // Scaled before the magnitude is taken, which could overflow and allow everything.
        let [a, b] = [a, b].map(|value| (self.relative * value.re).hypot(self.relative * value.im));
        self.absolute.max(a).max(b)
    }
}

/// One of the two compared runs, in argument order.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Run {
    A,
    B,
}

/// Something in which two runs differ.
#[derive(Debug, Clone, PartialEq)]
pub enum Difference {
    /// The sweeps cover different ranges, given as (smallest, largest). Only the shared part is
    /// compared further.
    SweepRange { a: (f64, f64), b: (f64, f64) },
    /// A signal that one run lacks.
    Missing { signal: String, missing_from: Run },
    /// A signal whose quantity differs, such as a voltage in one run and a current in the other.
    /// Its values are not compared.
    Quantity { signal: String, a: Quantity, b: Quantity },
    /// A signal whose values lie further apart than the tolerance allows, at the point where they
    /// exceed the allowance by most.
    Values {
        signal: String,
        /// The sweep value. `None` for a result without a sweep.
        at: Option<f64>,
        /// The value in each run, interpolated where the run has no sample. Real signals have a
        /// zero imaginary part.
        a: Complex,
        b: Complex,
        /// The magnitude of the difference.
        deviation: f64,
        /// What the tolerance allows at this point.
        allowed: f64,
    },
}

/// Differences between two runs, which may have different sweep points.
///
/// Signals are matched by exact name. Two samples differ when `|a - b|` exceeds
/// `max(absolute, relative * max(|a|, |b|))`. The runs are compared at every sweep point of either
/// one inside their shared range. A run without a sample there is interpolated linearly, the real
/// and imaginary parts apart. The straight lines between samples lie furthest apart at one of
/// these points, so an absolute tolerance holds over the whole shared range. A relative one is
/// checked at the points only. Interpolation can round, so a zero tolerance suits runs with the
/// same sweep points. Equal runs never differ.
///
/// The ends of the sweeps count as equal within `relative`, but never more than 1e-9, times the
/// longer sweep's extent. That covers rounding only: beyond it, a part of one run was compared with
/// nothing, and the range is reported whatever the tolerance.
/// Titles, dates, analysis names, sweep names, commands and attributes are not compared.
/// Differences come in this order: the sweep range, the signals of `a`, the signals only `b` has.
///
/// Refused: a negative or non-finite tolerance, NaN or infinite samples, a sweep that is not
/// strictly monotonic, sweeps over different quantities or without a shared point, a sweep in only
/// one run, a signal name that occurs twice in a run, and a phase that is not unwrapped.
pub fn compare(a: &WaveformSet, b: &WaveformSet, tolerance: Tolerance) -> Result<Vec<Difference>> {
    if [tolerance.absolute, tolerance.relative].iter().any(|allowance| !allowance.is_finite() || *allowance < 0.0) {
        return Err(Refusal::invalid(WHAT, "a tolerance must be finite and not negative"));
    }
    let (run_a, run_b) = (Samples::new(a, "a")?, Samples::new(b, "b")?);
    let quantities = [&a.sweep, &b.sweep].map(|sweep| sweep.as_ref().map(|sweep| &sweep.quantity));
    if quantities[0] != quantities[1] {
        let [a, b] = quantities.map(|quantity| quantity.map_or("no sweep", describe));
        return Err(Refusal::invalid(WHAT, format!("the runs sweep different quantities: {a} and {b}")));
    }

    let mut differences = Vec::new();
    let (range_a, range_b) = (run_a.range(), run_b.range());
    if range_a.0 > range_b.1 || range_b.0 > range_a.1 {
        return Err(Refusal::invalid(WHAT, format!("the sweeps {range_a:?} and {range_b:?} share no point")));
    }
    let extent = (range_a.1 - range_a.0).max(range_b.1 - range_b.0);
    let slack = tolerance.relative.min(SWEEP_ROUNDING) * extent.min(f64::MAX);
    if exceeds((range_a.0 - range_b.0).abs(), slack) || exceeds((range_a.1 - range_b.1).abs(), slack) {
        differences.push(Difference::SweepRange { a: range_a, b: range_b });
    }

    let index_a = run_a.by_name("a")?;
    let index_b = run_b.by_name("b")?;
    for signal in &a.signals {
        let Some(other) = index_b.get(signal.name.as_str()) else {
            differences.push(Difference::Missing { signal: signal.name.clone(), missing_from: Run::B });
            continue;
        };
        if signal.quantity != other.quantity {
            let (a, b) = (signal.quantity.clone(), other.quantity.clone());
            differences.push(Difference::Quantity { signal: signal.name.clone(), a, b });
            continue;
        }
        if signal.quantity == Quantity::WrappedPhase {
            let reason = format!(
                "the phase {:?} jumps by 360 degrees where it passes 180, so two equal phases can be far apart. Derive both with unwrapped_phase_deg",
                signal.name
            );
            return Err(Refusal::unsupported(WHAT, reason));
        }
        differences.extend(worst(&run_a, signal, &run_b, other, tolerance));
    }
    for signal in b.signals.iter().filter(|signal| !index_a.contains_key(signal.name.as_str())) {
        differences.push(Difference::Missing { signal: signal.name.clone(), missing_from: Run::A });
    }
    Ok(differences)
}

/// Whether a deviation breaks its allowance. A deviation beyond the finite range always does: its
/// allowance may have overflowed too, and the two can no longer be told apart.
fn exceeds(deviation: f64, allowed: f64) -> bool {
    deviation > allowed || !deviation.is_finite()
}

fn worst(run_a: &Samples, signal_a: &Signal, run_b: &Samples, signal_b: &Signal, tolerance: Tolerance) -> Option<Difference> {
    let mut worst: Option<(f64, f64, [Complex; 2], [f64; 2])> = None;
    for (at, position_a, position_b) in shared_points(&run_a.sweep, &run_b.sweep) {
        let a = run_a.value(&signal_a.values, position_a);
        let b = run_b.value(&signal_b.values, position_b);
        let deviation = (a.re - b.re).hypot(a.im - b.im);
        let allowed = tolerance.allows(a, b);
        if !exceeds(deviation, allowed) {
            continue;
        }
        let excess = if deviation.is_finite() { deviation - allowed } else { f64::INFINITY };
        if worst.is_none_or(|(most, ..)| excess > most) {
            worst = Some((excess, at, [a, b], [deviation, allowed]));
        }
    }
    worst.map(|(_, at, [a, b], [deviation, allowed])| {
        let at = run_a.set.sweep.as_ref().map(|_| at);
        Difference::Values { signal: signal_a.name.clone(), at, a, b, deviation, allowed }
    })
}

/// A place on a sweep: `fraction` of the way from the sample at `index` to the next one.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Position {
    index: usize,
    fraction: f64,
}

/// A checked run, read in ascending sweep order.
struct Samples<'a> {
    set: &'a WaveformSet,
    /// A single zero for a result without a sweep.
    sweep: Cow<'a, [f64]>,
    descending: bool,
}

impl<'a> Samples<'a> {
    fn new(set: &'a WaveformSet, name: &str) -> Result<Self> {
        let in_run = |refusal| match refusal {
            Refusal::Invalid { reason, .. } => Refusal::invalid(WHAT, format!("in run {name}, {reason}")),
            other => other,
        };
        let mut sweep = set.sweep.as_ref().map_or(Cow::Owned(vec![0.0]), |sweep| Cow::Borrowed(sweep.values.as_slice()));
        let descending = check_sweep(WHAT, &sweep).map_err(in_run)? == Direction::Descending;
        if descending {
            sweep.to_mut().reverse();
        }
        for signal in &set.signals {
            check_signal(WHAT, signal, sweep.len()).map_err(in_run)?;
        }
        Ok(Self { set, sweep, descending })
    }

    fn range(&self) -> (f64, f64) {
        (self.sweep[0], self.sweep[self.sweep.len() - 1])
    }

    fn by_name(&self, name: &str) -> Result<HashMap<&'a str, &'a Signal>> {
        let mut signals = HashMap::new();
        for signal in &self.set.signals {
            if signals.insert(signal.name.as_str(), signal).is_some() {
                return Err(Refusal::invalid(WHAT, format!("in run {name}, more than one signal is called {:?}", signal.name)));
            }
        }
        Ok(signals)
    }

    fn value(&self, values: &Values, Position { index, fraction }: Position) -> Complex {
        let sample = |index: usize| {
            let index = if self.descending { self.sweep.len() - 1 - index } else { index };
            match values {
                Values::Real(values) => Complex { re: values[index], im: 0.0 },
                Values::Complex(values) => values[index],
            }
        };
        let from = sample(index);
        if fraction == 0.0 {
            return from;
        }
        let to = sample(index + 1);
        Complex { re: interpolate(from.re, to.re, fraction), im: interpolate(from.im, to.im, fraction) }
    }
}

/// Every point of either ascending sweep inside both, once each and in order, with its place on
/// the two sweeps. The sweeps must overlap.
fn shared_points(a: &[f64], b: &[f64]) -> impl Iterator<Item = (f64, Position, Position)> {
    let start = a[0].max(b[0]);
    let mut next_a = a.partition_point(|&at| at < start);
    let mut next_b = b.partition_point(|&at| at < start);
    std::iter::from_fn(move || {
        // Past the end of either sweep nothing is shared.
        let (&in_a, &in_b) = (a.get(next_a)?, b.get(next_b)?);
        let at = in_a.min(in_b);
        let place = |sweep: &[f64], next: &mut usize| {
            if sweep[*next] == at {
                *next += 1;
                Position { index: *next - 1, fraction: 0.0 }
            } else {
                Position { index: *next - 1, fraction: fraction(sweep[*next - 1], sweep[*next], at) }
            }
        };
        Some((at, place(a, &mut next_a), place(b, &mut next_b)))
    })
}

#[cfg(test)]
mod tests;
