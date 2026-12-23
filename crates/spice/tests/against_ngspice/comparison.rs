//! How far two results lie apart, as a part of what is allowed.

use std::fmt;

use siliconcraft_spice::{Source, SourceValue};
use siliconcraft_waveform::{Complex, Quantity, Signal, Sweep, Values, WaveformSet};

/// What a transient may differ by: a part of the largest magnitude of the signal, plus a fixed amount.
#[derive(Debug, Clone, Copy)]
pub struct Allowance {
    pub relative: f64,
    pub voltage: f64,
    pub current: f64,
    /// Instead of `relative`, for a signal that can jump.
    pub jumping: f64,
}

/// Where a signal of one result lies furthest from the other result.
#[derive(Debug, Clone)]
pub struct Distance {
    pub signal: String,
    /// The time or the frequency.
    pub at: f64,
    /// The real and imaginary part in both results.
    pub values: [[f64; 2]; 2],
    /// The distance divided by what is allowed: above 1 the results differ.
    pub part: f64,
}

impl fmt::Display for Distance {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let Self { signal, at, values: [a, b], part } = self;
        write!(f, "{signal} at {at:e}: {a:?} and {b:?}, {part:.3} times the allowed distance")
    }
}

/// The signals of two results in pairs. Both results must have the same ones.
fn pairs<'a>(a: &'a WaveformSet, b: &'a WaveformSet) -> Vec<[&'a Signal; 2]> {
    assert_eq!((&a.title, &a.analysis), (&b.title, &b.analysis));
    let names = |set: &WaveformSet| set.signals.iter().map(|signal| signal.name.clone()).collect::<Vec<_>>();
    assert_eq!(a.signals.len(), b.signals.len(), "{}: {:?} and {:?}", a.title, names(a), names(b));
    let other = |signal: &Signal| b.signals.iter().find(|other| other.name == signal.name && other.quantity == signal.quantity);
    a.signals.iter().map(|signal| [signal, other(signal).unwrap_or_else(|| panic!("{}: only one result has {}", a.title, signal.name))]).collect()
}

pub fn sweep(set: &WaveformSet) -> &[f64] {
    set.sweep.as_ref().map_or(&[0.0], |sweep| &sweep.values)
}

fn complex(signal: &Signal) -> Vec<[f64; 2]> {
    match &signal.values {
        Values::Real(values) => values.iter().map(|value| [*value, 0.0]).collect(),
        Values::Complex(values) => values.iter().map(|value| [value.re, value.im]).collect(),
    }
}

pub fn real(signal: &Signal) -> &[f64] {
    match &signal.values {
        Values::Real(values) => values,
        Values::Complex(_) => panic!("{} is complex", signal.name),
    }
}

fn magnitude([re, im]: [f64; 2]) -> f64 {
    re.hypot(im)
}

/// Operating points and AC analyses, sample by sample. `allowed` is a part of the larger value, and a part
/// of the largest voltage or current in the circuit at that frequency.
pub fn still(a: &WaveformSet, b: &WaveformSet, allowed: [f64; 2]) -> Vec<Distance> {
    let pairs = pairs(a, b);
    let size = |quantity: &Quantity, point: usize| {
        let signals = pairs.iter().filter(|[a, _]| a.quantity == *quantity);
        signals.map(|[_, b]| magnitude(complex(b)[point])).fold(0.0, f64::max)
    };
    let distance = |[a_signal, b_signal]: &[&Signal; 2]| {
        let [one, other] = [a_signal, b_signal].map(|signal| complex(signal));
        assert!(one.len() == other.len() && one.len() == sweep(a).len(), "{}: {} has {} samples", a.title, a_signal.name, one.len());
        let parts = one.iter().zip(&other).zip(sweep(a)).enumerate().map(|(point, ((x, y), at))| {
            let distance = magnitude([x[0] - y[0], x[1] - y[1]]);
            let allowed = allowed[0] * magnitude(*x).max(magnitude(*y)) + allowed[1] * size(&a_signal.quantity, point);
            let part = if distance == 0.0 { 0.0 } else { distance / allowed };
            Distance { signal: a_signal.name.clone(), at: *at, values: [*x, *y], part }
        });
        furthest(parts)
    };
    pairs.iter().map(distance).collect()
}

/// A NaN counts as the furthest.
fn furthest(distances: impl Iterator<Item = Distance>) -> Distance {
    let rank = |distance: &Distance| if distance.part.is_nan() { f64::INFINITY } else { distance.part };
    distances.max_by(|a, b| rank(a).total_cmp(&rank(b))).expect("at least one sample is compared")
}

/// Which samples of a transient are left out, by the signal, the time and the two samples of the other result
/// around it.
pub type Skip<'a> = &'a dyn Fn(&str, f64, [f64; 2]) -> bool;

/// Transients: how far the samples of `points` lie from the straight lines between the samples of `line`.
/// What `skip` leaves out may take up at most 2% of the time.
pub fn moving(line: &WaveformSet, points: &WaveformSet, allowance: Allowance, jumps: impl Fn(&str) -> bool, skip: Skip) -> Vec<Distance> {
    let (times, others) = (sweep(line), sweep(points));
    let [end, other_end] = [times, others].map(|times| times[times.len() - 1]);
    assert!((end - other_end).abs() <= 1e-12 * end, "{}: the runs end at {end:e} and {other_end:e} s", points.title);
    let distance = |[line_signal, points_signal]: [&Signal; 2]| {
        let name = &line_signal.name;
        let [line_values, values] = [line_signal, points_signal].map(real);
        let [peak, other_peak] = [line_values, values].map(|values| values.iter().fold(0.0, |peak: f64, value| peak.max(value.abs())));
        let relative = if jumps(name) { allowance.jumping } else { allowance.relative };
        let fixed = if line_signal.quantity == Quantity::Voltage { allowance.voltage } else { allowance.current };
        let allowed = relative * peak.min(other_peak) + fixed;
        let mut left_out = Vec::new();
        let mut compared = Vec::new();
        // The first sample of ngspice with `uic` is after its first step.
        for (&at, &value) in others.iter().zip(values).filter(|(at, _)| **at >= times[0]) {
            let next = times.partition_point(|time| *time <= at).clamp(1, times.len() - 1);
            let [from, to] = [times[next - 1], times[next]];
            if skip(name, at, [from, to]) {
                left_out.push([from, to]);
                continue;
            }
            let part = ((at - from) / (to - from)).min(1.0);
            let between = line_values[next - 1] + part * (line_values[next] - line_values[next - 1]);
            compared.push(Distance { signal: name.clone(), at, values: [[between, 0.0], [value, 0.0]], part: (between - value).abs() / allowed });
        }
        left_out.dedup();
        let left_out: f64 = left_out.iter().map(|[from, to]| to - from).sum();
        assert!(left_out <= 0.02 * end, "{}: {name} is not compared during {left_out:e} of {end:e} s", points.title);
        furthest(compared.into_iter())
    };
    pairs(line, points).into_iter().map(distance).collect()
}

/// The start, and the times at which the slope of a source changes, up to a stop time.
pub fn corners(sources: &[Source], stop: f64) -> Vec<f64> {
    let mut corners = vec![0.0];
    for source in sources {
        match &source.value {
            SourceValue::Dc(_) => {}
            SourceValue::Pulse { delay, rise, width, fall, period, .. } => {
                let mut start = *delay;
                while start <= stop {
                    corners.extend([start, start + rise, start + rise + width, start + rise + width + fall]);
                    start += period.unwrap_or(f64::INFINITY);
                }
            }
            SourceValue::PiecewiseLinear(points) => corners.extend(points.iter().map(|(time, _)| time)),
            SourceValue::Sine { delay, .. } => corners.push(*delay),
        }
    }
    corners
}

/// A voltage and a current that are 1 at five times or, if complex, frequencies.
fn ones(complex: bool) -> WaveformSet {
    let signal = |name: &str, quantity| {
        let values = if complex { Values::Complex(vec![Complex { re: 1.0, im: 0.0 }; 5]) } else { Values::Real(vec![1.0; 5]) };
        Signal { name: name.into(), quantity, attributes: Vec::new(), values }
    };
    let quantity = if complex { Quantity::Frequency } else { Quantity::Time };
    WaveformSet {
        title: "ones".into(),
        date: String::new(),
        analysis: "a test".into(),
        commands: Vec::new(),
        sweep: Some(Sweep { name: "sweep".into(), quantity, attributes: Vec::new(), values: vec![0.0, 1.0, 2.0, 3.0, 4.0] }),
        signals: vec![signal("v(a)", Quantity::Voltage), signal("i(v1)", Quantity::Current)],
    }
}

const ELEVEN_THOUSANDTHS: Allowance = Allowance { relative: 1e-2, voltage: 1e-3, current: 1e-3, jumping: 1.0 };

/// The planted faults move many samples of many signals. Here one sample of one signal is wrong in one of the results.
#[test]
fn one_wrong_sample_is_noticed() {
    for (off, wrong) in [(0.01, false), (0.012, true), (f64::NAN, true)] {
        for case in 0..60 {
            let (sample, signal, second, part) = (case % 5, case / 5 % 2, case / 10 % 2 == 1, case / 20);
            let [mut changed, right] = [ones(part > 0), ones(part > 0)];
            match (&mut changed.signals[signal].values, part) {
                (Values::Real(values), _) => values[sample] += off,
                (Values::Complex(values), 1) => values[sample].re += off,
                (Values::Complex(values), _) => values[sample].im += off,
            }
            let [a, b] = if second { [&right, &changed] } else { [&changed, &right] };
            let found = if part > 0 { still(a, b, [1e-2, 1e-3]) } else { moving(a, b, ELEVEN_THOUSANDTHS, |_| false, &|_, _, _| false) };
            let noticed: Vec<_> = found.iter().map(|distance| distance.part.is_nan() || distance.part > 1.0).collect();
            assert_eq!(noticed, [wrong && signal == 0, wrong && signal == 1], "{off} in case {case}: {found:?}");
        }
    }
}

#[test]
#[should_panic(expected = r#"["v(a)"] and ["v(a)", "i(v1)"]"#)]
fn a_signal_of_one_result_only_is_a_mistake() {
    let mut less = ones(false);
    less.signals.pop();
    moving(&less, &ones(false), ELEVEN_THOUSANDTHS, |_| false, &|_, _, _| false);
}

#[test]
#[should_panic(expected = "v(a) is not compared during 1e0 of 4e0 s")]
fn a_quarter_of_the_time_cannot_be_left_out() {
    moving(&ones(false), &ones(false), ELEVEN_THOUSANDTHS, |_| false, &|_, at, _| at == 2.0);
}
