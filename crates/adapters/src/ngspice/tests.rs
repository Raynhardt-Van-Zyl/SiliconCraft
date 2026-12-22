use siliconcraft_netlist::parse;
use siliconcraft_waveform::{Complex, Signal, Sweep};

use super::*;

fn transient(step: &str, stop: &str, max_step: Option<&str>) -> Analysis {
    Analysis::Transient { step: step.into(), stop: stop.into(), max_step: max_step.map(str::to_owned) }
}

fn dc(source: &str, start: &str, stop: &str, step: &str) -> Analysis {
    Analysis::DcSweep { source: source.into(), start: start.into(), stop: stop.into(), step: step.into() }
}

fn ac(points_per_decade: u32, start: &str, stop: &str) -> Analysis {
    Analysis::Ac { points_per_decade, start_hz: start.into(), stop_hz: stop.into() }
}

fn plot(quantity: Option<Quantity>, sweep: &[f64], values: Values) -> WaveformSet {
    let sweep = quantity.map(|quantity| Sweep { name: "sweep".into(), quantity, attributes: Vec::new(), values: sweep.to_vec() });
    let signal = Signal { name: "v(out)".into(), quantity: Quantity::Voltage, attributes: Vec::new(), values };
    WaveformSet { analysis: "Some Analysis".into(), sweep, signals: vec![signal], ..WaveformSet::default() }
}

fn real(quantity: Quantity, sweep: &[f64]) -> WaveformSet {
    plot(Some(quantity), sweep, Values::Real(vec![0.5; sweep.len()]))
}

#[test]
fn analyses_become_cards_with_plain_decimals() -> Result<()> {
    let card = |analysis: Analysis| Plan::new(&analysis).map(|plan| plan.card);
    assert_eq!(card(Analysis::OperatingPoint)?, ".op");
    assert_eq!(card(dc("Vin", "-1", "1.8", "10m"))?, ".dc Vin -1 1.8 0.01");
    assert_eq!(card(ac(20, "1", "1MEG"))?, ".ac dec 20 1 1000000");
    assert_eq!(card(transient("1p", "10ns", None))?, ".tran 0.000000000001 0.00000001");
    assert_eq!(card(transient("1n", "1u", Some("0.5n")))?, ".tran 0.000000001 0.000001 0 0.0000000005");
    Ok(())
}

#[test]
fn analyses_that_make_no_sense_are_refused() {
    let wrong = [
        dc("R1", "0", "1", "0.1"),
        dc("V", "0", "1", "0.1"),
        dc("V1 0 1 1\n.control", "0", "1", "0.1"),
        dc("V1", "1", "1", "0.1"),
        dc("V1", "0", "1", "0"),
        dc("V1", "1", "0", "-0.1"),
        ac(0, "1", "10"),
        ac(10, "0", "10"),
        ac(10, "10", "10"),
        transient("0", "1n", None),
        transient("2n", "1n", None),
        transient("1n", "10n", Some("0")),
        transient("1n", "{tstop}", None),
        transient("1n", "10n\n.control", None),
    ];
    for analysis in wrong {
        assert!(matches!(Plan::new(&analysis), Err(Refusal::Invalid { .. })), "{analysis:?}");
    }
}

#[test]
fn a_sweep_must_reach_from_start_to_stop() -> Result<()> {
    let time = |values: &[f64]| real(Quantity::Time, values);
    let voltage = |values: &[f64]| real(Quantity::Voltage, values);
    let frequency = |values: &[f64]| plot(Some(Quantity::Frequency), values, Values::Complex(vec![Complex::default(); values.len()]));

    let plan = Plan::new(&transient("1n", "10n", None))?;
    for complete in [&[0.0, 3e-9, 1e-8][..], &[0.0, 1e-8 * (1.0 + 1e-15)], &[0.0, 9.9999e-9]] {
        assert_eq!(plan.check(&time(complete)), Ok(()), "{complete:?}");
    }
    for partial in [&[0.0, 3e-9][..], &[0.0, 9.9e-9], &[0.0], &[5e-9, 1e-8], &[0.0, 1.1e-8], &[0.0, f64::NAN, 1e-8], &[0.0, f64::NAN], &[]] {
        assert!(plan.check(&time(partial)).is_err(), "{partial:?}");
    }

    // 0, 0.3, 0.6 and 0.9 are all the points up to 1.
    let plan = Plan::new(&dc("V1", "0", "1", "0.3"))?;
    assert_eq!(plan.check(&voltage(&[0.0, 0.3, 0.6, 0.9])), Ok(()));
    for partial in [&[0.0, 0.3, 0.6][..], &[0.3, 0.6, 0.9]] {
        assert!(plan.check(&voltage(partial)).is_err(), "{partial:?}");
    }

    let plan = Plan::new(&ac(1, "1", "500"))?;
    assert_eq!(plan.check(&frequency(&[1.0, 10.0, 100.0])), Ok(()));
    for partial in [&[1.0, 10.0][..], &[10.0, 100.0]] {
        assert!(plan.check(&frequency(partial)).is_err(), "{partial:?}");
    }
    Ok(())
}

#[test]
fn a_plot_must_be_what_the_analysis_gives() -> Result<()> {
    let point = plot(None, &[], Values::Real(vec![1.8]));
    let op = Plan::new(&Analysis::OperatingPoint)?;
    let tran = Plan::new(&transient("1n", "10n", None))?;
    assert_eq!(op.check(&point), Ok(()));
    let reason = tran.check(&point).expect_err("an operating point is no transient");
    assert!(reason.contains("\"Some Analysis\"") && reason.contains(".tran"), "{reason}");
    assert!(op.check(&real(Quantity::Time, &[0.0, 1e-8])).is_err());
    assert!(tran.check(&real(Quantity::Voltage, &[0.0, 1e-8])).is_err());

    let complex = Values::Complex(vec![Complex::default(); 2]);
    assert!(tran.check(&plot(Some(Quantity::Time), &[0.0, 1e-8], complex)).is_err(), "a transient is real");
    let plan = Plan::new(&ac(1, "1", "10"))?;
    assert!(plan.check(&real(Quantity::Frequency, &[1.0, 10.0])).is_err(), "an AC analysis is complex");

    for value in [f64::NAN, f64::INFINITY] {
        assert!(op.check(&plot(None, &[], Values::Real(vec![value]))).is_err_and(|reason| reason.contains("finite")));
        let values = Values::Complex(vec![Complex { re: 0.0, im: value }, Complex::default()]);
        assert!(plan.check(&plot(Some(Quantity::Frequency), &[1.0, 10.0], values)).is_err());
    }
    let empty = WaveformSet { signals: Vec::new(), ..point };
    assert!(op.check(&empty).is_err_and(|reason| reason.contains("no signals")));
    Ok(())
}

#[test]
fn the_circuit_file_starts_with_a_fixed_title_and_ends_with_the_analysis() -> Result<()> {
    let netlist = parse("*ng_script\n.subckt cell a b\nR1 a b 1k\n.ends cell\nX1 in 0 cell\n", Dialect::Ngspice)?;
    let job = NgspiceJob { netlist: &netlist, testbench: "V1 in 0 1", models: &[], analysis: &Analysis::OperatingPoint };
    let expected = "SiliconCraft\n.lib models-1.spice tt\n.subckt cell a b\nR1 a b 1k\n.ends cell\nX1 in 0 cell\nV1 in 0 1\n.op\n.end\n";
    assert_eq!(circuit(&job, ".lib models-1.spice tt\n", ".op")?, expected);

    let refused = circuit(&NgspiceJob { testbench: "V1 in 0 1\n.control", ..job }, "", ".op").expect_err("a control block");
    assert!(refused.to_string().contains("line 2 of the testbench"), "{refused}");
    let refused = circuit(&NgspiceJob { testbench: "+ .control", ..job }, "", ".op").expect_err("a loose continuation");
    assert!(refused.to_string().contains("line 1 of the testbench"), "{refused}");
    let including = Netlist { includes: vec!["/etc/passwd".into()], ..netlist.clone() };
    let refused = circuit(&NgspiceJob { netlist: &including, ..job }, "", ".op").expect_err("an include");
    assert!(refused.to_string().contains("\"/etc/passwd\""), "{refused}");
    Ok(())
}

#[test]
fn models_with_sections_need_one_of_them() -> Result<()> {
    let model = |section: Option<&str>| ModelFile { path: "corners.lib".into(), section: section.map(str::to_owned) };
    let sections = b".lib tt\n.endl\n.lib ss\n.endl\n";
    assert_eq!(include(&model(Some("TT")), sections, "models-1.spice")?, ".lib models-1.spice TT\n");
    assert_eq!(include(&model(None), b".model d1 d", "models-1.spice")?, ".include models-1.spice\n");
    let unnamed = include(&model(None), sections, "m").expect_err("no section is named").to_string();
    assert!(unnamed.contains("the sections tt, ss"), "{unnamed}");
    for section in ["ff", "", "tt ss", "tt\n.control"] {
        assert!(include(&model(Some(section)), sections, "m").is_err_and(|refusal| refusal.to_string().contains("no section")), "{section:?}");
    }
    let refused = include(&model(None), b"* models\n.include more.spice", "m").expect_err("a nested file").to_string();
    assert!(refused.contains("line 2 of corners.lib"), "{refused}");
    Ok(())
}

#[test]
fn reads_only_the_documented_version_line() {
    let banner =
        |version: &str| format!("******\n** ngspice-{version} : Circuit level simulation program\n** The U. C. Berkeley CAD Group\n******\n");
    for known in ["26", "42", "43.2", "44+"] {
        assert_eq!(version(&banner(known)), Some(known.to_owned()));
        assert_eq!(version(&banner(known).replace('\n', "\r\n")), Some(known.to_owned()));
    }
    for unknown in ["", "x", "42-beta", "42.", ".1", "+", "4 2"] {
        assert_eq!(version(&banner(unknown)), None, "{unknown:?}");
    }
    assert_eq!(version("ngspice-42"), None);
    assert_eq!(version(&banner("42").repeat(2)), None, "two versions leave a doubt");
}

#[test]
fn lines_of_the_log_that_spoil_the_result() {
    let problems = [
        "Error on line 5 or its substitute:",
        "ERROR: fatal error in ngspice, exit(1)",
        "doAnalyses: TRAN:  Timestep too small; time = 1.2e-09, timestep = 1.25e-20: trouble with node \"out\"",
        "Warning: singular matrix:  check node x1.n2",
        "No convergence in DC operating point",
        "run simulation(s) aborted",
        "doAnalyses: iteration limit reached",
        "tran simulation(s) failed",
        "could not find a valid modelname",
        "Simulation interrupted due to error!",
    ];
    for line in problems {
        assert_eq!(classify(line), Notice::Problem, "{line:?}");
    }
    let warnings = [
        "Warning: Dynamic gmin stepping failed",
        "Note: Starting source stepping",
        "Warning: v1: no DC value, transient time 0 value used",
        "unrecognized parameter (foo) - ignored",
    ];
    for line in warnings {
        assert_eq!(classify(line), Notice::Warning, "{line:?}");
    }
    let harmless =
        ["", "Doing analysis at TEMP = 27.000000", "No. of Data Rows : 58", "error   1.8", "x1.error\t-2.5e-12", "err_amp ready", "Total errors: 0"];
    for line in harmless {
        assert_eq!(classify(line), Notice::Nothing, "{line:?}");
    }
    assert_eq!(classify("Error: 5"), Notice::Problem);
}
