//! The `lvs` command on real project folders, with the package of docs/pdk-package-format.md.

use siliconcraft_database::ViewId;

use super::*;

const ACTIVE: u32 = 1;
const GATE: u32 = 2;
const NPLUS: u32 = 3;
const PPLUS: u32 = 4;
const NWELL: u32 = 5;
const LOW_VT: u32 = 6;
const CONTACT: u32 = 10;
const METAL1: u32 = 11;
const VIA1: u32 = 12;

pub(super) type Shapes = Vec<(u32, [i64; 4])>;
pub(super) type Labels = Vec<(u32, [i64; 2], &'static str)>;

/// An NMOS of 240 by 100 under a PMOS of 300 by 150, each with a tap, wired as an inverter.
pub(super) fn inverter() -> (Shapes, Labels) {
    let shapes = vec![
        (ACTIVE, [0, 0, 300, 240]),
        (NPLUS, [-30, -30, 330, 270]),
        (GATE, [100, -20, 200, 600]),
        (GATE, [100, 580, 250, 920]),
        (ACTIVE, [0, 600, 350, 900]),
        (PPLUS, [-30, 570, 380, 930]),
        (LOW_VT, [-30, 570, 380, 930]),
        (NWELL, [-240, 450, 900, 1100]),
        (ACTIVE, [500, 50, 600, 150]),
        (PPLUS, [470, 20, 630, 180]),
        (ACTIVE, [500, 650, 600, 750]),
        (NPLUS, [470, 620, 630, 780]),
        (METAL1, [0, -200, 900, -100]),
        (METAL1, [0, -200, 60, 60]),
        (METAL1, [540, -200, 580, 100]),
        (METAL1, [0, 1000, 900, 1060]),
        (METAL1, [0, 860, 60, 1060]),
        (METAL1, [540, 700, 580, 1060]),
        (METAL1, [240, 0, 300, 900]),
        (CONTACT, [20, 20, 40, 40]),
        (CONTACT, [550, 60, 570, 80]),
        (CONTACT, [20, 870, 40, 890]),
        (CONTACT, [550, 710, 570, 730]),
        (CONTACT, [260, 100, 280, 120]),
        (CONTACT, [260, 700, 280, 720]),
    ];
    let labels = vec![(METAL1, [300, -150], "VSS"), (METAL1, [300, 1030], "VDD"), (GATE, [150, 400], "IN"), (METAL1, [270, 450], "OUT")];
    (shapes, labels)
}

const SCHEMATIC: &str = "\
a schematic of another tool
.subckt inverter in out vdd vss w=0.24u
XP out in vdd vdd pmos_low_vt w=0.3u l=150n
MN out in vss vss nmos_core_model w={w} l=0.1u
.ends
";

/// A project with the documented package and the cell `INV`, and the schematic in `inv.cir`.
fn project(shapes: &Shapes, labels: &Labels) -> (Sandbox, Database, ViewId) {
    project_with(shapes, labels, str::to_owned)
}

/// The same with some files of the package changed.
pub(super) fn project_with(shapes: &Shapes, labels: &Labels, edit: impl Fn(&str) -> String) -> (Sandbox, Database, ViewId) {
    let sandbox = Sandbox::new();
    let package = sandbox.0.join("process");
    fs::create_dir_all(package.join("models")).unwrap();
    for (fence, comment) in [("```toml\n", "# "), ("```spice\n", "* ")] {
        for block in include_str!("../../../../docs/pdk-package-format.md").split(fence).skip(1) {
            let text = block.split("```").next().unwrap();
            let name = text.lines().next().and_then(|line| line.strip_prefix(comment)).unwrap();
            fs::write(package.join(name), edit(text)).unwrap();
        }
    }
    stdout(&sandbox.cli().args(["new", "amplifier", "--pdk", "process"]).output().unwrap());
    let mut database = Database::new().unwrap();
    let library = database.create_library("analog").unwrap();
    let cell = database.create_cell(library, "INV").unwrap();
    let view = database.add_view(cell, ViewKind::Layout).unwrap();
    draw(&mut database, view, shapes);
    for &(layer, [x, y], text) in labels {
        database.insert_shape(view, LayerId(layer), Geometry::Label { at: Point { x, y }, text: text.into() }).unwrap();
    }
    siliconcraft_storage::save(&sandbox.0.join("amplifier"), &database).unwrap();
    fs::write(sandbox.0.join("inv.cir"), SCHEMATIC).unwrap();
    (sandbox, database, view)
}

pub(super) fn draw(database: &mut Database, view: ViewId, shapes: &[(u32, [i64; 4])]) {
    for &(layer, [x0, y0, x1, y1]) in shapes {
        database.insert_shape(view, LayerId(layer), rect(x0, y0, x1, y1)).unwrap();
    }
}

const NETLIST: [&str; 4] = ["--netlist", "inv.cir", "--top", "INVERTER"];

/// Run `lvs` and check its exit code. Its output is a report, so nothing goes to standard error.
pub(super) fn lvs(sandbox: &Sandbox, extra: &[&str], code: i32) -> String {
    let output = on_cell(sandbox, "lvs", "INV", &[&PDK[..], &NETLIST, extra].concat());
    assert_eq!(output.status.code(), Some(code), "{}{}", String::from_utf8_lossy(&output.stdout), String::from_utf8_lossy(&output.stderr));
    assert!(output.stderr.is_empty());
    String::from_utf8(output.stdout).unwrap()
}

pub(super) fn lvs_json(sandbox: &Sandbox, code: i32) -> Value {
    serde_json::from_str(&lvs(sandbox, &["--json"], code)).unwrap()
}

#[track_caller]
pub(super) fn has_lines(text: &str, expected: &[&str]) {
    for line in expected {
        assert!(text.lines().any(|found| found == *line), "{line:?} is not a line of\n{text}");
    }
}

#[test]
fn a_matching_inverter_exits_with_0_and_says_what_the_match_rests_on() {
    let (shapes, labels) = inverter();
    let (sandbox, database, _) = project(&shapes, &labels);
    let text = lvs(&sandbox, &[], 0);
    let revision = database.revision().unwrap().0;
    has_lines(
        &text,
        &[
            &format!("LVS of cell \"INV\" in library \"analog\" at revision {revision}"),
            "Against subcircuit \"inverter\" of inv.cir, whose title is \"a schematic of another tool\"",
            "Matched: 2 device(s) and 4 net(s) correspond",
            "  The first line of the netlist is its title. A device on that line is not read",
            "  Layout transistors, one for each finger: 1 of \"nmos_core\", 1 of \"pmos_low_vt\"",
            "  The substrate is one net, \"VSS\", from 1 connected tap(s), and the bulk of 1 transistor(s)",
            "  Ports: the layout view has none, so its 4 labelled net(s) are taken. The netlist has 4",
            "  Merged: nothing. --merge combines parallel transistors",
            "  Ignored parameters: none",
            "  Tolerances: none",
            "  Default parameters: none in the layout, w=0.24u in the netlist",
            "  Declared devices that cannot be recognised: \"gate_resistor\" (Resistor)",
            "  Parameters that are not extracted: \"m\" of \"nmos_core\"",
            "  Models that cannot tell devices apart: none",
            "  Layers with shapes that took no part: none",
            "  Pieces of diffusion that nothing connects to: 0",
            "  Wells with no transistor and no connected tap: 0",
            "  Labels on layers that do not conduct: 0",
            "  Labels inside placed cells, which name nothing here: 0",
        ],
    );
    assert!(text.contains("No comparison with a reference LVS tool has been made, and this is not a sign-off result."));
    assert!(text.contains("\nTechnology example 1.0.0 (SHA-256 ") && text.contains("\nTool SiliconCraft native LVS "), "{text}");

    let report = lvs_json(&sandbox, 0);
    assert_eq!((&report["status"], &report["status_of_understood_part"]), (&json!("matched"), &json!("matched")));
    assert_eq!(report["netlist"], json!({ "file": "inv.cir", "title": "a schematic of another tool", "top": "inverter" }));
    assert_eq!(report["matched_devices"][0], {
        let channel = json!({ "layer": 1, "layer_name": "active", "bounds_nm": [[100, 0], [200, 240]] });
        json!({ "name": "M_100_0", "netlist_name": "MN", "device": "nmos_core", "channel": channel })
    });
    assert_eq!(report["matched_nets"].as_array().unwrap().len(), 4);
    assert_eq!(report["substrate"], json!({ "net": "VSS", "tap_nets": ["VSS"], "taps": 1, "devices": 1 }));
    assert_eq!(report["layout_devices_by_name"], json!({ "nmos_core": 1, "pmos_low_vt": 1 }));
    assert_eq!((&report["ports_from"], &report["merge"], &report["parameter_rules"]), (&json!("labels"), &json!("nothing"), &json!([])));
    assert_eq!(report["default_parameters"], json!({ "layout": [], "netlist": [["w", "0.24u"]] }));
    assert_eq!(
        report["not_covered"],
        json!({
            "unrecognised_devices": [{ "device": "gate_resistor", "kind": "Resistor" }],
            "parameters_not_extracted": [{ "device": "nmos_core", "parameters": ["m"] }],
            "shared_models": [],
            "unread_layers": [],
            "idle_diffusion": 0,
            "shorted_junctions": 0,
            "idle_wells": 0,
            "labels_on_other_layers": 0,
            "labels_in_placed_cells": 0,
        })
    );
    assert_eq!((&report["revision"], &report["technology"]["name"], &report["left_out"]), (&json!(revision), &json!("example"), &json!({})));
    assert!(report["scope"].as_str().unwrap().contains("not a sign-off"));

    // What a testbench has beside the subcircuit does not change the result.
    let bench = "VDD vdd 0 1.8\nX1 in out vdd 0 inverter\n.model nmos_core_model nmos\n.op\n.end\n";
    fs::write(sandbox.0.join("inv.cir"), format!("{SCHEMATIC}{bench}")).unwrap();
    assert_eq!(lvs(&sandbox, &[], 0), text);

    // A well beside the inverter that nothing ties to a net does not change the netlist, and the match mentions it.
    // So it does with labels in a cell below, one of which even names another net.
    let (mut shapes, labels) = inverter();
    shapes.push((NWELL, [5000, 0, 6000, 1000]));
    let (sandbox, mut database, view) = project(&shapes, &labels);
    let library = database.cell(database.view(view).unwrap().cell).unwrap().library;
    let cell = database.create_cell(library, "TEXT").unwrap();
    let text = database.add_view(cell, ViewKind::Layout).unwrap();
    for at in [Point { x: 300, y: -150 }, Point { x: 9000, y: 0 }] {
        database.insert_shape(text, LayerId(METAL1), Geometry::Label { at, text: "VDD".into() }).unwrap();
    }
    database.place_instance(view, cell, "T", Transform::default()).unwrap();
    siliconcraft_storage::save(&sandbox.0.join("amplifier"), &database).unwrap();
    let expected = ["  Wells with no transistor and no connected tap: 1", "  Labels inside placed cells, which name nothing here: 2"];
    has_lines(&lvs(&sandbox, &[], 0), &expected);
    let not_covered = &lvs_json(&sandbox, 0)["not_covered"];
    assert_eq!((&not_covered["idle_wells"], &not_covered["labels_in_placed_cells"]), (&json!(1), &json!(2)));
}

#[test]
fn a_difference_exits_with_2_and_leads_back_to_the_layout() {
    let (mut shapes, labels) = inverter();
    shapes[0].1[3] = 245;
    let (sandbox, _, _) = project(&shapes, &labels);
    let text = lvs(&sandbox, &[], 2);
    has_lines(
        &text,
        &[
            "Mismatched: 1 difference(s)",
            "  w is 245n in the layout, 0.00000024 in the schematic: M_100_0 = MN",
            "    M_100_0 has its channel at (100, 0) to (200, 245) nm on \"active\"",
        ],
    );
    let report = lvs_json(&sandbox, 2);
    assert_eq!((&report["status"], &report["counts"]["mismatches"], &report["matched_devices"]), (&json!("mismatched"), &json!(1), &json!([])));
    assert_eq!(report["mismatches"][0]["layout_devices"][0]["channel"]["bounds_nm"], json!([[100, 0], [200, 245]]));

    // A port that only the netlist has.
    fs::write(sandbox.0.join("inv.cir"), SCHEMATIC.replace("vdd vss w", "vdd vss spare w")).unwrap();
    let text = lvs(&sandbox, &[], 2);
    has_lines(&text, &["  Ports: the layout view has none, so its 4 labelled net(s) are taken. The netlist has 5"]);
    let counts = &lvs_json(&sandbox, 2)["counts"];
    assert_eq!((&counts["layout_ports"], &counts["netlist_ports"]), (&json!(4), &json!(5)));

    // One parameter more than the text lists. The report says so.
    let words: String = (10..31).map(|at| format!(" p{at}=word")).collect();
    fs::write(sandbox.0.join("inv.cir"), SCHEMATIC.replace("l=150n", &format!("l=150n{words}"))).unwrap();
    let text = lvs(&sandbox, &[], 2);
    has_lines(&text, &["  M p29 is compared as text on 1 device(s)", "  1 more parameters are compared as text. Use --json to list them"]);
    assert_eq!(text.matches(" is compared as text on ").count(), 20);
    assert_eq!(lvs_json(&sandbox, 2)["parameters_compared_as_text"].as_array().unwrap().len(), 21);

    // A device on the first line is a title, and the report shows it.
    let (shapes, labels) = inverter();
    let (sandbox, _, _) = project(&shapes, &labels);
    fs::write(sandbox.0.join("inv.cir"), SCHEMATIC.replacen("a schematic of another tool\n", "M1 a b c d nmos_core_model\n", 1)).unwrap();
    assert!(lvs(&sandbox, &[], 0).contains("whose title is \"M1 a b c d nmos_core_model\""));
}

#[test]
fn a_layout_that_is_not_understood_is_incomplete_and_exits_with_2() {
    // The tap of the substrate is missing. Everything else fits.
    let (mut shapes, labels) = inverter();
    shapes.retain(|(_, bounds)| ![[500, 50, 600, 150], [550, 60, 570, 80]].contains(bounds));
    let (sandbox, mut database, view) = project(&shapes, &labels);
    let text = lvs(&sandbox, &[], 2);
    has_lines(
        &text,
        &[
            "Incomplete: 1 finding(s) in the layout, so this is neither a match nor a proven difference",
            "  the substrate has transistors and no connected tap; add one with a contact",
            "What was understood of the layout compares as follows. This covers only that part and proves nothing",
        ],
    );
    let report = lvs_json(&sandbox, 2);
    assert_eq!((&report["status"], &report["status_of_understood_part"]), (&json!("incomplete"), &json!("mismatched")));
    assert_eq!((&report["findings"][0]["places"], &report["counts"]["findings"]), (&json!([]), &json!(1)));

    // Findings that leave the netlist as it is, one more than the text lists.
    draw(&mut database, view, &[(ACTIVE, [500, 50, 600, 150]), (CONTACT, [550, 60, 570, 80])]);
    let stray: Vec<_> = (0..21).map(|at| (VIA1, [5000 + 100 * at, 0, 5020 + 100 * at, 20])).collect();
    draw(&mut database, view, &stray);
    siliconcraft_storage::save(&sandbox.0.join("amplifier"), &database).unwrap();
    let text = lvs(&sandbox, &[], 2);
    has_lines(&text, &["Matched: 2 device(s) and 4 net(s) correspond", "  and 1 more. Use --json to list them"]);
    assert_eq!(text.matches(" nm on \"via1\"").count(), 20);
    let report = lvs_json(&sandbox, 2);
    assert_eq!((&report["status"], &report["status_of_understood_part"]), (&json!("incomplete"), &json!("matched")));
    assert_eq!(report["findings"].as_array().unwrap().len(), 21);
    assert_eq!(report["findings"][0]["places"][0]["bounds_nm"], json!([[5000, 0], [5020, 20]]));
}

#[test]
fn fingers_match_one_transistor_only_with_merge() {
    // Two fingers of 240 by 100 with the source in the middle, and the outer pieces joined by metal.
    let shapes = vec![
        (ACTIVE, [0, 0, 500, 240]),
        (NPLUS, [-30, -30, 530, 270]),
        (GATE, [100, -20, 200, 300]),
        (GATE, [300, -20, 400, 300]),
        (GATE, [100, 280, 400, 300]),
        (METAL1, [20, 20, 480, 60]),
        (CONTACT, [40, 30, 60, 50]),
        (CONTACT, [440, 30, 460, 50]),
        (ACTIVE, [0, -400, 300, -300]),
        (PPLUS, [-30, -430, 330, -270]),
    ];
    let labels = vec![(METAL1, [250, 40], "OUT"), (GATE, [250, 290], "IN"), (ACTIVE, [250, 200], "S"), (ACTIVE, [50, -350], "VSS")];
    let (sandbox, _, _) = project(&shapes, &labels);
    let circuit = |device: &str| format!("two fingers\n.subckt inverter in out s vss\nMN out in s vss nmos_core_model {device}\n.ends\n");
    for (device, merge, code) in [
        ("w=240n l=100n m=2", None, 2),
        ("w=240n l=100n m=2", Some("multipliers"), 0),
        ("w=240n l=100n m=2", Some("widths"), 0),
        ("w=480n l=100n", None, 2),
        ("w=480n l=100n", Some("multipliers"), 2),
        ("w=480n l=100n", Some("widths"), 0),
        ("w=480n l=100n nf=2", Some("widths"), 2),
    ] {
        fs::write(sandbox.0.join("inv.cir"), circuit(device)).unwrap();
        let extra: Vec<_> = merge.iter().flat_map(|by| ["--merge", by]).collect();
        let text = lvs(&sandbox, &extra, code);
        if let Some(by) = merge {
            assert!(text.contains(&format!("  Merged: parallel transistors by their {by}, into 1 in the layout and")), "{text}");
        }
    }
    // A package can say that nf counts the fingers that share the width.
    let counted = |text: &str| text.replace("[\"w\", \"l\", \"m\"]", "[\"w\", \"l\", \"m\", \"nf\"]\nfinger_count = \"nf\"");
    let (counting, _, _) = project_with(&shapes, &labels, counted);
    for (device, merge, code) in [
        ("w=480n l=100n nf=2", "multipliers", 0),
        ("w=480n l=100n nf=2", "widths", 0),
        ("w=482n l=100n nf=2", "multipliers", 2),
        ("w=480n l=100n", "multipliers", 2),
        ("w=240n l=100n m=2 nf=1", "multipliers", 0),
    ] {
        fs::write(counting.0.join("inv.cir"), circuit(device)).unwrap();
        let text = lvs(&counting, &["--merge", merge], code);
        let how = if merge == "widths" { "by that width and not by the number of fingers" } else { "finger by finger" };
        let note = format!("  Netlist transistors whose w is that of several fingers, compared {how}: \"MN\" with 2");
        let notes: Vec<_> = text.lines().filter(|line| line.contains("several fingers")).collect();
        assert_eq!(notes, if device.ends_with("nf=2") { vec![note.as_str()] } else { vec![] }, "{text}");
        has_lines(&text, &["  Parameters that are not extracted: \"m\" of \"nmos_core\""]);
    }
    fs::write(counting.0.join("inv.cir"), circuit("w=480n l=100n nf=2")).unwrap();
    assert_eq!(lvs_json(&counting, 2)["netlist_fingers"], json!([{ "netlist_name": "MN", "fingers": 2 }]));
    fs::write(counting.0.join("inv.cir"), circuit("w=480n l=100n nf=2 ad=1p")).unwrap();
    let output = on_cell(&counting, "lvs", "INV", &[&PDK[..], &NETLIST].concat());
    assert_eq!(output.status.code(), Some(1));
    assert!(stderr(&output).contains("\"MN\" has nf=2, and its ad at the drain or the source"), "{}", stderr(&output));

    // The one name in the difference stands for both fingers, and only the first is at that place.
    fs::write(sandbox.0.join("inv.cir"), circuit("w=481n l=100n")).unwrap();
    has_lines(
        &lvs(&sandbox, &["--merge", "widths"], 2),
        &["    M_100_0 stands for 2 merged transistors, the first with its channel at (100, 0) to (200, 240) nm on \"active\""],
    );
    let report: Value = serde_json::from_str(&lvs(&sandbox, &["--merge", "widths", "--json"], 2)).unwrap();
    assert_eq!((&report["merge"], &report["layout_merges"]), (&json!("widths"), &json!([{ "device": "M_100_0", "from": ["M_100_0", "M_300_0"] }])));
}

/// Schematic tools write `M` lines for transistors that the PDK declares as subcircuits.
#[test]
fn a_subcircuit_transistor_on_an_m_line_matches_and_is_counted() {
    let (shapes, labels) = inverter();
    let (sandbox, _, _) = project(&shapes, &labels);
    assert_eq!(lvs_json(&sandbox, 0)["m_lines_for_subcircuits"], json!(0));
    fs::write(sandbox.0.join("inv.cir"), SCHEMATIC.replace("XP out", "MP out")).unwrap();
    let note = "  1 M line(s) name a transistor that the PDK declares as a subcircuit, and were read as that transistor. ngspice needs an X line";
    has_lines(&lvs(&sandbox, &[], 0), &["Matched: 2 device(s) and 4 net(s) correspond", note]);
    assert_eq!(lvs_json(&sandbox, 0)["m_lines_for_subcircuits"], json!(1));
}

/// `gnd` and `0` are one net in the netlist, and two in a layout that does not connect them.
#[test]
fn the_ground_is_one_net_by_either_name() {
    let (shapes, mut labels) = inverter();
    labels[0].2 = "GND";
    let (sandbox, _, _) = project(&shapes, &labels);
    let circuit = SCHEMATIC.replace("vdd vss w", "vdd w").replace("vss vss", "gnd 0");
    fs::write(sandbox.0.join("inv.cir"), &circuit).unwrap();
    has_lines(&lvs(&sandbox, &[], 0), &["Matched: 2 device(s) and 4 net(s) correspond"]);
    assert_eq!(lvs_json(&sandbox, 0)["ports_named_gnd_on_other_nets"], json!([]));

    // A cell with the port on a supply is what the layout is, but not what ngspice simulates.
    let (shapes, mut labels) = inverter();
    let (sandbox, _, _) = project(&shapes, &labels);
    let cell = SCHEMATIC.replace("subckt inverter", "subckt cell").replace("vss", "gnd");
    fs::write(sandbox.0.join("inv.cir"), format!("{cell}.subckt inverter in out vdd vss\nX1 in out vdd vss cell\n.ends\n")).unwrap();
    let note = "  Port \"gnd\" of \"cell\" in the netlist is on the net that its 1 instance(s) give it, which is not the ground. ngspice would connect it \
                to the ground";
    has_lines(&lvs(&sandbox, &[], 0), &["Matched: 2 device(s) and 4 net(s) correspond", note]);
    let expected = json!([{ "side": "netlist", "subcircuit": "cell", "port": "gnd", "instances": 1 }]);
    assert_eq!(lvs_json(&sandbox, 0)["ports_named_gnd_on_other_nets"], expected);

    // The strip at the substrate tap without the rail that joins it to the source.
    let mut open = shapes;
    open.iter_mut().filter(|(_, area)| *area == [0, -200, 900, -100]).for_each(|(_, area)| *area = [0, -200, 400, -100]);
    labels[0].2 = "gnd";
    labels.push((METAL1, [560, -150], "0"));
    let (sandbox, _, _) = project(&open, &labels);
    fs::write(sandbox.0.join("inv.cir"), circuit).unwrap();
    let text = lvs(&sandbox, &[], 2);
    assert!(text.contains("\"0\", \"gnd\" are all names of the ground, but the nets with them do not connect: "), "{text}");
    // The nets command finds the same open.
    let report = nets::nets_json(&sandbox, "INV", 2);
    let opens: Vec<_> = report["opens"].as_array().unwrap().iter().map(|open| (&open["name"], open["pieces"].as_array().unwrap().len())).collect();
    assert_eq!(opens, [(&json!("0"), 2)]);
}

#[test]
fn an_ignored_parameter_is_named_in_every_report() {
    let (shapes, labels) = inverter();
    let (sandbox, _, _) = project(&shapes, &labels);
    let write = |more: &str| fs::write(sandbox.0.join("inv.cir"), SCHEMATIC.replace("l=0.1u", &format!("l=0.1u {more}"))).unwrap();
    write("AD=1p as=2p pd=1u");
    assert!(lvs(&sandbox, &[], 2).contains("\nMismatched: "));
    lvs(&sandbox, &["--ignore", "ad"], 2);
    // An ignored value is not read.
    write("AD=1p as=2p pd={undefined}");
    let text = lvs(&sandbox, &["--ignore", "as", "--ignore", "pd"], 0);
    has_lines(&text, &["  Ignored parameters: M as and ad, M pd and ps"]);
    let report: Value = serde_json::from_str(&lvs(&sandbox, &["--ignore", "as", "--ignore", "PD", "--ignore", "nf", "--json"], 0)).unwrap();
    let rule =
        |name: &str, other: Option<&str>| json!({ "element": "M", "parameter": name, "other_end": other, "ignored": true, "tolerance_ppm": null });
    assert_eq!(report["parameter_rules"], json!([rule("as", Some("ad")), rule("PD", Some("ps")), rule("nf", None)]));

    // Size and number of the transistors always count.
    write("");
    let refused = |sandbox: &Sandbox, parameters: &[&str], reason: &str| {
        let extra: Vec<&str> = parameters.iter().flat_map(|name| ["--ignore", name]).collect();
        let output = on_cell(sandbox, "lvs", "INV", &[&PDK[..], &NETLIST, &extra].concat());
        let error = String::from_utf8(output.stderr).unwrap();
        assert!(output.status.code() == Some(1) && error.contains(reason), "{error}");
    };
    for name in ["w", "L", "m"] {
        refused(&sandbox, &[name], "would leave out the size or the number of transistors");
    }
    refused(&sandbox, &["ad", "AD"], "is given more than once");
    refused(&sandbox, &["a d"], "must be the name of a parameter");
    refused(&sandbox, &[""], "must be the name of a parameter");
    let counted = |text: &str| text.replace("[\"w\", \"l\", \"m\"]", "[\"w\", \"l\", \"m\", \"nf\"]\nfinger_count = \"nf\"");
    let (counting, _, _) = project_with(&shapes, &labels, counted);
    refused(&counting, &["NF"], "would leave out the number of gate fingers of \"nmos_core\"");
}

#[test]
fn a_comparison_that_cannot_run_exits_with_1() {
    let (shapes, labels) = inverter();
    let (sandbox, _, _) = project(&shapes, &labels);
    let run = |cell: &str, extra: &[&str]| {
        let output = on_cell(&sandbox, "lvs", cell, extra);
        assert_eq!(output.status.code(), Some(1));
        stderr(&output).to_owned()
    };
    let with = |pdk: &str, netlist: &str, top: &str| run("INV", &["--pdk", pdk, "--netlist", netlist, "--top", top]);
    assert!(with("process", "absent.cir", "inverter").contains("absent.cir"));
    assert!(with("process", "inv.cir", "absent").contains("absent"));
    assert!(with("absent", "inv.cir", "inverter").contains("absent"));
    assert!(run("ABSENT", &[&PDK[..], &NETLIST].concat()).contains("ABSENT"));
    fs::write(sandbox.0.join("scaled.cir"), format!("{SCHEMATIC}.option scale=1u\n")).unwrap();
    assert!(with("process", "scaled.cir", "inverter").contains("scale"));
    let with_source = SCHEMATIC.replace(".ends", "VIN in 0 dc 1\n.ends");
    fs::write(sandbox.0.join("source.cir"), with_source).unwrap();
    assert!(with("process", "source.cir", "inverter").contains("is an independent source"));
    fs::write(sandbox.0.join("other.cir"), format!("{SCHEMATIC}.include 'cells.cir'\n")).unwrap();
    assert!(with("process", "other.cir", "inverter").contains("cells.cir"));

    for (extra, reason) in [
        (&NETLIST[..], "--pdk is required"),
        (&["--pdk", "process", "--top", "inverter"], "--netlist is required"),
        (&["--pdk", "process", "--netlist", "inv.cir"], "--top is required"),
        (&["--pdk", "process", "--netlist", "inv.cir", "--top", "inverter", "--merge", "all"], "must be multipliers or widths"),
        (&["--pdk", "process", "--netlist", "inv.cir", "--top", "inverter", "--shape", "1"], "unexpected option"),
    ] {
        assert!(run("INV", extra).contains(reason), "{reason}");
    }
}
