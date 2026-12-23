use proptest::prelude::*;
use siliconcraft_waveform::{Edge, Measurement, Tolerance, compare, measure};

use super::*;
use crate::testing::{Bench, bench, close, complex, dc, netlist, ramp, real, refused, sweep, wave};

fn job(analyses: Vec<Analysis>) -> SimulationJob {
    let step = Source { ac: Some(AcStimulus { magnitude: 1.0, phase_degrees: 0.0 }), ..ramp("V1", "in", "0", 1e-9, 1.0) };
    SimulationJob {
        netlist: netlist("R1 in out 1k\nC1 out 0 1p"),
        top: None,
        sources: vec![step],
        analyses,
        corner: None,
        temperature_c: None,
        monte_carlo_runs: None,
    }
}

const GRID: FrequencyGrid = FrequencyGrid::Decade { points_per_decade: 20, start_hz: 1e6, stop_hz: 1e10 };

fn all() -> Vec<Analysis> {
    vec![Analysis::OperatingPoint, Analysis::Ac(GRID), Analysis::Transient(TransientSetup::new(1e-8))]
}

#[test]
fn a_job_gives_one_result_for_each_analysis_in_order() -> Result<()> {
    let results = simulate(&job(all()))?;
    let analyses: Vec<_> = results.iter().map(|set| set.analysis.as_str()).collect();
    assert_eq!(analyses, ["Operating Point", "AC Analysis", "Transient Analysis"]);
    assert_eq!(real(&results[0], "v(out)"), [0.0]);
    assert_eq!(sweep(&results[1]), GRID.frequencies()?);
    assert_eq!(complex(&results[1], "v(out)").len(), 81);
    assert_eq!(sweep(&results[2])[0], 0.0);
    assert_eq!(simulate(&job(all()))?, results);

    // The waveform crate takes the results as they are.
    let corner = 1.0 / (std::f64::consts::TAU * 1e-9);
    close(measure(&results[1], &Measurement::Bandwidth3Db { signal: "v(out)".into() })? / corner, 1.0, 0.01);
    let half = measure(&results[2], &Measurement::ValueAt { signal: "v(out)".into(), at: 1e-9 })?;
    close(half, 0.367_879_441_17, 1e-3);
    let crossing = |signal: &str| siliconcraft_waveform::Crossing { signal: signal.into(), level: 0.5, edge: Edge::Rising };
    let delay = measure(&results[2], &Measurement::Delay { from: crossing("v(in)"), to: crossing("v(out)"), after: None })?;
    // v(out) is 1 - (e - 1) exp(-t/tau) after the ramp.
    close(delay, 1e-9 * (2.0 * (1f64.exp() - 1.0)).ln() - 0.5e-9, 1e-12);
    let finer = TransientSetup { accuracy: Accuracy { relative: 1e-5, ..Accuracy::default() }, ..TransientSetup::new(1e-8) };
    let finer = simulate(&job(vec![Analysis::Transient(finer)]))?;
    assert_eq!(compare(&results[2], &finer[0], Tolerance { absolute: 1.1e-3, relative: 0.0 })?, []);
    Ok(())
}

#[test]
fn what_has_no_data_is_refused() {
    let point = || job(vec![Analysis::OperatingPoint]);
    refused(simulate(&SimulationJob { corner: Some("ss".into()), ..point() }), "Unsupported", &["\"ss\"", "corner"]);
    refused(simulate(&SimulationJob { monte_carlo_runs: Some(1), ..point() }), "Unsupported", &["Monte Carlo"]);
    for temperature in [85.0, 27.5, f64::NAN] {
        refused(simulate(&SimulationJob { temperature_c: Some(temperature), ..point() }), "Unsupported", &["Celsius"]);
    }
    assert!(simulate(&SimulationJob { temperature_c: Some(27.0), ..point() }).is_ok());
    refused(simulate(&job(vec![])), "Invalid", &["no analyses"]);
    let sweep = Analysis::DcSweep { source: "V1".into(), start: 0.0, stop: 1.0, step: 0.1 };
    refused(simulate(&job(vec![sweep.clone()])), "NotImplemented", &["DcSweep", "§4.3"]);
    let noise = Analysis::Noise { output: "out".into(), input_source: "V1".into(), grid: GRID };
    refused(simulate(&job(vec![noise.clone()])), "NotImplemented", &["Noise", "§4.3"]);
    let mna = bench("R1 a 0 1", &[dc("V1", "a", "0", 1.0)]).mna();
    refused(diagnose_convergence(&mna, &sweep), "NotImplemented", &["DcSweep"]);
    refused(diagnose_convergence(&mna, &noise), "NotImplemented", &["Noise"]);
}

#[test]
fn refusals_name_the_analysis() {
    let empty = FrequencyGrid::Decade { points_per_decade: 0, start_hz: 1.0, stop_hz: 10.0 };
    refused(simulate(&job(vec![Analysis::OperatingPoint, Analysis::Ac(empty)])), "Invalid", &["analysis 2 (AC): "]);
    let mut floating = job(all());
    floating.netlist = netlist("C1 in out 1p\nC2 out 0 1p");
    refused(simulate(&floating), "Invalid", &["analysis 1 (operating point): ", "\"out\""]);
    // What only shows while solving is named in the same way.
    let mut resonant = job(vec![Analysis::Ac(FrequencyGrid::Linear { points: 1, start_hz: 159154.94309189535, stop_hz: 159154.94309189535 })]);
    resonant.netlist = netlist("L1 a 0 1m\nC1 a 0 1n");
    resonant.sources = vec![wave("I1", "0", "a", 1.0, 0.0)];
    refused(simulate(&resonant), "Unsupported", &["analysis 1 (AC): ", "rounding decides"]);
}

/// The first analysis would stop at a limit if it ran before the third one is checked.
#[test]
fn every_analysis_is_checked_before_the_first_one_runs() {
    let analyses =
        |stop| vec![Analysis::Transient(TransientSetup::new(1e-8)), Analysis::OperatingPoint, Analysis::Transient(TransientSetup::new(stop))];
    let limits = Limits { steps: 10, ..LIMITS };
    refused(simulate_within(&job(analyses(1e-8)), &limits), "Unsupported", &["analysis 1 (transient): ", "limit of 10 steps"]);
    refused(simulate_within(&job(analyses(-1.0)), &limits), "Invalid", &["analysis 3 (transient): ", "stop time"]);
}

/// A job can list thousands of transients, and the source corners of one can take 25 MB. So the checks
/// before the first run keep nothing.
#[test]
fn checking_a_transient_keeps_nothing() -> Result<()> {
    let mna = bench("R1 a 0 1", &[dc("V1", "a", "0", 1.0)]).mna();
    let mut values = LIMITS.values;
    let nothing: () = check(&mna, &Analysis::Transient(TransientSetup::new(1.0)), &LIMITS, &mut values)?;
    assert_eq!((nothing, values), ((), LIMITS.values));
    Ok(())
}

#[test]
fn the_analyses_of_a_job_share_the_room_for_results() {
    let run = |values| simulate_within(&job(vec![Analysis::OperatingPoint, Analysis::Ac(GRID)]), &Limits { values, ..LIMITS });
    // Three signals, and 81 frequencies with three complex samples each.
    let needed = 3 + 81 * 7;
    assert!(run(needed).is_ok());
    refused(run(needed - 1), "Unsupported", &["analysis 2 (AC)", "about 81 points", "room for 80"]);
    refused(run(2), "Unsupported", &["analysis 1 (operating point)", "2 numbers"]);
    let points = vec![Analysis::Ac(GRID), Analysis::Transient(TransientSetup::new(1e-8))];
    refused(simulate_within(&job(points), &Limits { values: 700, ..LIMITS }), "Unsupported", &["analysis 2 (transient)", "133 stored numbers"]);
    let small = Limits { elements: 2, ..LIMITS };
    refused(simulate_within(&job(all()), &small), "Unsupported", &["limit of 2"]);
}

/// Capacitors in series and an inductor on a source, in one circuit.
#[test]
fn diagnosis_lists_every_problem_of_an_analysis() -> Result<()> {
    let circuit = bench("C1 a b 1e-9\nC2 b 0 1e-9\nL1 a 0 1e-6", &[wave("V1", "a", "0", 1.0, 0.0)]);
    let mna = circuit.mna();
    assert_eq!(diagnose_convergence(&mna, &Analysis::OperatingPoint)?.len(), 2);
    assert_eq!(diagnose_convergence(&mna, &Analysis::Ac(GRID))?, []);
    let setup = TransientSetup::new(1e-6);
    assert_eq!(diagnose_convergence(&mna, &Analysis::Transient(setup.clone()))?.len(), 2);
    let initial = [("C2", 0.0), ("L1", 0.0)].map(|(element, value)| InitialCondition { element: element.into(), value });
    let held = TransientSetup { initial: initial.to_vec(), ..setup };
    assert_eq!(diagnose_convergence(&mna, &Analysis::Transient(held))?, []);

    // A resonance without loss, among other frequencies.
    let circuit = bench("L1 a 0 1e-3\nC1 a 0 1e-9", &[wave("I1", "0", "a", 1.0, 0.0)]);
    let grid = |points| FrequencyGrid::Linear { points, start_hz: 0.5 * 159154.94309189535, stop_hz: 1.5 * 159154.94309189535 };
    let found = diagnose_convergence(&circuit.mna(), &Analysis::Ac(grid(3)))?;
    assert!(matches!(&found[..], [Problem::IllConditioned { frequency_hz: Some(_), .. }]), "{found:?}");
    assert_eq!(diagnose_convergence(&circuit.mna(), &Analysis::Ac(grid(4)))?, []);

    // Rounding decides this one at every frequency. A grid can have millions, so the first 16 end it.
    let circuit = bench("R1 a b 0.1\nR2 b 0 1e17", &[wave("I1", "0", "a", 1e-17, 0.0)]);
    assert_eq!(diagnose_convergence(&circuit.mna(), &Analysis::Ac(grid(100)))?.len(), MAX_PROBLEMS);

    // What an analysis refuses for its size, its diagnosis does too.
    let chain: Vec<_> = (0..1000).map(|index| format!("R{index} n{index} 0 1")).collect();
    let circuit = bench(&(chain.join("\n") + "\nRa a b 0.1\nRb b 0 1e17"), &[wave("I1", "0", "a", 1e-17, 0.0)]);
    refused(diagnose_convergence(&circuit.mna(), &Analysis::Ac(grid(40_000))), "Unsupported", &["about 40000 points", "room for 33470"]);

    refused(diagnose_convergence(&bench("R1 a 0 1", &[]).mna(), &Analysis::OperatingPoint), "Invalid", &["no source"]);
    refused(diagnose_convergence(&circuit.mna(), &Analysis::Transient(TransientSetup::new(0.0))), "Invalid", &["stop time"]);
    Ok(())
}

/// The analysis stops with the text of the first problem.
#[test]
fn an_analysis_and_its_diagnosis_agree() -> Result<()> {
    let circuits = [
        bench("C1 a b 1\nC2 b 0 1", &[dc("V1", "a", "0", 1.0)]),
        bench("L1 a 0 1", &[dc("V1", "a", "0", 1.0)]),
        bench("R1 a b 0.1\nR2 b 0 1e17", &[dc("I1", "0", "a", 1e-17)]),
    ];
    for circuit in circuits {
        let mna = circuit.mna();
        let problems = diagnose_convergence(&mna, &Analysis::OperatingPoint)?;
        let text = operating_point(&mna).expect_err("the circuit is wrong").to_string();
        assert!(text.ends_with(&problems[0].to_string()), "{text}");
    }
    Ok(())
}

proptest! {
    #[test]
    fn a_diagnosis_is_empty_exactly_when_the_circuit_solves(
        parts in prop::collection::vec((0usize..5, 0usize..5, 0usize..5, -6i32..=15), 1..10),
    ) {
        let net = |index: usize| if index == 0 { "0".to_owned() } else { format!("n{index}") };
        // Every net has a device, so that sources may use it.
        let mut circuit = Bench { text: "Ct 0 0 1".into(), sources: vec![] };
        for node in 1..5 {
            circuit.text.push_str(&format!("\nCt{node} n{node} n{node} 1"));
        }
        for (index, (letter, a, b, decade)) in parts.into_iter().enumerate() {
            let letter = b"RLCVI"[letter] as char;
            match letter {
                'V' | 'I' if a != b => circuit.sources.push(dc(&format!("{letter}{index}"), &net(a), &net(b), 1.0)),
                'V' | 'I' => {}
                _ => circuit.text.push_str(&format!("\n{letter}{index} {} {} 1e{decade}", net(a), net(b))),
            }
        }
        // Tie most nets to ground, or nearly every circuit would float.
        for node in 1..5 {
            circuit.text.push_str(&format!("\nRt{node} n{node} {} 1e{node}", net(node - 1)));
        }
        circuit.sources.push(dc("Ilast", "0", "n1", 1e-3));
        let mna = circuit.mna();
        let problems = diagnose_convergence(&mna, &Analysis::OperatingPoint)?;
        prop_assert_eq!(problems.is_empty(), operating_point(&mna).is_ok(), "{}", circuit.text);
    }
}
