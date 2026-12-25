//! `pex` and `simulate --parasitics` on schematics and layouts of one project, with the package of docs/pdk-package-format.md.

use std::collections::{BTreeMap, BTreeSet};

use super::lvs::{Labels, Shapes, has_lines, inverter};
use super::schematic::{
    PDK, WORK, WORK_PDK, act, add_layout, draw_the_inverter, load, project, project_with_package, run, schematic_of_the_drawn_inverter,
};
use super::simulate::{Lab, TESTBENCH};
use super::*;

const ACTIVE: u32 = 1;
const GATE: u32 = 2;
const NPLUS: u32 = 3;
const PPLUS: u32 = 4;
const NWELL: u32 = 5;
const CONTACT: u32 = 10;
const METAL1: u32 = 11;
const VIA1: u32 = 12;
const METAL2: u32 = 13;

const MEANING: &str = "Capacitance of each wire as if it were alone above the substrate. It shows which nets have the most wire and roughly what \
                       the wires cost, and it is neither an upper nor a lower bound.";
const NOT_COUNTED: &str = "Not counted: coupling between wires, shielding by wires beside, over and under a wire, contacts and vias, the \
                           resistance of wires, junctions and wells. A wire above a well counts as one above the substrate, so the current of \
                           each supply is not right. The values are the same at every process corner and temperature.";
const SOURCE: &str = "Made-up round values for a made-up process";
const JUNCTIONS: &str = "do not give all of ad, as, pd and ps. Unless the model works them out, a simulation lacks the capacitance of their \
                         junctions.";
const NOT_COMPARED: &str = "Not compared: ad and as. So the choice between nets that are not told apart can change the result.";
const OF_LAYOUT: &str = "so the names are those of the layout, and nothing can be simulated with these values";

fn pex(sandbox: &Sandbox, more: &str, code: i32) -> String {
    let report = run(sandbox, format!("pex chip INV {WORK_PDK} {more}").trim_end(), code);
    // The number of a net depends on the order of the shapes, so its name helps nobody.
    let numbered = report.split("_net").skip(1).any(|rest| rest.starts_with(|c: char| c.is_ascii_digit()));
    assert!(!numbered && !report.contains("\"_substrate"), "{report}");
    if code != 1 {
        for part in [MEANING, NOT_COUNTED, SOURCE] {
            assert!(report.contains(part), "{report}\nlacks: {part}");
        }
    }
    report
}

fn pex_json(sandbox: &Sandbox, more: &str, code: i32) -> Value {
    serde_json::from_str(&pex(sandbox, format!("{more} --json").trim_start(), code)).unwrap()
}

/// The inverter with its schematic and this layout.
fn drawn(layout: (Shapes, Labels)) -> Sandbox {
    let sandbox = schematic_of_the_drawn_inverter();
    add_layout(&sandbox, "INV", layout, &[]);
    sandbox
}

/// The values are calculated by hand beside the tests of the engine, which have the same inverter.
#[test]
fn a_matching_layout_gives_values_a_file_and_the_whole_story() {
    let sandbox = drawn(inverter());
    let revision = load(&sandbox).revision().unwrap().0;
    let text = pex(&sandbox, "--into inv.spef", 0);
    let expected = format!(
        "\
Wire capacitance of cell \"INV\" in library \"work\" at revision {revision}
Matched: 2 device(s) and 4 net(s) correspond. The names are those of the schematic
{MEANING}
Values of the package from: {SOURCE}
Nets with wire, the largest first, rounded to 0.001 fF
  \"VDD\": 0.115 fF
    metal1: 0.115 fF, 74400 nm2, 2800 nm of edge, 6 % of it under or over another layer
  \"VSS\": 0.113 fF, which adds nothing, because the substrate is on this net
    metal1: 0.113 fF, 107600 nm2, 2720 nm of edge, 5 % of it under or over another layer
  \"OUT\": 0.079 fF
    metal1: 0.079 fF, 54000 nm2, 1920 nm of edge, 60 % of it under or over another layer
  \"IN\": 0.059 fF
    gate: 0.059 fF, 42000 nm2, 1100 nm of edge, less than 1 % of it under or over another layer
Added to the circuit: 3 capacitor(s) with 0.253 fF together, each to \"VSS\", on which the substrate is
Ignored parameters: none
Parallel transistors merged by: nothing
2 of 2 transistors {JUNCTIONS}
{NOT_COUNTED}
Wrote the capacitors to inv.spef
Technology example 1.0.0 (SHA-256 "
    );
    assert!(text.starts_with(&expected), "{text}\nis not\n{expected}");
    let spef = fs::read_to_string(sandbox.0.join("inv.spef")).unwrap();
    for part in [MEANING, NOT_COUNTED, SOURCE, JUNCTIONS, &format!("\"REVISION {revision}\""), "\n*D_NET *2 0.0592\n", "\n*GROUND_NETS *1\n"] {
        assert!(spef.contains(part), "{spef}\nlacks: {part}");
    }

    let report = pex_json(&sandbox, "", 0);
    let nets: Vec<_> = report["nets"].as_array().unwrap().iter().map(|net| (&net["names"], &net["femtofarads"], &net["is_substrate"])).collect();
    let names = ["VDD", "VSS", "OUT", "IN"].map(|name| json!([name]));
    let values = ["0.114976", "0.113104", "0.07896", "0.0592"].map(|value| json!(value));
    let expected: Vec<_> = names.iter().zip(&values).zip([&json!(false), &json!(true), &json!(false), &json!(false)]).collect();
    assert_eq!(nets, expected.into_iter().map(|((names, value), substrate)| (names, value, substrate)).collect::<Vec<_>>());
    let gate = json!([{
        "layer": 2, "layer_name": "gate", "femtofarads": "0.0592", "area_nm2": 42000, "edge_nm": 1100, "overlapped_nm2": 200,
    }]);
    assert_eq!((&report["nets"][3]["layers"], &report["nets"][3]["place"]["at_nm"]), (&gate, &json!([100, -20])));
    assert_eq!(report["capacitors"], json!({ "count": 3, "total_femtofarads": "0.253136", "other_end": "VSS" }));
    assert_eq!((&report["complete"], &report["comparison"], &report["names_from"]), (&json!(true), &json!("matched"), &json!("schematic")));
    assert_eq!((&report["missing"], &report["file"], &report["not_written"]), (&Value::Null, &Value::Null, &Value::Null));
    assert_eq!((&report["meaning"], &report["not_counted"], &report["values_from"]), (&json!(MEANING), &json!(NOT_COUNTED), &json!(SOURCE)));
    assert_eq!((&report["transistors"], &report["left_out"]), (&json!({ "count": 2, "without_all_of_ad_as_pd_ps": 2 }), &json!({})));
}

#[test]
fn the_order_of_the_shapes_changes_no_byte_of_a_report() {
    let layout = || {
        let (mut shapes, labels) = inverter();
        // Two pieces of one size on no net of the schematic, one of them without a value.
        shapes.extend([(METAL1, [2000, 0, 2100, 100]), (METAL1, [3000, 0, 3100, 100]), (NWELL, [2000, 2000, 3000, 3000])]);
        (shapes, labels)
    };
    let reports = |sandbox: &Sandbox| [pex(sandbox, "", 0), pex(sandbox, "--json", 0)];
    let first = reports(&drawn(layout()));
    let loose = "Wires on no net of the schematic, which are in no file and no simulation";
    let place = "metal1 at (2000, 0) nm: 0.016 fF";
    has_lines(&first[0], &[loose, &format!("  {place}"), &format!("  {}", place.replace("2000", "3000"))]);
    for turn in [1, 7, 16] {
        let (mut shapes, mut labels) = layout();
        shapes.reverse();
        shapes.rotate_left(turn);
        labels.reverse();
        assert_eq!(reports(&drawn((shapes, labels))), first);
    }
}

#[test]
fn a_layer_without_a_value_is_listed_and_stops_what_needs_it() {
    let sandbox = project_with_package(|package| {
        let file = package.join("parasitics.toml");
        let text = fs::read_to_string(&file).unwrap();
        let (kept, last) = text.split_at(text.rfind("[[wire_capacitances]]").unwrap());
        assert!(last.contains(&format!("layer = {METAL2}\n")));
        fs::write(&file, kept).unwrap();
    });
    draw_the_inverter(&sandbox, "--set w=240n --set l=100n");
    let (mut shapes, labels) = inverter();
    shapes.push((METAL2, [2000, 0, 2100, 100]));
    add_layout(&sandbox, "INV", (shapes, labels), &[]);
    let lab = Lab(sandbox);
    lab.write("tb.cir", TESTBENCH);
    lab.install("copy result.raw");
    let sandbox = &lab.0;
    // A piece that nothing connects to is no wire of the circuit.
    let layers = "Layers with wire for which the package declares no value";
    let text = pex(sandbox, "--into floating.spef", 0);
    has_lines(
        &text,
        &[
            "Wires on no net of the schematic, which are in no file and no simulation",
            "  metal2 at (2000, 0) nm: no sum, because a layer has no value",
            "    metal2: no value declared, 10000 nm2, 400 nm of edge, nothing under or over it",
            layers,
            "  metal2: 10000 nm2 and 400 nm of edge on 1 net(s)",
            "Wrote the capacitors to floating.spef",
        ],
    );
    assert!(sandbox.0.join("floating.spef").exists());
    lab.simulate("--parasitics", 0);

    let mut database = load(sandbox);
    let view = database.cells().find_map(|cell| database.find_view(cell.id, ViewKind::Layout).unwrap()).unwrap();
    super::lvs::draw(&mut database, view, &[(METAL2, [240, 700, 300, 760]), (VIA1, [260, 720, 280, 740])]);
    siliconcraft_storage::save(&sandbox.0.join("chip"), &database).unwrap();
    let text = pex(sandbox, "--into inv.spef", 2);
    let first = "The package declares no value for metal2, so nets are without a sum, and nothing can be simulated with these values";
    assert_eq!(text.lines().next(), Some(first));
    has_lines(
        &text,
        &[
            "Matched: 2 device(s) and 4 net(s) correspond. The names are those of the schematic",
            "  \"OUT\": no sum, because a layer has no value",
            "    metal1: 0.079 fF, 54000 nm2, 1920 nm of edge, 60 % of it under or over another layer",
            "    metal2: no value declared, 3600 nm2, 240 nm of edge, 100 % of it under or over another layer",
            "  \"VDD\": 0.115 fF",
            layers,
            "  metal2: 13600 nm2 and 640 nm of edge on 2 net(s)",
        ],
    );
    assert!(!text.contains("Added to the circuit") && text.contains("\nNot written to inv.spef: nets of the schematic have wire on \"metal2\""));
    let report = pex_json(sandbox, "--into inv.spef", 2);
    let missing = json!([{ "layer": METAL2, "layer_name": "metal2", "nets": 2, "area_nm2": 13600, "edge_nm": 640 }]);
    assert_eq!((&report["layers_without_value"], &report["missing"], &report["complete"]), (&missing, &json!("values"), &json!(false)));
    let out = &report["nets"][0];
    assert_eq!((&out["names"], &out["femtofarads"]), (&json!(["OUT"]), &Value::Null));
    assert_eq!((&out["layers"][0]["femtofarads"], &out["layers"][1]["femtofarads"]), (&json!("0.07896"), &Value::Null));
    assert_eq!((&report["capacitors"], &report["file"]), (&Value::Null, &Value::Null));
    assert!(report["not_written"].as_str().unwrap().contains("the package declares no capacitance"));
    assert!(!sandbox.0.join("inv.spef").exists());
    let refusal = lab.simulate("--parasitics --run-folder run", 1);
    assert!(refusal.contains("the wires of the layout cannot be added: nets of the schematic have wire on \"metal2\""), "{refusal}");
    assert!(!lab.path("run").exists());
    lab.simulate("", 0);
}

#[test]
fn without_a_match_the_values_have_the_names_of_the_layout() {
    let without = |layer: u32| (inverter().0.into_iter().filter(|(of, _)| *of != layer).collect::<Shapes>(), inverter().1);
    let swapped = inverter()
        .1
        .into_iter()
        .map(|(layer, at, name)| (layer, at, [name, "IN", "OUT"][usize::from(name == "OUT") + 2 * usize::from(name == "IN")]));
    let half = |(shapes, labels): (Shapes, Labels)| {
        (shapes.into_iter().filter(|(_, [_, y, ..])| *y < 450).collect::<Shapes>(), labels.into_iter().filter(|(_, [_, y], _)| *y < 500).collect())
    };
    let (mismatched, incomplete) = ("The layout does not match its schematic", "part(s) of the layout were not understood");
    for (layout, status, why) in [
        ((inverter().0, swapped.collect()), "mismatched", ". Mismatched: "),
        (half(inverter()), "mismatched", ". Mismatched: "),
        (without(NPLUS), "incomplete", incomplete),
    ] {
        let sandbox = drawn(layout);
        let text = pex(&sandbox, "--into inv.spef", 2);
        let first = text.lines().next().unwrap();
        assert!(first.starts_with(&format!("{mismatched}, {OF_LAYOUT}")) && first.contains(why), "{first}");
        assert!(first.ends_with("write the schematic to a file with schematic netlist, and give it to lvs with --netlist and --top INV"), "{first}");
        assert!(!text.contains("The names are those of the schematic") && !text.contains("Added to the circuit"), "{text}");
        assert!(text.contains("\nNot written to inv.spef: the layout does not match its schematic, or was not understood"), "{text}");
        // The layout alone says where the substrate is.
        has_lines(&text, &["  \"VSS\": 0.113 fF, which adds nothing, because the substrate is on this net"]);
        let report = pex_json(&sandbox, "", 2);
        let found = (&report["comparison"], &report["missing"], &report["names_from"], &report["capacitors"]);
        assert_eq!(found, (&json!(status), &json!("match"), &json!("layout"), &Value::Null));
        let substrate: Vec<_> = report["nets"].as_array().unwrap().iter().filter(|net| net["is_substrate"] == json!(true)).collect();
        assert_eq!(substrate.iter().map(|net| &net["names"]).collect::<Vec<_>>(), [&json!(["VSS"])]);
        assert!(!sandbox.0.join("inv.spef").exists());
    }

    // Without a schematic, and with a wire that has no name.
    let sandbox = project();
    draw_the_inverter(&sandbox, "--set w=240n --set l=100n");
    let mut database = load(&sandbox);
    let library = database.libraries().find(|library| library.name == "work").unwrap().id;
    let cell = database.create_cell(library, "WIRES").unwrap();
    let view = database.add_view(cell, ViewKind::Layout).unwrap();
    super::lvs::draw(&mut database, view, &[(METAL1, [195, 400, 295, 500]), (METAL1, [500, 0, 1500, 100])]);
    for (x, name) in [(600, "b"), (700, "a")] {
        database.insert_shape(view, LayerId(METAL1), Geometry::Label { at: Point { x, y: 50 }, text: name.into() }).unwrap();
    }
    siliconcraft_storage::save(&sandbox.0.join("chip"), &database).unwrap();
    let text = run(&sandbox, &format!("pex chip WIRES {WORK_PDK} --into wires.spef"), 2);
    assert_eq!(text.lines().next(), Some(&*format!("The cell has no schematic, {OF_LAYOUT}")));
    has_lines(&text, &["  \"a\", \"b\": 0.092 fF", "  metal1 at (195, 400) nm: 0.016 fF"]);
    assert!(text.contains("\nNot written to wires.spef: the cell has no schematic") && !text.contains("transistors"), "{text}");
    let report: Value = serde_json::from_str(&run(&sandbox, &format!("pex chip WIRES {WORK_PDK} --json"), 2)).unwrap();
    assert_eq!((&report["comparison"], &report["missing"]), (&json!("no_schematic"), &json!("schematic")));
    assert_eq!((&report["nets"][0]["names"], &report["nets"][1]["names"]), (&json!(["a", "b"]), &json!([])));
    assert!(!report.to_string().contains("\"is_substrate\":true"));
}

/// A gate that ends where its active ends, a tap whose net is not in the schematic, and a shape on a layer that nothing reads.
#[test]
fn a_net_without_a_capacitor_and_a_layer_that_was_not_read_are_said() {
    let sandbox = project_with_package(|package| {
        let file = package.join("layers.toml");
        let layer = "\n[[layers]]\nid = 20\nname = \"thick\"\ngds_layer = 20\ngds_datatype = 0\npurpose = \"drawing\"\nconducting = false\n";
        let conducts = |text: &str, name: &str| {
            let (before, after) = text.split_once(&format!("name = \"{name}\"")).unwrap();
            format!("{before}name = \"{name}\"{}", after.replacen("conducting = false", "conducting = true", 1))
        };
        fs::write(&file, conducts(&fs::read_to_string(&file).unwrap(), "contact") + layer).unwrap();
    });
    act(&sandbox, "create", "INV", WORK_PDK, 0);
    act(&sandbox, "device", "INV", &format!("M1 nmos_core --at 0,0 --set w=240n --set l=100n {WORK_PDK}"), 0);
    act(&sandbox, "wire", "INV", &format!("M1.s M1.b {WORK}"), 0);
    for port in ["IN input M1.g", "OUT output M1.d", "VSS ground M1.s"] {
        act(&sandbox, "port", "INV", &format!("{port} {WORK}"), 0);
    }
    let shapes = vec![
        (ACTIVE, [0, 0, 300, 240]),
        (NPLUS, [-30, -30, 330, 270]),
        (GATE, [100, 0, 200, 240]),
        (METAL1, [10, 10, 60, 60]),
        (CONTACT, [20, 20, 40, 40]),
        (METAL1, [240, 100, 1240, 200]),
        (CONTACT, [250, 110, 270, 130]),
        (METAL1, [10, 10, 700, 60]),
        (CONTACT, [640, 20, 660, 40]),
        (ACTIVE, [600, 0, 700, 100]),
        (PPLUS, [570, -30, 730, 130]),
        (20, [2000, 0, 3000, 100]),
    ];
    let labels = vec![(GATE, [150, 120], "IN"), (METAL1, [1000, 150], "OUT"), (METAL1, [30, 30], "VSS")];
    add_layout(&sandbox, "INV", (shapes, labels), &[]);
    let lab = Lab(sandbox);
    lab.write("tb.cir", "a testbench\nVIN in 0 0\nX1 in out 0 INV\n.dc VIN 0 1.8 0.1m\n.save v(in) v(out)\n.end\n");
    lab.install("copy result.raw");
    let unread = "Layers with shapes that took no part: thick";
    let text = pex(&lab.0, "--into inv.spef", 0);
    has_lines(&text, &["  \"IN\": 0 fF", "    gate: 0 fF, 0 nm2, 0 nm of edge, nothing under or over it", "  \"OUT\": 0.092 fF", unread]);
    assert!(lab.read("inv.spef").contains(&format!("\"{unread}.\"")), "{}", lab.read("inv.spef"));
    let text = lab.simulate("--parasitics", 0);
    let ideal = "  Nets without a capacitor, because the substrate is on them or they have only diffusion and gate over active: \"IN\", \"VSS\"";
    has_lines(&text, &[ideal, &format!("  {unread}")]);
    let report = lab.json("--parasitics", 0);
    assert_eq!((&report["parasitics"]["ideal_nets"], &report["parasitics"]["unread_layers"]), (&json!(["IN", "VSS"]), &json!(["thick"])));

    // Contacts conduct in this package, so a loose one is a net.
    let mut database = load(&lab.0);
    let layout = database.cells().find_map(|cell| database.find_view(cell.id, ViewKind::Layout).unwrap()).unwrap();
    super::lvs::draw(&mut database, layout, &[(CONTACT, [5000, 0, 5020, 20])]);
    siliconcraft_storage::save(&lab.path("chip"), &database).unwrap();
    has_lines(&pex(&lab.0, "", 2), &["Nets without wire, only diffusion or contacts: 1"]);
}

/// Only the net of the substrate has a wire, and a capacitor from it to itself does nothing. The package declares a p-type well for
/// its NMOS, and the tap is in there: 0.0345 um2 and 1.48 um at 40 aF are 1.38 aF and 59.2 aF.
#[test]
fn without_a_wire_that_counts_only_the_file_is_missing() {
    let sandbox = project_with_package(|package| {
        let change = |name: &str, change: &dyn Fn(&str) -> String| {
            let file = package.join(name);
            fs::write(&file, change(&fs::read_to_string(&file).unwrap())).unwrap();
        };
        let layer = "\n[[layers]]\nid = 21\nname = \"pwell\"\ngds_layer = 21\ngds_datatype = 0\npurpose = \"drawing\"\nconducting = false\n";
        change("layers.toml", &|text| format!("{text}{layer}"));
        change("devices.toml", &|text| text.replacen("[devices.layout]\n", "[devices.layout]\nwell = 21\n", 1));
    });
    act(&sandbox, "create", "INV", WORK_PDK, 0);
    act(&sandbox, "device", "INV", &format!("M1 nmos_core --at 0,0 --set w=240n --set l=100n {WORK_PDK}"), 0);
    act(&sandbox, "wire", "INV", &format!("M1.s M1.b {WORK}"), 0);
    for port in ["A input M1.g", "Y output M1.d", "VSS ground M1.s"] {
        act(&sandbox, "port", "INV", &format!("{port} {WORK}"), 0);
    }
    let shapes = vec![
        (21, [-100, -100, 800, 400]),
        (ACTIVE, [0, 0, 300, 240]),
        (NPLUS, [-30, -30, 330, 270]),
        (GATE, [100, 0, 200, 240]),
        (METAL1, [10, 10, 700, 60]),
        (CONTACT, [20, 20, 40, 40]),
        (CONTACT, [640, 20, 660, 40]),
        (ACTIVE, [600, 0, 700, 100]),
        (PPLUS, [570, -30, 730, 130]),
    ];
    let labels = vec![(GATE, [150, 120], "A"), (ACTIVE, [250, 120], "Y"), (METAL1, [30, 30], "VSS")];
    add_layout(&sandbox, "INV", (shapes, labels), &[]);
    let substrate = "  \"VSS\": 0.061 fF, which adds nothing, because the substrate is on this net";
    let text = pex(&sandbox, "", 0);
    has_lines(&text, &[substrate, "  \"A\": 0 fF", "Nets without wire, only diffusion or contacts: 1: \"Y\""]);
    assert!(!text.contains("Added to the circuit") && !text.contains("Not written"), "{text}");
    let reason = "no net of the schematic has a wire that counts, so there is nothing to add";
    has_lines(&pex(&sandbox, "--into inv.spef", 2), &[substrate, &format!("Not written to inv.spef: {reason}")]);
    for (more, code, written) in [("", 0, Value::Null), ("--into inv.spef", 2, json!(reason))] {
        let report = pex_json(&sandbox, more, code);
        assert_eq!((&report["complete"], &report["missing"], &report["not_written"]), (&json!(code == 0), &json!("wires"), &written));
        assert_eq!((&report["capacitors"], &report["file"], &report["nets"][0]["is_substrate"]), (&Value::Null, &Value::Null, &json!(true)));
    }
    assert!(!sandbox.0.join("inv.spef").exists());
}

/// Two stacks of two PMOS each between the output and the supply. Only one of the two nets in the middle has metal.
fn branches(first: &str) -> Lab {
    let sandbox = project();
    act(&sandbox, "create", "INV", WORK_PDK, 0);
    for (index, (name, nets)) in [("M1", "OUT IN n1"), ("M2", "n1 EN VDD"), ("M3", "OUT IN n2"), ("M4", "n2 EN VDD")].into_iter().enumerate() {
        let sizes = format!("--set w=240n --set l=100n {}", if name == "M1" { first } else { "" });
        let rest = format!("{name} pmos_core --at {},0 {} {WORK_PDK}", 1000 * index, sizes.trim_end());
        act(&sandbox, "device", "INV", &rest, 0);
        for (pin, net) in ["d", "g", "s", "b"].iter().zip(nets.split(' ').chain(["VDD"])) {
            act(&sandbox, "label", "INV", &format!("{net} {name}.{pin} {WORK}"), 0);
        }
    }
    for port in ["IN input M1.g", "OUT output M1.d", "VDD supply M2.s", "EN input M2.g"] {
        act(&sandbox, "port", "INV", &format!("{port} {WORK}"), 0);
    }
    let shapes = vec![
        (NWELL, [-300, -300, 1200, 1000]),
        (ACTIVE, [0, 0, 500, 240]),
        (ACTIVE, [0, 400, 500, 640]),
        (PPLUS, [-30, -30, 530, 670]),
        (GATE, [100, -20, 200, 660]),
        (GATE, [300, -20, 400, 660]),
        (METAL1, [10, 0, 60, 640]),
        (CONTACT, [20, 20, 40, 40]),
        (CONTACT, [20, 420, 40, 440]),
        (METAL1, [450, 0, 500, 640]),
        (CONTACT, [460, 20, 480, 40]),
        (CONTACT, [460, 420, 480, 440]),
        (METAL1, [450, 0, 900, 50]),
        (ACTIVE, [800, 0, 900, 100]),
        (NPLUS, [770, -30, 930, 130]),
        (CONTACT, [840, 20, 860, 40]),
        (METAL1, [230, 100, 270, 140]),
        (CONTACT, [240, 110, 260, 130]),
    ];
    let labels = vec![(GATE, [150, 300], "IN"), (GATE, [350, 300], "EN"), (METAL1, [30, 300], "OUT"), (METAL1, [480, 300], "VDD")];
    add_layout(&sandbox, "INV", (shapes, labels), &[]);
    let lab = Lab(sandbox);
    lab.write("tb.cir", &TESTBENCH.replace("in out vdd 0 INV", "in out vdd 0 INV\nVEN 0 en 0").replace("X1 in out vdd 0", "X1 in out vdd en"));
    lab.install("copy result.raw");
    lab
}

#[test]
fn nets_that_are_not_told_apart_and_a_substrate_without_a_net_are_named() {
    let lab = branches("");
    let sandbox = &lab.0;
    let alike = "The comparison does not tell n1 and n2 apart, so their values may be exchanged.";
    let text = pex(sandbox, "", 0);
    let ground = "each to node 0, because no net of the schematic is that of the substrate";
    // 40 × 40 of metal over active: 0.064 aF and 6.4 aF.
    has_lines(&text, &["    metal1: 0.006 fF, 1600 nm2, 160 nm of edge, 100 % of it under or over another layer", alike, "Ignored parameters: none"]);
    assert!(text.contains(&format!(", {ground}\n")) && !text.contains("Not compared"), "{text}");
    let diffusion = text.lines().find(|line| line.starts_with("Nets without wire, only diffusion or contacts: 1: \"n")).unwrap();
    assert!(diffusion.ends_with("\"n1\"") || diffusion.ends_with("\"n2\""), "{diffusion}");
    let report = pex_json(sandbox, "", 0);
    assert_eq!((&report["nets_not_told_apart"], &report["not_compared"]), (&json!([["n1", "n2"]]), &Value::Null));
    assert_eq!((&report["capacitors"]["other_end"], report["nets_without_wire"].as_array().unwrap().len()), (&json!("0"), 1));
    let text = lab.simulate("--parasitics --run-folder run", 0);
    assert!(text.contains(&format!(" fF together, {ground}\n")), "{text}");
    has_lines(&text, &[&format!("  {alike}")]);
    assert!(lab.read("run/circuit.cir").contains("\nC.OUT.1 OUT 0 0.0"), "{}", lab.read("run/circuit.cir"));

    // One of them is at the drain of a transistor with a size that the layout does not say.
    let lab = branches("--set ad=1p");
    pex(&lab.0, "--into inv.spef", 2);
    let text = pex(&lab.0, "--ignore ad --into inv.spef", 0);
    has_lines(&text, &[alike, "Ignored parameters: M ad and as", NOT_COMPARED, "Wrote the capacitors to inv.spef"]);
    assert!(lab.read("inv.spef").contains(alike) && lab.read("inv.spef").contains(NOT_COMPARED));
    assert_eq!(pex_json(&lab.0, "--ignore as", 0)["not_compared"], json!(NOT_COMPARED.replace("ad and as", "as and ad")));
    lab.simulate("--parasitics", 1);
    has_lines(&lab.simulate("--parasitics --ignore ad", 0), &[&format!("  {alike}"), &format!("  {NOT_COMPARED}")]);
    let report = lab.json("--parasitics --ignore ad", 0);
    assert_eq!((&report["parasitics"]["not_compared"], &report["parasitics"]["merge"]), (&json!(NOT_COMPARED), &json!("nothing")));
}

#[test]
fn a_simulation_has_the_capacitors_of_the_file_or_says_that_it_has_none() {
    const WITH: &str = "With wire capacitance to the substrate, no coupling and no wire resistance";
    const WITHOUT: &str = "Without the capacitance of wires";
    let lab = Lab(drawn(inverter()));
    lab.write("tb.cir", TESTBENCH);
    lab.install("copy result.raw");
    let measure = "--measure \"max v(out)\"";
    let ideal = lab.simulate(&format!("{measure} --run-folder ideal"), 0);
    has_lines(&ideal, &[WITHOUT]);
    let wired = lab.simulate(&format!("{measure} --parasitics --run-folder wired"), 0);
    let head = format!(
        "Measured\n  max v(out) = 1.8 V\n{WITH}: 3 capacitor(s) with 0.253 fF together, each to \"VSS\", on which the substrate is\n  \
         {MEANING}\n  Values of the package from: {SOURCE}\n  \
         Nets without a capacitor, because the substrate is on them or they have only diffusion and gate over active: \"VSS\"\n  \
         2 of 2 transistors {JUNCTIONS}\n  \
         {NOT_COUNTED}\n"
    );
    assert!(wired.contains(&head), "{wired}\nlacks {head}");
    assert!(!wired.contains(WITHOUT) && !ideal.contains(WITH));
    let corner = "Corner \"typical\": section \"tt\" of \"models/core.lib\"";
    has_lines(&ideal, &[corner]);
    has_lines(&wired, &[&format!("{corner}. The wires have the same values at every corner")]);

    // The capacitors are those of the file, and nothing else is different.
    pex(&lab.0, "--into inv.spef", 0);
    let spef = lab.read("inv.spef");
    let (map, _) = spef.split_once("*NAME_MAP\n").unwrap().1.split_once("*GROUND_NETS").unwrap();
    let names: BTreeMap<&str, &str> = map.lines().filter_map(|line| line.strip_prefix('*')?.split_once(' ')).collect();
    let nets = spef.lines().filter_map(|line| line.strip_prefix("*D_NET *")?.split_once(' '));
    let expected: BTreeSet<String> = nets.map(|(net, value)| format!("C.{0}.1 {0} VSS {value}f", names[net])).collect();
    let circuits = ["ideal", "wired"].map(|folder| lab.read(&format!("{folder}/circuit.cir")));
    let (capacitors, others): (Vec<&str>, Vec<&str>) = circuits[1].lines().partition(|line| line.starts_with("C."));
    assert_eq!(capacitors.iter().map(|line| (*line).to_owned()).collect::<BTreeSet<_>>(), expected);
    assert_eq!((capacitors.len(), others), (3, circuits[0].lines().collect()));
    assert!(circuits[0].contains(".subckt INV IN OUT VDD VSS\nMN OUT IN VSS VSS nmos_core_model w=240n l=100n\n"), "{}", circuits[0]);

    let report = lab.json("", 0);
    assert_eq!((&report["wires"], &report["parasitics"]), (&json!(WITHOUT), &Value::Null));
    let report = lab.json("--parasitics --merge multipliers", 0);
    let expected = json!({
        "meaning": MEANING, "not_counted": NOT_COUNTED, "values_from": SOURCE, "capacitors": 3, "total_femtofarads": "0.253136",
        "other_end": "VSS", "transistors": { "count": 2, "without_all_of_ad_as_pd_ps": 2 }, "merge": "multipliers", "parameter_rules": [],
        "not_compared": null, "ideal_nets": ["VSS"], "ideal_cells": [], "nets_not_told_apart": [], "unread_layers": [],
    });
    assert_eq!((&report["wires"], &report["parasitics"]), (&json!(WITH), &expected));
}

#[test]
fn what_cannot_be_done_is_refused_before_the_work() {
    let sandbox = project_with_package(|package| {
        let file = package.join("pdk.toml");
        let text = fs::read_to_string(&file).unwrap();
        let without: Vec<_> = text.lines().filter(|line| !line.contains("parasitics.toml")).collect();
        assert_eq!(without.len() + 1, text.lines().count());
        fs::write(&file, without.join("\n")).unwrap();
        fs::remove_file(package.join("parasitics.toml")).unwrap();
    });
    draw_the_inverter(&sandbox, "--set w=240n --set l=100n");
    add_layout(&sandbox, "INV", inverter(), &[]);
    let lab = Lab(sandbox);
    lab.write("tb.cir", TESTBENCH);
    lab.install("copy result.raw");
    let none = "the package example 1.0.0 declares no capacitance of wires";
    assert!(pex(&lab.0, "", 1).contains(none) && lab.simulate("--parasitics", 1).contains(none));
    lab.simulate("", 0);

    // The package has no values, but the file is what is wrong first.
    lab.write("inv.spef", "mine");
    let refusal = pex(&lab.0, "--into inv.spef", 1);
    assert!(refusal.contains("inv.spef already exists. Choose a new file for --into."), "{refusal}");
    assert_eq!(lab.read("inv.spef"), "mine");
    let refusal = pex(&lab.0, "--into nowhere/inv.spef", 1);
    assert!(refusal.contains("nowhere is not a folder. --into needs one that exists."), "{refusal}");

    let sandbox = drawn(inverter());
    let refusal = pex(&sandbox, "--into chip/layouts/V9.json", 1);
    assert!(refusal.contains("is a managed project path") && !sandbox.0.join("chip/layouts/V9.json").exists(), "{refusal}");
    for (options, reason) in [
        ("--ignore w", "--ignore \"w\" would leave out the size or the number of transistors"),
        ("--ignore ad --ignore AD", "is given more than once"),
        ("--merge all", "--merge"),
    ] {
        for refusal in
            [pex(&sandbox, options, 1), run(&sandbox, &format!("simulate chip INV {WORK_PDK} --testbench tb.cir --parasitics {options}"), 1)]
        {
            assert!(refusal.contains(reason), "{refusal}");
        }
    }
    let refusal = run(&sandbox, &format!("pex chip NONE {WORK_PDK}"), 1);
    assert!(refusal.contains("NONE"), "{refusal}");
    assert!(sandbox.0.join(PDK).join("parasitics.toml").exists());
}
