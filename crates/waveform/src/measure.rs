//! Scalar measurements on sampled signals.

use std::f64::consts::FRAC_1_SQRT_2;

use crate::samples::{Direction, check_finite, check_sweep, describe, find_signal, fraction, interpolate};
use crate::{Quantity, Refusal, Result, Signal, Values, WaveformSet};

const WHAT: &str = "waveform::measure";
/// A one-pole response has lost 0.5% of its low-frequency magnitude a decade below its corner, so
/// a sweep that starts closer has no usable reference.
const REFERENCE_MARGIN: f64 = 10.0;

/// A measurement on one or two signals. Each is defined on the straight lines between samples.
#[derive(Debug, Clone, PartialEq)]
pub enum Measurement {
    /// The value in a result without a sweep, such as an operating point.
    Value { signal: String },
    /// The value at a point of the sweep: the sample itself, or a linear interpolation between its
    /// two neighbours. A simulator adds up its steps, so a sweep to 1.8 can end at 1.7999999999998. A point that
    /// is outside the sweep by no more than the rounding of such a sum has the value of that end.
    ValueAt { signal: String, at: f64 },
    /// The smallest sample.
    Min { signal: String },
    /// The largest sample.
    Max { signal: String },
    /// The mean over the sweep: the trapezoidal integral divided by the sweep's extent. Samples
    /// that lie further apart weigh more. Needs two points.
    Average { signal: String },
    /// The point of the sweep at which a signal passes a level, such as the input voltage at which an inverter
    /// switches: its first crossing at or after `after`, or in the whole sweep when that is `None`. Needs a
    /// sweep that increases, over any quantity.
    Crossing { crossing: Crossing, after: Option<f64> },
    /// The duration of the first rising transition of a transient result.
    ///
    /// The fractions are positions between the signal's smallest sample (0) and its largest (1),
    /// so overshoot moves the levels. `0.1` and `0.9` give the usual 10% to 90% rise time. The
    /// transition ends when the signal first reaches the high level after having been at or below
    /// the low level. It starts when the signal was last at or below the low level before that.
    RiseTime { signal: String, low_fraction: f64, high_fraction: f64 },
    /// The time from one crossing to another in a transient result.
    ///
    /// Each is its signal's first crossing at or after `after`, or in the whole sweep when that is
    /// `None`. Refused when `to` crosses before `from`: the pair could be a negative delay or two
    /// unrelated edges. Pass a later `after` to choose the edges.
    Delay { from: Crossing, to: Crossing, after: Option<f64> },
    /// The bandwidth in hertz of a low-pass response from an AC analysis.
    ///
    /// The reference is the magnitude at the lowest frequency. The result is the lowest frequency
    /// at which the magnitude `sqrt(re^2 + im^2)` falls to `1/sqrt(2)` of it: half the power, or
    /// -3.0103 dB. The magnitude is interpolated linearly over frequency.
    ///
    /// Refused when the reference is not the passband: the magnitude rises above `sqrt(2)` times
    /// the reference somewhere in the sweep, as in a band-pass response, or the sweep starts less
    /// than a decade below the result. A real signal is refused, because it does not say whether
    /// it holds an amplitude, a power or decibels.
    Bandwidth3Db { signal: String },
}

/// Where a signal passes a level.
#[derive(Debug, Clone, PartialEq)]
pub struct Crossing {
    pub signal: String,
    /// The level, in the signal's own unit.
    pub level: f64,
    pub edge: Edge,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Edge {
    /// From below the level to the level or above it.
    Rising,
    /// From above the level to the level or below it.
    Falling,
}

impl Measurement {
    /// The SI unit of the result, when the quantities of the measured signals settle it.
    pub fn unit(&self, set: &WaveformSet) -> Option<String> {
        match self {
            Self::Value { signal } | Self::ValueAt { signal, .. } | Self::Min { signal } | Self::Max { signal } | Self::Average { signal } => {
                set.signals.iter().find(|found| found.name == *signal)?.quantity.unit()
            }
            Self::Crossing { .. } => set.sweep.as_ref()?.quantity.unit(),
            Self::RiseTime { .. } | Self::Delay { .. } => Quantity::Time.unit(),
            Self::Bandwidth3Db { .. } => Quantity::Frequency.unit(),
        }
    }
}

/// Evaluate a measurement.
///
/// [`Measurement::Value`] needs a set without a sweep. For all others the set needs a finite, strictly
/// monotonic sweep, and the measured signal needs a finite sample at every point.
/// [`Measurement::Crossing`], [`Measurement::RiseTime`], [`Measurement::Delay`] and
/// [`Measurement::Bandwidth3Db`] also need a sweep that increases, the last three over time or
/// frequency. Except for the bandwidth, complex signals are refused. A value outside the sweep, a
/// missing crossing and a constant signal's rise time are refused too: nothing is extrapolated or
/// guessed. So is a duration beyond the finite range.
///
/// A phase from -180 to 180 degrees jumps by up to 360 where it passes one of them, and no value lies on a line across that
/// jump. So a measurement that would need one is refused.
///
/// A signal from [`derive`](crate::derive()) is exact at its samples only. The line between two of them is not the
/// calculation on the lines between the samples of its operands. The crate documentation says how far they are apart.
///
/// Results carry `f64` rounding. For an average of `n` samples it stays near `n * 2^-53` of the
/// largest magnitude.
pub fn measure(set: &WaveformSet, measurement: &Measurement) -> Result<f64> {
    if let Measurement::Value { signal } = measurement {
        if let Some(sweep) = &set.sweep {
            let reason = format!("the result has a value of {signal:?} for each point of {:?}, so the measurement has to name a point", sweep.name);
            return Err(Refusal::invalid(WHAT, reason));
        }
        // One finite sample, by the check of its length.
        return Ok(extremes(real_values(set, signal, &[0.0])?).0);
    }
    let sweep = set.sweep.as_ref().ok_or_else(|| Refusal::invalid(WHAT, "the result has no sweep to measure over"))?;
    let direction = check_sweep(WHAT, &sweep.values)?;
    let points = sweep.values.as_slice();
    let increasing = || match direction {
        Direction::Ascending => Ok(()),
        Direction::Descending => Err(Refusal::invalid(WHAT, "this measurement needs an increasing sweep")),
    };
    let ascending = |quantity: Quantity| {
        if sweep.quantity != quantity {
            let reason = format!("this measurement needs a sweep over {}, not {}", describe(&quantity), describe(&sweep.quantity));
            return Err(Refusal::invalid(WHAT, reason));
        }
        increasing()
    };
    match measurement {
        Measurement::Value { .. } => Err(Refusal::invalid(WHAT, "the result has a sweep")),
        Measurement::ValueAt { signal, at } => value_at(points, direction, real_signal(set, signal, points)?, *at),
        Measurement::Min { signal } => Ok(extremes(real_values(set, signal, points)?).0),
        Measurement::Max { signal } => Ok(extremes(real_values(set, signal, points)?).1),
        Measurement::Average { signal } => average(points, real_signal(set, signal, points)?),
        Measurement::Crossing { crossing, after } => {
            increasing()?;
            find_crossing(set, points, crossing, starting_at(points, *after)?)
        }
        Measurement::RiseTime { signal, low_fraction, high_fraction } => {
            ascending(Quantity::Time)?;
            let (measured, values) = real_signal(set, signal, points)?;
            // The two levels are between the extremes, which are far apart if the phase goes around anywhere.
            check_lines(measured, points, values)?;
            rise_time(points, values, *low_fraction, *high_fraction)
        }
        Measurement::Delay { from, to, after } => {
            ascending(Quantity::Time)?;
            let after = starting_at(points, *after)?;
            let start = find_crossing(set, points, from, after)?;
            let end = find_crossing(set, points, to, after)?;
            if end < start {
                let reason = format!("{:?} crosses its level at {end}, before {:?} does at {start}; pass a later `after`", to.signal, from.signal);
                return Err(Refusal::unsupported(WHAT, reason));
            }
            duration(start, end)
        }
        Measurement::Bandwidth3Db { signal } => {
            ascending(Quantity::Frequency)?;
            bandwidth(set, signal, points)
        }
    }
}

fn real_values<'a>(set: &'a WaveformSet, name: &str, sweep: &[f64]) -> Result<&'a [f64]> {
    real_signal(set, name, sweep).map(|(_, values)| values)
}

fn real_signal<'a>(set: &'a WaveformSet, name: &str, sweep: &[f64]) -> Result<(&'a Signal, &'a [f64])> {
    let signal = find_signal(WHAT, set, name, sweep.len())?;
    match &signal.values {
        Values::Real(values) => Ok((signal, values)),
        Values::Complex(_) => Err(Refusal::unsupported(WHAT, format!("the signal {name:?} is complex, and only its bandwidth can be measured"))),
    }
}

/// Refuse a value on the line between two samples if there is no line: the phase went around between them.
fn check_line(signal: &Signal, at: &[f64], values: &[f64]) -> Result<()> {
    let jump = (values[1] - values[0]).abs();
    if signal.quantity != Quantity::WrappedPhase || jump <= 180.0 {
        return Ok(());
    }
    let reason = format!(
        "the phase {:?} jumps by {jump} degrees between {} and {}, where it passes 180. Derive it with unwrapped_phase_deg",
        signal.name, at[0], at[1]
    );
    Err(Refusal::unsupported(WHAT, reason))
}

/// The same for every step of the sweep.
fn check_lines(signal: &Signal, sweep: &[f64], values: &[f64]) -> Result<()> {
    sweep.windows(2).zip(values.windows(2)).try_for_each(|(at, value)| check_line(signal, at, value))
}

fn ends(sweep: &[f64]) -> Result<(f64, f64)> {
    let (Some(&first), Some(&last)) = (sweep.first(), sweep.last()) else {
        return Err(Refusal::invalid(WHAT, "the sweep has no points"));
    };
    Ok((first, last))
}

/// Where to start looking for a crossing in an increasing sweep.
fn starting_at(sweep: &[f64], after: Option<f64>) -> Result<f64> {
    let (first, last) = ends(sweep)?;
    let after = after.unwrap_or(first);
    if !(first..=last).contains(&after) {
        return Err(Refusal::invalid(WHAT, format!("{after} is outside the sweep, {first} to {last}")));
    }
    Ok(after)
}

fn duration(start: f64, end: f64) -> Result<f64> {
    let duration = end - start;
    if !duration.is_finite() {
        return Err(Refusal::unsupported(WHAT, format!("the time from {start} to {end} is beyond the finite range")));
    }
    Ok(duration)
}

/// The smallest and largest of a nonempty list of finite values.
fn extremes(values: &[f64]) -> (f64, f64) {
    values.iter().fold((f64::INFINITY, f64::NEG_INFINITY), |(min, max), &value| (min.min(value), max.max(value)))
}

fn value_at(sweep: &[f64], direction: Direction, (signal, values): (&Signal, &[f64]), at: f64) -> Result<f64> {
    let (first, last) = ends(sweep)?;
    let passed = match direction {
        Direction::Ascending => sweep.partition_point(|&point| point <= at),
        Direction::Descending => sweep.partition_point(|&point| point >= at),
    };
    // Each addition is off by half of the last digit of its result at most.
    let rounding = sweep.len() as f64 * f64::EPSILON * first.abs().max(last.abs());
    let at_end = |end: usize| {
        let reached = (at - sweep[end]).abs() <= rounding;
        if reached { Ok(values[end]) } else { Err(Refusal::invalid(WHAT, format!("{at} is outside the sweep, {first} to {last}"))) }
    };
    let Some(index) = passed.checked_sub(1) else { return at_end(0) };
    if sweep[index] == at {
        return Ok(values[index]);
    }
    let Some(&next) = sweep.get(passed) else { return at_end(index) };
    check_line(signal, &sweep[index..], &values[index..])?;
    Ok(interpolate(values[index], values[passed], fraction(sweep[index], next, at)))
}

fn average(sweep: &[f64], (signal, values): (&Signal, &[f64])) -> Result<f64> {
    let (first, last) = ends(sweep)?;
    let extent = last - first;
    if extent == 0.0 || !extent.is_finite() {
        return Err(Refusal::invalid(WHAT, "an average needs a sweep over a finite, nonzero extent"));
    }
    check_lines(signal, sweep, values)?;
    let mean: f64 = sweep.windows(2).zip(values.windows(2)).map(|(at, value)| (at[1] - at[0]) / extent * (value[0] / 2.0 + value[1] / 2.0)).sum();
    // The weights add up to 1, so only rounding can carry the mean past the extremes.
    let (min, max) = extremes(values);
    Ok(mean.max(min).min(max))
}

fn rise_time(times: &[f64], values: &[f64], low_fraction: f64, high_fraction: f64) -> Result<f64> {
    if !(0.0 <= low_fraction && low_fraction < high_fraction && high_fraction <= 1.0) {
        return Err(Refusal::invalid(WHAT, "rise time fractions must satisfy 0 <= low < high <= 1"));
    }
    let (min, max) = extremes(values);
    let (low, high) = (interpolate(min, max, low_fraction), interpolate(min, max, high_fraction));
    if low >= high {
        return Err(Refusal::invalid(WHAT, "the signal is constant, or too flat to tell the two levels apart"));
    }
    let mut left_low = None;
    for (time, value) in times.windows(2).zip(values.windows(2)) {
        let passes = |level| interpolate(time[0], time[1], fraction(value[0], value[1], level));
        if value[0] <= low && value[1] > low {
            left_low = Some(passes(low));
        }
        if let Some(start) = left_low
            && value[0] < high
            && value[1] >= high
        {
            return duration(start, passes(high));
        }
    }
    Err(Refusal::invalid(WHAT, format!("the signal does not rise from {low} to {high}")))
}

fn find_crossing(set: &WaveformSet, sweep: &[f64], crossing: &Crossing, after: f64) -> Result<f64> {
    let Crossing { signal, level, edge } = crossing;
    if !level.is_finite() {
        return Err(Refusal::invalid(WHAT, format!("the level {level} is not finite")));
    }
    let (measured, values) = real_signal(set, signal, sweep)?;
    let found = first_crossing(sweep, values, *level, *edge, after);
    // Where a phase goes around, a level beyond both samples may have been crossed on the way, and one between them was not.
    // One that is the second sample was reached from the other side than the first sample is on.
    let last = found.map_or(sweep.len().saturating_sub(1), |(index, _)| index);
    for index in (0..last).filter(|index| sweep[index + 1] >= after) {
        let ends = [index, index + 1].map(|index| values[index]);
        if *level < ends[0].min(ends[1]) || *level > ends[0].max(ends[1]) || *level == ends[1] {
            check_line(measured, &sweep[index..], &ends)?;
        }
    }
    let (index, at) = found.ok_or_else(|| {
        let direction = match edge {
            Edge::Rising => "rise",
            Edge::Falling => "fall",
        };
        Refusal::invalid(WHAT, format!("{signal:?} does not {direction} through {level} at or after {after}"))
    })?;
    check_line(measured, &sweep[index..], &values[index..])?;
    Ok(at)
}

/// The first sweep value at or after `after` at which the signal arrives at `level` from the side
/// the edge names, with the index of the sample before it. A signal that starts at the level has not crossed it.
fn first_crossing(sweep: &[f64], values: &[f64], level: f64, edge: Edge, after: f64) -> Option<(usize, f64)> {
    sweep.windows(2).zip(values.windows(2)).enumerate().find_map(|(index, (at, value))| {
        let crosses = match edge {
            Edge::Rising => value[0] < level && value[1] >= level,
            Edge::Falling => value[0] > level && value[1] <= level,
        };
        let crossing = crosses.then(|| interpolate(at[0], at[1], fraction(value[0], value[1], level))).filter(|&crossing| crossing >= after);
        crossing.map(|crossing| (index, crossing))
    })
}

fn bandwidth(set: &WaveformSet, name: &str, frequencies: &[f64]) -> Result<f64> {
    let Values::Complex(values) = &find_signal(WHAT, set, name, frequencies.len())?.values else {
        return Err(Refusal::unsupported(WHAT, format!("the bandwidth of {name:?}: a real signal can be an amplitude, a power or decibels")));
    };
    let (lowest, _) = ends(frequencies)?;
    if lowest < 0.0 {
        return Err(Refusal::invalid(WHAT, format!("the sweep starts at the negative frequency {lowest}")));
    }
    let magnitudes: Vec<f64> = values.iter().map(|value| value.re.hypot(value.im)).collect();
    check_finite(WHAT, &format!("the magnitude of {name:?}"), &magnitudes)?;
    let reference = magnitudes[0];
    if reference == 0.0 {
        return Err(Refusal::invalid(WHAT, format!("the magnitude of {name:?} is zero at {lowest} Hz, the reference frequency")));
    }
    if extremes(&magnitudes).1 * FRAC_1_SQRT_2 > reference {
        let reason = format!("the bandwidth of {name:?}: its magnitude rises more than 3 dB above the value at {lowest} Hz");
        return Err(Refusal::unsupported(WHAT, reason));
    }
    let (_, result) = first_crossing(frequencies, &magnitudes, reference * FRAC_1_SQRT_2, Edge::Falling, lowest)
        .ok_or_else(|| Refusal::invalid(WHAT, format!("the magnitude of {name:?} does not fall by 3 dB inside the sweep")))?;
    if result < REFERENCE_MARGIN * lowest {
        let reason = format!("{name:?} falls by 3 dB at {result} Hz, less than a decade above the start of the sweep at {lowest} Hz");
        return Err(Refusal::unsupported(WHAT, reason));
    }
    Ok(result)
}

#[cfg(test)]
mod tests;
