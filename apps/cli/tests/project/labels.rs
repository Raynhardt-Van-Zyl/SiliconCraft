//! Net names and pins on layers that belong to a conductor, with the package of docs/pdk-package-format.md.

use siliconcraft_database::ViewId;

use super::lvs::{Labels, Shapes, has_lines, inverter, lvs, lvs_json, project_with};
use super::nets::{nets, nets_json, section};
use super::*;

const IMPLANT: u32 = 3;
const CONTACT: u32 = 10;
const METAL1: u32 = 11;
const METAL1_PIN: u32 = 14;
const METAL1_LABEL: u32 = 15;

const NO_CONDUCTOR: &str = "name nothing, because the PDK gives no conductor for these layers. \
                            If one belongs to a single conductor, set conductor for it in layers.toml";

/// The inverter with metal on its gate and every label on the label layer of the metal.
pub(super) fn inverter_on_the_label_layer() -> (Shapes, Labels) {
    let (mut shapes, _) = inverter();
    shapes.extend([(CONTACT, [140, 400, 160, 420]), (METAL1, [125, 385, 175, 435])]);
    let labels = [([300, -150], "VSS"), ([300, 1030], "VDD"), ([270, 450], "OUT"), ([150, 410], "IN")];
    (shapes, labels.map(|(at, name)| (METAL1_LABEL, at, name)).to_vec())
}

fn project(shapes: &Shapes, labels: &Labels) -> (Sandbox, Database, ViewId) {
    project_with(shapes, labels, str::to_owned)
}

/// A project whose package does not say which conductor the pin and label layers belong to.
fn project_without_links(shapes: &Shapes, labels: &Labels) -> (Sandbox, Database, ViewId) {
    project_with(shapes, labels, |text| text.replace("conductor = 11\n", ""))
}

/// The names of each net, and the layers that a name comes from if that is not the conductor's own.
fn names(report: &Value) -> Vec<(Value, Value)> {
    let nets = report["named_nets"].as_array().unwrap().iter();
    let mut names: Vec<_> = nets.map(|net| (net["names"].clone(), net["names_from_other_layers"].clone())).collect();
    names.sort_by_key(|(names, _)| names.to_string());
    names
}

fn from_the_label_layer(names: &[&str]) -> Value {
    names.iter().map(|name| json!({ "name": name, "layers": [{ "layer": 15, "layer_name": "metal1_label" }] })).collect()
}

#[test]
fn labels_on_the_label_layer_of_a_metal_name_its_nets() {
    let (shapes, labels) = inverter_on_the_label_layer();
    let (sandbox, mut database, view) = project(&shapes, &labels);
    // Diffusion stays connected under a gate, so three of the names meet.
    let text = nets(&sandbox, "INV", &[], 2);
    let named = section(&text, "Named nets").concat();
    for name in ["\"IN\" (from metal1_label): ", "\"OUT\" (from metal1_label), \"VDD\" (from metal1_label), \"VSS\" (from metal1_label): "] {
        assert_eq!(named.matches(name).count(), 1, "{text}");
    }
    let report = nets_json(&sandbox, "INV", 2);
    let expected = [&["IN"][..], &["OUT", "VDD", "VSS"]].map(|names| (json!(names), from_the_label_layer(names)));
    assert_eq!(names(&report), expected);
    assert_eq!((&report["counts"]["uncovered_pins"], &report["uncovered_pins"]), (&json!(0), &json!([])), "the pins were checked");
    assert_eq!((&report["counts"]["labels_on_no_net"], report.get("layers_without_conductor")), (&json!(0), None));

    // A label on the metal itself gives the same name, so the name no longer depends on the other layer.
    let own = Geometry::Label { at: Point { x: 270, y: 500 }, text: "OUT".into() };
    database.insert_shape(view, LayerId(METAL1), own).unwrap();
    siliconcraft_storage::save(&sandbox.0.join("amplifier"), &database).unwrap();
    assert_eq!(names(&nets_json(&sandbox, "INV", 2))[1], (json!(["OUT", "VDD", "VSS"]), from_the_label_layer(&["VDD", "VSS"])));
}

#[test]
fn a_short_and_a_loose_label_say_where_the_name_comes_from() {
    let shapes = vec![(METAL1, [0, 0, 100, 100])];
    let labels = vec![(METAL1_LABEL, [10, 10], "A"), (METAL1, [50, 50], "B"), (METAL1_LABEL, [300, 300], "C")];
    let (sandbox, ..) = project(&shapes, &labels);
    let text = nets(&sandbox, "INV", &[], 2);
    assert_eq!(section(&text, "Named nets"), ["  net 0 \"A\" (from metal1_label), \"B\": 1 shape(s)"]);
    assert_eq!(section(&text, "Shorts")[0], "  net 0 has the names \"A\" (from metal1_label), \"B\". 1 shape(s) from \"A\" to \"B\":");
    let [loose] = section(&text, "Labels on no net")[..] else { panic!("{text}") };
    assert!(loose.starts_with("  \"C\" at (300, 300) nm, shape ") && loose.ends_with(" on metal1_label: no conductor of metal1 is there"), "{loose}");
    assert!(!text.contains(NO_CONDUCTOR), "the layer has a conductor, so there is nothing to declare: {text}");
    let report = nets_json(&sandbox, "INV", 2);
    assert_eq!(report.get("layers_without_conductor"), None);
    let label = &report["labels_on_no_net"][0];
    assert_eq!((&label["reason"], &label["layer"]), (&json!("no_conductor"), &json!(15)));
    assert_eq!((&label["conductor"], &label["conductor_name"]), (&json!(11), &json!("metal1")));
}

#[test]
fn a_pin_off_its_metal_is_a_loose_end_with_its_box_and_the_first_gap() {
    let shapes = vec![(METAL1, [0, 0, 100, 100]), (METAL1, [0, 200, 100, 300]), (METAL1_PIN, [20, 0, 100, 60])];
    let (sandbox, mut database, view) = project(&shapes, &vec![(METAL1_LABEL, [10, 10], "A"), (METAL1_LABEL, [10, 210], "B")]);
    let text = nets(&sandbox, "INV", &[], 0);
    assert!(!text.contains("Pins off their conductor"), "{text}");
    let off = database.insert_shape(view, LayerId(METAL1_PIN), rect(50, 20, 120, 90)).unwrap().0;
    siliconcraft_storage::save(&sandbox.0.join("amplifier"), &database).unwrap();

    let text = nets(&sandbox, "INV", &[], 2);
    let title = text.lines().find(|line| line.starts_with("Pins off their conductor")).unwrap();
    assert!(title.contains("is not read as conductor") && title.contains("draw it on the conductor's layer as well"), "{title}");
    assert_eq!(section(&text, title), [format!("  shape {off} on metal1_pin, (50, 20) to (120, 90) nm: metal1 is missing, first at (100, 20) nm")]);
    assert!(text.contains("Found 0 short(s), 0 open(s) and 1 loose end(s)"), "{text}");
    let report = nets_json(&sandbox, "INV", 2);
    assert_eq!((&report["status"], &report["counts"]["uncovered_pins"]), (&json!("found"), &json!(1)));
    assert_eq!(
        report["uncovered_pins"],
        json!([{
            "path": [], "library": "analog", "cell": "INV", "id": off, "layer": 14, "layer_name": "metal1_pin",
            "bounds_nm": [[50, 20], [120, 90]], "conductor": 11, "conductor_name": "metal1", "first_gap_nm": [100, 20],
        }])
    );
}

/// The layout may differ from what is made, so LVS finds no match.
#[test]
fn a_pin_off_its_metal_leaves_lvs_incomplete() {
    let (mut shapes, labels) = inverter_on_the_label_layer();
    // The metal of the output ends at x = 300. The first pin is within it.
    shapes.push((METAL1_PIN, [240, 400, 300, 500]));
    let (sandbox, mut database, view) = project(&shapes, &labels);
    lvs(&sandbox, &[], 0);
    database.insert_shape(view, LayerId(METAL1_PIN), rect(250, 800, 320, 900)).unwrap();
    siliconcraft_storage::save(&sandbox.0.join("amplifier"), &database).unwrap();
    let text = lvs(&sandbox, &[], 2);
    has_lines(&text, &["Incomplete: 1 finding(s) in the layout, so this is neither a match nor a proven difference"]);
    assert!(text.contains("the pin is not wholly on layer 11"), "{text}");
    assert_eq!(lvs_json(&sandbox, 2)["findings"][0]["places"][0]["bounds_nm"], json!([[250, 800], [320, 900]]));
}

#[test]
fn a_match_says_which_names_come_from_another_layer() {
    let (shapes, labels) = inverter_on_the_label_layer();
    let (sandbox, ..) = project(&shapes, &labels);
    let text = lvs(&sandbox, &[], 0);
    let names = "  Net names from labels on \"metal1_label\" for \"metal1\": \"IN\", \"OUT\", \"VDD\", \"VSS\"";
    has_lines(&text, &["Matched: 2 device(s) and 4 net(s) correspond", names, "  Labels on layers that do not conduct: 0"]);
    let above = text.split("The verdict does not cover this").next().unwrap();
    assert!(above.contains(names), "the verdict depends on it: {text}");
    let report = lvs_json(&sandbox, 0);
    assert_eq!(
        report["names_from_other_layers"],
        json!([{
            "layer": 15, "layer_name": "metal1_label", "conductor": 11, "conductor_name": "metal1", "names": ["IN", "OUT", "VDD", "VSS"],
        }])
    );
    assert_eq!(report.get("layers_without_conductor"), None);

    let (shapes, labels) = inverter();
    let (sandbox, ..) = project(&shapes, &labels);
    assert!(!lvs(&sandbox, &[], 0).contains("Net names from labels"));
    assert_eq!(lvs_json(&sandbox, 0).get("names_from_other_layers"), None);
}

/// The text has up to 20 entries of each kind, and the JSON all of them.
#[test]
fn many_label_layers_of_one_metal_are_cut_short_in_the_text_only() {
    const LAYERS: std::ops::Range<u32> = 100..122;
    let layer = |id: u32| {
        format!(
            "\n[[layers]]\nid = {id}\nname = \"text{id}\"\ngds_layer = {id}\ngds_datatype = 0\npurpose = \"label\"\nconducting = false\nconductor = 11\n"
        )
    };
    let edit = |text: &str| {
        if text.starts_with("# layers.toml") { LAYERS.map(layer).fold(text.to_owned(), |text, layer| text + &layer) } else { text.to_owned() }
    };
    let labels = LAYERS.map(|id| (id, [10, 10], "A")).collect();
    let (sandbox, ..) = project_with(&vec![(METAL1, [0, 0, 100, 100])], &labels, edit);
    let text = lvs(&sandbox, &[], 2);
    assert_eq!(text.matches("  Net names from labels on \"text").count(), 20, "{text}");
    has_lines(&text, &["  2 more layers give net names. Use --json to list them"]);
    let report = lvs_json(&sandbox, 2);
    let listed: Vec<_> = report["names_from_other_layers"].as_array().unwrap().iter().map(|entry| (&entry["layer"], &entry["names"])).collect();
    assert_eq!(
        listed,
        LAYERS.map(|id| (json!(id), json!(["A"]))).collect::<Vec<_>>().iter().map(|(layer, names)| (layer, names)).collect::<Vec<_>>()
    );
}

#[test]
fn a_label_layer_without_a_conductor_says_what_to_declare() {
    let (shapes, mut labels) = inverter();
    labels.extend([(METAL1_LABEL, [270, 450], "note"), (METAL1_LABEL, [270, 500], "more"), (IMPLANT, [0, 0], "implant")]);
    let (sandbox, mut database, view) = project_without_links(&shapes, &labels);
    let text = nets(&sandbox, "INV", &[], 2);
    assert_eq!(text.matches(&format!("\nLabels on metal1_label {NO_CONDUCTOR}\n")).count(), 1, "{text}");
    assert_eq!(section(&text, "Labels on no net").iter().filter(|line| line.ends_with(": its layer does not conduct")).count(), 3);
    let report = nets_json(&sandbox, "INV", 2);
    let layers = json!([{ "layer": 15, "layer_name": "metal1_label" }]);
    assert_eq!(report["layers_without_conductor"], layers);
    assert!(report["labels_on_no_net"].as_array().unwrap().iter().all(|label| label["reason"] == "layer_not_conducting"));
    assert_eq!((report.get("uncovered_pins"), report["counts"].get("uncovered_pins")), (None, None), "nothing says where a pin belongs");

    let text = lvs(&sandbox, &[], 0);
    assert_eq!(text.matches(NO_CONDUCTOR).count(), 1, "{text}");
    has_lines(&text, &["  Labels on layers that do not conduct: 3", &format!("  Labels on \"metal1_label\" {NO_CONDUCTOR}")]);
    assert_eq!(lvs_json(&sandbox, 0)["layers_without_conductor"], layers);

    // LVS takes no names from placed cells, so a conductor for their labels would change nothing.
    let own: Vec<_> =
        database.view(view).unwrap().shapes.values().filter(|shape| shape.layer == LayerId(METAL1_LABEL)).map(|shape| shape.id).collect();
    for shape in own {
        database.remove_shape(view, shape).unwrap();
    }
    let library = database.cell(database.view(view).unwrap().cell).unwrap().library;
    let cell = database.create_cell(library, "TEXT").unwrap();
    let below = database.add_view(cell, ViewKind::Layout).unwrap();
    database.insert_shape(below, LayerId(METAL1_LABEL), Geometry::Label { at: Point { x: 0, y: 0 }, text: "below".into() }).unwrap();
    database.place_instance(view, cell, "T", Transform::default()).unwrap();
    siliconcraft_storage::save(&sandbox.0.join("amplifier"), &database).unwrap();
    assert!(nets(&sandbox, "INV", &[], 2).contains(NO_CONDUCTOR));
    assert!(!lvs(&sandbox, &[], 0).contains(NO_CONDUCTOR));
    assert_eq!(lvs_json(&sandbox, 0).get("layers_without_conductor"), None);
}

#[test]
fn names_and_pins_survive_a_round_trip_through_gdsii() {
    let (mut shapes, labels) = inverter_on_the_label_layer();
    shapes.push((METAL1_PIN, [240, 400, 300, 500]));
    let (sandbox, ..) = project(&shapes, &labels);
    let numbers = ["1=1/0", "2=2/0", "3=3/0", "4=4/0", "5=5/0", "6=6/0", "10=10/0", "11=11/0", "14=11/1", "15=11/2"];
    let layers: Vec<_> = numbers.iter().flat_map(|numbers| ["--layer-map", numbers]).collect();
    let run = |args: &[&str]| summary(&sandbox.cli().args(args).arg("--json").output().unwrap());
    run(&[&["export-gds", "amplifier", "INV", "inv.gds", "--library", "analog"], &layers[..]].concat());
    run(&["new", "received", "--pdk", "process"]);
    run(&["add-library", "received", "incoming"]);
    run(&[&["import-gds", "received", "inv.gds", "--library", "incoming"], &layers[..]].concat());
    let output = sandbox.cli().args(["nets", "received", "INV", "--library", "incoming", "--json"]).args(PDK).output().unwrap();
    let received: Value = serde_json::from_slice(&output.stdout).unwrap();
    let sent = nets_json(&sandbox, "INV", 2);
    assert_eq!(names(&received).len(), 2);
    assert_eq!((output.status.code(), names(&received), &received["counts"]), (Some(2), names(&sent), &sent["counts"]));
}
