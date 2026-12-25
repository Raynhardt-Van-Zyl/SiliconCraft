//! The `place-layout` command on real project folders, with the package of docs/pdk-package-format.md.

use std::collections::BTreeMap;

use super::readme::serve_file;
use super::schematic::{WORK, WORK_PDK, act, draw_inverter, load, project, run, view_of};
use super::simulate::Lab;
use super::*;

const VIA1: u32 = 12;
const METAL1: u32 = 11;
const METAL2: u32 = 13;

/// Place the layout of instances of a cell of `chip`, and expect this exit code.
fn place(sandbox: &Sandbox, cell: &str, options: &str, code: i32) -> String {
    run(sandbox, &format!("place-layout chip {cell} {WORK_PDK} {options}"), code)
}

fn place_json(sandbox: &Sandbox, cell: &str, options: &str, code: i32) -> Value {
    serde_json::from_str(&place(sandbox, cell, &format!("{options} --json"), code)).unwrap()
}

/// Every file of the project with its text, by the path in it.
fn files(sandbox: &Sandbox) -> BTreeMap<PathBuf, Vec<u8>> {
    let (mut found, mut folders) = (BTreeMap::new(), vec![sandbox.0.join("chip")]);
    while let Some(folder) = folders.pop() {
        for entry in fs::read_dir(folder).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                folders.push(path);
            } else {
                found.insert(path.clone(), fs::read(path).unwrap());
            }
        }
    }
    found
}

type Wires = (Vec<(u32, [i64; 4])>, Vec<([i64; 2], String)>);

/// Wires to the pins that a report lists, with the nets of the drain, gate, source and bulk of each instance: strips of the
/// second metal up to tracks of the first, and a label on every track.
fn wires(report: &Value, nets: &[(&str, &str)]) -> Wires {
    let (mut taken, mut tracks) = (Vec::<i64>::new(), Vec::<&str>::new());
    let (mut shapes, mut labels) = (Vec::new(), Vec::new());
    for (instance, nets) in nets {
        let placed = report["placed"].as_array().unwrap().iter().find(|placed| placed["instance"] == *instance).unwrap();
        for (pin, net) in placed["pins"].as_array().unwrap().iter().zip(nets.split(' ')) {
            let at = tracks.iter().position(|track| *track == net).unwrap_or_else(|| {
                tracks.push(net);
                tracks.len() - 1
            });
            let track = 10_000 + 200 * at as i64;
            for island in pin["islands"].as_array().unwrap() {
                assert_eq!(island["layer_name"], "metal1");
                let side = |corner: usize, axis: usize| island["area_nm"][corner][axis].as_i64().unwrap();
                let is_free = |x: &i64| taken.iter().all(|taken| (taken - x).abs() >= 40);
                let x = (side(0, 0) + 15..=side(1, 0) - 15).step_by(5).find(is_free).unwrap();
                let y = (side(0, 1) + side(1, 1)) / 2;
                taken.push(x);
                shapes.push((VIA1, [x - 10, y - 10, x + 10, y + 10]));
                shapes.push((METAL2, [x - 10, y - 10, x + 10, track + 20]));
                shapes.push((VIA1, [x - 10, track - 10, x + 10, track + 10]));
            }
        }
    }
    let (left, right) = (taken.iter().min().unwrap() - 100, taken.iter().max().unwrap() + 100);
    for (at, net) in tracks.into_iter().enumerate() {
        let track = 10_000 + 200 * at as i64;
        shapes.push((METAL1, [left, track - 20, right, track + 20]));
        labels.push(([left + 10, track], net.to_owned()));
    }
    (shapes, labels)
}

/// The messages with which a client draws them in a layout.
fn messages(revision: u64, view: u64, (shapes, labels): &Wires) -> String {
    let create = |layer: u32, geometry: Value| json!({ "layout.create_shape": { "view_id": view, "layer_id": layer, "geometry": geometry } });
    let shapes = shapes.iter().map(|(layer, [x0, y0, x1, y1])| create(*layer, json!({ "rect": { "min_nm": [x0, y0], "max_nm": [x1, y1] } })));
    let labels = labels.iter().map(|(at, text)| create(METAL1, json!({ "label": { "at_nm": at, "text": text } })));
    let commands: Vec<Value> = shapes.chain(labels).collect();
    let saved = revision + commands.len() as u64;
    let call = |id: u32, name: &str, arguments: Value| json!({ "jsonrpc": "2.0", "id": id, "method": "tools/call", "params": { "name": name, "arguments": arguments } });
    let client = json!({ "protocolVersion": "2025-06-18", "capabilities": {}, "clientInfo": { "name": "wires", "version": "1" } });
    let lines = [
        json!({ "jsonrpc": "2.0", "id": 1, "method": "initialize", "params": client }),
        json!({ "jsonrpc": "2.0", "method": "notifications/initialized" }),
        call(2, "transaction.commit", json!({ "base_revision": revision, "label": "Draw the wires", "commands": commands })),
        call(3, "project.save", json!({ "base_revision": saved })),
    ];
    lines.iter().fold("\n".to_owned(), |text, line| format!("{text}{line}\n"))
}

fn layout_of(sandbox: &Sandbox, cell: &str) -> u64 {
    let database = load(sandbox);
    let library = database.libraries().find(|library| library.name == "work").unwrap().id;
    database.find_view(database.find_cell(library, cell).unwrap(), ViewKind::Layout).unwrap().unwrap().0
}

/// The inverter of the README from its schematic to a layout that matches, with nothing drawn by hand but the wires.
#[test]
fn a_drawn_inverter_becomes_a_layout_that_matches() {
    let lab = Lab(project());
    let sandbox = &lab.0;
    draw_inverter(sandbox);
    let before = files(sandbox);
    let preview = place_json(sandbox, "INV", "--missing --dry-run", 0);
    assert_eq!((&preview["status"], &preview["revision"]), (&json!("would_place"), &json!(load(sandbox).revision().unwrap().0)));
    assert_eq!(files(sandbox), before);

    let text = place(sandbox, "INV", "--missing", 0);
    let revision = load(sandbox).revision().unwrap().0;
    let cell = |at: usize| preview["placed"][at]["cell"].as_str().unwrap().to_owned();
    for line in [
        &format!("Placed the layout of 2 instance(s) of cell \"INV\" in library \"work\", now at revision {revision}"),
        &format!("  \"MN\": cell \"{}\" in library \"example\", generated now", cell(0)),
        "    \"nmos_core\", 1 channel(s) of 1000 x 130 nm (fingers 1, m 1), with a bulk contact",
        "    at (170, 250) R0, within (0, 0) to (470, 1620) nm",
        // Nine contacts of 50 nm with 60 nm between them, in the middle of 1000 nm and 45 nm from the gate, and 10 nm of metal around.
        "    pin \"d\": metal1 (335, 275) to (405, 1225) nm",
        &format!("  \"MP\": cell \"{}\" in library \"example\", generated now", cell(1)),
        "These cells are not connected yet. Draw wires to the pins above",
        "The cells of the row are 120 nm apart or a little more, which keeps the spacing rules of the PDK",
        "Not checked",
        "  The PDK has no spacing rule between shapes on nwell",
        "  Rule \"contact.landing\": Every contact lies on exactly one of active and gate",
    ] {
        assert!(text.lines().any(|found| found == line), "{line:?} is not a line of\n{text}");
    }
    assert!(!text.contains("--merge"), "{text}");

    // Before there are wires, the record is all that is known.
    let found = run(sandbox, &format!("probe chip INV {WORK_PDK} --instance MN"), 2);
    assert!(found.contains("\nThe cell that was placed for it is \"MN\", within (0, 0) to (470, 1620) nm\n  The drawing does not decide"), "{found}");

    let nets = [("MN", "Y A VSS VSS"), ("MP", "Y A VDD VDD")];
    let messages = messages(revision, layout_of(sandbox, "INV"), &wires(&preview, &nets));
    fs::write(lab.path("wires.jsonl"), messages).unwrap();
    serve_file(&lab, &lab.path("wires.jsonl"), "./chip --edit");
    act(sandbox, "netlist", "INV", &format!("inv.cir {WORK_PDK}"), 0);
    let compared = run(sandbox, &format!("lvs chip INV {WORK_PDK} --netlist inv.cir --top INV"), 0);
    assert!(compared.contains("\nMatched: 2 device(s) and 4 net(s) correspond\n"), "{compared}");
    let checked: Value = serde_json::from_str(&run(sandbox, &format!("drc chip INV {WORK_PDK} --json"), 0)).unwrap();
    assert_eq!((&checked["violations"], &checked["unsupported_rules"]), (&json!([]), &json!(["contact.landing"])));
    for (name, at) in [("MN", 0), ("MP", 1)] {
        let found = run(sandbox, &format!("probe chip INV {WORK_PDK} --instance {name}"), 0);
        assert!(found.contains("\n  The drawing agrees that it is this instance: "), "{found}");
        let found: Value = serde_json::from_str(&run(sandbox, &format!("probe chip INV {WORK_PDK} --instance {name} --json"), 0)).unwrap();
        let expected = json!({ "path": [name], "bounds_nm": preview["placed"][at]["bounds_nm"], "drawing": { "check": "agrees", "basis": "match" } });
        assert_eq!(found["asked"]["placed_cell"], expected);
    }

    // Nothing is placed twice, and nothing is saved.
    let before = files(sandbox);
    let text = place(sandbox, "INV", "--missing", 0);
    assert!(text.starts_with("Nothing to place in the layout of cell \"INV\" in library \"work\" at revision "), "{text}");
    assert!(text.contains("\n  \"MN\": the cell is what the instance asks for\n    The drawing agrees that it is this instance: "), "{text}");
    act(sandbox, "set", "INV", &format!("MN w=1.5u {WORK_PDK}"), 0);
    let changed = files(sandbox);
    assert_ne!(changed, before);
    let report = place_json(sandbox, "INV", "--missing", 2);
    let state = &report["present"][0];
    assert_eq!((&report["status"], &report["needs_attention"], &state["state"]), (&json!("nothing_to_place"), &json!(true), &json!("changed")));
    let sizes = [&state["asked"], &state["drawn"]];
    assert_eq!(sizes, [&json!("1 channel of nmos_core 1500 x 130"), &json!("1 channel of nmos_core 1000 x 130")]);
    assert_eq!(files(sandbox), changed);
    let text = place(sandbox, "INV", "--instance MN --replace", 0);
    for part in ["in place of the cell that had this name", "What is around a cell with a given position, or with that of the cell it replaces"] {
        assert!(text.contains(part), "{text}");
    }
    let report = place_json(sandbox, "INV", "--missing", 0);
    assert_eq!((&report["present"][0]["state"], &report["present"][1]["state"]), (&json!("current"), &json!("current")));
}

/// Two transistors of one size, each wired as the other.
#[test]
fn a_record_that_the_drawing_contradicts_is_reported_with_exit_code_2() {
    let sandbox = project();
    act(&sandbox, "create", "PAIR", WORK_PDK, 0);
    for (name, at) in [("M1", "0,0"), ("M2", "3000,0")] {
        act(&sandbox, "device", "PAIR", &format!("{name} nmos_core --at {at} --set w=1u --set l=130n --set m=2 {WORK_PDK}"), 0);
    }
    for port in ["A M1.d", "B M1.g", "C M2.d", "D M2.g", "VSS M1.s"] {
        let (name, pin) = port.split_once(' ').unwrap();
        act(&sandbox, "port", "PAIR", &format!("{name} in_out {pin} {WORK}"), 0);
    }
    for pin in ["M1.b", "M2.s", "M2.b"] {
        act(&sandbox, "label", "PAIR", &format!("VSS {pin} {WORK}"), 0);
    }
    let text = place(&sandbox, "PAIR", "--missing --dry-run", 0);
    assert!(text.contains("\n    \"nmos_core\", 2 channel(s) of 1000 x 130 nm (fingers 1, m 2), with a bulk contact\n"), "{text}");
    assert!(text.contains("\nlvs and probe compare a transistor of several channels as one only with --merge multipliers\n"), "{text}");
    assert!(text.contains(". --dry-run changed nothing\n"), "{text}");
    let report = place_json(&sandbox, "PAIR", "--missing", 0);
    assert_eq!((&report["status"], &report["placed"][1]["source"]), (&json!("placed"), &json!("generated")));
    let islands = report["placed"][0]["pins"].as_array().unwrap().iter().map(|pin| pin["islands"].as_array().unwrap().len());
    assert_eq!(islands.collect::<Vec<_>>(), [2, 2, 2, 1]);

    let mut database = load(&sandbox);
    let (shapes, labels) = wires(&report, &[("M1", "C D VSS VSS"), ("M2", "A B VSS VSS")]);
    let view = siliconcraft_database::ViewId(layout_of(&sandbox, "PAIR"));
    super::lvs::draw(&mut database, view, &shapes);
    for ([x, y], text) in labels {
        database.insert_shape(view, LayerId(METAL1), Geometry::Label { at: Point { x, y }, text }).unwrap();
    }
    siliconcraft_storage::save(&sandbox.0.join("chip"), &database).unwrap();
    let text = run(&sandbox, &format!("probe chip PAIR {WORK_PDK} --instance M1 --merge multipliers"), 2);
    assert!(text.contains("\nCertain: "), "{text}");
    assert!(text.contains("\n  The drawing contradicts the record, so it is not followed: a transistor in it is connected as M2. "), "{text}");
    let found = run(&sandbox, &format!("probe chip PAIR {WORK_PDK} --instance M1 --merge multipliers --json"), 2);
    let drawing = serde_json::from_str::<Value>(&found).unwrap()["asked"]["placed_cell"]["drawing"].take();
    let expected = json!({ "check": "contradicted", "basis": "match", "why": "other_instance", "drawn_as": [["M2"]], "drawn_as_count": 1 });
    assert_eq!(drawing, expected);
    let report = place_json(&sandbox, "PAIR", "--missing", 2);
    assert_eq!((&report["present"][0]["state"], &report["present"][0]["drawing"]), (&json!("current"), &expected));

    // Of an instance that is gone from the schematic, the cell stays until somebody takes it away.
    let schematic = database.view(view_of(&database, "PAIR")).unwrap();
    let on_m2 = schematic.shapes.values().filter(|shape| matches!(&shape.geometry, Geometry::Label { at, .. } if at.x > 2000));
    let labels: Vec<_> = on_m2.map(|shape| format!("--shape {}", shape.id.0)).collect();
    act(&sandbox, "remove", "PAIR", &format!("--instance M2 {} {WORK}", labels.join(" ")), 0);
    let text = place(&sandbox, "PAIR", "--missing", 2);
    assert!(text.contains("Cells whose instance is gone from the schematic") && text.contains("\n  \"M2\""), "{text}");
    assert_eq!(place_json(&sandbox, "PAIR", "--missing", 2)["gone"], json!(["M2"]));
}

/// Copy a project folder in the sandbox.
fn copy(sandbox: &Sandbox, from: &str, to: &str) {
    let (from, to) = (sandbox.0.join(from), sandbox.0.join(to));
    let mut folders = vec![from.clone()];
    while let Some(folder) = folders.pop() {
        let target = to.join(folder.strip_prefix(&from).unwrap());
        fs::create_dir_all(&target).unwrap();
        for entry in fs::read_dir(folder).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                folders.push(path);
            } else {
                fs::copy(&path, target.join(path.file_name().unwrap())).unwrap();
            }
        }
    }
}

/// One branch places the layout, and the other one gives a transistor another width. So the layout has a cell that nothing shows
/// to be that of the changed one.
#[test]
fn a_merge_names_the_records_that_it_has_dropped_and_they_can_be_made_again() {
    let sandbox = project();
    draw_inverter(&sandbox);
    copy(&sandbox, "chip", "base");
    copy(&sandbox, "chip", "theirs");
    run(&sandbox, &format!("schematic set theirs INV MN w=1.5u {WORK_PDK}"), 0);
    place(&sandbox, "INV", "--missing", 0);
    copy(&sandbox, "chip", "ours");
    let merged = run(&sandbox, "merge chip --base base --ours ours --theirs theirs", 0);
    let expected = "\n  \"MN\" in the layout of cell \"INV\" in library \"work\", from ours: the instance of that name in the merged schematic is not \
                    shown to be the same one\n";
    assert!(merged.contains("\nPlaced cells that no longer record which instance they are for. ") && merged.contains(expected), "{merged}");

    let refused = place(&sandbox, "INV", "--missing", 1);
    assert!(refused.contains("\"MN\": the layout has a cell of this name, and nothing records that it was placed for this instance"), "{refused}");
    let report = place_json(&sandbox, "INV", "--instance MN --instance MP --replace", 0);
    assert_eq!((&report["placed"][0]["instance"], &report["placed"][0]["at_nm"]), (&json!("MN"), &json!([170, 250])));
    assert_eq!((&report["present"][0]["instance"], &report["present"][0]["state"]), (&json!("MP"), &json!("current")));
    let again = place_json(&sandbox, "INV", "--missing", 0);
    assert_eq!((&again["status"], again["present"].as_array().unwrap().len()), (&json!("nothing_to_place"), 2));
}

#[test]
fn a_refusal_says_what_is_wrong_and_changes_no_file() {
    let sandbox = project();
    draw_inverter(&sandbox);
    act(&sandbox, "device", "INV", &format!("M3 nmos_core --at 5000,0 --set w=300.5n --set l=100n {WORK_PDK}"), 0);
    act(&sandbox, "device", "INV", &format!("M4 pmos_core --at 9000,0 --set w=300n --set l=100n --set ad=1p {WORK_PDK}"), 0);
    act(&sandbox, "device", "INV", &format!("R1 gate_resistor --at 13000,0 --set w=1u --set l=1u {WORK_PDK}"), 0);
    let before = files(&sandbox);
    for (options, expected) in [
        ("--missing", &["nothing was placed", "\"M3\": w=\"300.5n\"", "\"M4\": ad=\"1p\"", "\"R1\": device \"gate_resistor\" is a resistor"][..]),
        ("--instance M8 --instance MN --instance M9", &["the schematic has no instance \"M8\", \"M9\""]),
        ("--instance MN --at 1000,1001", &["is off the grid of 5 nm"]),
        ("--instance MN --distance 100", &["a distance of 100 nm is too small: rule \"active.space\" asks for 120 nm"]),
        ("--instance MN --ignore l", &["\"l\" says how the transistor is drawn"]),
        ("", &["one of --missing and --instance is required"]),
    ] {
        for preview in ["", "--dry-run"] {
            let words = ["place-layout chip INV", WORK_PDK, options, preview];
            let refused = run(&sandbox, &words.into_iter().filter(|word| !word.is_empty()).collect::<Vec<_>>().join(" "), 1);
            for part in expected {
                assert!(refused.contains(part), "{options}: {part:?} is not in {refused}");
            }
        }
    }
    assert!(place(&sandbox, "NONE", "--missing", 1).contains("NONE"));
    assert!(run(&sandbox, &format!("place-layout chip INV {WORK} --missing"), 1).contains("--pdk"));
    assert_eq!(files(&sandbox), before);

    // Somebody who says so gets the transistor without the area in it, at the place and turned as asked.
    let report = place_json(&sandbox, "INV", "--instance M4 --ignore ad --no-tap --at -5000,2000 --orient MXR90", 0);
    let placed = &report["placed"][0];
    assert_eq!(
        (&placed["at_nm"], &placed["orientation"], &placed["ignored"]),
        (&json!([-5000, 2000]), &json!("MXR90"), &json!([{ "name": "ad", "value": "1p" }]))
    );
    assert_eq!(
        (&report["distance_nm"], &report["neighbours_checked"], &placed["transistor"]["bulk_contact"]),
        (&json!(null), &json!(false), &json!(false))
    );
    assert_eq!(placed["pins"][3], json!({ "terminal": "b", "islands": [] }));
}

#[test]
fn the_help_names_every_option() {
    let sandbox = Sandbox::new();
    let help = run(&sandbox, "place-layout --help", 0);
    let options =
        ["--missing", "--instance", "--at", "--orient", "--distance", "--no-tap", "--ignore", "--replace", "--dry-run", "--json", "--library"];
    assert!(options.iter().all(|option| help.contains(option)), "{help}");
    assert!(help.lines().all(|line| line.chars().count() <= 120), "{help}");
    assert!(run(&sandbox, "--help", 0).contains("siliconcraft-cli place-layout <dir> <cell> --library <name> --pdk <dir>"));
}
