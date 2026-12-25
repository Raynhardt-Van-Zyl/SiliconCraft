use std::ffi::OsString;

use siliconcraft_engine::{Crossing, Edge, Measurement, Quantity, Signal, Sweep, Values, WaveformSet};

use super::*;

const NEEDED: &str = "chip INV --library work --pdk pdk --testbench tb.cir";

fn parsed(line: &str, more: &[&str]) -> Result<SimulateCommand> {
    let args: Vec<OsString> = line.split(' ').chain(more.iter().copied()).map(OsString::from).collect();
    parse(args.iter().map(OsString::as_os_str))
}

fn request(line: &str, more: &[&str]) -> SimulateRequest {
    match parsed(line, more) {
        Ok(SimulateCommand::Run(request)) => *request,
        other => panic!("{other:?}"),
    }
}

fn refused(line: &str, more: &[&str]) -> String {
    match parsed(line, more) {
        Err(Refusal::Invalid { what: WHAT, reason }) => reason,
        other => panic!("{line} {more:?}: {other:?}"),
    }
}

fn asked(text: &str) -> Measurement {
    AskedMeasurement::parse(text).unwrap().measurement
}

#[test]
fn reads_every_option() {
    let least = request(NEEDED, &[]);
    assert_eq!((least.dir.as_path(), least.cell.as_str(), least.library.as_str()), (Path::new("chip"), "INV", "work"));
    assert_eq!((least.pdk.as_path(), least.testbench.as_path()), (Path::new("pdk"), Path::new("tb.cir")));
    assert_eq!((least.timeout, least.json, least.measurements.len(), least.derivations.len()), (Duration::from_secs(600), false, 0, 0));
    assert_eq!((&least.corner, &least.waveforms, &least.ngspice, &least.run_folder), (&None, &None, &None, &None));
    assert_eq!(least.parasitics, None);
    assert_eq!(request(NEEDED, &["--parasitics"]).parasitics, Some(Wires::default()));
    let wires = request(NEEDED, &["--ignore", "ad", "--parasitics", "--merge", "widths", "--ignore", "PD"]).parasitics;
    assert_eq!(wires, Some(Wires { merge: ParallelTransistors::AddWidths, ignore: vec!["ad".into(), "PD".into()] }));

    let options = "--corner tt --waveforms out.csv --ngspice bin/ngspice --timeout 5 --run-folder run --json --measure";
    let more = ["max  v(Y)", "--derive", "Gain = V(Y)/v(a)", "--measure", "min v(y)", "--derive", "level=db20(gain)", "--", "chip", "-INV"];
    let all = request(&format!("--library=-odd --testbench tb.cir --pdk pdk {options}"), &more);
    assert_eq!((all.library.as_str(), all.cell.as_str(), all.corner.as_deref()), ("-odd", "-INV", Some("tt")));
    assert_eq!((all.waveforms, all.ngspice, all.run_folder), (Some("out.csv".into()), Some("bin/ngspice".into()), Some("run".into())));
    assert_eq!((all.timeout, all.json), (Duration::from_secs(5), true));
    // The text is kept, but for the blanks between its words.
    assert_eq!(all.measurements[0], AskedMeasurement { text: "max v(Y)".into(), measurement: Measurement::Max { signal: "v(y)".into() } });
    assert_eq!(all.measurements[1].text, "min v(y)");
    // ngspice writes every name in lower case, so the new ones are in it too.
    let derived: Vec<_> = all.derivations.iter().map(|derivation| (derivation.to_string(), derivation.expression().names().to_vec())).collect();
    let names = |names: &[&str]| names.iter().map(|name| (*name).to_owned()).collect::<Vec<_>>();
    assert_eq!(derived, [("gain = V(Y)/v(a)".to_owned(), names(&["v(y)", "v(a)"])), ("level = db20(gain)".to_owned(), names(&["gain"]))]);
}

#[test]
fn refuses_arguments_that_are_missing_repeated_or_unknown() {
    for (line, expected) in [
        ("chip --library work --pdk pdk --testbench tb.cir", "<dir> <cell>"),
        ("chip INV more --library work --pdk pdk --testbench tb.cir", "<dir> <cell>"),
        ("chip INV --pdk pdk --testbench tb.cir", "--library is required"),
        ("chip INV --library work --testbench tb.cir", "--pdk is required"),
        ("chip INV --library work --pdk pdk", "--testbench is required"),
    ] {
        assert!(refused(line, &[]).contains(expected), "{line}");
    }
    for (more, expected) in [
        (&["--corner", "a", "--corner", "b"][..], "--corner is given more than once"),
        (&["--include", "x"], "unexpected option \"--include\" of simulate"),
        (&["--merge", "widths"], "--merge says how the layout is compared with the schematic, so it needs --parasitics"),
        (&["--ignore", "ad"], "--ignore says how the layout is compared with the schematic, so it needs --parasitics"),
        (&["--parasitics", "--merge", "widths", "--merge", "widths"], "--merge is given more than once"),
        (&["--timeout", "0"], "--timeout \"0\" must be a whole number of seconds"),
        (&["--timeout", "1.5"], "must be a whole number"),
        (&["--timeout", "99999999999999999999"], "must be a whole number"),
        (&["--measure", "max"], "--measure \"max\" is none of these forms:\n  value <signal> at <x>"),
        (&["--derive", "v(y)/v(a)"], "--derive \"v(y)/v(a)\": expected a name, = and an expression, as in gain = v(out)/v(in)"),
        (&["--derive", "g = v(y)/"], "--derive \"g = v(y)/\": at the end of the expression: expected a number, a signal"),
        (&["--derive", "g = db(v(y))"], "at character 1 of the expression, \"db(v(y))\": there is no function \"db\": write db20(x)"),
        (&["--derive", "g = v(net-1)"], "Write 'v(net-1)', in single quotes, for the signal"),
        (&["--derive", "g = 1", "--derive", "G = 2"], "--derive two derived signals have the name \"g\""),
        (&["--derive", "g = h", "--derive", "h = 1"], "\"g\" uses \"h\", which is derived after it"),
        (&["--derive", "g = v(y)-V(GND)"], "\"g\" uses \"v(gnd)\", which is the ground: it is 0 V and has no signal"),
    ] {
        let reason = refused(NEEDED, more);
        assert!(reason.contains(expected), "{more:?}: {reason}");
    }
    assert!(parsed(NEEDED, &["--corner"]).unwrap_err().to_string().contains("--corner"));
}

#[test]
fn help_lists_every_option_and_form() {
    for line in ["--help", "-h", "help", &format!("{NEEDED} --help")] {
        assert_eq!(parsed(line, &[]).unwrap(), SimulateCommand::Help);
    }
    let (help, passed) = run(&SimulateCommand::Help).unwrap();
    assert!(passed && help.contains(measurement::FORMS));
    let options =
        "--library --pdk --testbench --corner --derive --measure --parasitics --merge --ignore --waveforms --ngspice --timeout --run-folder";
    for option in options.split(' ').chain(["--json"]) {
        assert!(help.contains(option), "{option}");
    }
    assert!(help.lines().all(|line| line.len() <= 112), "a line is too long for a console");
    // Every function is in it, and what it shows can be written.
    let functions = parsed(NEEDED, &["--derive", "x = none(1)"]).unwrap_err().to_string();
    let functions = functions.split_once("the functions are ").unwrap().1.split_once(". ").unwrap().0;
    for function in functions.split(", ") {
        assert!(help.contains(&format!(" {function}(")), "{function}");
    }
    for example in help.split("--derive \"").skip(1).map(|rest| rest.split('"').next().unwrap()).filter(|example| !example.contains('<')) {
        assert_eq!(request(NEEDED, &["--derive", example]).derivations.len(), 1, "{example}");
    }
}

#[test]
fn a_measurement_has_one_meaning() {
    let y = || "v(y)".to_owned();
    let crossing = |signal: &str, edge, level| Crossing { signal: signal.into(), level, edge };
    assert_eq!(asked("value V(Y)"), Measurement::Value { signal: y() });
    assert_eq!(asked("value v(y) at 1.5n"), Measurement::ValueAt { signal: y(), at: 1.5e-9 });
    assert_eq!(asked("value v(y) at -900m"), Measurement::ValueAt { signal: y(), at: -0.9 });
    assert_eq!(asked("average v(y)"), Measurement::Average { signal: y() });
    assert_eq!(asked("rise v(y)"), Measurement::RiseTime { signal: y(), low_fraction: 0.1, high_fraction: 0.9 });
    assert_eq!(asked("bandwidth v(y)"), Measurement::Bandwidth3Db { signal: y() });
    let falling = crossing("v(y)", Edge::Falling, 0.9);
    assert_eq!(asked("cross V(Y) falling 0.9"), Measurement::Crossing { crossing: falling.clone(), after: None });
    assert_eq!(asked("cross v(y) falling 900m after 1u"), Measurement::Crossing { crossing: falling.clone(), after: Some(1e-6) });
    let from = crossing("v(a)", Edge::Rising, 0.9);
    let delay = Measurement::Delay { from: from.clone(), to: falling.clone(), after: None };
    assert_eq!(asked("delay v(a) rising 0.9 to v(y) falling 0.9"), delay);
    let later = Measurement::Delay { from, to: falling, after: Some(0.0) };
    assert_eq!(asked("delay v(a) rising 0.9 to v(y) falling 0.9 after 0"), later);

    for text in [
        "",
        "Max v(y)",
        "max v(y) v(a)",
        "value v(y) 1n",
        "value v(y) at",
        "cross v(y) down 0.9",
        "cross v(y) falling",
        "cross v(y) falling 0.9 before 1",
        "cross v(y) falling 0.9 after",
        "delay v(a) rising 0.9 v(y) falling 0.9",
        "delay v(a) rising 0.9 to v(y) up 0.9",
        "peak v(y)",
    ] {
        let refusal = AskedMeasurement::parse(text).unwrap_err().to_string();
        assert!(refusal.contains("is none of these forms"), "{text}: {refusal}");
    }
    for (text, expected) in [("value v(y) at one", "one"), ("cross v(y) falling 0.9V5", "0.9V5"), ("cross v(y) falling 1e999", "1e999")] {
        let refusal = AskedMeasurement::parse(text).unwrap_err().to_string();
        assert!(refusal.contains("--measure: ") && refusal.contains(expected), "{text}: {refusal}");
    }
}

#[test]
fn a_measurement_gives_a_value_with_its_unit_or_a_reason() {
    let signal = |name: &str, quantity, values| Signal { name: name.into(), quantity, attributes: Vec::new(), values: Values::Real(values) };
    let sweep = Sweep { name: "time".into(), quantity: Quantity::Time, attributes: Vec::new(), values: vec![0.0, 1.0, 2.0] };
    let signals = vec![signal("v(y)", Quantity::Voltage, vec![0.0, 0.1, 0.3]), signal("i(v1)", Quantity::Current, vec![-1.0, -1.0, -1.0])];
    let set = WaveformSet { sweep: Some(sweep), signals, ..WaveformSet::default() };
    let derivations = read_derivations(["gain = v(y)/v(z)", "level = v(y)"]).unwrap();
    let derived = [(&derivations[0], Err("there is no v(z)".to_owned())), (&derivations[1], Ok(()))];
    let take = |text: &str| AskedMeasurement::parse(text).unwrap().take(&set, &derived);
    let volt = Some("V".to_owned());
    assert_eq!(take("max v(y)"), Ok((0.3, volt.clone())));
    assert_eq!(take("average i(v1)"), Ok((-1.0, Some("A".into()))));
    assert_eq!(take("max gain"), Err("\"gain\" could not be derived".into()));
    assert_eq!(take("max level"), Err("the result has no signal \"level\", only \"v(y)\", \"i(v1)\"".into()));
    let (at, unit) = take("cross v(y) rising 0.05").unwrap();
    assert!((at - 0.5).abs() < 1e-12 && unit.as_deref() == Some("s"));
    assert_eq!(take("max v(z)"), Err("the result has no signal \"v(z)\", only \"v(y)\", \"i(v1)\"".into()));
    for ground in ["v(0)", "v(gnd)", "V(GND)"] {
        let expected = format!("{:?} is the ground, which is 0 V and has no signal", ground.to_lowercase());
        assert_eq!(take(&format!("max {ground}")), Err(expected));
    }
    assert!(take("cross v(y) falling 0.05").unwrap_err().contains("v(y)"));
    assert!(take("value v(y)").unwrap_err().contains("name a point"));

    assert_eq!(measurement::exact(0.1 + 0.2, volt.as_deref()), "0.30000000000000004 V");
    assert_eq!(measurement::exact(1e-300, None), "1e-300");
}

#[test]
fn a_failed_run_says_what_to_do_about_it() {
    let after = |reason: &str| {
        let refusal = Refusal::tool("run", reason);
        reason_of(failed(refusal, Folder::Given("run".into()), Duration::from_secs(7))).replacen(reason, "", 1)
    };
    let slow = after("ngspice timed out: it did not finish within 7s and was stopped; its output is in tool.log");
    assert_eq!(slow, "\nRaise --timeout, which is 7 seconds, or simulate less: a larger step or a shorter time.");
    let large = "\nName the signals that you need in a .save card, or simulate less: a larger step or a shorter time.";
    assert_eq!(after("ngspice was stopped, because result.raw grew beyond 134217728 bytes"), large);
    assert_eq!(after("ngspice wrote more than 134217728 bytes to result.raw"), large);
    let memory = after("ngspice was stopped, because it took more than 4294967296 bytes of memory; its output is in tool.log");
    assert_eq!(memory, "\nSimulate a smaller circuit: ngspice may take 4 GiB of memory.");
    // The log says it all.
    assert_eq!(after("ngspice exited with code 1; its output is in tool.log\n  timed out"), "");

    // A temporary folder is only kept if ngspice has run in it.
    for (refusal, kept) in [(Refusal::tool("run", "ngspice exited with code 1"), true), (Refusal::conflict("run", "core.lib has changed"), false)] {
        let folder = TemporaryFolder::new().unwrap();
        let path = folder.path().to_owned();
        let advised = failed(refusal, Folder::Temporary(folder), Duration::from_secs(7)).to_string();
        assert_eq!((path.exists(), advised.contains("is kept")), (kept, kept));
        let _ = std::fs::remove_dir(path);
    }
}
