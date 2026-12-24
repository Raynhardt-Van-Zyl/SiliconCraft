use siliconcraft_database::PortDirection::{InOut, Input};
use siliconcraft_netlist::{Dialect, write};

use super::*;
use crate::testing::{Bench, p, refusal};
use crate::{MAX_NAME, nets, symbol, to_netlist};

fn strings(names: &[&str]) -> Vec<String> {
    names.iter().map(|&name| name.to_owned()).collect()
}

/// A device `dut` of the model or subcircuit `lib`.
fn def(kind: DeviceKind, spice_definition: SpiceDefinition, terminals: &[&str], parameters: &[&str]) -> DeviceDef {
    DeviceDef {
        name: "dut".into(),
        kind,
        spice_model: "lib".into(),
        spice_definition,
        terminals: strings(terminals),
        parameters: strings(parameters),
        optional_parameters: Vec::new(),
        finger_count: None,
        layout: None,
    }
}

const MOS: [&str; 4] = ["d", "g", "s", "b"];

/// The line that a netlist has for one instance `I1` of the device, with these parameters set. Terminal
/// `t` is on net `nt`.
fn line(device: &DeviceDef, parameters: &[(&str, &str)]) -> Result<String> {
    let mut bench = Bench::new()?;
    let cell = bench.db.create_cell(bench.library, &device.name)?;
    let drawn = device_symbol(cell, device)?;
    bench.store(&drawn)?;
    check_device_cell(&bench.db, cell, device)?;
    let (top, view) = bench.schematic("top")?;
    let instance = bench.place(view, cell, "I1", 0, 0)?;
    bench.set(view, instance, parameters)?;
    for pin in &drawn.pins {
        bench.label(view, &format!("n{}", pin.name), pin.at.x, pin.at.y)?;
    }
    let netlist = to_netlist(&bench.db, top, &device_table(std::slice::from_ref(device)))?;
    let text = write(&netlist, Dialect::Ngspice)?;
    Ok(text.lines().skip_while(|line| !line.starts_with(".subckt")).nth(1).unwrap().to_owned())
}

#[test]
fn each_kind_becomes_the_line_that_its_definition_needs() -> Result<()> {
    use DeviceKind::{Capacitor, Diode, Inductor, Nmos, Npn, Pmos, Pnp, Resistor};
    use SpiceDefinition::{Model, Subcircuit};
    let cases: [(DeviceKind, &[&str], &str, &str); 10] = [
        (Nmos, &MOS, "MI1", "nd ng ns nb"),
        (Pmos, &MOS, "MI1", "nd ng ns nb"),
        (Npn, &["c", "b", "e"], "QI1", "nc nb ne"),
        (Npn, &["c", "b", "e", "s"], "QI1", "nc nb ne ns"),
        (Pnp, &["c", "b", "e"], "QI1", "nc nb ne"),
        (Pnp, &["c", "b", "e", "s"], "QI1", "nc nb ne ns"),
        (Resistor, &["1", "2"], "RI1", "n1 n2"),
        (Capacitor, &["PLUS", "MINUS"], "CI1", "nPLUS nMINUS"),
        (Diode, &["a", "k"], "DI1", "na nk"),
        (Inductor, &["b", "a"], "LI1", "nb na"),
    ];
    for (kind, terminals, name, nets) in cases {
        // Set in another order than the package lists them.
        let values = [("l", "130n"), ("w", "1u")];
        assert_eq!(line(&def(kind, Model, terminals, &["w", "l"]), &values)?, format!("{name} {nets} lib w=1u l=130n"), "{kind:?}");
        assert_eq!(line(&def(kind, Subcircuit, terminals, &["w", "l"]), &values)?, format!("XI1 {nets} lib w=1u l=130n"), "{kind:?}");
    }
    Ok(())
}

#[test]
fn an_instance_sets_what_the_package_does_not_call_optional() -> Result<()> {
    let mut device = def(DeviceKind::Nmos, SpiceDefinition::Model, &MOS, &["w", "l", "nf", "m"]);
    let refused = |device: &DeviceDef, set: &[(&str, &str)]| refusal(line(device, set), "schematic::to_netlist");
    assert!(refused(&device, &[("w", "1u"), ("nf", "2")]).contains("parameter \"l\" is not set, and device \"dut\" needs it"));
    assert!(refused(&device, &[("w", "1u"), ("l", "1u")]).contains("parameter \"nf\" is not set"));
    assert_eq!(line(&device, &[("w", "1u"), ("l", "1u"), ("nf", "2")])?, "MI1 nd ng ns nb lib w=1u l=1u nf=2");
    device.optional_parameters = strings(&["nf"]);
    assert_eq!(line(&device, &[("w", "1u"), ("l", "1u")])?, "MI1 nd ng ns nb lib w=1u l=1u");
    assert_eq!(line(&device, &[("w", "1u"), ("l", "1u"), ("m", "4")])?, "MI1 nd ng ns nb lib w=1u l=1u m=4");
    assert!(refused(&device, &[("w", "1u")]).contains("parameter \"l\" is not set"));
    Ok(())
}

#[test]
fn missing_parameters_are_listed_in_package_order() -> Result<()> {
    let mut bench = Bench::new()?;
    let cell = bench.device("dut", &[("a", (0, 0), InOut)])?;
    let (_, view) = bench.schematic("top")?;
    let instance = bench.place(view, cell, "I1", 0, 0)?;
    let table = Device::from_pdk(&def(DeviceKind::Nmos, SpiceDefinition::Model, &MOS, &["w", "l", "nf", "m"]));
    let by_position = Device {
        line: DeviceLine::Element { element: Element::R, model: None, value: Some("r".into()) },
        parameters: vec![DeviceParameter { name: "tc".into(), required: false }],
        ..table.clone()
    };
    let missing = |bench: &Bench, table: &Device| -> Result<Vec<String>> {
        Ok(table.missing_parameters(bench.db.view(view)?.instances.get(&instance).unwrap()).into_iter().map(str::to_owned).collect())
    };
    assert_eq!(missing(&bench, &table)?, ["w", "l", "nf"]);
    assert_eq!(missing(&bench, &by_position)?, ["r"]);
    bench.set(view, instance, &[("nf", "1"), ("W", "1u"), ("w", "1u"), ("r", "1k")])?;
    assert_eq!(missing(&bench, &table)?, ["l"]);
    assert_eq!(missing(&bench, &by_position)?, Vec::<String>::new());
    by_position.check_parameter("r", "1k")?;
    by_position.check_parameter("tc", "0.1")?;
    Ok(())
}

/// The check that an edit makes gives the answer that the netlist would give later.
#[test]
fn a_parameter_is_checked_as_the_netlist_does() -> Result<()> {
    const WHAT: &str = "schematic::Device::check_parameter";
    let device = def(DeviceKind::Nmos, SpiceDefinition::Model, &MOS, &["w", "l", "m"]);
    let table = Device::from_pdk(&device);
    for value in ["1u", "130n", "1", "2.5e-7", "10MEG", "3k"] {
        table.check_parameter("w", value)?;
        assert!(line(&device, &[("w", value), ("l", "1u")])?.ends_with(&format!("w={value} l=1u")));
    }
    for value in ["1M", "10F", "5P", "{2*w}", "'w'", "", "wide", "1 u"] {
        let reason = refusal(table.check_parameter("w", value), WHAT);
        assert!(reason.starts_with("parameter \"w\": "), "{reason}");
        // The database takes any value, so the netlist has to refuse it by itself.
        let later = refusal(line(&device, &[("w", value), ("l", "1u")]), "schematic::to_netlist");
        assert!(later.ends_with(&reason), "{later} and {reason}");
    }
    for name in ["W", "nf", ""] {
        let reason = refusal(table.check_parameter(name, "1u"), WHAT);
        assert_eq!(reason, format!("device \"dut\" has no parameter {name:?}, only [\"w\", \"l\", \"m\"]"));
    }
    let none = Device::from_pdk(&def(DeviceKind::Diode, SpiceDefinition::Model, &["a", "k"], &[]));
    assert_eq!(refusal(none.check_parameter("w", "1u"), WHAT), "device \"dut\" has no parameter \"w\", none");
    Ok(())
}

#[test]
fn the_pins_of_each_kind_are_where_its_polarity_puts_them() -> Result<()> {
    use DeviceKind::{Capacitor, Diode, Inductor, Nmos, Npn, Pmos, Pnp, Resistor};
    let (top, left, bottom, right) = (p(0, 200), p(-200, 0), p(0, -200), p(200, 0));
    let cases: [(DeviceKind, &[&str], &[Point]); 12] = [
        (Nmos, &MOS, &[top, left, bottom, right]),
        (Pmos, &MOS, &[bottom, left, top, right]),
        (Npn, &["c", "b", "e"], &[top, left, bottom]),
        (Npn, &["c", "b", "e", "s"], &[top, left, bottom, right]),
        (Pnp, &["c", "b", "e"], &[bottom, left, top]),
        (Pnp, &["c", "b", "e", "s"], &[bottom, left, top, right]),
        (Resistor, &["1", "2"], &[top, bottom]),
        (Capacitor, &["p", "n"], &[top, bottom]),
        (Diode, &["a", "k"], &[top, bottom]),
        (Inductor, &["1", "2"], &[top, bottom]),
        // Names say nothing about the place, only the position does.
        (Nmos, &["drain", "1", "x", "2"], &[top, left, bottom, right]),
        (Pmos, &["t1", "t2", "t3", "t4"], &[bottom, left, top, right]),
    ];
    for (kind, terminals, places) in cases {
        let device = def(kind, SpiceDefinition::Model, terminals, &[]);
        let mut bench = Bench::new()?;
        let cell = bench.db.create_cell(bench.library, "dut")?;
        let drawn = device_symbol(cell, &device)?;
        assert_eq!(drawn.pins.iter().map(|pin| pin.at).collect::<Vec<_>>(), places, "{kind:?}");
        assert_eq!(drawn.pins.iter().map(|pin| pin.name.as_str()).collect::<Vec<_>>(), terminals);
        assert!(drawn.pins.iter().all(|pin| pin.at.x % PIN_PITCH == 0 && pin.at.y % PIN_PITCH == 0));
        let inputs: Vec<usize> = (0..terminals.len()).filter(|&index| drawn.pins[index].direction == Input).collect();
        assert_eq!(inputs, if terminals.len() > 2 { vec![1] } else { vec![] }, "{kind:?}");
        assert!(drawn.pins.iter().all(|pin| matches!(pin.direction, Input | InOut)));
        // The body, a lead to each pin and the kind.
        assert_eq!(drawn.graphics.len(), terminals.len() + 2);
        let text = format!("{kind:?}").to_lowercase();
        assert_eq!(drawn.graphics.last(), Some(&Geometry::Label { at: p(0, 0), text }));
        bench.store(&drawn)?;
        assert_eq!(symbol(&bench.db, cell)?, drawn);
        check_device_cell(&bench.db, cell, &device)?;
    }
    Ok(())
}

#[test]
fn a_device_that_no_symbol_can_show_is_refused() {
    const WHAT: &str = "schematic::device_symbol";
    let longest = "t".repeat(MAX_NAME);
    let device = |name: &str| def(DeviceKind::Diode, SpiceDefinition::Model, &["a", name], &[]);
    assert!(device_symbol(CellId(1), &device(&longest)).is_ok());
    let reason = refusal(device_symbol(CellId(1), &device(&format!("{longest}t"))), WHAT);
    assert!(reason.starts_with("device \"dut\": terminal "), "{reason}");
    // A package cannot declare these, but the fields are public.
    for (kind, terminals) in
        [(DeviceKind::Nmos, &MOS[..3]), (DeviceKind::Npn, &MOS[..2]), (DeviceKind::Resistor, &MOS[..3]), (DeviceKind::Diode, &[])]
    {
        let reason = refusal(device_symbol(CellId(1), &def(kind, SpiceDefinition::Model, terminals, &[])), WHAT);
        assert!(reason.contains(&format!("not {}", terminals.len())), "{reason}");
    }
}

#[test]
fn a_device_cell_has_the_terminals_and_no_schematic() -> Result<()> {
    const WHAT: &str = "schematic::check_device_cell";
    let device = def(DeviceKind::Diode, SpiceDefinition::Model, &["a", "k"], &[]);
    let mut bench = Bench::new()?;
    // Any place and any order will do: the package gives the order of the netlist.
    let good = bench.device("dut", &[("k", (70, 0), InOut), ("a", (0, 3), InOut)])?;
    check_device_cell(&bench.db, good, &device)?;
    for (index, (pins, expected)) in [
        (&["a"][..], "pins too many [], missing [\"k\"]"),
        (&["a", "k", "s"], "pins too many [\"s\"], missing []"),
        (&["a", "K"], "pins too many [\"K\"], missing [\"k\"]"),
    ]
    .into_iter()
    .enumerate()
    {
        let mut bench = Bench::new()?;
        let pins: Vec<_> = pins.iter().zip(0..).map(|(&name, x)| (name, (x, 0), InOut)).collect();
        let cell = bench.device("dut", &pins)?;
        let reason = refusal(check_device_cell(&bench.db, cell, &device), WHAT);
        assert!(reason.contains(expected), "{index}: {reason}");
    }
    bench.db.add_view(good, ViewKind::Schematic)?;
    assert!(refusal(check_device_cell(&bench.db, good, &device), WHAT).contains("has a schematic"));
    let bare = bench.db.create_cell(bench.library, "bare")?;
    assert!(refusal(check_device_cell(&bench.db, bare, &device), WHAT).contains("does not have the name of device \"dut\""));
    let mut bench = Bench::new()?;
    let bare = bench.db.create_cell(bench.library, "dut")?;
    assert!(refusal(check_device_cell(&bench.db, bare, &device), WHAT).contains("has no symbol"));
    Ok(())
}

#[test]
fn a_cell_does_not_take_the_name_of_something_in_the_model_library() -> Result<()> {
    const WHAT: &str = "schematic::check_cell_name";
    let model = def(DeviceKind::Nmos, SpiceDefinition::Model, &MOS, &[]);
    let library = DeviceDef { name: "rf".into(), spice_model: "rf_core".into(), spice_definition: SpiceDefinition::Subcircuit, ..model.clone() };
    let devices = [model, library];
    // A `.model` and a `.subckt` with one name are apart in SPICE.
    for name in ["INV", "lib", "d", "2k", "_x", &"n".repeat(MAX_NAME)] {
        check_cell_name(name, &devices)?;
    }
    for (name, reason) in [
        ("dut", "the PDK device \"dut\""),
        ("DUT", "the PDK device \"dut\""),
        ("Rf", "the PDK device \"rf\""),
        ("rf_core", "the subcircuit \"rf_core\" of the model library, which device \"rf\" uses"),
        ("RF_Core", "the subcircuit \"rf_core\""),
        ("my-amp", "not a name"),
        ("", "not a name"),
        ("a b", "not a name"),
        (&"n".repeat(MAX_NAME + 1), "not a name"),
    ] {
        let refused = refusal(check_cell_name(name, &devices), WHAT);
        assert!(refused.contains(reason), "{refused}");
    }
    check_cell_name("dut", &[])?;
    Ok(())
}

/// A placed instance is refused exactly if the netlist would refuse the two for their names.
#[test]
fn a_placed_instance_keeps_names_apart_as_the_netlist_does() -> Result<()> {
    const WHAT: &str = "schematic::check_placed";
    let mut bench = Bench::new()?;
    let model = def(DeviceKind::Resistor, SpiceDefinition::Model, &["1", "2"], &[]);
    let devices = [
        DeviceDef { name: "res".into(), ..model.clone() },
        DeviceDef { name: "mos".into(), ..def(DeviceKind::Nmos, SpiceDefinition::Model, &MOS, &[]) },
        DeviceDef { name: "sub".into(), spice_model: "sub_core".into(), spice_definition: SpiceDefinition::Subcircuit, ..model },
    ];
    let mut masters = Vec::new();
    for device in &devices {
        let cell = bench.db.create_cell(bench.library, &device.name)?;
        bench.store(&device_symbol(cell, device)?)?;
        masters.push(cell);
    }
    // Two cells whose names differ in case, a third in another library, and one that has the second inside.
    let other = bench.db.create_library("other")?;
    let home = bench.library;
    for (library, name, inside) in [(home, "INV", 0), (home, "inv", 0), (other, "INV", 0), (home, "buf", 4)] {
        bench.library = library;
        let (cell, view) = bench.schematic(name)?;
        bench.place(view, masters[inside], "R1", 0, 0)?;
        bench.symbol(cell, &[])?;
        masters.push(cell);
    }
    bench.library = home;

    let table = device_table(&devices);
    let mut found = [0, 0];
    for (first, &below) in masters.iter().enumerate() {
        for (second, &above) in masters.iter().enumerate() {
            for (one, two) in [("1", "R1"), ("1", "m1"), ("X1", "1"), ("M1", "XM1"), ("1", "2"), ("a", "A"), ("r1", "R1")] {
                let mut before = bench.clone();
                let (top, view) = before.schematic("top")?;
                before.place(view, below, one, 0, 0)?;
                let mut after = before.clone();
                let new = after.place(view, above, two, 5000, 0)?;
                let context = format!("{one} of {first}, {two} of {second}");
                let result = check_placed(&before.db, &after.db, view, new, Some(&devices));
                let netlist = to_netlist(&after.db, top, &table);
                // Without the package only cells with a schematic are known to be `X` lines.
                let is_known = first > 2 && second > 2;
                assert_eq!(is_known && result.is_err(), check_placed(&before.db, &after.db, view, new, None).is_err(), "{context}");
                found[usize::from(result.is_ok())] += 1;
                if result.is_err() {
                    let (reason, expected) = (refusal(result, WHAT), refusal(netlist, "schematic::to_netlist"));
                    assert!(reason.contains("one name in SPICE") && expected.contains("one name in SPICE"), "{context}: {reason}, {expected}");
                } else {
                    netlist?;
                }
            }
        }
    }
    assert!(found[0] > 100 && found[1] > 100, "{found:?}");

    // A cell that is not a device can only become a subcircuit.
    masters.push(bench.device("later", &[])?);
    // A clash that is there already is not the fault of the next instance, which is compared by its own name.
    let (_, view) = bench.schematic("top")?;
    for (index, name) in ["1", "R1"].into_iter().enumerate() {
        bench.place(view, masters[0], name, index as i64 * 1000, 0)?;
    }
    for index in [3, 4] {
        bench.place(view, masters[index], &format!("X{index}"), index as i64 * 1000, 0)?;
    }
    for (master, name, clash) in [
        (0, "2", None),
        (6, "X6", None),
        (0, "r1", Some("instances \"1\" and \"r1\"")),
        (5, "X5", Some("library \"other\"")),
        (7, "x3", Some("\"X3\" and \"x3\"")),
    ] {
        let mut after = bench.clone();
        let new = after.place(view, masters[master], name, 9000, 0)?;
        let result = check_placed(&bench.db, &after.db, view, new, Some(&devices));
        match clash {
            None => result?,
            Some(clash) => assert!(refusal(result, WHAT).contains(clash), "{name}"),
        }
    }
    Ok(())
}

/// A cell cannot be renamed, so one that the netlist would refuse for its name is not placed. The rule holds for a
/// device too, because a package can give it a longer name.
#[test]
fn a_cell_with_a_name_that_no_netlist_takes_is_not_placed() -> Result<()> {
    const WHAT: &str = "schematic::check_placed";
    let mut bench = Bench::new()?;
    let device = |length| DeviceDef { name: "r".repeat(length), ..def(DeviceKind::Resistor, SpiceDefinition::Model, &["1", "2"], &[]) };
    let devices = [device(MAX_NAME), device(MAX_NAME + 1)];
    let mut masters = Vec::new();
    for device in &devices {
        let cell = bench.db.create_cell(bench.library, &device.name)?;
        bench.store(&device_symbol(cell, device)?)?;
        masters.push(cell);
    }
    // One that only has such a cell inside is as useless.
    let (odd, view) = bench.schematic("my-amp")?;
    bench.place(view, masters[0], "R1", 0, 0)?;
    bench.symbol(odd, &[])?;
    let (outer, view) = bench.schematic("outer")?;
    bench.place(view, odd, "X1", 0, 0)?;
    bench.symbol(outer, &[])?;
    let (top, view) = bench.schematic("top")?;
    for (master, expected) in [(masters[0], None), (masters[1], Some("rrr")), (odd, Some("\"my-amp\"")), (outer, Some("\"my-amp\""))] {
        let mut after = bench.clone();
        let new = after.place(view, master, "I1", 0, 0)?;
        let netlist = to_netlist(&after.db, top, &device_table(&devices));
        for known in [Some(&devices[..]), None] {
            let result = check_placed(&bench.db, &after.db, view, new, known);
            assert_eq!(result.is_err(), netlist.is_err());
            if let Some(expected) = expected {
                let reason = refusal(result, WHAT);
                assert!(reason.contains(expected) && reason.contains("is not a name of 1 to 128"), "{reason}");
            }
        }
    }
    Ok(())
}

/// The symbol of a PMOS has the source on top, so a supply rail above it reaches the source.
#[test]
fn a_pmos_above_an_nmos_makes_an_inverter() -> Result<()> {
    let mut bench = Bench::new()?;
    let mut place = |kind, name: &str, y| -> Result<_> {
        let device = DeviceDef { name: name.into(), ..def(kind, SpiceDefinition::Model, &MOS, &[]) };
        let cell = bench.db.create_cell(bench.library, name)?;
        bench.store(&device_symbol(cell, &device)?)?;
        Ok((cell, y))
    };
    let placed = [place(DeviceKind::Nmos, "n", 0)?, place(DeviceKind::Pmos, "p", 400)?];
    let (_, view) = bench.schematic("top")?;
    for (cell, y) in placed {
        bench.place(view, cell, &format!("M{y}"), 0, y)?;
    }
    let found = nets(&bench.db, view)?;
    let shared: Vec<&str> = found.nets.iter().filter(|net| net.pins.len() == 2).flat_map(|net| &net.pins).map(|pin| pin.pin.pin.as_str()).collect();
    assert_eq!(shared, ["d", "d"], "the drains meet between the two");
    Ok(())
}
