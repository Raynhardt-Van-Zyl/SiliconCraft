#![allow(clippy::unwrap_used)]

use std::fs;
use std::path::PathBuf;
use std::process::{Command, Output, Stdio};
use std::sync::atomic::{AtomicUsize, Ordering};

use serde_json::{Value, json};
use siliconcraft_database::{ArraySpec, Database, Geometry, ViewKind};
use siliconcraft_engine::LayerId;
use siliconcraft_geometry::{Path, PathEnd, Point, Polygon, Rect, Rotation, Transform};

struct Sandbox(PathBuf);

impl Sandbox {
    fn new() -> Self {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let path = std::env::temp_dir().join(format!("siliconcraft-cli-{}-{}", std::process::id(), NEXT.fetch_add(1, Ordering::Relaxed)));
        fs::create_dir(&path).unwrap();
        Self(path)
    }

    fn cli(&self) -> Command {
        let mut command = Command::new(env!("CARGO_BIN_EXE_siliconcraft-cli"));
        command.current_dir(&self.0);
        command
    }
}

impl Drop for Sandbox {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn stdout(output: &Output) -> &str {
    assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
    assert!(output.stderr.is_empty());
    std::str::from_utf8(&output.stdout).unwrap()
}

fn stderr(output: &Output) -> &str {
    assert!(!output.status.success());
    assert!(output.stdout.is_empty());
    std::str::from_utf8(&output.stderr).unwrap()
}

fn summary(output: &Output) -> Value {
    serde_json::from_str(stdout(output)).unwrap()
}

fn project_with_flat_layouts(sandbox: &Sandbox) -> Database {
    let project = sandbox.0.join("amplifier");
    let created = sandbox.cli().args(["new", "amplifier"]).output().unwrap();
    stdout(&created);

    let mut database = Database::new().unwrap();
    let libraries = [("digital", &[31][..]), ("Analog input", &[11, 21][..]), ("--power", &[17][..])];
    for (name, layers) in libraries {
        let library = database.create_library(name).unwrap();
        let cell = database.create_cell(library, "AMP").unwrap();
        let view = database.add_view(cell, ViewKind::Layout).unwrap();
        for &layer in layers {
            let min_x = i64::from(layer) * 100;
            let rect = Rect { min: Point { x: min_x, y: 0 }, max: Point { x: min_x + 50, y: 40 } };
            database.insert_shape(view, LayerId(layer), Geometry::Rect(rect)).unwrap();
        }
    }
    siliconcraft_storage::save(&project, &database).unwrap();
    database
}

fn project_with_exported_hierarchy(sandbox: &Sandbox) -> (Database, Vec<u8>) {
    let mut database = project_with_flat_layouts(sandbox);
    let library = database.libraries().find(|library| library.name == "digital").unwrap().id;
    let top = database.find_cell(library, "AMP").unwrap();
    let top_view = database.find_view(top, ViewKind::Layout).unwrap().unwrap();
    let leaf = database.create_cell(library, "LEAF").unwrap();
    let leaf_view = database.add_view(leaf, ViewKind::Layout).unwrap();
    let shape = Geometry::Rect(Rect { min: Point { x: 0, y: 0 }, max: Point { x: 3, y: 2 } });
    database.insert_shape(leaf_view, LayerId(11), shape).unwrap();
    let transform = Transform { mirror_x: true, rotation: Rotation::R90, offset: Point { x: -7, y: 13 } };
    let array = ArraySpec { columns: 3, rows: 2, column_pitch: Point { x: 0, y: 5 }, row_pitch: Point { x: -8, y: 0 } };
    database.place_array_instance(top_view, leaf, "array", transform, array).unwrap();
    let dir = sandbox.0.join("amplifier");
    siliconcraft_storage::save(&dir, &database).unwrap();

    let exported = sandbox
        .cli()
        .args(["export-gds", "amplifier", "AMP", "array.gds", "--library", "digital", "--layer-map", "11=5/0", "--layer-map", "31=6/0"])
        .output()
        .unwrap();
    stdout(&exported);
    let bytes = fs::read(sandbox.0.join("array.gds")).unwrap();
    (database, bytes)
}

#[test]
fn exports_an_editable_hierarchy_from_the_project_folder() {
    let sandbox = Sandbox::new();
    let (database, bytes) = project_with_exported_hierarchy(&sandbox);
    let records = gds_records(&bytes);
    let names: Vec<_> = records.iter().filter(|&&(code, _)| code == 0x0606).map(|&(_, name)| name).collect();
    assert_eq!(names, [b"LEAF", b"AMP\0"]);
    assert!(records.contains(&(0x0b00, &[][..])));
    assert!(records.contains(&(0x1302, &[0, 3, 0, 2][..])));
    assert_eq!(siliconcraft_storage::load(&sandbox.0.join("amplifier")).unwrap().1, database);
}

fn import_destination(sandbox: &Sandbox) -> PathBuf {
    stdout(&sandbox.cli().args(["new", "received"]).output().unwrap());
    stdout(&sandbox.cli().args(["add-library", "received", "incoming"]).output().unwrap());
    sandbox.0.join("received")
}

#[test]
fn imports_hierarchy_into_a_named_library_and_reports_saved_ids_and_names() {
    let sandbox = Sandbox::new();
    let (source, bytes) = project_with_exported_hierarchy(&sandbox);
    let destination = import_destination(&sandbox);
    stdout(&sandbox.cli().args(["add-library", "received", "--", "--text"]).output().unwrap());
    let layers = ["--layer-map", "91=5/0", "--layer-map", "92=6/0"];
    let imported = sandbox.cli().args(["import-gds", "received", "array.gds", "--library", "incoming", "--json"]).args(layers).output().unwrap();
    let (_, reopened) = siliconcraft_storage::load(&destination).unwrap();
    let incoming = reopened.libraries().find(|library| library.name == "incoming").unwrap().id;
    let leaf = reopened.find_cell(incoming, "LEAF").unwrap();
    let top = reopened.find_cell(incoming, "AMP").unwrap();
    assert_eq!(
        summary(&imported),
        json!({
            "library": "incoming",
            "cells": [{"id": leaf.0, "name": "LEAF"}, {"id": top.0, "name": "AMP"}],
            "file": "array.gds",
            "revision": reopened.revision().unwrap().0,
        })
    );
    let view = reopened.find_view(top, ViewKind::Layout).unwrap().unwrap();
    let placement = reopened.view(view).unwrap().instances.values().next().unwrap();
    assert_eq!(placement.master, leaf);
    assert_eq!(placement.array.unwrap().row_pitch, Point { x: -8, y: 0 });
    assert_eq!(placement.transform.rotation, Rotation::R90);
    assert!(placement.transform.mirror_x);
    let flat = reopened.flatten(view).unwrap();
    assert_eq!(flat.len(), 7);
    assert_eq!(flat.iter().filter(|placed| placed.shape.layer == LayerId(91)).count(), 6);
    assert_eq!(flat.iter().filter(|placed| placed.shape.layer == LayerId(92)).count(), 1);

    let imported = sandbox.cli().args(["import-gds", "received", "array.gds", "--library=--text"]).args(layers).output().unwrap();
    let (_, reopened) = siliconcraft_storage::load(&destination).unwrap();
    let text = reopened.libraries().find(|library| library.name == "--text").unwrap().id;
    let text_leaf = reopened.find_cell(text, "LEAF").unwrap();
    let text_top = reopened.find_cell(text, "AMP").unwrap();
    assert_eq!(
        stdout(&imported),
        format!(
            "Imported \"LEAF\" (ID {}), \"AMP\" (ID {}) into library \"--text\" at revision {} from array.gds\n",
            text_leaf.0,
            text_top.0,
            reopened.revision().unwrap().0
        )
    );
    assert_eq!(reopened.find_cell(incoming, "AMP").unwrap(), top);
    let duplicate = sandbox.cli().args(["import-gds", "received", "array.gds", "--library", "incoming"]).args(layers).output().unwrap();
    assert!(stderr(&duplicate).contains("already exists"));
    assert_eq!(siliconcraft_storage::load(&destination).unwrap().1, reopened);
    assert_eq!(siliconcraft_storage::load(&sandbox.0.join("amplifier")).unwrap().1, source);
    assert_eq!(fs::read(sandbox.0.join("array.gds")).unwrap(), bytes);
}

#[test]
fn failed_imports_leave_the_project_folder_intact() {
    let sandbox = Sandbox::new();
    let (_, mut stream) = project_with_exported_hierarchy(&sandbox);
    let destination = import_destination(&sandbox);
    let original = siliconcraft_storage::load(&destination).unwrap();
    let design_json = destination.join("design.json");
    let contents = fs::read(&design_json).unwrap();
    stream.push(0);
    fs::write(sandbox.0.join("malformed.gds"), stream).unwrap();

    let examples: &[(&[&str], &str)] = &[
        (&["array.gds"], "--library is required"),
        (&["array.gds", "--library", "missing"], "no library named"),
        (&["missing.gds", "--library", "incoming"], "missing.gds"),
        (&["array.gds", "--library", "incoming", "--layer-map", "91=5"], "<native-id>=<layer>/<datatype>"),
        (&["array.gds", "--library", "incoming", "--layer-map", "91=5/0", "--layer-map", "92=5/0"], "GDSII pair 5/0 is mapped more than once"),
        (&["array.gds", "--library", "incoming", "--layer-map", "91=5/0", "--layer-map", "91=6/0"], "native layer 91 is mapped more than once"),
        (&["array.gds", "--library", "incoming", "--layer-map", "91=5/0"], "unmapped GDSII pair"),
        (&["malformed.gds", "--library", "incoming", "--layer-map", "91=5/0", "--layer-map", "92=6/0"], "trailing data after ENDLIB"),
    ];
    for (args, reason) in examples {
        let output = sandbox.cli().args(["import-gds", "received", "--json"]).args(*args).output().unwrap();
        assert!(stderr(&output).contains(reason), "{}", stderr(&output));
        assert_eq!(siliconcraft_storage::load(&destination).unwrap(), original);
        assert_eq!(fs::read(&design_json).unwrap(), contents);
        assert!(!destination.join("layouts").exists());
    }
}

#[test]
fn imports_wires_labels_and_slopes_and_lists_what_was_not_kept() {
    let sandbox = Sandbox::new();
    let destination = import_destination(&sandbox);
    let mut stream = Vec::new();
    let mut record = |code: u16, payload: &[u8]| {
        stream.extend_from_slice(&(payload.len() as u16 + 4).to_be_bytes());
        stream.extend_from_slice(&code.to_be_bytes());
        stream.extend_from_slice(payload);
    };
    let xy = |points: &[(i32, i32)]| points.iter().flat_map(|&(x, y)| [x.to_be_bytes(), y.to_be_bytes()].concat()).collect::<Vec<_>>();
    let dates = [0; 24];
    record(0x0002, &[2, 88]);
    record(0x0102, &dates);
    record(0x0206, b"LIB\0");
    // A database unit of 5 nm: 0.005 user units and 5e-9 metres.
    record(0x0305, &[0x3f, 0x14, 0x7a, 0xe1, 0x47, 0xae, 0x14, 0x7b, 0x3a, 0x15, 0x79, 0x8e, 0xe2, 0x30, 0x8c, 0x3a]);
    record(0x0502, &dates);
    record(0x0606, b"pad_cell_with_a_name_that_exceeds_32_chars");
    let element = |record: &mut dyn FnMut(u16, &[u8]), begin: u16, kind: u16, body: &[(u16, &[u8])]| {
        record(begin, &[]);
        record(0x0d02, &[0, 235]);
        record(kind, &[0, 4]);
        for (code, payload) in body {
            record(*code, payload);
        }
        record(0x1100, &[]);
    };
    element(&mut record, 0x0800, 0x0e02, &[(0x1003, &xy(&[(0, 0), (20, 0), (10, 30), (0, 0)]))]);
    element(&mut record, 0x0900, 0x0e02, &[(0x2102, &[0, 1]), (0x0f03, &[0, 0, 0, 6]), (0x1003, &xy(&[(0, 0), (9, 9)]))]);
    for name in [b"in", b"on"] {
        element(&mut record, 0x0c00, 0x1602, &[(0x1701, &[0, 5]), (0x1003, &xy(&[(1, 2)])), (0x1906, name)]);
    }
    record(0x0700, &[]);
    record(0x0400, &[]);
    fs::write(sandbox.0.join("pad.gds"), &stream).unwrap();

    let import = |library: &str, extra: &[&str]| {
        let mut command = sandbox.cli();
        command.args(["import-gds", "received", "pad.gds", "--library", library, "--layer-map", "7=235/4"]).args(extra);
        command.output().unwrap()
    };
    let result = summary(&import("incoming", &["--json"]));
    let (_, saved) = siliconcraft_storage::load(&destination).unwrap();
    let library = saved.libraries().find(|library| library.name == "incoming").unwrap().id;
    let cell = saved.find_cell(library, "pad_cell_with_a_name_that_exceeds_32_chars").unwrap();
    let view = saved.find_view(cell, ViewKind::Layout).unwrap().unwrap();
    // The library and structure headers take 136 bytes, the triangle 56, the wire 54, and TEXT, LAYER and TEXTTYPE 16.
    let first = "at byte 262 in structure \"pad_cell_with_a_name_that_exceeds_32_chars\"";
    assert_eq!(result["not_kept"], json!([{"record": "PRESENTATION on TEXT", "count": 2, "first": first}]));
    assert_eq!(result["warnings"], json!(["coordinates were converted exactly from a database unit of 5 nm"]));
    let shapes: Vec<_> = saved.view(view).unwrap().shapes.values().map(|shape| shape.geometry.clone()).collect();
    let point = |x, y| Point { x, y };
    let expected = [
        Geometry::Polygon(Polygon { points: vec![point(0, 0), point(100, 0), point(50, 150)] }),
        Geometry::Path(Path { points: vec![point(0, 0), point(45, 45)], width: 30, end: PathEnd::Round }),
        Geometry::Label { at: point(5, 10), text: "in".into() },
        Geometry::Label { at: point(5, 10), text: "on".into() },
    ];
    assert_eq!(shapes, expected);

    stdout(&sandbox.cli().args(["add-library", "received", "again"]).output().unwrap());
    let text = import("again", &[]);
    let lines: Vec<_> = stdout(&text).lines().collect();
    assert!(lines[0].starts_with("Imported \"pad_cell_with_a_name_that_exceeds_32_chars\""));
    let rest = [
        "The file has records that the design could not keep:".to_owned(),
        format!("  PRESENTATION on TEXT: 2, first {first}"),
        "Warning: coordinates were converted exactly from a database unit of 5 nm".to_owned(),
    ];
    assert_eq!(lines[1..], rest);

    let export = |file: &str, limits: &[&str]| {
        let mut command = sandbox.cli();
        command.args(["export-gds", "received", "pad_cell_with_a_name_that_exceeds_32_chars", file, "--library", "incoming"]);
        command.args(["--layer-map", "7=235/4"]).args(limits).output().unwrap()
    };
    stdout(&export("copy.gds", &[]));
    stdout(&export("long.gds", &["--gds-limits", "long-records"]));
    assert_eq!(fs::read(sandbox.0.join("copy.gds")).unwrap(), fs::read(sandbox.0.join("long.gds")).unwrap());
    assert!(stderr(&export("strict.gds", &["--gds-limits", "release-6"])).contains("1 to 32 ASCII letters"));
    assert!(stderr(&export("strict.gds", &["--gds-limits", "7"])).contains("must be release-6, current or long-records"));
    assert!(!sandbox.0.join("strict.gds").exists());
}

#[test]
fn exports_a_shape_of_more_than_200_points_only_on_request() {
    let sandbox = Sandbox::new();
    let mut database = project_with_flat_layouts(&sandbox);
    let library = database.libraries().find(|library| library.name == "digital").unwrap().id;
    let cell = database.create_cell(library, "COIL").unwrap();
    let view = database.add_view(cell, ViewKind::Layout).unwrap();
    let points: Vec<_> = (0..201).map(|x| Point { x, y: x % 2 }).collect();
    database.insert_shape(view, LayerId(31), Geometry::Path(Path { points, width: 2, end: PathEnd::Flush })).unwrap();
    siliconcraft_storage::save(&sandbox.0.join("amplifier"), &database).unwrap();

    let export = |limits: &[&str]| {
        let mut command = sandbox.cli();
        command.args(["export-gds", "amplifier", "COIL", "coil.gds", "--library", "digital", "--layer-map", "31=5/0"]);
        command.args(limits).output().unwrap()
    };
    for limits in [&[][..], &["--gds-limits", "current"], &["--gds-limits", "release-6"]] {
        let refused = export(limits);
        assert!(stderr(&refused).contains("has 201 points; its GDSII element supports at most 200. The long-records limits"), "{}", stderr(&refused));
        assert!(!sandbox.0.join("coil.gds").exists());
    }
    stdout(&export(&["--gds-limits", "long-records"]));
    let bytes = fs::read(sandbox.0.join("coil.gds")).unwrap();
    assert!(gds_records(&bytes).iter().any(|&(code, payload)| code == 0x1003 && payload.len() == 201 * 8));
}

// These fixture names contain bytes that APFS does not accept.
#[cfg(target_os = "linux")]
#[test]
fn imports_gds_using_native_project_and_input_paths() {
    use std::ffi::OsStr;
    use std::os::unix::ffi::OsStrExt;

    let sandbox = Sandbox::new();
    project_with_exported_hierarchy(&sandbox);
    let project = import_destination(&sandbox);
    let native_project = OsStr::from_bytes(b"native-\xff");
    let native_file = OsStr::from_bytes(b"-array-\xff.gds");
    fs::rename(project, sandbox.0.join(native_project)).unwrap();
    fs::rename(sandbox.0.join("array.gds"), sandbox.0.join(native_file)).unwrap();

    let imported = sandbox
        .cli()
        .arg("import-gds")
        .arg(native_project)
        .args(["--library", "incoming", "--layer-map", "91=5/0", "--layer-map", "92=6/0", "--json", "--"])
        .arg(native_file)
        .output()
        .unwrap();
    assert_eq!(summary(&imported)["file"], Value::Null);
    assert_eq!(summary(&imported)["cells"].as_array().unwrap().len(), 2);
}

fn gds_records(mut bytes: &[u8]) -> Vec<(u16, &[u8])> {
    let mut records = Vec::new();
    while !bytes.is_empty() {
        assert!(bytes.len() >= 4);
        let length = usize::from(u16::from_be_bytes([bytes[0], bytes[1]]));
        assert!((4..=bytes.len()).contains(&length) && length.is_multiple_of(2));
        records.push((u16::from_be_bytes([bytes[2], bytes[3]]), &bytes[4..length]));
        bytes = &bytes[length..];
    }
    records
}

#[test]
fn creates_and_reopens_a_project_with_json() {
    let sandbox = Sandbox::new();
    let created = sandbox.cli().args(["new", "amplifier", "--json"]).output().unwrap();
    assert!(sandbox.0.join("amplifier/project.toml").is_file());
    assert!(sandbox.0.join("amplifier/design.json").is_file());
    assert_eq!(summary(&created), json!({"name": "amplifier", "revision": 0, "technology": null, "libraries": []}));

    let reopened = sandbox.cli().args(["info", "amplifier", "--json"]).output().unwrap();
    assert_eq!(summary(&reopened), summary(&created));
}

#[test]
fn adds_a_library_and_reports_the_saved_project_as_json() {
    let sandbox = Sandbox::new();
    let created = sandbox.cli().args(["new", "amplifier"]).output().unwrap();
    stdout(&created);

    let added = sandbox.cli().args(["add-library", "amplifier", "Analog input", "--json"]).output().unwrap();
    assert_eq!(summary(&added), json!({"name": "amplifier", "revision": 1, "technology": null, "libraries": ["Analog input"]}));

    let reopened = sandbox.cli().args(["info", "amplifier", "--json"]).output().unwrap();
    assert_eq!(summary(&reopened), summary(&added));
}

#[test]
fn refuses_duplicate_and_invalid_library_names_without_saving() {
    let sandbox = Sandbox::new();
    let created = sandbox.cli().args(["new", "amplifier"]).output().unwrap();
    stdout(&created);
    let added = sandbox.cli().args(["add-library", "amplifier", "analog"]).output().unwrap();
    assert_eq!(stdout(&added), "Added library \"analog\" at revision 1\n");
    let design = sandbox.0.join("amplifier/design.json");
    let before = fs::read(&design).unwrap();

    let duplicate = sandbox.cli().args(["add-library", "amplifier", "analog", "--json"]).output().unwrap();
    assert!(stderr(&duplicate).contains("already exists"));
    let invalid = sandbox.cli().args(["add-library", "amplifier", " analog "]).output().unwrap();
    assert!(stderr(&invalid).contains("not a valid name"));
    assert_eq!(fs::read(design).unwrap(), before);

    let reopened = sandbox.cli().args(["info", "amplifier", "--json"]).output().unwrap();
    assert_eq!(summary(&reopened), json!({"name": "amplifier", "revision": 1, "technology": null, "libraries": ["analog"]}));
}

#[test]
fn exports_the_selected_flat_cell_and_preserves_the_project() {
    let sandbox = Sandbox::new();
    let design = project_with_flat_layouts(&sandbox);
    let revision = design.revision().unwrap().0;
    let options = ["--library", "Analog input", "--gds-library", "SIGNAL", "--layer-map", "11=5/0", "--layer-map", "21=5/7"];
    let export = sandbox.cli().args(["export-gds", "amplifier", "AMP", "amp.gds", "--json"]).args(options).output().unwrap();
    let bytes = fs::read(sandbox.0.join("amp.gds")).unwrap();
    assert_eq!(
        summary(&export),
        json!({"library": "Analog input", "gds_library": "SIGNAL", "cell": "AMP", "file": "amp.gds", "revision": revision, "bytes": bytes.len()})
    );

    let records = gds_records(&bytes);
    let selected: Vec<_> = records.into_iter().filter(|(code, _)| matches!(code, 0x0002 | 0x0206 | 0x0606 | 0x0d02 | 0x0e02 | 0x0400)).collect();
    let expected: &[(u16, &[u8])] = &[
        (0x0002, &[2, 88]),
        (0x0206, b"SIGNAL"),
        (0x0606, b"AMP\0"),
        (0x0d02, &[0, 5]),
        (0x0e02, &[0, 0]),
        (0x0d02, &[0, 5]),
        (0x0e02, &[0, 7]),
        (0x0400, &[]),
    ];
    assert_eq!(selected, expected);

    let again = sandbox.cli().args(["export-gds", "amplifier", "AMP", "again.gds"]).args(options).output().unwrap();
    assert!(stdout(&again).contains("Exported cell \"AMP\" from library \"Analog input\""));
    assert_eq!(fs::read(sandbox.0.join("again.gds")).unwrap(), bytes);
    let (_, reopened) = siliconcraft_storage::load(&sandbox.0.join("amplifier")).unwrap();
    assert_eq!(reopened, design);
}

#[test]
fn refuses_invalid_export_options_before_creating_a_file() {
    let sandbox = Sandbox::new();
    project_with_flat_layouts(&sandbox);
    let examples: &[(&[&str], &str)] = &[
        (&[], "--library is required"),
        (&["--library", "unknown"], "no library named"),
        (&["--library", "digital", "--layer-map", "31=5"], "<native-id>=<layer>/<datatype>"),
        (&["--library", "digital", "--layer-map", "31=5/0", "--layer-map", "31=5/7"], "native layer 31 is mapped more than once"),
        (&["--library", "digital", "--layer-map", "31=64/0", "--gds-limits", "release-6"], "in 0..=63"),
        (&["--library", "digital", "--layer-map", "31=65536/0"], "<native-id>=<layer>/<datatype>"),
        (&["--library", "digital", "--layer-map", "11=5/0"], "uses unmapped layer LayerId(31)"),
    ];
    for (options, reason) in examples {
        let output = sandbox.cli().args(["export-gds", "amplifier", "AMP", "amp.gds", "--json"]).args(*options).output().unwrap();
        assert!(stderr(&output).contains(reason), "{}", stderr(&output));
        assert!(!sandbox.0.join("amp.gds").exists());
    }
}

#[test]
fn refuses_to_replace_an_existing_export_destination() {
    let sandbox = Sandbox::new();
    project_with_flat_layouts(&sandbox);
    let file = sandbox.0.join("amp.gds");
    fs::write(&file, b"existing output").unwrap();

    let output = sandbox.cli().args(["export-gds", "amplifier", "AMP", "amp.gds", "--library", "digital", "--layer-map", "31=5/0"]).output().unwrap();
    assert!(stderr(&output).contains("amp.gds already exists"));
    assert_eq!(fs::read(file).unwrap(), b"existing output");
    assert_eq!(fs::read_dir(&sandbox.0).unwrap().count(), 2, "no staging files remain");
}

#[test]
fn refuses_managed_project_paths_and_accepts_an_ordinary_export() {
    let sandbox = Sandbox::new();
    let design = project_with_flat_layouts(&sandbox);
    let options = ["--library", "digital", "--layer-map", "31=5/0"];
    for relative in [
        "project.toml",
        "technology.lock",
        "TeChNoLoGy.LoCk",
        "technology.locK",
        "design.json",
        ".siliconcraft-save",
        ".siliconcraft-create",
        ".SiliconCraft-Stage-1",
        ".siliconcraft-save-retired-1",
        "design.json.siliconcraft-tmp",
        "layouts",
        "views",
        "verification",
        "libraries/L999.json",
        "layouts/v999.JSON",
    ] {
        let destination = format!("amplifier/{relative}");
        let output = sandbox.cli().args(["export-gds", "amplifier", "AMP", &destination]).args(options).output().unwrap();
        assert!(stderr(&output).contains("managed project path"), "{}", stderr(&output));
    }
    assert!(!sandbox.0.join("amplifier/technology.lock").exists());
    assert!(!sandbox.0.join("amplifier/views").exists());

    let exported = sandbox.cli().args(["export-gds", "amplifier", "AMP", "amplifier/amp.gds"]).args(options).output().unwrap();
    stdout(&exported);
    assert!(sandbox.0.join("amplifier/amp.gds").is_file());
    let (_, reopened) = siliconcraft_storage::load(&sandbox.0.join("amplifier")).unwrap();
    assert_eq!(reopened, design);
}

#[test]
fn protects_managed_paths_in_another_project() {
    let sandbox = Sandbox::new();
    project_with_flat_layouts(&sandbox);
    let created = sandbox.cli().args(["new", "receiver"]).output().unwrap();
    stdout(&created);
    let receiver = sandbox.0.join("receiver");
    fs::create_dir(receiver.join("layouts")).unwrap();
    let native = siliconcraft_storage::load(&receiver).unwrap();
    let options = ["--library", "digital", "--layer-map", "31=5/0"];

    for relative in ["technology.lock", "technology.locK", "layouts/V999.json"] {
        let destination = format!("receiver/{relative}");
        let output = sandbox.cli().args(["export-gds", "amplifier", "AMP", &destination]).args(options).output().unwrap();
        assert!(stderr(&output).contains("managed project path"), "{}", stderr(&output));
        assert!(!receiver.join(relative).exists());
    }
    assert!(siliconcraft_storage::read_optional_lock(&receiver).unwrap().is_none());

    let export = sandbox.cli().args(["export-gds", "amplifier", "AMP", "receiver/layout-copy"]).args(options).output().unwrap();
    stdout(&export);
    let bytes = fs::read(receiver.join("layout-copy")).unwrap();
    assert_eq!(gds_records(&bytes).last(), Some(&(0x0400, &[][..])));
    assert_eq!(siliconcraft_storage::load(&receiver).unwrap(), native);
}

#[test]
fn leaves_unrelated_project_manifests_out_of_destination_checks() {
    let sandbox = Sandbox::new();
    project_with_flat_layouts(&sandbox);
    fs::write(sandbox.0.join("project.toml"), "[workspace]\n").unwrap();

    let output =
        sandbox.cli().args(["export-gds", "amplifier", "AMP", "technology.lock", "--library", "digital", "--layer-map", "31=5/0"]).output().unwrap();
    stdout(&output);
    assert!(sandbox.0.join("technology.lock").is_file());
}

#[cfg(unix)]
#[test]
fn refuses_managed_paths_through_directory_aliases() {
    use std::os::unix::fs::symlink;

    let sandbox = Sandbox::new();
    project_with_flat_layouts(&sandbox);
    let project = sandbox.0.join("amplifier");
    symlink("amplifier", sandbox.0.join("project-alias")).unwrap();
    fs::rename(project.join("layouts"), sandbox.0.join("external-layouts")).unwrap();
    symlink("../external-layouts", project.join("layouts")).unwrap();

    for path in ["amplifier/../project-alias/technology.lock", "external-layouts/V999.json"] {
        let output =
            sandbox.cli().args(["export-gds", "project-alias", "AMP", path, "--library", "digital", "--layer-map", "31=5/0"]).output().unwrap();
        assert!(stderr(&output).contains("managed project path"), "{}", stderr(&output));
        assert!(!sandbox.0.join(path).exists());
    }
}

#[cfg(unix)]
#[test]
fn protects_an_addressed_project_with_a_symlinked_document_directory() {
    use std::os::unix::fs::symlink;

    let sandbox = Sandbox::new();
    project_with_flat_layouts(&sandbox);
    let created = sandbox.cli().args(["new", "receiver"]).output().unwrap();
    stdout(&created);
    let receiver = sandbox.0.join("receiver");
    fs::create_dir_all(sandbox.0.join("external-layouts/sub")).unwrap();
    symlink("../external-layouts", receiver.join("layouts")).unwrap();
    let native = siliconcraft_storage::load(&receiver).unwrap();
    let options = ["--library", "digital", "--layer-map", "31=5/0"];

    for destination in ["receiver/layouts/V999.json", "receiver/layouts/sub/../V999.json"] {
        let output = sandbox.cli().args(["export-gds", "amplifier", "AMP", destination]).args(options).output().unwrap();
        assert!(stderr(&output).contains("managed project path"), "{}", stderr(&output));
        assert!(!sandbox.0.join("external-layouts/V999.json").exists());
    }

    for (destination, effective) in [("receiver/layouts/layout-copy", "external-layouts/layout-copy"), ("receiver/layouts/../V999.json", "V999.json")]
    {
        let output = sandbox.cli().args(["export-gds", "amplifier", "AMP", destination]).args(options).output().unwrap();
        stdout(&output);
        let bytes = fs::read(sandbox.0.join(effective)).unwrap();
        assert_eq!(gds_records(&bytes).last(), Some(&(0x0400, &[][..])));
    }
    assert_eq!(siliconcraft_storage::load(&receiver).unwrap(), native);
}

#[cfg(unix)]
#[test]
fn protects_document_aliases_in_the_resolved_destination_project() {
    use std::os::unix::fs::symlink;

    let sandbox = Sandbox::new();
    project_with_flat_layouts(&sandbox);
    stdout(&sandbox.cli().args(["new", "receiver"]).output().unwrap());
    let receiver = sandbox.0.join("receiver");
    let effective = receiver.join("effective");
    fs::create_dir(&effective).unwrap();
    symlink("effective", receiver.join("layouts")).unwrap();
    symlink(&effective, sandbox.0.join("shortcut")).unwrap();
    let native = siliconcraft_storage::load(&receiver).unwrap();

    for destination in [effective.canonicalize().unwrap().join("V999.json"), sandbox.0.join("shortcut/V999.json")] {
        let output = sandbox
            .cli()
            .args(["export-gds", "amplifier", "AMP"])
            .arg(destination)
            .args(["--library", "digital", "--layer-map", "31=5/0"])
            .output()
            .unwrap();
        assert!(stderr(&output).contains("managed project path"), "{}", stderr(&output));
    }
    assert!(!effective.join("V999.json").exists());
    assert_eq!(siliconcraft_storage::load(&receiver).unwrap(), native);
}

#[test]
fn exports_a_library_name_starting_with_hyphens() {
    let sandbox = Sandbox::new();
    project_with_flat_layouts(&sandbox);
    let output = sandbox
        .cli()
        .args(["export-gds", "amplifier", "AMP", "power.gds", "--library=--power", "--gds-library", "POWER", "--layer-map", "17=5/0", "--json"])
        .output()
        .unwrap();
    let result = summary(&output);
    assert_eq!(result["library"], "--power");
    assert_eq!(result["gds_library"], "POWER");
    let bytes = fs::read(sandbox.0.join("power.gds")).unwrap();
    assert!(gds_records(&bytes).contains(&(0x0206, b"POWER\0")));
}

#[test]
fn concurrent_exports_publish_only_one_complete_file() {
    let sandbox = Sandbox::new();
    project_with_flat_layouts(&sandbox);
    let spawn = |name| {
        sandbox
            .cli()
            .args(["export-gds", "amplifier", "AMP", "amp.gds", "--library", "digital", "--gds-library", name, "--layer-map", "31=5/0", "--json"])
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap()
    };
    let first = spawn("FIRST");
    let second = spawn("SECOND");
    let first = first.wait_with_output().unwrap();
    let second = second.wait_with_output().unwrap();
    assert_ne!(first.status.success(), second.status.success());
    let (winner, loser) = if first.status.success() { (&first, &second) } else { (&second, &first) };
    assert!(stderr(loser).contains("amp.gds already exists"));
    let bytes = fs::read(sandbox.0.join("amp.gds")).unwrap();
    let winner = summary(winner);
    assert_eq!(winner["bytes"], bytes.len());
    let records = gds_records(&bytes);
    let (_, library) = records.iter().find(|(code, _)| *code == 0x0206).unwrap();
    assert_eq!(library.strip_suffix(b"\0").unwrap_or(library), winner["gds_library"].as_str().unwrap().as_bytes());
    assert_eq!(records.last(), Some(&(0x0400, &[][..])));
    assert_eq!(fs::read_dir(&sandbox.0).unwrap().count(), 2, "no staging files remain");
}

#[test]
fn shows_the_explicit_name_and_technology_lock() {
    let sandbox = Sandbox::new();
    let created = sandbox.cli().args(["new", ".", "--name", "Analog input"]).output().unwrap();
    assert!(stdout(&created).contains("Analog input"));

    let lock = json!({
        "name": "test-process",
        "version": "1.0",
        "sha256": "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef",
    });
    let lock_path = sandbox.0.join("technology.lock");
    fs::write(&lock_path, format!("name = {}\nversion = {}\nsha256 = {}\n", lock["name"], lock["version"], lock["sha256"])).unwrap();

    let display = sandbox.cli().args(["info", "."]).output().unwrap();
    assert!(stdout(&display).contains("Technology test-process 1.0"));
    let json = sandbox.cli().args(["info", ".", "--json"]).output().unwrap();
    assert_eq!(summary(&json), json!({"name": "Analog input", "revision": 0, "technology": lock, "libraries": []}));
}

#[test]
fn refuses_to_overwrite_a_project_or_create_one_with_an_unavailable_pdk() {
    let sandbox = Sandbox::new();
    let created = sandbox.cli().args(["new", "existing"]).output().unwrap();
    stdout(&created);
    let manifest = sandbox.0.join("existing/project.toml");
    let before = fs::read(&manifest).unwrap();

    let duplicate = sandbox.cli().args(["new", "existing", "--name", "Different"]).output().unwrap();
    assert!(stderr(&duplicate).contains("not empty"));
    assert_eq!(fs::read(manifest).unwrap(), before);

    let unavailable = sandbox.cli().args(["new", "other", "--pdk", "process"]).output().unwrap();
    assert!(stderr(&unavailable).contains("process"));
    assert!(!sandbox.0.join("other").exists());
}

#[test]
fn binds_and_verifies_an_installed_package_from_the_cli() {
    let sandbox = Sandbox::new();
    let package = sandbox.0.join("example-process");
    fs::create_dir(&package).unwrap();
    fs::write(package.join("pdk.toml"), "schema = 1\nname = 'example'\nversion = '1.0'\nprocess = 'Test process'\ngrid_nm = 5\n").unwrap();
    fs::write(
        package.join("layers.toml"),
        "[[layers]]\nid = 11\nname = 'metal1'\ngds_layer = 5\ngds_datatype = 0\npurpose = 'drawing'\nconducting = true\n",
    )
    .unwrap();
    let input = package.join("models.spice");
    fs::write(&input, "synthetic test model\n").unwrap();

    let created = sandbox.cli().args(["new", "bound", "--pdk", "example-process", "--json"]).output().unwrap();
    let opened = summary(&created);
    assert_eq!(opened["technology"]["name"], "example");
    assert_eq!(opened["technology"]["version"], "1.0");
    assert_eq!(opened["technology"]["sha256"].as_str().unwrap().len(), 64);
    let verified = sandbox.cli().args(["info", "bound", "--pdk", "example-process", "--json"]).output().unwrap();
    assert_eq!(summary(&verified), opened);
    let lock = sandbox.0.join("bound/technology.lock");
    let locked_bytes = fs::read(&lock).unwrap();

    fs::write(input, "modified test model\n").unwrap();
    let mismatch = sandbox.cli().args(["info", "bound", "--pdk", "example-process"]).output().unwrap();
    assert!(stderr(&mismatch).contains("expected locked PDK example/1.0"));
    assert_eq!(fs::read(lock).unwrap(), locked_bytes);
    let info = sandbox.cli().args(["info", "bound", "--json"]).output().unwrap();
    assert_eq!(summary(&info), opened);
}

/// A project bound to a package with the given rules. `AMP` places two 50 nm by 40 nm `LEAF`
/// squares on layer 11, and `SLANTED` holds a diagonal polygon on the same layer.
fn project_with_rules(sandbox: &Sandbox, rules: &str) {
    let package = sandbox.0.join("process");
    fs::create_dir(&package).unwrap();
    let metadata = "schema = 1\nname = 'example'\nversion = '1.0'\nprocess = 'Test process'\ngrid_nm = 5\nrules_file = 'rules.toml'\n";
    fs::write(package.join("pdk.toml"), metadata).unwrap();
    let layers = "[[layers]]\nid = 11\nname = 'metal1'\ngds_layer = 5\ngds_datatype = 0\npurpose = 'drawing'\nconducting = true\n";
    fs::write(package.join("layers.toml"), layers).unwrap();
    fs::write(package.join("rules.toml"), rules).unwrap();
    stdout(&sandbox.cli().args(["new", "amplifier", "--pdk", "process"]).output().unwrap());

    let mut database = Database::new().unwrap();
    let library = database.create_library("analog").unwrap();
    let mut layout = |name: &str| {
        let cell = database.create_cell(library, name).unwrap();
        (cell, database.add_view(cell, ViewKind::Layout).unwrap())
    };
    let ((leaf, leaf_view), (_, top_view), (_, slanted_view)) = (layout("LEAF"), layout("AMP"), layout("SLANTED"));
    let square = Rect { min: Point { x: 0, y: 0 }, max: Point { x: 50, y: 40 } };
    database.insert_shape(leaf_view, LayerId(11), Geometry::Rect(square)).unwrap();
    let array = ArraySpec { columns: 2, rows: 1, column_pitch: Point { x: 100, y: 0 }, row_pitch: Point { x: 0, y: 0 } };
    database.place_array_instance(top_view, leaf, "pair", Transform::default(), array).unwrap();
    let diagonal = Polygon { points: vec![Point { x: 0, y: 0 }, Point { x: 90, y: 0 }, Point { x: 90, y: 90 }] };
    database.insert_shape(slanted_view, LayerId(11), Geometry::Polygon(diagonal)).unwrap();
    siliconcraft_storage::save(&sandbox.0.join("amplifier"), &database).unwrap();
}

fn drc(sandbox: &Sandbox, cell: &str, extra: &[&str]) -> Output {
    sandbox.cli().args(["drc", "amplifier", cell, "--library", "analog", "--pdk", "process"]).args(extra).output().unwrap()
}

fn area_rules(area: u32) -> String {
    let width = "[[rules]]\nid = 'M1.width'\nkind = 'min_width'\nlayer = 11\nwidth_nm = 30\n";
    format!("{width}[[rules]]\nid = 'M1.area'\nkind = 'min_area'\nlayer = 11\narea_nm2 = {area}\n")
}

#[test]
fn drc_reports_each_violation_with_markers_coverage_and_provenance() {
    let sandbox = Sandbox::new();
    project_with_rules(&sandbox, &area_rules(2001));
    let before = siliconcraft_storage::load(&sandbox.0.join("amplifier")).unwrap().1;
    let output = drc(&sandbox, "AMP", &["--json"]);
    assert_eq!(output.status.code(), Some(2));
    assert!(output.stderr.is_empty());
    let report: Value = serde_json::from_slice(&output.stdout).unwrap();
    let info = summary(&sandbox.cli().args(["info", "amplifier", "--json"]).output().unwrap());
    let violation = |x: i64| {
        json!({
            "rule": "M1.area",
            "message": "area 2000 nm^2 is below the minimum 2001 nm^2",
            "markers_nm": [[[x, 0], [x + 50, 0], [x + 50, 40], [x, 40]]],
        })
    };
    assert_eq!(
        report,
        json!({
            "library": "analog",
            "cell": "AMP",
            "status": "failed",
            "checked_rules": ["M1.area"],
            "unsupported_rules": ["M1.width"],
            "violations": [violation(0), violation(100)],
            "revision": info["revision"],
            "technology": info["technology"],
            "tool": {"name": "SiliconCraft native DRC", "version": env!("CARGO_PKG_VERSION")},
        })
    );

    let text = drc(&sandbox, "AMP", &[]);
    assert_eq!(text.status.code(), Some(2));
    let text = String::from_utf8(text.stdout).unwrap();
    for expected in ["Failed: 2 violation(s)", "Unsupported rules M1.width", "marker (100, 0) (150, 0) (150, 40) (100, 40) nm"] {
        assert!(text.contains(expected), "{text}");
    }
    assert_eq!(siliconcraft_storage::load(&sandbox.0.join("amplifier")).unwrap().1, before);
}

#[test]
fn drc_passes_only_the_rules_it_checked() {
    let sandbox = Sandbox::new();
    project_with_rules(&sandbox, &area_rules(2000));
    let text = drc(&sandbox, "AMP", &[]);
    let text = stdout(&text);
    assert!(text.contains("Passed the checked rules only") && text.contains("Unsupported rules M1.width"), "{text}");
    assert_eq!(summary(&drc(&sandbox, "AMP", &["--json"]))["status"], "passed_covered_rules");

    let unchecked = Sandbox::new();
    project_with_rules(&unchecked, "rules = []");
    let output = drc(&unchecked, "AMP", &["--json"]);
    assert_eq!(output.status.code(), Some(2), "a run that checked nothing is not a pass");
    assert_eq!(serde_json::from_slice::<Value>(&output.stdout).unwrap()["status"], "not_verified");
}

#[test]
fn drc_refusals_exit_with_an_error_instead_of_a_report() {
    let sandbox = Sandbox::new();
    project_with_rules(&sandbox, &area_rules(1));
    let slanted = drc(&sandbox, "SLANTED", &["--json"]);
    assert_eq!(slanted.status.code(), Some(1));
    assert!(stderr(&slanted).contains("M1.area") && stderr(&slanted).contains("non-Manhattan"), "{}", stderr(&slanted));
    assert!(stderr(&drc(&sandbox, "MISSING", &[])).contains("MISSING"));
    let no_pdk = sandbox.cli().args(["drc", "amplifier", "AMP", "--library", "analog"]).output().unwrap();
    assert!(stderr(&no_pdk).contains("--pdk is required"));
    let no_library = sandbox.cli().args(["drc", "amplifier", "AMP", "--pdk", "process"]).output().unwrap();
    assert!(stderr(&no_library).contains("--library is required"));

    fs::write(sandbox.0.join("process/rules.toml"), area_rules(2)).unwrap();
    assert!(stderr(&drc(&sandbox, "AMP", &[])).contains("expected locked PDK example/1.0"));
}

#[test]
fn shows_help_and_refuses_invalid_usage() {
    let sandbox = Sandbox::new();
    let help = sandbox.cli().args(["--help"]).output().unwrap();
    assert!(stdout(&help).contains("siliconcraft-cli new <dir>"));
    assert!(stdout(&help).contains("siliconcraft-cli info <dir>"));
    assert!(stdout(&help).contains("siliconcraft-cli add-library <dir> <name>"));
    assert!(stdout(&help).contains("siliconcraft-cli import-gds <dir> <file> --library <name>"));
    assert!(stdout(&help).contains("siliconcraft-cli export-gds <dir> <cell> <file> --library <name>"));
    assert!(stdout(&help).contains("siliconcraft-cli drc <dir> <cell> --library <name> --pdk <dir>"));

    let missing_path = sandbox.cli().args(["info", "--json"]).output().unwrap();
    assert!(stderr(&missing_path).contains("a project folder is required"));
    let missing_flag_value = sandbox.cli().args(["new", "test", "--name", "--json"]).output().unwrap();
    assert!(stderr(&missing_flag_value).contains("--name requires a value"));
    let missing_library_name = sandbox.cli().args(["add-library", "test", "--json"]).output().unwrap();
    assert!(stderr(&missing_library_name).contains("a library name is required"));
    let missing_input = sandbox.cli().args(["import-gds", "test", "--library", "incoming"]).output().unwrap();
    assert!(stderr(&missing_input).contains("an input file is required"));
    let unknown = sandbox.cli().args(["info", "test", "--bogus"]).output().unwrap();
    assert!(stderr(&unknown).contains("unexpected option"));
    assert!(!sandbox.0.join("test").exists());
}

// The fixture uses arbitrary filename bytes, which APFS does not accept.
#[cfg(target_os = "linux")]
#[test]
fn accepts_a_project_path_with_non_utf8_bytes() {
    use std::ffi::OsStr;
    use std::os::unix::ffi::OsStrExt;

    let sandbox = Sandbox::new();
    let dir = OsStr::from_bytes(b"design-\xff");
    let created = sandbox.cli().arg("new").arg(dir).args(["--name", "Design"]).output().unwrap();
    stdout(&created);
    let reopened = sandbox.cli().arg("info").arg(dir).arg("--json").output().unwrap();
    assert_eq!(summary(&reopened)["name"], "Design");
}
