use std::path::PathBuf;

use proptest::prelude::*;
use proptest::sample::select;
use siliconcraft_database::{ArraySpec, Geometry, PortDirection, SCHEMA_VERSION, ShapeId, ViewId};
use siliconcraft_netlist::{flatten, parse};
use siliconcraft_storage::ProjectManifest;

use super::*;
use crate::testing::{Bench, Ground, InOut, Input, Output, Supply, at, mos, p, refusal, words};
use crate::{erc, nets};

const SPICE: [Dialect; 2] = [Dialect::Spice3, Dialect::Ngspice];

fn table() -> Vec<Device> {
    vec![mos("nch"), mos("pch")]
}

/// The text is the same in both SPICE dialects and reads back as the netlist.
fn text_of(netlist: &Netlist) -> Result<String> {
    let [spice3, ngspice] = SPICE.map(|dialect| write(netlist, dialect));
    let text = spice3?;
    assert_eq!(ngspice?, text);
    for dialect in SPICE {
        assert_eq!(&parse(&text, dialect)?, netlist);
    }
    Ok(text)
}

fn refused(bench: &Bench, top: CellId, devices: &[Device], expected: &[&str]) {
    let reason = refusal(to_netlist(&bench.db, top, devices), WHAT);
    assert!(expected.iter().all(|part| reason.contains(part)), "expected {expected:?}, got {reason}");
}

const INVERTER: &str = "\
.subckt inv A Y VDD VSS
MN Y A VSS VSS nch w=1u l=130n
MP Y A VDD VDD pch w=2u l=130n
.ends inv
";

#[test]
fn an_inverter_drawn_from_nothing_becomes_a_netlist() -> Result<()> {
    let mut bench = Bench::new()?;
    let inverter = bench.inverter()?;
    let before = bench.db.clone();
    let netlist = to_netlist(&bench.db, inverter.cell, &table())?;
    assert_eq!(bench.db, before);

    let transistor = |name: &str, nets: &str, model: &str, width: &str| DeviceInstance {
        name: name.into(),
        element: 'M',
        terminals: words(nets),
        value: None,
        model: Some(model.into()),
        parameters: vec![("w".into(), width.into()), ("l".into(), "130n".into())],
        stimulus: None,
    };
    let inv = Subcircuit {
        name: "inv".into(),
        ports: words("A Y VDD VSS"),
        devices: vec![transistor("MN", "Y A VSS VSS", "nch", "1u"), transistor("MP", "Y A VDD VDD", "pch", "2u")],
        ..Subcircuit::default()
    };
    assert_eq!(netlist, Netlist { title: "inv".into(), subcircuits: vec![inv], ..Netlist::default() });
    assert_eq!(text_of(&netlist)?, format!("inv\n{INVERTER}.end\n"));

    let cdl = Netlist { title: String::new(), ..netlist };
    assert_eq!(parse(&write(&cdl, Dialect::Cdl)?, Dialect::Cdl)?, cdl);
    Ok(())
}

#[test]
fn a_hierarchy_defines_each_cell_once_and_before_its_use() -> Result<()> {
    let mut bench = Bench::new()?;
    let inverter = bench.inverter()?;
    let (cell, _, [first, _]) = bench.buffer(inverter.cell)?;
    let netlist = to_netlist(&bench.db, cell, &table())?;
    let middle = format!("_n{}_Y", first.0);
    let buffer = format!(".subckt buf IN OUT VDD VSS\nX1 IN {middle} VDD VSS inv\nX2 {middle} OUT VDD VSS inv\n.ends buf\n");
    assert_eq!(text_of(&netlist)?, format!("buf\n{INVERTER}{buffer}.end\n"));

    let flat = flatten(&netlist, "buf")?;
    assert_eq!(flat.ports, words("IN OUT VDD VSS"));
    let devices: Vec<(&str, String)> = flat.devices.iter().map(|device| (device.name.as_str(), device.terminals.join(" "))).collect();
    let expected = [
        ("M.X1.MN", format!("{middle} IN VSS VSS")),
        ("M.X1.MP", format!("{middle} IN VDD VDD")),
        ("M.X2.MN", format!("OUT {middle} VSS VSS")),
        ("M.X2.MP", format!("OUT {middle} VDD VDD")),
    ];
    assert_eq!(devices, expected);
    Ok(())
}

/// A subcircuit has a list of elements and a list of `X` lines, so lines of different kinds do not keep the
/// order the instances were placed in.
#[test]
fn elements_come_before_x_lines_each_in_the_order_placed() -> Result<()> {
    let mut bench = Bench::new()?;
    let inverter = bench.inverter()?;
    let nch = bench.db.find_cell(bench.library, "nch")?;
    let (top, view) = bench.schematic("top")?;
    for (index, (name, cell)) in [("X2", inverter.cell), ("M2", nch), ("X1", inverter.cell), ("M1", nch)].into_iter().enumerate() {
        let instance = bench.place(view, cell, name, 5000 * index as i64, 0)?;
        if cell == nch {
            bench.set(view, instance, &[("w", "1u"), ("l", "130n")])?;
        }
    }
    let text = text_of(&to_netlist(&bench.db, top, &table())?)?;
    let lines: Vec<&str> = text.lines().skip_while(|line| *line != ".subckt top").skip(1).filter_map(|line| line.split(' ').next()).collect();
    assert_eq!(lines, ["M2", "M1", "X2", "X1", ".ends", ".end"]);
    Ok(())
}

/// A project folder that is removed when the test ends.
struct Scratch(PathBuf);

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// Every file under a folder with its contents.
fn files(dir: &std::path::Path) -> std::collections::BTreeMap<PathBuf, Vec<u8>> {
    let mut found = std::collections::BTreeMap::new();
    let mut folders = vec![dir.to_owned()];
    while let Some(folder) = folders.pop() {
        for entry in std::fs::read_dir(folder).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                folders.push(path);
            } else {
                found.insert(path.clone(), std::fs::read(path).unwrap());
            }
        }
    }
    found
}

#[test]
fn a_schematic_survives_saving_and_loading() -> Result<()> {
    let mut bench = Bench::new()?;
    let inverter = bench.inverter()?;
    let (cell, view, _) = bench.buffer(inverter.cell)?;
    let scratch = Scratch(std::env::temp_dir().join(format!("siliconcraft-schematic-test-{}", std::process::id())));
    let _ = std::fs::remove_dir_all(&scratch.0);
    let manifest = ProjectManifest { name: "buffer".into(), schema_version: SCHEMA_VERSION, created_with: "test".into() };
    siliconcraft_storage::create(&scratch.0, &manifest)?;
    siliconcraft_storage::save(&scratch.0, &bench.db)?;
    let saved = files(&scratch.0);
    let (_, loaded) = siliconcraft_storage::load(&scratch.0)?;
    assert_eq!(loaded, bench.db);
    siliconcraft_storage::save(&scratch.0, &loaded)?;
    assert_eq!(files(&scratch.0), saved);
    assert_eq!(to_netlist(&loaded, cell, &table())?, to_netlist(&bench.db, cell, &table())?);
    assert_eq!(nets(&loaded, view)?, nets(&bench.db, view)?);
    assert_eq!(erc(&loaded, view)?, erc(&bench.db, view)?);
    Ok(())
}

#[test]
fn symbols_draw_a_schematic_wherever_its_circuits_are() -> Result<()> {
    let mut bench = Bench::new()?;
    let inverter = bench.inverter()?;
    let (_, view) = bench.schematic("top")?;
    bench.place(view, inverter.cell, "X1", 1000, 0)?;
    // The pins are 200 outside the body of 400 by 400, and the leads end half their width beyond them.
    let bounds = siliconcraft_geometry::Rect { min: p(795, -205), max: p(1605, 605) };
    assert_eq!(bench.db.bounding_box(view)?, bounds);
    bench.wire(inverter.view, (-90_000, 0), (90_000, 0))?;
    assert_eq!(bench.db.bounding_box(view)?, bounds);
    Ok(())
}

/// The ports of a symbol can be in another order than those of the schematic, and connections go by name.
#[test]
fn connections_follow_port_names_and_not_their_order() -> Result<()> {
    let mut bench = Bench::new()?;
    let resistor = bench.device("res", &[("p", (0, 0), InOut), ("n", (10, 0), InOut)])?;
    let (cell, view) = bench.schematic("cell")?;
    for name in ["a", "b", "c"] {
        bench.port(view, name, InOut)?;
    }
    let instance = bench.place(view, resistor, "R1", 0, 0)?;
    bench.set(view, instance, &[("r", "1k")])?;
    bench.label(view, "a", 0, 0)?;
    bench.label(view, "c", 10, 0)?;
    bench.symbol(cell, &[("c", (0, 0), InOut), ("a", (0, 10), InOut), ("b", (0, 20), InOut)])?;
    let (top, view) = bench.schematic("top")?;
    bench.place(view, cell, "X1", 0, 0)?;
    for (name, y) in [("nc", 0), ("na", 10), ("nb", 20)] {
        bench.label(view, name, 0, y)?;
    }
    // Port b has no pin inside, and it stays in the port list.
    let expected = "top\n.subckt cell a b c\nR1 a c 1k\n.ends cell\n.subckt top\nX1 na nb nc cell\n.ends top\n.end\n";
    assert_eq!(text_of(&to_netlist(&bench.db, top, &[passive(Element::R, "res", None)])?)?, expected);
    Ok(())
}

/// A two-terminal element with the value `r`, or else a model.
fn passive(element: Element, cell: &str, model: Option<&str>) -> Device {
    let value = model.is_none().then(|| "r".to_owned());
    Device {
        cell: cell.into(),
        line: DeviceLine::Element { element, model: model.map(str::to_owned), value },
        terminals: words("p n"),
        parameters: Vec::new(),
    }
}

/// The netlist of a cell `top` with one instance of a device, whose pins are on nets named after them.
fn single(device: &Device, name: &str, parameters: &[(&str, &str)]) -> Result<Netlist> {
    let mut bench = Bench::new()?;
    let pins: Vec<_> = device.terminals.iter().zip(0..).map(|(pin, y)| (pin.as_str(), (0, 10 * y), InOut)).collect();
    let cell = bench.device(&device.cell, &pins)?;
    let (top, view) = bench.schematic("top")?;
    let instance = bench.place(view, cell, name, 0, 0)?;
    bench.set(view, instance, parameters)?;
    for (pin, (x, y), _) in pins {
        bench.label(view, &format!("n{pin}"), x, y)?;
    }
    to_netlist(&bench.db, top, std::slice::from_ref(device))
}

/// The line for the one instance of [`single`].
fn line(device: &Device, name: &str, parameters: &[(&str, &str)]) -> Result<String> {
    let text = text_of(&single(device, name, parameters)?)?;
    let lines: Vec<&str> = text.lines().collect();
    assert_eq!((lines.len(), &lines[..2], &lines[3..]), (5, &["top", ".subckt top"][..], &[".ends top", ".end"][..]));
    Ok(lines[2].to_owned())
}

#[test]
fn each_kind_of_device_has_its_line() -> Result<()> {
    let sizes = [("w", "1u"), ("l", "130n")];
    assert_eq!(line(&mos("nch"), "M1", &sizes)?, "M1 nd ng ns nb nch w=1u l=130n");
    assert_eq!(line(&mos("nch"), "m1", &sizes)?, "m1 nd ng ns nb nch w=1u l=130n");
    assert_eq!(line(&mos("nch"), "n1", &[("m", "4"), ("l", "130n"), ("w", "1u")])?, "Mn1 nd ng ns nb nch w=1u l=130n m=4");
    let library = Device { line: DeviceLine::Subcircuit { name: "sg13_lv_nmos".into() }, ..mos("nch") };
    assert_eq!(line(&library, "M1", &sizes)?, "XM1 nd ng ns nb sg13_lv_nmos w=1u l=130n");
    assert_eq!(line(&library, "x1", &sizes)?, "x1 nd ng ns nb sg13_lv_nmos w=1u l=130n");

    assert_eq!(line(&passive(Element::R, "res", None), "R1", &[("r", "10k")])?, "R1 np nn 10k");
    assert_eq!(line(&passive(Element::C, "cap", None), "1", &[("r", "1.5p")])?, "C1 np nn 1.5p");
    assert_eq!(line(&passive(Element::L, "ind", None), "L1", &[("r", "2n")])?, "L1 np nn 2n");
    let mut poly = passive(Element::R, "res", Some("rpoly"));
    poly.parameters = vec![DeviceParameter { name: "l".into(), required: true }];
    assert_eq!(line(&poly, "R1", &[("l", "5u")])?, "R1 np nn rpoly l=5u");
    let both = DeviceLine::Element { element: Element::R, model: Some("rpoly".into()), value: Some("r".into()) };
    assert_eq!(line(&Device { line: both, ..poly }, "R1", &[("l", "5u"), ("r", "3")])?, "R1 np nn 3 rpoly l=5u");

    assert_eq!(line(&passive(Element::D, "dio", Some("dnwell")), "D1", &[])?, "D1 np nn dnwell");
    let bipolar = |terminals: &str| Device { terminals: words(terminals), ..passive(Element::Q, "npn", Some("npn13")) };
    assert_eq!(line(&bipolar("c b e"), "Q1", &[])?, "Q1 nc nb ne npn13");
    assert_eq!(line(&bipolar("c b e s"), "Q1", &[])?, "Q1 nc nb ne ns npn13");
    Ok(())
}

#[test]
fn a_device_table_that_makes_no_sense_is_refused() {
    let element = |element, model: Option<&str>, value: Option<&str>| DeviceLine::Element {
        element,
        model: model.map(str::to_owned),
        value: value.map(str::to_owned),
    };
    let device = |line, terminals: &str, parameters: &[&str]| Device {
        cell: "dev".into(),
        line,
        terminals: words(terminals),
        parameters: parameters.iter().map(|name| DeviceParameter { name: (*name).into(), required: false }).collect(),
    };
    let cases = [
        (device(element(Element::M, None, None), "d g s b", &[]), "M elements need a model"),
        (device(element(Element::M, Some("nch"), Some("w")), "d g s b", &[]), "M elements take no value"),
        (device(element(Element::M, Some("nch"), None), "d g s", &[]), "M elements have [4] terminals"),
        (device(element(Element::Q, Some("npn"), None), "c b", &[]), "Q elements have [3, 4] terminals"),
        (device(element(Element::Q, Some("npn"), Some("area")), "c b e", &[]), "Q elements take no value"),
        (device(element(Element::D, None, None), "a c", &[]), "D elements need a model"),
        (device(element(Element::D, Some("dio"), Some("area")), "a c", &[]), "D elements take no value"),
        (device(element(Element::R, None, None), "a b", &[]), "R elements need a model or a value"),
        (device(element(Element::R, Some("m"), None), "a b c", &[]), "R elements have [2] terminals"),
        (device(element(Element::R, None, Some("r")), "a b", &["R"]), "by position and by name"),
        (device(element(Element::R, Some("m"), None), "a b", &["w", "W"]), "parameter \"W\" twice"),
        (device(element(Element::R, Some("m w=3u"), None), "a b", &[]), "would not read back"),
        (device(element(Element::R, Some("1k"), None), "a b", &[]), "\"R1\" in subcircuit \"top\""),
        (device(DeviceLine::Subcircuit { name: "a b".into() }, "a b", &[]), "\"XR1\" in subcircuit \"top\""),
    ];
    for (device, expected) in cases {
        let reason = refusal(single(&device, "R1", &[]), WHAT);
        assert!(reason.contains(expected), "{expected:?} gave {reason}");
    }
    let repeated = device(DeviceLine::Subcircuit { name: "x".into() }, "a a", &[]);
    assert!(refusal(check_device(&repeated), WHAT).contains("terminal \"a\" twice"));
}

#[test]
fn parameters_must_be_declared_and_set() {
    let sized = |parameters: &[(&str, &str)]| refusal(single(&mos("nch"), "M1", parameters), WHAT);
    assert_eq!(sized(&[("w", "1u")]), "cell \"top\": instance \"M1\": parameter \"l\" is not set, and device \"nch\" needs it");
    assert_eq!(
        sized(&[("w", "1u"), ("l", "1u"), ("nf", "2")]),
        "cell \"top\": instance \"M1\": device \"nch\" has no parameter \"nf\", only [\"w\", \"l\", \"m\"]"
    );
    assert!(sized(&[("W", "1u"), ("l", "1u")]).contains("parameter \"w\" is not set"));
    let open = refusal(single(&passive(Element::R, "res", None), "R1", &[]), WHAT);
    assert!(open.contains("parameter \"r\" is not set"), "{open}");
}

#[test]
fn values_have_one_meaning_or_are_refused() -> Result<()> {
    let resistor = passive(Element::R, "res", None);
    for value in
        ["1MEG", "1Meg", "1meg", "1m", "10f", "0.13u", "1.3e-7", "130n", "-5", "+.5", "3mil", "1MIL", "2T", "2G", "10K", "1e3k", "4.7uF", "1E6"]
    {
        assert_eq!(line(&resistor, "R1", &[("r", value)])?, format!("R1 np nn {value}"));
    }
    for (value, expected) in [
        ("1M", "milli and SI as mega"),
        ("1Mohm", "milli and SI as mega"),
        ("1MHz", "milli and SI as mega"),
        ("5P", "pico and SI as peta"),
        ("10F", "femto and SI as farad"),
        ("10A", "atto or as ampere"),
        ("1e-12F", "ambiguous"),
        ("2 um", "not a SPICE number"),
        ("wn", "not a SPICE number"),
        ("{2*w}", "\"{2*w}\" is an expression, and an instance parameter must be a number"),
        ("'2*w'", "\"'2*w'\" is an expression"),
        ("", "not a SPICE number"),
        ("1u\nR2 a b 1", "not a SPICE number"),
    ] {
        let reason = refusal(single(&resistor, "R1", &[("r", value)]), WHAT);
        assert!(reason.starts_with("cell \"top\": instance \"R1\": parameter \"r\": ") && reason.contains(expected), "{value:?} gave {reason}");
        assert_eq!(reason.contains("expression"), value.contains("2*w"), "{value:?} gave {reason}");
    }
    Ok(())
}

/// Reading back what is written gives the same values, so nothing is written that `siliconcraft_netlist` refuses.
#[test]
fn mil_is_refused_on_a_device_that_is_a_subcircuit() -> Result<()> {
    let library = Device { line: DeviceLine::Subcircuit { name: "nmos".into() }, ..mos("nch") };
    for (value, decimal) in [("3mil", "0.0000762"), ("-1MIL", "-0.0000254"), ("1e3mils", "0.0254")] {
        assert_eq!(line(&mos("nch"), "M1", &[("w", value), ("l", "1u")])?, format!("M1 nd ng ns nb nch w={value} l=1u"));
        let reason = refusal(single(&library, "M1", &[("w", value), ("l", "1u")]), WHAT);
        let expected = format!(
            "cell \"top\": instance \"M1\": parameter \"w\": ngspice 42 reads MIL as milli on an instance of a subcircuit, and other \
             simulators as 25.4e-6; write {value:?} as {decimal}"
        );
        assert_eq!(reason, expected);
        assert!(library.check_parameter("w", value).is_err_and(|refusal| refusal.to_string().contains("reads MIL as milli")));
        assert!(library.check_parameter("w", decimal).is_ok() && mos("nch").check_parameter("w", value).is_ok());
    }
    let written = single(&library, "M1", &[("w", "0mil"), ("l", "1m"), ("m", "4")])?;
    assert!(siliconcraft_netlist::resolve_parameters(&written).is_ok());
    Ok(())
}

#[test]
fn every_placed_cell_is_a_circuit_or_a_device_and_not_both() -> Result<()> {
    let mut bench = Bench::new()?;
    let inverter = bench.inverter()?;
    let (cell, _, _) = bench.buffer(inverter.cell)?;
    let nch = bench.db.find_cell(bench.library, "nch")?;
    refused(&bench, cell, &[mos("nch")], &["cell \"pch\" has no schematic and is not in the device table"]);
    refused(&bench, cell, &[mos("nch"), mos("pch"), mos("nch")], &["the device table has \"nch\" twice"]);
    refused(&bench, cell, &[mos("nch"), mos("pch"), mos("inv")], &["cell \"inv\" has a schematic and is in the device table"]);
    refused(&bench, nch, &table(), &["cell \"nch\" has no schematic, so it cannot be the top"]);
    // Entries for cells that are not placed do no harm.
    assert!(to_netlist(&bench.db, cell, &[mos("nch"), mos("pch"), mos("other")]).is_ok());
    Ok(())
}

#[test]
fn names_that_spice_cannot_tell_apart_are_refused_with_both_objects() -> Result<()> {
    let mut bench = Bench::new()?;
    let inverter = bench.inverter()?;
    let clean = bench.clone();
    bench.wire(inverter.view, (0, 2000), (10, 2000))?;
    let end = bench.label(inverter.view, "vdd", 0, 2000)?;
    let reason = refusal(to_netlist(&bench.db, inverter.cell, &table()), WHAT);
    assert!(reason.starts_with("cell \"inv\": nets \"VDD\" from ShapeId("), "{reason}");
    assert!(reason.contains(&format!("and \"vdd\" from {end:?} at (0, 2000) are one net")), "{reason}");

    // M1 becomes XM1 on an X line.
    let mut bench = Bench::new()?;
    let cell = bench.device("nch", &crate::testing::MOS)?;
    let library = Device { line: DeviceLine::Subcircuit { name: "nmos".into() }, parameters: Vec::new(), ..mos("nch") };
    let (top, view) = bench.schematic("top")?;
    bench.place(view, cell, "M1", 0, 0)?;
    bench.place(view, cell, "xm1", 1000, 0)?;
    let named = std::slice::from_ref(&library);
    refused(&bench, top, named, &["cell \"top\"", "instances \"M1\" and \"xm1\" would be elements \"XM1\" and \"xm1\""]);

    // Two cells, from two libraries or one.
    for (other, same_library) in [("INV", true), ("inv", false)] {
        let mut bench = clean.clone();
        if !same_library {
            bench.library = bench.db.create_library("other")?;
        }
        let (cell, view) = bench.schematic(other)?;
        let nch = bench.db.find_cell(clean.library, "nch")?;
        bench.place(view, nch, "M1", 0, 0)?;
        bench.symbol(cell, &[])?;
        let (top, view) = bench.schematic("top")?;
        bench.place(view, inverter.cell, "X1", 0, 0)?;
        bench.place(view, cell, "X2", 0, 0)?;
        refused(&bench, top, &table(), &["cells ", &format!("{cell:?}"), &format!("{:?}", inverter.cell), "one name in SPICE"]);
    }

    // The library's subcircuit would hide the cell, or the cell the library's.
    let mut bench = clean;
    let resistor = bench.device("res", &[("p", (0, 0), InOut), ("n", (10, 0), InOut)])?;
    bench.place(inverter.view, resistor, "R1", 5000, 0)?;
    let line = DeviceLine::Subcircuit { name: "INV".into() };
    let devices = [mos("nch"), mos("pch"), Device { line, ..passive(Element::R, "res", None) }];
    refused(&bench, inverter.cell, &devices, &["device \"res\" uses subcircuit \"INV\"", "cell \"inv\""]);
    Ok(())
}

#[test]
fn ground_and_global_nets_are_refused() -> Result<()> {
    for name in ["0", "gnd", "GND"] {
        let mut bench = Bench::new()?;
        let inverter = bench.inverter()?;
        let label = bench.label(inverter.view, name, 200, 0)?;
        refused(&bench, inverter.cell, &table(), &["cell \"inv\"", "names", &format!("{label:?} at (200, 0)")]);

        let mut bench = Bench::new()?;
        let cell = bench.device("nch", &crate::testing::MOS)?;
        let (top, view) = bench.schematic("top")?;
        bench.place(view, cell, "M1", 0, 0)?;
        let label = bench.label(view, name, 0, 200)?;
        refused(&bench, top, &table(), &["cell \"top\"", &format!("net {name:?} from {label:?} at (0, 200)"), "such as VSS"]);
    }
    let mut bench = Bench::new()?;
    let inverter = bench.inverter()?;
    bench.change(|parts| {
        let view = parts.views.iter_mut().find(|found| found.id == inverter.view).unwrap();
        view.nets.values_mut().filter(|net| net.name == "VDD").for_each(|net| net.global = true);
    })?;
    refused(&bench, inverter.cell, &table(), &["cell \"inv\"", "net \"VDD\" is global"]);
    Ok(())
}

#[test]
fn a_drawing_with_an_uncertain_meaning_is_refused() -> Result<()> {
    let mut bench = Bench::new()?;
    let inverter = bench.inverter()?;
    let view = inverter.view;
    let clean = bench.clone();
    let mut refused_after = |change: &dyn Fn(&mut Bench) -> Result<ShapeId>, expected: &str| -> Result<()> {
        bench = clean.clone();
        let shape = change(&mut bench)?;
        refused(&bench, inverter.cell, &table(), &["cell \"inv\"", &format!("{shape:?} at "), expected]);
        Ok(())
    };
    refused_after(&|bench| bench.label(view, "OUT", 400, 300), "one net has 2 names: \"OUT\" from ")?;
    refused_after(&|bench| bench.label(view, "Y", 400, 301), "(400, 301): the label is not on a wire")?;
    refused_after(&|bench| bench.dot(view, 200, 300), "(200, 300): the junction dot joins nothing")?;
    refused_after(
        &|bench| {
            bench.wire(view, (300, 200), (300, 400))?;
            bench.label(view, "Y", 300, 300)
        },
        "(300, 300): the label is where two unconnected wires cross",
    )
}

#[test]
fn what_would_be_left_out_or_guessed_is_refused() -> Result<()> {
    let mut bench = Bench::new()?;
    let inverter = bench.inverter()?;
    let clean = bench.clone();

    let array = ArraySpec { columns: 2, rows: 1, column_pitch: p(1000, 0), row_pitch: p(0, 0) };
    let nch = bench.db.find_cell(bench.library, "nch")?;
    bench.db.place_array_instance(inverter.view, nch, "MA", at(5000, 0), array)?;
    refused(&bench, inverter.cell, &table(), &["cell \"inv\"", "instance \"MA\" is an array"]);

    // Parameters for a cell with a schematic have nowhere to go.
    let mut bench = clean.clone();
    let (cell, view, [first, _]) = bench.buffer(inverter.cell)?;
    bench.set(view, first, &[("w", "3u")])?;
    refused(&bench, cell, &table(), &["cell \"buf\"", "instance \"X1\" sets parameter \"w\"", "cell \"inv\" declares none"]);

    // A symbol with other pins than the schematic or the device behind it.
    let mut bench = clean.clone();
    let (cell, _, _) = bench.buffer(inverter.cell)?;
    bench.port(inverter.view, "EN", Input)?;
    refused(&bench, cell, &table(), &["the symbol of cell \"inv\"", "ports of its schematic", "too many []", "missing [\"EN\"]"]);
    let renamed = Device { terminals: words("d g s sub"), ..mos("nch") };
    refused(&clean, inverter.cell, &[renamed, mos("pch")], &["cell \"nch\"", "terminals of the device", "too many [\"b\"]", "missing [\"sub\"]"]);

    // Empty schematics, at the top and below it.
    let mut bench = clean.clone();
    let (empty, view) = bench.schematic("empty")?;
    bench.port(view, "a", Input)?;
    refused(&bench, empty, &table(), &["schematic of cell \"empty\" has no instances"]);
    bench.symbol(empty, &[("a", (0, 0), Input)])?;
    let (top, view) = bench.schematic("top")?;
    bench.place(view, empty, "X1", 0, 0)?;
    refused(&bench, top, &table(), &["schematic of cell \"empty\" has no instances"]);

    // No symbol to connect to.
    let mut bench = clean;
    let bare = bench.db.create_cell(bench.library, "bare")?;
    bench.place(inverter.view, bare, "M9", 0, 0)?;
    refused(&bench, inverter.cell, &[mos("nch"), mos("pch"), mos("bare")], &["cell \"inv\"", "instance \"M9\"", "cell \"bare\" has no symbol"]);
    Ok(())
}

#[test]
fn cell_names_follow_the_name_rule() -> Result<()> {
    let mut bench = Bench::new()?;
    let nch = bench.device("nch", &crate::testing::MOS)?;
    let (top, view) = bench.schematic("my amp")?;
    bench.place(view, nch, "M1", 0, 0)?;
    refused(&bench, top, &table(), &[&format!("{top:?}: \"my amp\" is not a name")]);
    Ok(())
}

#[test]
fn an_unconnected_pin_stays_visible() -> Result<()> {
    let mut bench = Bench::new()?;
    let inverter = bench.inverter()?;
    // Take away the wire that ends at the bulk of MN.
    let bulk = bench
        .db
        .view(inverter.view)?
        .shapes
        .values()
        .find(|shape| matches!(&shape.geometry, Geometry::Path(path) if path.points == [p(200, -200), p(200, 0)]));
    let bulk = bulk.unwrap().id;
    bench.db.remove_shape(inverter.view, bulk)?;
    let open = format!("_n{}_b", inverter.nmos.0);
    let text = text_of(&to_netlist(&bench.db, inverter.cell, &table())?)?;
    assert!(text.contains(&format!("MN Y A VSS {open} nch w=1u l=130n\n")), "{text}");
    let report = erc(&bench.db, inverter.view)?;
    assert!(report.violations.iter().any(|found| found.rule == crate::ErcRule::UnconnectedPin));
    assert_ne!(inverter.nmos, inverter.pmos);
    Ok(())
}

#[test]
fn a_deep_hierarchy_does_not_use_the_stack() -> Result<()> {
    const DEPTH: usize = 2_000;
    let mut bench = Bench::new()?;
    let nch = bench.device("nch", &crate::testing::MOS)?;
    let mut below = nch;
    for level in 0..DEPTH {
        let (cell, view) = bench.schematic(&format!("c{level}"))?;
        bench.db.add_view(cell, ViewKind::Symbol)?;
        let instance = bench.place(view, below, "I1", 0, 0)?;
        if level == 0 {
            bench.set(view, instance, &[("w", "1u"), ("l", "1u")])?;
        }
        below = cell;
    }
    let netlist = to_netlist(&bench.db, below, &table())?;
    let names: Vec<&str> = netlist.subcircuits.iter().map(|circuit| circuit.name.as_str()).collect();
    assert_eq!((names.len(), names[0], names[DEPTH - 1]), (DEPTH, "c0", "c1999"));
    Ok(())
}

#[test]
fn all_connections_are_counted_before_any_pin_is_placed() -> Result<()> {
    let mut bench = Bench::new()?;
    let inverter = bench.inverter()?;
    let (cell, view, [_, second]) = bench.buffer(inverter.cell)?;
    // Two transistors with four pins each and two inverters with four pins each.
    let within = |bench: &Bench, limit| to_netlist_within(&bench.db, cell, &table(), limit);
    assert!(within(&bench, 16).is_ok());
    assert!(within(&bench, 17).is_ok());
    assert!(refusal(within(&bench, 15), WHAT).contains("16 instance pins, more than the limit of 15"));
    bench.db.move_instance(view, second, at(i64::MAX, 0))?;
    let outside = "cell \"buf\": pin \"Y\" of instance \"X2\" would be outside the coordinate range";
    assert_eq!(refusal(within(&bench, 16), WHAT), outside);
    assert!(refusal(within(&bench, 15), WHAT).contains("more than the limit"));
    Ok(())
}

/// Each view here is within the limit for one view.
#[test]
fn a_hierarchy_with_too_many_connections_is_refused() -> Result<()> {
    const PINS: usize = 512;
    let mut bench = Bench::new()?;
    let names: Vec<String> = (0..PINS).map(|index| format!("p{index}")).collect();
    let pins: Vec<_> = names.iter().zip(0..).map(|(name, y)| (name.as_str(), (0, y), InOut)).collect();
    let wide = bench.device("wide", &pins)?;
    let (top, view) = bench.schematic("top")?;
    for number in 0..=MAX_CONNECTIONS / MAX_PINS_PER_VIEW {
        let (cell, inner) = bench.schematic(&format!("c{number}"))?;
        bench.symbol(cell, &[])?;
        let count = if number == 0 { 1 } else { MAX_PINS_PER_VIEW / PINS };
        for index in 0..count {
            bench.place(inner, wide, &format!("X{index}"), index as i64, 0)?;
        }
        bench.place(view, cell, &format!("X{number}"), 0, 0)?;
    }
    let device = Device { cell: "wide".into(), line: DeviceLine::Subcircuit { name: "library".into() }, terminals: names, parameters: Vec::new() };
    refused(&bench, top, &[device], &["the hierarchy has 1049088 instance pins, more than the limit of 1048576"]);
    Ok(())
}

/// A cell of a random hierarchy: the name of each instance, which later cell it places (0 is the resistor)
/// and the labels on its two pins.
type RandomCell = Vec<(&'static str, usize, [Option<&'static str>; 2])>;

/// The flag says whether there are names that SPICE could mix up.
fn hierarchies() -> impl Strategy<Value = (bool, Vec<RandomCell>)> {
    any::<bool>().prop_flat_map(|tricky| {
        let (mut labels, mut names) = (vec!["p", "q", "a", "b"], vec!["R1", "R2", "X1", "X2", "I3", "I4", "_5"]);
        if tricky {
            labels.extend(["A", "gnd"]);
            names.extend(["x1", "RX1"]);
        }
        let label = prop::option::weighted(0.8, select(labels));
        let instance = (select(names), 0_usize..4, [label.clone(), label]);
        (Just(tricky), prop::collection::vec(prop::collection::vec(instance, 1..4), 3))
    })
}

proptest! {
    /// A netlist has one element for each instance and the right net at each pin. Only names that SPICE
    /// could mix up prevent it.
    #[test]
    fn a_netlist_holds_every_instance_and_pin((tricky, cells) in hierarchies()) {
        let mut bench = Bench::new()?;
        let resistor = bench.device("res", &[("p", (0, 0), InOut), ("n", (10, 0), InOut)])?;
        let mut made: Vec<(CellId, ViewId)> = Vec::new();
        let mut expected: Vec<Vec<(String, String, Vec<String>)>> = Vec::new();
        for (level, instances) in cells.iter().enumerate() {
            let (cell, view) = bench.schematic(&format!("c{level}"))?;
            bench.port(view, "p", PortDirection::InOut)?;
            bench.port(view, "q", PortDirection::InOut)?;
            // The symbol has its pins the other way round.
            bench.symbol(cell, &[("q", (10, 0), InOut), ("p", (0, 0), InOut)])?;
            let mut lines = Vec::new();
            let mut used = BTreeSet::new();
            for (index, (name, master, labels)) in instances.iter().enumerate() {
                if !used.insert(name) {
                    continue;
                }
                let below = made.get(master.wrapping_sub(1)).map(|&(cell, _)| cell);
                let y = 10 * index as i64;
                let id = bench.place(view, below.unwrap_or(resistor), name, 0, y)?;
                if below.is_none() {
                    bench.set(view, id, &[("r", "1k")])?;
                }
                let pins = if below.is_some() { ["p", "q"] } else { ["p", "n"] };
                let mut connections = Vec::new();
                for ((pin, label), x) in pins.iter().zip(labels).zip([0, 10]) {
                    if let Some(label) = label {
                        bench.label(view, label, x, y)?;
                    }
                    connections.push(label.map_or_else(|| format!("_n{}_{pin}", id.0), str::to_owned));
                }
                let (letter, model) = if below.is_some() { ("X", format!("c{}", master - 1)) } else { ("R", "1k".into()) };
                let element = if name.to_uppercase().starts_with(letter) { (*name).to_owned() } else { format!("{letter}{name}") };
                lines.push((element, model, connections));
            }
            lines.sort();
            expected.push(lines);
            made.push((cell, view));
        }

        let (top, _) = made[2];
        match to_netlist(&bench.db, top, &[passive(Element::R, "res", None)]) {
            Ok(netlist) => {
                text_of(&netlist)?;
                for circuit in &netlist.subcircuits {
                    prop_assert_eq!(&circuit.ports, &words("p q"));
                    let level: usize = circuit.name[1..].parse().unwrap();
                    let devices = circuit.devices.iter().map(|device| (device.name.clone(), device.value.clone().unwrap(), device.terminals.clone()));
                    let instances = circuit.instances.iter().map(|x| (x.name.clone(), x.subcircuit.clone(), x.connections.clone()));
                    let mut lines: Vec<_> = devices.chain(instances).collect();
                    lines.sort();
                    prop_assert_eq!(&lines, &expected[level]);
                }
                let reachable = bench.db.hierarchy(made[2].1)?;
                prop_assert_eq!(netlist.subcircuits.len(), reachable.iter().filter(|(cell, _)| *cell != resistor).count());
            }
            Err(Refusal::Invalid { what, reason } | Refusal::Unsupported { what, reason }) => {
                prop_assert_eq!(what, WHAT);
                let known = ["one net in SPICE", "is the ground of every cell", "one name in SPICE"];
                prop_assert!(tricky && known.iter().any(|known| reason.contains(known)), "{}", reason);
            }
            Err(refusal) => prop_assert!(false, "{refusal}"),
        }
    }
}

/// Supplies are ordinary ports here: nothing connects `VDD` of one cell with `VDD` of another.
#[test]
fn supplies_connect_through_ports_only() -> Result<()> {
    let mut bench = Bench::new()?;
    let inverter = bench.inverter()?;
    let (top, view) = bench.schematic("top")?;
    for (name, direction) in [("VDD", Supply), ("VSS", Ground), ("OUT", Output)] {
        bench.port(view, name, direction)?;
    }
    let instance = bench.place(view, inverter.cell, "X1", 0, 0)?;
    let netlist = to_netlist(&bench.db, top, &table())?;
    let open: Vec<String> = ["A", "Y", "VDD", "VSS"].iter().map(|pin| format!("_n{}_{pin}", instance.0)).collect();
    assert_eq!(netlist.subcircuits[1].instances[0].connections, open);
    Ok(())
}
