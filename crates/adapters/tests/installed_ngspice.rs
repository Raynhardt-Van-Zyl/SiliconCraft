//! Simulations with an installed ngspice, which the build servers do not have. Run them with
//! `cargo test -p siliconcraft-adapters --test installed_ngspice -- --ignored`.
#![allow(clippy::expect_used, clippy::panic)] // The helpers are test code, but Clippy only sees that in a #[test].

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use siliconcraft_adapters::{Analysis, ModelFile, NgspiceJob, Refusal, Result, RunOptions, Tool, detect, run_ngspice};
use siliconcraft_netlist::{Dialect, Netlist, parse};
use siliconcraft_waveform::{Derivation, Measurement, Quantity, Values, WaveformSet, add_derived, derive, measure};

/// Simulate the main circuit `netlist` with the given testbench and models.
fn simulate_with(netlist: &str, testbench: &str, models: &[ModelFile], analysis: &Analysis) -> Result<WaveformSet> {
    // A run that never ends writes without a limit until it is stopped, so keep that small.
    let options = RunOptions { max_output_bytes: 32 << 20, ..RunOptions::default() };
    simulate_within(&options, netlist, testbench, models, analysis)
}

fn simulate_within(options: &RunOptions, netlist: &str, testbench: &str, models: &[ModelFile], analysis: &Analysis) -> Result<WaveformSet> {
    static NEXT: AtomicUsize = AtomicUsize::new(0);
    let number = NEXT.fetch_add(1, Ordering::Relaxed);
    let workdir = Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("ngspice {} {number} \u{b5}", std::process::id()));
    let netlist: Netlist = parse(&format!("title\n{netlist}\n"), Dialect::Ngspice).expect("a netlist");
    let tool = detect(Tool::Ngspice, None, &RunOptions::default()).expect("an installed ngspice");
    let result = run_ngspice(&tool, &NgspiceJob { netlist: &netlist, testbench, models, analysis }, &workdir, options);
    let _ = fs::remove_dir_all(workdir);
    result.map(|(waveforms, _)| waveforms)
}

fn simulate(netlist: &str, testbench: &str, analysis: &Analysis) -> Result<WaveformSet> {
    simulate_with(netlist, testbench, &[], analysis)
}

fn dc(start: &str, stop: &str, step: &str) -> Analysis {
    Analysis::DcSweep { source: "V1".into(), start: start.into(), stop: stop.into(), step: step.into() }
}

fn ac(points_per_decade: u32, start: &str, stop: &str) -> Analysis {
    Analysis::Ac { points_per_decade, start_hz: start.into(), stop_hz: stop.into() }
}

fn transient(step: &str, stop: &str, max_step: Option<&str>) -> Analysis {
    Analysis::Transient { step: step.into(), stop: stop.into(), max_step: max_step.map(str::to_owned) }
}

fn sweep(set: &WaveformSet) -> &[f64] {
    &set.sweep.as_ref().expect("a sweep").values
}

fn real<'a>(set: &'a WaveformSet, name: &str) -> &'a [f64] {
    match &set.signals.iter().find(|signal| signal.name == name).expect("the signal").values {
        Values::Real(values) => values,
        Values::Complex(_) => panic!("{name} is complex"),
    }
}

const DIVIDER: &str = "R1 in out 1k\nR2 out 0 1k";
const LOW_PASS: &str = "R1 in out 1k\nC1 out 0 1n";

#[test]
#[ignore = "needs an installed ngspice"]
fn every_analysis_gives_the_calculated_values() -> Result<()> {
    let within = |value: f64, expected: f64, error: f64| assert!((value - expected).abs() <= error, "{value} is not {expected}");
    let close = |value: f64, expected: f64| within(value, expected, 1e-3);
    let point = simulate(DIVIDER, "V1 in 0 1.8", &Analysis::OperatingPoint)?;
    close(real(&point, "v(out)")[0], 0.9);

    // The number of points and the last one, also where the sum of the steps is off by rounding.
    for (start, stop, step, points, last) in [("0", "1", "0.3", 4, 0.9), ("-1", "1", "10m", 201, 1.0), ("0", "3", "0.3m", 10001, 3.0)] {
        let set = simulate(DIVIDER, "V1 in 0 0", &dc(start, stop, step))?;
        assert_eq!(sweep(&set).len(), points, "{start} {stop} {step}");
        close(sweep(&set)[points - 1], last);
        sweep(&set).iter().zip(real(&set, "v(out)")).for_each(|(input, output)| close(*output, input / 2.0));
    }

    for (points_per_decade, start, stop) in [(1, "1", "500"), (10, "1", "1g"), (3, "1", "1k"), (3, "1", "999"), (7, "3", "12345"), (20, "1", "1.13")]
    {
        let set = simulate(LOW_PASS, "V1 in 0 0 AC 1", &ac(points_per_decade, start, stop))?;
        let Values::Complex(output) = &set.signals.iter().find(|signal| signal.name == "v(out)").expect("the output").values else {
            panic!("an AC analysis is complex");
        };
        for (frequency, output) in sweep(&set).iter().zip(output) {
            let ratio = std::f64::consts::TAU * frequency * 1e-6;
            close(output.re, 1.0 / (1.0 + ratio * ratio));
            close(output.im, -ratio / (1.0 + ratio * ratio));
        }
    }

    for (step, stop, max_step) in [("10n", "5u", None), ("10n", "5u", Some("20n")), ("5u", "5u", None), ("1n", "5u", Some("1m"))] {
        let set = simulate(LOW_PASS, "V1 in 0 PULSE(0 1 0 1p 1p 1 2)", &transient(step, stop, max_step))?;
        // ngspice takes large steps where little changes.
        within(real(&set, "v(out)").last().copied().expect("a last point"), 1.0 - (-5.0_f64).exp(), 1e-2);
    }
    Ok(())
}

/// With the names, types and phases that ngspice writes. The input is neither 1 V nor in phase, as only a quotient is right then.
#[test]
#[ignore = "needs an installed ngspice"]
fn signals_are_derived_from_a_simulation() -> Result<()> {
    let mut set = simulate(LOW_PASS, "V1 in 0 0 AC 2 30", &ac(50, "1k", "100meg"))?;
    let texts = ["gain = v(out)/v(in)", "level = db20(gain)"];
    let derivations = texts.map(|text| Derivation::parse(text).expect("a derivation"));
    assert!(add_derived(&mut set, &derivations).iter().all(Result::is_ok));
    let signal = |name: &str| set.signals.iter().find(|signal| signal.name == name).expect("the signal");
    let Values::Complex(gain) = &signal("gain").values else { panic!("a gain is complex") };
    let corner = 1.0 / (std::f64::consts::TAU * 1e-6);
    for (frequency, gain) in sweep(&set).iter().zip(gain) {
        let ratio = frequency / corner;
        let square = 1.0 + ratio * ratio;
        assert!((gain.re - 1.0 / square).hypot(gain.im + ratio / square) < 1e-9, "{gain:?} at {frequency}");
    }
    assert_eq!((&signal("gain").quantity, &signal("level").quantity), (&Quantity::Ratio, &Quantity::Decibels));
    let bandwidth = measure(&set, &Measurement::Bandwidth3Db { signal: "gain".into() })?;
    assert!((bandwidth / corner - 1.0).abs() < 1e-3, "{bandwidth} is not {corner}");

    let set = simulate(DIVIDER, "V1 in 0 0", &dc("0", "1.8", "10m"))?;
    // The voltage that a DC analysis sweeps has a minus in its name. The source delivers its power, so its current is negative.
    for (text, quantity) in [("v(out) - 'v(v-sweep)'/2", Quantity::Voltage), ("deriv(v(out)) - 0.5", Quantity::Ratio)] {
        let off = derive(&set, text)?;
        let Values::Real(values) = off.values else { panic!("{text} is complex") };
        assert!(off.quantity == quantity && values.iter().all(|value| value.abs() < 1e-9), "{text}: {:?} {values:?}", off.quantity);
    }
    let power = derive(&set, "-v(in)*i(v1)")?;
    let Values::Real(values) = power.values else { panic!("a power is real") };
    assert_eq!(power.quantity.unit().as_deref(), Some("W"));
    sweep(&set).iter().zip(values).for_each(|(volt, watt)| assert!((watt - volt * volt / 2e3).abs() < 1e-9, "{watt} at {volt}"));
    Ok(())
}

#[test]
#[ignore = "needs an installed ngspice"]
fn a_section_of_a_file_of_models_is_used() -> Result<()> {
    let path = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join(format!("corners {}.lib", std::process::id()));
    fs::write(&path, "* corners\n.lib tt\n.model rx r(rsh=100)\n.endl tt\n.lib ss\n.model rx r(rsh=300)\n.endl ss\n").expect("a file");
    for (section, expected) in [("tt", 0.5), ("SS", 0.25)] {
        let models = [ModelFile { path: path.clone(), sha256: None, section: Some(section.into()) }];
        let set = simulate_with("R1 in out rx l=1u w=1u\nR2 out 0 100", "V1 in 0 1", &models, &Analysis::OperatingPoint)?;
        assert!((real(&set, "v(out)")[0] - expected).abs() < 1e-6, "{section}: {:?}", real(&set, "v(out)"));
    }
    fs::remove_file(path).expect("the file is removed");
    Ok(())
}

#[test]
#[ignore = "needs an installed ngspice"]
fn saved_signals_are_there_or_the_run_is_refused() -> Result<()> {
    let circuit = "R1 in a[3] 1k\nX1 a[3] cell\n";
    let with = |saved: &str, analysis: &Analysis| {
        let text = format!("V1 in 0 1 AC 1\n{saved}\n.subckt cell p\nR1 p mid 1k\nV2 mid 0 0\n.ends");
        let testbench = format!("{circuit}{text}");
        simulate("R9 in 0 1k", &testbench, analysis)
    };
    let op = Analysis::OperatingPoint;
    let names = "V(IN) a[3], i( V1 ) v(x1.mid,in) i(v.x1.v2) V1#branch @r1[i] v(0)";
    with(&format!(".save {names}"), &op)?;
    with(".save all @r1[i]\n.options savecurrents", &op)?;
    with(".save v(in) time", &transient("1n", "10n", None))?;
    for missing in ["v(in) v(nope)", "in nope", "v(in) i(r1)", "v(in) vdb(a[3])", "v(in) @r7[i]", "v(in) @r1[nope]"] {
        let refused = with(&format!(".save {missing}"), &op);
        assert!(matches!(&refused, Err(Refusal::Tool { .. })), "{missing:?}: {refused:?}");
    }
    // The currents of an AC analysis would all be 0.
    let refused = with(".options savecurrents", &ac(1, "1", "100"));
    assert!(matches!(&refused, Err(Refusal::Tool { reason, .. }) if reason.contains("unrecognized variable - @r1[i]")), "{refused:?}");
    Ok(())
}

/// The two names are one net, and a cell with a port `gnd` can only be on it.
#[test]
#[ignore = "needs an installed ngspice"]
fn gnd_is_the_ground_in_every_text_of_a_run() -> Result<()> {
    let path = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join(format!("cells {}.lib", std::process::id()));
    fs::write(&path, ".global GND\n.subckt load a GND\nR1 a gnd 1k\n.ends\n").expect("a file of cells");
    let cells = [ModelFile { path: path.clone(), sha256: None, section: None }];
    let run = |netlist: &str, testbench: &str| simulate_with(netlist, testbench, &cells, &Analysis::OperatingPoint);
    let point = run("R1 in a 1k\nX1 a gnd load\nX2 a 0 load", "V1 in Gnd 3\n.save v(a) v(a,gnd) v(GND) v(0)");
    let refused = run("R1 in a 1k\nX1 a vss load\nR2 vss 0 1k", "V1 in 0 3");
    let _ = fs::remove_file(path);
    // Two of 1k in parallel, behind one.
    assert!((real(&point?, "v(a)")[0] - 1.0).abs() < 1e-9);
    let refused = refused.expect_err("a port gnd on another net").to_string();
    assert!(refused.contains("\"X1 a vss load\" connects \"vss\" to the port \"gnd\" of \"load\""), "{refused}");
    Ok(())
}

#[test]
#[ignore = "needs an installed ngspice"]
fn a_circuit_that_cannot_be_simulated_is_refused() {
    let op = Analysis::OperatingPoint;
    let cases = [
        ("M1 a a 0 0 nch w=1u l=1u", "V1 a 0 1", &op, "could not find a valid modelname"),
        ("X1 a nosuch", "V1 a 0 1", &op, "unknown subckt"),
        ("R1 a 0 {nope}", "V1 a 0 1", &op, "fatal error"),
        ("R1 a 0 1k", "V1 a 0 1\nV2 a 0 2", &op, "singular matrix"),
        ("R1 x 0 1e12", "B1 x 0 I=v(x)*v(x)+1", &op, "aborted"),
        ("C1 x 0 1p", "B1 x 0 I=-v(x)*v(x)-1\n.ic v(x)=0", &transient("1n", "1u", None), "aborted"),
        ("R1 a 0 1k", "I1 a 0 1", &dc("0", "1", "0.1"), "is not in the circuit"),
        ("R1 a 0 1k", "V1 a 0 1\n.temp 27 100", &op, "Could not set temperature"),
        ("R1 a 0 1k", "V1 a 0 1\n.if (0)", &op, "Mismatch of .if"),
        ("R1 a 0 1k", "V1 a 0 1\n.subckt x a", &op, "Mismatch of .subckt"),
    ];
    for (netlist, testbench, analysis, expected) in cases {
        match simulate(netlist, testbench, analysis) {
            Err(Refusal::Tool { reason, .. }) => assert!(reason.contains(expected), "{netlist:?}: {reason}"),
            other => panic!("{netlist:?} gave {other:?}"),
        }
    }
}

/// ngspice writes out a function wherever it is used, so its text doubles with every level.
#[test]
#[ignore = "needs an installed ngspice"]
fn a_small_circuit_cannot_take_all_the_memory() {
    let options = RunOptions { timeout: Duration::from_secs(10), max_memory_bytes: 100 << 20, ..RunOptions::default() };
    let testbench = format!(".func f(x) {{x*x}}\nB1 a 0 I={}v(a){}", "f(".repeat(22), ")".repeat(22));
    let refused = simulate_within(&options, "R1 a 0 1k", &testbench, &[], &Analysis::OperatingPoint);
    assert!(matches!(&refused, Err(Refusal::Tool { reason, .. }) if reason.contains("bytes of memory")), "{refused:?}");
}
