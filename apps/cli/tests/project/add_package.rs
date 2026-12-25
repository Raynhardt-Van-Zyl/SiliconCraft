//! The `add-package` command: a project that was made without a PDK package gets one, or stays as it was.

use std::collections::BTreeMap;

use super::lvs::{inverter, project_with};
use super::schematic::{PDK as FOLDER, act, draw_inverter, project, run, write_documented_package};
use super::*;

/// Every file of a folder with its bytes.
fn files(dir: &Path) -> BTreeMap<PathBuf, Vec<u8>> {
    let mut found = BTreeMap::new();
    let mut folders = vec![dir.to_path_buf()];
    while let Some(folder) = folders.pop() {
        for entry in fs::read_dir(folder).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                folders.push(path);
            } else {
                found.insert(path.strip_prefix(dir).unwrap().to_path_buf(), fs::read(&path).unwrap());
            }
        }
    }
    found
}

fn digest(sandbox: &Sandbox, project: &str) -> String {
    siliconcraft_storage::read_lock(&sandbox.0.join(project)).unwrap().sha256
}

#[test]
fn an_imported_layout_gets_a_package_and_every_check_then_runs() {
    let (shapes, labels) = inverter();
    let (sandbox, ..) = project_with(&shapes, &labels, str::to_owned);
    let layers: Vec<_> = [1, 2, 3, 4, 5, 6, 10, 11].iter().map(|layer| format!("--layer-map {layer}={layer}/0")).collect();
    let layers = layers.join(" ");
    run(&sandbox, &format!("export-gds amplifier INV inv.gds --library analog {layers}"), 0);
    run(&sandbox, "new later", 0);
    run(&sandbox, "add-library later analog", 0);
    run(&sandbox, &format!("import-gds later inv.gds --library analog {layers}"), 0);

    let checks =
        ["drc {} INV", "nets {} INV", "lvs {} INV --netlist inv.cir --top INVERTER", "off-grid {} INV", "snap {} INV --shape 16"].map(|command| {
            let text = format!("{command} --library analog --pdk process");
            move |project: &str| text.replace("{}", project)
        });
    let none = "does not support this: the project has no PDK package. Add one with siliconcraft-cli add-package <project folder> --pdk <package \
                folder>\n";
    for check in &checks {
        assert!(run(&sandbox, &check("later"), 1).ends_with(none));
    }

    let before = files(&sandbox.0.join("later"));
    let package = format!("PDK package example 1.0.0 (SHA-256 {})", digest(&sandbox, "amplifier"));
    let fit = "\
The design uses these layers. Only their numbers could be compared, so check that the names are what it was drawn with:
  1 is \"active\", drawing, GDSII 1/0: 4 shape(s)
  2 is \"gate\", drawing, GDSII 2/0: 3 shape(s)
  3 is \"nplus\", drawing, GDSII 3/0: 2 shape(s)
  4 is \"pplus\", drawing, GDSII 4/0: 2 shape(s)
  5 is \"nwell\", drawing, GDSII 5/0: 1 shape(s)
  6 is \"low_vt\", marker, GDSII 6/0: 1 shape(s)
  10 is \"contact\", drawing, GDSII 10/0: 6 shape(s)
  11 is \"metal1\", drawing, GDSII 11/0: 10 shape(s)
";
    let expected = format!("{package} fits project \"later\" at revision 32. This was a dry run, and nothing was added\n{fit}");
    assert_eq!(run(&sandbox, "add-package later --pdk process --dry-run", 0), expected);
    assert_eq!(files(&sandbox.0.join("later")), before);
    assert_eq!(run(&sandbox, "add-package later --pdk process", 0), format!("Added {package} to project \"later\" at revision 32\n{fit}"));

    // The lock is the only new file, and the same as in a project that was made with the package.
    let mut expected = before;
    expected.insert("technology.lock".into(), fs::read(sandbox.0.join("amplifier/technology.lock")).unwrap());
    assert_eq!(files(&sandbox.0.join("later")), expected);
    for command in ["add-package later --pdk process", "add-package later --pdk process --dry-run"] {
        let expected = format!("Nothing to do: project \"later\" at revision 32 has {package} already\n");
        assert_eq!(run(&sandbox, command, 0), expected);
    }
    assert_eq!(files(&sandbox.0.join("later")), expected);

    for check in &checks {
        // Both have the same shapes in the same order, but not the same IDs and revisions.
        let report = |project: &str| {
            let output = sandbox.cli().args(check(project).split(' ')).arg("--json").output().unwrap();
            let code = output.status.code().unwrap();
            assert!([0, 2].contains(&code) && output.stderr.is_empty(), "{}: {output:?}", check(project));
            let mut report: Value = serde_json::from_slice(&output.stdout).unwrap();
            report.as_object_mut().unwrap().remove("revision").unwrap();
            (code, without_ids(report))
        };
        if check("").starts_with("snap") {
            assert_eq!(report("later").1["snapped"], json!([]));
        } else {
            assert_eq!(report("later"), report("amplifier"));
        }
    }
    assert!(run(&sandbox, &checks[2]("later"), 0).contains("\nMatched: 2 device(s) and 4 net(s) correspond\n"));
}

/// Two fingers whose shared source goes on as a tap of the substrate, as in the cells of a real process. The package says how
/// such a tap is recognised and how fingers are counted, and it comes after the layout.
#[test]
fn a_folded_transistor_with_an_abutted_tap_is_linked_once_the_package_is_there() {
    let shapes = [
        (1, [0, 0, 1400, 600]),
        (2, [200, -180, 300, 780]),
        (2, [600, -180, 700, 780]),
        (2, [200, 700, 700, 780]),
        (3, [-30, -30, 1000, 630]),
        (4, [1000, -30, 1430, 630]),
        (11, [60, 100, 140, 1000]),
        (11, [60, 940, 900, 1000]),
        (11, [820, 100, 900, 1000]),
        (11, [400, 100, 500, 200]),
        (10, [80, 120, 120, 160]),
        (10, [840, 120, 880, 160]),
        (10, [430, 130, 470, 170]),
    ];
    let labels = [(11, [100, 500], "S"), (11, [450, 150], "D"), (2, [450, 740], "G")];
    let sandbox = bare(|design, library| {
        let cell = design.create_cell(library, "FET").unwrap();
        let view = design.add_view(cell, ViewKind::Layout).unwrap();
        super::lvs::draw(design, view, &shapes);
        for (layer, [x, y], text) in labels {
            design.insert_shape(view, LayerId(layer), Geometry::Label { at: Point { x, y }, text: text.into() }).unwrap();
        }
    });
    let file = sandbox.0.join(FOLDER).join("devices.toml");
    let text = fs::read_to_string(&file).unwrap();
    let counting = "parameters = [\"w\", \"l\", \"m\", \"ng\"]\noptional_parameters = [\"m\", \"ng\"]\nfinger_count = \"ng\"";
    let tied =
        text.replacen("parameters = [\"w\", \"l\", \"m\"]", counting, 1).replacen("implant = 4\nvia", "implant = 4\nabutted_min_nm = 300\nvia", 1);
    assert_eq!(tied.len(), text.len() + counting.len() - "parameters = [\"w\", \"l\", \"m\"]".len() + "abutted_min_nm = 300\n".len());
    fs::write(file, tied).unwrap();

    let with_pdk = format!("--library work --pdk {FOLDER}");
    assert!(run(&sandbox, &format!("add-package chip --pdk {FOLDER}"), 0).contains("\n  4 is \"pplus\", drawing, GDSII 4/0: 1 shape(s)\n"));
    act(&sandbox, "create", "FET", &with_pdk, 0);
    act(&sandbox, "device", "FET", &format!("M1 nmos_core --at 0,0 --set w=1.2u --set l=100n --set ng=2 {with_pdk}"), 0);
    for port in ["D in_out M1.d", "G input M1.g", "S ground M1.s"] {
        act(&sandbox, "port", "FET", &format!("{port} --library work"), 0);
    }
    act(&sandbox, "label", "FET", "S M1.b --library work", 0);
    let ask = |question: &str, code: i32| -> Value {
        serde_json::from_str(&run(&sandbox, &format!("probe chip FET {with_pdk} {question} --json"), code)).unwrap()
    };
    let report = ask("--instance M1 --merge multipliers", 0);
    assert_eq!(
        (&report["links"][0]["channels"], &report["asked"]["bounds_nm"]),
        (&json!({ "layout": 2, "schematic": 2 }), &json!([[200, 0], [700, 600]]))
    );
    assert_eq!(ask("--instance M1", 2)["links"][0]["channels"], json!({ "layout": 2, "schematic": 2 }));
    // A point on the tap, right of the edge of the implants. It is on the net of the source and in no channel.
    let report = ask("--at 1200,300 --merge multipliers", 0);
    assert_eq!((&report["channels_here"], &report["nets_here"][0]["schematic"]), (&json!([]), &json!([{ "net": "S", "path": [] }])), "{report}");
    assert_eq!(report["nets_here"][0]["layout"][0]["bounds_nm"], json!([[0, 0], [1400, 1000]]));
}

fn without_ids(value: Value) -> Value {
    match value {
        Value::Object(members) => {
            Value::Object(members.into_iter().filter(|(name, _)| name != "id").map(|(name, value)| (name, without_ids(value))).collect())
        }
        Value::Array(items) => Value::Array(items.into_iter().map(without_ids).collect()),
        other => other,
    }
}

#[test]
fn a_schematic_that_was_begun_without_a_package_is_finished_and_checked_with_one() {
    let sandbox = Sandbox::new();
    write_documented_package(&sandbox);
    run(&sandbox, "new chip", 0);
    run(&sandbox, "add-library chip work", 0);
    act(&sandbox, "create", "WIRES", "--library work", 0);
    act(&sandbox, "wire", "WIRES", "0,0 0,200 --library work", 0);
    act(&sandbox, "port", "WIRES", "A input 0,0 --library work", 0);
    let expected = format!("\n{}\n", "The design uses no layers yet");
    assert!(run(&sandbox, &format!("add-package chip --pdk {FOLDER}"), 0).ends_with(&expected));

    draw_inverter(&sandbox);
    let with_pdk = format!("--library work --pdk {FOLDER}");
    act(&sandbox, "wire", "WIRES", &format!("0,200 200,200 {with_pdk}"), 0);
    assert!(act(&sandbox, "erc", "INV", &with_pdk, 0).contains("ERC passed the checked rules in 1 schematic(s)"));
    act(&sandbox, "netlist", "INV", &format!("inv.cir {with_pdk}"), 0);

    // The same as in a project that had the package from the start, except for the revision in its title.
    let made = project();
    draw_inverter(&made);
    act(&made, "netlist", "INV", &format!("inv.cir {with_pdk}"), 0);
    let circuit = |sandbox: &Sandbox| fs::read_to_string(sandbox.0.join("inv.cir")).unwrap().split_once('\n').unwrap().1.to_owned();
    assert_eq!(circuit(&sandbox), circuit(&made));
}

/// A project `chip` without a package, with the one of the documentation beside it, and this design.
fn bare(fill: impl FnOnce(&mut Database, siliconcraft_database::LibraryId)) -> Sandbox {
    let sandbox = Sandbox::new();
    write_documented_package(&sandbox);
    run(&sandbox, "new chip", 0);
    let mut design = Database::new().unwrap();
    let library = design.create_library("work").unwrap();
    fill(&mut design, library);
    siliconcraft_storage::save(&sandbox.0.join("chip"), &design).unwrap();
    sandbox
}

#[test]
fn a_report_says_what_to_look_at_and_json_has_all_of_it() {
    let sandbox = bare(|design, library| {
        for index in 0..22 {
            let cell = design.create_cell(library, &format!("OFF{index}")).unwrap();
            let view = design.add_view(cell, ViewKind::Layout).unwrap();
            design.insert_shape(view, LayerId(11), rect(0, 0, 101, 100)).unwrap();
        }
        let cell = design.create_cell(library, "ROUND").unwrap();
        let view = design.add_view(cell, ViewKind::Layout).unwrap();
        design.insert_shape(view, LayerId(15), vertical_wire(0, 10, PathEnd::Round)).unwrap();
        // The symbol of a transistor, drawn before there was a package.
        let cell = design.create_cell(library, "nmos_core").unwrap();
        let view = design.add_view(cell, ViewKind::Symbol).unwrap();
        for (x, name) in ["d", "g", "s", "b"].into_iter().enumerate() {
            let net = design.create_net(view, name).unwrap();
            design.create_port(view, name, net, siliconcraft_database::PortDirection::InOut).unwrap();
            // The number of pins in a drawing (ADR 0003).
            let pin = Geometry::Label { at: Point { x: 200 * x as i64, y: 0 }, text: name.into() };
            design.insert_shape(view, LayerId(4_000_000_004), pin).unwrap();
        }
    });
    let text = run(&sandbox, &format!("add-package chip --pdk {FOLDER} --dry-run"), 0);
    let cells: Vec<_> = (0..20).map(|index| format!("  cell \"OFF{index}\" of library \"work\": 1 shape(s)\n")).collect();
    let start = "\n  11 is \"metal1\", drawing, GDSII 11/0: 22 shape(s)\n  15 is \"metal1_label\", label, GDSII 11/2: 1 shape(s)\n\
                 Off the manufacturing grid of the package. snap moves them to it, or says which one it can't move:\n";
    let end = "\nStand for the PDK device of the same name in schematics:\n  cell \"nmos_core\" of library \"work\"\n";
    assert!(
        text.contains(&format!("{start}{}  and 2 more, which --json lists\nNot compared with the manufacturing grid:\n", cells.join(""))),
        "{text}"
    );
    assert!(text.ends_with(end) && text.contains("\n  cell \"ROUND\" of library \"work\": "), "{text}");

    let add = |extra: &str| serde_json::from_str::<Value>(&run(&sandbox, &format!("add-package chip --pdk {FOLDER} --json{extra}"), 0)).unwrap();
    let mut dry = add(" --dry-run");
    let added = add("");
    let lock = json!({ "name": "example", "version": "1.0.0", "sha256": digest(&sandbox, "chip") });
    let layer = |id: u32, name: &str, purpose: &str, datatype: u16, shapes: usize| json!({ "layer_id": id, "name": name, "purpose": purpose, "gds_layer": 11, "gds_datatype": datatype, "shapes": shapes });
    let mut off_grid: Vec<_> = (0..22).map(|index| json!({ "library": "work", "cell": format!("OFF{index}"), "shapes": 1 })).collect();
    assert_eq!(added["off_grid"], Value::Array(std::mem::take(&mut off_grid)));
    let not_compared = added["grid_not_compared"].as_array().unwrap();
    assert!(not_compared.len() == 1 && not_compared[0]["cell"] == "ROUND" && not_compared[0]["reason"].as_str().unwrap().contains("round"));
    let revision = siliconcraft_storage::load(&sandbox.0.join("chip")).unwrap().1.revision().unwrap().0;
    let expected = json!({
        "name": "chip",
        "revision": revision,
        "status": "added",
        "package": lock,
        "layers": [layer(11, "metal1", "drawing", 0, 22), layer(15, "metal1_label", "label", 2, 1)],
        "off_grid": added["off_grid"],
        "grid_not_compared": added["grid_not_compared"],
        "placed_instances": 0,
        "device_cells": [{ "library": "work", "cell": "nmos_core" }],
    });
    assert_eq!(added, expected);
    assert_eq!(dry["status"].take(), "fits");
    dry["status"] = json!("added");
    assert_eq!(dry, added);
    assert_eq!(add(""), json!({ "name": "chip", "revision": revision, "status": "already_added", "package": lock }));
    assert_eq!(summary(&sandbox.cli().args(["info", "chip", "--pdk", FOLDER, "--json"]).output().unwrap())["technology"], lock);
}

/// The grid check covers the shapes of each cell and not where cells are placed, and `snap` can't move a wire onto the grid
/// whose width does not fit. The report must not read as if all of the layout were on the grid, or could be put there.
#[test]
fn a_report_says_what_the_grid_check_leaves_out() {
    let sandbox = bare(|design, library| {
        let [leaf, top, wire] = ["LEAF", "TOP", "WIRE"].map(|name| design.create_cell(library, name).unwrap());
        let [in_leaf, in_top, in_wire] = [leaf, top, wire].map(|cell| design.add_view(cell, ViewKind::Layout).unwrap());
        design.insert_shape(in_leaf, LayerId(11), rect(0, 0, 100, 100)).unwrap();
        // One nanometre off a grid of five.
        design.place_instance(in_top, leaf, "X1", Transform { offset: Point { x: 1, y: 0 }, ..Transform::default() }).unwrap();
        design.insert_shape(in_wire, LayerId(11), vertical_wire(0, 7, PathEnd::Flush)).unwrap();
        // The parts of a schematic are not on the grid of the package, so they are not counted.
        let schematic = design.add_view(top, ViewKind::Schematic).unwrap();
        design.place_instance(schematic, leaf, "X1", Transform::default()).unwrap();
    });
    let text = run(&sandbox, &format!("add-package chip --pdk {FOLDER} --dry-run"), 0);
    let end = "\nOff the manufacturing grid of the package. snap moves them to it, or says which one it can't move:\n\
               \x20 cell \"WIRE\" of library \"work\": 1 shape(s)\n\
               The positions of the 1 placed instance(s) in layouts are not compared with the grid\n";
    assert!(text.ends_with(end), "{text}");
    let report: Value = serde_json::from_str(&run(&sandbox, &format!("add-package chip --pdk {FOLDER} --json"), 0)).unwrap();
    assert_eq!((&report["placed_instances"], &report["off_grid"][0]["cell"]), (&json!(1), &json!("WIRE")));
    let refused = run(&sandbox, &format!("snap chip WIRE --library work --pdk {FOLDER}"), 1);
    assert!(refused.contains("width 7"), "{refused}");
}

#[test]
fn a_refusal_leaves_every_byte_of_the_project_as_it_was() {
    let sandbox = bare(|design, library| {
        let cell = design.create_cell(library, "TOP").unwrap();
        let view = design.add_view(cell, ViewKind::Layout).unwrap();
        design.insert_shape(view, LayerId(68), rect(0, 0, 100, 100)).unwrap();
        let cell = design.create_cell(library, "PMOS_CORE").unwrap();
        design.add_view(cell, ViewKind::Schematic).unwrap();
    });
    run(&sandbox, &format!("new bound --pdk {FOLDER}"), 0);
    fs::create_dir(sandbox.0.join("empty")).unwrap();
    let manifest = fs::read_to_string(sandbox.0.join(FOLDER).join("pdk.toml")).unwrap();
    let digest = digest(&sandbox, "bound");
    let expected = "engine::Session::add_package refused invalid input: the PDK package \"example\" version \"1.0.0\" does not fit the design, and \
                    nothing was added. It does not have every layer that the design uses: layer 68 in cell \"TOP\" of library \"work\". The numbers \
                    have to be those of the package, so import the layout into a new project that is made with the package and map them there. Cells \
                    have names that the package uses: cell \"PMOS_CORE\" of library \"work\" (\"PMOS_CORE\" is the name of the PDK device \
                    \"pmos_core\", so give the cell another name). No command renames a cell, so draw it with another name in a new project \
                    that is made with the package\n";
    let newer = format!(
        "engine::Session::add_package refused invalid input: the project has the PDK package \"example\" version \"1.0.0\" (SHA-256 {digest}), and \
         newer holds another one, \"example\" version \"1.1.0\" (SHA-256 "
    );
    fs::create_dir(sandbox.0.join("newer")).unwrap();
    for (name, bytes) in files(&sandbox.0.join(FOLDER)) {
        let target = sandbox.0.join("newer").join(name);
        fs::create_dir_all(target.parent().unwrap()).unwrap();
        fs::write(target, bytes).unwrap();
    }
    fs::write(sandbox.0.join("newer/pdk.toml"), manifest.replace("version = \"1.0.0\"", "version = \"1.1.0\"")).unwrap();
    let before = files(&sandbox.0);
    for (line, reason) in [
        (format!("add-package chip --pdk {FOLDER}"), expected),
        ("add-package bound --pdk newer".into(), newer.as_str()),
        ("add-package chip --pdk empty".into(), "empty has no pdk.toml"),
        ("add-package empty --pdk newer".into(), "project.toml"),
        ("add-package chip".into(), "--pdk is required to select the PDK package to add"),
        (format!("add-package --pdk {FOLDER}"), "a project folder is required"),
        (format!("add-package chip more --pdk {FOLDER}"), "unexpected argument \"more\""),
        (format!("info chip --pdk {FOLDER} --dry-run"), "unexpected option \"--dry-run\""),
    ] {
        for line in [line.clone(), format!("{line} --json")] {
            let refused = run(&sandbox, &line, 1);
            assert!(refused.contains(reason), "{line}: {refused}");
        }
    }
    let dry = run(&sandbox, &format!("add-package chip --pdk {FOLDER} --dry-run"), 1);
    assert_eq!(dry, expected);
    assert!(
        run(&sandbox, "add-package bound --pdk newer", 1)
            .ends_with("). A project can't change to another package or to another version of its package\n")
    );
    assert_eq!(files(&sandbox.0), before);
}

/// The files of a project as version 0.1.0 wrote them, without a package.
const OLD: [(&str, &str); 4] = [
    ("project.toml", "name = \"Old\"\nschema_version = 1\ncreated_with = \"SiliconCraft 0.1.0\"\n"),
    ("design.json", "{\n  \"format\": \"siliconcraft-design/1\",\n  \"next_id\": 5,\n  \"revision\": 4\n}\n"),
    (
        "libraries/L1.json",
        r#"{
  "library": {
    "id": 1,
    "name": "work",
    "cells": [
      2
    ],
    "read_only": false
  },
  "cells": [
    {
      "id": 2,
      "library": 1,
      "name": "TOP",
      "views": [
        3
      ]
    }
  ]
}
"#,
    ),
    (
        "layouts/V3.json",
        r#"{
  "id": 3,
  "cell": 2,
  "kind": "layout",
  "shapes": [
    {
      "id": 4,
      "layer": 11,
      "geometry": {
        "rect": {
          "min": {
            "x": 0,
            "y": 0
          },
          "max": {
            "x": 200,
            "y": 200
          }
        }
      },
      "net": null
    }
  ],
  "instances": [],
  "nets": [],
  "ports": []
}
"#,
    ),
];

/// The lock is written as that version writes one, so it can go on with the project.
#[test]
fn a_project_of_version_0_1_0_gets_a_package() {
    let sandbox = Sandbox::new();
    write_documented_package(&sandbox);
    let project = sandbox.0.join("old");
    let mut expected = BTreeMap::new();
    for (name, text) in OLD {
        let file = project.join(name);
        fs::create_dir_all(file.parent().unwrap()).unwrap();
        fs::write(&file, text).unwrap();
        expected.insert(PathBuf::from(name), text.as_bytes().to_vec());
    }
    run(&sandbox, &format!("add-package old --pdk {FOLDER}"), 0);
    let lock = format!("name = \"example\"\nversion = \"1.0.0\"\nsha256 = \"{}\"\n", digest(&sandbox, "old"));
    expected.insert("technology.lock".into(), lock.into_bytes());
    let found = files(&project);
    assert!(found == expected, "{:?}", found.keys());
    assert!(run(&sandbox, &format!("drc old TOP --library work --pdk {FOLDER}"), 0).contains("\nPassed the checked rules only\n"));
}
