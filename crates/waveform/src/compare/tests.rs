use proptest::prelude::*;

use super::*;
use crate::Sweep;

const EXACT: Tolerance = Tolerance { absolute: 0.0, relative: 0.0 };

fn signal(name: &str, values: &[f64]) -> Signal {
    Signal { name: name.into(), quantity: Quantity::Voltage, attributes: Vec::new(), values: Values::Real(values.to_vec()) }
}

fn run(times: &[f64], signals: Vec<Signal>) -> WaveformSet {
    let sweep = Sweep { name: "time".into(), quantity: Quantity::Time, attributes: Vec::new(), values: times.to_vec() };
    WaveformSet { sweep: Some(sweep), signals, ..WaveformSet::default() }
}

fn real(re: f64) -> Complex {
    Complex { re, im: 0.0 }
}

fn absolute(absolute: f64) -> Tolerance {
    Tolerance { absolute, relative: 0.0 }
}

fn relative(relative: f64) -> Tolerance {
    Tolerance { absolute: 0.0, relative }
}

fn reason(a: &WaveformSet, b: &WaveformSet, tolerance: Tolerance) -> String {
    compare(a, b, tolerance).expect_err("the comparison must be refused").to_string()
}

#[test]
fn equal_runs_and_descriptions_do_not_differ() -> Result<()> {
    let a = run(&[0.0, 1.0, 3.0], vec![signal("x", &[0.1, 0.2, 0.3]), signal("y", &[1.0, f64::MAX, -f64::MAX])]);
    assert_eq!(compare(&a, &a, EXACT)?, []);
    let mut b = WaveformSet { title: "other".into(), date: "later".into(), commands: vec!["version 1".into()], ..a.clone() };
    b.signals.reverse();
    assert_eq!(compare(&a, &b, EXACT)?, [], "order and descriptions do not matter");
    let mut backwards = a.clone();
    if let Some(sweep) = &mut backwards.sweep {
        sweep.values.reverse();
    }
    for signal in &mut backwards.signals {
        if let Values::Real(values) = &mut signal.values {
            values.reverse();
        }
    }
    assert_eq!(compare(&a, &backwards, EXACT)?, [], "a sweep may run the other way");
    Ok(())
}

#[test]
fn reports_the_worst_point_on_either_sweep() -> Result<()> {
    // `b` has a spike at 1.5, where `a` has no sample.
    let a = run(&[0.0, 1.0, 2.0], vec![signal("x", &[0.0, 2.0, 4.0])]);
    let b = run(&[0.0, 1.5, 2.0], vec![signal("x", &[0.0, 5.0, 4.0])]);
    let expected = Difference::Values { signal: "x".into(), at: Some(1.5), a: real(3.0), b: real(5.0), deviation: 2.0, allowed: 0.5 };
    assert_eq!(compare(&a, &b, absolute(0.5))?, [expected]);
    assert_eq!(compare(&a, &b, absolute(2.0))?, []);
    let swapped = compare(&b, &a, absolute(1.0))?;
    assert!(matches!(&swapped[..], [Difference::Values { at: Some(1.5), a: Complex { re: 5.0, .. }, .. }]), "{swapped:?}");
    Ok(())
}

#[test]
fn tolerances_are_the_larger_of_absolute_and_relative() -> Result<()> {
    let a = run(&[0.0, 1.0], vec![signal("x", &[0.0, 100.0])]);
    let b = run(&[0.0, 1.0], vec![signal("x", &[0.001, 101.0])]);
    let at = |tolerance| {
        compare(&a, &b, tolerance)
            .map(|found| found.iter().map(|difference| matches!(difference, Difference::Values { at: Some(0.0), .. })).collect::<Vec<_>>())
    };
    assert_eq!(at(relative(0.02))?, [true], "a relative tolerance allows almost nothing next to zero");
    assert_eq!(at(absolute(0.01))?, [false]);
    assert_eq!(at(Tolerance { absolute: 0.01, relative: 0.02 })?, [] as [bool; 0]);
    // Allowed deviation is relative to the larger magnitude: 1/101 passes, a little less does not.
    let last = |relative| compare(&a, &b, Tolerance { absolute: 0.01, relative }).map(|found| found.len());
    assert_eq!((last(1.0 / 100.9)?, last(1.0 / 101.1)?), (0, 1));
    Ok(())
}

#[test]
fn reports_missing_signals_quantities_and_ranges_in_order() -> Result<()> {
    let mut a = run(&[0.0, 1.0, 2.0], vec![signal("gone", &[0.0; 3]), signal("kind", &[0.0; 3]), signal("same", &[0.0, 1.0, 9.0])]);
    let b = run(&[0.0, 1.0], vec![signal("new", &[0.0; 2]), signal("same", &[0.0, 1.0]), signal("kind", &[5.0; 2])]);
    a.signals[1].quantity = Quantity::Current;
    let found = compare(&a, &b, EXACT)?;
    let expected = [
        Difference::SweepRange { a: (0.0, 2.0), b: (0.0, 1.0) },
        Difference::Missing { signal: "gone".into(), missing_from: Run::B },
        Difference::Quantity { signal: "kind".into(), a: Quantity::Current, b: Quantity::Voltage },
        Difference::Missing { signal: "new".into(), missing_from: Run::A },
    ];
    assert_eq!(found, expected, "the end of `same` in `a` is not compared with an extrapolation");
    // An end point that only rounds differently is not a shorter run.
    let c = run(&[0.0, 1.0, 2.0 + 1e-12], vec![signal("x", &[1.0; 3])]);
    let d = run(&[0.0, 1.0, 2.0], vec![signal("x", &[1.0; 3])]);
    assert_eq!(compare(&c, &d, relative(1e-9))?, []);
    assert!(matches!(compare(&c, &d, absolute(1.0))?[..], [Difference::SweepRange { .. }]));
    Ok(())
}

/// A value tolerance says nothing about the part of a run that was compared with nothing.
#[test]
fn a_loose_tolerance_does_not_hide_a_run_that_stopped_early() -> Result<()> {
    let whole = run(&[0.0, 96.0, 98.0, 100.0], vec![signal("x", &[1.0, 1.0, 1000.0, 1.0])]);
    let stopped = run(&[0.0, 96.0], vec![signal("x", &[1.0, 1.0])]);
    let expected = Difference::SweepRange { a: (0.0, 100.0), b: (0.0, 96.0) };
    assert_eq!(compare(&whole, &stopped, Tolerance { absolute: 1.0, relative: 0.05 })?, [expected]);
    // However little is missing, unless it is rounding.
    let nearly = run(&[0.0, 96.0, 98.0, 99.9999], vec![signal("x", &[1.0, 1.0, 1000.0, 1.0])]);
    let expected = Difference::SweepRange { a: (0.0, 100.0), b: (0.0, 99.9999) };
    assert_eq!(compare(&whole, &nearly, Tolerance { absolute: 1.0, relative: 0.05 })?, [expected]);
    Ok(())
}

#[test]
fn compares_complex_data_and_results_without_a_sweep() -> Result<()> {
    let phasor = |re, im| Signal { values: Values::Complex(vec![Complex { re, im }]), ..signal("x", &[]) };
    let point = |signal: Signal| WaveformSet { signals: vec![signal], ..WaveformSet::default() };
    let (a, b) = (point(phasor(3.0, 0.0)), point(phasor(0.0, 4.0)));
    let found = compare(&a, &b, relative(1.0))?;
    assert!(matches!(found[..], [Difference::Values { at: None, deviation: 5.0, allowed: 4.0, .. }]), "{found:?}");
    assert_eq!(compare(&a, &b, relative(1.25))?, []);
    // Both parts are interpolated where a run has no sample.
    let line = |times: &[f64], values: &[(f64, f64)]| {
        run(times, vec![Signal { values: Values::Complex(values.iter().map(|&(re, im)| Complex { re, im }).collect()), ..signal("x", &[]) }])
    };
    let coarse = line(&[0.0, 2.0], &[(0.0, 0.0), (2.0, 4.0)]);
    assert_eq!(compare(&coarse, &line(&[0.0, 1.0, 2.0], &[(0.0, 0.0), (1.0, 2.0), (2.0, 4.0)]), EXACT)?, []);
    let found = compare(&coarse, &line(&[0.0, 1.0, 2.0], &[(0.0, 0.0), (1.0, 3.0), (2.0, 4.0)]), EXACT)?;
    let (at_a, at_b) = (Complex { re: 1.0, im: 2.0 }, Complex { re: 1.0, im: 3.0 });
    assert_eq!(found, [Difference::Values { signal: "x".into(), at: Some(1.0), a: at_a, b: at_b, deviation: 1.0, allowed: 0.0 }]);
    // A real sample equals a complex one without an imaginary part.
    assert_eq!(compare(&a, &point(signal("x", &[3.0])), EXACT)?, []);
    Ok(())
}

#[test]
fn an_overflowing_difference_is_never_hidden() -> Result<()> {
    let a = run(&[0.0], vec![signal("x", &[f64::MAX])]);
    let b = run(&[0.0], vec![signal("x", &[-f64::MAX])]);
    let found = compare(&a, &b, relative(0.5))?;
    assert!(matches!(found[..], [Difference::Values { deviation: f64::INFINITY, .. }]), "{found:?}");
    assert_eq!(compare(&a, &b, relative(1.5))?.len(), 1, "2 * MAX is more than 1.5 * MAX, though both overflow");
    let phasor = |re| Signal { values: Values::Complex(vec![Complex { re, im: f64::MAX }]), ..signal("x", &[]) };
    let (a, b) = (run(&[0.0], vec![phasor(f64::MAX)]), run(&[0.0], vec![phasor(0.9 * f64::MAX)]));
    assert_eq!((compare(&a, &b, relative(0.05))?.len(), compare(&a, &b, relative(0.1))?.len()), (1, 0));
    let wide = |last| run(&[-f64::MAX, last], vec![signal("x", &[1.0, 1.0])]);
    assert_eq!(compare(&wide(f64::MAX), &wide(f64::MAX), EXACT)?, []);
    assert!(matches!(compare(&wide(f64::MAX), &wide(0.0), EXACT)?[..], [Difference::SweepRange { .. }]));
    Ok(())
}

#[test]
fn refuses_runs_that_cannot_be_compared() {
    let good = run(&[0.0, 1.0], vec![signal("x", &[0.0, 1.0])]);
    for tolerance in [absolute(-1.0), absolute(f64::NAN), relative(-1.0), relative(f64::INFINITY)] {
        assert!(reason(&good, &good, tolerance).contains("a tolerance must be finite"), "{tolerance:?}");
    }
    for (bad, expected) in [
        (run(&[0.0, 1.0], vec![signal("x", &[0.0, f64::NAN])]), "signal \"x\" is NaN at point 1"),
        (run(&[0.0, 1.0], vec![signal("x", &[0.0])]), "signal \"x\" has 1 samples for 2 sweep points"),
        (run(&[1.0, 1.0], vec![signal("x", &[0.0, 0.0])]), "the sweep is not strictly monotonic"),
        (run(&[], vec![]), "the sweep has no points"),
    ] {
        assert!(reason(&good, &bad, EXACT).contains(&format!("in run b, {expected}")), "{expected}");
        assert!(reason(&bad, &good, EXACT).contains(&format!("in run a, {expected}")), "{expected}");
    }
    let twice = run(&[0.0, 1.0], vec![signal("x", &[0.0, 1.0]), signal("x", &[0.0, 1.0])]);
    assert!(reason(&good, &twice, EXACT).contains("in run b, more than one signal is called \"x\""));
    assert!(reason(&twice, &good, EXACT).contains("in run a, more than one signal is called \"x\""));
    assert!(reason(&good, &run(&[2.0, 3.0], vec![]), EXACT).contains("share no point"));
    let mut frequency = good.clone();
    if let Some(sweep) = &mut frequency.sweep {
        sweep.quantity = Quantity::Frequency;
    }
    assert!(reason(&good, &frequency, EXACT).contains("time and frequency"));
    let point = WaveformSet { signals: vec![signal("x", &[0.0])], ..WaveformSet::default() };
    assert!(reason(&good, &point, EXACT).contains("time and no sweep"));
}

/// Integer samples at increasing integer times, from 0 to a common end.
fn samples() -> impl Strategy<Value = Vec<(i64, i64)>> {
    prop::collection::btree_map(1_i64..40, -20_i64..20, 0..12).prop_flat_map(|inner| {
        (-20_i64..20, -20_i64..20).prop_map(move |(first, last)| {
            let mut samples = vec![(0, first)];
            samples.extend(inner.iter().map(|(&at, &value)| (at, value)));
            samples.push((40, last));
            samples
        })
    })
}

fn sampled(samples: &[(i64, i64)]) -> WaveformSet {
    let times: Vec<f64> = samples.iter().map(|&(at, _)| at as f64).collect();
    run(&times, vec![signal("x", &samples.iter().map(|&(_, value)| value as f64).collect::<Vec<_>>())])
}

/// The value at an integer time, straight from the line equation.
fn line(samples: &[(i64, i64)], at: i64) -> f64 {
    let next = samples.iter().position(|&(time, _)| time >= at).expect("inside the sweep").max(1);
    let ((t0, v0), (t1, v1)) = (samples[next - 1], samples[next]);
    (v0 * (t1 - at) + v1 * (at - t0)) as f64 / (t1 - t0) as f64
}

proptest! {
    #[test]
    fn the_reported_deviation_is_the_largest_anywhere(a in samples(), b in samples()) {
        // Every breakpoint is an integer time, so the integers include the extreme of `a - b`.
        let largest = (0..=40).map(|at| (line(&a, at) - line(&b, at)).abs()).fold(0.0, f64::max);
        let (run_a, run_b) = (sampled(&a), sampled(&b));
        prop_assert_eq!(compare(&run_a, &run_b, absolute(largest + 1e-9))?, []);
        if largest > 1e-6 {
            let found = compare(&run_a, &run_b, absolute(largest - 1e-9))?;
            let [Difference::Values { at: Some(at), a: found_a, b: found_b, deviation, .. }] = &found[..] else {
                return Err(TestCaseError::fail(format!("{found:?}")));
            };
            prop_assert!((deviation - largest).abs() < 1e-9);
            prop_assert!((found_a.re - line(&a, *at as i64)).abs() < 1e-9 && (found_b.re - line(&b, *at as i64)).abs() < 1e-9);
        }
    }

    #[test]
    fn extra_points_on_the_same_lines_are_no_difference(samples in samples(), split in prop::collection::vec(any::<bool>(), 13)) {
        let doubled: Vec<(i64, i64)> = samples.iter().map(|&(at, value)| (2 * at, 2 * value)).collect();
        let mut refined = Vec::new();
        for (index, &(at, value)) in doubled.iter().enumerate() {
            refined.push((at, value));
            if let Some(&(next_at, next_value)) = doubled.get(index + 1)
                && split[index]
            {
                refined.push(((at + next_at) / 2, (value + next_value) / 2));
            }
        }
        prop_assert_eq!(compare(&sampled(&doubled), &sampled(&refined), EXACT)?, []);
    }
}
