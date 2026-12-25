//! Names and pins on the pin and label layers of a conductor, with the package of docs/pdk-package-format.md, and that
//! the tools say the same about a layout as the CLI does.

use std::collections::BTreeSet;
use std::process::{Command, ExitCode};
use std::time::{Duration, Instant};

use proptest::prelude::*;
use siliconcraft_database::PortDirection;
use siliconcraft_netlist::net_key;

use super::schematics::{OTHER, SHAPES};
use super::*;

const IMPLANT: u32 = 3;
const CONTACT: u32 = 10;
const METAL1: u32 = 11;
const METAL1_PIN: u32 = 14;
const METAL1_LABEL: u32 = 15;

/// Leaves out which conductor the pin and label layers belong to.
const UNLINKED: [(&str, &str); 1] = [("conductor = 11\n", "")];

/// The layer of a rectangle and its lower left and upper right corner.
type Drawn = (u32, [i64; 4]);
type Label<'a> = (u32, [i64; 2], &'a str);

/// A project with a layout of the cell `TOP`, and the instance `X1` of the cell `PART` in it if that has shapes or labels.
fn project(changes: &[(&str, &str)], shapes: &[Drawn], labels: &[Label], part: (&[Drawn], &[Label])) -> (Scratch, Database, ViewId) {
    let (scratch, library) = Scratch::documented_with(changes);
    let mut database = scratch.saved();
    let mut draw = |name: &str, shapes: &[Drawn], labels: &[Label]| {
        let cell = database.create_cell(library, name).unwrap();
        let view = database.add_view(cell, ViewKind::Layout).unwrap();
        for &(layer, [x0, y0, x1, y1]) in shapes {
            database.insert_shape(view, LayerId(layer), rect(x0, y0, x1, y1)).unwrap();
        }
        for &(layer, [x, y], text) in labels {
            database.insert_shape(view, LayerId(layer), Geometry::Label { at: p(x, y), text: text.into() }).unwrap();
        }
        (cell, view)
    };
    let (_, view) = draw("TOP", shapes, labels);
    if !(part.0.is_empty() && part.1.is_empty()) {
        let (part, _) = draw("PART", part.0, part.1);
        let array = ArraySpec { columns: 2, rows: 1, column_pitch: p(1000, 0), row_pitch: p(0, 1000) };
        database.place_array_instance(view, part, "X1", Transform { offset: p(5000, 0), ..Transform::default() }, array).unwrap();
    }
    scratch.save(&database);
    (scratch, database, view)
}

fn alone(changes: &[(&str, &str)], shapes: &[Drawn], labels: &[Label]) -> (Scratch, Database, ViewId) {
    project(changes, shapes, labels, (&[], &[]))
}

/// The layout of the inverter with metal on its gate, and every name on the label layer of the metal.
fn inverter() -> (Vec<Drawn>, Vec<Label<'static>>) {
    let mut shapes = SHAPES.to_vec();
    shapes.extend([(CONTACT, [155, 1290, 175, 1310]), (METAL1, [140, 1275, 190, 1325])]);
    // The metal of the output has an arm to the gate in that layout, which is not wanted here.
    shapes.retain(|shape| *shape != (METAL1, [330, 1280, 500, 1320]));
    let labels = [([300, -150], "VSS"), ([300, 3730], "VDD"), ([300, 1300], "Y"), ([165, 1300], "A")];
    (shapes, labels.map(|(at, name)| (METAL1_LABEL, at, name)).to_vec())
}

impl Client {
    fn nets(&self, view: ViewId) -> Value {
        self.call("verification.extract_nets", json!({"view_id": view.0}))
    }

    fn net_list(&self, view: ViewId) -> Vec<Value> {
        pages(self, "verification.extract_nets", &json!({"view_id": view.0, "show": "nets"}), "nets").concat()
    }

    /// The comparison with the inverter of [`OTHER`].
    fn lvs(&self, view: ViewId) -> Value {
        self.call("verification.run_lvs", with_other(view))
    }
}

fn with_other(view: ViewId) -> Value {
    json!({"view_id": view.0, "netlist": OTHER.replace("gnd!", "vss"), "top": "inverter"})
}

fn keys(value: &Value) -> BTreeSet<&str> {
    value.as_object().unwrap().keys().map(String::as_str).collect()
}

fn list(value: &Value) -> &[Value] {
    value.as_array().map(Vec::as_slice).unwrap_or_default()
}

#[test]
fn a_pin_off_its_conductor_is_a_loose_end_with_its_box_and_the_first_gap() {
    let metal = [(METAL1, [0, 0, 100, 100]), (METAL1, [0, 200, 100, 300]), (METAL1_PIN, [20, 0, 100, 60])];
    let names = [(METAL1_LABEL, [10, 10], "A"), (METAL1_LABEL, [10, 210], "B")];
    let (scratch, mut database, view) = alone(&[], &metal, &names);
    let answer = scratch.serve(Permission::ReadOnly).nets(view);
    assert_eq!((&answer["status"], &answer["pin_off_conductor_count"]), (&json!("nothing_found"), &json!(0)), "the pin was checked");
    assert_eq!(answer["problems"], json!([]));

    // The pin joins the two shapes of metal only if it is read as metal, which it is not.
    let off = database.insert_shape(view, LayerId(METAL1_PIN), rect(50, 20, 120, 250)).unwrap();
    scratch.save(&database);
    let client = scratch.serve(Permission::ReadOnly);
    let answer = client.nets(view);
    assert_eq!((&answer["status"], &answer["pin_off_conductor_count"], &answer["net_count"]), (&json!("found"), &json!(1), &json!(2)));
    let bounds = json!({"min_nm": [50, 20], "max_nm": [120, 250]});
    let shape = json!({"shape_id": off.0, "layer_id": METAL1_PIN, "bounds": bounds});
    let pin = json!({"problem": "pin_off_conductor", "conductor_layer_id": METAL1, "first_gap_nm": [100, 20], "shape": shape});
    assert_eq!(answer["problems"], json!([pin]));
    assert!(answer["scope"].as_str().unwrap().contains("draw them on the conductor's layer as well"), "{answer}");
    let status = client.call("verification.get_status", json!({"view_id": view.0}))["checks"][1].clone();
    assert_eq!((&status["status"], &status["pin_off_conductor_count"]), (&json!("found"), &json!(1)));
}

#[test]
fn a_pin_in_a_placed_cell_is_found_where_it_is_placed() {
    let part = [(METAL1, [0, 0, 100, 100]), (METAL1_PIN, [0, 0, 100, 101])];
    // The second element of the array has its metal from the cell above.
    let (scratch, _, view) = project(&[], &[(METAL1, [6000, 100, 6100, 200])], &[], (&part, &[]));
    let answer = scratch.serve(Permission::ReadOnly).nets(view);
    assert_eq!(answer["pin_off_conductor_count"], 1, "{answer}");
    let pin = &answer["problems"][0];
    let inside = &pin["shape"]["inside"][0];
    assert_eq!((&inside["name"], &inside["column"], &inside["row"]), (&json!("X1"), &json!(0), &json!(0)));
    assert_eq!((&pin["shape"]["bounds"], &pin["first_gap_nm"]), (&json!({"min_nm": [5000, 0], "max_nm": [5100, 101]}), &json!([5000, 100])));
}

/// Such coordinates are text, because a client could round the numbers.
#[test]
fn pins_at_the_ends_of_the_coordinate_range_are_exact() {
    let (low, high) = (i64::MIN, i64::MAX);
    let shapes = [(METAL1, [low, low, high, high - 1]), (METAL1_PIN, [high - 1, low, high, high]), (METAL1_PIN, [low, low, low + 1, low + 1])];
    let (scratch, _, view) = alone(&[], &shapes, &[]);
    let answer = scratch.serve(Permission::ReadOnly).nets(view);
    let [low, high, beside] = [low, high, high - 1].map(|value| value.to_string());
    assert_eq!(answer["problems"].as_array().unwrap().len(), 1, "{answer}");
    let pin = &answer["problems"][0];
    assert_eq!(pin["shape"]["bounds"], json!({"min_nm": [beside, low], "max_nm": [high, high]}));
    assert_eq!(pin["first_gap_nm"], json!([beside, beside]));
}

#[test]
fn a_name_that_only_a_label_layer_gives_is_shown_with_the_layer() {
    // A and B are shorted. B is on two nets, and only on the first a label on the metal itself says so.
    let metal = [(METAL1, [0, 0, 100, 100]), (METAL1, [0, 200, 100, 300]), (METAL1, [100, 300, 200, 400])];
    let labels = [
        (METAL1_LABEL, [10, 10], "A"),
        (METAL1_PIN, [20, 10], "A"),
        (METAL1, [30, 10], "B"),
        (METAL1_LABEL, [40, 10], "B"),
        (METAL1_LABEL, [10, 210], "B"),
        (METAL1_LABEL, [900, 900], "far"),
        (METAL1_LABEL, [100, 300], "between"),
        (METAL1, [800, 800], "own"),
    ];
    let (scratch, _, view) = alone(&[], &metal, &labels);
    let client = scratch.serve(Permission::ReadOnly);
    let from = |name: &str, layers: &[u32]| json!({"name": name, "layer_ids": layers});
    let nets: Vec<_> = client.net_list(view).iter().map(|net| (net["names"].clone(), net.get("names_from_other_layers").cloned())).collect();
    let a = json!([from("A", &[METAL1_PIN, METAL1_LABEL])]);
    assert_eq!(nets, [(json!(["A", "B"]), Some(a.clone())), (json!(["B"]), Some(json!([from("B", &[METAL1_LABEL])]))), (json!([]), None)]);

    let answer = client.nets(view);
    let problem = |key: &str, value: &str| list(&answer["problems"]).iter().find(|problem| problem[key] == value).unwrap();
    let short = problem("problem", "short");
    assert_eq!((&short["names"], &short["names_from_other_layers"]), (&json!(["A", "B"]), &a));
    let pieces = json!([{"net": 0, "label_at_nm": [30, 10]}, {"net": 1, "label_at_nm": [10, 210], "name_from_other_layer_ids": [METAL1_LABEL]}]);
    assert_eq!(problem("problem", "open")["pieces"], pieces);
    // A label on no net says which conductor it looked for, unless that is on its own layer.
    let far = problem("text", "far");
    assert_eq!(
        (&far["reason"], &far["conductor_layer_id"], &far["shape"]["layer_id"]),
        (&json!("no_conductor"), &json!(METAL1), &json!(METAL1_LABEL))
    );
    let between = problem("text", "between");
    assert_eq!((&between["reason"], &between["nets"], &between["conductor_layer_id"]), (&json!("between_nets"), &json!([1, 2]), &json!(METAL1)));
    assert_eq!(problem("text", "own").get("conductor_layer_id"), None);
    assert_eq!(answer.get("layers_without_conductor"), None, "both layers have one");
}

/// The members of an answer about a layout before a layer could be linked to a conductor.
const NETS: [&str; 21] = [
    "dangling_cut_count",
    "label_on_no_net_count",
    "labels_in_placed_cells",
    "named_net_count",
    "names",
    "names_in_several_places",
    "net_count",
    "open_count",
    "opens_checked",
    "pdk_name",
    "pdk_sha256",
    "pdk_version",
    "problems",
    "revision",
    "scope",
    "shape_without_area_count",
    "short_count",
    "shorts_checked",
    "status",
    "tool",
    "tool_version",
];

#[test]
fn labels_on_a_layer_without_a_conductor_say_what_to_declare() {
    let metal = [(METAL1, [0, 0, 100, 100]), (METAL1_PIN, [50, 50, 500, 500])];
    let labels = [(METAL1_LABEL, [10, 10], "A"), (METAL1_LABEL, [20, 10], "B"), (IMPLANT, [0, 0], "implant"), (METAL1, [30, 10], "C")];
    let (scratch, _, view) = project(&UNLINKED, &metal, &labels, (&[], &[(METAL1_PIN, [0, 0], "below")]));
    let client = scratch.serve(Permission::ReadOnly);
    let answer = client.nets(view);
    let mut members = BTreeSet::from(NETS);
    members.extend(["view_id", "layers_without_conductor"]);
    assert_eq!(keys(&answer), members, "nothing says where the pin belongs, so it was not checked");
    let without = &answer["layers_without_conductor"];
    let layer = |id: u32, name: &str| json!({"layer_id": id, "name": name});
    let layers = json!([layer(METAL1_PIN, "metal1_pin"), layer(METAL1_LABEL, "metal1_label")]);
    assert_eq!(without["layers"], layers, "an implant is not for labels");
    assert!(without["meaning"].as_str().unwrap().contains("set conductor for it in layers.toml"), "{without}");
    for label in list(&answer["problems"]) {
        assert_eq!((&label["reason"], label.get("conductor_layer_id")), (&json!("layer_not_conducting"), None));
    }
    assert_eq!(answer["label_on_no_net_count"], 5);

    // In a comparison, the labels of placed cells would name nothing with a conductor either.
    let compared = client.lvs(view);
    let not = &compared["not_covered"];
    assert_eq!(not["layers_without_conductor"], json!({"layers": [layer(METAL1_LABEL, "metal1_label")], "meaning": without["meaning"]}));
    assert_eq!((&not["label_on_other_layers_count"], &not["label_in_placed_cells_count"]), (&json!(3), &json!(2)));
    assert_eq!(compared.get("names_from_other_layers"), None);
}

/// A package can link the label layer and not the pin layer. Then the count of pins off their conductor is 0 for a pin
/// that is on no metal, so the answer has to say that such a pin was not compared with any.
#[test]
fn a_count_of_pins_says_that_it_leaves_out_those_on_layers_without_a_conductor() {
    let unlinked_pins = [("purpose = \"pin\"\nconducting = false\nconductor = 11\n", "purpose = \"pin\"\nconducting = false\n")];
    let metal = [(METAL1, [0, 0, 100, 100]), (METAL1, [0, 200, 100, 300]), (METAL1_PIN, [5000, 5000, 5100, 5100])];
    let (scratch, _, view) = alone(&unlinked_pins, &metal, &[(METAL1_LABEL, [10, 10], "A"), (METAL1_LABEL, [10, 210], "B")]);
    let answer = scratch.serve(Permission::ReadOnly).nets(view);
    assert_eq!((&answer["status"], &answer["pin_off_conductor_count"]), (&json!("nothing_found"), &json!(0)));
    assert!(
        answer["scope"].as_str().unwrap().contains("Shapes on a pin or label layer that neither conducts nor has a conductor are not checked."),
        "{answer}"
    );
}

/// Without a linked layer an answer has no count of pins, so what the tool says about itself has to tell why.
#[test]
fn the_tool_says_that_pins_need_a_conductor_to_be_checked() {
    let metal = [(METAL1, [0, 0, 100, 100]), (METAL1, [0, 200, 100, 300]), (METAL1_PIN, [5000, 5000, 5100, 5100])];
    let (scratch, _, view) = alone(&UNLINKED, &metal, &[(METAL1, [10, 10], "A"), (METAL1, [10, 210], "B")]);
    let answer = scratch.serve(Permission::ReadOnly).nets(view);
    assert_eq!((&answer["status"], answer.get("pin_off_conductor_count")), (&json!("nothing_found"), None));
    let tool = all().find(|tool| tool.name == "verification.extract_nets").unwrap();
    assert!(tool.description.contains("the conductor that the PDK gives its layer is a loose end. Without one it is not checked."));
}

/// A small design can place a million labels on one net. They give it no name, so they are not read again for every open.
#[test]
fn a_page_of_opens_takes_little_longer_however_many_labels_are_in_placed_cells() {
    /// The fastest answer about a hundred opens, with this many columns and rows of a cell with a label.
    fn fastest(side: u32) -> Duration {
        let (scratch, library) = Scratch::documented();
        let mut database = scratch.saved();
        let [part, top] = ["PART", "TOP"].map(|name| database.create_cell(library, name).unwrap());
        let [inside, view] = [part, top].map(|cell| database.add_view(cell, ViewKind::Layout).unwrap());
        let label = |x: i64, y: i64, text: String| Geometry::Label { at: p(x, y), text };
        database.insert_shape(inside, LayerId(METAL1_LABEL), label(1, 1, "inside".into())).unwrap();
        // Every name is on both plates, and all the placed labels are on the first.
        for y in [0, 100_000] {
            database.insert_shape(view, LayerId(METAL1), rect(0, y, 50_000, y + 50_000)).unwrap();
            for number in 0..100 {
                database.insert_shape(view, LayerId(METAL1_LABEL), label(10 * number, y + 10, format!("n{number}"))).unwrap();
            }
        }
        let array = ArraySpec { columns: side, rows: side, column_pitch: p(100, 0), row_pitch: p(0, 100) };
        database.place_array_instance(view, part, "X1", Transform::default(), array).unwrap();
        scratch.save(&database);
        let client = scratch.serve(Permission::ReadOnly);
        let answer = client.nets(view);
        assert_eq!((&answer["open_count"], &answer["labels_in_placed_cells"]), (&json!(100), &json!(side * side)));
        let page = || {
            let started = Instant::now();
            // The two shorts come first.
            let answer = client.call("verification.extract_nets", json!({"view_id": view.0, "first": 2, "limit": 100}));
            let time = started.elapsed();
            assert_eq!(list(&answer["problems"]).len(), 100);
            time
        };
        (0..5).map(|_| page()).min().unwrap()
    }
    let (few, many) = (fastest(1), fastest(400));
    assert!(many < 5 * few, "{many:?} with 160,000 labels in placed cells, {few:?} with one");
}

/// The message about a label starts with its text, and a text layer can hold whole paragraphs.
#[test]
fn a_finding_about_a_very_long_label_says_what_is_wrong_with_it() {
    let (shapes, mut labels) = inverter();
    let (note, twice) = ("a note about this layout ".repeat(40), "n".repeat(600));
    labels.extend([(METAL1_LABEL, [300, -150], note.as_str()), (METAL1_LABEL, [300, 3730], &twice), (METAL1_LABEL, [300, 1300], &twice)]);
    let (scratch, _, view) = alone(&[], &shapes, &labels);
    let answer = scratch.serve(Permission::ReadOnly).lvs(view);
    let starting_with = |start: &str| {
        let message = |finding: &&Value| finding["message"].as_str().unwrap().starts_with(start);
        list(&answer["problems"]).iter().find(message).unwrap_or_else(|| panic!("{start}: {answer}"))
    };
    for (start, reason) in [("\"a note", "cannot be a name in the netlist; use one word"), ("\"nnn", "names nets that do not connect: ")] {
        let finding = starting_with(start);
        assert!(finding["message_cut_from_chars"].is_u64() && finding["message_end"].as_str().is_some_and(|end| end.contains(reason)), "{finding}");
    }
}

/// Without the field, and without labels that need it, the answers are what they were.
#[test]
fn a_package_without_linked_layers_gives_no_new_members() {
    let (scratch, _, view) = alone(&UNLINKED, &SHAPES, &[(METAL1, [300, -150], "VSS"), (METAL1, [900, 900], "far"), (METAL1, [300, 1300], "Y")]);
    let client = scratch.serve(Permission::ReadOnly);
    let answer = client.nets(view);
    let mut members = BTreeSet::from(NETS);
    members.insert("view_id");
    assert_eq!(keys(&answer), members);
    assert!(answer["scope"].as_str().unwrap().ends_with("complete the via of a cut."), "{answer}");
    let net = &client.net_list(view)[0];
    assert_eq!(keys(net), BTreeSet::from(["first_shape", "names", "net", "shape_count"]), "{net}");
    let label = list(&answer["problems"]).iter().find(|problem| problem["problem"] == "label_on_no_net").unwrap();
    assert_eq!(keys(label), BTreeSet::from(["at_nm", "problem", "reason", "shape", "text"]));
    let status = client.call("verification.get_status", json!({"view_id": view.0}))["checks"][1].clone();
    assert_eq!(keys(&status), BTreeSet::from(["checked_revision", "net_count", "open_count", "short_count", "status", "tool"]));

    let compared = client.lvs(view);
    assert!(compared.get("names_from_other_layers").is_none() && compared["not_covered"].get("layers_without_conductor").is_none());
    assert!(compared["scope"].as_str().unwrap().ends_with("not a sign-off result."), "{compared}");
    let finding = list(&compared["problems"]).iter().find(|problem| problem["problem"] == "not_understood").unwrap();
    assert_eq!(keys(finding), BTreeSet::from(["layout_places", "message", "problem"]));
}

#[test]
fn a_comparison_says_which_names_come_from_a_label_layer() {
    let (shapes, labels) = inverter();
    let (scratch, mut database, view) = alone(&[], &shapes, &labels);
    let answer = scratch.serve(Permission::ReadOnly).lvs(view);
    assert_eq!((&answer["status"], &answer["matched"]), (&json!("matched"), &json!(true)), "{answer}");
    let linked = |names: &[&str]| json!([{"layer_id": METAL1_LABEL, "conductor_layer_id": METAL1, "names": names}]);
    assert_eq!(answer["names_from_other_layers"], linked(&["A", "VDD", "VSS", "Y"]));
    assert!(answer["scope"].as_str().unwrap().ends_with("gives such a layer the wrong conductor, and then the result can be too."), "{answer}");
    // The same name on the metal itself does not need the other layer.
    database.insert_shape(view, LayerId(METAL1), Geometry::Label { at: p(300, 1300), text: "y".into() }).unwrap();
    scratch.save(&database);
    assert_eq!(scratch.serve(Permission::ReadOnly).lvs(view)["names_from_other_layers"], linked(&["A", "VDD", "VSS"]));

    // The layout can differ from what is made of it, so nothing is proven. A long name does not push the layer out.
    let long = "far".repeat(400);
    database.insert_shape(view, LayerId(METAL1_PIN), rect(280, 1000, 360, 1100)).unwrap();
    database.insert_shape(view, LayerId(METAL1_LABEL), Geometry::Label { at: p(9000, 9000), text: long }).unwrap();
    scratch.save(&database);
    let answer = scratch.serve(Permission::ReadOnly).lvs(view);
    assert_eq!((&answer["status"], &answer["matched"], &answer["not_understood_count"]), (&json!("incomplete"), &json!(false), &json!(2)));
    assert_eq!(answer["status_of_understood_part"], "matched");
    let [label, pin] = list(&answer["problems"]) else { panic!("{answer}") };
    let bounds = json!({"min_nm": [280, 1000], "max_nm": [360, 1100]});
    assert_eq!(pin["layout_places"], json!([{"layer_id": METAL1_PIN, "bounds": bounds}]));
    assert_eq!((&pin["conductor_layer_id"], &pin["first_gap_nm"]), (&json!(METAL1), &json!([330, 1000])));
    assert!(pin["message"].as_str().unwrap().starts_with("the pin is not wholly on layer 11"), "{pin}");
    assert_eq!((&label["conductor_layer_id"], &label["layout_places"][0]["layer_id"]), (&json!(METAL1), &json!(METAL1_LABEL)));
    assert!(label["message_cut_from_chars"].is_u64(), "{label}");
}

/// Layers of a package from ID 100 on, for labels of metal1 or without a conductor.
fn label_layers(count: u32, conductor: &str) -> String {
    let layer = |id: u32| {
        format!("[[layers]]\nid = {id}\nname = 'text{id}'\ngds_layer = {id}\ngds_datatype = 0\npurpose = 'label'\nconducting = false\n{conductor}\n")
    };
    (100..100 + count).map(layer).collect::<String>() + "[[layers]]\nid = 15\n"
}

/// Whatever is on the label layers, each page has room for an entry, and says how much it leaves out.
#[test]
fn very_many_names_and_layers_are_cut_and_counted() {
    const LAYERS: u32 = 300;
    let long = |number: usize| format!("{number:04}{}", "\u{1}".repeat(600));
    let names: Vec<String> = (0..60).map(long).collect();
    let everywhere = (100..100 + LAYERS).map(|layer| (layer, [1, 1], "everywhere"));
    // Every name is on two nets, so there are as many opens as names.
    let metal = [(METAL1, [0, 0, 100, 100]), (METAL1, [0, 200, 100, 300])];
    let twice = names.iter().flat_map(|name| [(100, [5, 5], name.as_str()), (101, [5, 205], name.as_str())]);
    let labels: Vec<_> = everywhere.chain(twice).chain([(102, [900, 900], names[0].as_str())]).collect();
    for (conductor, linked) in [("conductor = 11", true), ("", false)] {
        let layers = label_layers(LAYERS, conductor);
        let (scratch, _, view) = alone(&[("[[layers]]\nid = 15\n", &layers)], &metal, &labels);
        let client = scratch.serve(Permission::ReadOnly);
        let (nets, problems) = (client.net_list(view), pages(&client, "verification.extract_nets", &json!({"view_id": view.0}), "problems").concat());
        let answer = client.nets(view);
        if linked {
            assert_eq!((nets.len(), problems.len()), (2, 2 + 60 + 1));
            assert_eq!((&nets[0]["names_cut_from"], &nets[0]["names_from_other_layers_cut_from"]), (&json!(61), &json!(61)));
            assert_eq!(problems[0]["names_from_other_layers_cut_from"], 61);
            assert_eq!(answer.get("layers_without_conductor"), None);
        } else {
            assert_eq!(problems.len(), labels.len());
            let without = &answer["layers_without_conductor"];
            assert!(list(&without["layers"]).len() > 20 && without["layers_cut_from"] == LAYERS, "{without}");
        }
        // Names like these cannot be in a netlist, so only the short one counts here.
        let answer = client.lvs(view);
        pages(&client, "verification.run_lvs", &with_other(view), "problems");
        if linked {
            assert!(list(&answer["names_from_other_layers"]).len() > 20, "{answer}");
            assert_eq!(answer["names_from_other_layers_cut_from"], LAYERS);
        } else {
            assert_eq!(answer["not_covered"]["layers_without_conductor"]["layers_cut_from"], LAYERS);
        }
    }

    // Every layer is shown if there are not more than in a usual process, however many names it has.
    let layers = label_layers(20, "conductor = 11");
    let many: Vec<_> = (0..20 * 60).map(|i| (100 + i % 20, [1, 1], format!("name_{i}"))).collect();
    let many: Vec<_> = many.iter().map(|(layer, at, name)| (*layer, *at, name.as_str())).collect();
    let (scratch, _, view) = alone(&[("[[layers]]\nid = 15\n", &layers)], &metal, &many);
    let answer = scratch.serve(Permission::ReadOnly).lvs(view);
    let shown: Vec<_> = list(&answer["names_from_other_layers"]).iter().map(|layer| (&layer["layer_id"], &layer["names_cut_from"])).collect();
    assert_eq!(json!(shown), json!((100..120).map(|layer| (layer, 60)).collect::<Vec<_>>()));

    // One name on very many layers has as many of them as fit.
    let layers = label_layers(LAYERS, "conductor = 11");
    let one: Vec<_> = (100..100 + LAYERS).map(|layer| (layer, [1, 1], "one")).collect();
    let (scratch, _, view) = alone(&[("[[layers]]\nid = 15\n", &layers)], &metal, &one);
    let name = &scratch.serve(Permission::ReadOnly).net_list(view)[0]["names_from_other_layers"][0];
    assert!(name["name"] == "one" && list(&name["layer_ids"]).len() > 100 && name["layer_ids_cut_from"] == LAYERS, "{name}");
}

const CLI_ARGS: &str = "SILICONCRAFT_TEST_CLI_ARGS";

/// A command of the CLI in a process of its own. It writes to standard output, which no test can read from itself.
#[test]
#[ignore = "started by the tests below"]
fn run_the_cli() {
    if let Ok(args) = std::env::var(CLI_ARGS) {
        let exit = siliconcraft_cli::run(&serde_json::from_str::<Vec<String>>(&args).unwrap()).unwrap();
        println!("{{\"exits_with_0\": {}}}", exit == ExitCode::SUCCESS);
    }
}

/// What a command of the CLI says as JSON about the cell `TOP` of the saved project, and whether it exits with 0.
fn cli(scratch: &Scratch, command: &str, more: &[&str]) -> (Value, bool) {
    let [project, package] = ["project", "package"].map(|folder| scratch.0.join(folder).to_str().unwrap().to_owned());
    let args = [&[command, &project, "TOP", "--library", "work", "--pdk", &package, "--json"], more].concat();
    let test = module_path!().split_once("::").unwrap().1.to_owned() + "::run_the_cli";
    let mut program = Command::new(std::env::current_exe().unwrap());
    let output = program.args(["--exact", &test, "--ignored", "--nocapture"]).env(CLI_ARGS, json!(args).to_string()).output().unwrap();
    // The report and the exit are among the lines of the test.
    let text = String::from_utf8(output.stdout).unwrap();
    let report = text.find('{').unwrap_or_else(|| panic!("{text}{}", String::from_utf8_lossy(&output.stderr)));
    let mut values = serde_json::Deserializer::from_str(&text[report..]).into_iter::<Value>();
    let (report, exit) = (values.next().unwrap().unwrap(), values.next().unwrap().unwrap());
    (report, exit["exits_with_0"].as_bool().unwrap())
}

/// The answer's members under the names that the CLI has for them, without those that the answer does not have.
fn renamed(answer: &Value, names: &[(&str, &str)]) -> Value {
    names.iter().filter_map(|(tool, cli)| Some(((*cli).to_owned(), answer.get(*tool)?.clone()))).collect::<serde_json::Map<_, _>>().into()
}

fn each(entries: &Value, show: impl Fn(&Value) -> Value) -> Value {
    list(entries).iter().map(show).collect()
}

/// A box of a tool as the CLI writes it.
fn corners(bounds: &Value) -> Value {
    if bounds.is_null() { Value::Null } else { json!([bounds["min_nm"], bounds["max_nm"]]) }
}

/// A placed shape as both say it: its ID and layer, the way down to it, and its box.
fn cli_shape(shape: &Value) -> Value {
    json!([shape["id"], shape["layer"], each(&shape["path"], |step| json!([step["instance"], step["column"], step["row"]])), shape["bounds_nm"]])
}

fn tool_shape(shape: &Value) -> Value {
    let inside = each(&shape["inside"], |step| json!([step["name"], step["column"], step["row"]]));
    json!([shape["shape_id"], shape["layer_id"], inside, corners(&shape["bounds"])])
}

fn cli_names(entry: &Value) -> Value {
    each(&entry["names_from_other_layers"], |name| json!([name["name"], each(&name["layers"], |layer| layer["layer"].clone())]))
}

fn tool_names(entry: &Value) -> Value {
    each(&entry["names_from_other_layers"], |name| json!([name["name"], name["layer_ids"]]))
}

/// The layers without a conductor, with their names.
fn cli_layers(report: &Value) -> Value {
    each(&report["layers_without_conductor"], |layer| json!([layer["layer"], layer["layer_name"]]))
}

fn tool_layers(answer: &Value) -> Value {
    each(&answer["layers_without_conductor"]["layers"], |layer| json!([layer["layer_id"], layer["name"]]))
}

/// Everything that `nets` writes is in the answers of verification.extract_nets, with the same numbers. This fails for
/// a member or a count that the CLI has and this function does not know, so that the tool does not miss it.
fn assert_same_nets(scratch: &Scratch, view: ViewId) {
    let client = scratch.serve(Permission::ReadOnly);
    let (report, clean) = cli(scratch, "nets", &[]);
    let (answer, nets) = (client.nets(view), client.net_list(view));
    let problems = pages(&client, "verification.extract_nets", &json!({"view_id": view.0, "limit": 3}), "problems").concat();
    let mut known = BTreeSet::from([
        "cell",
        "counts",
        "coverage",
        "dangling_cuts",
        "labels_on_no_net",
        "left_out",
        "library",
        "named_nets",
        "opens",
        "revision",
        "scope",
        "shapes_without_area",
        "shorts",
        "status",
        "technology",
        "tool",
        "unnamed_nets",
    ]);
    for (tool, cli) in [("pin_off_conductor_count", "uncovered_pins"), ("layers_without_conductor", "layers_without_conductor")] {
        known.extend(answer.get(tool).map(|_| cli));
    }
    assert_eq!(keys(&report), known);
    assert_eq!((&answer["status"], &answer["revision"]), (&report["status"], &report["revision"]));
    assert_eq!((answer["status"] == "nothing_found", answer["status"] == "found"), (clean, !problems.is_empty()));
    assert_eq!(renamed(&answer, &[("names", "names"), ("names_in_several_places", "names_in_several_places")]), report["coverage"]);
    let counts = [
        ("net_count", "nets"),
        ("named_net_count", "named_nets"),
        ("short_count", "shorts"),
        ("open_count", "opens"),
        ("label_on_no_net_count", "labels_on_no_net"),
        ("dangling_cut_count", "dangling_cuts"),
        ("shape_without_area_count", "shapes_without_area"),
        ("labels_in_placed_cells", "labels_in_placed_cells"),
        ("pin_off_conductor_count", "uncovered_pins"),
    ];
    let mut counted = renamed(&answer, &counts);
    counted["unnamed_nets"] = json!(nets.iter().filter(|net| net["names"] == json!([])).count());
    assert_eq!(counted, report["counts"]);
    assert_eq!(tool_layers(&answer), cli_layers(&report));

    let known = [list(&report["named_nets"]), list(&report["unnamed_nets"])].concat();
    let known = known.iter().map(|net| json!([net["net"], net["names"], net["shape_count"], cli_names(net), cli_shape(&net["first_shape"])]));
    let shown = nets.iter().map(|net| json!([net["net"], net["names"], net["shape_count"], tool_names(net), tool_shape(&net["first_shape"])]));
    assert_eq!(shown.collect::<Vec<_>>(), known.collect::<Vec<_>>());

    let named = |net: &Value| list(&report["named_nets"]).iter().find(|named| named["net"] == *net).unwrap();
    // The names of an open can be written differently on each of its nets, and even on one net.
    let from_other_layers = |name: &Value, net: &Value| {
        let names = cli_names(named(net));
        let same = list(&names).iter().filter(|from| net_key(from[0].as_str().unwrap()) == net_key(name.as_str().unwrap()));
        let layers: BTreeSet<u64> = same.flat_map(|from| list(&from[1])).map(|layer| layer.as_u64().unwrap()).collect();
        (!layers.is_empty()).then_some(layers)
    };
    let kinds: [(&str, Value); 6] = [
        (
            "short",
            each(&report["shorts"], |short| {
                json!([short["net"], short["names"], short["between"], each(&short["chain"], cli_shape), cli_names(named(&short["net"]))])
            }),
        ),
        (
            "open",
            each(&report["opens"], |open| {
                let pieces =
                    each(&open["pieces"], |piece| json!([piece["net"], piece["label_at_nm"], from_other_layers(&open["name"], &piece["net"])]));
                json!([open["name"], pieces])
            }),
        ),
        (
            "label_on_no_net",
            each(&report["labels_on_no_net"], |label| {
                json!([label["text"], label["at_nm"], label["reason"], label["nets"], label["conductor"], cli_shape(label)])
            }),
        ),
        ("dangling_cut", each(&report["dangling_cuts"], |cut| json!([cut["covers_layers"], cut["joins_layers"], cli_shape(cut)]))),
        ("shape_without_area", each(&report["shapes_without_area"], cli_shape)),
        ("pin_off_conductor", each(&report["uncovered_pins"], |pin| json!([pin["conductor"], pin["first_gap_nm"], cli_shape(pin)]))),
    ];
    let shown: Vec<_> = problems.iter().map(|problem| (problem["problem"].as_str().unwrap(), tool_problem(problem))).collect();
    let known: Vec<_> = kinds.iter().flat_map(|(kind, entries)| list(entries).iter().map(|entry| (*kind, entry.clone()))).collect();
    assert_eq!(shown, known);
}

fn tool_problem(problem: &Value) -> Value {
    match problem["problem"].as_str().unwrap() {
        "short" => json!([problem["net"], problem["names"], problem["between"], each(&problem["chain"], tool_shape), tool_names(problem)]),
        "open" => {
            json!([
                problem["name"],
                each(&problem["pieces"], |piece| json!([piece["net"], piece["label_at_nm"], piece["name_from_other_layer_ids"]]))
            ])
        }
        "label_on_no_net" => json!([
            problem["text"],
            problem["at_nm"],
            problem["reason"],
            problem["nets"],
            problem["conductor_layer_id"],
            tool_shape(&problem["shape"])
        ]),
        "dangling_cut" => json!([problem["covers_layer_ids"], problem["joins_layer_ids"], tool_shape(&problem["shape"])]),
        "shape_without_area" => tool_shape(&problem["shape"]),
        "pin_off_conductor" => json!([problem["conductor_layer_id"], problem["first_gap_nm"], tool_shape(&problem["shape"])]),
        kind => panic!("{kind}"),
    }
}

/// The same for `lvs` and verification.run_lvs, with a few members that the tool leaves out on purpose.
fn assert_same_comparison(scratch: &Scratch, view: ViewId) {
    assert_same_comparison_with(scratch, &with_other(view));
}

fn assert_same_comparison_with(scratch: &Scratch, compare: &Value) {
    let file = scratch.0.join("other.cir");
    fs::write(&file, compare["netlist"].as_str().unwrap()).unwrap();
    let merge: Vec<_> = compare["merge_parallel"].as_str().map(|by| ["--merge", by]).into_iter().flatten().collect();
    let (report, matched) = cli(scratch, "lvs", &[&["--netlist", file.to_str().unwrap(), "--top", "inverter"], &merge[..]].concat());
    let client = scratch.serve(Permission::ReadOnly);
    let answer = client.call("verification.run_lvs", compare.clone());
    let problems = pages(&client, "verification.run_lvs", compare, "problems").concat();
    let mut known = BTreeSet::from([
        "cell",
        "counts",
        "default_parameters",
        "findings",
        "layout_devices_by_name",
        "layout_merges",
        "left_out",
        "library",
        "m_lines_for_subcircuits",
        // Which device and net is which is not in the tool's answer, nor what each merged one is made of.
        "matched_devices",
        "matched_nets",
        "merge",
        "mismatches",
        "netlist",
        "netlist_fingers",
        "netlist_merges",
        "not_covered",
        "parameter_rules",
        "parameters_compared_as_text",
        "ports_from",
        "ports_named_gnd_on_other_nets",
        "revision",
        "scope",
        "status",
        "status_of_understood_part",
        "substrate",
        "technology",
        "tool",
        "undecided_reason",
    ]);
    known.extend(answer.get("names_from_other_layers").map(|_| "names_from_other_layers"));
    known.extend(answer["not_covered"].get("layers_without_conductor").map(|_| "layers_without_conductor"));
    assert_eq!(keys(&report), known);
    assert_eq!((&answer["status"], &answer["matched"]), (&report["status"], &json!(matched)));
    assert_eq!(answer.get("status_of_understood_part").unwrap_or(&answer["status"]), &report["status_of_understood_part"]);
    let (counts, ports) = (&report["counts"], &answer["ports"]);
    let expected = json!({
        "findings": answer["not_understood_count"],
        "mismatches": answer["difference_count"].as_u64().unwrap() - counts["mismatches_not_listed"].as_u64().unwrap(),
        "mismatches_not_listed": answer.get("differences_not_listed").unwrap_or(&json!(0)),
        "layout_devices": answer["layout_transistor_count"],
        "layout_ports": ports["layout"],
        "netlist_ports": ports["other"],
    });
    assert_eq!(*counts, expected);
    assert_eq!(report["ports_from"], ports["layout_ports_from"]);
    let devices: serde_json::Map<_, _> =
        list(&answer["layout_transistors"]).iter().map(|entry| (entry["device"].as_str().unwrap().to_owned(), entry["count"].clone())).collect();
    assert_eq!(report["layout_devices_by_name"], Value::Object(devices));
    assert_eq!(answer.get("m_lines_read_as_subcircuit_transistors").unwrap_or(&json!(0)), &report["m_lines_for_subcircuits"]);
    let fingers = each(&report["netlist_fingers"], |entry| json!({"device": entry["netlist_name"], "finger_count": entry["fingers"]}));
    let (used, other) = if compare["merge_parallel"] == "widths" {
        ("compared_by_total_width", "compared_finger_by_finger")
    } else {
        ("compared_finger_by_finger", "compared_by_total_width")
    };
    assert_eq!((answer.get(used).unwrap_or(&json!([])), answer.get(other)), (&fingers, None));
    // The nets of the taps are in the finding if there are several of them.
    let (body, substrate) = (&report["substrate"], &answer["substrate"]);
    assert_eq!(keys(body), BTreeSet::from(["devices", "net", "tap_nets", "taps"]));
    assert_eq!(json!([body["net"], body["taps"], body["devices"]]), json!([substrate["net"], substrate["tap_count"], substrate["transistor_count"]]));

    let linked = |entries: &Value, keys: [&str; 2]| each(entries, |entry| json!([entry[keys[0]], entry[keys[1]], entry["names"]]));
    let known = linked(&report["names_from_other_layers"], ["layer", "conductor"]);
    assert_eq!(linked(&answer["names_from_other_layers"], ["layer_id", "conductor_layer_id"]), known);
    let not = &answer["not_covered"];
    assert_eq!(tool_layers(not), cli_layers(&report));
    let covered = [
        ("unrecognised_devices", "unrecognised_devices"),
        ("parameters_not_extracted", "parameters_not_extracted"),
        ("models_shared_by_devices", "shared_models"),
        ("layer_ids_not_read", "unread_layers"),
        ("idle_diffusion_count", "idle_diffusion"),
        ("junction_shorted_by_abutting_tap_count", "shorted_junctions"),
        ("idle_well_count", "idle_wells"),
        ("label_on_other_layers_count", "labels_on_other_layers"),
        ("label_in_placed_cells_count", "labels_in_placed_cells"),
    ];
    let mut known = report["not_covered"].clone();
    known["unrecognised_devices"] = each(&known["unrecognised_devices"], |device| device["device"].clone());
    known["unread_layers"] = each(&known["unread_layers"], |layer| layer["layer"].clone());
    assert_eq!(renamed(not, &covered), known);

    let known = each(&report["ports_named_gnd_on_other_nets"], |port| {
        let side = if port["side"] == "netlist" { json!("other") } else { port["side"].clone() };
        json!({"side": side, "subcircuit": port["subcircuit"], "port": port["port"], "instance_count": port["instances"]})
    });
    // Absent if there is none.
    assert_eq!(answer.get("ports_named_gnd_on_other_nets").unwrap_or(&json!([])), &known);

    let place = |place: &Value| json!([place["layer"], place["bounds_nm"]]);
    let known = [
        each(&report["findings"], |finding| json!(["not_understood", finding["message"], each(&finding["places"], place)])),
        each(&report["mismatches"], |mismatch| {
            json!(["difference", mismatch["message"], each(&mismatch["layout_devices"], |device| device["name"].clone())])
        }),
    ];
    let shown = problems.iter().map(|problem| {
        let places = list(&problem["layout_places"]);
        if problem["problem"] == "not_understood" {
            let places: Vec<_> = places.iter().map(|place| json!([place["layer_id"], corners(&place["bounds"])])).collect();
            return json!(["not_understood", problem["message"], places]);
        }
        json!(["difference", problem["message"], places.iter().filter_map(|place| place.get("device")).collect::<Vec<_>>()])
    });
    assert_eq!(shown.collect::<Vec<_>>(), known.iter().flat_map(|entries| list(entries).to_vec()).collect::<Vec<_>>());
}

#[test]
fn the_tools_say_what_the_cli_says() {
    let (mut shapes, mut labels) = inverter();
    let (scratch, _, view) = alone(&[], &shapes, &labels);
    assert_same_nets(&scratch, view);
    assert_same_comparison(&scratch, view);
    shapes.extend([(METAL1_PIN, [280, 1000, 320, 1100]), (METAL1_PIN, [280, 1000, 360, 1100]), (METAL1, [7, 7, 7, 70]), (12, [600, 0, 640, 40])]);
    labels.extend([(METAL1_LABEL, [9000, 9000], "far"), (IMPLANT, [0, 0], "implant"), (METAL1, [300, 1300], "Y"), (METAL1_LABEL, [850, 3730], "Y")]);
    let part: (&[Drawn], &[Label]) =
        (&[(METAL1, [0, 0, 100, 100]), (METAL1_PIN, [0, 0, 100, 101])], &[(METAL1_LABEL, [5, 5], "in"), (IMPLANT, [0, 0], "x")]);
    for changes in [&[][..], &UNLINKED] {
        let (scratch, _, view) = project(changes, &shapes, &labels, part);
        assert_same_nets(&scratch, view);
        assert_same_comparison(&scratch, view);
        let answer = scratch.serve(Permission::ReadOnly).nets(view);
        assert_eq!(answer.get("pin_off_conductor_count"), changes.is_empty().then(|| json!(3)).as_ref(), "the layout is what this test needs");
    }
}

/// Two nets with one name, which the second has only from other layers and in two spellings.
#[test]
fn the_layers_of_a_name_are_shown_however_each_label_writes_it() {
    let metal = [(METAL1, [0, 0, 100, 100]), (METAL1, [0, 200, 100, 300])];
    let labels = [(METAL1, [10, 10], "B"), (METAL1_LABEL, [10, 210], "b"), (METAL1_PIN, [20, 210], "B")];
    let (scratch, _, view) = alone(&[], &metal, &labels);
    assert_same_nets(&scratch, view);
    let answer = scratch.serve(Permission::ReadOnly).nets(view);
    let open = list(&answer["problems"]).iter().find(|problem| problem["problem"] == "open").unwrap();
    assert_eq!(open["pieces"][1]["name_from_other_layer_ids"], json!([METAL1_PIN, METAL1_LABEL]));
}

/// The layout is what the netlist draws. ngspice would simulate another circuit, and the answer has to say so.
#[test]
fn a_port_gnd_on_another_net_is_told_beside_the_match() {
    let (shapes, labels) = inverter();
    let (scratch, _, view) = alone(&[], &shapes, &labels);
    let cell = OTHER.replace("subckt inverter", "subckt cell").replace("gnd!", "GND");
    let netlist = format!("{cell}.subckt inverter y a vss vdd\nX1 y a vss vdd cell\n.ends\n");
    let compare = json!({"view_id": view.0, "netlist": netlist, "top": "inverter"});
    let answer = scratch.serve(Permission::ReadOnly).call("verification.run_lvs", compare.clone());
    assert_eq!((&answer["status"], &answer["matched"]), (&json!("matched"), &json!(true)));
    let port = json!({"side": "other", "subcircuit": "cell", "port": "GND", "instance_count": 1});
    assert_eq!(answer["ports_named_gnd_on_other_nets"], json!([port]));
    assert!(answer["scope"].as_str().unwrap().ends_with("ngspice connects it to the ground instead."), "{answer}");
    assert_same_comparison_with(&scratch, &compare);

    let answer = scratch.serve(Permission::ReadOnly).lvs(view);
    assert_eq!(answer.get("ports_named_gnd_on_other_nets"), None);
    assert!(!answer["scope"].as_str().unwrap().contains("ngspice"), "{answer}");
}

/// The PMOS of the netlist has two fingers of 1 um, and one of 2 um is drawn. With widths added up that is a match, and
/// then the answer may not say that fingers were compared.
#[test]
fn an_answer_says_whether_fingers_were_compared_or_only_their_total_width() {
    let (shapes, labels) = inverter();
    let counting = [
        ("\"ad\", \"as\", \"m\"]", "\"ad\", \"as\", \"ng\", \"m\"]\nfinger_count = \"ng\""),
        ("optional_parameters = [\"ad\", \"as\"]", "optional_parameters = [\"ad\", \"as\", \"ng\"]"),
    ];
    let (scratch, _, view) = alone(&counting, &shapes, &labels);
    let netlist = OTHER.replace("gnd!", "vss").replace("w=2u", "w=2u ng=2");
    let mut compare = json!({"view_id": view.0, "netlist": netlist, "top": "inverter"});
    let fingers = json!([{"device": "MP", "finger_count": 2}]);
    for (merge, matched, key) in [
        (None, false, "compared_finger_by_finger"),
        (Some("multipliers"), false, "compared_finger_by_finger"),
        (Some("widths"), true, "compared_by_total_width"),
    ] {
        if let Some(merge) = merge {
            compare["merge_parallel"] = json!(merge);
        }
        let answer = scratch.serve(Permission::ReadOnly).call("verification.run_lvs", compare.clone());
        assert_eq!((&answer["matched"], &answer[key]), (&json!(matched), &fingers), "{merge:?}: {answer}");
        assert_same_comparison_with(&scratch, &compare);
    }
}

/// With ports in the layout view, and with a different number for each count, so that none can stand for another.
#[test]
fn the_comparison_counts_ports_taps_and_wells_as_the_cli_does() {
    let (mut shapes, labels) = inverter();
    // A second tap of the substrate with its contact and metal, and a well with nothing in it.
    shapes.extend([(1, [700, 50, 800, 150]), (4, [670, 20, 830, 180]), (METAL1, [740, -200, 780, 100]), (CONTACT, [750, 60, 770, 80])]);
    shapes.push((5, [5000, 0, 6000, 1000]));
    let (scratch, mut database, view) = alone(&[], &shapes, &labels);
    let net = database.create_net(view, "Y").unwrap();
    database.create_port(view, "Y", net, PortDirection::Output).unwrap();
    scratch.save(&database);
    assert_same_comparison(&scratch, view);
    let answer = scratch.serve(Permission::ReadOnly).lvs(view);
    assert_eq!(answer["substrate"], json!({"net": "VSS", "tap_count": 2, "transistor_count": 1}));
    assert_eq!(answer["ports"], json!({"layout": 1, "layout_ports_from": "layout_view", "other": 4}));
    assert_eq!((&answer["not_covered"]["idle_well_count"], &answer["not_covered"]["idle_diffusion_count"]), (&json!(1), &json!(0)));
}

proptest! {
    #![proptest_config(ProptestConfig { cases: 16, ..ProptestConfig::default() })]

    /// The two write their reports apart from each other, so each is a check of the other for any layout.
    #[test]
    fn the_tools_say_what_the_cli_says_about_any_layout(
        shapes in prop::collection::vec((prop::sample::select(vec![1, 2, 3, 4, 10, 11, 11, 11, 12, 13, 14, 14, 15]), 0..9_i64, 0..9_i64, 0..5_i64, 0..5_i64), 1..24),
        labels in prop::collection::vec((prop::sample::select(vec![3, 11, 13, 14, 15, 15]), 0..13_i64, 0..13_i64, prop::sample::select(vec!["a", "b", "B", "c d", "gnd", "0"])), 0..12),
        inside in (0..6_usize, 0..4_usize),
        linked in any::<bool>(),
    ) {
        let shapes: Vec<_> = shapes.into_iter().map(|(layer, x, y, w, h)| (layer, [10 * x, 10 * y, 10 * (x + w), 10 * (y + h)])).collect();
        let labels: Vec<_> = labels.into_iter().map(|(layer, x, y, text)| (layer, [10 * x, 10 * y], text)).collect();
        // The first of each are in the placed cell.
        let (part, shapes) = shapes.split_at(inside.0.min(shapes.len()));
        let (names, labels) = labels.split_at(inside.1.min(labels.len()));
        let (scratch, _, view) = project(if linked { &[] } else { &UNLINKED }, shapes, labels, (part, names));
        assert_same_nets(&scratch, view);
        assert_same_comparison(&scratch, view);
    }
}
