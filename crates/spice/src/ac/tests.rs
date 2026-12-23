use std::f64::consts::{PI, SQRT_2};

use proptest::prelude::*;
use siliconcraft_waveform::{Measurement, measure};

use super::*;
use crate::dc::operating_point;
use crate::testing::{Bench, bench, close, complex, dc, dense, real, refused, wave};
use crate::wide::Arithmetic;
use crate::{Source, SourceValue};

/// The AC response, with Kirchhoff's laws recomputed from the text of the circuit.
#[track_caller]
fn solved(circuit: &Bench, frequencies: &[f64]) -> WaveformSet {
    let mna = circuit.mna();
    let set = ac(&mna, frequencies).expect("the circuit must have an AC response");
    let values: Vec<_> = circuit.sources.iter().map(|source| source.ac.map_or(Complex::ZERO, phasor)).collect();
    for (index, frequency) in frequencies.iter().enumerate() {
        let x: Vec<_> = mna.unknowns().iter().map(|name| complex(&set, name)[index]).collect();
        circuit.assert_kirchhoff(mna.unknowns(), 2.0 * PI * frequency, &values, &x);
    }
    set
}

#[track_caller]
fn near(actual: Complex, re: f64, im: f64, tolerance: f64) {
    assert!(actual.minus(Complex { re, im }).magnitude() <= tolerance, "{actual:?} is not {re} + {im}j");
}

#[test]
fn a_low_pass_loses_half_the_power_at_its_corner() -> Result<()> {
    let circuit = bench("R1 in out 1e3\nC1 out 0 1e-9", &[wave("V1", "in", "0", 1.0, 0.0)]);
    let corner = 159_154.943_091_895_34;
    let set = solved(&circuit, &[corner]);
    near(complex(&set, "v(out)")[0], 0.5, -0.5, 1e-15);
    near(complex(&set, "i(v1)")[0], -0.0005, -0.0005, 1e-18);

    let grid = FrequencyGrid::Decade { points_per_decade: 40, start_hz: 1e3, stop_hz: 1e8 }.frequencies()?;
    let set = solved(&circuit, &grid);
    assert_eq!(set.analysis, "AC Analysis");
    let bandwidth = measure(&set, &Measurement::Bandwidth3Db { signal: "v(out)".into() })?;
    close(bandwidth / corner, 1.0, 0.01);
    Ok(())
}

#[test]
fn a_series_resonance_multiplies_the_voltage_by_its_quality() {
    let circuit = bench("R1 a b 10\nL1 b c 1e-3\nC1 c 0 1e-9", &[wave("V1", "a", "0", 1.0, 0.0)]);
    let resonance = 1.0 / (2.0 * PI * 1e-6);
    let set = solved(&circuit, &[resonance]);
    near(complex(&set, "v(c)")[0], 0.0, -100.0, 1e-8);
    near(complex(&set, "i(l1)")[0], 0.1, 0.0, 1e-11);
}

/// Without loss there is no finite answer at the resonance, and rounding would make one up.
#[test]
fn a_resonance_without_loss_is_refused_and_solved_beside_it() {
    let circuit = bench("L1 a 0 1e-3\nC1 a 0 1e-9", &[wave("I1", "0", "a", 1e-3, 0.0)]);
    let resonance = 1.0 / (2.0 * PI * 1e-6);
    refused(ac(&circuit.mna(), &[resonance]), "Unsupported", &["rounding decides", "Hz"]);
    let set = solved(&circuit, &[1.000_001 * resonance]);
    // 1 mA through 1/(j (x - 1/x) / 1000 ohm).
    close(complex(&set, "v(a)")[0].im, -5.0000e5, 5.0);
}

/// At 1 Hz the inductors are 1e-7 ohm and the capacitors 1e11 ohm. The current of the source returns
/// through the inductors in parallel, inversely to their inductance.
#[test]
fn inductors_in_a_loop_are_solved_at_a_low_frequency() {
    let text = "C1 a 0 7.6e-12\nR1 b 0 1e3\nC2 c b 6.6e-13\nL1 c a 3e-8\nL2 a c 1e-8";
    let set = solved(&bench(text, &[wave("I1", "a", "c", 1e-3, 0.0)]), &[1.0]);
    near(complex(&set, "i(l1)")[0], 2.5e-4, 0.0, 1e-13);
    near(complex(&set, "i(l2)")[0], -7.5e-4, 0.0, 1e-13);
}

/// The current of the source returns through the inductors, so the capacitor has no voltage. What
/// rounding leaves there, times 2.6e11 ohm, never settles in relative terms.
#[test]
fn a_net_without_current_behind_a_large_impedance_is_solved() {
    let text = "C1 a 0 6.172363393200585e-13\nL2 b a 2.2733542772345206e-7\nL3 c b 2.4472784047921635e-9\nLx c a 1.847615596789985e-8\nR2 b a 149.60803261867076";
    let set = solved(&bench(text, &[wave("I1", "b", "c", 1e-3, 33.0)]), &[1.0]);
    assert!(complex(&set, "v(a)")[0].magnitude() < 1e-20);
}

/// Elements with both ends on one net carry a current that never leaves it.
#[test]
fn elements_on_one_net_change_nothing() {
    let sources = [wave("V1", "a", "0", 1.0, 0.0)];
    let set = solved(&bench("R1 a b 1e3\nR2 b 0 1e3\nR3 b b 7\nC1 b b 1e-6\nL1 b b 1e-6", &sources), &[1e6]);
    near(complex(&set, "v(b)")[0], 0.5, 0.0, 1e-15);
    assert_eq!(complex(&set, "i(l1)")[0], Complex::ZERO);
}

#[test]
fn capacitors_in_series_divide_without_a_dc_path() {
    let circuit = bench("C1 a b 1e-12\nC2 b 0 3e-12", &[wave("V1", "a", "0", 2.0, 0.0)]);
    let set = solved(&circuit, &[1.0, 1e9]);
    for sample in complex(&set, "v(b)") {
        near(*sample, 0.5, 0.0, 1e-15);
    }
    // Only 0 Hz is at fault, and a linear grid often starts there.
    refused(ac(&circuit.mna(), &[0.0, 1.0]), "Invalid", &["at 0 Hz: ", "net \"b\""]);
}

#[test]
fn quarter_turns_are_exact_and_sources_add() {
    let phase = |degrees| phasor(AcStimulus { magnitude: 2.0, phase_degrees: degrees });
    for (degrees, re, im) in [(0.0, 2.0, 0.0), (90.0, 0.0, 2.0), (180.0, -2.0, 0.0), (270.0, 0.0, -2.0), (-90.0, 0.0, -2.0), (360.0, 2.0, 0.0)] {
        assert_eq!(phase(degrees), Complex { re, im }, "{degrees}");
    }
    near(phase(45.0), SQRT_2, SQRT_2, 1e-15);
    near(phase(-240.0), -1.0, 3f64.sqrt(), 1e-15);

    let sources = [wave("I1", "0", "a", 1.0, 0.0), wave("I2", "0", "a", 1.0, 90.0), dc("I3", "0", "a", 5.0)];
    let set = solved(&bench("R1 a 0 3", &sources), &[7.0]);
    near(complex(&set, "v(a)")[0], 3.0, 3.0, 1e-15);
}

#[test]
fn zero_hertz_is_the_operating_point() {
    let text = "R1 a b 1e3\nL1 b c 1e-3\nC1 b 0 1e-9\nR2 c 0 3e3";
    let set = solved(&bench(text, &[wave("V1", "a", "0", 2.0, 0.0)]), &[0.0, 1.0]);
    let point = operating_point(&bench(text, &[dc("V1", "a", "0", 2.0)]).mna()).expect("the circuit is sound");
    for name in ["v(a)", "v(b)", "v(c)", "i(v1)", "i(l1)"] {
        assert_eq!(complex(&set, name)[0], Complex::real(real(&point, name)[0]), "{name}");
    }
}

#[test]
fn frequencies_and_stimuli_are_checked() {
    let mna = bench("R1 a 0 1", &[wave("V1", "a", "0", 1.0, 0.0)]).mna();
    refused(ac(&mna, &[]), "Invalid", &["no frequencies"]);
    refused(ac(&mna, &[1.0, 1.0]), "Invalid", &["increase strictly"]);
    refused(ac(&mna, &[-1.0, 1.0]), "Invalid", &["negative"]);
    for bad in [f64::NAN, f64::INFINITY, 1e31, 1e-31] {
        refused(ac(&mna, &[bad]), "Invalid", &["frequency"]);
    }
    for quiet in [dc("V1", "a", "0", 1.0), wave("V1", "a", "0", 0.0, 0.0)] {
        refused(ac(&bench("R1 a 0 1", &[quiet]).mna(), &[1.0]), "Invalid", &["AC magnitude"]);
    }
    refused(ac(&bench("R1 a 0 1", &[]).mna(), &[1.0]), "Invalid", &["AC magnitude"]);
    // Two signals at 20 frequencies are 100 numbers.
    let twenty: Vec<_> = (1..=20).map(f64::from).collect();
    assert_eq!(check(&mna, &twenty, 100), Ok(()));
    refused(check(&mna, &twenty, 99), "Unsupported", &["20 frequencies of 2 signals", "99"]);
}

/// The limit on the numbers of a result is a limit on memory only if its lists do not grow by doubling.
#[test]
fn samples_take_no_more_room_than_counted() {
    let set = solved(&bench("R1 a b 1\nR2 b 0 1", &[wave("V1", "a", "0", 1.0, 0.0)]), &[1.0, 2.0, 3.0, 4.0, 5.0]);
    for signal in &set.signals {
        let Values::Complex(values) = &signal.values else { panic!("{} is not complex", signal.name) };
        assert_eq!((values.len(), values.capacity()), (5, 5), "{}", signal.name);
    }
}

#[test]
fn grids_have_the_documented_points() -> Result<()> {
    let decade = |points_per_decade, start_hz, stop_hz| FrequencyGrid::Decade { points_per_decade, start_hz, stop_hz }.frequencies();
    let octave = |points_per_octave, start_hz, stop_hz| FrequencyGrid::Octave { points_per_octave, start_hz, stop_hz }.frequencies();
    let linear = |points, start_hz, stop_hz| FrequencyGrid::Linear { points, start_hz, stop_hz }.frequencies();
    assert_eq!(decade(1, 1.0, 1000.0)?, [1.0, 10.0, 100.0, 1000.0]);
    assert_eq!(decade(1, 1.0, 50.0)?, [1.0, 10.0, 50.0]);
    assert_eq!(octave(1, 3.0, 24.0)?, [3.0, 6.0, 12.0, 24.0]);
    assert_eq!(octave(1, 3.0, 13.0)?, [3.0, 6.0, 12.0, 13.0]);
    assert_eq!(linear(5, 0.0, 100.0)?, [0.0, 25.0, 50.0, 75.0, 100.0]);
    assert_eq!([decade(9, 7.0, 7.0)?, octave(9, 7.0, 7.0)?, linear(1, 7.0, 7.0)?], [[7.0]; 3]);
    let half = decade(2, 1.0, 10.0)?;
    close(half[1], 10f64.sqrt(), 1e-15);
    // A start that close to the stop is still the start.
    assert_eq!(decade(1, 1.0, 1.0 + 1e-12)?, [1.0, 1.0 + 1e-12]);

    refused(decade(0, 1.0, 10.0), "Invalid", &["at least one point"]);
    refused(octave(0, 1.0, 10.0), "Invalid", &["at least one point"]);
    refused(linear(0, 1.0, 10.0), "Invalid", &["at least one point"]);
    refused(linear(1, 1.0, 10.0), "Invalid", &["one point"]);
    refused(linear(2, 7.0, 7.0), "Invalid", &["one point"]);
    refused(decade(1, 10.0, 1.0), "Invalid", &["not below it"]);
    refused(linear(3, -1.0, 1.0), "Invalid", &["not negative"]);
    refused(decade(1, 0.0, 1.0), "Invalid", &["cannot start at 0"]);
    refused(octave(1, 0.0, 0.0), "Invalid", &["cannot start at 0"]);
    refused(linear(100, 1.0, 1.0 + 1e-15), "Invalid", &["closer together"]);
    refused(decade(1, f64::NAN, 1.0), "Invalid", &["start frequency"]);
    refused(decade(1, 1.0, f64::INFINITY), "Invalid", &["stop frequency"]);
    let small = FrequencyGrid::Decade { points_per_decade: 10, start_hz: 1.0, stop_hz: 100.0 };
    assert_eq!(small.frequencies_within(21)?.len(), 21);
    refused(small.frequencies_within(20), "Unsupported", &["about 21 points", "room for 20"]);
    let small = FrequencyGrid::Linear { points: 21, start_hz: 1.0, stop_hz: 100.0 };
    assert_eq!(small.frequencies_within(21)?.len(), 21);
    refused(small.frequencies_within(20), "Unsupported", &["about 21 points", "room for 20"]);
    Ok(())
}

proptest! {
    #[test]
    fn grids_run_strictly_upward_between_exact_ends(points in 1u32..200, start in 1e-6..1e6f64, factor in 1.0..1e6f64) {
        let (start_hz, stop_hz) = (start, start * factor);
        let decade = FrequencyGrid::Decade { points_per_decade: points, start_hz, stop_hz };
        let octave = FrequencyGrid::Octave { points_per_octave: points, start_hz, stop_hz };
        let linear = FrequencyGrid::Linear { points: points + 1, start_hz: 0.0, stop_hz };
        for (grid, start, step) in [(decade, start_hz, 10f64), (octave, start_hz, 2.0), (linear, 0.0, f64::INFINITY)] {
            let points_hz = grid.frequencies().expect("the grid is valid");
            prop_assert_eq!((points_hz[0].to_bits(), points_hz.last().map(|last| last.to_bits())), (start.to_bits(), Some(stop_hz.to_bits())));
            prop_assert!(points_hz.windows(2).all(|pair| pair[0] < pair[1]));
            if step.is_finite() {
                let ratio = step.powf(1.0 / f64::from(points));
                let regular = &points_hz[..points_hz.len() - 1];
                prop_assert!(regular.windows(2).all(|pair| (pair[1] / pair[0] / ratio - 1.0).abs() < 1e-12));
                prop_assert!(stop_hz / regular[regular.len() - 1] <= ratio * (1.0 + 2e-9));
            }
        }
    }

    #[test]
    fn random_circuits_match_a_dense_solution(
        tree in prop::collection::vec((any::<prop::sample::Index>(), 10u32..1000), 1..6),
        extra in prop::collection::vec((0usize..3, any::<prop::sample::Index>(), any::<prop::sample::Index>(), 10u32..1000), 1..8),
        phase in -360i32..=360,
    ) {
        let net = |index: usize| if index == 0 { "0".to_owned() } else { format!("n{index}") };
        let mut text: Vec<_> = tree.iter().enumerate().map(|(node, (to, value))| format!("R{node} {} {} {value}", net(node + 1), net(to.index(node + 1)))).collect();
        for (index, (letter, a, b, value)) in extra.into_iter().enumerate() {
            // At 1 MHz these have reactances from 1.6 ohm to 16 kohm.
            let (letter, unit) = [("R", "e0"), ("C", "e-11"), ("L", "e-7")][letter];
            text.push(format!("{letter}x{index} {} {} {value}{unit}", net(a.index(tree.len() + 1)), net(b.index(tree.len() + 1))));
        }
        let sources = [wave("I1", "0", "n1", 0.01, phase.into()), Source { value: SourceValue::Dc(5.0), ..wave("V1", "top", "n1", 1.0, 30.0) }];
        let circuit = bench(&(text.join("\n") + "\nRtop top 0 50"), &sources);
        let set = solved(&circuit, &[1e6]);
        let mna = circuit.mna();
        let values: Vec<_> = sources.iter().map(|source| source.ac.map_or(Complex::ZERO, phasor)).collect();
        let (matrix, right) = circuit.equations(mna.unknowns(), 2.0 * PI * 1e6, &values);
        let expected = dense(matrix, right).expect("the circuit has a loss everywhere");
        let largest = expected.iter().map(|x| x.magnitude()).fold(0.0, f64::max);
        for (name, expected) in mna.unknowns().iter().zip(&expected) {
            prop_assert!(complex(&set, name)[0].minus(*expected).magnitude() <= 1e-9 * largest, "{name} in\n{}", circuit.text);
        }
    }
}
