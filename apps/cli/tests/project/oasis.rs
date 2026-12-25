//! Layouts from and to OASIS.

use siliconcraft_database::CellId;

use super::*;

/// Export the hierarchy of the project `amplifier` as `array.oas`.
fn exported(sandbox: &Sandbox) -> (Database, Vec<u8>, Value) {
    let (database, _) = project_with_exported_hierarchy(sandbox);
    let output = export(sandbox, "array.oas").arg("--json").output().unwrap();
    (database, fs::read(sandbox.0.join("array.oas")).unwrap(), summary(&output))
}

fn export(sandbox: &Sandbox, file: &str) -> Command {
    let mut command = sandbox.cli();
    command.args(["export-oasis", "amplifier", "AMP", file, "--library", "digital", "--layer-map", "11=5/0", "--layer-map", "31=6/0"]);
    command
}

const LAYERS: [&str; 4] = ["--layer-map", "91=5/0", "--layer-map", "92=6/0"];

#[test]
fn a_hierarchy_goes_through_an_oasis_file_as_through_gdsii() {
    let sandbox = Sandbox::new();
    let (source, bytes, report) = exported(&sandbox);
    let revision = source.revision().unwrap().0;
    assert_eq!(report, json!({"library": "digital", "cell": "AMP", "file": "array.oas", "revision": revision, "bytes": bytes.len()}));
    assert!(bytes.starts_with(b"%SEMI-OASIS\r\n\x01\x031.0"));

    let destination = import_destination(&sandbox);
    stdout(&sandbox.cli().args(["add-library", "received", "from gds"]).output().unwrap());
    let import = |command: &str, file: &str, library: &str| {
        summary(&sandbox.cli().args([command, "received", file, "--library", library, "--json"]).args(LAYERS).output().unwrap())
    };
    let oasis = import("import-oasis", "array.oas", "incoming");
    let gds = import("import-gds", "array.gds", "from gds");
    let (_, saved) = siliconcraft_storage::load(&destination).unwrap();
    let cells = |library: &str| {
        let library = saved.libraries().find(|found| found.name == library).unwrap().id;
        ["LEAF", "AMP"].map(|name| saved.find_cell(library, name).unwrap())
    };
    let ids = |cells: [CellId; 2]| json!([{"id": cells[0].0, "name": "LEAF"}, {"id": cells[1].0, "name": "AMP"}]);
    let keys: Vec<_> = oasis.as_object().unwrap().keys().collect();
    assert_eq!(keys, ["cells", "file", "library", "revision"]);
    assert_eq!((&oasis["library"], &oasis["file"], &oasis["cells"]), (&json!("incoming"), &json!("array.oas"), &ids(cells("incoming"))));
    assert!(oasis["revision"].as_u64().unwrap() < gds["revision"].as_u64().unwrap());
    assert_eq!(gds["cells"], ids(cells("from gds")));
    // The same boxes on the same layers.
    let flat = |library: &str| -> Vec<(LayerId, Rect)> {
        let view = saved.find_view(cells(library)[1], ViewKind::Layout).unwrap().unwrap();
        let shapes = saved.flatten(view).unwrap();
        shapes.iter().map(|placed| (placed.shape.layer, placed.shape.geometry.bounding_box().unwrap())).collect()
    };
    assert_eq!((flat("incoming"), flat("incoming").len()), (flat("from gds"), 7));
}

#[test]
fn the_text_reports_say_what_was_not_kept() {
    let sandbox = Sandbox::new();
    import_destination(&sandbox);
    // A cell with a property and a rectangle that is repeated twice.
    let records = [&[14, 1, b'A', 28, 0b0001_0100, 1, b'P', 8, 1][..], &[20, 0b0111_1111, 5, 0, 10, 20, 0, 0, 2, 0, 30]].concat();
    let start = [&b"%SEMI-OASIS\r\n\x01\x031.0\x00\xe8\x07\x00"[..], &[0; 12]].concat();
    let end = [&[2, 0xfc, 0x01][..], &[0; 253]].concat();
    fs::write(sandbox.0.join("made.oas"), [start, records, end].concat()).unwrap();
    let output = sandbox.cli().args(["import-oasis", "received", "made.oas", "--library=incoming"]).args(LAYERS).output().unwrap();
    let text = stdout(&output);
    let (_, saved) = siliconcraft_storage::load(&sandbox.0.join("received")).unwrap();
    let library = saved.libraries().next().unwrap().id;
    let (cell, revision) = (saved.find_cell(library, "A").unwrap(), saved.revision().unwrap());
    let expected = [
        format!("Imported \"A\" (ID {}) into library \"incoming\" at revision {} from made.oas", cell.0, revision.0),
        "The file has records that the design could not keep:".to_owned(),
        "  PROPERTY on CELL: 1, first at byte 37 in cell \"A\"".to_owned(),
        "Warning: records with a repetition that became copies, because the design has arrays only for evenly spaced placements: 1, \
         first at byte 43 in cell \"A\""
            .to_owned(),
    ];
    assert_eq!(text.lines().collect::<Vec<_>>(), expected);

    project_with_exported_hierarchy(&sandbox);
    let text = stdout(&export(&sandbox, "again.oas").output().unwrap()).to_owned();
    assert!(text.starts_with("Exported cell \"AMP\" from library \"digital\" at revision ") && text.ends_with(" to again.oas\n"), "{text}");
}

#[test]
fn refused_oasis_commands_change_nothing() {
    let sandbox = Sandbox::new();
    let (_, bytes, _) = exported(&sandbox);
    let destination = import_destination(&sandbox);
    let original = siliconcraft_storage::load(&destination).unwrap();
    fs::write(sandbox.0.join("cut.oas"), &bytes[..bytes.len() - 1]).unwrap();
    let imports: &[(&[&str], &str)] = &[
        (&["array.oas"], "--library is required"),
        (&["--library", "incoming"], "import-oasis takes a project folder and a file"),
        (&["array.oas", "more.oas", "--library", "incoming"], "import-oasis takes a project folder and a file"),
        (&["array.oas", "--library", "missing"], "no library named"),
        (&["missing.oas", "--library", "incoming"], "missing.oas"),
        (&["array.oas", "--library", "incoming", "--layer-map", "91=5"], "<native-id>=<layer>/<datatype>"),
        (&["array.oas", "--library", "incoming", "--layer-map", "91=5/0", "--layer-map", "92=5/0"], "OASIS pair 5/0 is mapped more than once"),
        (&["array.oas", "--library", "incoming", "--layer-map", "91=5/0", "--layer-map", "91=6/0"], "native layer 91 is mapped more than once"),
        (&["array.oas", "--library", "incoming", "--layer-map", "91=5/0"], "unmapped OASIS pair"),
        (&["array.oas", "--library", "incoming", "--gds-library", "X"], "unexpected option \"--gds-library\""),
        (&["cut.oas", "--library", "incoming", "--layer-map", "91=5/0", "--layer-map", "92=6/0"], "END: the file ends inside the record"),
        (&["array.gds", "--library", "incoming"], "does not begin with the bytes that every OASIS file begins with"),
    ];
    for (args, reason) in imports {
        let output = sandbox.cli().args(["import-oasis", "received", "--json"]).args(*args).output().unwrap();
        assert!(stderr(&output).contains(reason), "{}", stderr(&output));
        assert_eq!(siliconcraft_storage::load(&destination).unwrap(), original);
    }
    let exports: &[(&[&str], &str)] = &[
        (&["AMP", "new.oas"], "--library is required"),
        (&["AMP", "--library", "digital"], "export-oasis takes a project folder, a cell and a file"),
        (&["NONE", "new.oas", "--library", "digital"], "NONE"),
        (&["AMP", "new.oas", "--library", "digital", "--layer-map", "11=5/0"], "uses unmapped layer"),
        (&["AMP", "array.oas", "--library", "digital", "--layer-map", "11=5/0", "--layer-map", "31=6/0"], "array.oas already exists"),
        (&["AMP", "new.oas", "--library", "digital", "--gds-limits", "current"], "unexpected option \"--gds-limits\""),
    ];
    for (args, reason) in exports {
        let output = sandbox.cli().args(["export-oasis", "amplifier"]).args(*args).output().unwrap();
        assert!(stderr(&output).contains(reason), "{}", stderr(&output));
        assert!(!sandbox.0.join("new.oas").exists());
    }
    assert_eq!(fs::read(sandbox.0.join("array.oas")).unwrap(), bytes);
}

#[test]
fn a_package_maps_the_layers_of_an_oasis_file() {
    let sandbox = Sandbox::new();
    project_with_rules(&sandbox, "rules = []");
    let run = |args: &[&str]| sandbox.cli().args(args).output().unwrap();
    let read = |file: &str| fs::read(sandbox.0.join(file)).unwrap();
    // The two layers of the package have the pairs 5/0 and 6/0.
    let export = |file: &str, maps: &[&str]| run(&[&["export-oasis", "amplifier", "CROSS", file, "--library", "analog"][..], maps].concat());
    stdout(&export("pdk.oas", &PDK));
    stdout(&export("maps.oas", &["--layer-map", "11=5/0", "--layer-map", "12=6/0"]));
    assert_eq!(read("pdk.oas"), read("maps.oas"));
    stdout(&export("other.oas", &["--layer-map", "11=5/0", "--layer-map", "12=6/1"]));

    stdout(&run(&["add-library", "amplifier", "incoming"]));
    let import = |file: &str, maps: &[&str]| run(&[&["import-oasis", "amplifier", file, "--library", "incoming"][..], maps].concat());
    let design = read("amplifier/design.json");
    let both = ["--pdk", "process", "--layer-map", "11=5/0"];
    let refusals = [
        (import("other.oas", &PDK), "unmapped OASIS pair 6/1 on "),
        (import("pdk.oas", &both), "--pdk already maps the layers that its package declares"),
        (export("both.oas", &both), "--pdk already maps the layers that its package declares"),
        (import("pdk.oas", &["--pdk", "process", "--pdk", "process"]), "unexpected option \"--pdk\""),
        (import("pdk.oas", &["--pdk"]), "--pdk"),
    ];
    for (output, reason) in refusals {
        assert!(stderr(&output).contains(reason), "{}", stderr(&output));
    }
    // A project without a package cannot take the layers from one.
    stdout(&run(&["new", "unbound"]));
    stdout(&run(&["add-library", "unbound", "incoming"]));
    assert!(!stderr(&run(&["import-oasis", "unbound", "pdk.oas", "--library", "incoming", "--pdk", "process"])).is_empty());
    assert_eq!(read("amplifier/design.json"), design);
    assert!(!sandbox.0.join("both.oas").exists());

    stdout(&import("pdk.oas", &PDK));
    stdout(&run(&[&["export-oasis", "amplifier", "CROSS", "again.oas", "--library", "incoming"][..], &PDK].concat()));
    assert_eq!(read("again.oas"), read("pdk.oas"));
}
