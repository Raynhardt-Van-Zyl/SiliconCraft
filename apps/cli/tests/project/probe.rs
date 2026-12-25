//! The `probe` command on schematics and layouts of one project, with the package of docs/pdk-package-format.md.

use siliconcraft_database::PortDirection;

use super::labels::inverter_on_the_label_layer;
use super::lvs::{Labels, Shapes, has_lines, inverter};
use super::schematic::{
    PDK as PACKAGE, WORK, WORK_PDK, act, add_layout, draw_the_inverter, load, project, run, schematic_of_the_drawn_inverter, write_documented_package,
};
use super::*;

const METAL1: u32 = 11;
const CONTACT: u32 = 10;
const SCOPE: &str = "The links come from a comparison of the transistors and nets, made for this call. The record of place-layout which instance a \
                     cell was placed for is no part of them. It is shown apart, with what the comparison says about it. Boxes are around channels \
                     and not around whole devices, but that of a placed cell is around everything in it.";

/// Ask about a cell of `chip` and expect this exit code.
fn probe(sandbox: &Sandbox, cell: &str, question: &str, code: i32) -> String {
    run(sandbox, &format!("probe chip {cell} {WORK_PDK} {question}"), code)
}

fn probe_json(sandbox: &Sandbox, cell: &str, question: &str, code: i32) -> Value {
    serde_json::from_str(&probe(sandbox, cell, &format!("{question} --json"), code)).unwrap()
}

/// The inverter in both views, which match.
fn matched() -> Sandbox {
    let sandbox = schematic_of_the_drawn_inverter();
    add_layout(&sandbox, "INV", inverter(), &[]);
    sandbox
}

/// The ID of a rectangle in a layout of the project.
fn id_of(sandbox: &Sandbox, [x0, y0, x1, y1]: [i64; 4]) -> u64 {
    let database = load(sandbox);
    let views = database.cells().flat_map(|cell| database.find_view(cell.id, ViewKind::Layout).unwrap());
    let mut found = views.flat_map(|view| database.view(view).unwrap().shapes.values()).filter(|shape| shape.geometry == rect(x0, y0, x1, y1));
    found.next().unwrap().id.0
}

/// What is left of the drawn inverter without the shapes and labels that lie in one of these areas.
fn inverter_without(areas: &[[i64; 4]]) -> (Shapes, Labels) {
    let (mut shapes, mut labels) = inverter();
    shapes.retain(|&(_, [x0, y0, x1, y1])| !areas.iter().any(|a| x0 >= a[0] && y0 >= a[1] && x1 <= a[2] && y1 <= a[3]));
    labels.retain(|&(_, [x, y], _)| !areas.iter().any(|a| x > a[0] && y > a[1] && x < a[2] && y < a[3]));
    (shapes, labels)
}

#[test]
fn an_instance_leads_to_its_channel_and_the_shapes_that_form_it() {
    let sandbox = matched();
    let revision = load(&sandbox).revision().unwrap().0;
    let ids @ [active, gate] = [[0, 0, 300, 240], [100, -20, 200, 600]].map(|area| id_of(&sandbox, area));
    let text = probe(&sandbox, "INV", "--instance MN", 0);
    has_lines(
        &text,
        &[
            &format!("Instance \"MN\" of cell \"INV\" in library \"work\" at revision {revision}"),
            "Certain: 1 transistor(s) of the layout are this instance and nothing else",
            "Its channels are within (100, 0) to (200, 240) nm",
            "Transistor",
            &format!(
                "  layout: M_100_0 (\"nmos_core\"), channel (100, 0) to (200, 240) nm, formed by shape {active} on active, shape {gate} on gate"
            ),
            "  schematic: MN (\"nmos_core\")",
            "  The comparison: Matched: 2 device(s) and 4 net(s) correspond",
            "  The links: the layout matches the schematic",
            "  Merged: nothing. --merge combines parallel transistors",
            "  Ignored parameters: none",
            SCOPE,
        ],
    );

    let report = probe_json(&sandbox, "INV", "--instance MN", 0);
    let [active, gate] = [(ids[0], 1, "active"), (ids[1], 2, "gate")]
        .map(|(id, layer, name)| json!({ "path": [], "library": "work", "cell": "INV", "id": id, "layer": layer, "layer_name": name }));
    let device = json!({
        "name": "M_100_0",
        "device": "nmos_core",
        "active": { "layer": 1, "layer_name": "active" },
        "gate": { "layer": 2, "layer_name": "gate" },
        "channel_nm": [[100, 0], [200, 240]],
        "channel_shapes": [active, gate],
    });
    let link = json!({
        "certain": true,
        "bulk_compared": true,
        "same_device": true,
        "counts": { "layout": 1, "schematic": 1 },
        "channels": { "layout": 1, "schematic": 1 },
        "layout": [[device]],
        "schematic": [[{ "path": ["MN"], "device": "nmos_core", "channels": 1 }]],
    });
    assert_eq!(report["asked"], json!({ "instance": ["MN"], "bounds_nm": [[100, 0], [200, 240]], "complete": true }));
    assert_eq!((&report["links"], &report["unlinked"]), (&json!([link]), &json!([])));
    assert_eq!((&report["certain"], &report["basis"], &report["comparison"]), (&json!(true), &json!("match"), &json!("matched")));
    assert_eq!((&report["findings"], &report["merge"], &report["left_out"]), (&json!(0), &json!("nothing"), &json!({})));
    assert_eq!(report["parameter_rules"], json!([]));
    assert_eq!((&report["revision"], &report["technology"]["name"]), (&json!(revision), &json!("example")));
    assert_eq!((&report["tool"]["name"], &report["scope"]), (&json!("SiliconCraft native LVS"), &json!(SCOPE)));

    // A question changes nothing, and the same question has the same answer.
    let ask = || probe(&sandbox, "INV", "--instance MP --json", 0);
    assert_eq!(ask(), ask());
    assert_eq!(load(&sandbox).revision().unwrap().0, revision);
}

#[test]
fn a_net_and_a_point_lead_to_the_other_side() {
    let sandbox = matched();
    let text = probe(&sandbox, "INV", "--net OUT", 0);
    has_lines(
        &text,
        &[
            "Certain: this is the only net that it can be",
            "In the schematic it is OUT",
            "  layout: \"OUT\" (net 1), within (200, 0) to (350, 900) nm",
        ],
    );
    let report = probe_json(&sandbox, "INV", "--net OUT", 0);
    let link = json!({
        "outermost": { "path": [], "net": "OUT" },
        "certain": true,
        "counts": { "layout": 1, "schematic": 1 },
        "layout": [{ "name": "OUT", "net": 1, "bounds_nm": [[200, 0], [350, 900]] }],
        "schematic": [{ "path": [], "net": "OUT" }],
    });
    assert_eq!((&report["asked"], &report["link"]), (&json!({ "net": { "path": [], "net": "OUT" } }), &link));

    // On the edge of the channel, where the gate and the drain are.
    let text = probe(&sandbox, "INV", "--at 200,100", 0);
    has_lines(
        &text,
        &[
            "Certain: everything here has one counterpart",
            "Channels here",
            "  M_100_0 (\"nmos_core\"), channel (100, 0) to (200, 240) nm",
            "  schematic: MN (\"nmos_core\")",
            "Net here on active: \"OUT\" (net 1), within (200, 0) to (350, 900) nm",
            "  schematic: OUT",
            "  schematic: IN",
        ],
    );
    let report = probe_json(&sandbox, "INV", "--at 200,100", 0);
    assert_eq!((&report["asked"], &report["channels_here"]), (&json!({ "at_nm": [200, 100] }), &json!(["M_100_0"])));
    assert_eq!(report["links"][0]["schematic"], json!([[{ "path": ["MN"], "device": "nmos_core", "channels": 1 }]]));
    let nets: Vec<_> = report["nets_here"].as_array().unwrap().iter().map(|net| (&net["name"], &net["layers"][0]["layer_name"])).collect();
    assert_eq!(nets, [(&json!("OUT"), &json!("active")), (&json!("IN"), &json!("gate"))]);

    // A negative coordinate is no option. The source reaches to x = 0, and the metal over it too.
    let report = probe_json(&sandbox, "INV", "--at 0,-150", 0);
    assert_eq!((&report["nets_here"][0]["name"], &report["channels_here"]), (&json!("VSS"), &json!([])));
    let text = probe(&sandbox, "INV", "--at -5000,-5000", 2);
    assert!(text.contains("\nNothing: no conductor and no channel is at this point\nThis depends on\n"), "{text}");
}

#[test]
fn a_part_of_an_unfinished_layout_is_found_and_the_rest_is_not_drawn() {
    let sandbox = schematic_of_the_drawn_inverter();
    // Neither the PMOS with its well and supply nor the tap of the substrate.
    add_layout(&sandbox, "INV", inverter_without(&[[-240, 450, 900, 1100], [470, 20, 630, 180]]), &[]);

    let text = probe(&sandbox, "INV", "--instance MN", 2);
    has_lines(
        &text,
        &[
            "Not certain. What follows is as much as is known",
            "Its channels are within (100, 0) to (200, 240) nm",
            "  The bulk was not compared, because the taps in the layout do not say which net it is on",
            "  schematic: MN (\"nmos_core\")",
            "  1 place(s) of the layout that were not understood. lvs lists them. Nothing is certain until there are none",
        ],
    );
    assert!(text.contains("\n  The links: the comparison found no match as a whole. "), "{text}");
    let report = probe_json(&sandbox, "INV", "--instance MN", 2);
    assert_eq!((&report["certain"], &report["basis"], &report["findings"]), (&json!(false), &json!("named_nets"), &json!(1)));
    assert_eq!((&report["links"][0]["certain"], &report["links"][0]["bulk_compared"]), (&json!(false), &json!(false)));

    let text = probe(&sandbox, "INV", "--instance MP", 2);
    has_lines(&text, &["No counterpart", "Without a counterpart", "  MP (\"pmos_low_vt\"): not drawn: the layout has no transistor of its model"]);
    let report = probe_json(&sandbox, "INV", "--instance MP", 2);
    let device = json!({ "path": ["MP"], "device": "pmos_low_vt", "channels": 1 });
    let missing = json!({ "no_counterpart": "none_of_model", "others_of_model": null, "transistor": device });
    assert_eq!((&report["links"], &report["unlinked"]), (&json!([]), &json!([missing])));
    assert_eq!(report["asked"], json!({ "instance": ["MP"], "bounds_nm": null, "complete": false }));

    // A bent gate is not understood, so it can be the one.
    let sandbox = schematic_of_the_drawn_inverter();
    let (mut shapes, labels) = inverter_without(&[[-240, 450, 900, 1100], [470, 20, 630, 180]]);
    let layer = |at: [i64; 4]| shapes.iter().find(|(_, area)| *area == at).unwrap().0;
    let (active, gate) = (layer([0, 0, 300, 240]), layer([100, -20, 200, 600]));
    shapes.extend([(active, [2000, 0, 2300, 240]), (gate, [2100, -20, 2200, 120]), (gate, [2150, 100, 2250, 260])]);
    add_layout(&sandbox, "INV", (shapes, labels), &[]);
    let text = probe(&sandbox, "INV", "--instance MP", 2);
    let unknown = ", or one of the places that were not understood may be this transistor";
    assert!(text.contains("  MP (\"pmos_low_vt\"): undetermined: ") && text.contains(unknown), "{text}");

    // The other way round, the drawn PMOS is extra once the schematic has none.
    let sandbox = matched();
    act(&sandbox, "remove", "INV", &format!("--instance MP {WORK}"), 0);
    let report = probe(&sandbox, "INV", "--at 180,700", 2);
    assert!(report.contains(": extra: the schematic has no transistor of its model\n"), "{report}");
    let report = probe_json(&sandbox, "INV", "--at 180,700", 2);
    assert_eq!(report["unlinked"][0]["no_counterpart"], json!("none_of_model"));
    assert_eq!(report["unlinked"][0]["transistor"]["name"], json!("XM_100_600"));
}

/// The inverter with a second NMOS beside the first, with the same width and on the same nets.
fn inverter_with_two_fingers() -> (Shapes, Labels) {
    let (mut shapes, labels) = inverter();
    // The second finger shares the drain of the first, and its source goes down to the supply.
    shapes.extend([
        (1, [300, 0, 465, 240]),
        (2, [330, -60, 430, 300]),
        (2, [100, -60, 430, -20]),
        (3, [300, -30, 468, 270]),
        (METAL1, [440, -200, 460, 60]),
        (CONTACT, [440, 20, 460, 40]),
    ]);
    (shapes, labels)
}

#[test]
fn two_equal_transistors_are_listed_as_a_group_until_they_are_merged() {
    let sandbox = schematic_of_the_drawn_inverter();
    act(&sandbox, "device", "INV", &format!("M2 nmos_core --at 900,0 --set w=240n --set l=100n {WORK_PDK}"), 0);
    for label in ["OUT M2.d", "IN M2.g", "VSS M2.s", "VSS M2.b"] {
        act(&sandbox, "label", "INV", &format!("{label} {WORK}"), 0);
    }
    add_layout(&sandbox, "INV", inverter_with_two_fingers(), &[]);

    let text = probe(&sandbox, "INV", "--instance MN", 2);
    has_lines(
        &text,
        &[
            "Not certain. What follows is as much as is known",
            "None of these places belongs to it alone, so there is no box around it",
            "Group of 2 in the layout and 2 in the schematic, which the comparison cannot tell apart",
            "  schematic: MN (\"nmos_core\")",
            "  schematic: M2 (\"nmos_core\")",
            "  The links: the layout matches the schematic",
        ],
    );
    assert!(text.contains("\n  layout: M_100_0 (") && text.contains("\n  layout: M_330_0 ("), "{text}");
    let report = probe_json(&sandbox, "INV", "--instance M2", 2);
    assert_eq!((&report["basis"], &report["links"][0]["counts"]), (&json!("match"), &json!({ "layout": 2, "schematic": 2 })));
    // The PMOS is certain all the same, and so is the net that all of them share.
    probe(&sandbox, "INV", "--instance MP", 0);
    probe(&sandbox, "INV", "--net OUT", 0);

    // Merged they are one transistor on each side. That is still not one finger for M2.
    let report = probe_json(&sandbox, "INV", "--instance M2 --merge widths", 2);
    assert_eq!((&report["merge"], &report["links"][0]["counts"]), (&json!("widths"), &json!({ "layout": 1, "schematic": 1 })));
    assert_eq!(report["links"][0]["schematic"][0].as_array().unwrap().len(), 2);
    let text = probe(&sandbox, "INV", "--instance M2 --merge multipliers", 2);
    has_lines(&text, &["  layout: 2 merged into one", "  schematic: 2 merged into one", "    MN (\"nmos_core\")"]);
}

/// The schematic of the inverter with an NMOS of these sizes. The package has a number of fingers and the areas of the
/// diffusion for it.
fn folded(sizes: &str) -> Sandbox {
    let sandbox = Sandbox::new();
    write_documented_package(&sandbox);
    let file = sandbox.0.join(PACKAGE).join("devices.toml");
    let text = fs::read_to_string(&file).unwrap();
    let (list, optional) = (r#"parameters = ["w", "l", "m"]"#, r#"optional_parameters = ["ad", "as", "m", "ng"]"#);
    let counting = text.replacen(list, &format!("{}\n{optional}\nfinger_count = \"ng\"", r#"parameters = ["w", "l", "ad", "as", "m", "ng"]"#), 1);
    assert_ne!(counting, text);
    fs::write(file, counting).unwrap();
    run(&sandbox, &format!("new chip --pdk {PACKAGE}"), 0);
    run(&sandbox, "add-library chip work", 0);
    draw_the_inverter(&sandbox, sizes);
    sandbox
}

/// One instance for two fingers, as the schematics of real processes have it.
#[test]
fn an_instance_with_two_fingers_leads_to_both_and_is_certain_once_they_are_merged() {
    let sandbox = folded("--set w=480n --set l=100n --set ng=2");
    add_layout(&sandbox, "INV", inverter_with_two_fingers(), &[]);
    let text = probe(&sandbox, "INV", "--instance MN", 2);
    has_lines(
        &text,
        &[
            "Not certain. What follows is as much as is known",
            "Its channels are within (100, 0) to (430, 240) nm",
            "Group of 2 in the layout and 1 in the schematic, which the comparison cannot tell apart",
            "  schematic: MN (\"nmos_core\"), 2 channels",
            "  Merged: nothing, so the 1 instance(s) with several fingers cannot match. --merge combines the fingers",
            "  1 instance(s) have the width of several fingers together, and were compared finger by finger",
        ],
    );
    let link = &probe_json(&sandbox, "INV", "--instance MN", 2)["links"][0];
    assert_eq!((&link["counts"], &link["channels"]), (&json!({ "layout": 2, "schematic": 1 }), &json!({ "layout": 2, "schematic": 2 })));

    let text = probe(&sandbox, "INV", "--instance MN --merge multipliers", 0);
    has_lines(
        &text,
        &[
            "Certain: 2 transistor(s) of the layout are this instance and nothing else",
            "Its channels are within (100, 0) to (430, 240) nm",
            "  layout: 2 merged into one",
            "  schematic: MN (\"nmos_core\"), 2 channels",
            "  Merged: parallel transistors that are equal, by their multipliers",
        ],
    );
    // From the second finger back.
    let report = probe_json(&sandbox, "INV", "--at 380,100 --merge multipliers", 0);
    let drawn = json!([[{ "path": ["MN"], "device": "nmos_core", "channels": 2 }]]);
    assert_eq!((&report["channels_here"], &report["links"][0]["schematic"]), (&json!(["M_330_0"]), &drawn));
    let report = probe_json(&sandbox, "INV", "--instance MN --merge widths", 0);
    assert_eq!(report["links"][0]["channels"], json!({ "layout": 2, "schematic": null }));
    // Two other fingers with the same width in all would be certain too, so nothing may read as if each was compared.
    let text = probe(&sandbox, "INV", "--instance MN --merge widths", 0);
    has_lines(
        &text,
        &[
            "  Merged: parallel transistors by their widths, so nothing is said about the number of fingers or the width of one of them",
            "  1 instance(s) have the width of several fingers together, and were compared by that width",
        ],
    );
    assert!(!text.contains("finger by finger"), "{text}");
}

/// Merged, a single finger stands against the instance as one device against one.
#[test]
fn a_finger_that_is_not_drawn_is_counted_as_missing() {
    let sandbox = folded("--set w=480n --set l=100n --set ng=2");
    add_layout(&sandbox, "INV", inverter(), &[]);
    let part = "The channels that belong to it alone are within (100, 0) to (200, 240) nm. It is not known that these are all";
    for (merge, line) in [
        ("", "  The layout has 1 channel(s) here, and the schematic asks for 2"),
        ("--merge multipliers", "  The layout has 1 channel(s) here, and the schematic asks for 2"),
        ("--merge widths", "  How many channels the schematic asks for here is not known, so some can be missing or extra"),
    ] {
        let text = probe(&sandbox, "INV", format!("--instance MN {merge}").trim_end(), 2);
        has_lines(&text, &["Transistor", part, line]);
        let report = probe_json(&sandbox, "INV", format!("--instance MN {merge}").trim_end(), 2);
        assert_eq!((&report["asked"]["complete"], &report["basis"]), (&json!(false), &json!("connections")));
    }
    // The other transistor has all of its channels, whatever is wrong with this one.
    has_lines(&probe(&sandbox, "INV", "--instance MP --merge multipliers", 2), &["Its channels are within (100, 600) to (250, 900) nm"]);
}

/// Two transistors that differ only in their drains, which have no label. Of their four fingers one is on the wrong drain.
#[test]
fn a_finger_on_another_net_is_no_reason_to_call_an_instance_complete() {
    let sandbox = folded("--set w=480n --set l=100n --set ng=2");
    act(&sandbox, "create", "PAIR", WORK_PDK, 0);
    for (name, at) in [("M1", "0,0"), ("M2", "900,0")] {
        act(&sandbox, "device", "PAIR", &format!("{name} nmos_core --at {at} --set w=480n --set l=100n --set ng=2 {WORK_PDK}"), 0);
        for label in [format!("drain{name} {name}.d"), format!("IN {name}.g"), format!("VSS {name}.s"), format!("VSS {name}.b")] {
            act(&sandbox, "label", "PAIR", &format!("{label} {WORK}"), 0);
        }
    }
    // Fingers from left to right, the first three on one drain and the last one on the other. A tap is on the right.
    let mut shapes = vec![(1, [0, 0, 1000, 240]), (3, [-30, -30, 1030, 270]), (2, [120, 290, 880, 330])];
    shapes.extend([120, 340, 560, 780].map(|x| (2, [x, -20, x + 100, 330])));
    shapes.extend([(1, [1100, 50, 1200, 150]), (4, [1070, 20, 1230, 180])]);
    shapes.extend([(METAL1, [200, -200, 1200, -100]), (METAL1, [40, 400, 520, 440])]);
    for (x, metal, cut) in [(260, [-200, 60], 20), (700, [-200, 60], 20), (1130, [-200, 100], 60), (40, [100, 440], 110), (480, [100, 440], 110)] {
        shapes.extend([(METAL1, [x, metal[0], x + 40, metal[1]]), (CONTACT, [x + 10, cut, x + 30, cut + 20])]);
    }
    shapes.extend([(METAL1, [920, 100, 960, 440]), (CONTACT, [930, 110, 950, 130])]);
    add_layout(&sandbox, "PAIR", (shapes, vec![(METAL1, [500, -150], "VSS"), (2, [300, 310], "IN")]), &[]);

    let line = "  Both sides have 4 channels here, and not each member as many. So some can be missing and others extra";
    for block in ["M1", "M2"] {
        has_lines(&probe(&sandbox, "PAIR", &format!("--instance {block} --merge multipliers"), 2), &[line]);
        let report = probe_json(&sandbox, "PAIR", &format!("--instance {block} --merge multipliers"), 2);
        assert_eq!((&report["asked"]["complete"], &report["basis"]), (&json!(false), &json!("connections")));
        assert_eq!(report["links"][0]["channels"], json!({ "layout": 4, "schematic": 4 }));
    }
}

#[test]
fn probe_ignores_the_parameters_that_lvs_ignores_and_names_them() {
    let sandbox = folded("--set w=480n --set l=100n --set ng=2 --set ad=1p --set as=2p");
    add_layout(&sandbox, "INV", inverter_with_two_fingers(), &[]);
    // The areas are those of both fingers together.
    let refusal = probe(&sandbox, "INV", "--instance MN --merge multipliers", 1);
    assert!(refusal.contains("\"MN\" has ng=2, and its ad at the drain or the source") && refusal.contains("ignore ad"), "{refusal}");
    let text = probe(&sandbox, "INV", "--instance MN --merge multipliers --ignore ad", 0);
    has_lines(&text, &["Certain: 2 transistor(s) of the layout are this instance and nothing else", "  Ignored parameters: M ad and as"]);
    let report = probe_json(&sandbox, "INV", "--instance MN --merge multipliers --ignore AS", 0);
    let rule = json!({ "element": "M", "parameter": "AS", "other_end": "ad", "ignored": true, "tolerance_ppm": null });
    assert_eq!(report["parameter_rules"], json!([rule]));
    for (parameter, reason) in [
        ("NG", "cli::probe refused invalid input: --ignore \"NG\" would leave out the number of gate fingers of \"nmos_core\""),
        ("w", "would leave out the size or the number of transistors"),
        ("ad --ignore AD", "is given more than once"),
    ] {
        let refusal = probe(&sandbox, "INV", &format!("--instance MN --ignore {parameter}"), 1);
        assert!(refusal.contains(reason), "{refusal}");
    }
}

/// The connections lead to a transistor of another model. The two do not share one, and the answer must not say so.
#[test]
fn another_model_is_found_by_its_connections_and_named_as_another_device() {
    let sandbox = project();
    act(&sandbox, "create", "INV", WORK_PDK, 0);
    act(&sandbox, "device", "INV", &format!("MN pmos_low_vt --at 0,0 --set w=240n --set l=100n {WORK_PDK}"), 0);
    act(&sandbox, "device", "INV", &format!("MP pmos_low_vt --at 900,0 --set w=300n --set l=150n {WORK_PDK}"), 0);
    for port in ["IN input MN.g", "OUT output MN.d", "VDD supply MP.s", "VSS ground MN.s"] {
        act(&sandbox, "port", "INV", &format!("{port} {WORK}"), 0);
    }
    for label in ["VSS MN.b", "OUT MP.d", "IN MP.g", "VDD MP.b"] {
        act(&sandbox, "label", "INV", &format!("{label} {WORK}"), 0);
    }
    add_layout(&sandbox, "INV", inverter(), &[]);
    let text = probe(&sandbox, "INV", "--instance MN", 2);
    has_lines(
        &text,
        &[
            "Transistor",
            "  The two sides can be different devices of the PDK. The comparison does not tell them apart",
            "  schematic: MN (\"pmos_low_vt\")",
        ],
    );
    assert!(text.contains("\n  layout: M_100_0 (\"nmos_core\")") && !text.contains("one model"), "{text}");
    let report = probe_json(&sandbox, "INV", "--instance MN", 2);
    assert_eq!((&report["basis"], &report["links"][0]["same_device"]), (&json!("connections"), &json!(false)));
    let report = probe_json(&sandbox, "INV", "--instance MP", 2);
    assert_eq!((&report["basis"], &report["links"][0]["same_device"]), (&json!("connections"), &json!(true)));
}

/// Two inverters in a row, as two placed cells in both views. The nets between them have names of one level only.
#[test]
fn a_block_is_found_through_the_hierarchy() {
    let sandbox = matched();
    act(&sandbox, "symbol", "INV", WORK, 0);
    act(&sandbox, "create", "BUF", WORK_PDK, 0);
    act(&sandbox, "place", "BUF", &format!("X1 INV --at 0,0 {WORK}"), 0);
    act(&sandbox, "place", "BUF", &format!("X2 INV --at 1000,0 {WORK}"), 0);
    for wire in ["X1.OUT X2.IN", "X1.VDD X2.VDD", "X1.VSS X2.VSS"] {
        act(&sandbox, "wire", "BUF", &format!("{wire} {WORK}"), 0);
    }
    for port in ["A input X1.IN", "Y output X2.OUT", "VDD supply X1.VDD", "VSS ground X1.VSS"] {
        act(&sandbox, "port", "BUF", &format!("{port} {WORK}"), 0);
    }
    let shapes = vec![
        // From the output of the first inverter to the gate of the second.
        (METAL1, [240, 380, 2180, 420]),
        (CONTACT, [2140, 390, 2160, 410]),
        (METAL1, [0, -200, 2900, -100]),
        (METAL1, [0, 1000, 2900, 1060]),
    ];
    let labels = vec![(METAL1, [300, -150], "VSS"), (METAL1, [300, 1030], "VDD"), (2, [150, 500], "A"), (METAL1, [2270, 500], "Y")];
    let at = |x| Transform { offset: Point { x, y: 0 }, ..Transform::default() };
    add_layout(&sandbox, "BUF", (shapes, labels), &[("left", "INV", at(0)), ("right", "INV", at(2000))]);

    let text = probe(&sandbox, "BUF", "--instance X2/MN", 0);
    let [active, gate] = [[0, 0, 300, 240], [100, -20, 200, 600]].map(|area| id_of(&sandbox, area));
    let shapes = format!("right/shape {active} of cell \"INV\" on active, right/shape {gate} of cell \"INV\" on gate");
    let line = format!("  layout: M_2100_0 (\"nmos_core\"), channel (2100, 0) to (2200, 240) nm, formed by {shapes}");
    has_lines(&text, &["  schematic: X2/MN (\"nmos_core\")", &line]);
    let block = probe_json(&sandbox, "BUF", "--instance X1", 0);
    assert_eq!(block["asked"], json!({ "instance": ["X1"], "bounds_nm": [[100, 0], [250, 900]], "complete": true }));
    assert_eq!(block["links"].as_array().unwrap().len(), 2);

    // The output of the first is the input of the second, and a net of the cell around both.
    let nets = ["X1/OUT", "X2/IN"].map(|net| probe_json(&sandbox, "BUF", &format!("--net {net}"), 0)["link"].clone());
    assert_eq!(nets[0], nets[1]);
    assert_eq!((&nets[0]["outermost"]["path"], &nets[0]["layout"][0]["bounds_nm"]), (&json!([]), &json!([[200, -20], [2250, 920]])));

    let report = probe_json(&sandbox, "BUF", "--at 2150,100", 0);
    assert_eq!(report["links"][0]["schematic"], json!([[{ "path": ["X2", "MN"], "device": "nmos_core", "channels": 1 }]]));
    assert_eq!(report["links"][0]["layout"][0][0]["channel_shapes"][0]["path"], json!([{ "instance": "right" }]));

    let refusal = probe(&sandbox, "BUF", "--instance X2/M9", 1);
    assert!(refusal.contains("M9"), "{refusal}");
    let refusal = probe(&sandbox, "BUF", "--net X3/IN", 1);
    assert!(refusal.contains("X3"), "{refusal}");
    let refusal = probe(&sandbox, "BUF", "--net X1/NONE", 1);
    assert!(refusal.contains("NONE"), "{refusal}");
}

/// No net of a schematic can be called gnd, so a supply with that label has another name on the other side.
#[test]
fn a_supply_that_the_layout_calls_gnd_is_found_by_its_connections() {
    for (labels, shown) in [(["gnd", "0"], "gnd"), (["0", "0"], "0"), (["0", "GND"], "GND")] {
        let sandbox = schematic_of_the_drawn_inverter();
        let (shapes, mut drawn) = inverter();
        drawn.retain(|(.., text)| *text != "VSS");
        drawn.extend(labels.iter().zip([300, 700]).map(|(&text, x)| (METAL1, [x, -150], text)));
        add_layout(&sandbox, "INV", (shapes, drawn), &[]);

        let text = probe(&sandbox, "INV", "--net VSS", 2);
        let layout = format!("  layout: {shown:?} (net 0), within (0, -200) to (900, 240) nm");
        has_lines(&text, &["Not certain. What follows is as much as is known", "In the schematic it is VSS", &layout]);
        assert!(!text.contains("were not understood"), "two labels on one net are no finding: {text}");
        let report = probe_json(&sandbox, "INV", "--at 300,-150", 2);
        let [ground] = &report["nets_here"].as_array().unwrap()[..] else { panic!("{report}") };
        assert_eq!((&ground["name"], &report["basis"], &report["findings"]), (&json!(shown), &json!("except_ports"), &json!(0)));
        assert_eq!(ground["schematic"], json!([{ "path": [], "net": "VSS" }]));
        for name in ["gnd", "0"] {
            let refusal = probe(&sandbox, "INV", &format!("--net {name}"), 1);
            assert!(refusal.contains(&format!("there is no net {name:?}")), "{refusal}");
        }
    }
}

/// The layout declares a port that nothing is drawn for.
#[test]
fn a_layout_port_without_a_net_is_shown_as_one() {
    let sandbox = schematic_of_the_drawn_inverter();
    run(&sandbox, &format!("schematic wire chip INV 9000,9000 9400,9000 {WORK}"), 0);
    run(&sandbox, &format!("schematic port chip INV EN input 9000,9000 {WORK}"), 0);
    add_layout(&sandbox, "INV", inverter(), &[]);
    let mut database = load(&sandbox);
    let layout = database.cells().find_map(|cell| database.find_view(cell.id, ViewKind::Layout).unwrap()).unwrap();
    for name in ["IN", "OUT", "VDD", "VSS", "EN"] {
        let net = database.create_net(layout, name).unwrap();
        database.create_port(layout, name, net, PortDirection::InOut).unwrap();
    }
    siliconcraft_storage::save(&sandbox.0.join("chip"), &database).unwrap();

    let text = probe(&sandbox, "INV", "--net EN", 2);
    has_lines(&text, &["In the schematic it is EN", "  layout: \"EN\", a port of the layout that is on no net of its own"]);
    let report = probe_json(&sandbox, "INV", "--net EN", 2);
    assert_eq!(report["link"]["layout"], json!([{ "name": "EN", "net": null, "bounds_nm": null, "no_place": "port_without_net" }]));
    assert_eq!((&report["basis"], &report["certain"], &report["findings"]), (&json!("match"), &json!(false), &json!(1)));
}

/// The bulk of the NMOS has a net of its own in the schematic, and the substrate has no tap.
#[test]
fn a_bulk_that_no_tap_decides_is_told_from_a_port_without_a_net() {
    let sandbox = project();
    act(&sandbox, "create", "INV", WORK_PDK, 0);
    act(&sandbox, "device", "INV", &format!("MN nmos_core --at 0,0 --set w=240n --set l=100n {WORK_PDK}"), 0);
    act(&sandbox, "device", "INV", &format!("MP pmos_low_vt --at 900,0 --set w=300n --set l=150n {WORK_PDK}"), 0);
    for port in ["IN input MN.g", "OUT output MN.d", "VDD supply MP.s", "VSS ground MN.s"] {
        act(&sandbox, "port", "INV", &format!("{port} {WORK}"), 0);
    }
    for label in ["BULK MN.b", "OUT MP.d", "IN MP.g", "VDD MP.b"] {
        act(&sandbox, "label", "INV", &format!("{label} {WORK}"), 0);
    }
    add_layout(&sandbox, "INV", inverter_without(&[[470, 20, 630, 180]]), &[]);
    let text = probe(&sandbox, "INV", "--net BULK", 2);
    let line = "  layout: \"_substrate\", a well or the substrate whose taps do not say which net it is on";
    has_lines(&text, &["In the schematic it is BULK", line]);
    let report = probe_json(&sandbox, "INV", "--net BULK", 2);
    let substrate = json!([{ "name": "_substrate", "net": null, "bounds_nm": null, "no_place": "undecided_bulk" }]);
    assert_eq!((&report["link"]["layout"], &report["findings"]), (&substrate, &json!(1)));
}

/// Links can rest on such names, so the answer says where they come from.
#[test]
fn an_answer_says_which_names_come_from_another_layer() {
    let sandbox = schematic_of_the_drawn_inverter();
    add_layout(&sandbox, "INV", inverter_on_the_label_layer(), &[]);
    let names = "  Net names from labels on metal1_label for metal1: \"IN\", \"OUT\", \"VDD\", \"VSS\"";
    has_lines(&probe(&sandbox, "INV", "--instance MN", 0), &[names]);
    let report = probe_json(&sandbox, "INV", "--instance MN", 0);
    let layer = json!({
        "layer": 15, "layer_name": "metal1_label", "conductor": 11, "conductor_name": "metal1", "names": ["IN", "OUT", "VDD", "VSS"],
    });
    assert_eq!(report["names_from_other_layers"], json!([layer]));
    assert_eq!(probe_json(&matched(), "INV", "--instance MN", 0).get("names_from_other_layers"), None);
}

/// A comparison can take long, and its own refusal would hide the wrong name.
#[test]
fn a_net_that_is_not_there_is_refused_before_the_comparison_and_with_its_place() {
    let sandbox = matched();
    act(&sandbox, "symbol", "INV", WORK, 0);
    act(&sandbox, "create", "TOP", WORK_PDK, 0);
    act(&sandbox, "place", "TOP", &format!("X1 INV --at 0,0 {WORK}"), 0);
    add_layout(&sandbox, "TOP", (vec![], vec![]), &[]);
    // A device without a length stops the netlist, and so every comparison.
    act(&sandbox, "device", "TOP", &format!("M1 nmos_core --at 3000,0 --set w=1u {WORK_PDK}"), 0);
    for (net, expected) in [
        ("NONE", "there is no net \"NONE\" in the schematic"),
        ("gnd", "there is no net \"gnd\" in the schematic"),
        ("X1/out", "there is no net \"out\" in \"X1\""),
        ("X1/MN/d", "\"X1/MN\" has no schematic, so \"d\" is not in it"),
    ] {
        let refusal = probe(&sandbox, "TOP", &format!("--net {net}"), 1);
        assert!(refusal.contains(expected) && !refusal.contains("InstanceId"), "{net}: {refusal}");
    }
    let refusal = probe(&sandbox, "TOP", "--net X1/OUT", 1);
    assert!(refusal.contains("\"M1\"") && refusal.contains("\"l\""), "{refusal}");

    // No command gives a net two names, but a project can have them. Each is there, and what is wrong is told.
    let mut database = load(&sandbox);
    let views: Vec<_> = database.cells().flat_map(|cell| database.find_view(cell.id, ViewKind::Schematic).unwrap()).collect();
    let labels = views.iter().flat_map(|&view| database.view(view).unwrap().shapes.values().map(move |shape| (view, shape.clone())));
    let (view, layer, at) = labels
        .filter_map(|(view, shape)| if let Geometry::Label { at, text } = shape.geometry { Some((view, shape.layer, at, text)) } else { None })
        .find_map(|(view, layer, at, text)| (&*text == "OUT").then_some((view, layer, at)))
        .unwrap();
    database.insert_shape(view, layer, Geometry::Label { at, text: "ONE".into() }).unwrap();
    siliconcraft_storage::save(&sandbox.0.join("chip"), &database).unwrap();
    for name in ["ONE", "OUT"] {
        let refusal = probe(&sandbox, "INV", &format!("--net {name}"), 1);
        assert!(refusal.contains("one net has 2 names"), "{refusal}");
    }
}

#[test]
fn a_question_without_a_layout_or_with_wrong_options_is_refused() {
    let sandbox = schematic_of_the_drawn_inverter();
    let refusal = probe(&sandbox, "INV", "--instance MN", 1);
    assert!(refusal.contains("nothing is drawn yet: cell \"INV\" has no layout"), "{refusal}");
    for (question, reason) in [
        ("", "one of --instance, --net and --at is required"),
        ("--instance MN --net OUT", "only one of --instance, --net and --at can be given"),
        ("--at 1,2 --at 1,2", "only one of --instance, --net and --at can be given"),
        ("--at 1", "--at \"1\" must be <x>,<y> in whole nanometres"),
        ("--instance X1//MN", "must be names with a slash between them"),
        ("--instance", "--instance requires a value"),
        ("--instance MN --merge fingers", "--merge"),
        ("--instance MN --top INV", "unexpected option \"--top\""),
    ] {
        let refusal = run(&sandbox, format!("probe chip INV {WORK_PDK} {question}").trim_end(), 1);
        assert!(refusal.contains(reason), "{question}: {refusal}");
    }
    for (command, reason) in [
        ("probe chip", "a cell name is required"),
        ("probe chip INV", "--library is required"),
        ("probe chip INV --library work", "--pdk is required"),
        ("nets chip INV --library work --at 1,2", "unexpected option \"--at\""),
        ("probe chip NONE --library work --pdk pdks/example/1.0.0 --at 1,2", "NONE"),
    ] {
        let refusal = run(&sandbox, command, 1);
        assert!(refusal.contains(reason), "{command}: {refusal}");
    }
}
