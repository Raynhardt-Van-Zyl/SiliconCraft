//! Drawing, reading and checking schematics, and comparing them with layouts, against the package of
//! docs/pdk-package-format.md.

use std::collections::{BTreeMap, BTreeSet};

use proptest::prelude::*;
use siliconcraft_database::{CellView, PortDirection};
use siliconcraft_engine::Item;

use super::*;
use crate::tools::reply::Reply;
use crate::tools::verification::MAX_NETLIST;

const VERSION: &str = env!("CARGO_PKG_VERSION");

impl Scratch {
    /// A project with the documented package and the empty library `work`.
    pub(in crate::tools) fn documented() -> (Self, LibraryId) {
        Self::documented_with(&[])
    }

    /// The same with other texts in the files of the package.
    pub(in crate::tools) fn documented_with(changes: &[(&str, &str)]) -> (Self, LibraryId) {
        let scratch = Self::new();
        let package = scratch.0.join("package");
        fs::create_dir(package.join("models")).unwrap();
        for (fence, comment) in [("```toml\n", "# "), ("```spice\n", "* ")] {
            for block in include_str!("../../../../../docs/pdk-package-format.md").split(fence).skip(1) {
                let text = block.split("```").next().unwrap();
                let name = text.lines().next().and_then(|line| line.strip_prefix(comment)).unwrap();
                let text = changes.iter().fold(text.to_owned(), |text, (old, new)| text.replace(old, new));
                fs::write(package.join(name), text).unwrap();
            }
        }
        let mut database = Database::new().unwrap();
        let library = database.create_library("work").unwrap();
        scratch.save(&database);
        (scratch, library)
    }
}

/// An agent with the project of [`Scratch::documented`].
fn drawing(permission: Permission) -> (Scratch, LibraryId, Client) {
    let (scratch, library) = Scratch::documented();
    let client = scratch.serve(permission);
    (scratch, library, client)
}

impl Client {
    /// The schematic view of a new cell.
    fn sheet(&self, library: LibraryId, cell: &str) -> u64 {
        self.edit("schematic.create", json!({"library_id": library.0, "cell_name": cell}))["view_id"].as_u64().unwrap()
    }

    /// Some edits of one schematic as one step.
    fn draw(&self, view: u64, edits: Value) -> Value {
        self.edit("schematic.commit_edits", json!({"view_id": view, "label": "Draw", "edits": edits}))
    }

    fn inverter(&self, library: LibraryId) -> u64 {
        let view = self.sheet(library, "INV");
        self.draw(view, inverter());
        view
    }
}

/// The steps of the README, after the empty schematic.
fn inverter() -> Value {
    let sized = |device: &str, name: &str, offset: [i64; 2], width: &str| {
        let parameters = json!([{"name": "w", "value": width}, {"name": "l", "value": "130n"}]);
        json!({"schematic.place_device": {"device": device, "name": name, "offset": offset, "parameters": parameters}})
    };
    let wire = |from: Value, to: Value| json!({"schematic.draw_wire": {"from": from, "to": to}});
    let port = |name: &str, direction: &str, at: Value| json!({"schematic.add_port": {"name": name, "direction": direction, "at": at}});
    json!([
        sized("nmos_core", "MN", [0, 0], "1u"),
        sized("pmos_core", "MP", [0, 600], "2u"),
        wire(json!("MN.d"), json!("MP.d")),
        wire(json!("MN.g"), json!("MP.g")),
        wire(json!("MP.s"), json!("MP.b")),
        wire(json!("MN.s"), json!("MN.b")),
        wire(json!([0, 300]), json!([400, 300])),
        wire(json!([-200, 300]), json!([-400, 300])),
        port("A", "input", json!([-400, 300])),
        port("Y", "output", json!([400, 300])),
        port("VDD", "supply", json!("MP.s")),
        port("VSS", "ground", json!("MN.s")),
        {"schematic.generate_symbol": {}},
    ])
}

const CARDS: &str = "\
.subckt INV A Y VDD VSS
MN Y A VSS VSS nmos_core_model w=1u l=130n
MP Y A VDD VDD pmos_core_model w=2u l=130n
.ends INV
";

/// The nets of an answer as `name: pins | ports`.
fn nets(answer: &Value) -> Vec<String> {
    let words = |list: &Value| list.as_array().unwrap().iter().map(|name| name.as_str().unwrap().to_owned()).collect::<Vec<_>>().join(" ");
    let nets = answer["nets"].as_array().unwrap_or_else(|| panic!("{answer}"));
    nets.iter().map(|net| format!("{}: {} | {}", net["name"].as_str().unwrap(), words(&net["pins"]), words(&net["ports"]))).collect()
}

fn found<'a>(list: &'a Value, key: &str, value: impl Into<Value>) -> &'a Value {
    let value = value.into();
    list.as_array().unwrap().iter().find(|entry| entry[key] == value).unwrap_or_else(|| panic!("no {key} {value} in {list}"))
}

#[test]
fn an_inverter_is_drawn_in_one_step_and_the_answer_says_what_is_connected() {
    let (_scratch, library, client) = drawing(Permission::Edit);
    let view = client.sheet(library, "INV");
    let empty = client.content();
    let answer = client.draw(view, inverter());
    assert_eq!(answer["revision"], json!(client.revision()));
    assert_eq!((&answer["changed"], &answer["unsaved_changes"]), (&json!(true), &json!(true)));
    assert_eq!(nets(&answer), ["Y: MN.d MP.d | Y", "A: MN.g MP.g | A", "VSS: MN.s MN.b | VSS", "VDD: MP.s MP.b | VDD"]);
    assert_eq!(answer["ports_in_order"], json!(["A", "Y", "VDD", "VSS"]));
    let transistor = found(&answer["objects"], "name", "MP");
    assert_eq!((&transistor["kind"], &transistor["cell"], &transistor["offset"]), (&json!("instance"), &json!("pmos_core"), &json!([0, 600])));
    assert_eq!(transistor["parameters"], json!([{"name": "w", "value": "2u"}, {"name": "l", "value": "130n"}]));
    assert_eq!(
        transistor["pins"],
        json!([
            {"pin": "d", "at": [0, 400], "net": "Y"},
            {"pin": "g", "at": [-200, 600], "net": "A"},
            {"pin": "s", "at": [0, 800], "net": "VDD"},
            {"pin": "b", "at": [200, 600], "net": "VDD"},
        ])
    );
    let pins: Vec<_> = answer["symbol_pins"].as_array().unwrap().iter().map(|pin| (pin["pin"].clone(), pin["direction"].clone())).collect();
    assert_eq!(pins, [("A", "input"), ("Y", "output"), ("VDD", "supply"), ("VSS", "ground")].map(|(name, way)| (json!(name), json!(way))));

    // One entry of the log, under the name of the agent, and one step to undo.
    let log = client.call("history.audit_log", json!({}))["entries"].as_array().unwrap().last().unwrap().clone();
    assert_eq!((&log["label"], &log["origin"], &log["origin_name"]), (&json!("Draw"), &json!("agent"), &json!("layout agent")), "{log}");
    client.edit("history.undo", json!({}));
    assert_eq!(client.content(), empty);
    client.edit("history.redo", json!({}));

    let netlist = client.call("schematic.get_netlist", json!({"view_id": view}));
    let text = netlist["text"].as_str().unwrap();
    assert!(text.starts_with("* INV, revision ") && text.ends_with(CARDS), "{text}");
    assert_eq!(netlist["character_count"], json!(text.len()));
    assert_eq!(netlist["ports_in_order"], json!(["A", "Y", "VDD", "VSS"]));
    assert_eq!(netlist["models_needed"], json!(["nmos_core_model", "pmos_core_model"]));
    assert_eq!((&netlist["erc_status"], &netlist["erc_violation_count"]), (&json!("passed_checked_rules"), &json!(0)));
    assert_eq!((&netlist["pdk_name"], &netlist["pdk_version"]), (&json!("example"), &json!("1.0.0")));
    assert!(netlist.get("next_first").is_none());

    // The next one is of the design as it is then, and of the cell that is asked for.
    client.edit("schematic.set_parameters", json!({"view_id": view, "instance": "MP", "parameters": [{"name": "w", "value": "3u"}]}));
    let text = |view: u64| client.call("schematic.get_netlist", json!({"view_id": view}))["text"].as_str().unwrap().to_owned();
    assert!(text(view).contains("pmos_core_model w=3u"));
    let other = client.sheet(library, "OTHER");
    client.draw(other, json!([inverter()[0]]));
    assert!(text(view).contains(".subckt INV ") && !text(other).contains(".subckt INV "));
}

/// Each edit alone does the same as in a step of several, down to the IDs, and each is one step to undo.
#[test]
fn single_edits_make_the_same_design_as_one_step() {
    let (_other, library, together) = drawing(Permission::Edit);
    together.inverter(library);
    let (_scratch, library, client) = drawing(Permission::Edit);
    let view = client.sheet(library, "INV");
    let mut before = Vec::new();
    for edit in inverter().as_array().unwrap() {
        let (tool, arguments) = edit.as_object().unwrap().iter().next().unwrap();
        before.push(client.content());
        let mut arguments = arguments.clone();
        arguments["view_id"] = json!(view);
        client.edit(tool, arguments);
    }
    assert_eq!(client.design(Database::to_parts), together.design(Database::to_parts));
    for content in before.iter().rev() {
        client.edit("history.undo", json!({}));
        assert_eq!(client.content(), *content);
    }
}

#[test]
fn a_step_with_a_refused_edit_changes_nothing_and_names_the_edit() {
    let (_scratch, library, client) = drawing(Permission::Edit);
    let view = client.sheet(library, "TOP");
    let before = client.design(Database::to_parts);
    let device = |name: &str, x: i64| json!({"schematic.place_device": {"device": "nmos_core", "name": name, "offset": [x, 0]}});
    let wire = |from: &str, to: &str| json!({"schematic.draw_wire": {"from": from, "to": to}});
    let cases = [
        (
            json!([device("M1", 0), wire("M1.d", "M2.d")]),
            "invalid",
            "edit 2 of 2 (schematic.draw_wire): the schematic has no instance \"M2\", only [\"M1\"]",
        ),
        (json!([device("M1", 0), device("M1", 1000)]), "invalid", "edit 2 of 2 (schematic.place_device): "),
        (json!([wire("M1.d", "M2.d")]), "invalid", "edit 1 of 1 (schematic.draw_wire): the schematic has no instance \"M1\", it has none"),
        (json!([device("M1", 0), device("M2", 400)]), "invalid", "edit 2 of 2 (schematic.place_device): "),
        (json!([device("M1", 0), wire("M1.d", "drain")]), "invalid", "\"drain\" is not a place: give a pin as INSTANCE.PIN or a point as [x, y]"),
        (json!([device("M1", 0), wire("M1.d", "M1.x")]), "invalid", "edit 2 of 2 (schematic.draw_wire): "),
    ];
    for (edits, expected, reason) in cases {
        let (kind, message) = client.refused_edit("schematic.commit_edits", json!({"view_id": view, "label": "x", "edits": edits}));
        assert_eq!(kind, expected, "{message}");
        assert!(message.contains(reason), "{message}");
        assert_eq!(client.design(Database::to_parts), before);
    }
    // A step of nothing, of too much, or with something that is no edit of a schematic does not match the schema.
    let many = vec![json!({"schematic.add_junction": {"at": [0, 0]}}); 201];
    for edits in
        [json!([]), json!(many), json!([{"library.create": {"name": "x"}}]), json!([{"schematic.create": {"library_id": 1, "cell_name": "x"}}])]
    {
        let arguments = json!({"view_id": view, "label": "x", "edits": edits});
        assert_eq!(client.refused_edit("schematic.commit_edits", arguments).0, "invalid_arguments");
    }
    // Pins that touch are only connected on request.
    let mut touching = device("M2", 400);
    touching["schematic.place_device"]["connect_touching"] = json!(true);
    let answer = client.draw(view, json!([device("M1", 0), touching]));
    assert!(nets(&answer).iter().any(|net| net.ends_with(": M1.b M2.g | ")), "{answer}");
    // One edit alone is refused with the same reason, and no number.
    let (kind, message) = client.refused_edit("schematic.draw_wire", json!({"view_id": view, "from": "M3.d", "to": [0, 0]}));
    assert_eq!((kind.as_str(), message.contains("edit 1")), ("invalid", false), "{message}");
}

/// An agent cannot see the drawing, so the answers have to tell what an edit took apart or joined.
#[test]
fn the_answer_to_an_edit_shows_the_nets_that_it_changed() {
    let (_scratch, library, client) = drawing(Permission::Edit);
    let view = client.inverter(library);
    let edit = |tool: &str, mut arguments: Value| {
        arguments["view_id"] = json!(view);
        client.edit(tool, arguments)
    };
    // A pin that only a wire is on is not alone.
    let device = json!({"device": "nmos_core", "name": "MX", "offset": [0, 5000]});
    assert!(edit("schematic.place_device", device)["objects"][0]["pins"][0]["net"].is_null());
    edit("schematic.draw_wire", json!({"from": "MX.d", "to": [0, 5400]}));
    let listed = client.call("schematic.list_objects", json!({"view_id": view, "kind": "instance"}));
    let pins = &found(&listed["objects"], "name", "MX")["pins"];
    assert!(pins[0]["net"].is_string() && pins[1]["net"].is_null(), "{pins}");
    edit("schematic.remove_objects", json!({"instances": ["MX"]}));
    // Only the net of the wire, although the schematic has more.
    let answer = edit("schematic.draw_wire", json!({"from": [400, 300], "to": [600, 300]}));
    assert_eq!(nets(&answer), ["Y: MN.d MP.d | Y"]);
    let wire = found(&answer["objects"], "kind", "wire").clone();
    assert_eq!((&wire["from"], &wire["to"]), (&json!([400, 300]), &json!([600, 300])));

    // A label on a loose wire joins that to the net of the same name elsewhere.
    edit("schematic.draw_wire", json!({"from": [2000, 0], "to": [2400, 0]}));
    let answer = edit("schematic.add_label", json!({"name": "A", "at": [2000, 0]}));
    assert_eq!(nets(&answer), ["A: MN.g MP.g | A"]);
    assert_eq!(found(&answer["objects"], "kind", "label")["name"], "A");

    // A device that moves away leaves its wires, and its pins are on nothing.
    let answer = edit("schematic.move_instance", json!({"instance": "MN", "offset": [4000, 0], "mirror_x": true}));
    let moved = found(&answer["objects"], "name", "MN");
    assert_eq!((&moved["offset"], &moved["mirror_x"], &moved["rotation_deg"]), (&json!([4000, 0]), &json!(true), &json!(0)));
    assert!(moved["pins"].as_array().unwrap().iter().all(|pin| pin["net"].is_null()), "{moved}");
    assert_eq!(found(&moved["pins"], "pin", "d")["at"], json!([4000, -200]));
    let left = nets(&answer);
    assert!(left.contains(&"A: MP.g | A".to_owned()) && left.contains(&"Y: MP.d | Y".to_owned()), "{left:?}");
    assert_eq!(left.len(), 7, "three nets that lost a pin or two, and four pins alone: {left:?}");
    // What is left out of a move stays.
    let turned = edit("schematic.move_instance", json!({"instance": "MN", "rotation_deg": 90}));
    let moved = found(&turned["objects"], "name", "MN");
    assert_eq!((&moved["offset"], &moved["mirror_x"], &moved["rotation_deg"]), (&json!([4000, 0]), &json!(true), &json!(90)));
    let shifted = edit("schematic.move_instance", json!({"instance": "MN", "offset": [5000, 0]}));
    let moved = found(&shifted["objects"], "name", "MN");
    assert_eq!((&moved["offset"], &moved["mirror_x"], &moved["rotation_deg"]), (&json!([5000, 0]), &json!(true), &json!(90)));
    let nothing = json!({"view_id": view, "instance": "MN", "connect_touching": true});
    assert!(client.refused_edit("schematic.move_instance", nothing).1.contains("offset, rotation_deg or mirror_x"));

    let answer = edit("schematic.set_parameters", json!({"instance": "MP", "parameters": [{"name": "m", "value": "2"}]}));
    let set = &found(&answer["objects"], "name", "MP")["parameters"];
    assert_eq!((&found(set, "name", "m")["value"], &found(set, "name", "w")["value"]), (&json!("2"), &json!("2u")));

    // Removing takes instances and ports by name and drawings by ID.
    let answer = edit("schematic.remove_objects", json!({"instances": ["MN"], "ports": ["Y"], "shape_ids": [wire["shape_id"]]}));
    let removed: Vec<_> = answer["removed_objects"].as_array().unwrap().iter().map(|object| object["kind"].as_str().unwrap()).collect();
    assert_eq!(removed[..3], ["instance", "port", "wire"], "{answer}");
    assert_eq!(answer["ports_in_order"], json!(["A", "VDD", "VSS"]));
    assert_eq!(answer["objects"], json!([]));
    let refusals = [
        (json!({"instances": ["MN"]}), "no instance \"MN\", only [\"MP\"]"),
        (json!({"ports": ["Y"]}), "no port \"Y\", only [\"A\", \"VDD\", \"VSS\"]"),
        (json!({}), "nothing is named to be removed"),
    ];
    for (mut arguments, reason) in refusals {
        arguments["view_id"] = json!(view);
        let (kind, message) = client.refused_edit("schematic.remove_objects", arguments);
        assert!(kind == "invalid" && message.contains(reason), "{message}");
    }
}

/// Cells are placed by their symbol, and wires that cross are only connected by a junction.
#[test]
fn cells_are_placed_by_their_symbol_and_crossings_need_a_junction() {
    let (_scratch, library, client) = drawing(Permission::Edit);
    client.inverter(library);
    let cell = client.design(|database| database.find_cell(library, "INV").unwrap().0);
    let symbol = client.call("schematic.inspect_symbol", json!({"cell_id": cell}));
    assert_eq!((&symbol["name"], &symbol["pin_count"]), (&json!("INV"), &json!(4)));
    let at = |pin: &str| found(&symbol["pins"], "pin", pin)["at"].as_array().unwrap().iter().map(|v| v.as_i64().unwrap()).collect::<Vec<_>>();
    let (a, y) = (at("A"), at("Y"));

    let top = client.sheet(library, "TOP");
    let place = |name: &str, x: i64| json!({"schematic.place_cell": {"master_cell_id": cell, "name": name, "offset": [x, 0]}});
    let answer = client.draw(top, json!([place("X1", 0), place("X2", 3000), {"schematic.draw_wire": {"from": "X1.Y", "to": "X2.A"}}]));
    let first = found(&answer["objects"], "name", "X1");
    assert_eq!(found(&first["pins"], "pin", "A")["at"], json!(a));
    assert_eq!(found(&first["pins"], "pin", "Y")["at"], json!(y));
    assert_eq!(found(&first["pins"], "pin", "Y")["net"], found(&found(&answer["objects"], "name", "X2")["pins"], "pin", "A")["net"]);
    assert!(found(&first["pins"], "pin", "A")["net"].is_null());

    let cross = client.sheet(library, "CROSS");
    let wire = |from: [i64; 2], to: [i64; 2]| json!({"schematic.draw_wire": {"from": from, "to": to}});
    let label = |name: &str, at: [i64; 2]| json!({"schematic.add_label": {"name": name, "at": at}});
    client.draw(cross, json!([wire([0, 100], [200, 100]), wire([100, 0], [100, 200]), label("row", [0, 100])]));
    let listed = client.call("schematic.list_nets", json!({"view_id": cross}));
    assert_eq!((&listed["net_count"], &listed["netlist_fault_count"]), (&json!(2), &json!(0)), "{listed}");
    let answer = client.edit("schematic.add_junction", json!({"view_id": cross, "at": [100, 100]}));
    assert_eq!(nets(&answer), ["row:  | "]);
    assert_eq!(client.call("schematic.list_nets", json!({"view_id": cross}))["net_count"], 1);
    // A cell without a symbol cannot be placed, and the refusal says so.
    let cell = client.design(|database| database.find_cell(library, "CROSS").unwrap().0);
    let place = json!({"view_id": top, "master_cell_id": cell, "name": "X3", "offset": [6000, 0]});
    assert!(client.refused_edit("schematic.place_cell", place).1.contains("symbol"));
    assert!(client.refused("schematic.inspect_symbol", json!({"cell_id": cell})).1.contains("symbol"));
    // A symbol is only replaced on request.
    let port = json!({"view_id": top, "name": "IN", "direction": "input", "at": "X1.A"});
    client.edit("schematic.add_port", port);
    let answer = client.edit("schematic.generate_symbol", json!({"view_id": top}));
    assert_eq!(answer["symbol_pins"][0]["pin"], "IN");
    assert_eq!(answer["objects"], json!([]));
}

#[test]
fn every_object_and_net_of_a_large_schematic_is_listed_once() {
    const PARTS: usize = 90;
    let (scratch, library, client) = drawing(Permission::Edit);
    let view = client.sheet(library, "MANY");
    // All sources and bulks are one net of 180 pins, and every drain is alone.
    for from in (0..PARTS).step_by(45) {
        let edits: Vec<_> = (from..from + 45)
            .flat_map(|i| {
                let place = json!({"schematic.place_device": {"device": "nmos_core", "name": format!("M{i}"), "offset": [1000 * i, 0]}});
                let label = |pin: &str| json!({"schematic.add_label": {"name": "common", "at": format!("M{i}.{pin}")}});
                [place, label("s"), label("b")]
            })
            .collect();
        client.draw(view, json!(edits));
    }
    let objects = |arguments: Value| pages(&client, "schematic.list_objects", &arguments, "objects");
    let all_pages = objects(json!({"view_id": view}));
    assert!(all_pages.len() > 2);
    let id = |object: &Value| ["instance_id", "port_id", "shape_id"].iter().find_map(|key| object[*key].as_u64()).unwrap();
    let ids: Vec<u64> = all_pages.concat().iter().map(id).collect();
    let mut expected: Vec<u64> = client.design(|database| {
        let view = database.view(ViewId(view)).unwrap();
        view.instances.keys().map(|id| id.0).chain(view.shapes.keys().map(|id| id.0)).collect()
    });
    expected.sort_unstable();
    assert_eq!(ids, expected);
    assert_eq!(objects(json!({"view_id": view, "limit": 7})).concat(), all_pages.concat());
    let instances = objects(json!({"view_id": view, "kind": "instance"})).concat();
    assert_eq!(instances.len(), PARTS);
    assert_eq!(instances[3]["missing_parameters"], json!(["w", "l"]));
    assert_eq!(objects(json!({"view_id": view, "kind": "port"})), [Vec::<Value>::new()]);

    // The pieces of the large net follow one another and hold each pin once, however long the pages are.
    for limit in [1, 3, 500] {
        let entries = pages(&client, "schematic.list_nets", &json!({"view_id": view, "limit": limit}), "nets").concat();
        let common: Vec<_> = entries.iter().filter(|net| net["name"] == "common").collect();
        let mut pins = Vec::new();
        for piece in &common {
            assert_eq!(piece.get("first_pin").map_or(0, |first| first.as_u64().unwrap() as usize), pins.len());
            pins.extend(piece["pins"].as_array().unwrap().iter().map(|pin| pin["pin"].as_str().unwrap().to_owned()));
        }
        assert_eq!((common[0]["pin_count"].as_u64(), common.len()), (Some(2 * PARTS as u64), (2 * PARTS).div_ceil(32)));
        let mut expected: Vec<_> = (0..PARTS).flat_map(|i| ["b", "s"].map(|pin| format!("M{i}.{pin}"))).collect();
        pins.sort_unstable();
        expected.sort_unstable();
        assert_eq!(pins, expected);
        assert_eq!(entries.len() - common.len(), 2 * PARTS, "every gate and drain is a net of its own");
        assert!(entries.iter().filter(|net| net["name"] != "common").all(|net| net["generated"] == true));
    }
    assert_eq!(client.call("schematic.list_nets", json!({"view_id": view, "limit": 1}))["net_count"], json!(1 + 2 * PARTS));
    drop(scratch);
}

/// A netlist longer than an answer comes in pieces that are the whole text together, which is also what the file has.
#[test]
fn a_long_netlist_comes_in_pieces_or_as_a_new_file() {
    let (scratch, library, client) = drawing(Permission::Edit);
    client.inverter(library);
    let cell = client.design(|database| database.find_cell(library, "INV").unwrap().0);
    let top = client.sheet(library, "CHAIN");
    for from in (0..600).step_by(200) {
        let place = |i: usize| json!({"schematic.place_cell": {"master_cell_id": cell, "name": format!("X_with_a_rather_long_name_{i}"), "offset": [5000 * i, 0]}});
        client.draw(top, json!((from..from + 200).map(place).collect::<Vec<_>>()));
    }
    let (mut text, mut first, mut pieces) = (String::new(), 0, 0);
    loop {
        let page = client.call("schematic.get_netlist", json!({"view_id": top, "first": first}));
        let piece = page["text"].as_str().unwrap();
        assert!(piece.ends_with('\n'), "a piece ends with a line");
        text.push_str(piece);
        pieces += 1;
        match page.get("next_first") {
            Some(next) => first = next.as_u64().unwrap(),
            None => break assert_eq!(page["character_count"], json!(text.chars().count())),
        }
        assert_eq!(first, text.chars().count() as u64);
    }
    assert!(pieces > 1 && text.matches("\nX_with").count() == 600, "{pieces}");
    assert!(text.contains(CARDS));
    let export = json!({"view_id": top, "file_name": "chain.cir"});
    let answer = client.call("export.write_netlist", export.clone());
    assert_eq!((&answer["bytes"], &answer["subcircuit_count"]), (&json!(text.len()), &json!(2)));
    assert_eq!(answer["erc_status"], "failed", "a netlist with open pins is written, and says so");
    assert_eq!(fs::read_to_string(scratch.0.join("exports/chain.cir")).unwrap(), text);
    // It never replaces a file, and stays in its folder.
    assert!(client.refused("export.write_netlist", export).1.contains("chain.cir"));
    for (name, kind) in [("nul.cir", "invalid"), ("../x.cir", "invalid_arguments"), ("x.gds", "invalid_arguments"), ("a/b.cir", "invalid_arguments")]
    {
        assert_eq!(client.refused("export.write_netlist", json!({"view_id": top, "file_name": name})).0, kind, "{name}");
    }
    assert_eq!(fs::read_dir(scratch.0.join("exports")).unwrap().count(), 1);
}

proptest! {
    /// The pieces of any text are the text, each ends with a line where it can, and none is too long.
    #[test]
    fn the_pieces_of_a_text_are_the_text(lines in proptest::collection::vec("[ -~\u{e9}\u{1F600}\"\\\\\u{1}\t]{0,3000}", 0..60)) {
        let text = lines.join("\n");
        let (mut whole, mut first) = (String::new(), 0);
        loop {
            let mut reply = Reply::new();
            reply.set("revision", json!(1));
            let next = reply.text_page("text", &text, first);
            let shown = reply.into_text();
            prop_assert!(shown.len() <= MAX_REPLY_BYTES);
            let piece = serde_json::from_str::<Value>(&shown).unwrap()["text"].as_str().unwrap().to_owned();
            whole.push_str(&piece);
            let Some(next) = next else { break };
            prop_assert!(next > first && (piece.ends_with('\n') || !piece.contains('\n')));
            first = next;
        }
        prop_assert_eq!(whole, text);
    }
}

#[test]
fn the_devices_of_the_package_are_listed_with_pins_and_parameters() {
    let (_scratch, library, client) = drawing(Permission::Edit);
    let devices = pages(&client, "technology.list_devices", &json!({"limit": 3}), "devices").concat();
    let names: Vec<_> = devices.iter().map(|device| device["device"].as_str().unwrap()).collect();
    assert_eq!(names, ["nmos_core", "pmos_low_vt", "pmos_core", "gate_resistor"]);
    let pmos = &devices[2];
    assert_eq!((&pmos["kind"], &pmos["spice_model"], &pmos["recognised_in_layout"]), (&json!("pmos"), &json!("pmos_core_model"), &json!(true)));
    assert_eq!(devices[1]["spice_subcircuit"], "pmos_low_vt");
    assert_eq!(pmos["pins"][0], json!({"pin": "d", "at": [0, -200], "direction": "in_out"}));
    let required = |name: &str| found(&pmos["parameters"], "name", name)["required"].clone();
    assert_eq!((required("w"), required("ad")), (json!(true), json!(false)));
    assert_eq!(pmos["finger_width"]["min_nm"], 200);
    assert_eq!((&devices[0]["finger_width"], &devices[3]["recognised_in_layout"]), (&json!({"min_nm": 200, "max_nm": 10000}), &json!(false)));
    // The pins are where a device has them once it is placed.
    let view = client.sheet(library, "ALL");
    for (i, device) in devices.iter().enumerate() {
        let place = json!({"view_id": view, "device": device["device"], "name": format!("D{i}"), "offset": [0, 2000 * i]});
        let placed = client.edit("schematic.place_device", place)["objects"][0].clone();
        for (shown, pin) in placed["pins"].as_array().unwrap().iter().zip(device["pins"].as_array().unwrap()) {
            let [x, y] = [0, 1].map(|axis| pin["at"][axis].as_i64().unwrap());
            assert_eq!((&shown["pin"], &shown["at"]), (&pin["pin"], &json!([x, y + 2000 * i as i64])));
        }
    }
    let place = json!({"view_id": view, "device": "nmos_big", "name": "D9", "offset": [9000, 0]});
    assert!(client.refused_edit("schematic.place_device", place).1.contains("nmos_big"));
}

#[test]
fn the_electrical_check_places_each_violation_and_goes_stale() {
    let (_scratch, library, client) = drawing(Permission::Edit);
    let inverter = client.inverter(library);
    let status = |view: u64| client.call("verification.get_status", json!({"view_id": view}))["checks"][0].clone();
    assert_eq!(status(inverter), json!({"tool": "verification.run_erc", "status": "not_run"}));
    let checked = client.call("verification.run_erc", json!({"view_id": inverter}));
    assert_eq!((&checked["status"], &checked["violations"]), (&json!("passed_checked_rules"), &json!([])));
    assert_eq!((&checked["tool_version"], &checked["pdk_version"]), (&json!(VERSION), &json!("1.0.0")));
    assert!(checked["checked_rules"].as_array().unwrap().len() > 5 && checked["not_checked"].as_str().unwrap().contains("voltages"));
    assert_eq!(status(inverter)["status"], "passed_checked_rules");

    // Two inverters of which nothing is connected, and the faults of the cell below.
    let cell = client.design(|database| database.find_cell(library, "INV").unwrap().0);
    let top = client.sheet(library, "TOP");
    let place = |name: &str, x: i64| json!({"schematic.place_cell": {"master_cell_id": cell, "name": name, "offset": [x, 0]}});
    client.draw(top, json!([place("X1", 0), place("X2", 5000)]));
    let late = status(inverter);
    assert_eq!((&late["status"], &late["status_when_checked"]), (&json!("stale"), &json!("passed_checked_rules")));
    client.edit("schematic.move_instance", json!({"view_id": inverter, "instance": "MN", "offset": [4000, 0]}));

    let whole = client.call("verification.run_erc", json!({"view_id": top}));
    assert_eq!((&whole["status"], &whole["schematic_count"]), (&json!("failed"), &json!(2)));
    let violations = pages(&client, "verification.run_erc", &json!({"view_id": top, "limit": 3}), "violations").concat();
    assert_eq!(violations.len() as u64, whole["violation_count"].as_u64().unwrap());
    assert_eq!(json!(violations), whole["violations"]);
    let inside = found(&json!(violations), "cell", "INV").clone();
    assert_eq!(inside["view_id"], json!(inverter));
    let open = violations.iter().find(|violation| violation["objects"][0]["pin"] == "X1.A").unwrap();
    assert_eq!((&open["cell"], &open["stops_netlist"]), (&json!("TOP"), &json!(false)));
    assert!(open["at"].is_array() && open["message"].is_string() && open["rule"].is_string());
    assert_eq!(status(top)["violation_count"], whole["violation_count"]);

    // Another run of the same check is about the design as it is then.
    client.edit("schematic.move_instance", json!({"view_id": inverter, "instance": "MN", "offset": [0, 0], "connect_touching": true}));
    let repaired = client.call("verification.run_erc", json!({"view_id": top}));
    assert!(repaired["violation_count"].as_u64() < whole["violation_count"].as_u64(), "{repaired}");
    assert!(repaired["violations"].as_array().unwrap().iter().all(|violation| violation["cell"] == "TOP"), "{repaired}");
    // The same check of another schematic at the same revision is about that one.
    let inside = client.call("verification.run_erc", json!({"view_id": inverter}));
    assert_eq!((&inside["view_id"], &inside["status"], &inside["violations"]), (&json!(inverter), &json!("passed_checked_rules"), &json!([])));
    let netlist = client.call("schematic.get_netlist", json!({"view_id": top}));
    assert_eq!((&netlist["subcircuit_count"], &netlist["models_needed"]), (&json!(2), &json!(["nmos_core_model", "pmos_core_model"])), "{netlist}");

    // An empty schematic was not checked.
    let empty = client.sheet(library, "EMPTY");
    let checked = client.call("verification.run_erc", json!({"view_id": empty}));
    assert_eq!((&checked["status"], &checked["without_instances"][0]["cell"]), (&json!("not_verified"), &json!("EMPTY")));
    assert!(client.refused("verification.run_erc", json!({"view_id": client.layout_of("EMPTY")})).1.contains("expected a schematic"));
}

impl Client {
    /// A new layout view of a cell.
    fn layout_of(&self, cell: &str) -> u64 {
        let id = self.design(|database| database.libraries().find_map(|library| database.find_cell(library.id, cell).ok()).unwrap());
        self.edit("cell.add_view", json!({"cell_id": id.0, "kind": "layout"}))["created"][0]["id"].as_u64().unwrap()
    }

    fn draw_layout(&self, view: u64, shapes: &[(u32, [i64; 4])], labels: &[(u32, [i64; 2], &str)]) {
        let shape = |layer: u32, geometry: Value| json!({"layout.create_shape": {"view_id": view, "layer_id": layer, "geometry": geometry}});
        let rectangles = shapes.iter().map(|&(layer, [x0, y0, x1, y1])| shape(layer, json!({"rect": {"min_nm": [x0, y0], "max_nm": [x1, y1]}})));
        let labels = labels.iter().map(|&(layer, at, text)| shape(layer, json!({"label": {"at_nm": at, "text": text}})));
        self.edit("transaction.commit", json!({"label": "Draw", "commands": rectangles.chain(labels).collect::<Vec<_>>()}));
    }
}

/// A layout of the inverter: an NMOS of 1000 by 130 under a PMOS of 2000 by 130, each with a tap.
pub(super) const SHAPES: [(u32, [i64; 4]); 24] = [
    (1, [0, 0, 330, 1000]),
    (3, [-30, -30, 360, 1030]),
    (2, [100, -20, 230, 3620]),
    (1, [0, 1600, 330, 3600]),
    (4, [-30, 1570, 360, 3630]),
    (5, [-240, 1450, 1000, 3900]),
    (1, [500, 50, 600, 150]),
    (4, [470, 20, 630, 180]),
    (1, [500, 1650, 600, 1750]),
    (3, [470, 1620, 630, 1780]),
    (11, [0, -200, 900, -100]),
    (11, [0, -200, 60, 60]),
    (11, [540, -200, 580, 100]),
    (11, [0, 3700, 900, 3760]),
    (11, [0, 3560, 60, 3760]),
    (11, [540, 1700, 580, 3760]),
    (11, [270, 0, 330, 3600]),
    (10, [20, 20, 40, 40]),
    (10, [550, 60, 570, 80]),
    (10, [20, 3570, 40, 3590]),
    (10, [550, 1710, 570, 1730]),
    (10, [290, 100, 310, 120]),
    (10, [290, 1700, 310, 1720]),
    (11, [330, 1280, 500, 1320]),
];
const LABELS: [(u32, [i64; 2], &str); 4] = [(11, [300, -150], "VSS"), (11, [300, 3730], "VDD"), (11, [300, 1300], "Y"), (2, [165, 1300], "A")];

/// The inverter as a schematic and as a layout.
fn inverter_bench() -> (Scratch, LibraryId, Client, u64, u64) {
    let (scratch, library, client) = drawing(Permission::Edit);
    let schematic = client.inverter(library);
    let layout = client.layout_of("INV");
    client.draw_layout(layout, &SHAPES, &LABELS);
    (scratch, library, client, schematic, layout)
}

#[test]
fn a_layout_matches_its_schematic_until_one_of_them_changes() {
    let (_scratch, _, client, schematic, layout) = inverter_bench();
    let compare = json!({"view_id": layout, "schematic_view_id": schematic});
    let answer = client.call("verification.run_lvs", compare.clone());
    assert_eq!((&answer["status"], &answer["matched"], &answer["problems"]), (&json!("matched"), &json!(true), &json!([])), "{answer}");
    assert_eq!(answer["meaning"], "The layout matches: 2 device(s) and 4 net(s) correspond");
    assert_eq!(answer["compared_with"], json!({"schematic_view_id": schematic, "cell": "INV", "erc_status": "passed_checked_rules"}));
    assert_eq!(answer["layout_transistors"], json!([{"device": "nmos_core", "count": 1}, {"device": "pmos_core", "count": 1}]));
    assert_eq!(answer["ports"], json!({"layout": 4, "layout_ports_from": "labels", "other": 4}));
    assert_eq!(answer["substrate"], json!({"net": "VSS", "tap_count": 1, "transistor_count": 1}));
    assert_eq!((&answer["merged_parallel"], &answer["revision"]), (&json!("nothing"), &json!(client.revision())));
    assert_eq!(answer["not_covered"]["unrecognised_devices"], json!(["gate_resistor"]));
    assert_eq!((&answer["pdk_name"], &answer["pdk_version"], &answer["tool_version"]), (&json!("example"), &json!("1.0.0"), &json!(VERSION)));
    assert!(answer["scope"].as_str().unwrap().contains("not a sign-off result"));
    let status = || found(&client.call("verification.get_status", json!({"view_id": layout}))["checks"], "tool", "verification.run_lvs").clone();
    assert_eq!((&status()["status"], &status()["difference_count"]), (&json!("matched"), &json!(0)));

    // A match is stale as soon as anything has changed, and is not one any more.
    client.edit("schematic.set_parameters", json!({"view_id": schematic, "instance": "MP", "parameters": [{"name": "w", "value": "3u"}]}));
    let stale = status();
    assert_eq!((&stale["status"], &stale["status_when_checked"]), (&json!("stale"), &json!("matched")));
    assert_eq!(stale["checked_revision"], answer["revision"]);
    let answer = client.call("verification.run_lvs", compare.clone());
    assert_eq!((&answer["status"], &answer["matched"], &answer["difference_count"]), (&json!("mismatched"), &json!(false), &json!(1)));
    let difference = &answer["problems"][0];
    assert_eq!((&difference["problem"], &difference["parameter"]), (&json!("parameter"), &json!("w")));
    assert_eq!((&difference["layout"], &difference["other"]), (&json!("2000n"), &json!("3u")));
    assert_eq!(difference["devices"], json!([{"layout": "M_100_1600", "other": "MP"}]));
    let channel = json!({"layer_id": 1, "bounds": {"min_nm": [100, 1600], "max_nm": [230, 3600]}});
    assert_eq!(difference["layout_places"], json!([{"device": "M_100_1600", "channel": channel}]));
    assert_eq!(status()["status"], "mismatched");
    client.edit("history.undo", json!({}));
    assert_eq!(status()["status"], "stale", "the design is as it was checked, and the check still has to run again");
    assert_eq!(client.call("verification.run_lvs", compare)["status"], "matched");
}

pub(super) const OTHER: &str = "a netlist of another tool
.subckt inverter y a gnd! vdd
MP y a vdd vdd pmos_core_model w=2u l=130n
MN y a gnd! gnd! nmos_core_model w=1u l=130n
.ends
";

#[test]
fn a_layout_is_compared_with_the_text_of_a_netlist() {
    let (_scratch, _, client, schematic, layout) = inverter_bench();
    let compare = |netlist: &str, top: &str| json!({"view_id": layout, "netlist": netlist, "top": top});
    let same = OTHER.replace("gnd!", "vss");
    let answer = client.call("verification.run_lvs", compare(&same, "INVERTER"));
    assert_eq!((&answer["status"], &answer["matched"]), (&json!("matched"), &json!(true)), "{answer}");
    assert_eq!(answer["compared_with"], json!({"netlist_title": "a netlist of another tool", "top": "INVERTER"}));

    // Names on both sides, and the place of what is in the layout.
    let answer = client.call("verification.run_lvs", compare(OTHER, "inverter"));
    let ports = found(&answer["problems"], "problem", "ports");
    assert_eq!((&answer["matched"], &ports["only_in_layout"][0]["layout"]), (&json!(false), &json!("VSS")), "{answer}");
    assert_eq!(ports["only_in_other"], json!([{"other": "gnd!", "layout": "VSS"}]));
    assert_eq!((&ports["layout_places"][0]["net"], &ports["layout_places"][0]["first_shape"]["layer_id"]), (&json!("VSS"), &json!(1)));
    assert_eq!(ports["layout_places"].as_array().unwrap().len(), 1, "one net is one place, although both sides name it");
    let crossed = same.replace("MN y a vss", "MN y vdd vss");
    let answer = client.call("verification.run_lvs", compare(&crossed, "inverter"));
    let connection = found(&answer["problems"], "problem", "connection");
    assert_eq!(
        (&connection["layout_net"], &connection["other_net"]),
        (&json!({"layout": "A", "other": "a"}), &json!({"other": "vdd", "layout": "VDD"}))
    );
    assert_eq!(connection["terminals"], json!([{"layout": "M_100_0 gate", "other": "MN gate"}]));
    assert_eq!(connection["layout_places"][0]["net"], "A");
    assert_eq!(connection["layout_places"][1]["channel"]["bounds"], json!({"min_nm": [100, 0], "max_nm": [230, 1000]}));
    // Two terminals of one transistor are on the wrong net, and the transistor is in one place.
    let lifted = same.replace("MN y a vss vss", "MN y a vdd vdd");
    let answer = client.call("verification.run_lvs", compare(&lifted, "inverter"));
    let connection = found(&answer["problems"], "problem", "connection");
    let places: Vec<_> = connection["layout_places"].as_array().unwrap().iter().map(|place| [&place["net"], &place["device"]]).collect();
    assert_eq!(connection["terminals"].as_array().unwrap().len(), 2, "{connection}");
    assert_eq!(places, [[&json!("VSS"), &Value::Null], [&Value::Null, &json!("M_100_0")]]);
    let extra = same.replace(".ends", "M3 y a vss vss nmos_core_model w=9u l=130n\n.ends");
    let answer = client.call("verification.run_lvs", compare(&extra, "inverter"));
    let missing = found(&answer["problems"], "problem", "devices_only_in_other");
    assert_eq!((&missing["model"], &missing["layout_places"]), (&json!("nmos_core_model"), &json!([])));
    let other_model = same.replace("nmos_core_model", "nmos_big");
    let answer = client.call("verification.run_lvs", compare(&other_model, "inverter"));
    assert_eq!((&answer["matched"], &answer["status"]), (&json!(false), &json!("mismatched")));

    // Every page names the same result, without gaps.
    let wrong = OTHER.replace("w=2u", "w=3u").replace("l=130n", "l=150n");
    let all = client.call("verification.run_lvs", compare(&wrong, "inverter"))["problems"].clone();
    assert!(all.as_array().unwrap().len() > 2, "{all}");
    let mut paged = compare(&wrong, "inverter");
    paged["limit"] = json!(1);
    assert_eq!(json!(pages(&client, "verification.run_lvs", &paged, "problems").concat()), all);

    // Nothing is read from disk, and the text has a limit.
    let include = "title\n.include C:/secret/models.lib\n".to_owned() + OTHER.split_once('\n').unwrap().1;
    let (kind, message) = client.refused("verification.run_lvs", compare(&include, "inverter"));
    assert_eq!(kind, "unsupported");
    assert!(message.contains("No file is read here") && !message.contains("does not exist"), "{message}");
    let library = "title\n.lib 'models.lib' tt\n".to_owned() + OTHER.split_once('\n').unwrap().1;
    assert!(client.refused("verification.run_lvs", compare(&library, "inverter")).1.contains(".lib"));
    let long = format!("{same}*{}", "x".repeat(MAX_NETLIST));
    assert_eq!(client.refused("verification.run_lvs", compare(&long, "inverter")).0, "invalid_arguments");

    // One other side has to be given, and it is known which.
    for arguments in [
        json!({"view_id": layout}),
        json!({"view_id": layout, "netlist": same}),
        json!({"view_id": layout, "top": "inverter"}),
        json!({"view_id": layout, "netlist": same, "top": "inverter", "schematic_view_id": schematic}),
    ] {
        assert!(client.refused("verification.run_lvs", arguments).1.contains("either schematic_view_id, or both netlist and top"));
    }
    assert!(client.refused("verification.run_lvs", json!({"view_id": layout, "schematic_view_id": layout})).1.contains("expected a schematic"));
    assert_eq!(client.refused("verification.run_lvs", json!({"view_id": schematic, "schematic_view_id": schematic})).0, "invalid");
}

#[test]
fn fingers_match_one_transistor_only_when_merging_is_asked_for() {
    let (_scratch, _, client, _, layout) = inverter_bench();
    let split = OTHER
        .replace("gnd!", "vss")
        .replace("MP y a vdd vdd pmos_core_model w=2u", "MP1 y a vdd vdd pmos_core_model w=1u l=130n\nMP2 y a vdd vdd pmos_core_model w=1u");
    let mut compare = json!({"view_id": layout, "netlist": split, "top": "inverter"});
    assert_eq!(client.call("verification.run_lvs", compare.clone())["matched"], false);
    compare["merge_parallel"] = json!("multipliers");
    let answer = client.call("verification.run_lvs", compare.clone());
    assert_eq!((&answer["matched"], &answer["merged_parallel"]["other_result_count"]), (&json!(false), &json!(1)));
    compare["merge_parallel"] = json!("widths");
    let answer = client.call("verification.run_lvs", compare);
    assert_eq!((&answer["matched"], &answer["merged_parallel"]["by"]), (&json!(true), &json!("widths")), "{answer}");
}

/// Without a tap nobody knows the net of the bulk, so nothing is proven, whatever the rest compares to.
#[test]
fn a_layout_that_is_not_understood_never_reads_as_a_match() {
    let (_scratch, _, client, schematic, layout) = inverter_bench();
    let tap = client.design(|database| {
        let shapes = &database.view(ViewId(layout)).unwrap().shapes;
        shapes.values().find(|shape| shape.geometry == rect(550, 60, 570, 80)).unwrap().id.0
    });
    client.edit("layout.remove_shape", json!({"view_id": layout, "shape_id": tap}));
    let answer = client.call("verification.run_lvs", json!({"view_id": layout, "schematic_view_id": schematic}));
    assert_eq!((&answer["status"], &answer["matched"]), (&json!("incomplete"), &json!(false)), "{answer}");
    assert!(answer["meaning"].as_str().unwrap().contains("neither a match nor a proven difference"));
    assert!(answer["not_understood_count"].as_u64().unwrap() > 0 && answer["status_of_understood_part"].is_string());
    let first = &answer["problems"][0];
    assert_eq!(first["problem"], "not_understood");
    assert!(first["message"].is_string() && first["layout_places"].is_array(), "{first}");
    let status = client.call("verification.get_status", json!({"view_id": layout}));
    assert_eq!(found(&status["checks"], "tool", "verification.run_lvs")["status"], "incomplete");
}

#[test]
fn the_nets_of_a_layout_show_shorts_opens_and_loose_ends() {
    let (_scratch, library, client) = drawing(Permission::Edit);
    client.sheet(library, "BLOCK");
    let layout = client.layout_of("BLOCK");
    let empty = client.call("verification.extract_nets", json!({"view_id": layout}));
    assert_eq!((&empty["status"], &empty["shorts_checked"], &empty["opens_checked"]), (&json!("not_checked"), &json!(false), &json!(false)));
    let wires =
        [(11, [0, 0, 1000, 100]), (11, [0, 300, 1000, 400]), (11, [2000, 0, 2500, 100]), (12, [5000, 0, 5040, 40]), (11, [900, 0, 1000, 400])];
    let labels = [(11, [10, 10], "in"), (11, [10, 310], "out"), (11, [2010, 10], "in"), (11, [9000, 9000], HOSTILE), (3, [0, 0], "wrong layer")];
    client.draw_layout(layout, &wires, &labels);
    let answer = client.call("verification.extract_nets", json!({"view_id": layout}));
    assert_eq!((&answer["status"], &answer["net_count"], &answer["named_net_count"]), (&json!("found"), &json!(2), &json!(2)), "{answer}");
    assert_eq!((&answer["shorts_checked"], &answer["opens_checked"]), (&json!(true), &json!(true)));
    let problems = &answer["problems"];
    let short = found(problems, "problem", "short");
    assert_eq!((&short["names"], &short["between"]), (&json!(["in", "out"]), &json!(["in", "out"])));
    assert_eq!(short["chain"].as_array().unwrap().len(), 3);
    assert_eq!(short["chain"][0]["bounds"], json!({"min_nm": [0, 0], "max_nm": [1000, 100]}));
    let open = found(problems, "problem", "open");
    assert_eq!(open["name"], "in");
    let places: Vec<_> = open["pieces"].as_array().unwrap().iter().map(|piece| piece["label_at_nm"].clone()).collect();
    assert_eq!(places, [json!([10, 10]), json!([2010, 10])]);
    assert_eq!(found(problems, "reason", "no_conductor")["text"], HOSTILE);
    assert_eq!(found(problems, "reason", "layer_not_conducting")["text"], "wrong layer");
    let cut = found(problems, "problem", "dangling_cut");
    assert_eq!((&cut["joins_layer_ids"], &cut["covers_layer_ids"]), (&json!([]), &json!([])));
    assert_eq!(problems.as_array().unwrap().len(), 5);
    let paged = pages(&client, "verification.extract_nets", &json!({"view_id": layout, "limit": 2}), "problems").concat();
    assert_eq!(json!(paged), *problems);
    let nets = pages(&client, "verification.extract_nets", &json!({"view_id": layout, "show": "nets", "limit": 1}), "nets").concat();
    assert_eq!(nets.iter().map(|net| net["shape_count"].as_u64().unwrap()).collect::<Vec<_>>(), [3, 1]);
    assert_eq!(client.call("verification.get_status", json!({"view_id": layout}))["checks"][1]["short_count"], 1);

    // Another run is about the design as it is then: without the shape between them, the two nets are apart.
    client.edit("layout.remove_shape", json!({"view_id": layout, "shape_id": short["chain"][1]["shape_id"]}));
    let answer = client.call("verification.extract_nets", json!({"view_id": layout}));
    assert_eq!((&answer["short_count"], &answer["net_count"]), (&json!(0), &json!(3)));
    client.edit("history.undo", json!({}));

    // A shape in a placed cell is named by the way down to it.
    let cell = client.design(|database| database.find_cell(library, "BLOCK").unwrap().0);
    client.sheet(library, "OUTER");
    let outer = client.layout_of("OUTER");
    client.edit("cell.place_instance", json!({"view_id": outer, "master_cell_id": cell, "name": "X1", "offset_nm": [7, 0]}));
    let answer = client.call("verification.extract_nets", json!({"view_id": outer, "show": "nets"}));
    assert_eq!((&answer["status"], &answer["labels_in_placed_cells"]), (&json!("found"), &json!(5)), "a cut is loose: {answer}");
    let shape = &answer["nets"][0]["first_shape"];
    assert_eq!((&shape["inside"][0]["name"], &shape["bounds"]["min_nm"]), (&json!("X1"), &json!([7, 0])));
    let status = client.call("verification.get_status", json!({"view_id": layout}));
    assert_eq!(status["checks"][1]["status"], "stale");
    // The same check of another layout at the same revision is about that one.
    let inside = client.call("verification.extract_nets", json!({"view_id": layout}));
    assert_eq!((&inside["labels_in_placed_cells"], &inside["problems"]), (&json!(0), problems));
    // One name can show no short.
    client.draw_layout(outer, &[], &[(11, [17, 10], "in")]);
    let answer = client.call("verification.extract_nets", json!({"view_id": outer}));
    assert_eq!((&answer["names"], &answer["shorts_checked"], &answer["opens_checked"]), (&json!(1), &json!(false), &json!(false)), "{answer}");
}

/// Whatever the design holds is data in the answers of the new tools too, and a schematic that other tools broke
/// can still be listed.
#[test]
fn a_schematic_that_cannot_be_read_is_listed_with_the_reason() {
    let (scratch, library) = Scratch::documented();
    let mut database = scratch.saved();
    let cell = database.create_cell(library, HOSTILE).unwrap();
    let view = database.add_view(cell, ViewKind::Schematic).unwrap();
    let part = database.create_cell(library, "PART").unwrap();
    let instance = database.place_instance(view, part, HOSTILE, Transform::default()).unwrap();
    database.set_parameter(view, instance, HOSTILE, HOSTILE).unwrap();
    let net = database.create_net(view, HOSTILE).unwrap();
    let port = database.create_port(view, HOSTILE, net, PortDirection::Input).unwrap();
    database.insert_shape(view, LayerId(77), Geometry::Label { at: p(0, 0), text: "\u{1}".repeat(3000) }).unwrap();
    scratch.save(&database);
    let client = scratch.serve(Permission::Edit);
    let listed = client.call("schematic.list_objects", json!({"view_id": view.0}));
    let objects = &listed["objects"];
    assert_eq!((&objects[0]["name"], &objects[0]["parameters"][0]["value"]), (&json!(HOSTILE), &json!(HOSTILE)));
    assert_eq!((&objects[1]["port_id"], &objects[2]["kind"]), (&json!(port.0), &json!("unreadable")), "{listed}");
    assert!(listed["nets_unknown"].is_string() && objects[0].get("pins").is_none());
    for (tool, arguments) in [("schematic.list_nets", json!({"view_id": view.0})), ("schematic.get_netlist", json!({"view_id": view.0}))] {
        assert!(client.text(tool, &arguments).1, "{tool}");
    }
    let refused = client.refused_edit("schematic.move_instance", json!({"view_id": view.0, "instance": "none", "offset": [0, 0]})).1;
    assert!(!refused.contains('\n'), "a name in a refusal is quoted: {refused}");
    // The other schematic tools take only a schematic.
    let layout = client.edit("cell.add_view", json!({"cell_id": part.0, "kind": "layout"}))["created"][0]["id"].clone();
    for tool in ["schematic.list_objects", "schematic.list_nets", "schematic.get_netlist", "verification.run_erc"] {
        assert_eq!(client.refused(tool, json!({"view_id": layout})).0, "invalid", "{tool}");
        assert_eq!(client.refused(tool, json!({"view_id": 999})).0, "invalid", "{tool}");
    }
    assert_eq!(client.refused_edit("schematic.add_junction", json!({"view_id": layout, "at": [0, 0]})).0, "invalid");
}

/// The answer to an edit stays inside its limit, and says what it leaves out.
#[test]
fn the_answer_to_a_very_large_step_counts_what_it_leaves_out() {
    let (_scratch, library, client) = drawing(Permission::Edit);
    let view = client.sheet(library, "MANY");
    let place = |i: usize| json!({"schematic.place_device": {"device": "nmos_core", "name": format!("M{i}"), "offset": [1000 * i, 0]}});
    let answer = client.draw(view, json!((0..200).map(place).collect::<Vec<_>>()));
    let shown = answer["objects"].as_array().unwrap().len();
    assert!(shown > 20 && shown < 200, "{shown}");
    assert_eq!((&answer["objects_cut_from"], &answer["nets_cut_from"]), (&json!(200), &json!(800)));
    let names: Vec<_> = (0..200).map(|i| format!("M{i}")).collect();
    let answer = client.edit("schematic.remove_objects", json!({"view_id": view, "instances": names}));
    assert_eq!((&answer["removed_objects_cut_from"], &answer["nets"]), (&json!(200), &json!([])));
}

/// The person who reads the log sees who made each edit and what it was.
#[test]
fn edits_of_a_schematic_are_logged_under_the_name_of_the_agent() {
    let (_scratch, library, client) = drawing(Permission::Edit);
    let view = client.sheet(library, "TOP");
    client.edit("schematic.place_device", json!({"view_id": view, "device": "nmos_core", "name": "M1", "offset": [0, 0]}));
    let log = client.call("history.audit_log", json!({}))["entries"].clone();
    assert!(log.as_array().unwrap().iter().all(|entry| entry["origin"] == "agent" && entry["origin_name"] == "layout agent"), "{log}");
    assert_eq!(log.as_array().unwrap().len(), 2);
    assert!(log[1]["label"].as_str().unwrap().contains("nmos_core"), "{log}");
}

/// What a comparison does not cover is told in full, or with how much is left out.
#[test]
fn no_parameter_or_device_that_a_comparison_leaves_out_is_dropped() {
    let names: Vec<_> = (0..40).map(|i| format!("p{i}")).collect();
    let mut sharing: Vec<_> = (0..12).map(|i| format!("nmos_{i}")).collect();
    let device = |name: &String| {
        format!(
            "[[devices]]\nname = '{name}'\nkind = 'nmos'\nspice_model = 'nmos_core_model'\nspice_definition = 'model'\n\
             terminals = ['d', 'g', 's', 'b']\nparameters = ['w', 'l']\n\n"
        )
    };
    let more = "# devices.toml\n".to_owned() + &sharing.iter().map(device).collect::<String>();
    let parameters = format!("parameters = ['w', 'l', '{}']", names.join("', '"));
    let (scratch, library) = Scratch::documented_with(&[("# devices.toml\n", &more), ("parameters = [\"w\", \"l\", \"m\"]", &parameters)]);
    let client = scratch.serve(Permission::Edit);
    client.sheet(library, "INV");
    let layout = client.layout_of("INV");
    client.draw_layout(layout, &SHAPES, &LABELS);
    let answer = client.call("verification.run_lvs", json!({"view_id": layout, "netlist": OTHER, "top": "inverter"}));
    let not = &answer["not_covered"];
    assert_eq!(found(&not["parameters_not_extracted"], "device", "nmos_core")["parameters"], json!(names));
    sharing.push("nmos_core".into());
    assert_eq!(not["models_shared_by_devices"], json!([{"model": "nmos_core_model", "devices": sharing}]));
}

/// Whether `w` is the width of one finger or of all of them is not in the names of the parameters.
#[test]
fn a_device_says_which_parameter_counts_the_fingers_in_its_width() {
    let counting = [("parameters = [\"w\", \"l\", \"m\"]", "parameters = [\"w\", \"l\", \"ng\", \"m\"]\nfinger_count = \"ng\"")];
    let (scratch, _) = Scratch::documented_with(&counting);
    let answer = scratch.serve(Permission::ReadOnly).call("technology.list_devices", json!({}));
    let devices = answer["devices"].as_array().unwrap();
    let counts: Vec<_> = devices.iter().map(|device| (device["device"].as_str().unwrap(), device.get("finger_count_parameter"))).collect();
    assert_eq!(counts, [("nmos_core", Some(&json!("ng"))), ("pmos_low_vt", None), ("pmos_core", None), ("gate_resistor", None)]);
}

/// A cell with a schematic of its own is no device, whatever its name is, so it needs no parameters.
#[test]
fn only_devices_are_said_to_need_parameters() {
    let (_scratch, library, client) = drawing(Permission::Edit);
    let cell = client.edit("library.create_cell", json!({"library_id": library.0, "name": "nmos_core"}))["created"][0]["id"].clone();
    client.edit("cell.add_view", json!({"cell_id": cell, "kind": "schematic"}));
    let view = client.sheet(library, "TOP");
    client.edit("cell.place_instance", json!({"view_id": view, "master_cell_id": cell, "name": "X1", "offset_nm": [0, 0]}));
    let listed = client.call("schematic.list_objects", json!({"view_id": view}));
    assert_eq!(listed["objects"][0]["cell"], "nmos_core");
    assert!(listed["objects"][0].get("missing_parameters").is_none(), "{listed}");
}

/// A net can have more names than an answer shows for each of its pins, and then it says so.
#[test]
fn a_pin_on_a_net_with_many_names_says_how_many_it_leaves_out() {
    let (scratch, library, client) = drawing(Permission::Edit);
    let view = client.sheet(library, "TOP");
    let device = json!({"view_id": view, "device": "nmos_core", "name": "M1", "offset": [0, 0]});
    client.edit("schematic.place_device", device);
    client.edit("project.save", json!({}));
    drop(client);
    let mut database = scratch.saved();
    for i in 0..9 {
        let (layer, geometry) = Item::Label { at: p(0, 200), name: format!("n{i}") }.to_shape().unwrap();
        database.insert_shape(ViewId(view), layer, geometry).unwrap();
    }
    scratch.save(&database);
    let client = scratch.serve(Permission::Edit);
    let listed = client.call("schematic.list_objects", json!({"view_id": view, "kind": "instance"}));
    assert_eq!(listed["objects"][0]["pins"][0]["net"], json!({"names": ["n0", "n1", "n2", "n3"], "names_cut_from": 9}));
}

/// What one random edit does, with small numbers so that edits meet each other.
type Step = (u8, [i64; 4], u8, bool);

/// The step as a call, or nothing if there is no object for it.
fn random_edit(view: &CellView, (kind, [a, b, c, d], choice, flag): Step) -> Option<(&'static str, Value)> {
    let names: Vec<&str> = view.instances.values().map(|instance| instance.name.as_str()).collect();
    let instance = (!names.is_empty()).then(|| names[usize::from(choice) % names.len()]);
    let place = |x: i64, y: i64| match instance {
        Some(instance) if (x + y) % 3 == 0 => json!(format!("{instance}.{}", ["d", "g", "s", "b"][(x + 2 * y).rem_euclid(4) as usize])),
        _ => json!([100 * x, 100 * y]),
    };
    let name = ["a", "b", "c"][usize::from(choice) % 3];
    Some(match kind {
        0..=2 => {
            let device = if choice.is_multiple_of(2) { "nmos_core" } else { "pmos_core" };
            let name = format!("M{choice}");
            let turned = json!([0, 90, 180, 270][d as usize % 4]);
            let offset = json!([200 * a, 200 * b]);
            let arguments = json!({"device": device, "name": name, "offset": offset, "rotation_deg": turned, "connect_touching": flag});
            ("schematic.place_device", arguments)
        }
        3..=8 => ("schematic.draw_wire", json!({"from": place(a, b), "to": place(c, d)})),
        9 => ("schematic.add_label", json!({"name": name, "at": place(a, b)})),
        10 => ("schematic.add_junction", json!({"at": place(a, b)})),
        11 => ("schematic.add_port", json!({"name": name, "direction": "input", "at": place(a, b)})),
        12 | 13 => {
            ("schematic.move_instance", json!({"instance": instance?, "offset": [200 * a, 200 * b], "mirror_x": flag, "connect_touching": c > 3}))
        }
        14 => ("schematic.set_parameters", json!({"instance": instance?, "parameters": [{"name": "w", "value": format!("{choice}u")}]})),
        _ => {
            let shapes: Vec<_> = view.shapes.keys().map(|id| id.0).collect();
            let ports: Vec<_> = view.ports.values().map(|port| port.name.clone()).collect();
            let mut arguments = json!({});
            if flag && !shapes.is_empty() {
                let mut chosen = vec![shapes[a as usize % shapes.len()], shapes[b as usize % shapes.len()]];
                chosen.dedup();
                arguments["shape_ids"] = json!(chosen);
            }
            if c > 5 {
                arguments["instances"] = json!([instance?]);
            }
            if d > 5 && !ports.is_empty() {
                arguments["ports"] = json!([ports[a as usize % ports.len()]]);
            }
            ("schematic.remove_objects", arguments)
        }
    })
}

/// The nets of a schematic as sets: the name if there is one, the pins and the ports.
fn net_sets(client: &Client, view: u64) -> BTreeMap<String, (BTreeSet<String>, BTreeSet<String>)> {
    let entries = pages(client, "schematic.list_nets", &json!({"view_id": view}), "nets").concat();
    let mut nets: BTreeMap<_, (BTreeSet<_>, BTreeSet<_>)> = BTreeMap::new();
    for entry in entries {
        let (pins, ports) = nets.entry(entry["name"].as_str().unwrap().to_owned()).or_default();
        pins.extend(entry["pins"].as_array().unwrap().iter().map(|pin| pin["pin"].as_str().unwrap().to_owned()));
        ports.extend(entry["ports"].as_array().into_iter().flatten().map(|port| port.as_str().unwrap().to_owned()));
    }
    nets
}

proptest! {
    #![proptest_config(ProptestConfig { cases: 32, ..ProptestConfig::default() })]

    /// After any edit the answer has every object that is new or different, every one that is gone, and every net
    /// that is not what it was. The same edits as one step make the same design.
    #[test]
    fn the_answer_to_any_edit_tells_all_that_it_did(
        steps in proptest::collection::vec((0..18_u8, [0..8_i64, 0..8_i64, 0..8_i64, 0..8_i64], 0..6_u8, any::<bool>()), 1..40)
    ) {
        let (_scratch, library, client) = drawing(Permission::Edit);
        let view = client.sheet(library, "TOP");
        let read = || client.design(|database| database.view(ViewId(view)).unwrap().clone());
        let mut made = Vec::new();
        let (mut old, mut old_nets) = (read(), net_sets(&client, view));
        for step in steps {
            let Some((tool, mut arguments)) = random_edit(&old, step) else { continue };
            let edit = json!({tool: arguments.clone()});
            arguments["view_id"] = json!(view);
            arguments["base_revision"] = json!(client.revision());
            let before = client.design(Database::to_parts);
            let (text, refused) = client.text(tool, &arguments);
            if refused {
                prop_assert_eq!(client.design(Database::to_parts), before);
                continue;
            }
            made.push(edit);
            let answer: Value = serde_json::from_str(&text).unwrap();
            let (now, nets) = (read(), net_sets(&client, view));

            let id = |object: &Value| ["instance_id", "port_id", "shape_id"].iter().find_map(|key| object[*key].as_u64()).unwrap();
            let ids = |key: &str| answer[key].as_array().into_iter().flatten().map(id).collect::<BTreeSet<_>>();
            let mut expected: BTreeSet<_> = now.instances.values().filter(|part| old.instances.get(&part.id) != Some(part)).map(|part| part.id.0).collect();
            expected.extend(now.ports.keys().filter(|id| !old.ports.contains_key(id)).map(|id| id.0));
            expected.extend(now.shapes.keys().filter(|id| !old.shapes.contains_key(id)).map(|id| id.0));
            prop_assert_eq!(ids("objects"), expected);
            let mut gone: BTreeSet<_> = old.instances.keys().filter(|id| !now.instances.contains_key(id)).map(|id| id.0).collect();
            gone.extend(old.ports.keys().filter(|id| !now.ports.contains_key(id)).map(|id| id.0));
            gone.extend(old.shapes.keys().filter(|id| !now.shapes.contains_key(id)).map(|id| id.0));
            prop_assert_eq!(ids("removed_objects"), gone);

            let texts = |list: &Value| list.as_array().into_iter().flatten().map(|text| text.as_str().unwrap().to_owned()).collect::<BTreeSet<_>>();
            let shown: BTreeMap<_, _> = answer["nets"].as_array().unwrap().iter()
                .map(|net| (net["name"].as_str().unwrap().to_owned(), (texts(&net["pins"]), texts(&net["ports"])))).collect();
            for (name, net) in &shown {
                prop_assert_eq!(nets.get(name), Some(net));
            }
            for (name, net) in &nets {
                prop_assert!(shown.contains_key(name) || old_nets.get(name) == Some(net), "{} is not in {}", name, answer);
            }
            // The pins of a part are on the nets that the list of nets has them on.
            for part in answer["objects"].as_array().unwrap().iter().filter(|object| object["kind"] == "instance") {
                for pin in part["pins"].as_array().unwrap() {
                    let full = format!("{}.{}", part["name"].as_str().unwrap(), pin["pin"].as_str().unwrap());
                    let (name, (pins, _)) = nets.iter().find(|(_, (pins, _))| pins.contains(&full)).unwrap();
                    prop_assert!(pin["net"] == json!(name) || (pin["net"].is_null() && pins.len() == 1), "{} {}", pin, name);
                }
            }
            (old, old_nets) = (now, nets);
        }
        if !made.is_empty() {
            let (_other, library, together) = drawing(Permission::Edit);
            let view = together.sheet(library, "TOP");
            together.draw(view, json!(made));
            prop_assert_eq!(together.design(Database::to_parts), client.design(Database::to_parts));
            together.edit("history.undo", json!({}));
            prop_assert_eq!(together.design(|database| database.view(ViewId(view)).unwrap().shapes.len()), 0);
        }
    }
}
