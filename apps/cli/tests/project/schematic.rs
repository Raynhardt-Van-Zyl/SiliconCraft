//! The `schematic` commands on real project folders, with the package of docs/pdk-package-format.md.

use std::collections::BTreeMap;

use siliconcraft_database::{PortDirection, ViewId};
use siliconcraft_netlist::{Dialect, Netlist, flatten, parse};

use super::*;

pub(super) const PDK: &str = "pdks/example/1.0.0";

/// The file blocks of the page that describes a package, in the folder that the README uses.
pub(super) fn write_documented_package(sandbox: &Sandbox) {
    let package = sandbox.0.join(PDK);
    fs::create_dir_all(package.join("models")).unwrap();
    for (fence, comment) in [("```toml\n", "# "), ("```spice\n", "* ")] {
        for block in include_str!("../../../../docs/pdk-package-format.md").split(fence).skip(1) {
            let text = block.split("```").next().unwrap();
            fs::write(package.join(text.lines().next().unwrap().strip_prefix(comment).unwrap()), text).unwrap();
        }
    }
}

/// Run a command that is written with single spaces and expect this exit code. A report goes to standard output,
/// and a refusal to standard error.
pub(super) fn run(sandbox: &Sandbox, line: &str, code: i32) -> String {
    let output = sandbox.cli().args(line.split(' ').map(|word| word.trim_matches('"'))).output().unwrap();
    let (report, refusal) = (String::from_utf8(output.stdout).unwrap(), String::from_utf8(output.stderr).unwrap());
    assert_eq!(output.status.code(), Some(code), "{line}\n{report}{refusal}");
    assert_eq!((report.is_empty(), refusal.is_empty()), (code == 1, code != 1), "{line}");
    report + &refusal
}

/// An action on a cell of the library `work` in the project `chip`.
pub(super) fn act(sandbox: &Sandbox, action: &str, cell: &str, rest: &str, code: i32) -> String {
    run(sandbox, format!("schematic {action} chip {cell} {rest}").trim_end(), code)
}

fn act_json(sandbox: &Sandbox, action: &str, cell: &str, rest: &str, code: i32) -> Value {
    serde_json::from_str(&act(sandbox, action, cell, &format!("{rest} --json"), code)).unwrap()
}

const WORK: &str = "--library work";
const WORK_PDK: &str = "--library work --pdk pdks/example/1.0.0";

/// The project `chip` with the empty library `work`.
pub(super) fn project() -> Sandbox {
    let sandbox = Sandbox::new();
    write_documented_package(&sandbox);
    run(&sandbox, &format!("new chip --pdk {PDK}"), 0);
    run(&sandbox, "add-library chip work", 0);
    sandbox
}

fn load(sandbox: &Sandbox) -> Database {
    siliconcraft_storage::load(&sandbox.0.join("chip")).unwrap().1
}

fn view_of(database: &Database, cell: &str) -> ViewId {
    let library = database.libraries().find(|library| library.name == "work").unwrap().id;
    database.find_view(database.find_cell(library, cell).unwrap(), ViewKind::Schematic).unwrap().unwrap()
}

/// The inverter of the README, as the cell INV of `chip`.
pub(super) fn draw_inverter(sandbox: &Sandbox) {
    act(sandbox, "create", "INV", WORK_PDK, 0);
    act(sandbox, "device", "INV", &format!("MN nmos_core --at 0,0 --set w=1u --set l=130n {WORK_PDK}"), 0);
    act(sandbox, "device", "INV", &format!("MP pmos_core --at 0,600 --set w=2u --set l=130n {WORK_PDK}"), 0);
    for wire in ["MN.d MP.d", "MN.g MP.g", "MP.s MP.b", "MN.s MN.b", "0,300 400,300", "-200,300 -400,300"] {
        act(sandbox, "wire", "INV", &format!("{wire} {WORK}"), 0);
    }
    for port in ["A input -400,300", "Y output 400,300", "VDD supply MP.s", "VSS ground MN.s"] {
        act(sandbox, "port", "INV", &format!("{port} {WORK}"), 0);
    }
    act(sandbox, "symbol", "INV", WORK, 0);
}

fn read_netlist(sandbox: &Sandbox, file: &str) -> Netlist {
    parse(&fs::read_to_string(sandbox.0.join(file)).unwrap(), Dialect::Ngspice).unwrap()
}

#[test]
fn the_commands_of_the_readme_make_an_inverter() {
    let readme = include_str!("../../../../README.md");
    let section = readme.split("## Drawing a schematic and writing its netlist\n").nth(1).unwrap().split("\n## ").next().unwrap();
    let block = |fence: &str| section.split(fence).nth(1).unwrap().split("```").next().unwrap();
    let commands: Vec<_> = block("```sh\n").lines().map(|line| line.strip_prefix("cargo run -p siliconcraft-cli -- ").unwrap()).collect();
    assert_eq!(commands.len(), 18);

    let sandbox = Sandbox::new();
    write_documented_package(&sandbox);
    let reports: Vec<_> = commands.iter().map(|command| run(&sandbox, command, 0)).collect();
    assert!(reports[16].contains("ERC passed the checked rules in 1 schematic(s)"), "{}", reports[16]);

    // The page shows what is in the file, after the title.
    let text = fs::read_to_string(sandbox.0.join("inverter.cir")).unwrap();
    let cards = block("```spice\n");
    assert!(text.contains(cards), "{text}");
    let netlist = read_netlist(&sandbox, "inverter.cir");
    let expected = parse(&format!("{}\n{cards}", netlist.title), Dialect::Ngspice).unwrap();
    assert_eq!(netlist, expected);
    let lock = &siliconcraft_engine::Session::open(&sandbox.0.join("inverter")).unwrap().summary().unwrap().technology.unwrap();
    assert!(netlist.title.starts_with("* INV, revision ") && netlist.title.ends_with(&format!("PDK example 1.0.0 (SHA-256 {})", lock.sha256)));

    // Flattened, it is the two transistors of an inverter and nothing else.
    let flat = flatten(&netlist, "INV").unwrap();
    assert_eq!(flat.ports, ["A", "Y", "VDD", "VSS"]);
    let found: BTreeMap<_, _> = flat.devices.iter().map(|device| (device.name.as_str(), device)).collect();
    let words = |text: &str| text.split(' ').map(str::to_owned).collect::<Vec<_>>();
    let sizes = |w: &str| vec![("w".to_owned(), w.to_owned()), ("l".to_owned(), "130n".to_owned())];
    for (name, terminals, model, w) in [("MN", "Y A VSS VSS", "nmos_core_model", "1u"), ("MP", "Y A VDD VDD", "pmos_core_model", "2u")] {
        let device = found[name];
        assert_eq!((device.element, &device.terminals, device.model.as_deref()), ('M', &words(terminals), Some(model)));
        assert_eq!(device.parameters, sizes(w));
    }
    assert_eq!((flat.devices.len(), found.len(), flat.instances.len()), (2, 2, 0));
}

#[test]
fn a_drawn_schematic_matches_the_layout_of_its_cell_until_one_changes() {
    let sandbox = project();
    act(&sandbox, "create", "INV", WORK_PDK, 0);
    act(&sandbox, "device", "INV", &format!("MN nmos_core --at 0,0 --set w=240n --set l=100n {WORK_PDK}"), 0);
    // The model library defines this one as a subcircuit, so the netlist has an X line for it.
    act(&sandbox, "device", "INV", &format!("MP pmos_low_vt --at 0,600 --set w=300n --set l=150n {WORK_PDK}"), 0);
    for wire in ["MN.d MP.d", "MN.g MP.g", "MP.s MP.b", "MN.s MN.b"] {
        act(&sandbox, "wire", "INV", &format!("{wire} {WORK}"), 0);
    }
    for port in ["IN input MN.g", "OUT output MN.d", "VDD supply MP.s", "VSS ground MN.s"] {
        act(&sandbox, "port", "INV", &format!("{port} {WORK}"), 0);
    }
    let mut database = load(&sandbox);
    let cell = database.view(view_of(&database, "INV")).unwrap().cell;
    let layout = database.add_view(cell, ViewKind::Layout).unwrap();
    let (shapes, labels) = lvs::inverter();
    lvs::draw(&mut database, layout, &shapes);
    for (layer, [x, y], text) in labels {
        database.insert_shape(layout, LayerId(layer), Geometry::Label { at: Point { x, y }, text: text.into() }).unwrap();
    }
    siliconcraft_storage::save(&sandbox.0.join("chip"), &database).unwrap();

    let compare = |file: &str, code: i32| {
        act(&sandbox, "netlist", "INV", &format!("{file} {WORK_PDK}"), 0);
        run(&sandbox, &format!("lvs chip INV {WORK_PDK} --netlist {file} --top INV"), code)
    };
    let report = compare("drawn.cir", 0);
    assert!(report.contains("\nMatched: 2 device(s) and 4 net(s) correspond\n"), "{report}");
    act(&sandbox, "set", "INV", &format!("MP w=301n {WORK_PDK}"), 0);
    let report = compare("wider.cir", 2);
    assert!(report.contains("300n") && report.contains("301n"), "{report}");
}

#[test]
fn two_inverters_in_a_buffer_flatten_to_four_transistors() {
    let sandbox = project();
    draw_inverter(&sandbox);
    act(&sandbox, "create", "BUF", WORK_PDK, 0);
    act(&sandbox, "place", "BUF", &format!("X1 INV --at 0,0 {WORK}"), 0);
    act(&sandbox, "place", "BUF", &format!("X2 INV --at 1000,0 {WORK}"), 0);
    for wire in ["X1.Y X2.A", "X1.VDD X2.VDD", "X1.VSS X2.VSS"] {
        act(&sandbox, "wire", "BUF", &format!("{wire} {WORK}"), 0);
    }
    for port in ["IN input X1.A", "OUT output X2.Y", "VDD supply X1.VDD", "VSS ground X1.VSS"] {
        act(&sandbox, "port", "BUF", &format!("{port} {WORK}"), 0);
    }
    let report = act(&sandbox, "netlist", "BUF", &format!("buf.cir {WORK_PDK}"), 0);
    assert!(report.contains("Ports in order: IN, OUT, VDD, VSS\nThe file only defines 2 subcircuit(s)"), "{report}");
    assert!(report.contains("Models to load from the PDK: nmos_core_model, pmos_core_model"), "{report}");
    let netlist = read_netlist(&sandbox, "buf.cir");
    assert_eq!(netlist.subcircuits.iter().map(|found| found.name.as_str()).collect::<Vec<_>>(), ["INV", "BUF"]);
    let flat = flatten(&netlist, "BUF").unwrap();
    let gates: Vec<_> = flat.devices.iter().map(|device| (device.terminals[0] == "OUT", device.terminals[1] == "IN")).collect();
    assert_eq!(gates, [(false, true), (false, true), (true, false), (true, false)]);
    let middle = &flat.devices[0].terminals[0];
    assert!(
        flat.devices[..2].iter().all(|device| &device.terminals[0] == middle)
            && flat.devices[2..].iter().all(|device| &device.terminals[1] == middle)
    );
}

#[test]
fn an_edit_says_what_it_made_and_what_that_is_connected_to() {
    let sandbox = project();
    let created = act(&sandbox, "create", "INV", WORK_PDK, 0);
    assert!(created.starts_with("Created the schematic of cell \"INV\" of library \"work\" at revision "), "{created}");
    let placed = act(&sandbox, "device", "INV", &format!("MN nmos_core --at 0,0 --orient mx --set w=1u {WORK_PDK}"), 0);
    assert!(placed.contains("MN (ID "), "{placed}");
    assert!(placed.contains("cell \"nmos_core\" of library \"example\" at (0, 0) MX, w=1u, still needs: l"), "{placed}");
    assert!(placed.contains("_d\": MN.d"), "{placed}");
    let set = act(&sandbox, "set", "INV", &format!("MN l=130n {WORK_PDK}"), 0);
    assert!(set.contains("w=1u, l=130n\n") && !set.contains("still needs"), "{set}");
    let same = act(&sandbox, "set", "INV", &format!("MN l=130n {WORK_PDK}"), 0);
    assert!(same.starts_with("Nothing to change in cell \"INV\""), "{same}");
    // Only the package says what a device needs.
    for (options, missing) in [(WORK_PDK, json!([])), (WORK, json!(null))] {
        assert_eq!(act_json(&sandbox, "list", "INV", options, 0)["instances"][0]["missing_parameters"], missing);
    }

    let wire = act_json(&sandbox, "wire", "INV", &format!("MN.d 400,-600 {WORK}"), 0);
    let ids: Vec<u64> = wire["created_shapes"].as_array().unwrap().iter().map(|shape| shape["id"].as_u64().unwrap()).collect();
    let database = load(&sandbox);
    let view = view_of(&database, "INV");
    assert_eq!(ids, database.view(view).unwrap().shapes.keys().map(|id| id.0).collect::<Vec<_>>());
    assert_eq!((&wire["action"], &wire["changed"], &wire["revision"]), (&json!("wire"), &json!(true), &json!(database.revision().unwrap().0)));
    assert_eq!(wire["created_shapes"][0], json!({ "id": ids[0], "kind": "wire", "from": [0, -200], "to": [400, -200] }));
    assert_eq!(wire["nets"][0]["pins"], json!([{ "instance": "MN", "pin": "d", "at": [0, -200] }]));
    assert_eq!((&wire["nets"][0]["shapes"], &wire["nets"][0]["name_is_generated"], &wire["left_out"]), (&json!(ids), &json!(true), &json!({})));

    let port = act(&sandbox, "port", "INV", &format!("Y output 400,-600 {WORK}"), 0);
    assert!(port.contains("label \"Y\" at (400, -600)\nPorts in netlist order: Y\nNets\n  Net \"Y\": MN.d, port Y"), "{port}");
    act(&sandbox, "port", "INV", &format!("A input MN.g {WORK}"), 0);
    let port = act(&sandbox, "remove", "INV", &format!("--port Y {WORK}"), 0);
    assert!(port.contains("Ports in netlist order: A\nNets\n  Net \"Y\": MN.d\n"), "{port}");
    // Taking a wire away shows both ends of what it held together.
    act(&sandbox, "wire", "INV", &format!("400,-600 600,-600 {WORK}"), 0);
    let label = act(&sandbox, "list", "INV", WORK, 0);
    let id = label.lines().find(|line| line.contains("label \"Y\"")).unwrap().split(['D', ':']).nth(1).unwrap().trim().to_owned();
    let cut = act(&sandbox, "remove", "INV", &format!("--shape {} --shape {id} {WORK}", ids[1]), 0);
    assert!(cut.starts_with("Removed 2 objects from cell \"INV\"") && cut.contains("MN.d\n") && cut.contains("no pin and no port"), "{cut}");

    let refused = act(&sandbox, "move", "INV", &format!("MN --orient R0 {WORK}"), 1);
    assert!(refused.contains("pin \"s\" of instance \"MN\" at (0, -200) would be connected to wire "), "the other way up, {refused}");
    let bare = act(&sandbox, "remove", "INV", &format!("--shape {} {WORK}", ids[0]), 0);
    assert!(bare.contains("Nets\n  Net ") && bare.contains("_d\": MN.d"), "a pin that is left alone, {bare}");
    let moved = act(&sandbox, "move", "INV", &format!("MN --orient R0 {WORK}"), 0);
    assert!(moved.contains("at (0, 0) R0, w=1u, l=130n"), "{moved}");
    let refused = act(&sandbox, "move", "INV", &format!("MN --at 200,0 {WORK}"), 1);
    assert!(refused.contains("label ") && refused.contains(" \"A\" at (-200, 0) would be on nothing; remove it as well"), "{refused}");
}

#[test]
fn a_part_that_touches_something_needs_connect() {
    let sandbox = project();
    act(&sandbox, "create", "PAIR", WORK_PDK, 0);
    act(&sandbox, "device", "PAIR", &format!("M1 nmos_core --at 0,0 {WORK_PDK}"), 0);
    let before = load(&sandbox);
    let refused = act(&sandbox, "device", "PAIR", &format!("M2 nmos_core --at 400,0 {WORK_PDK}"), 1);
    assert!(refused.contains("pin \"g\" of instance \"M2\" at (200, 0) would be connected to pin \"b\" of instance \"M1\""), "{refused}");
    assert_eq!(load(&sandbox), before);
    let placed = act(&sandbox, "device", "PAIR", &format!("M2 nmos_core --at 400,0 --connect {WORK_PDK}"), 0);
    assert!(placed.contains(": M1.b, M2.g"), "{placed}");
    act(&sandbox, "move", "PAIR", &format!("M2 --at 1000,0 {WORK}"), 0);
    assert!(act(&sandbox, "move", "PAIR", &format!("M2 --at 400,0 {WORK}"), 1).contains("not asked for"));
    assert!(act(&sandbox, "move", "PAIR", &format!("M2 --at 400,0 --connect {WORK}"), 0).contains(": M1.b, M2.g"));
}

#[test]
fn a_name_that_is_not_there_is_refused_with_those_that_are() {
    let sandbox = project();
    draw_inverter(&sandbox);
    let before = load(&sandbox);
    for (action, rest, expected) in [
        ("wire", "MX.d MP.d", "no instance \"MX\", only \"MN\", \"MP\""),
        ("wire", "MN.D MP.d", "no pin \"D\", only [\"d\", \"g\", \"s\", \"b\"]"),
        ("remove", "--port B", "no port \"B\", only \"A\", \"Y\", \"VDD\", \"VSS\""),
        ("remove", "--shape 99999", "99999"),
        ("place", "X1 NAND --at 5000,0", "no cell \"NAND\" to place"),
        ("place", "X1 INV --at 5000,0 --master-library other", "no library \"other\""),
        ("place", "X1 INV --at 5000,0", "would make the hierarchy cyclic"),
        ("label", "Y 7,7", "is not on a wire or a pin"),
        ("wire", "MN.d MP.d", "already have wires between them"),
    ] {
        let refused = act(&sandbox, action, "INV", &format!("{rest} {WORK}"), 1);
        assert!(refused.contains(expected), "{action} {rest}: {refused}");
    }
    let refused = act(&sandbox, "device", "INV", &format!("M9 nch --at 5000,0 {WORK_PDK}"), 1);
    assert!(refused.contains("no device \"nch\", only [\"nmos_core\""), "{refused}");
    let refused = act(&sandbox, "set", "INV", &format!("MN W=2u {WORK_PDK}"), 1);
    assert!(refused.contains("no parameter \"W\", only [\"w\", \"l\", \"m\"]"), "{refused}");
    assert!(act(&sandbox, "list", "NONE", WORK, 1).contains("NONE"));
    assert!(act(&sandbox, "create", "NEW", WORK, 1).contains("open the project with its installed PDK"));
    assert!(run(&sandbox, "schematic list nowhere INV --library", 1).contains("--library requires a value"), "before the project is opened");
    assert_eq!(load(&sandbox), before);

    // A cell name can be in two libraries.
    run(&sandbox, "add-library chip other", 0);
    run(&sandbox, &format!("schematic create chip INV --library other --pdk {PDK}"), 0);
    act(&sandbox, "create", "TOP", WORK_PDK, 0);
    let refused = act(&sandbox, "place", "TOP", &format!("X1 INV --at 0,0 {WORK}"), 1);
    assert!(refused.contains("is in the libraries \"work\", \"other\"; choose one with --master-library"), "{refused}");
    act(&sandbox, "place", "TOP", &format!("X1 INV --at 0,0 --master-library work {WORK}"), 0);
}

#[test]
fn a_check_and_a_netlist_say_by_exit_code_what_they_found() {
    let sandbox = project();
    draw_inverter(&sandbox);
    let passed = act_json(&sandbox, "erc", "INV", WORK_PDK, 0);
    assert_eq!((&passed["erc"]["status"], &passed["erc"]["violations"]), (&json!("passed_checked_rules"), &json!([])));
    assert_eq!(passed["erc"]["schematics"], json!([{ "library": "work", "cell": "INV" }]));
    assert_eq!((&passed["technology"]["name"], &passed["revision"]), (&json!("example"), &json!(load(&sandbox).revision().unwrap().0)));
    let wrote = act_json(&sandbox, "netlist", "INV", &format!("a.cir {WORK_PDK}"), 0);
    let text = fs::read_to_string(sandbox.0.join("a.cir")).unwrap();
    assert_eq!((&wrote["ports"], &wrote["bytes"]), (&json!(["A", "Y", "VDD", "VSS"]), &json!(text.len())));
    assert_eq!((&wrote["file"], &wrote["models_needed"]), (&json!("a.cir"), &json!(["nmos_core_model", "pmos_core_model"])));

    // A file that is there is never replaced.
    let refused = act(&sandbox, "netlist", "INV", &format!("a.cir {WORK_PDK}"), 1);
    assert!(refused.contains("a.cir"), "{refused}");
    assert_eq!(fs::read_to_string(sandbox.0.join("a.cir")).unwrap(), text);

    // An open gate leaves a netlist with a finding.
    act(&sandbox, "device", "INV", &format!("M3 nmos_core --at 3000,0 --set w=1u --set l=1u {WORK_PDK}"), 0);
    assert_eq!(act_json(&sandbox, "netlist", "INV", &format!("open_too.cir {WORK_PDK}"), 2)["erc"]["status"], json!("failed"));
    let failed = act(&sandbox, "netlist", "INV", &format!("open.cir {WORK_PDK}"), 2);
    assert!(failed.contains("ERC failed: 4 violation(s)") && failed.contains("unconnected_pin in cell \"INV\" at (2800, 0): "), "{failed}");
    assert!(failed.contains("pin M3.g"), "{failed}");
    assert_eq!(read_netlist(&sandbox, "open.cir").subcircuits[0].devices.len(), 3);
    assert_eq!(act_json(&sandbox, "erc", "INV", WORK_PDK, 2)["erc"]["violation_count"], json!(4));

    // Without a length there is no netlist to write.
    act(&sandbox, "device", "INV", &format!("M4 nmos_core --at 5000,0 --set w=1u {WORK_PDK}"), 0);
    let refused = act(&sandbox, "netlist", "INV", &format!("none.cir {WORK_PDK}"), 1);
    assert!(refused.contains("\"M4\"") && refused.contains("\"l\""), "{refused}");
    assert!(!sandbox.0.join("none.cir").exists());

    // Nothing is wrong with an empty schematic, and nothing is known about it.
    act(&sandbox, "create", "EMPTY", WORK_PDK, 0);
    let empty = act(&sandbox, "erc", "EMPTY", WORK_PDK, 2);
    assert!(empty.contains("ERC not verified") && empty.contains("Schematics without any instance\n  \"EMPTY\" of library \"work\""), "{empty}");
}

#[test]
fn a_list_shows_everything_in_a_schematic_with_its_nets() {
    let sandbox = project();
    draw_inverter(&sandbox);
    let text = act(&sandbox, "list", "INV", WORK_PDK, 0);
    let expected = [
        "2 instance(s), 4 port(s), 4 net(s), ",
        ": cell \"nmos_core\" of library \"example\" at (0, 0) R0, w=1u, l=130n\n    pins d at (0, 200) on \"Y\", g at (-200, 0) on \"A\", s at (0, -200) on \"VSS\", b at (200, 0) on \"VSS\"",
        "Ports in netlist order\n  A (ID ",
        "Net \"VDD\": MP.s, MP.b, port VDD",
        ": wire from (0, 200) to (0, 400)",
        ": dot at (0, 300)",
        ": label \"A\" at (-400, 300)",
    ];
    for part in expected {
        assert!(text.contains(part), "no {part:?} in\n{text}");
    }
    let all = act_json(&sandbox, "list", "INV", WORK, 0);
    let database = load(&sandbox);
    let view = database.view(view_of(&database, "INV")).unwrap();
    let ids = |list: &str| all[list].as_array().unwrap().iter().map(|entry| entry["id"].as_u64().unwrap()).collect::<Vec<_>>();
    assert_eq!(ids("shapes"), view.shapes.keys().map(|id| id.0).collect::<Vec<_>>());
    assert_eq!((ids("instances"), ids("ports").len()), (view.instances.keys().map(|id| id.0).collect(), 4));
    assert_eq!((&all["counts"]["nets"], &all["unreadable"], &all["without_effect"]), (&json!(4), &json!(null), &json!([])));
    assert_eq!(all["instances"][1]["parameters"], json!([{ "name": "w", "value": "2u" }, { "name": "l", "value": "130n" }]));
}

/// An editor or a script can store what the readers refuse. The commands say where it is and can remove it.
#[test]
fn a_schematic_that_cannot_be_read_can_be_looked_at_and_repaired() {
    let sandbox = project();
    draw_inverter(&sandbox);
    let mut database = load(&sandbox);
    let view = view_of(&database, "INV");
    let bad = database.insert_shape(view, LayerId(1), Geometry::Rect(Rect { min: Point { x: 0, y: 0 }, max: Point { x: 1, y: 1 } })).unwrap();
    siliconcraft_storage::save(&sandbox.0.join("chip"), &database).unwrap();
    let text = act(&sandbox, "list", "INV", WORK, 2);
    assert!(
        text.contains("unknown net(s)") && text.contains("The nets are unknown: ") && text.contains(&format!("ID {}: cannot be read: ", bad.0)),
        "{text}"
    );
    let json = act_json(&sandbox, "list", "INV", WORK, 2);
    assert_eq!((&json["nets"], &json["counts"]["nets"]), (&json!([]), &json!(null)));
    assert_eq!(json["shapes"].as_array().unwrap().last().unwrap()["kind"], json!("unreadable"));
    let refused = act(&sandbox, "wire", "INV", &format!("400,300 600,300 {WORK}"), 1);
    assert!(refused.contains("layer 1 has no meaning there"), "{refused}");
    act(&sandbox, "remove", "INV", &format!("--shape {} {WORK}", bad.0), 0);
    act(&sandbox, "wire", "INV", &format!("400,300 600,300 {WORK}"), 0);
    act(&sandbox, "list", "INV", WORK, 0);

    // It comes before the shapes that can be read, and its reason can have a long name in it.
    let mut database = load(&sandbox);
    for x in 0..30 {
        let dot = Rect { min: Point { x: 9000 + x, y: 0 }, max: Point { x: 9000 + x, y: 0 } };
        database.insert_shape(view, LayerId(4_000_000_002), Geometry::Rect(dot)).unwrap();
    }
    let label = Geometry::Label { at: Point { x: 0, y: 0 }, text: "\u{1b}".repeat(10_000) };
    let bad = database.insert_shape(view, LayerId(4_000_000_003), label).unwrap();
    siliconcraft_storage::save(&sandbox.0.join("chip"), &database).unwrap();
    let text = act(&sandbox, "list", "INV", WORK, 2);
    assert!(text.contains(&format!("Shapes\n  ID {}: cannot be read: ", bad.0)) && text.contains("The nets are unknown: "), "{text}");
    assert!(!text.contains('\u{1b}') && text.lines().all(|line| line.len() < 1100), "{}", text.lines().map(str::len).max().unwrap());
}

#[test]
fn text_from_a_design_is_quoted_and_cut() {
    let sandbox = project();
    let mut database = load(&sandbox);
    let hostile = format!("\u{1b}[31m\n{}", "x".repeat(10_000));
    let library = database.create_library(&hostile).unwrap();
    let cell = database.create_cell(library, "INV").unwrap();
    let view = database.add_view(cell, ViewKind::Schematic).unwrap();
    let part = database.create_cell(library, "part").unwrap();
    database.add_view(part, ViewKind::Symbol).unwrap();
    for index in 0..25 {
        let id = database.place_instance(view, part, &format!("I{index}"), Transform::default()).unwrap();
        database.set_parameter(view, id, "note", &hostile).unwrap();
    }
    siliconcraft_storage::save(&sandbox.0.join("chip"), &database).unwrap();
    for json in [false, true] {
        let mut command = sandbox.cli();
        command.args(["schematic", "list", "chip", "INV", "--library", &hostile]).args(json.then_some("--json"));
        let output = command.output().unwrap();
        let text = stdout(&output);
        assert!(!text.contains('\u{1b}'));
        if json {
            let report: Value = serde_json::from_str(text).unwrap();
            assert_eq!(report["instances"].as_array().unwrap().len(), 25);
            assert_eq!(report["instances"][24]["parameters"][0]["value"], json!(hostile));
        } else {
            assert!(text.lines().all(|line| line.len() < 1000), "{text}");
            assert!(text.contains("note=\"\\u{1b}[31m\\nxxx") && text.contains("xxx\"...") && text.contains("and 5 more. Use --json"), "{text}");
        }
    }
}

/// A net can have many names, and a part many pins on it. The nets are listed with all their names once.
#[test]
fn the_pins_of_a_net_with_many_names_do_not_repeat_them_all() {
    let sandbox = project();
    let mut database = load(&sandbox);
    let library = database.libraries().find(|library| library.name == "work").unwrap().id;
    let cell = database.create_cell(library, "TOP").unwrap();
    let view = database.add_view(cell, ViewKind::Schematic).unwrap();
    let part = database.create_cell(library, "part").unwrap();
    let symbol = database.add_view(part, ViewKind::Symbol).unwrap();
    for x in 0..20 {
        let name = format!("p{x}");
        let net = database.create_net(symbol, &name).unwrap();
        database.create_port(symbol, &name, net, PortDirection::InOut).unwrap();
        database.insert_shape(symbol, LayerId(4_000_000_004), Geometry::Label { at: Point { x, y: 0 }, text: name }).unwrap();
    }
    for index in 0..20 {
        database.place_instance(view, part, &format!("X{index}"), Transform::default()).unwrap();
        let label = Geometry::Label { at: Point { x: index, y: 0 }, text: format!("{index}{}", "n".repeat(120)) };
        database.insert_shape(view, LayerId(4_000_000_003), label).unwrap();
        let wire = WirePath { points: vec![Point { x: index, y: 0 }, Point { x: index + 1, y: 0 }], width: 10, end: PathEnd::HalfWidth };
        database.insert_shape(view, LayerId(4_000_000_001), Geometry::Path(wire)).unwrap();
    }
    siliconcraft_storage::save(&sandbox.0.join("chip"), &database).unwrap();
    let text = act(&sandbox, "list", "TOP", WORK, 0);
    let long = format!("0{}", "n".repeat(120));
    assert!(text.contains(&format!("p3 at (3, 0) on \"{long}\" and 19 more names")), "{text}");
    assert_eq!(text.matches(&format!("19{}", "n".repeat(120))).count(), 1, "with its net");
    assert!(text.len() < 100_000, "{}", text.len());
}

/// A refusal can quote names from the design too, and what is wrong comes first in it.
#[test]
fn a_refusal_is_cut() {
    let sandbox = project();
    draw_inverter(&sandbox);
    let mut database = load(&sandbox);
    let view = view_of(&database, "INV");
    for index in 0..2000 {
        let label = Geometry::Label { at: Point { x: 400, y: 300 }, text: format!("a_long_name_for_a_net_{index}") };
        database.insert_shape(view, LayerId(4_000_000_003), label).unwrap();
    }
    siliconcraft_storage::save(&sandbox.0.join("chip"), &database).unwrap();
    let cut = |text: &str, expected: &str| {
        assert!(text.contains(expected) && text.trim_end().ends_with("..."), "{text}");
        assert!(!text.contains('\u{1b}') && text.len() < 5000, "{}", text.len());
    };
    cut(&act(&sandbox, "label", "INV", &format!("B 400,300 {WORK}"), 1), "one net has the names");
    cut(&act(&sandbox, "netlist", "INV", &format!("none.cir {WORK_PDK}"), 1), "one net has 2001 names");
    let library = database.libraries().find(|library| library.name == "work").unwrap().id;
    let part = database.find_cell(library, "INV").unwrap();
    let top = database.create_cell(library, "TOP").unwrap();
    let top = database.add_view(top, ViewKind::Schematic).unwrap();
    database.place_instance(top, part, &format!("\u{1b}[31m{}", "y".repeat(10_000)), Transform::default()).unwrap();
    siliconcraft_storage::save(&sandbox.0.join("chip"), &database).unwrap();
    cut(&act(&sandbox, "erc", "TOP", WORK_PDK, 1), "cell \"TOP\": InstanceId(");
}

/// The message of a violation has names in it too: as many as a net has, and as long as that of a cell.
#[test]
fn a_violation_is_cut_in_text_and_complete_in_json() {
    let sandbox = project();
    draw_inverter(&sandbox);
    let mut database = load(&sandbox);
    let view = view_of(&database, "INV");
    let library = database.libraries().find(|library| library.name == "work").unwrap().id;
    let long = format!("\u{1b}[31m{}", "y".repeat(10_000));
    let part = database.create_cell(library, &long).unwrap();
    database.add_view(part, ViewKind::Symbol).unwrap();
    let inside = database.add_view(part, ViewKind::Schematic).unwrap();
    let net = database.create_net(inside, "P").unwrap();
    database.create_port(inside, "P", net, PortDirection::Input).unwrap();
    database.place_instance(view, part, "X1", Transform::default()).unwrap();
    for index in 0..2000 {
        let label = Geometry::Label { at: Point { x: 400, y: 300 }, text: format!("a_long_name_for_a_net_{index}") };
        database.insert_shape(view, LayerId(4_000_000_003), label).unwrap();
    }
    siliconcraft_storage::save(&sandbox.0.join("chip"), &database).unwrap();
    let text = act(&sandbox, "erc", "INV", WORK_PDK, 2);
    assert!(text.contains("name_conflict in cell \"INV\"") && text.contains("stale_symbol in cell \"INV\""), "{text}");
    assert!(!text.contains('\u{1b}') && text.lines().all(|line| line.len() < 4000), "{}", text.lines().map(str::len).max().unwrap());
    let report = act_json(&sandbox, "erc", "INV", WORK_PDK, 2);
    let messages: Vec<_> = report["erc"]["violations"].as_array().unwrap().iter().map(|found| found["message"].as_str().unwrap()).collect();
    assert!(messages.iter().any(|message| message.contains("a_long_name_for_a_net_1999")) && messages.iter().any(|message| message.len() > 10_000));
}
