use std::ffi::OsString;

use super::*;

const NEEDED: &str = "chip INV --library work --pdk pdks/example";

fn parsed(line: &str) -> Result<PlaceCommand> {
    let args: Vec<OsString> = line.split(' ').map(OsString::from).collect();
    parse(args.iter().map(OsString::as_os_str))
}

#[track_caller]
fn arguments(line: &str) -> PlaceArgs {
    match parsed(line) {
        Ok(PlaceCommand::Run(args)) => *args,
        other => panic!("{line}: {other:?}"),
    }
}

/// What `NEEDED --missing` asks for.
fn missing() -> PlaceArgs {
    PlaceArgs {
        dir: "chip".into(),
        cell: "INV".into(),
        library: "work".into(),
        pdk: "pdks/example".into(),
        instances: None,
        at: None,
        distance: None,
        bulk_contact: true,
        ignore: vec![],
        replace: false,
        dry_run: false,
        json: false,
    }
}

#[test]
fn reads_every_option() {
    assert_eq!(arguments(&format!("{NEEDED} --missing")), missing());
    let all = arguments(&format!("--missing --distance 500 --no-tap --ignore ad --ignore as --dry-run --json {NEEDED}"));
    let expected =
        PlaceArgs { distance: Some(500), bulk_contact: false, ignore: vec!["ad".into(), "as".into()], dry_run: true, json: true, ..missing() };
    assert_eq!(all, expected);
    let named = |names: &[&str]| PlaceArgs { instances: Some(names.iter().map(|&name| name.to_owned()).collect()), ..missing() };
    let replacing = arguments(&format!("{NEEDED} --instance MN --instance mn --replace --distance 0"));
    assert_eq!(replacing, PlaceArgs { replace: true, distance: Some(0), ..named(&["MN", "mn"]) });

    let at = |mirror_x, rotation| Some(Transform { mirror_x, rotation, offset: Point { x: -500, y: 1000 } });
    let upright = arguments(&format!("{NEEDED} --instance MN --at -500,1000"));
    assert_eq!(upright, PlaceArgs { at: at(false, Rotation::R0), ..named(&["MN"]) });
    for (name, turned) in [("R90", at(false, Rotation::R90)), ("MX", at(true, Rotation::R0))] {
        let args = arguments(&format!("{NEEDED} --instance MN --orient {name} --at -500,1000"));
        assert_eq!(args, PlaceArgs { at: turned, ..named(&["MN"]) }, "{name}");
    }
    assert_eq!(arguments("--missing --library=work --pdk pdks/example -- --chip INV").dir, PathBuf::from("--chip"));
    for line in ["--help", "-h", "help", &format!("{NEEDED} --missing --help")] {
        assert_eq!(parsed(line), Ok(PlaceCommand::Help));
    }
    assert_eq!(parsed("--version"), Ok(PlaceCommand::Version));
}

#[test]
fn refuses_options_that_do_not_fit_together() {
    let one = "--instance MN";
    for (options, expected) in [
        ("", "one of --missing and --instance is required to say what to place, and not both"),
        ("--missing --instance MN", "one of --missing and --instance is required"),
        ("--missing --replace", "--replace is about a cell that is there already"),
        ("--missing --at 0,0", "it cannot be given with --missing"),
        (&format!("{one} --instance MP --at 0,0"), "it cannot be given with several instances"),
        (&format!("{one} --at 0,0 --replace"), "it cannot be given with --replace"),
        (&format!("{one} --at 0,0 --distance 200"), "it cannot be given with --distance"),
        (&format!("{one} --orient R90"), "--orient needs --at"),
        (&format!("{one} {one}"), "--instance \"MN\" is given more than once"),
        (&format!("{one} --at 0,0 --at 5,5"), "--at is given more than once"),
        (&format!("{one} --at 0;0"), "must be <x>,<y> in whole nanometres"),
        (&format!("{one} --at 0,1.5"), "must be <x>,<y> in whole nanometres"),
        (&format!("{one} --at 0,9223372036854775808"), "must be <x>,<y> in whole nanometres"),
        ("--missing --distance -1", "must be a whole number of nanometres, not below 0"),
        ("--missing --distance 1.5", "must be a whole number of nanometres, not below 0"),
        ("--missing --distance 5 --distance 5", "--distance is given more than once"),
        ("--missing --ignore ad=1p", "must be the name of a parameter"),
        ("--missing --ignore ad --ignore AD", "--ignore \"AD\" is given more than once"),
        ("--missing --library other", "--library is given more than once"),
        ("--missing --pdk other", "--pdk is given more than once"),
        ("--missing --merge none", "unexpected option \"--merge\""),
        ("--missing more", "unexpected argument \"more\""),
    ] {
        let line = format!("{NEEDED} {options}");
        let reason = parsed(line.trim_end()).unwrap_err().to_string();
        assert!(reason.contains(expected), "{line}: {reason}");
    }
    for (line, expected) in [
        ("chip --library work --pdk p --missing", "place-layout takes <dir> <cell>"),
        ("chip INV --pdk p --missing", "--library is required"),
        ("chip INV --library work --missing", "--pdk"),
        ("chip INV --library", "--library requires a value"),
    ] {
        let reason = parsed(line).unwrap_err().to_string();
        assert!(reason.contains(expected), "{line}: {reason}");
    }
}

#[test]
fn a_description_of_a_rule_stays_on_its_line() {
    assert_eq!(one_line("every contact\r\n  lies on\tactive\u{1b}[31m"), "every contact lies on active [31m");
}
