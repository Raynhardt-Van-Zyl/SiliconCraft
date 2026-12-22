use super::*;

/// Parses a command line that is written with single spaces.
fn parsed(line: &str) -> Result<SchematicCommand> {
    parse(line.split(' ').map(OsStr::new))
}

fn action(line: &str) -> SchematicAction {
    match parsed(line) {
        Ok(SchematicCommand::Run(request)) => request.action,
        other => panic!("{line}: {other:?}"),
    }
}

fn refused(line: &str) -> String {
    match parsed(line) {
        Err(Refusal::Invalid { reason, .. }) => reason,
        other => panic!("{line} was not refused: {other:?}"),
    }
}

fn at(x: i64, y: i64) -> NamedAnchor {
    NamedAnchor::At(Point { x, y })
}

fn pin(instance: &str, pin: &str) -> NamedAnchor {
    NamedAnchor::Pin { instance: instance.into(), pin: pin.into() }
}

#[test]
fn a_point_with_a_minus_is_never_an_option() {
    assert_eq!(action("wire p C -200,300 -1,-2 --library w"), SchematicAction::Wire { from: at(-200, 300), to: at(-1, -2) });
    assert_eq!(action("wire p C --library w MN.d -200,0"), SchematicAction::Wire { from: pin("MN", "d"), to: at(-200, 0) });
    assert_eq!(action("junction p C -200,0 --library w"), SchematicAction::Junction { at: at(-200, 0) });
    assert_eq!(action("label p C A -200,0 --library w --json"), SchematicAction::Label { name: "A".into(), at: at(-200, 0) });
    let place = |name: &str, at| SchematicAction::Port { name: name.into(), direction: PortDirection::InOut, at };
    assert_eq!(action("port p C A in_out -200,0 --library w"), place("A", at(-200, 0)));
    assert_eq!(action("port p C A in_out --library w -- -200,0"), place("A", at(-200, 0)));
    let moved = SchematicAction::Move { name: "MN".into(), at: Some(Point { x: -5, y: -6 }), orientation: None, connect: false };
    assert_eq!(action("move p C MN --at -5,-6 --library w"), moved);
}

#[test]
fn a_place_is_a_pin_or_two_whole_numbers() {
    let extremes = "wire p C -9223372036854775808,9223372036854775807 0,-0 --library w";
    assert_eq!(action(extremes), SchematicAction::Wire { from: at(i64::MIN, i64::MAX), to: at(0, 0) });
    for bad in ["1.5,2", "MN", "MN.d.x", ".d", "MN.", "+5,0", "5,+0", "5,", ",5", "1,2,3", "0x5,0", "1e3,0", "5;0", "\u{661},0"] {
        let reason = refused(&format!("junction p C {bad} --library w"));
        assert!(reason.contains("is not a point: write") || reason.contains("is not an anchor: write"), "{bad}: {reason}");
    }
    for far in ["9223372036854775808,0", "0,-9223372036854775809"] {
        assert!(refused(&format!("junction p C {far} --library w")).contains("outside the coordinate range"), "{far}");
    }
    // A minus that starts no point starts an option.
    for option in ["-5", "-,5", "-1.5,2", "-x"] {
        assert!(refused(&format!("junction p C {option} --library w")).contains("unexpected option"), "{option}");
    }
}

/// The names of the orientations against the transform that geometry applies.
#[test]
fn an_orientation_turns_a_part_as_it_says() {
    let places =
        [("R0", 1, 2), ("R90", -2, 1), ("R180", -1, -2), ("R270", 2, -1), ("MX", 1, -2), ("MXR90", 2, 1), ("MXR180", -1, 2), ("MXR270", -2, -1)];
    assert_eq!(places.len(), ORIENTATIONS.len());
    for (name, x, y) in places {
        for name in [name.to_owned(), name.to_ascii_lowercase()] {
            let SchematicAction::Device { transform, .. } = action(&format!("device p C M1 nch --at 10,20 --orient {name} --library w --pdk k"))
            else {
                panic!("not a device");
            };
            assert_eq!(transform.offset, Point { x: 10, y: 20 });
            assert_eq!(transform.apply(Point { x: 1, y: 2 }), Ok(Point { x: 10 + x, y: 20 + y }), "{name}");
        }
    }
    for bad in ["R45", "MY", "90", "R0R90"] {
        assert!(
            refused(&format!("move p C M1 --orient {bad} --library w")).contains("must be one of R0, R90, R180, R270, MX, MXR90, MXR180, MXR270")
        );
    }
}

#[test]
fn every_action_takes_its_own_arguments() {
    let placed = |x, y| Transform { offset: Point { x, y }, ..Transform::default() };
    let values = |text: &str| text.split(' ').filter_map(|pair| pair.split_once('=')).map(|(name, value)| (name.into(), value.into())).collect();
    let cases = [
        ("create p C --library w", SchematicAction::Create),
        (
            "device p C M1 nch --at 0,0 --set w=1u --set l=130n --connect --library w --pdk k",
            SchematicAction::Device {
                name: "M1".into(),
                device: "nch".into(),
                transform: placed(0, 0),
                parameters: values("w=1u l=130n"),
                connect: true,
            },
        ),
        (
            "place p C X1 INV --at 1,2 --master-library v --library w",
            SchematicAction::Place {
                name: "X1".into(),
                master: "INV".into(),
                master_library: Some("v".into()),
                transform: placed(1, 2),
                connect: false,
            },
        ),
        (
            "move p C X1 --orient mx --library w",
            SchematicAction::Move { name: "X1".into(), at: None, orientation: Some((true, Rotation::R0)), connect: false },
        ),
        ("set p C M1 w=1u l=a=b --library w --pdk k", SchematicAction::Set { name: "M1".into(), parameters: values("w=1u l=a=b") }),
        (
            "remove p C --instance M1 --port A --instance M2 --shape 7 --library w",
            SchematicAction::Remove { instances: vec!["M1".into(), "M2".into()], ports: vec!["A".into()], shapes: vec![ShapeId(7)] },
        ),
        ("symbol p C --library w", SchematicAction::Symbol { replace: false }),
        ("symbol p C --replace --library w", SchematicAction::Symbol { replace: true }),
        ("list p C --library w", SchematicAction::List),
        ("erc p C --library w --pdk k", SchematicAction::Erc),
        ("netlist p C out.cir --library w --pdk k", SchematicAction::Netlist { file: "out.cir".into() }),
    ];
    for (line, expected) in cases {
        assert_eq!(action(line), expected, "{line}");
    }
    let request = SchematicRequest {
        dir: "p".into(),
        cell: "C".into(),
        library: "--w".into(),
        pdk: Some("k".into()),
        json: true,
        action: SchematicAction::List,
    };
    assert_eq!(parsed("list p C --library=--w --pdk k --json"), Ok(SchematicCommand::Run(Box::new(request))));
}

#[test]
fn a_command_that_does_not_say_enough_or_says_too_much_is_refused() {
    let cases = [
        ("draw p C --library w", "unknown schematic action \"draw\", use one of create, device, place"),
        ("list p --library w", "schematic list takes <dir> <cell>"),
        ("list p C x --library w", "schematic list takes <dir> <cell>"),
        ("list p C", "--library is required"),
        ("wire p C MN.d --library w", "schematic wire takes <dir> <cell> <anchor> <anchor>"),
        ("wire p C MN.d MP.d 0,0 --library w", "schematic wire takes"),
        ("device p C M1 nch --library w --pdk k", "--at X,Y is required"),
        ("device p C M1 nch --at 0,0 --library w", "--pdk is required for schematic device"),
        ("set p C M1 w=1u --library w", "--pdk is required for schematic set"),
        ("set p C M1 --library w --pdk k", "schematic set takes"),
        ("erc p C --library w", "--pdk is required for schematic erc"),
        ("netlist p C --library w --pdk k", "schematic netlist takes <dir> <cell> <file>"),
        ("netlist p C f --library w", "--pdk is required for schematic netlist"),
        ("move p C M1 --library w", "needs --at, --orient or both"),
        ("remove p C --library w", "needs --instance, --port or --shape"),
        ("remove p C --port A --port A --library w", "--port \"A\" is given more than once"),
        ("remove p C --shape x --library w", "must be a decimal shape ID"),
        ("device p C M1 nch --at 0,0 --set w --library w --pdk k", "parameter \"w\" must be NAME=VALUE"),
        ("device p C M1 nch --at 0,0 --set =1 --library w --pdk k", "must be NAME=VALUE"),
        ("device p C M1 nch --at 0,0 --set w= --library w --pdk k", "must be NAME=VALUE"),
        ("device p C M1 nch --at 0,0 --at 0,0 --library w --pdk k", "--at is given more than once"),
        ("list p C --library w --library=w", "--library is given more than once"),
        ("list p C --library w --json --json", "--json is given more than once"),
        ("port p C A inout 0,0 --library w", "must be input, output, in_out, supply or ground"),
        ("wire p C MN.d MP.d --connect --library w", "unexpected option \"--connect\" of schematic wire"),
        ("symbol p C --library", "--library requires a value"),
        ("device p C M1 nch --at --library w --pdk k", "--at requires a value"),
    ];
    for (line, expected) in cases {
        let reason = refused(line);
        assert!(reason.contains(expected), "{line}: {reason}");
    }
    for line in ["", "--help", "help", "wire --help", "wire p C -h"] {
        let help = if line.is_empty() { parse(std::iter::empty()) } else { parsed(line) };
        assert_eq!(help, Ok(SchematicCommand::Help), "{line}");
    }
}

/// The help names every action with its arguments.
#[test]
fn the_help_and_the_parser_have_the_same_actions() {
    for form in FORMS {
        let line = HELP.lines().find(|line| line.trim_start().starts_with(&format!("{} ", form.name))).unwrap_or_else(|| panic!("no {}", form.name));
        for option in form.options {
            assert!(line.contains(option), "{line} has no {option}");
        }
        assert_eq!(line.contains("--pdk"), form.needs_pdk, "{line}");
    }
    assert!(HELP.lines().all(|line| line.len() <= 120));
}
