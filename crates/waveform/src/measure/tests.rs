use std::f64::consts::PI;

use proptest::prelude::*;

use super::*;
use crate::{Complex, Signal, Sweep};

fn set(quantity: Quantity, sweep: &[f64], signals: &[(&str, &[f64])]) -> WaveformSet {
    let signals = signals
        .iter()
        .map(|&(name, values)| Signal {
            name: name.into(),
            quantity: Quantity::Voltage,
            attributes: Vec::new(),
            values: Values::Real(values.to_vec()),
        })
        .collect();
    WaveformSet {
        sweep: Some(Sweep { name: "sweep".into(), quantity, attributes: Vec::new(), values: sweep.to_vec() }),
        signals,
        ..WaveformSet::default()
    }
}

fn transient(times: &[f64], values: &[f64]) -> WaveformSet {
    set(Quantity::Time, times, &[("v", values)])
}

fn response(frequencies: &[f64], values: Vec<Complex>) -> WaveformSet {
    let mut set = set(Quantity::Frequency, frequencies, &[("v", &[])]);
    set.signals[0].values = Values::Complex(values);
    set
}

fn value_at(at: f64) -> Measurement {
    Measurement::ValueAt { signal: "v".into(), at }
}

fn rise(low_fraction: f64, high_fraction: f64) -> Measurement {
    Measurement::RiseTime { signal: "v".into(), low_fraction, high_fraction }
}

fn crossing(signal: &str, level: f64, edge: Edge) -> Crossing {
    Crossing { signal: signal.into(), level, edge }
}

fn bandwidth() -> Measurement {
    Measurement::Bandwidth3Db { signal: "v".into() }
}

fn reason(set: &WaveformSet, measurement: &Measurement) -> String {
    measure(set, measurement).expect_err("the measurement must be refused").to_string()
}

fn expect_near(actual: f64, expected: f64, relative: f64) {
    assert!((actual - expected).abs() <= relative * expected.abs(), "{actual} is not {expected}");
}

#[test]
fn values_extremes_and_average_follow_the_samples() -> Result<()> {
    let up = transient(&[0.0, 1.0, 2.0, 10.0], &[0.0, 4.0, -2.0, -2.0]);
    let down = set(Quantity::Voltage, &[10.0, 2.0, 1.0, 0.0], &[("v", &[-2.0, -2.0, 4.0, 0.0])]);
    for set in [up, down] {
        for (at, expected) in [(0.0, 0.0), (0.25, 1.0), (1.0, 4.0), (1.5, 1.0), (9.0, -2.0), (10.0, -2.0)] {
            assert_eq!(measure(&set, &value_at(at))?, expected, "{at}");
        }
        assert_eq!(measure(&set, &Measurement::Min { signal: "v".into() })?, -2.0);
        assert_eq!(measure(&set, &Measurement::Max { signal: "v".into() })?, 4.0);
        // Areas 2, 1 and -16 over an extent of 10. The plain mean of the samples would be 0.
        expect_near(measure(&set, &Measurement::Average { signal: "v".into() })?, -1.3, 1e-15);
        for outside in [-0.1, 10.1, f64::NAN, f64::INFINITY] {
            assert!(reason(&set, &value_at(outside)).contains("outside the sweep"), "{outside}");
        }
    }
    let one = transient(&[3.0], &[7.0]);
    assert_eq!(measure(&one, &value_at(3.0))?, 7.0);
    assert!(reason(&one, &Measurement::Average { signal: "v".into() }).contains("nonzero extent"));
    // A constant keeps its exact value, and huge samples do not overflow.
    let times: Vec<f64> = (0..100).map(|index| f64::from(index) * 0.1).collect();
    assert_eq!(measure(&transient(&times, &[0.1; 100]), &Measurement::Average { signal: "v".into() })?, 0.1);
    let huge = transient(&[0.0, 1.0, 2.0], &[f64::MAX; 3]);
    assert_eq!(measure(&huge, &Measurement::Average { signal: "v".into() })?, f64::MAX);
    Ok(())
}

/// ngspice adds up the steps of a sweep, so one from 0 to 1.8 V by 0.1 mV ends a little below 1.8 V. The value there
/// can still be asked for.
#[test]
fn an_end_of_a_sweep_that_was_added_up_has_a_value() -> Result<()> {
    let mut points = vec![0.0_f64];
    for index in 0..18_000 {
        points.push(points[index] + 1e-4);
    }
    // As ngspice 42 writes it.
    assert_eq!(points.last(), Some(&1.7999999999998182));
    let mut samples: Vec<f64> = points.iter().map(|point| 2.0 - point).collect();
    let up = set(Quantity::Voltage, &points, &[("v", &samples)]);
    assert_eq!(measure(&up, &value_at(1.8))?, samples[18_000]);
    assert!(reason(&up, &value_at(1.8 + 1e-6)).contains("outside the sweep"), "a hundredth of a step is not rounding");
    points.reverse();
    samples.reverse();
    let down = set(Quantity::Voltage, &points, &[("v", &samples)]);
    assert_eq!(measure(&down, &value_at(1.8))?, samples[0]);
    assert!(reason(&down, &value_at(-1e-6)).contains("outside the sweep"));

    // The last time of a transient to 3.3 us by 0.1 us.
    let end = transient(&[0.0, 1e-6, 3.2999999999999997e-6], &[0.0, 1.0, 2.0]);
    assert_eq!(measure(&end, &value_at(3.3e-6))?, 2.0);
    assert!(reason(&end, &value_at(3.3001e-6)).contains("outside the sweep"));
    let widest = transient(&[-f64::MAX, f64::MAX], &[1.0, 2.0]);
    assert!(reason(&widest, &value_at(f64::INFINITY)).contains("outside the sweep"));
    Ok(())
}

#[test]
fn rise_time_spans_the_first_complete_transition() -> Result<()> {
    // A glitch to 3, back to 1 and then the real edge, followed by a second edge.
    let glitch = transient(&[0.0, 1.0, 2.0, 12.0, 13.0, 14.0], &[0.0, 3.0, 0.0, 10.0, 0.0, 10.0]);
    expect_near(measure(&glitch, &rise(0.1, 0.9))?, 8.0, 1e-12);
    expect_near(measure(&glitch, &rise(0.0, 1.0))?, 10.0, 1e-12);
    // Both levels inside one step, and a fall before the first rise.
    let step = transient(&[0.0, 5.0, 6.0, 8.0], &[4.0, 0.0, 0.0, 4.0]);
    expect_near(measure(&step, &rise(0.25, 0.75))?, 1.0, 1e-12);
    // From the full low level the clock starts when the signal leaves it.
    expect_near(measure(&step, &rise(0.0, 0.5))?, 1.0, 1e-12);
    // An RC step rises from 10% to 90% in ln(9) time constants.
    let times: Vec<f64> = (0..=20_000).map(|index| f64::from(index) * 1e-3).collect();
    let charge: Vec<f64> = times.iter().map(|time| 1.0 - (-time).exp()).collect();
    expect_near(measure(&transient(&times, &charge), &rise(0.1, 0.9))?, 9_f64.ln(), 1e-6);

    assert!(reason(&transient(&[0.0, 1.0], &[2.0, 2.0]), &rise(0.1, 0.9)).contains("constant"));
    assert!(reason(&transient(&[0.0, 1.0], &[2.0, 0.0]), &rise(0.1, 0.9)).contains("does not rise"));
    assert!(reason(&transient(&[0.0, 1.0, 2.0], &[2.0, 0.0, 1.0]), &rise(0.1, 0.9)).contains("does not rise"));
    for (low, high) in [(0.9, 0.1), (0.5, 0.5), (-0.1, 0.9), (0.1, 1.1), (f64::NAN, 0.9), (0.1, f64::NAN)] {
        assert!(reason(&step, &rise(low, high)).contains("fractions"), "{low} {high}");
    }
    Ok(())
}

#[test]
fn delay_pairs_the_first_crossings_and_refuses_ambiguous_ones() -> Result<()> {
    let times = [0.0, 1.0, 2.0, 3.0, 4.0, 5.0, 6.0, 7.0, 8.0];
    let input = [0.0, 0.0, 2.0, 2.0, 2.0, 0.0, 0.0, 2.0, 2.0];
    let output = [2.0, 2.0, 2.0, 0.0, 0.0, 0.0, 2.0, 2.0, 0.0];
    let set = set(Quantity::Time, &times, &[("in", &input), ("out", &output)]);
    let delay = |from: Edge, to: Edge, after| Measurement::Delay { from: crossing("in", 1.0, from), to: crossing("out", 1.0, to), after };
    assert_eq!(measure(&set, &delay(Edge::Rising, Edge::Falling, None))?, 1.0);
    assert_eq!(measure(&set, &delay(Edge::Falling, Edge::Rising, None))?, 1.0);
    assert_eq!(measure(&set, &delay(Edge::Rising, Edge::Falling, Some(1.5)))?, 1.0, "a crossing at `after` counts");
    assert_eq!(measure(&set, &delay(Edge::Rising, Edge::Falling, Some(3.0)))?, 1.0, "the second pair");
    // The output falls at 2.5, before the input does at 4.5. The next edge is not the answer.
    let ambiguous = delay(Edge::Falling, Edge::Falling, None);
    assert!(matches!(measure(&set, &ambiguous), Err(Refusal::Unsupported { .. })));
    assert_eq!(measure(&set, &delay(Edge::Falling, Edge::Falling, Some(3.0)))?, 3.0);
    let itself = Measurement::Delay { from: crossing("in", 1.0, Edge::Rising), to: crossing("in", 1.0, Edge::Rising), after: None };
    assert_eq!(measure(&set, &itself)?, 0.0, "two crossings at the same time are in order");
    assert!(reason(&set, &delay(Edge::Rising, Edge::Rising, Some(7.0))).contains("\"in\" does not rise through 1 at or after 7"));
    for after in [-1.0, 8.5, f64::NAN] {
        assert!(reason(&set, &delay(Edge::Rising, Edge::Falling, Some(after))).contains("outside the sweep"), "{after}");
    }
    let nan = Measurement::Delay { from: crossing("in", f64::NAN, Edge::Rising), to: crossing("out", 1.0, Edge::Falling), after: None };
    assert!(reason(&set, &nan).contains("not finite"));
    Ok(())
}

#[test]
fn a_crossing_is_a_point_of_any_increasing_sweep() -> Result<()> {
    // The transfer curve of an inverter, over its input voltage.
    let curve = set(Quantity::Voltage, &[0.0, 0.8, 1.0, 1.8], &[("v", &[1.8, 1.6, 0.0, 0.0]), ("w", &[0.0, 2.0, 0.0, 2.0])]);
    let point = |signal: &str, level, edge, after| Measurement::Crossing { crossing: crossing(signal, level, edge), after };
    expect_near(measure(&curve, &point("v", 0.8, Edge::Falling, None))?, 0.9, 1e-15);
    assert_eq!(measure(&curve, &point("v", 1.6, Edge::Falling, Some(0.8)))?, 0.8, "a crossing at `after` counts");
    expect_near(measure(&curve, &point("w", 1.0, Edge::Rising, None))?, 0.4, 1e-15);
    expect_near(measure(&curve, &point("w", 1.0, Edge::Rising, Some(0.5)))?, 1.4, 1e-15);
    assert!(reason(&curve, &point("v", 0.8, Edge::Rising, None)).contains("\"v\" does not rise through 0.8 at or after 0"));
    assert!(reason(&curve, &point("v", 0.8, Edge::Falling, Some(0.95))).contains("does not fall through 0.8 at or after 0.95"));
    assert!(reason(&curve, &point("v", f64::NAN, Edge::Falling, None)).contains("not finite"));
    for after in [-0.1, 1.9, f64::NAN] {
        assert!(reason(&curve, &point("v", 0.8, Edge::Falling, Some(after))).contains("outside the sweep"), "{after}");
    }
    let down = set(Quantity::Voltage, &[1.0, 0.0], &[("v", &[0.0, 1.0])]);
    assert!(reason(&down, &point("v", 0.5, Edge::Rising, None)).contains("increasing sweep"));
    let complex = response(&[0.0, 1.0], vec![Complex::default(); 2]);
    assert!(matches!(measure(&complex, &point("v", 0.5, Edge::Rising, None)), Err(Refusal::Unsupported { .. })));
    Ok(())
}

#[test]
fn an_operating_point_has_one_value_and_no_other_measurement() -> Result<()> {
    let value = |signal: &str| Measurement::Value { signal: signal.into() };
    let point = WaveformSet { sweep: None, ..set(Quantity::Voltage, &[], &[("v", &[0.9]), ("w", &[1.0, 2.0]), ("n", &[f64::NAN])]) };
    assert_eq!(measure(&point, &value("v"))?, 0.9);
    assert_eq!(value("v").unit(&point).as_deref(), Some("V"));
    assert!(reason(&point, &value("w")).contains("has 2 samples for 1 sweep points"));
    assert!(reason(&point, &value("n")).contains("is NaN"));
    assert!(reason(&point, &value("x")).contains("no signal \"x\""));
    assert!(reason(&point, &value_at(0.0)).contains("no sweep"));
    assert!(reason(&transient(&[0.0], &[0.9]), &value("v")).contains("for each point of \"sweep\""));
    Ok(())
}

#[test]
fn a_result_has_the_unit_of_what_it_measures() {
    let mut curve = set(Quantity::Current, &[0.0, 1.0], &[("v", &[0.0, 1.0]), ("n", &[0.0, 1.0])]);
    curve.signals[1].quantity = Quantity::Other("notype".into());
    let max = |signal: &str| Measurement::Max { signal: signal.into() };
    let point = Measurement::Crossing { crossing: crossing("v", 0.5, Edge::Rising), after: None };
    let delay = Measurement::Delay { from: crossing("v", 0.5, Edge::Rising), to: crossing("v", 0.5, Edge::Rising), after: None };
    let units = [value_at(0.0), max("v"), max("n"), max("none"), point.clone(), rise(0.1, 0.9), delay, bandwidth()];
    assert_eq!(
        units.map(|measurement| measurement.unit(&curve)).each_ref().map(Option::as_deref),
        [Some("V"), Some("V"), None, None, Some("A"), Some("s"), Some("s"), Some("Hz")]
    );
    curve.sweep = None;
    assert_eq!(point.unit(&curve), None);
}

#[test]
fn a_duration_never_overflows_into_an_infinity() {
    let set = transient(&[-f64::MAX, 0.0, f64::MAX], &[0.0, 1.0, 2.0]);
    let delay = Measurement::Delay { from: crossing("v", 0.1, Edge::Rising), to: crossing("v", 2.0, Edge::Rising), after: None };
    for measurement in [rise(0.0, 1.0), delay] {
        assert!(reason(&set, &measurement).contains("beyond the finite range"), "{measurement:?}");
    }
}

/// Starting at the level is not a crossing. Touching it is, at the first touch.
#[test]
fn crossings_arrive_from_the_named_side() {
    let times = [0.0, 1.0, 2.0, 3.0, 4.0];
    let first = |values: &[f64], edge| first_crossing(&times, values, 1.0, edge, 0.0);
    assert_eq!(first(&[1.0, 2.0, 0.0, 1.0, 1.0], Edge::Rising), Some((2, 3.0)));
    assert_eq!(first(&[1.0, 0.0, 2.0, 1.0, 0.0], Edge::Falling), Some((2, 3.0)));
    assert_eq!(first(&[1.0, 1.0, 2.0, 2.0, 2.0], Edge::Rising), None);
    assert_eq!(first(&[2.0, 2.0, 2.0, 2.0, 1.5], Edge::Falling), None);
    assert_eq!(first_crossing(&[0.0, 1.0], &[-f64::MAX, f64::MAX], 0.0, Edge::Rising, 0.0), Some((0, 0.5)));
}

fn phase(path: &[f64]) -> WaveformSet {
    let wrapped: Vec<f64> = path.iter().map(|degrees| 180.0 - (180.0 - degrees).rem_euclid(360.0)).collect();
    let mut set = set(Quantity::Frequency, &(1..=path.len()).map(|index| index as f64).collect::<Vec<_>>(), &[("ph", &wrapped)]);
    set.signals[0].quantity = Quantity::WrappedPhase;
    set
}

/// A phase that rises through 180 arrives at -100 from below, although the sample before is at 100.
#[test]
fn a_phase_that_goes_around_can_arrive_at_a_sample() {
    let crossing = |set: &WaveformSet, level, edge, after| measure(set, &Measurement::Crossing { crossing: crossing("ph", level, edge), after });
    let refused = |answer: Result<f64>| answer.expect_err("the phase goes around").to_string();
    let rising = phase(&[-50.0, 100.0, 260.0, 220.0, 370.0]);
    assert!(refused(crossing(&rising, -100.0, Edge::Rising, None)).contains("jumps by 200 degrees between 2 and 3"), "not the one after 4");
    assert!((crossing(&rising, -100.0, Edge::Rising, Some(3.5)).unwrap() - (4.0 + 40.0 / 150.0)).abs() < 1e-12);
    let falling = phase(&[-170.0, -190.0, -210.0]);
    assert!(refused(crossing(&falling, 170.0, Edge::Falling, None)).contains("jumps by 340 degrees between 1 and 2"));
    assert_eq!(crossing(&falling, 160.0, Edge::Falling, None), Ok(2.5));
}

/// This phase only falls. Its samples are -170, 170, 150 and 130, and the first step looks like a rise.
#[test]
fn a_phase_that_goes_around_does_not_rise() {
    let mut set = phase(&[-170.0, -190.0, -210.0, -230.0]);
    set.sweep.as_mut().unwrap().quantity = Quantity::Time;
    let rise = |set: &WaveformSet| measure(set, &Measurement::RiseTime { signal: "ph".into(), low_fraction: 0.1, high_fraction: 0.9 });
    assert!(rise(&set).unwrap_err().to_string().contains("the phase \"ph\" jumps by 340 degrees between 1 and 2"));
    let mut rising = phase(&[0.0, 100.0]);
    rising.sweep.as_mut().unwrap().quantity = Quantity::Time;
    assert!((rise(&rising).unwrap() - 0.8).abs() < 1e-12);
}

/// `points` per decade from 1 Hz over `decades`.
fn decades(points: i32, decades: i32) -> Vec<f64> {
    (0..=points * decades).map(|index| 10_f64.powf(f64::from(index) / f64::from(points))).collect()
}

fn one_pole(frequencies: &[f64], gain: f64, corner: f64) -> Vec<Complex> {
    frequencies
        .iter()
        .map(|frequency| {
            let ratio = frequency / corner;
            let scale = gain / (1.0 + ratio * ratio);
            Complex { re: scale, im: -scale * ratio }
        })
        .collect()
}

#[test]
fn bandwidth_is_the_half_power_frequency_of_a_low_pass() -> Result<()> {
    let corner = 1.0 / (2.0 * PI * 1e3 * 1e-9);
    let frequencies = decades(100, 8);
    expect_near(measure(&response(&frequencies, one_pole(&frequencies, -40.0, corner)), &bandwidth())?, corner, 1e-4);
    // Exactly half the power at a sample.
    let flat = response(&[0.0, 1.0, 2.0], [2.0, 2.0, 0.0].map(|re| Complex { re, im: 0.0 }).to_vec());
    expect_near(measure(&flat, &bandwidth())?, 2.0 - FRAC_1_SQRT_2, 1e-15);
    // A peak just below 3 dB is still a low-pass response. One just above it is not.
    let peaked = |peak| response(&[0.0, 1.0, 2.0], [1.0, peak, 0.0].map(|re| Complex { re, im: 0.0 }).to_vec());
    expect_near(measure(&peaked(1.41), &bandwidth())?, 2.0 - FRAC_1_SQRT_2 / 1.41, 1e-15);
    assert!(reason(&peaked(1.42), &bandwidth()).contains("rises more than 3 dB above"));
    // The sweep has to start a decade below the result, and no lower. Its first sample is the reference.
    let started = |corner| response(&frequencies, one_pole(&frequencies, 1.0, corner));
    expect_near(measure(&started(11.0), &bandwidth())?, 11.0 * (1.0 + 2.0 / 121.0_f64).sqrt(), 1e-4);
    assert!(reason(&started(9.0), &bandwidth()).contains("less than a decade"));
    Ok(())
}

#[test]
fn bandwidth_refuses_a_response_without_a_low_frequency_reference() {
    let frequencies = decades(20, 6);
    // A band-pass is far below its peak at the start of the sweep.
    let band: Vec<Complex> = one_pole(&frequencies, 1.0, 1e4)
        .into_iter()
        .zip(&frequencies)
        .map(|(low, frequency)| {
            let high = frequency / 100.0 / (1.0 + frequency / 100.0);
            Complex { re: low.re * high, im: low.im * high }
        })
        .collect();
    assert!(reason(&response(&frequencies, band), &bandwidth()).contains("rises more than 3 dB above"));
    // A sweep that starts at the corner, or beyond it, would name a frequency that is too high.
    for corner in [0.1, 1.0, 5.0] {
        assert!(reason(&response(&frequencies, one_pole(&frequencies, 1.0, corner)), &bandwidth()).contains("less than a decade"), "{corner}");
    }
    assert!(reason(&response(&frequencies, one_pole(&frequencies, 1.0, 1e7)), &bandwidth()).contains("does not fall by 3 dB"));
    assert!(reason(&response(&[0.0, 1.0], vec![Complex::default(); 2]), &bandwidth()).contains("is zero at 0 Hz"));
    assert!(reason(&response(&[-1.0, 1.0], one_pole(&[-1.0, 1.0], 1.0, 1.0)), &bandwidth()).contains("negative frequency"));
    let huge = Complex { re: f64::MAX, im: f64::MAX };
    assert!(reason(&response(&[0.0, 1.0], vec![huge; 2]), &bandwidth()).contains("the magnitude of \"v\" is inf"));
    let half = [Complex::default(), Complex { re: 1.0, im: f64::NAN }];
    assert!(reason(&response(&[0.0, 1.0], half.to_vec()), &bandwidth()).contains("signal \"v\" is not finite at point 1"));
    let decibels = set(Quantity::Frequency, &[0.0, 1.0], &[("v", &[0.0, -20.0])]);
    assert!(matches!(measure(&decibels, &bandwidth()), Err(Refusal::Unsupported { .. })));
}

#[test]
fn refuses_sets_that_cannot_be_measured() {
    let max = Measurement::Max { signal: "v".into() };
    let good = transient(&[0.0, 1.0], &[1.0, 2.0]);
    for (sweep, values, expected) in [
        (&[][..], &[][..], "the sweep has no points"),
        (&[0.0, 1.0, 1.0], &[0.0; 3], "not strictly monotonic"),
        (&[0.0, 2.0, 1.0], &[0.0; 3], "not strictly monotonic"),
        (&[0.0, f64::NAN], &[0.0; 2], "the sweep is NaN at point 1"),
        (&[0.0, 1.0], &[0.0, f64::NAN], "signal \"v\" is NaN at point 1"),
        (&[0.0, 1.0], &[f64::NEG_INFINITY, 0.0], "signal \"v\" is -inf at point 0"),
        (&[0.0, 1.0], &[0.0], "signal \"v\" has 1 samples for 2 sweep points"),
    ] {
        for measurement in [&max, &value_at(0.0), &Measurement::Average { signal: "v".into() }, &rise(0.1, 0.9)] {
            assert!(reason(&transient(sweep, values), measurement).contains(expected), "{sweep:?} {values:?} {measurement:?}");
        }
    }
    assert!(reason(&good, &Measurement::Min { signal: "V".into() }).contains("there is no signal \"V\""));
    let mut twice = good.clone();
    twice.signals.push(twice.signals[0].clone());
    assert!(reason(&twice, &max).contains("more than one signal"));
    assert!(reason(&WaveformSet { sweep: None, ..good.clone() }, &max).contains("no sweep"));
    let complex = response(&[0.0, 1.0], vec![Complex::default(); 2]);
    assert!(matches!(measure(&complex, &max), Err(Refusal::Unsupported { .. })));
    // Time and frequency measurements need such a sweep, running forwards.
    assert!(reason(&set(Quantity::Voltage, &[0.0, 1.0], &[("v", &[0.0, 1.0])]), &rise(0.1, 0.9)).contains("a sweep over time, not voltage"));
    assert!(reason(&transient(&[1.0, 0.0], &[0.0, 1.0]), &rise(0.1, 0.9)).contains("increasing sweep"));
    assert!(reason(&good, &bandwidth()).contains("a sweep over frequency, not time"));
}

/// Twice every number from 1 to 18 divides this step, so an integer signal within -9..=9 passes
/// every half-integer level at an integer time.
const STEP: i64 = 2 * 12_252_240;

/// The waveform at its samples and at every passage of the doubled levels, as (time, doubled value).
fn exact_events(values: &[i64], levels: &[i64]) -> Vec<(i64, i64)> {
    let mut events: Vec<(i64, i64)> = values.iter().enumerate().map(|(index, value)| (index as i64 * STEP, 2 * value)).collect();
    for (index, pair) in values.windows(2).enumerate() {
        for &level in levels {
            let (from, to) = (2 * pair[0], 2 * pair[1]);
            if (from < level) != (to < level) {
                events.push((index as i64 * STEP + STEP / (to - from).abs() * (level - from).abs(), level));
            }
        }
    }
    events.sort_unstable();
    events
}

proptest! {
    #[test]
    fn averages_and_values_match_exact_fractions(
        samples in prop::collection::vec((1_i64..100, -1000_i64..1000), 2..40),
        probe in any::<prop::sample::Index>(),
    ) {
        let mut at = 0;
        let times: Vec<i64> = samples.iter().map(|(step, _)| { at += step; at }).collect();
        let values: Vec<i64> = samples.iter().map(|(_, value)| *value).collect();
        let set = transient(&times.iter().map(|&at| at as f64).collect::<Vec<_>>(), &values.iter().map(|&value| value as f64).collect::<Vec<_>>());
        let doubled_area: i64 = times.windows(2).zip(values.windows(2)).map(|(at, value)| (at[1] - at[0]) * (value[0] + value[1])).sum();
        let mean = doubled_area as f64 / (2 * (times[times.len() - 1] - times[0])) as f64;
        let average = measure(&set, &Measurement::Average { signal: "v".into() })?;
        prop_assert!((average - mean).abs() < 1e-10, "{average} is not {mean}");

        let at = times[0] + probe.index((times[times.len() - 1] - times[0] + 1) as usize) as i64;
        let next = times.iter().position(|&time| time >= at).expect("inside the sweep").max(1);
        let (from, to) = (next - 1, next);
        let exact = values[from] as f64 + ((values[to] - values[from]) * (at - times[from])) as f64 / (times[to] - times[from]) as f64;
        prop_assert!((measure(&set, &value_at(at as f64))? - exact).abs() < 1e-10);
    }

    #[test]
    fn rise_times_and_delays_match_their_definitions(
        a in prop::collection::vec(-9_i64..=9, 2..12),
        b in prop::collection::vec(-9_i64..=9, 12),
        cut in any::<(prop::sample::Index, prop::sample::Index)>(),
        level in -9_i64..9,
        rising in any::<(bool, bool)>(),
    ) {
        let floats = |values: &[i64]| values.iter().map(|&value| value as f64).collect::<Vec<_>>();
        let times: Vec<f64> = (0..a.len()).map(|index| (index as i64 * STEP) as f64).collect();
        let b = &b[..a.len()];
        let set = set(Quantity::Time, &times, &[("v", &floats(&a)), ("w", &floats(b))]);
        let near = |actual: Result<f64>, exact: Option<i64>| match (actual, exact) {
            (Ok(actual), Some(exact)) => (actual - exact as f64).abs() < 1e-3,
            (Err(Refusal::Invalid { .. }), None) => true,
            _ => false,
        };

        let (min, max) = (a.iter().copied().min().unwrap_or(0), a.iter().copied().max().unwrap_or(0));
        if max - min >= 2 {
            // Two different half-integer levels between the extremes.
            let steps = (max - min) as usize;
            let (first, second) = (cut.0.index(steps) as i64, cut.1.index(steps - 1) as i64);
            let second = if second >= first { second + 1 } else { second };
            let (low, high) = (2 * (min + first.min(second)) + 1, 2 * (min + first.max(second)) + 1);
            let events = exact_events(&a, &[low, high]);
            let end = (0..events.len()).find(|&index| events[index].1 >= high && events[..index].iter().any(|event| event.1 <= low));
            let exact = end.and_then(|end| Some(events[end].0 - events[..end].iter().rev().find(|event| event.1 <= low)?.0));
            let fraction = |level: i64| (level - 2 * min) as f64 / (2 * (max - min)) as f64;
            let measured = measure(&set, &rise(fraction(low), fraction(high)));
            prop_assert!(near(measured.clone(), exact), "{measured:?} is not {exact:?}");
        }

        let doubled = 2 * level + 1;
        let first = |values: &[i64], rising: bool| {
            let events = exact_events(values, &[doubled]);
            events.windows(2).find(|pair| if rising { pair[0].1 < doubled && pair[1].1 >= doubled } else { pair[0].1 > doubled && pair[1].1 <= doubled }).map(|pair| pair[1].0)
        };
        let edge = |rising| if rising { Edge::Rising } else { Edge::Falling };
        let level = doubled as f64 / 2.0;
        let delay = Measurement::Delay { from: crossing("v", level, edge(rising.0)), to: crossing("w", level, edge(rising.1)), after: None };
        let measured = measure(&set, &delay);
        match (first(&a, rising.0), first(b, rising.1)) {
            (Some(start), Some(end)) if end < start => prop_assert!(matches!(measured, Err(Refusal::Unsupported { .. })), "{measured:?}"),
            (start, end) => {
                let exact = start.and_then(|start| Some(end? - start));
                prop_assert!(near(measured.clone(), exact), "{measured:?} is not {exact:?}");
            }
        }
    }

    /// Against the turns of the phase itself, a crossing of the wrapped one is found where it is, or refused.
    #[test]
    fn a_wrapped_phase_is_crossed_where_it_turns_or_the_measurement_is_refused(
        steps in prop::collection::vec(-17_i32..=17, 2..8),
        level in -17_i32..=17,
        rising in any::<bool>(),
        after in prop::option::of(0.0..1.0_f64),
    ) {
        let path: Vec<f64> = steps.iter().scan(0, |at, step| { *at += step; Some(f64::from(*at * 10)) }).collect();
        let (set, level) = (phase(&path), f64::from(level * 10));
        let after = after.map(|part| 1.0 + part * (path.len() - 1) as f64);
        let turns = |from: f64, to: f64| {
            // The level is there once in each turn, and one step is less than half of a turn.
            let first = (from.min(to) / 360.0).floor() as i32 - 1;
            (first..first + 4).map(|turn| level + 360.0 * f64::from(turn)).find(|&at| if rising { from < at && at <= to } else { to <= at && at < from })
        };
        let exact = path.windows(2).enumerate().find_map(|(index, ends)| {
            let at = index as f64 + 1.0 + (turns(ends[0], ends[1])? - ends[0]) / (ends[1] - ends[0]);
            (at >= after.unwrap_or(1.0)).then_some(at)
        });
        let edge = if rising { Edge::Rising } else { Edge::Falling };
        match (measure(&set, &Measurement::Crossing { crossing: crossing("ph", level, edge), after }), exact) {
            (Err(Refusal::Unsupported { .. }), _) | (Err(Refusal::Invalid { .. }), None) => {}
            (Ok(measured), Some(exact)) => prop_assert!((measured - exact).abs() < 1e-9, "{measured} is not {exact} in {path:?}"),
            (measured, exact) => prop_assert!(false, "{measured:?} is not {exact:?} in {path:?}"),
        }
    }
}
