//! The native solver beside ngspice.
//!
//! The comparison is ignored, because it needs an installed ngspice. It takes about a minute, and up to 15 where other
//! programs keep the processors busy:
//!
//! ```text
//! cargo test --profile ci -p siliconcraft-spice --test against_ngspice -- --ignored --nocapture
//! ```
//!
//! ngspice runs as a separate program: directly on Linux, inside WSL on Windows. `ngspice.rs` has the variables that
//! choose another program or distribution.
//!
//! # What is compared
//!
//! Every signal that the programs give: the voltages of all nets, and the currents of voltage sources and inductors,
//! which both count from plus to minus through the element. A result that has a signal more or less than the other
//! fails.
//!
//! - **Operating point and AC**: every value, real and imaginary part, at the frequencies of ngspice. These must be
//!   those of [`FrequencyGrid`](siliconcraft_spice::FrequencyGrid) within 1e-9. [`STILL`] is allowed.
//! - **Transient at the default accuracy**, within the tolerance that the documentation promises, [`DEFAULT`]. The
//!   straight lines between the native samples are compared at every sample of ngspice, and those between the samples
//!   of ngspice at every native sample, there without the signals that can jump. ngspice takes at least 20,000 steps,
//!   so its lines add an error of less than 1e-5 of the peak.
//! - **Transient at a relative accuracy of 1e-5**, within [`STRICT`], at every sample of ngspice. That is the native
//!   tolerance plus as much again for the error of ngspice.
//! - **ngspice with itself**: with twice the step and ten times the tolerances, within [`COARSER_SPREAD`], and with the
//!   Gear rule, within [`SPREAD`]. The method is of second order, so for signals that cannot jump the reference is about
//!   three times closer to the true waveform than to the run with twice the step.
//!
//! In a transient, a tolerance is a part of the largest magnitude of the signal plus a small fixed amount. The native
//! tolerance does not cover the currents of voltage sources and the few voltages that can jump. They have limits of
//! their own, `jumping`, which are not promised anywhere. Those of ngspice are less exact too: its step after a corner
//! has an error in the current of a capacitor, and where a voltage source sets the voltage of that capacitor, the
//! trapezoidal rule carries it on with changing sign and never loses it. That error is in proportion to the step: in
//! `random 36` it is 7.7e-5 of the peak in the reference, 1.5e-4 with twice the step and 1.9e-5 with a quarter of it. The
//! Gear rule loses it. So these signals may move further with twice the step.
//!
//! # What is left out
//!
//! - ngspice can step to 1e-17 s after a corner of a source, inside the first native step. A signal that jumps does so
//!   along that step. Samples there are left out for signals that can jump, and such a step may be at most
//!   [`FIRST_STEP`] of the stop time.
//! - ngspice does not end a step where a sine starts. So its straight lines are not compared where they pass over a
//!   corner, and neither are its runs with each other within one step of a corner.
#![allow(clippy::expect_used, clippy::panic)] // The helpers are test code, but Clippy only sees that in a #[test].

mod circuits;
mod comparison;
mod deck;
mod ngspice;

use circuits::{Circuit, ONCE, made, pulse, random, source};
use comparison::{Allowance, Distance, corners, moving, real, still, sweep};
use deck::{OUTPUT_STEPS, Settings, deck};
use ngspice::Batch;
use siliconcraft_netlist::{Dialect, parse};
use siliconcraft_spice::{Accuracy, FrequencyGrid, Mna, Source, SourceValue, TransientSetup, ac, build_mna, operating_point, transient};
use siliconcraft_waveform::{Complex, Values, WaveformSet};

/// Parts of the value, and of the largest voltage or current in the circuit at that frequency. ngspice calculates in
/// `f64`: 1 V across 25 ohm is resolved to 1e-17 A, which is 6e-13 of the smallest source current here.
const STILL: [f64; 2] = [1e-11, 1e-12];
const DEFAULT: Allowance = Allowance { relative: 1e-3, voltage: 1e-6, current: 1e-12, jumping: 2e-3 };
const STRICT: Allowance = Allowance { relative: 2e-5, voltage: 2e-8, current: 2e-14, jumping: 2e-4 };
const SPREAD: Allowance = Allowance { relative: 3e-5, voltage: 3e-8, current: 3e-14, jumping: 1e-4 };
const COARSER_SPREAD: Allowance = Allowance { jumping: 2e-4, ..SPREAD };
const STRICT_ACCURACY: Accuracy = Accuracy { relative: 1e-5, voltage: 1e-8, current: 1e-14 };
/// A circuit in which ngspice loses digits in the AC analysis, and what is allowed there instead of [`STILL`].
/// `the_ac_values_are_exact_where_ngspice_loses_digits` shows that the native values are the right ones.
const INEXACT: (&str, [f64; 2]) = ("random 10", [2e-9, 1e-12]);
/// Of the stop time. Usually it is 2^-36, but longer where only inductors lead to ground.
const FIRST_STEP: f64 = 1e-6;

fn native(circuit: &Circuit) -> Mna {
    let Circuit { name, elements, sources, .. } = circuit;
    let netlist = parse(&format!("{name}\n{elements}\n"), Dialect::Ngspice).unwrap_or_else(|refusal| panic!("{name}: {refusal}\n{elements}"));
    build_mna(&netlist, None, sources).unwrap_or_else(|refusal| panic!("{name}: {refusal}"))
}

fn native_transient(circuit: &Circuit, accuracy: Accuracy) -> WaveformSet {
    let stop = circuit.stop.expect("the circuit has a transient analysis");
    let setup = TransientSetup { initial: circuit.initial(), accuracy, ..TransientSetup::new(stop) };
    transient(&native(circuit), &setup).unwrap_or_else(|refusal| panic!("{}: {refusal}", circuit.name))
}

/// The operating point and the AC analysis of a circuit, where it has them, at the frequencies given.
fn native_still(circuit: &Circuit, frequencies: &[f64]) -> Vec<WaveformSet> {
    let mna = native(circuit);
    let point = circuit.has_operating_point().then(|| operating_point(&mna));
    let sweep = circuit.ac.map(|_| ac(&mna, frequencies));
    point.into_iter().chain(sweep).map(|set| set.unwrap_or_else(|refusal| panic!("{}: {refusal}", circuit.name))).collect()
}

/// What a circuit is compared with.
struct Reference {
    still: Vec<WaveformSet>,
    transient: Option<WaveformSet>,
}

impl Reference {
    fn still(&self, circuit: &Circuit) -> Vec<Distance> {
        let frequencies = self.still.last().map(sweep).unwrap_or_default();
        let ours = native_still(circuit, frequencies);
        assert_eq!(ours.len(), self.still.len(), "{}", circuit.name);
        let allowed = if circuit.name == INEXACT.0 { INEXACT.1 } else { STILL };
        ours.iter().zip(&self.still).flat_map(|(ours, theirs)| still(ours, theirs, allowed)).collect()
    }

    /// The native lines at the samples of the reference.
    fn at_its_samples(&self, circuit: &Circuit, ours: &WaveformSet, allowance: Allowance) -> Vec<Distance> {
        let (Some(theirs), Some(stop)) = (&self.transient, circuit.stop) else { return Vec::new() };
        let corners = corners(&circuit.sources, stop);
        let after_corner = |from: f64| corners.iter().any(|corner| (from - corner).abs() <= 1e-12 * stop);
        moving(ours, theirs, allowance, jumps(circuit), &|name, at, [from, to]| {
            jumps(circuit)(name) && from < at && at < to && to - from <= FIRST_STEP * stop && after_corner(from)
        })
    }

    /// The lines of the reference at the native samples, for the signals that cannot jump.
    fn at_our_samples(&self, circuit: &Circuit, ours: &WaveformSet, allowance: Allowance) -> Vec<Distance> {
        let (Some(theirs), Some(stop)) = (&self.transient, circuit.stop) else { return Vec::new() };
        let without_jumps = |set: &WaveformSet| {
            let signals = set.signals.iter().filter(|signal| !jumps(circuit)(&signal.name)).cloned().collect();
            WaveformSet { signals, ..set.clone() }
        };
        let corners = corners(&circuit.sources, stop);
        let inside = |corner: f64, [from, to]: [f64; 2]| from + 1e-12 * stop < corner && corner < to - 1e-12 * stop;
        moving(&without_jumps(theirs), &without_jumps(ours), allowance, |_| false, &|_, _, around| {
            corners.iter().any(|corner| inside(*corner, around))
        })
    }
}

/// Whether the native tolerance leaves out a signal.
fn jumps(circuit: &Circuit) -> impl Fn(&str) -> bool + '_ {
    |name| name.starts_with("i(v") || circuit.jumping.contains(&name)
}

/// How far another run of ngspice lies from the reference.
fn spread(circuit: &Circuit, reference: &WaveformSet, other: &WaveformSet, allowance: Allowance) -> Vec<Distance> {
    let stop = circuit.stop.expect("the circuit has a transient analysis");
    let corners = corners(&circuit.sources, stop);
    let step = stop / Settings::COARSER.steps;
    moving(reference, other, allowance, jumps(circuit), &|_, at, _| corners.iter().any(|corner| (at - corner).abs() <= step))
}

/// The same circuit with one mistake in it, and what the mistake is.
struct Fault {
    what: String,
    circuit: Circuit,
    /// Whether it can only be seen in an AC analysis.
    ac: bool,
}

type Change = fn(&mut Source);

/// One percent more in each element value, each source value and all times of each source, a hundredth less of each
/// phase, and each source turned around. Elements with both ends on one net have no effect and are left out.
fn faults(circuit: &Circuit) -> Vec<Fault> {
    const MORE: f64 = 1.01;
    let mut found = Vec::new();
    for line in circuit.elements.lines().filter(|line| line.starts_with(['R', 'C', 'L'])) {
        let words: Vec<_> = line.split_whitespace().collect();
        let [name, plus, minus, value] = words[..] else { panic!("{}: {line:?} is not an element with one value", circuit.name) };
        if plus != minus {
            let wrong = format!("{name} {plus} {minus} {{{MORE}*({})}}", value.trim_matches(['{', '}']));
            let elements = circuit.elements.lines().map(|other| if other == line { &wrong } else { other }).collect::<Vec<_>>().join("\n");
            found.push(Fault { what: name.into(), circuit: Circuit { elements, ..circuit.clone() }, ac: false });
        }
    }
    let changes: [(&str, bool, Change); 5] = [
        ("direction", false, |source| std::mem::swap(&mut source.plus, &mut source.minus)),
        ("value", false, |source| match &mut source.value {
            SourceValue::Dc(value) => *value *= MORE,
            SourceValue::Pulse { initial: a, pulsed: b, .. } | SourceValue::Sine { offset: a, amplitude: b, .. } => [*a, *b] = [*a * MORE, *b * MORE],
            SourceValue::PiecewiseLinear(points) => points.iter_mut().for_each(|(_, value)| *value *= MORE),
        }),
        ("times", false, |source| match &mut source.value {
            SourceValue::Dc(_) => {}
            SourceValue::Pulse { delay, rise, width, fall, period, .. } => {
                [delay, rise, width, fall].into_iter().chain(period).for_each(|time| *time *= MORE);
            }
            SourceValue::PiecewiseLinear(points) => points.iter_mut().for_each(|(time, _)| *time *= MORE),
            SourceValue::Sine { frequency_hz, delay, .. } => [*frequency_hz, *delay] = [*frequency_hz / MORE, *delay * MORE],
        }),
        ("AC magnitude", true, |source| source.ac.iter_mut().for_each(|ac| ac.magnitude *= MORE)),
        ("AC phase", true, |source| source.ac.iter_mut().for_each(|ac| ac.phase_degrees /= MORE)),
    ];
    for (what, ac, change) in changes {
        for index in 0..circuit.sources.len() {
            let mut wrong = circuit.clone();
            change(&mut wrong.sources[index]);
            // Such as the times of a constant source, or a value of 0.
            if wrong.sources != circuit.sources {
                found.push(Fault { what: format!("{what} of {}", circuit.sources[index].name), circuit: wrong, ac });
            }
        }
    }
    found
}

/// The largest part of what is allowed.
fn worst(found: &[Distance]) -> f64 {
    found.iter().map(|distance| if distance.part.is_nan() { f64::INFINITY } else { distance.part }).fold(0.0, f64::max)
}

/// How many faults a circuit was given, and those that the comparison does not notice.
///
/// A transient must notice each one by itself, but for those of the AC values. An AC analysis must notice those and
/// each wrong element. Without a transient, the operating point and the AC analysis must notice every fault.
fn unnoticed(circuit: &Circuit, reference: &Reference, accuracy: Accuracy, allowance: Allowance) -> (usize, Vec<String>) {
    let mut missed = Vec::new();
    let faults = faults(circuit);
    let count = faults.len();
    for Fault { what, circuit: wrong, ac } in faults {
        let element = what.starts_with(['R', 'C', 'L']);
        let without_time = ac || circuit.stop.is_none() || (element && circuit.ac.is_some());
        if without_time && worst(&reference.still(&wrong)) <= 1.0 {
            missed.push(format!("{}: AC and operating point with a wrong {what}", circuit.name));
        }
        if !ac && circuit.stop.is_some() {
            let part = worst(&reference.at_its_samples(&wrong, &native_transient(&wrong, accuracy), allowance));
            if part <= 1.0 {
                missed.push(format!("{}: transient with a wrong {what}, {part:.2} of what is allowed", circuit.name));
            }
        }
    }
    (count, missed)
}

#[test]
#[ignore = "needs ngspice, see the top of this file"]
fn the_native_solver_agrees_with_ngspice() {
    let by_hand = made();
    let circuits: Vec<_> = by_hand.iter().cloned().chain(random(40, 1)).collect();
    let mut batch = Batch::new("results");
    for (index, circuit) in circuits.iter().enumerate() {
        let raw = format!("{index}.raw");
        batch.add(&deck(circuit, Settings::REFERENCE), deck::still(circuit).into_iter().chain(deck::transient(circuit, Settings::REFERENCE)), &raw);
        for other in [Settings::COARSER, Settings::GEAR] {
            batch.add(&deck(circuit, other), deck::transient(circuit, other), &raw);
        }
    }
    let results = batch.run();
    println!(
        "{} on {} circuits. The largest part of what is allowed, for signals that cannot jump and for those that can:",
        results.version(),
        circuits.len()
    );
    println!("{:42} {:>9} {:>15} {:>15} {:>15} {:>15} {:>9}", "", "op and AC", "twice the step", "Gear", "default", "strict", "backwards");
    let mut problems: Vec<String> = results.complaints().into_iter().map(|line| format!("ngspice says: {line}")).collect();
    let mut planted = 0;
    for (index, circuit) in circuits.iter().enumerate() {
        let mut sets = results.read(&format!("{index}.raw"));
        let stills = deck::still(circuit).len();
        let mut transients = sets.split_off(stills).into_iter();
        let reference = Reference { still: sets, transient: transients.next() };
        let mut row = vec![("operating point and AC", reference.still(circuit))];
        if let (Some(grid), Some(theirs)) = (circuit.ac, reference.still.last()) {
            let ours = grid.frequencies().expect("the grid is valid");
            assert_eq!(ours.len(), sweep(theirs).len(), "{}", circuit.name);
            for (ours, theirs) in ours.iter().zip(sweep(theirs)) {
                assert!((ours - theirs).abs() <= 1e-9 * ours, "{}: {ours:e} and {theirs:e} Hz", circuit.name);
            }
        }
        if let Some(theirs) = &reference.transient {
            let [ours, strict] = [Accuracy::default(), STRICT_ACCURACY].map(|accuracy| native_transient(circuit, accuracy));
            for (what, allowance) in [("ngspice with twice the step", COARSER_SPREAD), ("ngspice with the Gear rule", SPREAD)] {
                row.push((what, spread(circuit, theirs, &transients.next().expect("three runs"), allowance)));
            }
            row.push(("default accuracy", reference.at_its_samples(circuit, &ours, DEFAULT)));
            row.push(("strict accuracy", reference.at_its_samples(circuit, &strict, STRICT)));
            row.push(("default accuracy at the native samples", reference.at_our_samples(circuit, &ours, DEFAULT)));
        }
        let mut text = format!("{:42}", circuit.name);
        for (column, (what, found)) in row.iter().enumerate() {
            let (jumping, others): (Vec<_>, Vec<_>) = found.iter().cloned().partition(|distance| jumps(circuit)(&distance.signal));
            text += &match column {
                0 | 5 => format!(" {:9.3}", worst(found)),
                _ => format!(" {:7.3} {:7.3}", worst(&others), worst(&jumping)),
            };
            problems.extend(
                found
                    .iter()
                    .filter(|distance| distance.part.is_nan() || distance.part > 1.0)
                    .map(|distance| format!("{}, {what}: {distance}", circuit.name)),
            );
        }
        println!("{text}");
        if index < by_hand.len() {
            let (count, missed) = unnoticed(circuit, &reference, STRICT_ACCURACY, STRICT);
            planted += count;
            problems.extend(missed.into_iter().map(|fault| format!("not noticed: {fault}")));
        }
    }
    println!("{planted} planted faults");
    let place = results.directory.display();
    assert!(problems.is_empty(), "{} problems, and the files of ngspice are in {place}:\n{}", problems.len(), problems.join("\n"));
    results.remove();
}

/// A source beside a resistor, for what differs in the meaning of a source.
fn alone(value: SourceValue) -> Circuit {
    Circuit::new("a source", "R1 a 0 1k", vec![source("V1", "a", "0", value)]).until(1e-6)
}

fn value(set: &WaveformSet, signal: &str, sample: usize) -> f64 {
    real(set.signals.iter().find(|other| other.name == signal).unwrap_or_else(|| panic!("no {signal}")))[sample]
}

/// Where the two programs give one input another meaning. The documentation of the crate lists these.
#[test]
#[ignore = "needs ngspice, see the top of this file"]
fn ngspice_defines_some_things_in_another_way() {
    let stop = 1e-6;
    let output_step = stop / OUTPUT_STEPS;
    // A card, and the native value with the same waveform.
    let points = |points: &[(f64, f64)]| SourceValue::PiecewiseLinear(points.to_vec());
    let sources = [
        // An edge of 0 takes one output step.
        ("PULSE(0 1 1e-7 0 0 3e-7 8e-7)", pulse(0.0, 1.0, [1e-7, output_step, 3e-7, output_step, 8e-7])),
        // A missing width is the stop time, and so is one of 0.
        ("PULSE(0 1 1e-7 1e-8 1e-8)", pulse(0.0, 1.0, [1e-7, 1e-8, stop, 1e-8, ONCE])),
        ("PULSE(0 1 1e-7 1e-8 1e-8 0)", pulse(0.0, 1.0, [1e-7, 1e-8, stop, 1e-8, ONCE])),
        // A pulse longer than its period is cut off by the next one.
        (
            "PULSE(0 1 1e-7 1e-7 1e-7 3e-7 4e-7)",
            points(&[(0.0, 0.0), (1e-7, 0.0), (2e-7, 1.0), (5e-7, 1.0), (5.001e-7, 0.001), (6e-7, 1.0), (9e-7, 1.0), (9.001e-7, 0.001), (1e-6, 1.0)]),
        ),
        // The first value holds from 0.
        ("PWL(2e-7 0.5 4e-7 1)", points(&[(0.0, 0.5), (2e-7, 0.5), (4e-7, 1.0)])),
        // The DC value is for the operating point only.
        ("DC 3 PULSE(1 2 1e-7 1e-8 1e-8 3e-7 8e-7)", pulse(1.0, 2.0, [1e-7, 1e-8, 3e-7, 1e-8, 8e-7])),
    ];
    let mut batch = Batch::new("definitions");
    let run = |circuit: &Circuit| deck::transient(circuit, Settings::REFERENCE);
    for (index, (card, value)) in sources.iter().enumerate() {
        let circuit = alone(value.clone());
        let text = deck(&Circuit { sources: Vec::new(), elements: format!("R1 a 0 1k\nV1 a 0 {card}"), ..circuit.clone() }, Settings::REFERENCE);
        batch.add(&text, ["op".into()].into_iter().chain(run(&circuit)), &format!("source{index}.raw"));
    }

    // With `uic`, C2 starts at 0 because it has no `ic=`.
    let chain = "R1 in a 1k\nC1 a 0 1n\nR2 a b 1k\nC2 b 0 1n";
    let held = |values: &[(&str, f64)]| Circuit::new("one initial value", chain, vec![circuits::dc("V1", "in", "0", 1.0)]).from(values).until(1e-5);
    batch.add(&deck(&held(&[("C1", 0.2)]), Settings::REFERENCE), run(&held(&[("C1", 0.2)])), "uic.raw");

    // A sine that starts late, across a capacitor. With tight tolerances ngspice stops there.
    let late = Circuit {
        tight: false,
        ..Circuit::new(
            "late sine",
            "C1 a 0 1n\nR1 a 0 1k",
            vec![source("V1", "a", "0", SourceValue::Sine { offset: 0.0, amplitude: 1.0, frequency_hz: 1e6, delay: 1.03e-7 })],
        )
        .until(1e-6)
    };
    for settings in [Settings::REFERENCE, Settings::GEAR] {
        batch.add(&deck(&late, settings), run(&late), "late.raw");
    }

    // The points of a grid that does not end on a whole step.
    let resistor = "a grid\nV1 a 0 AC 1\nR1 a 0 1k\n.end\n";
    batch.add(resistor, ["ac dec 10 1e3 2e5".into(), "ac dec 1 1e3 9e4".into(), "ac oct 3 1e3 1.1e4".into()], "grid.raw");

    // A thousandth of an ohm before a million.
    let far_apart = Circuit::new(
        "far apart",
        "RS in a 1M\nR1 a out 1MEG\nR2 out 0 470K\nC1 out 0 2.2P",
        vec![Source { ac: Some(siliconcraft_spice::AcStimulus { magnitude: 1.0, phase_degrees: 0.0 }), ..circuits::dc("V1", "in", "0", 0.0) }],
    );
    batch.add(&deck(&far_apart, Settings::REFERENCE), ["ac lin 1 1584.9 1584.9".into()], "far.raw");

    let results = batch.run();
    assert!(results.complaints().is_empty(), "{:?}", results.complaints());

    for (index, (card, value)) in sources.iter().enumerate() {
        let sets = results.read(&format!("source{index}.raw"));
        let [point, theirs] = &sets[..] else { panic!("{card}: {} results", sets.len()) };
        let circuit = alone(value.clone());
        let ours = native_transient(&circuit, STRICT_ACCURACY);
        // The cut-off pulse falls within 0.1 ns here and at once in ngspice.
        let falls = |at: f64| index == 3 && [5e-7, 9e-7].iter().any(|fall| (-1e-18..=1e-10).contains(&(at - fall)));
        let found = moving(&ours, theirs, STRICT, |_| false, &|_, at, _| falls(at));
        assert!(worst(&found) <= 1.0, "{card}: {found:?}");
        let expected = if card.starts_with("DC") { 3.0 } else { self::value(&ours, "v(a)", 0) };
        assert!((self::value(point, "v(a)", 0) - expected).abs() <= 1e-12, "{card}");
    }
    for (refused, reason) in [
        (pulse(0.0, 1.0, [1e-7, 0.0, 3e-7, 1e-8, 8e-7]), "rise"),
        (pulse(0.0, 1.0, [1e-7, 1e-7, 3e-7, 1e-7, 4e-7]), "period"),
        (points(&[(2e-7, 0.5), (4e-7, 1.0)]), "0"),
    ] {
        let circuit = alone(refused);
        let refusal =
            build_mna(&parse("a source\nR1 a 0 1k\n", Dialect::Ngspice).expect("a netlist"), None, &circuit.sources).expect_err("another meaning");
        assert!(refusal.to_string().contains(reason), "{refusal}");
    }

    // Native, C2 starts at rest: at the voltage of C1.
    let theirs = &results.read("uic.raw")[0];
    assert!(self::value(theirs, "v(b)", 0) < 1e-3);
    let ours = native_transient(&held(&[("C1", 0.2)]), STRICT_ACCURACY);
    assert!((self::value(&ours, "v(b)", 0) - 0.2).abs() < 1e-12);
    let both = held(&[("C1", 0.2), ("C2", 0.0)]);
    let reference = Reference { still: Vec::new(), transient: Some(theirs.clone()) };
    let found = reference.at_its_samples(&both, &native_transient(&both, STRICT_ACCURACY), STRICT);
    assert!(worst(&found) <= 1.0, "{found:?}");

    // The current through the capacitor by its closed form, 5 ns after the start and later.
    let current = |time: f64| {
        let omega = 2.0 * std::f64::consts::PI * 1e6;
        let (sin, cos) = (omega * (time - 1.03e-7)).sin_cos();
        -(1e-9 * omega * cos + 1e-3 * sin)
    };
    let error = |set: &WaveformSet| {
        let samples = sweep(set).iter().zip(real(set.signals.iter().find(|signal| signal.name == "i(v1)").expect("the current")));
        samples.filter(|(time, _)| **time > 1.08e-7).map(|(time, value)| (value - current(*time)).abs() / 6.4e-3).fold(0.0, f64::max)
    };
    let [trapezoidal, gear] = &results.read("late.raw")[..] else { panic!("two results") };
    let errors = [trapezoidal, gear, &native_transient(&late, STRICT_ACCURACY)].map(error);
    println!(
        "a late sine across a capacitor: errors of {:.1e} by the trapezoidal rule, {:.1e} by the Gear rule, {:.1e} native",
        errors[0], errors[1], errors[2]
    );
    assert!(errors[0] > 0.1 && errors[1] < 1e-4 && errors[2] < 2e-4, "{errors:?}");

    // ngspice makes the steps of a decade grid longer to end at the stop, and stops an octave grid before it.
    let [decades, coarse, octaves] = &results.read("grid.raw")[..] else { panic!("three results") };
    let ours = |grid: FrequencyGrid| grid.frequencies().expect("a valid grid");
    let native = ours(FrequencyGrid::Decade { points_per_decade: 10, start_hz: 1e3, stop_hz: 2e5 });
    assert_eq!((sweep(decades).len() + 1, native.last()), (native.len(), Some(&2e5)));
    assert!((sweep(decades)[23] - 2e5).abs() < 1e-6 && sweep(decades)[1] > 1.0001 * native[1]);
    // One step of 90 times, where 10 times was asked for.
    assert!(sweep(coarse).len() == 2 && (sweep(coarse)[1] - 9e4).abs() < 1e-6, "{:?}", sweep(coarse));
    assert_eq!(ours(FrequencyGrid::Decade { points_per_decade: 1, start_hz: 1e3, stop_hz: 9e4 }), [1e3, 1e4, 9e4]);
    let native = ours(FrequencyGrid::Octave { points_per_octave: 3, start_hz: 1e3, stop_hz: 1.1e4 });
    assert_eq!((sweep(octaves).len() + 1, native.last()), (native.len(), Some(&1.1e4)));

    // ngspice loses digits of the current: 2^-53 of 1 V across 1 mohm is 1e-13 A.
    let exact = {
        let admittance = [1.0 / 470e3, 2.0 * std::f64::consts::PI * 1584.9 * 2.2e-12];
        let size = admittance[0] * admittance[0] + admittance[1] * admittance[1];
        let impedance = [1e-3 + 1e6 + admittance[0] / size, -admittance[1] / size];
        let size = impedance[0] * impedance[0] + impedance[1] * impedance[1];
        [-impedance[0] / size, impedance[1] / size]
    };
    let off = |set: &WaveformSet| match &set.signals.iter().find(|signal| signal.name == "i(v1)").expect("the current").values {
        Values::Complex(values) => {
            let Complex { re, im } = values[0];
            (re - exact[0]).hypot(im - exact[1]) / exact[0].hypot(exact[1])
        }
        Values::Real(_) => panic!("an AC result is complex"),
    };
    let errors = [off(&results.read("far.raw")[0]), off(&ac(&self::native(&far_apart), &[1584.9]).expect("an AC result"))];
    println!("the current through 1 mohm and 1 Mohm: relative errors of {:.1e} by ngspice and {:.1e} native", errors[0], errors[1]);
    assert!(errors[0] < 1e-6 && errors[1] < 1e-14, "{errors:?}");
    results.remove();
}

/// Circuits without one answer. ngspice warns and then gives numbers, with exit code 0.
#[test]
#[ignore = "needs ngspice, see the top of this file"]
fn ngspice_answers_where_the_native_solver_refuses() {
    let volt = || vec![circuits::dc("V1", "in", "0", 1.0)];
    let circuits = [
        Circuit::new("a net between capacitors", "C1 in a 1n\nC2 a 0 1n", volt()),
        Circuit::new("an inductor across a source", "L1 in 0 1u", volt()),
        Circuit::new("inductors in parallel", "R1 in a 1k\nL1 a 0 1u\nL2 a 0 1u", volt()),
        Circuit::new("a current into a capacitor", "C1 a 0 1n", vec![circuits::dc("I1", "0", "a", 1e-3)]),
    ];
    let mut batch = Batch::new("singular");
    for (index, circuit) in circuits.iter().enumerate() {
        batch.add(&deck(circuit, Settings::REFERENCE), ["op".into()], &format!("{index}.raw"));
    }
    let results = batch.run();
    assert_eq!(results.log.matches("source stepping failed").count(), circuits.len(), "{}", results.log);
    // The other comparisons rely on these lines to notice such a run.
    assert!(results.complaints().len() >= circuits.len(), "{:?}", results.complaints());
    for (index, circuit) in circuits.iter().enumerate() {
        assert!(!results.read(&format!("{index}.raw"))[0].signals.is_empty());
        let refusal = operating_point(&native(circuit)).expect_err("there is no single answer");
        println!("{}: {refusal}", circuit.name);
    }
    results.remove();
}

/// Without ngspice: every circuit of the comparison is solved, the two accuracies agree, and the comparison notices
/// faults.
#[test]
fn every_circuit_is_solved_and_faults_are_noticed() {
    for circuit in made().iter().chain(&random(40, 1)) {
        let frequencies = circuit.ac.map(|grid| grid.frequencies().expect("the grid is valid")).unwrap_or_default();
        let transient = circuit.stop.map(|_| native_transient(circuit, STRICT_ACCURACY));
        let reference = Reference { still: native_still(circuit, &frequencies), transient };
        let mut found = reference.still(circuit);
        if circuit.stop.is_some() {
            let ours = native_transient(circuit, Accuracy::default());
            found.extend(reference.at_its_samples(circuit, &ours, DEFAULT));
            found.extend(reference.at_our_samples(circuit, &ours, DEFAULT));
        }
        assert!(worst(&found) <= 1.0, "{}: {found:?}", circuit.name);
        if ["bridge", "several sources", "initial values with a source", "current into an inductor"].contains(&circuit.name.as_str()) {
            let (count, missed) = unnoticed(circuit, &reference, STRICT_ACCURACY, STRICT);
            assert!(count > 5 && missed.is_empty(), "{missed:?}");
        }
    }
}

/// `C1` has no effect on an operating point, and that is the only analysis here.
#[test]
fn a_fault_that_no_analysis_shows_is_reported() {
    let circuit = Circuit::new("no effect", "R1 a 0 1k\nC1 a 0 1n", vec![circuits::dc("V1", "a", "0", 1.0)]);
    let reference = Reference { still: native_still(&circuit, &[]), transient: None };
    let (count, missed) = unnoticed(&circuit, &reference, STRICT_ACCURACY, STRICT);
    assert_eq!(count, 4);
    assert!(missed.len() == 1 && missed[0].contains("C1"), "{missed:?}");
}

/// Solved by elimination in 60 digits, outside this program. ngspice 42 is off by 1.1e-9 of the first two, and by
/// 1.6e-9 of the third, which is far smaller than the other voltages.
#[test]
fn the_ac_values_are_exact_where_ngspice_loses_digits() {
    let circuit = random(40, 1).into_iter().find(|circuit| circuit.name == INEXACT.0).expect("the circuit");
    let set = ac(&native(&circuit), &[1e8]).expect("an AC result");
    for (name, re, im) in [
        ("v(m2)", 5.235_675_150_062_844e-3, 8.101_127_333_513_954e-3),
        ("i(l2)", 1.896_080_566_170_514_6e-9, -1.225_417_338_207_207_9e-9),
        ("v(n1)", -1.315_856_074_246_597_7e-9, -2.043_608_149_765_901e-9),
    ] {
        let signal = set.signals.iter().find(|signal| signal.name == name).expect("the signal");
        let Values::Complex(values) = &signal.values else { panic!("an AC result is complex") };
        assert!((values[0].re - re).hypot(values[0].im - im) <= 1e-14 * re.hypot(im), "{name}: {:?}", values[0]);
    }
}

/// The input files say what the native solver gets.
#[test]
fn circuits_are_written_for_ngspice() {
    let sources = vec![
        circuits::with_ac(circuits::dc("V1", "in", "0", -2.5), 2.0, -30.0),
        source("V2", "b", "a", pulse(0.0, 1.0, [1e-7, 2e-8, 3e-7, 4e-8, 1e-6])),
        source("I1", "0", "a", pulse(0.0, 1e-3, [0.0, 1e-8, 0.0, 1e-8, ONCE])),
        source("I2", "a", "0", SourceValue::PiecewiseLinear(vec![(0.0, 0.5), (1e-6, -1.0)])),
        source("I3", "a", "0", SourceValue::Sine { offset: 0.1, amplitude: 0.2, frequency_hz: 1e6, delay: 3e-7 }),
    ];
    let circuit = Circuit::new("every kind", "R1 in a 1k\nC1 a 0 1n\nL1 b 0 1u", sources).until(1e-5);
    let end = ".options method=trap maxord=2 reltol=1e-7 vntol=1e-9 abstol=1e-13 chgtol=1e-20 trtol=1\n.end\n";
    let expected = "every kind
R1 in a 1k
C1 a 0 1n ic=2.5e0
L1 b 0 1u
V1 in 0 -2.5e0 AC 2e0 -3e1
V2 b a PULSE(0e0 1e0 1e-7 2e-8 4e-8 3e-7 1e-6)
I1 0 a PULSE(0e0 1e-3 0e0 1e-8 1e-8 1e-17 4e-5)
I2 a 0 PWL(0e0 5e-1 1e-6 -1e0)
I3 a 0 SIN(1e-1 2e-1 1e6 3e-7)
";
    let held = circuit.clone().from(&[("C1", 2.5), ("L1", 0.0)]);
    assert_eq!(deck(&held, Settings::REFERENCE), format!("{expected}{end}"));
    assert_eq!(deck::transient(&held, Settings::REFERENCE).as_deref(), Some("tran 1e-8 1e-5 0 5e-10 uic"));
    let nets = Circuit { start: circuits::Start::Nets(vec![("C1".into(), "a".into(), 3.0)]), ..circuit };
    let expected = expected.replace(" ic=2.5e0", "");
    assert_eq!(deck(&nets, Settings::REFERENCE), format!("{expected}.ic v(a)=3e0\n{end}"));
    assert_eq!(deck::transient(&nets, Settings::REFERENCE).as_deref(), Some("tran 1e-8 1e-5 0 5e-10"));
}
