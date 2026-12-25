//! Simulations with an installed ngspice, which the build servers do not have. Run them with
//! `cargo test -p siliconcraft-adapters --test installed_ngspice -- --ignored`.
#![allow(clippy::expect_used, clippy::panic)] // The helpers are test code, but Clippy only sees that in a #[test].

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use proptest::prelude::*;
use proptest::sample::select;
use proptest::strategy::ValueTree;
use proptest::test_runner::TestRunner;
use siliconcraft_adapters::{Analysis, ModelFile, NgspiceJob, Refusal, Result, RunOptions, Tool, check_ngspice, detect, run_ngspice};
use siliconcraft_netlist::{Dialect, Netlist, parse};
use siliconcraft_waveform::{Derivation, Measurement, Quantity, Values, WaveformSet, add_derived, derive, measure};

/// The cards that the adapter accepts, which its unit tests use too.
#[path = "../src/cards/nets/forms.rs"]
mod forms;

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

/// Whether two voltages are the same but for the rounding of a sum in ngspice.
fn is_close(found: Option<f64>, expected: f64) -> bool {
    found.is_some_and(|found| (found - expected).abs() < 1e-9)
}

fn voltage(point: &WaveformSet, name: &str) -> Option<f64> {
    point.signals.iter().any(|signal| signal.name == name).then(|| real(point, name)[0])
}

/// What is wrong with the first point of a circuit that is all in the testbench.
fn difference(circuit: &str, analysis: &Analysis, expected: &[(&str, f64)]) -> Option<String> {
    let point = match simulate("R9 idle 0 1k", circuit, analysis) {
        Ok(point) => point,
        Err(refusal) => return Some(refusal.to_string()),
    };
    let wrong = expected.iter().find(|(name, expected)| !is_close(voltage(&point, name), *expected));
    wrong.map(|(name, expected)| format!("{name} is {:?} and not {expected}", voltage(&point, name)))
}

/// A current of 1 A into 1 kohm on each net, so that one with nothing else on it has 1000 V.
fn loads(nets: &[&str]) -> String {
    nets.iter().map(|net| format!("I{net} 0 {net} 1\nR{net} {net} 0 1k\n")).collect()
}

/// Every card that the unit tests call harmless means to ngspice what it says.
#[test]
#[ignore = "needs an installed ngspice"]
fn accepted_cards_are_read_as_they_are_written() {
    let op = Analysis::OperatingPoint;
    // A parameter `w` that is not read has another value.
    let default = |card: &str| if card.to_ascii_lowercase().contains('w') { 99 } else { 2 };
    let sources = "V1 a 0 1\nV2 b 0 2\nV3 zw 0 {w}\n.ends\n";
    let mut wrong = Vec::new();
    let mut check = |form: &str, difference: Option<String>| wrong.extend(difference.map(|difference| format!("{form:?}: {difference}")));
    for form in forms::SUBCIRCUITS {
        let circuit = format!("{}.param w={}\nX1 p q s\n.subckt {form}\n{sources}", loads(&["p", "q"]), default(form));
        check(form, difference(&circuit, &op, &[("v(p)", 1.0), ("v(q)", 2.0), ("v(x1.zw)", 2.0)]));
    }
    for form in forms::INSTANCES {
        let circuit = format!("{}{form}\n.subckt s a b w={} k=1\n{sources}", loads(&["p", "q"]), default(form));
        let inner = if form.starts_with("X(") { "v(x(3).zw)" } else { "v(x1.zw)" };
        check(form, difference(&circuit, &op, &[("v(p)", 1.0), ("v(q)", 2.0), (inner, 2.0)]));
    }
    for form in forms::GLOBALS {
        let circuit = format!("{}X1 s\n.subckt s\nV1 a 0 1\nV2 b 0 2\n.ends\n.global {form}", loads(&["a", "b"]));
        check(form, difference(&circuit, &op, &[("v(a)", 1.0), ("v(b)", 2.0)]));
    }
    for form in forms::VOLTAGES {
        let circuit = format!("C1 a 0 1\nR1 a 0 1meg\nC2 b 0 1\nR2 b 0 1meg\n.ic {form}");
        check(form, difference(&circuit, &transient("1u", "2u", None), &[("v(a)", 2.0), ("v(b)", 3.0)]));
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

/// Each cell uses its own `in`, and the main circuit the one that is not in a cell.
#[test]
#[ignore = "needs an installed ngspice"]
fn a_nested_subcircuit_is_the_one_that_is_defined_nearest() {
    let inner = |ports: &str, volts: u32| format!(".subckt in {ports}\nV1 a 0 {volts}\n.ends\n");
    let circuit = format!(
        "{}X1 p one\nX2 q other\nX3 r in\n.subckt one a\nX1 a in\n{}.ends\n.subckt other a\n{}X1 a 0 in\n.ends\n{}",
        loads(&["p", "q", "r"]),
        inner("a", 1),
        inner("a gnd", 2),
        inner("a", 3),
    );
    assert_eq!(difference(&circuit, &Analysis::OperatingPoint, &[("v(p)", 1.0), ("v(q)", 2.0), ("v(r)", 3.0)]), None);
}

#[test]
#[ignore = "needs an installed ngspice"]
fn a_file_of_models_with_every_harmless_form_is_simulated() -> Result<()> {
    let path = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join(format!("foundry {}.lib", std::process::id()));
    fs::write(&path, forms::FOUNDRY).expect("a file of models");
    let run = |section: &str| {
        let models = [ModelFile { path: path.clone(), sha256: None, section: Some(section.into()) }];
        let circuit = "X1 p 0 0 rpoly w=1u\nX2 d d 0 0 nch_1 w=2u nf=2\nX3 low 0 tie\nX4 dummy\nR1 p low 1g\nR2 d 0 1k";
        simulate_with(circuit, "I1 0 p 1m", &models, &Analysis::OperatingPoint)
    };
    let results = [run("tt"), run("ss")];
    let _ = fs::remove_file(&path);
    for (result, expected) in results.into_iter().zip([0.492, 0.592]) {
        let point = result?;
        assert!((real(&point, "v(p)")[0] - expected).abs() < 1e-5, "{}", real(&point, "v(p)")[0]);
    }
    Ok(())
}

/// The reasons to refuse are what ngspice does with these circuits. Without the checks they would run and give this.
#[test]
#[ignore = "needs an installed ngspice"]
fn refused_circuits_are_refused_before_ngspice_starts() {
    let cell = |ports: &str| format!("V1 a 0 10\nR1 a y 1k\nR2 vss 0 1k\nX1 y vss s\n.subckt s {ports}\nR1 p gnd 1k\n.ends");
    for (circuit, reason) in [
        (cell("p,gnd"), "\".subckt s p,gnd\": \"p,gnd\": ngspice 42 does not split this card at a comma"),
        (cell("p w=1 gnd"), "\".subckt s p w=1 gnd\": \"gnd\" behind the parameter \"w\""),
        (cell("p gnd"), "\"X1 y vss s\" connects \"vss\" to the port \"gnd\" of \"s\""),
        (cell("p"), "the number of nets is 2, but the number of ports of \"s\" is 1"),
        (cell("p gnd") + "\n.subckt s p vss\nR1 p vss 1k\n.ends", "\"s\" is defined twice"),
        ("X1 a s\n.subckt s p\nX1 p s\n.ends".to_owned(), "\"X1 p s\" places \"s\" inside itself"),
        ("V1 a 0 5\nE1 p 0 a 0 {3}-1".to_owned(), "\"{3}-1\": ngspice 42 reads two numbers here"),
        ("I1 0 a 1m\nD1 a 0 d\n.model d d n=4/2".to_owned(), "\"4/2\": ngspice 42 reads only one number of this"),
        ("V1 a 0 10\nX1 a (gnd) a s\n.subckt s p q r\nR1 p r 1k\n.ends".to_owned(), "\"(gnd)\": ngspice 42 takes this bracket for a net"),
    ] {
        let refused = simulate("R9 idle 0 1k", &circuit, &Analysis::OperatingPoint).expect_err(&circuit);
        assert!(matches!(refused, Refusal::Unsupported { .. }) && refused.to_string().contains(reason), "{refused}");
    }
}

/// One of `spellings`, and most of the time the first.
fn mostly(spellings: &[&str]) -> impl Strategy<Value = String> + Clone + use<> {
    let spellings: Vec<String> = spellings.iter().map(|&spelling| spelling.to_owned()).collect();
    prop_oneof![12 => Just(spellings[0].clone()), 1 => select(spellings)]
}

/// The cards of a cell with the ports `a`, `b` and `c`, a parameter `w` of 2 and a parameter `k` of 3, on the nets `p`, `q` and
/// `r`. There is a `#` where the number of the cell belongs. Many of these spellings are odd, but somebody who reads one sees
/// that circuit.
fn spelling() -> impl Strategy<Value = String> {
    let gap = || {
        mostly(&[
            " ",
            "  ",
            "\t",
            ", ",
            " ,",
            " , ",
            "\n+ ",
            "\n+",
            ",",
            ",,",
            " ; x\n+ ",
            " $ x=1\n+ ",
            "\n* x\n+ ",
            " params: ",
            " ( ",
            " (",
            ") ",
            " ) ",
            ") (",
            "),(",
            ")",
            "\" \"",
            "\"",
            " x=1 ",
        ])
    };
    let names = move |names: [&str; 3]| {
        let name = |name: &str| {
            mostly(&["N", "(N)", "( N )", "\"N\"", "'N'", "{N}", "((N))"].map(|odd| odd.replace('N', name)).each_ref().map(String::as_str))
        };
        // Some lists have brackets around all or a part of them.
        let start = mostly(&["", "(", "(", "( ", ",", "\""]);
        let end = mostly(&["", ")", ")", " )", ",", "\""]);
        (0..5, start, name(names[0]), gap(), name(names[1]), gap(), name(names[2]), end).prop_map(|(wrap, start, a, first, b, second, c, end)| {
            let (open, close) = if wrap == 0 { ("(", ")") } else { ("", "") };
            (format!("{open}{start}{a}{first}{b}"), format!("{second}{c}{end}{close}"))
        })
    };
    let parameters = move || {
        let start = mostly(&[" ", " params: ", " params:", "params: ", " PARAMS: ", "\n+ ", ", ", " ,", ",", "", " params ", " param: "]);
        let equal = || mostly(&["=", " = ", "= ", " =", "\n+ = ", "=="]);
        let w = mostly(&["2", "{2}", "'2'", "{1 + 1}", "1 + 1", "\"2\"", "(1+1)", "max(1,2)", "1+1", "{1}*2", "\"1 + 1\""]);
        let k = mostly(&["3", "{3}", "'3'", "'1 + 2'", "1 + 2", "\"3\"", "1+2", "(1 + 2)", "'1'+2", "max(1, 3)"]);
        (start, equal(), w, gap(), equal(), k)
            .prop_map(|(start, first, w, gap, second, k)| (format!("{start}w{first}{w}{gap}"), format!("k{second}{k}")))
    };
    let end = || mostly(&["", " ; x=1 y", " $ x", " // x", ";x", " * x", ",", " params:", " /"]);
    // One time in ten, the last port stands behind the first parameter.
    let card = (names(["a", "b", "c"]), parameters(), end(), 0..10).prop_map(|((ab, c), (w, k), end, late)| {
        if late == 0 { format!("{ab}{w}{} {k}{end}", c.trim_start()) } else { format!("{ab}{c}{w}{k}{end}") }
    });
    let cell = "V1 a 0 1\nV2 b 0 2\nV3 c 0 3\nV4 zw 0 {w}\nV5 zk 0 {k}\n.ends\n";
    let nets = (mostly(&[" ", ",", "\t", ""]), names(["p#", "q#", "r#"]), mostly(&[" ", " / ", ", ", ",", ""]))
        .prop_map(|(start, (pq, r), place)| format!("X#{start}{pq}{r}{place}s#"));
    let of_subcircuit = (card, nets.clone(), end()).prop_map(move |(card, nets, end)| format!("{nets}{end}\n.subckt s# {card}\n{cell}"));
    let of_instance =
        (nets, parameters(), end()).prop_map(move |(nets, (w, k), end)| format!("{nets}{w}{k}{end}\n.subckt s# a b c w=9 k=9 x=0\n{cell}"));
    prop_oneof![of_subcircuit, of_instance]
}

/// Simulate all circuits together and compare each with what is written. Returns how many of them stop ngspice.
fn compare(circuits: &[(usize, String)]) -> usize {
    if circuits.is_empty() {
        return 0;
    }
    let text: String = circuits
        .iter()
        .map(|(at, circuit)| loads(&["p", "q", "r"].map(|net| format!("{net}{at}")).each_ref().map(|net| net.as_str())) + circuit)
        .collect();
    match simulate("R9 idle 0 1k", &text, &Analysis::OperatingPoint) {
        Ok(point) => {
            for (at, circuit) in circuits {
                let names = [format!("v(p{at})"), format!("v(q{at})"), format!("v(r{at})"), format!("v(x{at}.zw)"), format!("v(x{at}.zk)")];
                let found = names.map(|name| voltage(&point, &name));
                let is_right = found.iter().zip([1.0, 2.0, 3.0, 2.0, 3.0]).all(|(found, expected)| is_close(*found, expected));
                assert!(is_right, "ngspice reads something else here, {found:?}:\n{circuit}");
            }
            0
        }
        Err(Refusal::Tool { .. }) if circuits.len() == 1 => {
            println!("ngspice stops at {}", circuits[0].1.split("\nV1").next().unwrap_or_default().replace('\n', "\\n"));
            1
        }
        Err(Refusal::Tool { .. }) => {
            let (first, second) = circuits.split_at(circuits.len() / 2);
            compare(first) + compare(second)
        }
        Err(refusal) => panic!("the circuits were accepted one by one, but not together: {refusal}"),
    }
}

/// However a circuit is spelled, it is refused, or ngspice stops, or it is simulated as it is written.
#[test]
#[ignore = "needs an installed ngspice"]
fn random_spellings_are_refused_or_simulated_as_written() {
    const RUNS: usize = 10;
    const EACH: usize = 200;
    let netlist = parse("title\nR9 idle 0 1k\n", Dialect::Ngspice).expect("a netlist");
    let is_accepted =
        |testbench: &str| check_ngspice(&NgspiceJob { netlist: &netlist, testbench, models: &[], analysis: &Analysis::OperatingPoint }).is_ok();
    let mut runner = TestRunner::default();
    let spelling = spelling();
    let (mut accepted, mut stopped) = (0, 0);
    for _ in 0..RUNS {
        let circuits = (0..EACH).map(|at| (at, spelling.new_tree(&mut runner).expect("a spelling").current().replace('#', &at.to_string())));
        let circuits: Vec<_> = circuits.filter(|(_, circuit)| is_accepted(circuit)).collect();
        accepted += circuits.len();
        stopped += compare(&circuits);
    }
    println!("{accepted} of {} accepted, of which {stopped} stopped ngspice", RUNS * EACH);
    // Otherwise this would say little.
    assert!((accepted - stopped) * 10 > RUNS * EACH && stopped * 10 < accepted, "{accepted} accepted, {stopped} stopped");
}
