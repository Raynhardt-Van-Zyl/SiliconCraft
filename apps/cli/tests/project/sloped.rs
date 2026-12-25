//! `nets`, `lvs`, `probe` and `drc` on cells with sloped edges that come from a GDSII file.

use super::lvs::{has_lines, inverter};
use super::nets::section;
use super::schematic::{PDK as PACKAGE, WORK_PDK, act, load, run, schematic_of_the_drawn_inverter};
use super::*;

const GATE: u32 = 2;
const CONTACT: u32 = 10;
const METAL1: u32 = 11;
const VIA1: u32 = 12;
const METAL2: u32 = 13;

/// The gate of both transistors as one polygon that bends between them.
const BENT: [(i64, i64); 6] = [(100, -20), (200, -20), (200, 300), (250, 350), (250, 920), (100, 920)];

fn outline(points: &[(i64, i64)]) -> Geometry {
    Geometry::Polygon(Polygon { points: points.iter().map(|&(x, y)| Point { x, y }).collect() })
}

/// A rectangle without its corners.
fn chamfered([x0, y0, x1, y1]: [i64; 4], cut: i64) -> Geometry {
    outline(&[(x0 + cut, y0), (x1 - cut, y0), (x1, y0 + cut), (x1, y1 - cut), (x1 - cut, y1), (x0 + cut, y1), (x0, y1 - cut), (x0, y0 + cut)])
}

fn label(x: i64, y: i64, text: &str) -> Geometry {
    Geometry::Label { at: Point { x, y }, text: text.into() }
}

/// The inverter with octagons for its contacts and metal, a gate that bends, and a tap wire at 45 degrees.
fn sloped_inverter() -> Vec<(u32, Geometry)> {
    let (shapes, labels) = inverter();
    let shapes = shapes.into_iter().filter_map(|(layer, area)| match (layer, area) {
        (GATE, [100, -20, ..]) => Some((layer, outline(&BENT))),
        (GATE, _) => None,
        (METAL1, [540, -200, ..]) => Some((layer, outline(&[(380, -100), (420, -100), (580, 60), (580, 100), (540, 100), (540, 60)]))),
        (METAL1, _) => Some((layer, chamfered(area, 8))),
        (CONTACT, _) => Some((layer, chamfered(area, 6))),
        (_, [x0, y0, x1, y1]) => Some((layer, rect(x0, y0, x1, y1))),
    });
    shapes.chain(labels.into_iter().map(|(layer, [x, y], text)| (layer, label(x, y, text)))).collect()
}

/// Two wires at 45 degrees with 1 nm between their edges, the first of them with an octagonal cut to a wire of the second
/// metal that turns back at 45 degrees.
fn wires() -> Vec<(u32, Geometry)> {
    vec![
        (METAL1, outline(&[(0, 0), (60, 0), (460, 400), (400, 400)])),
        (VIA1, chamfered([415, 375, 435, 395], 4)),
        (METAL2, outline(&[(400, 380), (800, -20), (860, -20), (460, 380)])),
        (METAL1, outline(&[(61, 0), (101, 0), (501, 400), (461, 400)])),
        (METAL1, label(30, 10, "A")),
        (METAL2, label(820, 0, "A")),
        (METAL1, label(80, 10, "B")),
    ]
}

/// Add cells to the library `traced` of the project `chip` through a GDSII file for each. The IDs of the shapes are in the order
/// of the shapes.
fn import(sandbox: &Sandbox, cells: &[(&str, Vec<(u32, Geometry)>)]) -> Vec<Vec<u64>> {
    let mut drawn = Database::new().unwrap();
    let library = drawn.create_library("drawn").unwrap();
    for (name, shapes) in cells {
        let cell = drawn.create_cell(library, name).unwrap();
        let view = drawn.add_view(cell, ViewKind::Layout).unwrap();
        for (layer, geometry) in shapes {
            drawn.insert_shape(view, LayerId(*layer), geometry.clone()).unwrap();
        }
    }
    run(sandbox, &format!("new other --pdk {PACKAGE}"), 0);
    siliconcraft_storage::save(&sandbox.0.join("other"), &drawn).unwrap();
    run(sandbox, "add-library chip traced", 0);
    for (name, _) in cells {
        run(sandbox, &format!("export-gds other {name} {name}.gds --library drawn --pdk {PACKAGE}"), 0);
        run(sandbox, &format!("import-gds chip {name}.gds --library traced --pdk {PACKAGE}"), 0);
    }
    let database = load(sandbox);
    let traced = database.libraries().find(|library| library.name == "traced").unwrap().id;
    let shapes_of = |name: &str| {
        let view = database.find_view(database.find_cell(traced, name).unwrap(), ViewKind::Layout).unwrap().unwrap();
        database.view(view).unwrap().shapes.values().collect::<Vec<_>>()
    };
    let id = |name: &str, geometry: &Geometry| {
        let area = |geometry: &Geometry| match geometry {
            Geometry::Polygon(polygon) => (polygon.normalized().unwrap().points, None),
            Geometry::Rect(rect) => (rect.to_polygon().unwrap().normalized().unwrap().points, None),
            other => (vec![], Some(other.clone())),
        };
        shapes_of(name).iter().find(|shape| area(&shape.geometry) == area(geometry)).unwrap().id.0
    };
    cells.iter().map(|(name, shapes)| shapes.iter().map(|(_, geometry)| id(name, geometry)).collect()).collect()
}

const TRACED_PDK: &str = "--library traced --pdk pdks/example/1.0.0";

#[test]
fn nets_reads_wires_and_cuts_at_45_degrees_from_a_gdsii_file() {
    let sandbox = schematic_of_the_drawn_inverter();
    let mut faulty = wires();
    // A wire that touches B and shares a sloped edge with the first wire, and a cut with a corner on the metal.
    faulty.push((METAL1, outline(&[(60, 0), (61, 0), (111, 50), (110, 50)])));
    faulty.push((VIA1, outline(&[(860, -20), (880, -30), (880, -10)])));
    let ids = import(&sandbox, &[("CLEAN", wires()), ("FAULTY", faulty)]);

    let ask = |cell: &str, more: &str, code: i32| run(&sandbox, &format!("nets chip {cell} {TRACED_PDK}{more}"), code);
    let text = ask("CLEAN", "", 0);
    assert_eq!(section(&text, "Named nets"), ["  net 0 \"A\": 3 shape(s)", "  net 1 \"B\": 1 shape(s)"]);
    let report: Value = serde_json::from_str(&ask("CLEAN", " --json", 0)).unwrap();
    assert_eq!((&report["status"], &report["counts"]["nets"]), (&json!("nothing_found"), &json!(2)));
    let first = |net: usize| (&report["named_nets"][net]["first_shape"]["id"], &report["named_nets"][net]["first_shape"]["bounds_nm"]);
    assert_eq!(first(0), (&json!(ids[0][0]), &json!([[0, 0], [460, 400]])));
    assert_eq!(first(1), (&json!(ids[0][3]), &json!([[61, 0], [501, 400]])));

    let text = ask("FAULTY", "", 2);
    let [wire, other, bridge, cut] = [0, 3, 7, 8].map(|at| ids[1][at]);
    let shorts = [
        "  net 0 has the names \"A\", \"B\". 3 shape(s) from \"A\" to \"B\":".to_owned(),
        format!("    shape {wire} on metal1, (0, 0) to (460, 400) nm"),
        format!("    shape {bridge} on metal1, (60, 0) to (111, 50) nm"),
        format!("    shape {other} on metal1, (61, 0) to (501, 400) nm"),
    ];
    assert_eq!(section(&text, "Shorts"), shorts);
    assert!(text.contains(&format!("shape {cut} on via1, (860, -30) to (880, -10) nm: covers no conductor")), "{text}");
    let report: Value = serde_json::from_str(&ask("FAULTY", " --json", 2)).unwrap();
    let chain: Vec<_> = report["shorts"][0]["chain"].as_array().unwrap().iter().map(|shape| shape["bounds_nm"].clone()).collect();
    assert_eq!(chain, [json!([[0, 0], [460, 400]]), json!([[60, 0], [111, 50]]), json!([[61, 0], [501, 400]])]);
    assert_eq!(report["dangling_cuts"][0]["bounds_nm"], json!([[860, -30], [880, -10]]));

    // The rules still measure rectangles only, and say so.
    for more in ["", " --json"] {
        let refusal = run(&sandbox, &format!("drc chip CLEAN {TRACED_PDK}{more}"), 1);
        assert!(refusal.contains("non-Manhattan"), "{refusal}");
    }
}

#[test]
fn an_imported_inverter_with_sloped_wires_matches_and_is_probed() {
    let sandbox = schematic_of_the_drawn_inverter();
    let ids = import(&sandbox, &[("SLOPED", sloped_inverter())]);
    act(&sandbox, "netlist", "INV", &format!("drawn.cir {WORK_PDK}"), 0);
    let lvs = |cell: &str, more: &str, code: i32| run(&sandbox, &format!("lvs chip {cell} {more} --netlist drawn.cir --top INV"), code);
    let text = lvs("SLOPED", TRACED_PDK, 0);
    has_lines(&text, &["Matched: 2 device(s) and 4 net(s) correspond"]);
    let report: Value = serde_json::from_str(&lvs("SLOPED", &format!("{TRACED_PDK} --json"), 0)).unwrap();
    let channels: Vec<_> = report["matched_devices"].as_array().unwrap().iter().map(|device| device["channel"]["bounds_nm"].clone()).collect();
    assert_eq!(channels, [json!([[100, 0], [200, 240]]), json!([[100, 600], [250, 900]])]);

    // Place it a quarter turn around in the layout of the cell that has the schematic: (x, y) goes to (-y, x).
    let mut database = load(&sandbox);
    let find = |database: &Database, library: &str, cell: &str| {
        let library = database.libraries().find(|known| known.name == library).unwrap().id;
        database.find_cell(library, cell).unwrap()
    };
    let (traced, own) = (find(&database, "traced", "SLOPED"), find(&database, "work", "INV"));
    let view = database.add_view(own, ViewKind::Layout).unwrap();
    database.place_instance(view, traced, "x", Transform { rotation: Rotation::R90, ..Transform::default() }).unwrap();
    for (layer, [x, y], text) in inverter().1 {
        database.insert_shape(view, LayerId(layer), label(-y, x, text)).unwrap();
    }
    siliconcraft_storage::save(&sandbox.0.join("chip"), &database).unwrap();
    assert!(lvs("INV", WORK_PDK, 0).contains("\nMatched: "));

    let probe = |question: &str, code: i32| run(&sandbox, &format!("probe chip INV {WORK_PDK} {question}"), code);
    let text = probe("--instance MP", 0);
    has_lines(&text, &["Its channels are within (-900, 100) to (-600, 250) nm"]);
    let gate = ids[0][sloped_inverter().iter().position(|(_, geometry)| *geometry == outline(&BENT)).unwrap()];
    assert!(text.contains(&format!("x/shape {gate} on gate")) || text.contains(&format!("x/shape {gate} ")), "{text}");
    let report: Value = serde_json::from_str(&probe("--instance MP --json", 0)).unwrap();
    assert_eq!(report["asked"]["bounds_nm"], json!([[-900, 100], [-600, 250]]));
    assert!(probe("--net IN", 0).contains("within (-920, 100) to (20, 250) nm"));
    // Points at the slope of the gate, which runs from (-300, 200) to (-350, 250) here: beside it, on it and past it.
    for (at, code) in [("-325,224", 0), ("-325,225", 0), ("-325,226", 2)] {
        let text = probe(&format!("--at {at}"), code);
        assert_eq!(text.contains("Net here on gate: \"IN\""), code == 0, "{text}");
        let report: Value = serde_json::from_str(&probe(&format!("--at {at} --json"), code)).unwrap();
        assert_eq!(report["nets_here"].as_array().unwrap().len(), usize::from(code == 0));
    }
}

#[test]
fn what_still_has_to_be_straight_is_refused_with_its_shape_and_place() {
    let sandbox = schematic_of_the_drawn_inverter();
    let mut gate = sloped_inverter();
    gate[2].1 = outline(&[(100, -20), (200, -20), (200, 230), (250, 280), (250, 920), (100, 920)]);
    assert_eq!(gate[2].0, GATE);
    let mut active = sloped_inverter();
    active[0].1 = chamfered([0, 0, 300, 240], 10);
    let mut wire = wires();
    let points = [(0, 1000), (100, 1000), (300, 1200)].map(|(x, y)| Point { x, y }).to_vec();
    wire.push((METAL1, Geometry::Path(WirePath { points, width: 40, end: PathEnd::Flush })));
    let ids = import(&sandbox, &[("GATE", gate), ("ACTIVE", active), ("WIRE", wire)]);
    act(&sandbox, "netlist", "INV", &format!("drawn.cir {WORK_PDK}"), 0);

    let over_gate = "in cell \"GATE\": its sloped edge from (200, 230) to (250, 280) runs through the area from (0, 0) to (300, 240)";
    let cases = [
        ("lvs", "GATE", ids[0][2], over_gate),
        ("lvs", "ACTIVE", ids[1][0], "in cell \"ACTIVE\": "),
        ("lvs", "WIRE", ids[2][7], "The edges of a sloped wire are not at whole nanometres; draw it as a polygon"),
        ("nets", "WIRE", ids[2][7], "The edges of a sloped wire are not at whole nanometres; draw it as a polygon"),
    ];
    for (command, cell, shape, reason) in cases {
        let netlist = if command == "lvs" { " --netlist drawn.cir --top INV" } else { "" };
        for more in ["", " --json"] {
            let refusal = run(&sandbox, &format!("{command} chip {cell} {TRACED_PDK}{netlist}{more}"), 1);
            assert!(refusal.contains(reason) && refusal.contains(&format!("cell {cell:?}")) && refusal.contains(&shape.to_string()), "{refusal}");
        }
    }
    // A gate that bends in the active is still one net.
    run(&sandbox, &format!("nets chip GATE {TRACED_PDK}"), 2);
}
