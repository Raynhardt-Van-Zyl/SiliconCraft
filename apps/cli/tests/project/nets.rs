//! The `nets` command on real project folders.

use siliconcraft_database::{CellId, LibraryId, ViewId};

use super::*;

const METAL1: LayerId = LayerId(11);
const VIA1: LayerId = LayerId(12);
const METAL2: LayerId = LayerId(13);
const TEXT: LayerId = LayerId(14);
const POLY: LayerId = LayerId(15);
const METAL3: LayerId = LayerId(16);

/// A design for a process with two metals, a via between them and a text layer. The same cuts also join
/// poly to a third metal.
struct Design {
    database: Database,
    library: LibraryId,
}

impl Design {
    fn new() -> Self {
        let mut database = Database::new().unwrap();
        let library = database.create_library("analog").unwrap();
        Self { database, library }
    }

    fn cell(&mut self, name: &str) -> (CellId, ViewId) {
        let cell = self.database.create_cell(self.library, name).unwrap();
        (cell, self.database.add_view(cell, ViewKind::Layout).unwrap())
    }

    fn add(&mut self, view: ViewId, layer: LayerId, [x0, y0, x1, y1]: [i64; 4]) -> u64 {
        self.database.insert_shape(view, layer, rect(x0, y0, x1, y1)).unwrap().0
    }

    fn label(&mut self, view: ViewId, layer: LayerId, (x, y): (i64, i64), text: &str) -> u64 {
        self.database.insert_shape(view, layer, Geometry::Label { at: Point { x, y }, text: text.into() }).unwrap().0
    }

    fn place(&mut self, view: ViewId, master: CellId, name: &str, (x, y): (i64, i64)) {
        self.database.place_instance(view, master, name, Transform { offset: Point { x, y }, ..Transform::default() }).unwrap();
    }

    fn array(&mut self, view: ViewId, master: CellId, name: &str, (columns, rows): (u32, u32), pitch: i64) {
        let array = ArraySpec { columns, rows, column_pitch: Point { x: pitch, y: 0 }, row_pitch: Point { x: 0, y: pitch } };
        self.database.place_array_instance(view, master, name, Transform::default(), array).unwrap();
    }

    fn save(&self, sandbox: &Sandbox) {
        write_package(sandbox);
        stdout(&sandbox.cli().args(["new", "amplifier", "--pdk", "process"]).output().unwrap());
        siliconcraft_storage::save(&sandbox.0.join("amplifier"), &self.database).unwrap();
    }
}

fn write_package(sandbox: &Sandbox) {
    let package = sandbox.0.join("process");
    fs::create_dir(&package).unwrap();
    let metadata = "schema = 1\nname = 'example'\nversion = '1.0'\nprocess = 'Test process'\ngrid_nm = 1\nvias_file = 'vias.toml'\n";
    fs::write(package.join("pdk.toml"), metadata).unwrap();
    let layer = |(id, name, conducting): (LayerId, &str, bool)| {
        let id = id.0;
        format!("[[layers]]\nid = {id}\nname = '{name}'\ngds_layer = {id}\ngds_datatype = 0\npurpose = 'drawing'\nconducting = {conducting}\n")
    };
    let layers = [
        (METAL1, "metal1", true),
        (VIA1, "via1", false),
        (METAL2, "metal2", true),
        (TEXT, "cell text", false),
        (POLY, "poly", true),
        (METAL3, "metal3", true),
    ];
    fs::write(package.join("layers.toml"), layers.map(layer).concat()).unwrap();
    let via = |(name, bottom, top): (&str, LayerId, LayerId)| {
        let (bottom, top) = (bottom.0, top.0);
        format!("[[vias]]\nname = '{name}'\nbottom = {bottom}\ncut = 12\ntop = {top}\ncut_size_nm = 2\ncut_spacing_nm = 2\n")
    };
    fs::write(package.join("vias.toml"), [("via1", METAL1, METAL2), ("deep", POLY, METAL3)].map(via).concat()).unwrap();
}

/// Run `nets` and check its exit code. Its output is a report, so nothing goes to standard error.
pub(super) fn nets(sandbox: &Sandbox, cell: &str, extra: &[&str], code: i32) -> String {
    let output = on_cell(sandbox, "nets", cell, &[&PDK[..], extra].concat());
    assert_eq!(output.status.code(), Some(code), "{}", String::from_utf8_lossy(&output.stderr));
    assert!(output.stderr.is_empty());
    String::from_utf8(output.stdout).unwrap()
}

pub(super) fn nets_json(sandbox: &Sandbox, cell: &str, code: i32) -> Value {
    serde_json::from_str(&nets(sandbox, cell, &["--json"], code)).unwrap()
}

/// The lines after a title that are indented.
pub(super) fn section<'a>(text: &'a str, title: &str) -> Vec<&'a str> {
    text.lines().skip_while(|line| *line != title).skip(1).take_while(|line| line.starts_with("  ")).collect()
}

/// A cell with a stack of both metals and its own labels.
fn stack(design: &mut Design) -> (CellId, [u64; 3]) {
    let (cell, view) = design.cell("STACK");
    let shapes = [(METAL1, [0, 0, 10, 10]), (VIA1, [4, 4, 6, 6]), (METAL2, [0, 0, 10, 10])].map(|(layer, bounds)| design.add(view, layer, bounds));
    design.label(view, METAL1, (1, 1), "OUT");
    design.label(view, METAL2, (1, 1), "IN");
    (cell, shapes)
}

#[test]
fn a_short_through_an_array_is_told_as_a_chain_of_named_shapes() {
    let sandbox = Sandbox::new();
    let mut design = Design::new();
    let (cell, [bottom, cut, _]) = stack(&mut design);
    let (middle, middle_view) = design.cell("ROW");
    design.array(middle_view, cell, "stacks", (3, 1), 20);
    let (_, view) = design.cell("TOP");
    design.place(view, middle, "X1", (100, 0));
    // Metal over the last stack, and metal under the middle one.
    let over = design.add(view, METAL2, [140, 0, 200, 10]);
    let points = [(120, 0), (150, 0), (150, 10), (140, 10), (140, 6), (120, 6)].map(|(x, y)| Point { x, y }).to_vec();
    let under = design.database.insert_shape(view, METAL1, Geometry::Polygon(Polygon { points })).unwrap().0;
    design.label(view, METAL2, (200, 0), "VSS");
    design.label(view, METAL1, (135, 5), "VDD");
    design.save(&sandbox);
    let before = siliconcraft_storage::load(&sandbox.0.join("amplifier")).unwrap().1;

    let report = nets_json(&sandbox, "TOP", 2);
    let placed = |column: u64, id: u64, layer: u64, name: &str, bounds: Value| {
        let path = json!([{"instance": "X1"}, {"instance": "stacks", "column": column, "row": 0}]);
        json!({"path": path, "library": "analog", "cell": "STACK", "id": id, "layer": layer, "layer_name": name, "bounds_nm": bounds})
    };
    let own = |id: u64, layer: u64, name: &str, bounds: Value| json!({"path": [], "library": "analog", "cell": "TOP", "id": id, "layer": layer, "layer_name": name, "bounds_nm": bounds});
    let drawn_over = own(over, 13, "metal2", json!([[140, 0], [200, 10]]));
    let drawn_under = own(under, 11, "metal1", json!([[120, 0], [150, 10]]));
    let info = summary(&sandbox.cli().args(["info", "amplifier", "--json"]).output().unwrap());
    let scope = report["scope"].as_array().unwrap();
    assert!(scope[0].as_str().unwrap().contains("not LVS") && scope[1].as_str().unwrap().contains("A cell that places this one"));
    let expected = json!({
        "library": "analog",
        "cell": "TOP",
        "status": "found",
        "coverage": {"names": 2, "names_in_several_places": 0},
        "counts": {
            "nets": 2, "named_nets": 1, "unnamed_nets": 1, "shorts": 1, "opens": 0, "labels_on_no_net": 0, "dangling_cuts": 0,
            "shapes_without_area": 0, "labels_in_placed_cells": 6,
        },
        "shorts": [{
            "net": 0,
            "names": ["VDD", "VSS"],
            "between": ["VDD", "VSS"],
            "chain_length": 3,
            "chain": [drawn_under, placed(2, cut, 12, "via1", json!([[144, 4], [146, 6]])), drawn_over],
        }],
        "opens": [],
        "labels_on_no_net": [],
        "dangling_cuts": [],
        "shapes_without_area": [],
        "named_nets": [{"net": 0, "names": ["VDD", "VSS"], "shape_count": 8, "first_shape": drawn_over}],
        "unnamed_nets": [{"net": 1, "names": [], "shape_count": 3, "first_shape": placed(0, bottom, 11, "metal1", json!([[100, 0], [110, 10]]))}],
        "left_out": {},
        "scope": scope,
        "revision": info["revision"],
        "technology": info["technology"],
        "tool": {"name": "SiliconCraft connectivity", "version": env!("CARGO_PKG_VERSION")},
    });
    assert_eq!(report, expected);

    let text = nets(&sandbox, "TOP", &[], 2);
    let title = format!("Nets of cell \"TOP\" in library \"analog\" at revision {}", info["revision"]);
    assert_eq!(text.lines().next(), Some(title.as_str()));
    let chain = [
        "  net 0 has the names \"VDD\", \"VSS\". 3 shape(s) from \"VDD\" to \"VSS\":".to_owned(),
        format!("    shape {under} on metal1, (120, 0) to (150, 10) nm"),
        format!("    X1/stacks[2,0]/shape {cut} of cell \"STACK\" on via1, (144, 4) to (146, 6) nm"),
        format!("    shape {over} on metal2, (140, 0) to (200, 10) nm"),
    ];
    assert_eq!(section(&text, "Shorts"), chain);
    assert_eq!(section(&text, "Named nets"), ["  net 0 \"VDD\", \"VSS\": 8 shape(s)"]);
    for expected in [
        "Found 1 short(s), 0 open(s) and 0 loose end(s)",
        "Shorts checked between 2 names",
        "Opens not checked: they show for a name with labels on conductors in two places, and this cell has none",
        "2 net(s), 1 with a name",
        "1 net(s) without a name are not listed",
        "6 label(s) inside placed cells name no net here",
        "It is not LVS. Diffusion stays connected under a gate",
        "Technology example 1.0",
    ] {
        assert!(text.contains(expected), "{expected:?} is not in {text}");
    }
    assert!(!text.contains("could still connect the pieces"), "there is no open to qualify");

    // The labels of the placed cell name its nets when it is the listed cell.
    let own = nets_json(&sandbox, "STACK", 2);
    assert_eq!(own["shorts"][0]["between"], json!(["IN", "OUT"]));
    assert_eq!(own["counts"]["labels_in_placed_cells"], 0);
    assert_eq!(siliconcraft_storage::load(&sandbox.0.join("amplifier")).unwrap().1, before, "the command changes nothing");
}

#[test]
fn opens_and_loose_ends_are_listed_with_their_reasons() {
    let sandbox = Sandbox::new();
    let mut design = Design::new();
    let (pad, pad_view) = design.cell("PAD");
    let square = design.add(pad_view, METAL1, [0, 0, 10, 10]);
    let line = design.add(pad_view, METAL1, [0, 20, 0, 30]);
    let inner = design.label(pad_view, METAL1, (15, 15), "pin");
    let (_, view) = design.cell("TOP");
    design.array(view, pad, "pads", (2, 1), 20);
    let cut = design.add(view, VIA1, [5, 5, 7, 7]);
    let stray = design.add(view, VIA1, [50, 50, 52, 52]);
    design.add(view, METAL1, [30, 10, 40, 20]); // touches the second pad at a corner
    for x in [0, 1, 20] {
        design.label(view, METAL1, (x, 0), "VDD");
    }
    let between = design.label(view, METAL1, (30, 10), "either");
    let text_label = design.label(view, TEXT, (0, 0), "PAD row");
    let (_, partial_view) = design.cell("PARTIAL");
    for layer in [METAL1, METAL2, POLY] {
        design.add(partial_view, layer, [0, 0, 10, 10]);
    }
    let partial = design.add(partial_view, VIA1, [4, 4, 6, 6]);
    let (_, split_view) = design.cell("SPLIT");
    for x in (0..500).step_by(20) {
        design.add(split_view, METAL1, [x, 0, x + 10, 10]);
        design.label(split_view, METAL1, (x, 0), "VDD");
    }
    design.save(&sandbox);

    let text = nets(&sandbox, "TOP", &[], 2);
    let expected = [
        ("Opens", vec!["  \"VDD\" is in 2 pieces: net 1 at (0, 0) nm, net 2 at (20, 0) nm".to_owned()]),
        ("Named nets", vec!["  net 1 \"VDD\": 1 shape(s)".to_owned(), "  net 2 \"VDD\": 1 shape(s)".to_owned()]),
        (
            "Labels on no net",
            vec![
                format!("  \"either\" at (30, 10) nm, shape {between} on metal1: nets 0 and 2 meet there without connecting"),
                format!("  \"PAD row\" at (0, 0) nm, shape {text_label} on \"cell text\": its layer does not conduct"),
                format!("  \"pin\" at (15, 15) nm, pads[0,0]/shape {inner} of cell \"PAD\" on metal1: no conductor of its layer is there"),
            ],
        ),
        (
            "Cuts that leave a conductor apart or cover none",
            vec![
                format!("  shape {cut} on via1, (5, 5) to (7, 7) nm: covers metal1 and joins nothing"),
                format!("  shape {stray} on via1, (50, 50) to (52, 52) nm: covers no conductor"),
            ],
        ),
        (
            "Shapes without area, which connect nothing",
            vec![format!("  pads[0,0]/shape {line} of cell \"PAD\" on metal1"), format!("  pads[1,0]/shape {line} of cell \"PAD\" on metal1")],
        ),
    ];
    for (title, lines) in expected {
        assert_eq!(section(&text, title), lines);
    }
    assert!(text.contains("Found 0 short(s), 1 open(s) and 7 loose end(s)"), "{text}");
    assert!(text.contains("Shorts not checked: they show between two names, and the labels of this cell give 1"), "{text}");
    assert!(text.contains("Opens checked for 1 name(s) with labels in more than one place"), "{text}");
    assert!(text.contains("A cell that places this one could still connect the pieces of an open"), "{text}");

    let report = nets_json(&sandbox, "TOP", 2);
    let piece = |net: u64, x: i64| json!({"net": net, "label_at_nm": [x, 0], "names": ["VDD"]});
    assert_eq!(report["opens"], json!([{"name": "VDD", "pieces": [piece(1, 0), piece(2, 20)]}]));
    let reasons = report["labels_on_no_net"].as_array().unwrap().iter().map(|label| (&label["id"], &label["reason"], &label["at_nm"]));
    assert_eq!(
        reasons.collect::<Vec<_>>(),
        [
            (&json!(between), &json!("between_nets"), &json!([30, 10])),
            (&json!(text_label), &json!("layer_not_conducting"), &json!([0, 0])),
            (&json!(inner), &json!("no_conductor"), &json!([15, 15])),
        ]
    );
    assert_eq!(report["labels_on_no_net"][0]["nets"], json!([0, 2]));
    let cuts = report["dangling_cuts"].as_array().unwrap().iter().map(|cut| (&cut["id"], &cut["covers_layers"], &cut["joins_layers"]));
    assert_eq!(cuts.collect::<Vec<_>>(), [(&json!(cut), &json!([11]), &json!([])), (&json!(stray), &json!([]), &json!([]))]);
    assert_eq!(report["shapes_without_area"][1]["path"], json!([{"instance": "pads", "column": 1, "row": 0}]));
    assert_eq!(report["shapes_without_area"][1]["bounds_nm"], Value::Null);
    assert_eq!(report["named_nets"][0]["first_shape"]["id"], square);
    assert_eq!(report["counts"]["labels_in_placed_cells"], 2, "one is on a net and one is not");

    let text = nets(&sandbox, "PARTIAL", &[], 2);
    let line = format!("  shape {partial} on via1, (4, 4) to (6, 6) nm: joins metal1, metal2 and leaves poly apart");
    assert_eq!(section(&text, "Cuts that leave a conductor apart or cover none"), [line]);
    let report = nets_json(&sandbox, "PARTIAL", 2);
    assert_eq!((&report["dangling_cuts"][0]["covers_layers"], &report["dangling_cuts"][0]["joins_layers"]), (&json!([11, 13, 15]), &json!([11, 13])));

    // An open or a cut alone can be completed from a higher cell as well.
    let split = nets(&sandbox, "SPLIT", &[], 2);
    for text in [&text, &split] {
        assert!(text.contains("A cell that places this one could still connect the pieces of an open, or complete the via of a cut."), "{text}");
    }
    let open = section(&split, "Opens")[0];
    assert!(open.starts_with("  \"VDD\" is in 25 pieces: net 0 at (0, 0) nm, net 1 at (20, 0) nm, "), "{open}");
    assert!(open.ends_with("net 19 at (380, 0) nm and 5 more"), "{open}");
}

#[test]
fn a_clean_exit_needs_names_that_could_have_shown_a_problem() {
    let sandbox = Sandbox::new();
    let mut design = Design::new();
    let (cell, _) = stack(&mut design);
    let (_, bare) = design.cell("BARE");
    design.place(bare, cell, "X1", (0, 0));
    let (_, single) = design.cell("SINGLE");
    design.add(single, METAL1, [0, 0, 10, 10]);
    design.label(single, METAL1, (0, 0), "VDD");
    let (_, double) = design.cell("DOUBLE");
    design.add(double, METAL1, [0, 0, 10, 10]);
    for _ in 0..2 {
        design.label(double, METAL1, (0, 0), "VDD");
    }
    let (_, clean) = design.cell("CLEAN");
    design.add(clean, METAL1, [0, 0, 10, 10]);
    design.add(clean, METAL1, [20, 0, 30, 10]);
    for (x, name) in [(0, "VDD"), (10, "VDD"), (20, "VSS")] {
        design.label(clean, METAL1, (x, 0), name);
    }
    design.cell("EMPTY");
    design.save(&sandbox);

    for (cell, names) in [("BARE", 0), ("SINGLE", 1), ("DOUBLE", 1), ("EMPTY", 0)] {
        let text = nets(&sandbox, cell, &[], 2);
        assert!(text.contains("Not checked: the labels of this cell name a net in fewer than two places"), "{text}");
        assert!(text.contains(&format!("Shorts not checked: they show between two names, and the labels of this cell give {names}")), "{text}");
        assert!(text.contains("Opens not checked"), "{text}");
        let report = nets_json(&sandbox, cell, 2);
        assert_eq!((&report["status"], &report["coverage"]["names"]), (&json!("not_checked"), &json!(names)));
    }
    let text = nets(&sandbox, "CLEAN", &[], 0);
    assert!(text.contains("Found no short or open between the names of this cell, and no loose ends"), "{text}");
    assert!(
        text.contains("Shorts checked between 2 names\nOpens checked for 1 name(s) with labels in more than one place\n2 net(s), 2 with a name\n"),
        "{text}"
    );
    assert!(text.contains("It is not LVS"), "{text}");
    let report = nets_json(&sandbox, "CLEAN", 0);
    assert_eq!((&report["status"], &report["coverage"]), (&json!("nothing_found"), &json!({"names": 2, "names_in_several_places": 1})));
}

#[test]
fn the_verdict_names_only_what_the_labels_could_show() {
    let sandbox = Sandbox::new();
    let mut design = Design::new();
    let no_opens = "Opens not checked: they show for a name with labels on conductors in two places, and this cell has none";
    let no_shorts = "Shorts not checked: they show between two names, and the labels of this cell give 1";
    // Labels by their place, on wires at 0 to 10 and 20 to 30.
    type Labels = &'static [(i64, &'static str)];
    let cases: [(&str, Labels, &str, &str); 3] = [
        ("ONCE", &[(0, "VDD"), (20, "VSS")], "Found no short between the names of this cell, and no loose ends", no_opens),
        ("TWICE", &[(0, "VDD"), (10, "VDD")], "Found no open in the names of this cell, and no loose ends", no_shorts),
        // The second label has lost its wire, so its name cannot show the open.
        ("LOST", &[(0, "VDD"), (15, "VDD")], "Found 0 short(s), 0 open(s) and 1 loose end(s)", no_opens),
    ];
    for (cell, labels, ..) in &cases {
        let (_, view) = design.cell(cell);
        design.add(view, METAL1, [0, 0, 10, 10]);
        design.add(view, METAL1, [20, 0, 30, 10]);
        for &(x, name) in *labels {
            design.label(view, METAL1, (x, 0), name);
        }
    }
    design.save(&sandbox);
    for (cell, _, verdict, unchecked) in cases {
        let text = nets(&sandbox, cell, &[], if cell == "LOST" { 2 } else { 0 });
        assert_eq!(text.lines().nth(1), Some(verdict));
        assert!(text.lines().any(|line| line == unchecked), "{text}");
    }
}

/// LVS and the netlists take `gnd` and `0` for one net, and so does this command.
#[test]
fn the_ground_is_one_name_however_its_labels_write_it() {
    let sandbox = Sandbox::new();
    let mut design = Design::new();
    // Labels by their place, on wires at 0 to 10, 20 to 30 and 40 to 50.
    type Labels = &'static [(i64, &'static str)];
    let cases: [(&str, Labels); 7] = [
        ("JOINED", &[(0, "gnd"), (10, "0")]),
        ("APART", &[(0, "gnd"), (20, "0"), (25, "GND"), (40, "Gnd")]),
        ("SUPPLY", &[(0, "vdd"), (20, "VDD"), (21, "vdd")]),
        ("SHORT", &[(0, "0"), (2, "gnd"), (5, "out"), (7, "OUT")]),
        ("ONE POINT", &[(0, "0"), (0, "gnd")]),
        ("ONE WAY", &[(0, "gnd"), (20, "gnd"), (40, "vdd")]),
        ("ACCENT", &[(0, "\u{e9}"), (2, "\u{c9}"), (20, "vdd"), (22, "VDD")]),
    ];
    for (cell, labels) in cases {
        let (_, view) = design.cell(cell);
        for x in [0, 20, 40] {
            design.add(view, METAL1, [x, 0, x + 10, 10]);
        }
        for &(x, name) in labels {
            design.label(view, METAL1, (x, 0), name);
        }
    }
    design.save(&sandbox);
    let note = "Names that differ only in the case of the letters A to Z are one name, and so are 0 and gnd, the ground.";
    let has_note = |text: &str| text.lines().any(|line| line == note);

    // One net with both is no short, and its two labels are one name in two places.
    let text = nets(&sandbox, "JOINED", &[], 0);
    assert_eq!(text.lines().nth(1), Some("Found no open in the names of this cell, and no loose ends"));
    assert!(text.contains("the labels of this cell give 1\nOpens checked for 1 name(s) with labels in more than one place\n"), "{text}");
    assert_eq!((section(&text, "Shorts").len(), section(&text, "Named nets")), (0, vec!["  net 0 \"0\", \"gnd\": 1 shape(s)"]));
    assert!(has_note(&text), "{text}");
    let report = nets_json(&sandbox, "JOINED", 0);
    assert_eq!((&report["status"], &report["coverage"]), (&json!("nothing_found"), &json!({"names": 1, "names_in_several_places": 1})));
    assert_eq!((&report["shorts"], &report["opens"], &report["named_nets"][0]["names"]), (&json!([]), &json!([]), &json!(["0", "gnd"])));

    // On metal that does not connect they are an open.
    let text = nets(&sandbox, "APART", &[], 2);
    let line = "  \"0\", \"GND\", \"Gnd\", \"gnd\" are names of one net, the ground, which is in 3 pieces: net 0 at (0, 0) nm (\"gnd\"), \
                net 1 at (20, 0) nm (\"0\", \"GND\"), net 2 at (40, 0) nm (\"Gnd\")";
    assert_eq!((section(&text, "Opens"), section(&text, "Shorts").len()), (vec![line], 0));
    assert!(text.contains("Found 0 short(s), 1 open(s) and 0 loose end(s)") && has_note(&text), "{text}");
    let report = nets_json(&sandbox, "APART", 2);
    let piece = |net: u64, x: i64, names: &[&str]| json!({"net": net, "label_at_nm": [x, 0], "names": names});
    assert_eq!(report["opens"], json!([{"name": "0", "pieces": [piece(0, 0, &["gnd"]), piece(1, 20, &["0", "GND"]), piece(2, 40, &["Gnd"])]}]));
    assert_eq!((&report["counts"]["shorts"], &report["coverage"]["names"]), (&json!(0), &json!(1)));

    // Other names differ in letter case only.
    let text = nets(&sandbox, "SUPPLY", &[], 2);
    let line = "  \"VDD\", \"vdd\" are names of one net, which is in 2 pieces: net 0 at (0, 0) nm (\"vdd\"), net 1 at (20, 0) nm (\"VDD\", \"vdd\")";
    assert_eq!((section(&text, "Opens"), has_note(&text)), (vec![line], true));

    // A short with another net is told once, by the labels at the ends of its chain.
    let text = nets(&sandbox, "SHORT", &[], 2);
    assert_eq!(section(&text, "Shorts")[0], "  net 0 has the names \"0\", \"OUT\", \"gnd\", \"out\". 1 shape(s) from \"0\" to \"OUT\":");
    assert!(text.contains("Shorts checked between 2 names") && has_note(&text), "{text}");
    assert_eq!(nets_json(&sandbox, "SHORT", 2)["counts"]["shorts"], 1);

    // Two ways to write one name at one point could not have shown anything.
    let text = nets(&sandbox, "ONE POINT", &[], 2);
    assert!(text.contains("Not checked: the labels of this cell name a net in fewer than two places"), "{text}");
    assert_eq!(nets_json(&sandbox, "ONE POINT", 2)["coverage"], json!({"names": 1, "names_in_several_places": 0}));

    // Nothing is explained if every name is written in one way.
    let text = nets(&sandbox, "ONE WAY", &[], 2);
    assert_eq!(section(&text, "Opens"), ["  \"gnd\" is in 2 pieces: net 0 at (0, 0) nm, net 1 at (20, 0) nm"]);
    assert!(!text.contains("are one name"), "{text}");

    // Letters beyond A to Z keep their case, as in LVS, so the note must not say that these two are one name.
    let text = nets(&sandbox, "ACCENT", &[], 2);
    assert_eq!(section(&text, "Shorts")[0], "  net 0 has the names \"\u{c9}\", \"\u{e9}\". 1 shape(s) from \"\u{c9}\" to \"\u{e9}\":");
    assert!(has_note(&text), "{text}");
}

#[test]
fn a_large_design_is_summarised_in_the_text_and_complete_in_the_json() {
    let sandbox = Sandbox::new();
    let mut design = Design::new();
    let (square, square_view) = design.cell("SQUARE");
    design.add(square_view, METAL1, [0, 0, 10, 10]);
    design.add(square_view, VIA1, [2, 2, 4, 4]);
    let (_, view) = design.cell("TOP");
    design.array(view, square, "squares", (50, 60), 20);
    // A wire of 30 abutting pieces with a name at each end, and 25 names in two places.
    for x in 0..30 {
        design.add(view, METAL2, [10 * x, -20, 10 * x + 10, -10]);
    }
    design.label(view, METAL2, (0, -20), "first");
    design.label(view, METAL2, (300, -20), "last");
    for column in 0..25 {
        for row in 0..2 {
            design.label(view, METAL1, (20 * column, 20 * row), &format!("n{column:02}"));
        }
    }
    design.save(&sandbox);

    let text = nets(&sandbox, "TOP", &[], 2);
    assert!(text.lines().count() < 100, "{text}");
    assert!(text.contains("Found 1 short(s), 25 open(s) and 3000 loose end(s)"), "{text}");
    assert!(text.contains("3001 net(s), 51 with a name") && text.contains("2950 net(s) without a name are not listed. Use --json"), "{text}");
    for (title, more) in [("Named nets", 31), ("Opens", 5), ("Cuts that leave a conductor apart or cover none", 2980)] {
        let lines = section(&text, title);
        assert_eq!((lines.len(), *lines.last().unwrap()), (21, format!("  and {more} more. Use --json to list them").as_str()));
    }
    let chain = section(&text, "Shorts");
    assert!(chain[0].ends_with("30 shape(s) from \"first\" to \"last\":"), "{chain:?}");
    assert_eq!((chain.len(), chain[6]), (12, "    and 20 more in between. Use --json to list them"));
    assert!(chain[5].ends_with("(40, -20) to (50, -10) nm") && chain[7].ends_with("(250, -20) to (260, -10) nm"), "{chain:?}");

    let report = nets_json(&sandbox, "TOP", 2);
    let count = |list: &Value| list.as_array().unwrap().len();
    assert_eq!([count(&report["named_nets"]), count(&report["unnamed_nets"]), count(&report["opens"])], [51, 2950, 25]);
    assert_eq!([count(&report["dangling_cuts"]), count(&report["shorts"][0]["chain"])], [3000, 30]);
    assert_eq!(report["shorts"][0]["chain_length"], 30);
    assert_eq!(report["left_out"], json!({}));
}

#[test]
fn unusual_names_stay_readable_and_cannot_be_mistaken_for_a_path() {
    let sandbox = Sandbox::new();
    let mut design = Design::new();
    let (cell, view) = design.cell("a\"b");
    let line = design.add(view, METAL1, [0, 0, 10, 0]);
    let (_, top) = design.cell("TOP");
    design.place(top, cell, "X1/X2[0,1]", (0, 0));
    design.place(top, cell, "\u{1b}[31mred", (0, 0));
    let long = "n".repeat(300);
    design.place(top, cell, &long, (0, 0));
    let label = design.label(top, METAL1, (0, 0), &long);
    design.save(&sandbox);

    let text = nets(&sandbox, "TOP", &[], 2);
    let lines = section(&text, "Shapes without area, which connect nothing");
    let cut = "n".repeat(200);
    assert_eq!(
        lines,
        [
            format!("  \"X1/X2[0,1]\"/shape {line} of cell \"a\\\"b\" on metal1"),
            format!("  \"\\u{{1b}}[31mred\"/shape {line} of cell \"a\\\"b\" on metal1"),
            format!("  \"{cut}\".../shape {line} of cell \"a\\\"b\" on metal1"),
        ]
    );
    assert_eq!(
        section(&text, "Labels on no net"),
        [format!("  \"{cut}\"... at (0, 0) nm, shape {label} on metal1: no conductor of its layer is there")]
    );
    let report = nets_json(&sandbox, "TOP", 2);
    assert_eq!(report["labels_on_no_net"][0]["text"], long);
    assert_eq!(report["shapes_without_area"][0]["path"][0]["instance"], "X1/X2[0,1]");
}

#[test]
fn a_deep_path_is_shortened_in_the_text_and_whole_in_the_json() {
    let sandbox = Sandbox::new();
    let mut design = Design::new();
    for (top, levels) in [("DEEP", 40), ("WHOLE", 11)] {
        let (_, mut view) = design.cell(top);
        for level in 0..levels {
            let (cell, inside) = design.cell(&format!("{top}{level}"));
            design.place(view, cell, &format!("L{level}"), (0, 0));
            view = inside;
        }
        design.add(view, METAL1, [0, 0, 10, 0]);
    }
    design.save(&sandbox);

    let title = "Shapes without area, which connect nothing";
    let text = nets(&sandbox, "DEEP", &[], 2);
    let line = section(&text, title)[0];
    assert!(line.starts_with("  L0/L1/L2/L3/L4/(30 more)/L35/L36/L37/L38/L39/shape "), "{line}");
    let text = nets(&sandbox, "WHOLE", &[], 2);
    let line = section(&text, title)[0];
    assert!(line.starts_with("  L0/L1/L2/L3/L4/L5/L6/L7/L8/L9/L10/shape "), "{line}");
    let report = nets_json(&sandbox, "DEEP", 2);
    let path = report["shapes_without_area"][0]["path"].as_array().unwrap();
    assert!(path.iter().map(|step| &step["instance"]).eq(&(0..40).map(|level| json!(format!("L{level}"))).collect::<Vec<_>>()));
}

#[test]
fn a_cell_from_another_library_is_named_with_its_library() {
    let sandbox = Sandbox::new();
    let mut design = Design::new();
    let (_, view) = design.cell("INV");
    let own = std::mem::replace(&mut design.library, design.database.create_library("standard cells").unwrap());
    let (master, inside) = design.cell("INV");
    let line = design.add(inside, METAL1, [0, 0, 10, 0]);
    design.library = own;
    design.place(view, master, "X1", (0, 0));
    design.save(&sandbox);

    let text = nets(&sandbox, "INV", &[], 2);
    let expected = format!("  X1/shape {line} of cell \"INV\" in library \"standard cells\" on metal1");
    assert_eq!(section(&text, "Shapes without area, which connect nothing"), [expected]);
    let shape = &nets_json(&sandbox, "INV", 2)["shapes_without_area"][0];
    assert_eq!((&shape["cell"], &shape["library"]), (&json!("INV"), &json!("standard cells")));
}

#[test]
fn json_that_reaches_its_limit_keeps_the_findings_and_counts_the_rest() {
    let sandbox = Sandbox::new();
    let mut design = Design::new();
    let (square, square_view) = design.cell("SQUARE");
    design.add(square_view, METAL1, [0, 0, 10, 10]);
    let (_, view) = design.cell("TOP");
    // Sixteen entries of a little over 4 MiB reach the limit of 64 MiB.
    let long = "n".repeat(4 << 20);
    design.array(view, square, &long, (24, 1), 20);
    design.label(view, METAL1, (0, 0), "VDD");
    design.add(view, VIA1, [0, 50, 2, 52]);
    design.save(&sandbox);

    let report = nets_json(&sandbox, "TOP", 2);
    let count = |list: &str| report[list].as_array().unwrap().len();
    assert_eq!([count("named_nets"), count("dangling_cuts"), count("unnamed_nets")], [1, 1, 15]);
    assert_eq!(report["left_out"], json!({"unnamed_nets": 8}));
    assert_eq!((&report["counts"]["nets"], &report["counts"]["unnamed_nets"]), (&json!(24), &json!(23)));
}

#[test]
fn nets_that_cannot_be_extracted_are_an_error_and_not_a_report() {
    let sandbox = Sandbox::new();
    let mut design = Design::new();
    let (slanted, slanted_view) = design.cell("SLANTED");
    let points = [(0, 0), (90, 0), (180, 90)].map(|(x, y)| Point { x, y }).to_vec();
    let wire = Geometry::Path(WirePath { points, width: 20, end: PathEnd::Flush });
    let wire = design.database.insert_shape(slanted_view, METAL1, wire).unwrap().0;
    let (_, top) = design.cell("TOP");
    design.place(top, slanted, "X1", (0, 0));
    design.save(&sandbox);

    for extra in [&[][..], &["--json"]] {
        let refused = on_cell(&sandbox, "nets", "TOP", &[&PDK[..], extra].concat());
        assert_eq!(refused.status.code(), Some(1));
        let reason = stderr(&refused);
        assert!(reason.contains(&format!("shape {wire} in cell \"SLANTED\"")), "{reason}");
        assert!(reason.contains("The edges of a sloped wire are not at whole nanometres; draw it as a polygon"), "{reason}");
    }
    let failure = |output: Output, reason: &str| {
        assert_eq!(output.status.code(), Some(1));
        assert!(stderr(&output).contains(reason), "{}", stderr(&output));
    };
    failure(on_cell(&sandbox, "nets", "MISSING", &PDK), "MISSING");
    failure(on_cell(&sandbox, "nets", "TOP", &[]), "--pdk is required to load the project's layers and vias");
    failure(sandbox.cli().args(["nets", "amplifier", "TOP"]).args(PDK).output().unwrap(), "--library is required");
    failure(sandbox.cli().args(["nets", "amplifier", "--library", "analog"]).args(PDK).output().unwrap(), "a cell name is required");
    failure(on_cell(&sandbox, "nets", "TOP", &[&PDK[..], &["--layer", "11"]].concat()), "unexpected option \"--layer\"");

    // A project without a package has no layers or vias to go by.
    stdout(&sandbox.cli().args(["new", "unbound"]).output().unwrap());
    siliconcraft_storage::save(&sandbox.0.join("unbound"), &design.database).unwrap();
    let unbound = sandbox.cli().args(["nets", "unbound", "TOP", "--library", "analog"]).args(PDK).output().unwrap();
    failure(unbound, "the project has no PDK package");

    fs::write(sandbox.0.join("process/vias.toml"), "vias = []").unwrap();
    failure(on_cell(&sandbox, "nets", "TOP", &PDK), "the same name and version, but not the same files");
}
