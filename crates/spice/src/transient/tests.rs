use std::f64::consts::PI;

use proptest::prelude::*;
use siliconcraft_waveform::Complex;

use super::*;
use crate::testing::{Bench, bench, close, dc, dense, ramp, real, refused, source, sweep};
use crate::{Source, SourceValue};

fn setup(stop: f64, relative: f64) -> TransientSetup {
    TransientSetup { accuracy: Accuracy { relative, ..Accuracy::default() }, ..TransientSetup::new(stop) }
}

fn with_initial(stop: f64, initial: &[(&str, f64)]) -> TransientSetup {
    let initial = initial.iter().map(|(element, value)| InitialCondition { element: (*element).into(), value: *value }).collect();
    TransientSetup { initial, ..TransientSetup::new(stop) }
}

#[track_caller]
fn solved(circuit: &Bench, setup: &TransientSetup) -> WaveformSet {
    transient(&circuit.mna(), setup).expect("the transient must run")
}

/// The numbers in the `commands` line: accepted steps and tried steps.
fn steps(set: &WaveformSet) -> [usize; 2] {
    let numbers: Vec<_> = set.commands[1].split(' ').filter_map(|word| word.parse().ok()).collect();
    [numbers[0], numbers[1]]
}

/// The largest error of a signal at the samples, and on the straight lines between them.
fn errors(set: &WaveformSet, name: &str, expected: impl Fn(f64) -> f64) -> [f64; 2] {
    let (times, values) = (sweep(set), real(set, name));
    let mut largest = [0.0f64; 2];
    for (time, value) in times.iter().zip(values) {
        largest[0] = largest[0].max((value - expected(*time)).abs());
    }
    for (times, values) in times.windows(2).zip(values.windows(2)) {
        for part in 0..=10 {
            let part = f64::from(part) / 10.0;
            let [time, value] = [times, values].map(|pair| pair[0] + (pair[1] - pair[0]) * part);
            largest[1] = largest[1].max((value - expected(time)).abs());
        }
    }
    largest
}

/// A first-order lag's answer to a ramp from 0 to 1 over `rise`.
fn lag(tau: f64, rise: f64) -> impl Fn(f64) -> f64 {
    move |time| {
        let integral = |time: f64| if time <= 0.0 { 0.0 } else { (time + tau * (-time / tau).exp_m1()) / rise };
        integral(time) - integral(time - rise)
    }
}

/// The capacitor voltage of a series RLC circuit, for a ramp from 0 to 1 over `rise`: the integral of
/// the step response, from the two roots of `s^2 + (r/l) s + 1/(l c)`.
fn resonator(r: f64, l: f64, c: f64, rise: f64) -> impl Fn(f64) -> f64 {
    let (half, square) = (r / (2.0 * l), 1.0 / (l * c));
    let inner = half * half - square;
    let root = if inner >= 0.0 { Complex::real(inner.sqrt()) } else { Complex { re: 0.0, im: (-inner).sqrt() } };
    let roots = [Complex::real(-half).plus(root), Complex::real(-half).minus(root)];
    move |time| {
        let integral = |time: f64| {
            if time <= 0.0 {
                return 0.0;
            }
            let grown = roots.map(|s| {
                let size = (s.re * time).exp();
                Complex { re: size * (s.im * time).cos() - 1.0, im: size * (s.im * time).sin() }
            });
            let [first, second] = [grown[0].times(roots[1]).over(roots[0]), grown[1].times(roots[0]).over(roots[1])];
            time + first.minus(second).over(roots[0].minus(roots[1])).re
        };
        (integral(time) - integral(time - rise)) / rise
    }
}

/// The run before anything looks at its accumulated error.
fn first_pass(mna: &Mna, plan: &Plan) -> Pass {
    let run = Run::new(plan, mna, &LIMITS).expect("the start is sound");
    run.pass(1.0, &mut 0, LIMITS.values).expect("the run must end")
}

fn rc(rise: f64, c: f64) -> Bench {
    bench(&format!("R1 in out 1e3\nC1 out 0 {c:e}"), &[ramp("V1", "in", "0", rise, 1.0)])
}

#[test]
fn an_rc_circuit_follows_its_closed_form() {
    let set = solved(&rc(1e-9, 1e-12), &TransientSetup::new(1e-8));
    assert_eq!(set.analysis, "Transient Analysis");
    let expected = lag(1e-9, 1e-9);
    for (time, value) in [(1e-9, 0.367_879_441_17), (2e-9, 0.767_455_842_07), (1e-8, 0.999_921_990_13)] {
        close(expected(time), value, 1e-11);
    }
    for (rise, c, tau) in [(1e-9, 1e-12, 1e-9), (1e-6, 1e-6, 1e-3)] {
        for relative in [1e-2, 5e-3, 2e-3, 1e-3, 5e-4, 2e-4, 1e-4] {
            let set = solved(&rc(rise, c), &setup(10.0 * tau, relative));
            let [samples, line] = errors(&set, "v(out)", lag(tau, rise));
            // Half of the tolerance each for the samples and for the distance from the curve to the line.
            let half = (relative + 1e-6) / 2.0;
            assert!(samples <= half && line - samples <= half, "{samples:e} {line:e} at {relative:e}, rise {rise:e}");
        }
    }
}

#[test]
fn an_rl_circuit_follows_its_closed_form() {
    // 50 ohm and 50 nH: a time constant of 1 ns.
    let circuit = bench("R1 in out 50\nL1 out 0 50e-9", &[ramp("V1", "in", "0", 1e-9, 1.0)]);
    for relative in [1e-2, 1e-3, 1e-4] {
        let set = solved(&circuit, &setup(1e-8, relative));
        let current = lag(1e-9, 1e-9);
        let [_, line] = errors(&set, "i(l1)", |time| current(time) / 50.0);
        assert!(line <= relative / 50.0 + 1e-12, "{line:e} at {relative:e}");
        let [_, line] = errors(&set, "v(out)", |time| (time / 1e-9).min(1.0) - current(time));
        assert!(line <= relative + 1e-6, "{line:e} at {relative:e}");
    }
}

/// Below, at and above the critical resistance of 63.2 ohm.
#[test]
fn an_rlc_circuit_rings_or_creeps_as_its_resistance_says() {
    for r in [20.0, 63.245_553_2, 200.0] {
        let circuit = bench(&format!("R1 a b {r}\nL1 b c 1e-6\nC1 c 0 1e-9"), &[ramp("V1", "a", "0", 1e-9, 1.0)]);
        for relative in [1e-2, 1e-3, 1e-4] {
            let set = solved(&circuit, &setup(1e-6, relative));
            let [_, line] = errors(&set, "v(c)", resonator(r, 1e-6, 1e-9, 1e-9));
            let peak = real(&set, "v(c)").iter().fold(0.0f64, |peak, value| peak.max(value.abs()));
            assert!(line <= relative * peak + 1e-6, "{line:e} at {relative:e}, {r} ohm");
        }
    }
}

#[test]
fn the_reported_error_is_close_to_the_true_one() {
    let mna = rc(1e-9, 1e-12).mna();
    let plan = Plan::new(&mna, &TransientSetup::new(1e-8), &LIMITS).expect("the setup is valid");
    let pass = first_pass(&mna, &plan);
    let exact = lag(1e-9, 1e-9);
    let actual = pass.times.iter().zip(&pass.columns[1]).map(|(time, value)| (value - exact(*time)).abs()).fold(0.0, f64::max);
    let ratio = pass.errors[1] / actual;
    assert!((1.0..3.0).contains(&ratio), "{:e} for {actual:e}", pass.errors[1]);

    // And so is the one that the result states, as a part of the tolerance.
    let set = transient(&mna, &TransientSetup::new(1e-8)).expect("the transient must run");
    let stated = set.commands[1].split_once("at most ").and_then(|(_, text)| text.split(' ').next()).and_then(|part| part.parse().ok());
    let ratio = stated.unwrap_or(0.0) * (1e-3 + 1e-6) / actual;
    assert!((1.0..3.0).contains(&ratio), "{} for {actual:e}", set.commands[1]);
}

/// Every step is accurate enough for itself, and still the errors of thousands of steps add up. Only
/// the check of the accumulated error sees that.
#[test]
fn a_long_oscillation_keeps_its_phase() {
    let circuit = bench("C1 a 0 1e-9\nL1 a b 1e-6\nR1 b 0 1e-6", &[]);
    let omega = 1.0 / (1e-6f64 * 1e-9).sqrt();
    let damping = 1e-6 / 2e-6;
    let wave = |time: f64| (omega * time).cos() * (-damping * time).exp();
    let setup = with_initial(20.0 * 2.0 * PI / omega, &[("C1", 1.0), ("L1", 0.0)]);
    let [samples, line] = errors(&solved(&circuit, &setup), "v(a)", wave);
    assert!(samples <= 0.5e-3 && line <= 1e-3 + 1e-6, "{samples:e} {line:e}");

    let mna = circuit.mna();
    let plan = Plan::new(&mna, &setup, &LIMITS).expect("the setup is valid");
    let pass = first_pass(&mna, &plan);
    let error = pass.times.iter().zip(&pass.columns[0]).map(|(time, value)| (value - wave(*time)).abs()).fold(0.0, f64::max);
    assert!(error > 5e-3, "the first run is off by {error:e} only, so this circuit does not test the check");
}

/// Equal steps from the start to the first corner, without error control.
fn fixed(mna: &Mna, stop: f64, halvings: u32) -> Vec<(f64, Vec<f64>)> {
    let timeline = Timeline::new(WHAT, &mna.sources, stop, 100).expect("the sources are valid");
    let pieces = timeline.pieces(0);
    let mut stepper = Stepper::new(mna, length(stop, halvings), &LIMITS).expect("the step is regular");
    let at = |position: f64| pieces.iter().map(|piece| piece.at(position * 0.5f64.powi(halvings as i32))).collect::<Vec<_>>();
    let x = start(mna, &unheld(mna), &LIMITS).expect("the start is sound");
    let mut moment = Moment { flow: stepper.flow(mna, &x, &at(0.0)), x };
    let mut samples = Vec::new();
    for position in 0..1u32 << halvings {
        let position = f64::from(position);
        let step = stepper.step(mna, &moment, [&at(position), &at(position + G), &at(position + 1.0)]).expect("the step is regular");
        moment = step.end;
        samples.push((stop * (position + 1.0) * 0.5f64.powi(halvings as i32), moment.x.iter().map(|x| x.hi).collect()));
    }
    samples
}

#[test]
fn halving_the_step_divides_the_error_by_four() {
    let mna = rc(1e-9, 1e-12).mna();
    let exact = lag(1e-9, 1e-9);
    let error = |halvings| fixed(&mna, 1e-9, halvings).iter().map(|(time, x)| (x[1] - exact(*time)).abs()).fold(0.0, f64::max);
    let errors: Vec<_> = (2..=7).map(error).collect();
    for pair in errors.windows(2) {
        let ratio = pair[0] / pair[1];
        assert!((3.9..4.1).contains(&ratio), "{ratio} from {errors:?}");
    }
}

/// The current of a voltage source that charges a capacitor is not part of the state. A wrong value of
/// it at the start of a step must not reach the end of the step.
#[test]
fn a_step_does_not_depend_on_what_no_storage_element_sees() {
    let mna = bench("C1 b 0 1e-9\nR1 a 0 1e3", &[dc("V1", "a", "b", 1.0)]).mna();
    assert_eq!(mna.unknowns(), ["v(b)", "v(a)", "i(v1)"]);
    let mut stepper = Stepper::new(&mna, 1.25e-7, &LIMITS).expect("the step is regular");
    let mut end = |disturbance: f64| {
        let x: Vec<_> = [1.0, 2.0, -2e-3 + disturbance].map(Wide::new).to_vec();
        let source = [Wide::new(1.0)];
        let moment = Moment { flow: stepper.flow(&mna, &x, &source), x };
        stepper.step(&mna, &moment, [&source; 3]).expect("the step is regular").end.x
    };
    let (clean, disturbed) = (end(0.0), end(5e-3));
    for (clean, disturbed) in clean.iter().zip(&disturbed) {
        assert!(clean.minus(*disturbed).hi.abs() <= 1e-12 * clean.hi.abs(), "{clean:?} {disturbed:?}");
    }
    // And the capacitor discharges into 1 kohm from 2 V, of which the source keeps 1 V.
    close(clean[0].hi, -1.0 + 2.0 * (-0.125f64).exp(), 2e-4);
}

#[test]
fn a_current_that_jumps_has_the_value_before_the_jump() {
    let circuit = bench("C1 a 0 1e-9", &[ramp("V1", "a", "0", 1e-6, 1.0)]);
    let set = solved(&circuit, &TransientSetup::new(2e-6));
    let (times, currents) = (sweep(&set), real(&set, "i(v1)"));
    assert!(times.contains(&1e-6));
    assert_eq!(currents[0], 0.0, "the operating point has no current");
    for (time, current) in times.iter().zip(currents).skip(1) {
        close(*current, if *time <= 1e-6 { -1e-3 } else { 0.0 }, 1e-12);
    }
}

/// The voltage across an inductor that a current source feeds jumps at each corner. It must not drive
/// the step to its minimum.
#[test]
fn a_voltage_that_jumps_does_not_stop_the_run() {
    let circuit = bench("L1 a b 1e-9\nR1 b 0 50", &[ramp("I1", "0", "a", 1e-9, 1e-3)]);
    let mna = circuit.mna();
    assert_eq!(mna.unknowns(), ["v(a)", "v(b)", "i(l1)"]);
    assert_eq!(watched(&mna), ["v(b)", "i(l1)"]);
    let set = solved(&circuit, &TransientSetup::new(3e-9));
    let drops = real(&set, "v(a)").iter().zip(real(&set, "v(b)")).map(|(a, b)| a - b);
    for (time, drop) in sweep(&set).iter().zip(drops).skip(1) {
        // L dI/dt.
        close(drop, if *time <= 1e-9 { 1e-3 } else { 0.0 }, 1e-9);
    }
}

fn watched(mna: &Mna) -> Vec<String> {
    covered(mna).iter().map(|signal| signal.name(mna)).collect()
}

#[test]
fn the_tolerance_covers_what_cannot_jump() {
    let names = |circuit: &Bench| watched(&circuit.mna());
    assert_eq!(names(&bench("C1 a 0 1", &[dc("V1", "a", "0", 1.0)])), ["v(a)"], "a source current can jump");
    assert_eq!(names(&bench("L1 a 0 1", &[dc("I1", "0", "a", 1.0)])), ["i(l1)"], "so can the voltage of an inductor");
    let text = "R1 a b 1\nC1 b c 1\nL1 c d 1\nR2 d e 1\nL2 e 0 1";
    let circuit = bench(text, &[dc("V1", "a", "0", 1.0), dc("V2", "e", "f", 1.0), dc("I1", "f", "0", 1.0)]);
    assert_eq!(names(&circuit), ["v(a)", "v(b)", "v(c)", "v(e) - v(d)", "v(f) - v(d)", "i(l1)", "i(l2)"]);
}

/// 1 kohm and 1 nF between an inductor and a current source. Both nets jump when the current starts and
/// stops to rise, but the voltage across the capacitor does not, and nothing else shows how it settles: it
/// was off by 24 times the tolerance, in a result that gave its error as 0.000 of it.
#[test]
fn a_capacitor_behind_an_inductor_is_within_the_tolerance() {
    let circuit = bench("R1 a b 1e3\nC1 a b 1e-9\nL1 b 0 1e-6", &[ramp("I1", "0", "a", 1e-9, 1e-3)]);
    for relative in [1e-2, 1e-3, 1e-4] {
        let mut set = solved(&circuit, &setup(1e-5, relative));
        let across: Vec<_> = real(&set, "v(a)").iter().zip(real(&set, "v(b)")).map(|(a, b)| a - b).collect();
        set.signals[0].values = Values::Real(across);
        let [_, line] = errors(&set, "v(a)", lag(1e-6, 1e-9));
        assert!(line <= relative + 1e-6, "{line:e} at {relative:e}");
    }
}

#[test]
fn initial_conditions_set_the_state_and_nothing_else() {
    let text = "R1 a 0 1e3\nR2 a b 1e3\nC1 a 0 1e-6\nC2 b 0 1e-6";
    let slow = |time: f64| (-381.966_011_250_105_1 * time).exp();
    let fast = |time: f64| (-2_618.033_988_749_895 * time).exp();
    // C2 is not listed, so it starts at its DC value, which is that of C1.
    let set = solved(&bench(text, &[]), &with_initial(1e-3, &[("c1", 1.0)]));
    assert_eq!((real(&set, "v(a)")[0], real(&set, "v(b)")[0]), (1.0, 1.0));
    let [_, line] = errors(&set, "v(a)", |time| 0.723_606_797_749_979 * slow(time) + 0.276_393_202_250_021 * fast(time));
    assert!(line <= 1.1e-3, "{line:e}");
    let set = solved(&bench(text, &[]), &with_initial(1e-3, &[("C1", 1.0), ("C2", 0.0)]));
    let [_, line] = errors(&set, "v(a)", |time| 0.276_393_202_250_021 * slow(time) + 0.723_606_797_749_979 * fast(time));
    assert!(line <= 1.1e-3, "{line:e}");

    let circuit = bench("C1 a 0 1e-9\nL1 a b 1e-6\nR1 b 0 1", &[]);
    let first = |initial: &[(&str, f64)], name: &str| real(&solved(&circuit, &with_initial(1e-9, initial)), name)[0];
    assert_eq!(first(&[("C1", 1.0)], "i(l1)"), 1.0, "an inductor that is not listed carries its DC current");
    assert_eq!(first(&[("C1", 1.0), ("L1", 0.0)], "i(l1)"), 0.0);
    let circuit = bench("L1 a b 1e-6\nR1 b 0 1\nR2 a 0 3", &[]);
    let set = solved(&circuit, &with_initial(1e-9, &[("L1", 0.5)]));
    assert_eq!((real(&set, "v(a)")[0], real(&set, "v(b)")[0]), (-1.5, 0.5));
}

/// Capacitors in series have no operating point until one is given.
#[test]
fn an_initial_voltage_settles_a_floating_net() {
    let circuit = bench("C1 a b 1e-9\nC2 b 0 1e-9", &[ramp("V1", "a", "0", 1e-9, 1.0)]);
    refused(transient(&circuit.mna(), &TransientSetup::new(2e-9)), "Invalid", &["net \"b\"", "initial capacitor voltage"]);
    let set = solved(&circuit, &with_initial(2e-9, &[("C2", 0.25)]));
    let voltages = real(&set, "v(b)");
    close(voltages[0], 0.25, 1e-15);
    close(voltages[voltages.len() - 1], 0.75, 1e-12);
}

/// The current of a capacitor that is held at the start is an unknown there, but no signal of the result.
#[test]
fn a_held_capacitor_whose_current_is_lost_is_named() {
    let text = "R1 b 0 1e-19\nR2 a 0 1e20\nR3 c a 1e-14\nR4 d a 1e20\nC1 a a 1e-9\nCx d b 1e-9";
    let circuit = bench(text, &[dc("I1", "0", "a", 1e-3)]);
    refused(transient(&circuit.mna(), &with_initial(1e-3, &[("CX", 0.0)])), "Unsupported", &["at the start: ", "rounding decides i(cx)"]);
}

#[test]
fn initial_conditions_are_checked() {
    let mna = bench("R1 a b 1\nC1 b 0 1e-9\nC2 a 0 1e-9", &[dc("V1", "a", "0", 1.0)]).mna();
    let run = |initial: &[(&str, f64)]| transient(&mna, &with_initial(1e-9, initial));
    refused(run(&[("C9", 1.0)]), "Invalid", &["\"C9\"", "no such element"]);
    refused(run(&[("R1", 1.0)]), "Invalid", &["\"R1\"", "only a capacitor"]);
    refused(run(&[("V1", 1.0)]), "Invalid", &["\"V1\"", "only a capacitor"]);
    refused(run(&[("C1", 1.0), ("c1", 1.0)]), "Invalid", &["\"c1\"", "twice"]);
    refused(run(&[("C2", 1.0)]), "Invalid", &["at the start: ", "\"C2\", \"V1\"", "closed loop"]);
    refused(run(&[("C1", f64::NAN)]), "Invalid", &["\"C1\"", "NaN"]);
    refused(transient(&bench("R1 a 0 1", &[]).mna(), &TransientSetup::new(1.0)), "Invalid", &["no source and no initial condition"]);
}

#[test]
fn settings_are_checked() {
    let mna = rc(1e-9, 1e-12).mna();
    for stop in [0.0, -1.0, f64::NAN, f64::INFINITY, 1e31] {
        refused(transient(&mna, &TransientSetup::new(stop)), "Invalid", &["stop time"]);
    }
    let with = |accuracy: Accuracy, max_step| transient(&mna, &TransientSetup { accuracy, max_step, ..TransientSetup::new(1e-8) });
    let good = Accuracy::default();
    for bad in [0.0, -1.0, f64::NAN, f64::INFINITY] {
        refused(with(good, Some(bad)), "Invalid", &["largest step"]);
        refused(with(Accuracy { voltage: bad, ..good }, None), "Invalid", &["voltage tolerance"]);
        refused(with(Accuracy { current: bad, ..good }, None), "Invalid", &["current tolerance"]);
    }
    for bad in [0.0, 0.9e-9, 1.1e-2, f64::NAN] {
        refused(with(Accuracy { relative: bad, ..good }, None), "Unsupported", &["relative tolerance"]);
    }
}

#[test]
fn every_corner_is_a_sample_and_steps_stay_short() {
    let pulse = SourceValue::Pulse { initial: 0.0, pulsed: 1.0, delay: 1e-9, rise: 1e-10, width: 3e-9, fall: 2e-10, period: Some(7e-9) };
    let circuit = bench("R1 in out 1e3\nC1 out 0 1e-12", &[source("V1", "in", "0", pulse)]);
    let set = solved(&circuit, &TransientSetup { max_step: Some(3e-10), ..TransientSetup::new(2e-8) });
    let times = sweep(&set);
    let corners = Timeline::new(WHAT, &circuit.sources, 2e-8, 100).expect("the pulse is valid").corners;
    assert_eq!(corners.len(), 14);
    for corner in corners {
        assert!(times.contains(&corner), "{corner:e}");
    }
    assert!(times.windows(2).all(|pair| pair[0] < pair[1] && pair[1] - pair[0] <= 3.0001e-10));
    // A sine is sampled 64 times in each period, however coarse the tolerance is.
    let sine = SourceValue::Sine { offset: 0.0, amplitude: 1e-9, frequency_hz: 1e9, delay: 0.0 };
    let set = solved(&bench("R1 in 0 1e3", &[source("V1", "in", "0", sine)]), &TransientSetup::new(1e-8));
    assert!(sweep(&set).windows(2).all(|pair| pair[1] - pair[0] <= 1.0001 / 64e9));
}

/// The step from the corner at 0.2 s ends at 0.2 + (0.9 - 0.2), which `f64` rounds to another number than
/// 0.9.
#[test]
fn a_corner_is_a_sample_to_the_last_bit() {
    let (first, second): (f64, f64) = (0.2, 0.9);
    assert_ne!(first + (second - first), second);
    let line = SourceValue::PiecewiseLinear(vec![(0.0, 0.0), (first, 1.0), (second, 2.0)]);
    let set = solved(&bench("R1 a 0 1", &[source("V1", "a", "0", line)]), &TransientSetup::new(1.0));
    for (corner, value) in [(first, 1.0), (second, 2.0), (1.0, 2.0)] {
        let index = sweep(&set).iter().position(|time| *time == corner).expect("the corner is a sample");
        assert_eq!(real(&set, "v(a)")[index], value);
    }
}

/// 1 uA in a circuit of 1 uV: the voltages are not resolved, but the current is, by its own tolerance.
#[test]
fn a_small_current_is_held_to_the_tolerance_for_currents() {
    let circuit = bench("R1 in out 1\nL1 out 0 1e-9", &[ramp("V1", "in", "0", 1e-9, 1e-6)]);
    let current = lag(1e-9, 1e-9);
    let [_, line] = errors(&solved(&circuit, &TransientSetup::new(1e-8)), "i(l1)", |time| 1e-6 * current(time));
    assert!(line <= 1e-9 + 1e-12, "{line:e}");
}

#[test]
fn a_sine_through_a_low_pass_settles_to_its_phasor() {
    let sine = SourceValue::Sine { offset: 0.5, amplitude: 1.0, frequency_hz: 1e6, delay: 1e-7 };
    let circuit = bench("R1 in out 1e3\nC1 out 0 1e-9", &[source("V1", "in", "0", sine)]);
    let set = solved(&circuit, &TransientSetup::new(5e-6));
    let (tau, omega) = (1e-6, 2.0 * PI * 1e6);
    let gain = 1.0 / (1.0 + (omega * tau) * (omega * tau));
    let exact = |time: f64| {
        let time = (time - 1e-7).max(0.0);
        0.5 + gain * ((omega * time).sin() - omega * tau * (omega * time).cos() + omega * tau * (-time / tau).exp())
    };
    let [_, line] = errors(&set, "v(out)", exact);
    assert!(line <= 1e-3, "{line:e}");
}

/// A series RLC circuit at rest at 1.8 V. The rounding of its samples must not look like a signal.
#[test]
fn a_circuit_at_rest_takes_few_steps() {
    let still = SourceValue::PiecewiseLinear(vec![(0.0, 1.8), (5e-7, 1.8), (5.01e-7, 0.0)]);
    for (r, l) in [(20.0, 1e-6), (1e-3, 1e-12)] {
        let circuit = bench(&format!("R1 a b {r}\nL1 b c {l:e}\nC1 c 0 1e-9"), &[source("V1", "a", "0", still.clone())]);
        let set = solved(&circuit, &TransientSetup::new(5e-7));
        let [accepted, tried] = steps(&set);
        assert_eq!(accepted + 1, tried, "only the first step is tried twice");
        assert!(tried <= 40, "{tried}");
        assert!(real(&set, "v(c)").iter().all(|value| *value == 1.8));
        assert!(real(&set, "i(l1)").iter().all(|value| value.abs() < 1e-15));
    }
}

#[test]
fn a_stiff_circuit_steps_at_the_pace_of_its_signals() {
    // Time constants of 1e-20 s and 1e-9 s.
    let text = "R1 in a 0.01\nC1 a 0 1e-18\nR2 a out 1e3\nC2 out 0 1e-12";
    let set = solved(&bench(text, &[ramp("V1", "in", "0", 1e-9, 1.0)]), &TransientSetup::new(1e-8));
    assert!(sweep(&set).len() < 300, "{}", sweep(&set).len());
    let [_, line] = errors(&set, "v(out)", lag(1e-9, 1e-9));
    assert!(line <= 1e-3, "{line:e}");
}

/// The integral of the product of two sampled signals, exact for straight lines between samples.
fn integral(times: &[f64], a: &[f64], b: &[f64]) -> f64 {
    let pairs = times.windows(2).zip(a.windows(2).zip(b.windows(2)));
    pairs.map(|(t, (a, b))| (t[1] - t[0]) * (2.0 * (a[0] * b[0] + a[1] * b[1]) + a[0] * b[1] + a[1] * b[0]) / 6.0).sum()
}

#[test]
fn charge_and_energy_balance() {
    let mut last = f64::INFINITY;
    for relative in [1e-2, 1e-3, 1e-4] {
        let set = solved(&rc(1e-9, 1e-12), &setup(1e-8, relative));
        let (times, input, output, current) = (sweep(&set), real(&set, "v(in)"), real(&set, "v(out)"), real(&set, "i(v1)"));
        let ones = vec![1.0; times.len()];
        let end = output[output.len() - 1];
        let charge = -integral(times, current, &ones);
        close(charge / (1e-12 * end), 1.0, relative);
        let delivered = -integral(times, input, current);
        let heat = 1e3 * integral(times, current, current);
        let stored = 0.5 * 1e-12 * end * end;
        let gap = (delivered - heat - stored).abs() / delivered;
        assert!(gap <= relative && gap < last, "{gap:e} at {relative:e}, before {last:e}");
        last = gap;
    }
}

#[test]
fn a_free_circuit_never_gains_energy() {
    let circuit = bench("C1 a 0 1e-9\nL1 a b 1e-6\nR1 b 0 2", &[]);
    let set = solved(&circuit, &with_initial(3e-6, &[("C1", 1.0), ("L1", 0.0)]));
    let energy = real(&set, "v(a)").iter().zip(real(&set, "i(l1)")).map(|(v, i)| 0.5e-9 * v * v + 0.5e-6 * i * i);
    let energy: Vec<_> = energy.collect();
    let rise = energy.windows(2).map(|pair| pair[1] - pair[0]).fold(0.0, f64::max);
    assert!(rise <= 1e-12 * energy[0], "{rise:e}");
    // The oscillation decays with exp(-r t / l).
    close(energy[energy.len() - 1] / energy[0], (-6f64).exp(), 3e-3);
}

#[test]
fn limits_stop_a_run_with_the_time_reached() {
    let mna = rc(1e-9, 1e-12).mna();
    let run = |limits: Limits| {
        let mut values = limits.values;
        Plan::new(&mna, &TransientSetup::new(1e-8), &limits)?.run(&mna, &limits, &mut values)
    };
    refused(run(Limits { steps: 10, ..LIMITS }), "Unsupported", &["reached 2.980232e-17 s of 1e-8 s", "limit of 10 steps"]);
    // Three signals and the time: 25 samples are 100 numbers.
    refused(run(Limits { values: 100, ..LIMITS }), "Unsupported", &["reached ", "100 stored numbers"]);
    refused(run(Limits { factor_entries: 3, ..LIMITS }), "Unsupported", &["at the start", "3 entries"]);
    refused(run(Limits { corners: 1, ..LIMITS }), "Unsupported", &["corners", "limit of 1"]);
    let set = run(LIMITS).expect("the full limits are enough");
    assert_eq!(set.commands.len(), 2);
    let mut values = LIMITS.values;
    let plan = Plan::new(&mna, &TransientSetup::new(1e-8), &LIMITS).expect("the setup is valid");
    plan.run(&mna, &LIMITS, &mut values).expect("the full limits are enough");
    let needed = 4 * sweep(&set).len();
    assert_eq!(LIMITS.values - values, needed);
    assert!(run(Limits { values: needed, ..LIMITS }).is_ok());
    refused(run(Limits { values: needed - 1, ..LIMITS }), "Unsupported", &["stored numbers"]);
}

#[test]
fn runs_that_cannot_end_are_refused_before_the_first_step() {
    let pulse = SourceValue::Pulse { initial: 0.0, pulsed: 1.0, delay: 0.0, rise: 1e-10, width: 3e-10, fall: 1e-10, period: Some(1e-9) };
    let sine = SourceValue::Sine { offset: 0.0, amplitude: 1.0, frequency_hz: 1e9, delay: 0.0 };
    let circuit = |value| bench("R1 a 0 1", &[source("V1", "a", "0", value)]).mna();
    refused(transient(&circuit(pulse), &TransientSetup::new(3e-4)), "Unsupported", &["1.200e6 corners"]);
    refused(transient(&circuit(sine), &TransientSetup::new(1.0)), "Unsupported", &["a 64th of the period of \"V1\"", "limit of 1048576"]);
    let short = TransientSetup { max_step: Some(1e-15), ..TransientSetup::new(1.0) };
    refused(transient(&circuit(SourceValue::Dc(1.0)), &short), "Unsupported", &["the largest step", "limit of 1048576"]);
    // A sine that starts after the stop time asks for no steps.
    let late = SourceValue::Sine { offset: 1.0, amplitude: 1.0, frequency_hz: 1e9, delay: 2.0 };
    assert!(sweep(&transient(&circuit(late), &TransientSetup::new(1.0)).expect("the source is constant")).len() < 50);
}

/// The errors of 20 periods add up to more than the tolerance in the first run, and one repeat mends that.
#[test]
fn a_run_that_misses_the_tolerance_is_repeated_or_refused() {
    let mna = bench("C1 a 0 1e-9\nL1 a b 1e-6\nR1 b 0 1e-6", &[]).mna();
    let setup = with_initial(4e-6, &[("C1", 1.0), ("L1", 0.0)]);
    let run = |limits: Limits| Plan::new(&mna, &setup, &limits)?.run(&mna, &limits, &mut LIMITS.values.clone());
    refused(run(Limits { repeats: 0, ..LIMITS }), "Unsupported", &["reached 4e-6 s", "times half of the tolerance", "after 0 repeats"]);
    let [accepted, tried] = steps(&run(Limits { repeats: 1, ..LIMITS }).expect("one repeat is enough"));
    assert!(tried > accepted + accepted / 20, "{tried} steps include those of the first run, {accepted}");
    // The limit on steps counts both runs.
    refused(run(Limits { steps: tried - 1, ..LIMITS }), "Unsupported", &["repeats included"]);
    assert!(run(Limits { steps: tried, ..LIMITS }).is_ok());
}

/// In steps this short, 1 F hides the 1 Tohm that ties it to ground.
#[test]
fn a_step_too_short_for_the_circuit_is_named() {
    let circuit = bench("R1 in a 1e12\nC1 a b 1\nR2 b 0 1e12", &[ramp("V1", "in", "0", 1e-12, 1.0)]);
    let parts = ["reached 0", "in a step of 9.766e-16 s rounding decides v("];
    refused(transient(&circuit.mna(), &TransientSetup::new(1e-12)), "Unsupported", &parts);
}

/// When the tolerance asks for more than `f64` time can give.
#[test]
fn a_tolerance_that_cannot_be_met_is_refused() {
    // A step this small sees the fast mode of a circuit that starts far from rest.
    let circuit = bench("C1 a 0 1e-24\nR1 a 0 1e-3", &[]);
    refused(transient(&circuit.mna(), &with_initial(1.0, &[("C1", 1.0)])), "Unsupported", &["reached 0", "2^-48", "v(a)"]);
}

/// A load ramp of 1 A in 100 us on a bypassed 48 V supply, which has followed it from the start. When
/// the ramp ends, the current of the inductor already has its last value, and so has every voltage within
/// its tolerance. But the current rises on at the slope of the ramp, and rings by 1% at 160 kHz. The run
/// goes on for 20 s, and a first step of 20 ms saw none of that.
#[test]
fn an_oscillation_that_starts_at_a_corner_is_not_stepped_over() {
    let (r, l, c, slope) = (1e-3, 1e-7, 1e-5, 1e4);
    let circuit = bench("R1 a b 1e-3\nL1 b c 1e-7\nC1 c 0 1e-5", &[dc("V1", "a", "0", 48.0), ramp("I1", "c", "0", 1e-4, 1.0)]);
    let initial = [("C1", 48.0 + r * c * r * slope - l * slope), ("L1", -c * r * slope)];
    let set = solved(&circuit, &with_initial(20.0, &initial));
    let decay = r / (2.0 * l);
    let omega = (1.0 / (l * c) - decay * decay).sqrt();
    let current = |time: f64| {
        let late = time - 1e-4;
        if late <= 0.0 {
            return slope * time - c * r * slope;
        }
        let (sin, cos) = (omega * late).sin_cos();
        1.0 + (-decay * late).exp() * ((slope - decay * c * r * slope) / omega * sin - c * r * slope * cos)
    };
    let peak = real(&set, "i(l1)").iter().copied().fold(0.0, f64::max);
    assert!((1.009..1.011).contains(&peak), "{peak}");
    let [_, line] = errors(&set, "i(l1)", current);
    assert!(line <= 1e-3 * peak, "{line:e}");
}

/// The steps right after a corner are so short that the rounding of the source values to `f64` would be
/// 1e-5 of their change.
#[test]
fn the_current_of_a_ramp_is_steady_in_the_shortest_steps() {
    let ramp = SourceValue::PiecewiseLinear(vec![(0.0, 0.3), (1.7e-3, 1.1)]);
    let set = solved(&bench("C1 a 0 3.3e-9", &[source("V1", "a", "0", ramp)]), &TransientSetup::new(1.7e-3));
    for current in &real(&set, "i(v1)")[1..] {
        close(*current, -3.3e-9 * 0.8 / 1.7e-3, 1e-20);
    }
}

/// The same for a sine, in the steps after a corner of another source.
#[test]
fn the_current_of_a_sine_is_smooth_after_a_corner_of_another_source() {
    let sine = SourceValue::Sine { offset: 0.3, amplitude: 1.0, frequency_hz: 1e6, delay: 0.0 };
    let other = SourceValue::PiecewiseLinear(vec![(0.0, 0.0), (1.3e-7, 1.0)]);
    let set = solved(&bench("C1 a 0 1e-9\nR1 b 0 1e3", &[source("V1", "a", "0", sine), source("V2", "b", "0", other)]), &TransientSetup::new(1e-6));
    let shortest: Vec<_> = sweep(&set).iter().zip(real(&set, "i(v1)")).filter(|(time, _)| (1.300_000_1e-7..1.3001e-7).contains(*time)).collect();
    assert!(shortest.len() > 8, "{}", shortest.len());
    for (time, current) in shortest {
        let omega = 2.0 * PI * 1e6;
        close(*current, -1e-9 * omega * (omega * time).cos(), 1e-10 * 1e-9 * omega);
    }
}

/// 1 mF and 1 Mohm: in the shortest first step of 1 us the capacitor would hide the resistor that ties it
/// to ground.
#[test]
fn a_time_constant_far_above_the_stop_time_does_not_stop_the_run() {
    let circuit = bench("R1 in a 1e3\nC1 a b 1e-3\nR2 b 0 1e6", &[ramp("V1", "in", "0", 1e-7, 1.0)]);
    let set = solved(&circuit, &TransientSetup::new(1e-6));
    let [_, line] = errors(&set, "v(b)", |time| (time / 1e-7).min(1.0) / 1.001);
    assert!(line <= 1e-3, "{line:e}");
}

/// Only R3 and L1 lead from the capacitors to ground, and in the shortest steps the inductor lets nothing
/// through. Which steps `f64` cannot solve was misjudged: the shortest of all seemed fine, so the run began
/// there and was refused on the way to longer ones.
#[test]
fn capacitors_behind_an_inductor_do_not_stop_the_run() {
    let text = "R1 a b 9.6e4\nR2 c a 64\nC1 c a 8.2e-9\nR3 d a 6.7e3\nR4 e c 8.2e4\nC2 b e 9.6e-10\nL1 d g 1.9e-8\nR5 g 0 25";
    let circuit = bench(text, &[ramp("I1", "0", "d", 3.75e-7, 4e-3)]);
    let set = solved(&circuit, &TransientSetup::new(2e-6));
    close(real(&set, "v(g)")[sweep(&set).len() - 1], 0.1, 1e-4);
    // Whatever the circuit is, steps shorter than one that is lost are lost too.
    let mna = circuit.mna();
    let solved: Vec<_> = (20..110).map(|halvings| Stepper::new(&mna, length(1.0, halvings), &LIMITS).is_ok()).collect();
    assert!(solved[0] && solved.is_sorted_by(|longer, shorter| longer >= shorter), "{solved:?}");
}

/// Only L1 leads to ground, and lets next to nothing through in a step of 2^-36 of the stop time, although
/// every time constant is far below the stop time. The first step after the corner is then longer, and the
/// jump of `v(b)` is spread over it: the sample at its end has the value after the jump.
#[test]
fn the_first_step_is_longer_where_only_an_inductor_leads_to_ground() {
    let stop = 1.5e-6;
    let bent = SourceValue::PiecewiseLinear(vec![(0.0, 0.0), (1e-7, 0.0), (1.5e-7, 1e-2)]);
    let circuit = bench("L1 b 0 1u\nR1 a b 50\nC1 a b 100p", &[source("I1", "0", "a", bent)]);
    let short = Stepper::new(&circuit.mna(), FIRST * stop, &LIMITS);
    assert!(matches!(short, Err(Failure::IllConditioned { .. })));
    let set = solved(&circuit, &TransientSetup::new(stop));
    let corner = sweep(&set).iter().position(|time| *time == 1e-7).expect("the corner is a sample");
    let first = sweep(&set)[corner + 1] - 1e-7;
    assert!(first > 1e3 * FIRST * stop && first < 1e-6 * stop, "{first:e}");
    close(real(&set, "v(b)")[corner], 0.0, 1e-12);
    close(real(&set, "v(b)")[corner + 1], 1e-6 * 1e-2 / 5e-8, 1e-9);
}

/// The voltage across the inductor rises to 0.35 mV within 4e-14 s, on a net that reaches 16 kV. That is
/// not worth a step, although the voltage is 0 at the start.
#[test]
fn a_detail_at_the_start_of_a_large_signal_takes_no_steps() {
    let circuit = bench("R1 a 0 4e6\nR2 b 0 8e3\nL1 a b 1.6e-7", &[ramp("I1", "0", "a", 9e-4, 2.0)]);
    let [accepted, tried] = steps(&solved(&circuit, &TransientSetup::new(2.7e-3)));
    assert!(tried <= 80 && tried - accepted <= 2, "{accepted} {tried}");
}

/// Dense matrices `G` and `C`, with one pair of columns for each source value at each corner.
struct Reference {
    unknowns: Vec<String>,
    advance: Vec<Vec<f64>>,
    keep: Vec<Vec<f64>>,
}

impl Reference {
    /// The trapezoidal rule with one fixed step: `(2C/h + G) x1 = (2C/h - G) x0 + b0 + b1`.
    fn new(circuit: &Bench, step: f64) -> Self {
        let unknowns = circuit.mna().unknowns().to_vec();
        let zeros = vec![Complex::ZERO; circuit.sources.len()];
        let (still, _) = circuit.equations(&unknowns, 0.0, &zeros);
        let (moving, _) = circuit.equations(&unknowns, 1.0, &zeros);
        let combine = |sign: f64| -> Vec<Vec<f64>> {
            let row = |(still, moving): (&Vec<Complex>, &Vec<Complex>)| {
                still.iter().zip(moving).map(|(still, moving)| 2.0 / step * moving.im + sign * still.re).collect()
            };
            still.iter().zip(&moving).map(row).collect()
        };
        let matrix: Vec<Vec<_>> = combine(1.0).iter().map(|row| row.iter().copied().map(Complex::real).collect()).collect();
        let mut advance = vec![vec![0.0; unknowns.len()]; unknowns.len()];
        for column in 0..unknowns.len() {
            let mut unit = vec![Complex::ZERO; unknowns.len()];
            unit[column] = Complex::ONE;
            for (row, value) in advance.iter_mut().zip(dense(matrix.clone(), unit).expect("a step is regular")) {
                row[column] = value.re;
            }
        }
        Self { unknowns, advance, keep: combine(-1.0) }
    }
}

fn times(matrix: &[Vec<f64>], x: &[f64]) -> Vec<f64> {
    matrix.iter().map(|row| row.iter().zip(x).map(|(a, x)| a * x).sum()).collect()
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(12))]

    /// Random ladders with random straight-line sources, against 2^14 trapezoidal steps written here.
    #[test]
    fn random_circuits_match_a_fixed_step_reference(
        stages in prop::collection::vec((0usize..3, 100u32..2000, 1u32..20), 1..4),
        corners in prop::collection::vec(-3i32..=3, 3),
        pushed in -2i32..=2,
    ) {
        let mut text = Vec::new();
        for (index, (kind, r, storage)) in stages.iter().enumerate() {
            let (from, to) = (format!("n{index}"), format!("n{}", index + 1));
            if *kind == 2 {
                text.push(format!("Rs{index} {from} m{index} {r}\nLs{index} m{index} {to} {storage}e-8\nRm{index} {from} {to} 9e3"));
            } else {
                text.push(format!("Rs{index} {from} {to} {r}"));
            }
            text.push(format!("Cp{index} {to} 0 {storage}e-13\nRp{index} {to} 0 7e3"));
        }
        // Corners at the quarters of 4 ns, where the reference has steps too.
        let shape = |scale: f64| {
            let points = corners.iter().enumerate().map(|(index, value)| ((index as f64 + 1.0) * 1e-9, f64::from(*value) * scale));
            SourceValue::PiecewiseLinear([(0.0, 1.0 * scale)].into_iter().chain(points).collect())
        };
        let sources = [source("V1", "n0", "0", shape(1.0)), source("I1", "0", "n1", shape(f64::from(pushed) * 1e-3 + 1e-6))];
        let circuit = bench(&text.join("\n"), &sources);
        let set = solved(&circuit, &TransientSetup::new(4e-9));

        const STEPS: usize = 1 << 14;
        let step = 4e-9 / STEPS as f64;
        let reference = Reference::new(&circuit, step);
        let line = Timeline::new(WHAT, &sources, 4e-9, 100).expect("the sources are valid");
        let right = |index: usize| {
            let quarter = (index / (STEPS / 4)).min(3);
            let part = (index - quarter * (STEPS / 4)) as f64 / (STEPS / 4) as f64;
            let values: Vec<_> = line.pieces(quarter).iter().map(|piece| Complex::real(piece.at(part).hi)).collect();
            circuit.equations(&reference.unknowns, 0.0, &values).1.iter().map(|value| value.re).collect::<Vec<_>>()
        };
        let mut x: Vec<_> = reference.unknowns.iter().map(|name| real(&set, name)[0]).collect();
        let mut before = right(0);
        let watched: Vec<_> = covered(&circuit.mna()).iter().map(|signal| signal.unknown).collect();
        let sample = |name: &str, time: f64| {
            let (times, values) = (sweep(&set), real(&set, name));
            let next = times.partition_point(|sample| *sample < time).clamp(1, times.len() - 1);
            let part = (time - times[next - 1]) / (times[next] - times[next - 1]);
            values[next - 1] + (values[next] - values[next - 1]) * part
        };
        for index in 1..=STEPS {
            let after = right(index);
            let sum: Vec<_> = times(&reference.keep, &x).iter().zip(before.iter().zip(&after)).map(|(kept, (before, after))| kept + before + after).collect();
            x = times(&reference.advance, &sum);
            before = after;
            if index % 97 == 0 || index == STEPS {
                for &unknown in &watched {
                    let name = &reference.unknowns[unknown];
                    let peak = real(&set, name).iter().fold(0.0f64, |peak, value| peak.max(value.abs()));
                    let error = (sample(name, index as f64 * step) - x[unknown]).abs();
                    prop_assert!(error <= 1.05e-3 * peak + 1e-6, "{name} is off by {error:e} of {peak:e} in\n{}", circuit.text);
                }
            }
        }
    }
}

/// A source of 0 V in series with each capacitor measures its current, so that the currents at every net
/// can be added up from the samples alone.
#[test]
fn currents_add_up_at_every_sample() {
    let text = "R1 in a 1e3\nC1 p 0 2e-12\nL1 a b 1e-7\nR2 b c 50\nC2 q 0 1e-12\nR3 c 0 5e3";
    let sources = [ramp("V1", "in", "0", 1e-9, 1.0), dc("Vp", "a", "p", 0.0), dc("Vq", "c", "q", 0.0), ramp("I1", "0", "c", 2e-9, 1e-3)];
    let set = solved(&bench(text, &sources), &TransientSetup::new(1e-8));
    let samples: Vec<Vec<f64>> = ["v(in)", "v(a)", "v(b)", "v(c)", "i(v1)", "i(vp)", "i(vq)", "i(l1)"].map(|name| real(&set, name).to_vec()).to_vec();
    for (index, time) in sweep(&set).iter().enumerate() {
        let [input, a, b, c, v1, vp, vq, l1] = std::array::from_fn(|signal| samples[signal][index]);
        let pushed = 1e-3 * (time / 2e-9).min(1.0);
        let nets =
            [vec![v1, (input - a) / 1e3], vec![(a - input) / 1e3, l1, vp], vec![-l1, (b - c) / 50.0], vec![(c - b) / 50.0, vq, c / 5e3, -pushed]];
        for currents in nets {
            // The voltages are rounded to `f64`, which 50 ohm turns into up to 1e-17 A.
            let size = currents.iter().map(|current| current.abs()).sum::<f64>();
            assert!(currents.iter().sum::<f64>().abs() <= 1e-12 * size + 1e-17, "{currents:?} at {time:e}");
        }
    }
}

/// A clock that is at 0 V half of the time drives a divider with a net that carries no current. At 0 V,
/// what rounding has left of the voltages shrinks with each step to the end of the range of `f64`. The run
/// was refused there, for equations that are singular.
#[test]
fn a_circuit_whose_source_returns_to_zero_goes_on() {
    let clock = SourceValue::Pulse { initial: 0.0, pulsed: 1.8, delay: 1e-9, rise: 1e-10, width: 4.9e-9, fall: 1e-10, period: Some(1e-8) };
    let circuit = bench("R1 in a 50\nR2 a 0 5.6\nR3 b a 62", &[source("V1", "in", "0", clock)]);
    let set = solved(&circuit, &TransientSetup::new(4e-8));
    for (index, time) in sweep(&set).iter().enumerate() {
        let input = real(&set, "v(in)")[index];
        close(real(&set, "v(b)")[index], input * 5.6 / 55.6, 1e-15);
        if (6.1e-9..=1.1e-8).contains(time) {
            assert_eq!(input, 0.0, "at {time:e}");
        }
    }
}

/// The voltages of most nets are 0 at all times. The rounding in them must not stop the run.
#[test]
fn nets_that_stay_at_zero_do_not_stop_the_run() {
    let text = "R1 a 0 84.9\nR2 b a 999\nR3 c a 9981\nR4 d a 35.9\nR5 e c 123\nRx a c 514\nC1 c 0 9.5e-14";
    let set = solved(&bench(text, &[ramp("V1", "c", "e", 2.7e-9, -0.25)]), &TransientSetup::new(1e-8));
    for net in ["a", "b", "c", "d"] {
        assert!(real(&set, &format!("v({net})")).iter().all(|value| value.abs() < 1e-20));
    }
    close(real(&set, "v(e)")[sweep(&set).len() - 1], 0.25, 1e-15);
}

#[test]
fn equal_runs_give_equal_bytes() {
    let circuit = bench("R1 a b 20\nL1 b c 1e-6\nC1 c 0 1e-9", &[ramp("V1", "a", "0", 1e-9, 1.0)]);
    let setup = TransientSetup::new(1e-6);
    let bits = |set: &WaveformSet| real(set, "v(c)").iter().map(|value| value.to_bits()).collect::<Vec<_>>();
    let (first, second) = (solved(&circuit, &setup), solved(&circuit, &setup));
    assert_eq!(first, second);
    assert_eq!(bits(&first), bits(&second));
}

/// Without storage the result is the operating point at each time.
#[test]
fn a_circuit_without_storage_follows_its_source() {
    let sources: [Source; 1] = [ramp("V1", "a", "0", 1e-9, 2.0)];
    let set = solved(&bench("R1 a b 1e3\nR2 b 0 3e3", &sources), &TransientSetup::new(4e-9));
    for (time, value) in sweep(&set).iter().zip(real(&set, "v(b)")) {
        close(*value, 1.5 * (time / 1e-9).min(1.0), 1e-15);
    }
}
