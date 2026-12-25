use std::path::{Path, PathBuf};
use std::sync::Barrier;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::thread;

use siliconcraft_database::{ArraySpec, CellId, DatabaseParts, Geometry, NetId, PortDirection, ShapeId, ViewId, ViewKind};
use siliconcraft_geometry::{Point, Rect, Rotation, Transform};
use siliconcraft_pdk::LayerId;

use super::*;
use crate::folder::{JOURNAL_DIR, RETIRED_PREFIX};

mod abstracts;
mod denials;
mod journals;
mod kept;
mod links;
mod merges;
mod power;
mod resaves;
mod technology;

/// A fresh, empty scratch folder, removed when dropped.
struct Scratch(PathBuf);

impl Scratch {
    fn new() -> Scratch {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let n = NEXT.fetch_add(1, Ordering::Relaxed);
        let path = std::env::temp_dir().join(format!("siliconcraft-storage-test-{}-{n}", std::process::id()));
        let _ = fs::remove_dir_all(&path);
        Scratch(path)
    }

    fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn manifest() -> ProjectManifest {
    ProjectManifest { name: "amplifier".into(), schema_version: SCHEMA_VERSION, created_with: "siliconcraft test".into() }
}

fn technology() -> PdkLock {
    PdkLock { name: "sky130".into(), version: "2026.1".into(), sha256: "ab".repeat(32) }
}

fn rect(x1: i64, y1: i64) -> Geometry {
    Geometry::Rect(Rect { min: Point { x: 0, y: 0 }, max: Point { x: x1, y: y1 } })
}

/// A small hierarchical design with every kind of content the files must carry.
fn design() -> Result<Database> {
    let mut db = Database::new()?;
    let lib = db.create_library("analog")?;
    let leaf = db.create_cell(lib, "nfet")?;
    let leaf_layout = db.add_view(leaf, ViewKind::Layout)?;
    db.insert_shape(leaf_layout, LayerId(3), rect(100, 200))?;
    db.add_view(leaf, ViewKind::Symbol)?;
    let top = db.create_cell(lib, "amp")?;
    let top_layout = db.add_view(top, ViewKind::Layout)?;
    db.add_view(top, ViewKind::Schematic)?;
    db.place_instance(top_layout, leaf, "M1", Transform { mirror_x: true, rotation: Rotation::R90, offset: Point { x: -50, y: 7 } })?;
    let out = db.create_net(top_layout, "out")?;
    let label = db.insert_shape(top_layout, LayerId(10), Geometry::Label { at: Point { x: 1, y: 2 }, text: "out".into() })?;
    db.create_library("digital")?;
    // Tie the label to its net through the parts, so the files carry a shape's net too.
    let mut parts = db.to_parts();
    if let Some(shape) = parts.views.iter_mut().find(|v| v.id == top_layout).and_then(|v| v.shapes.get_mut(&label)) {
        shape.net = Some(out);
    }
    Database::from_parts(parts)
}

/// What a session knows that has just opened a project with this design.
fn knows(design: &Database) -> SavedDesign {
    SavedDesign::new(design.clone())
}

/// The message of a save that failed before its commit: the path and the error of the system, and what is left.
fn nothing_saved(path: &Path, error: impl std::fmt::Display) -> String {
    format!("{}: {error}; nothing was saved, and the project has the design from before. Save again once this is solved.", path.display())
}

/// A crash, or before the commit an error, at one step of a save.
fn crash_at(step: &str) -> impl Fn(&str) -> Result<()> + Sync {
    move |at| if at == step { Err(Refusal::io("test", "simulated crash")) } else { Ok(()) }
}

/// The documents of a design as their files hold them.
fn texts(database: &Database) -> Result<BTreeMap<String, Vec<u8>>> {
    let text = |(path, document): (String, Document<'_>)| {
        let mut text = Vec::new();
        document.write(&mut text).map_err(|e| Refusal::io("test", e.to_string()))?;
        Ok((path, text))
    };
    documents::documents(database)?.into_iter().map(text).collect()
}

/// Every file under `dir`, relative, with its bytes.
fn snapshot(dir: &Path) -> Vec<(String, Vec<u8>)> {
    let mut out = Vec::new();
    let mut stack = vec![dir.to_path_buf()];
    while let Some(next) = stack.pop() {
        for entry in fs::read_dir(&next).into_iter().flatten().flatten() {
            let path = entry.path();
            if path.is_dir() {
                stack.push(path);
            } else if let (Ok(relative), Ok(bytes)) = (path.strip_prefix(dir), fs::read(&path)) {
                out.push((relative.to_string_lossy().replace('\\', "/"), bytes));
            }
        }
    }
    out.sort();
    out
}

#[test]
fn a_new_project_loads_empty() -> Result<()> {
    let dir = Scratch::new();
    create(dir.path(), &manifest())?;
    let (loaded_manifest, db) = load(dir.path())?;
    assert_eq!(loaded_manifest, manifest());
    assert_eq!(db, Database::new()?);
    assert!(matches!(create(dir.path(), &manifest()), Err(Refusal::Invalid { .. })), "a folder that is not empty");
    Ok(())
}

#[test]
fn creating_in_a_nonempty_folder_preserves_its_contents() -> Result<()> {
    let dir = Scratch::new();
    fs::create_dir(dir.path()).map_err(|e| folder::io_error("test", dir.path(), e))?;
    write(&dir.path().join("README.md"), "existing notes")?;
    let original = snapshot(dir.path());
    assert!(matches!(create(dir.path(), &manifest()), Err(Refusal::Invalid { .. })));
    assert!(matches!(create_with_technology(dir.path(), &manifest(), &technology()), Err(Refusal::Invalid { .. })));
    assert_eq!(snapshot(dir.path()), original);
    Ok(())
}

#[test]
fn a_new_bound_project_opens_and_saves_with_its_lock() -> Result<()> {
    let dir = Scratch::new();
    let technology = technology();
    create_with_technology(dir.path(), &manifest(), &technology)?;
    let (identity, base, opened) = load_with_technology(dir.path())?;
    assert_eq!(identity.manifest(), &manifest());
    assert_eq!(opened.as_ref(), Some(&technology));
    assert_eq!(base, Database::new()?);
    assert_eq!(read_lock(dir.path())?, technology);

    let next = design()?;
    assert_eq!(save_checked(dir.path(), &identity, &mut knows(&base), &next)?, next.revision()?);
    assert_eq!(load(dir.path())?.1, next);
    assert_eq!(read_lock(dir.path())?, technology);

    let original = snapshot(dir.path());
    let replacement = PdkLock { sha256: "cd".repeat(32), ..technology };
    assert!(matches!(create_with_technology(dir.path(), &manifest(), &replacement), Err(Refusal::Invalid { .. })));
    assert_eq!(snapshot(dir.path()), original);
    Ok(())
}

#[test]
fn a_checked_save_refuses_a_changed_added_or_removed_lock() -> Result<()> {
    let first = technology();
    let second = PdkLock { sha256: "cd".repeat(32), ..first.clone() };
    for (before, after) in [(Some(&first), Some(&second)), (None, Some(&first)), (Some(&first), None)] {
        let dir = Scratch::new();
        if let Some(lock) = before {
            create_with_technology(dir.path(), &manifest(), lock)?;
        } else {
            create(dir.path(), &manifest())?;
        }
        let (identity, base, opened) = load_with_technology(dir.path())?;
        assert_eq!(opened.as_ref(), before);
        if let Some(lock) = after {
            write_lock(dir.path(), lock)?;
        } else {
            let path = dir.path().join(TECHNOLOGY_LOCK);
            fs::remove_file(&path).map_err(|e| folder::io_error("test", &path, e))?;
        }

        let next = design()?;
        let snapshot_after_lock_change = snapshot(dir.path());
        for requested in [&next, &base] {
            let result = save_checked(dir.path(), &identity, &mut knows(&base), requested);
            assert!(matches!(result, Err(Refusal::Conflict { reason, .. }) if reason.contains(TECHNOLOGY_LOCK)));
        }
        assert_eq!(snapshot(dir.path()), snapshot_after_lock_change);
    }
    Ok(())
}

#[test]
fn a_checked_save_refuses_a_malformed_lock_while_direct_save_preserves_it() -> Result<()> {
    let dir = Scratch::new();
    create_with_technology(dir.path(), &manifest(), &technology())?;
    let (identity, base, _) = load_with_technology(dir.path())?;
    let path = dir.path().join(TECHNOLOGY_LOCK);
    let invalid = "{ not TOML";
    write(&path, invalid)?;
    let next = design()?;
    let result = save_checked(dir.path(), &identity, &mut knows(&base), &next);
    assert!(matches!(result, Err(Refusal::Invalid { what: "storage::save_checked", reason }) if reason.contains(TECHNOLOGY_LOCK)));
    assert_eq!(load(dir.path())?.1, base);

    assert_eq!(save(dir.path(), &next)?, next.revision()?);
    assert_eq!(load(dir.path())?.1, next);
    assert_eq!(fs::read(&path).map_err(|e| folder::io_error("test", &path, e))?, invalid.as_bytes());
    Ok(())
}

#[test]
fn a_saved_design_reopens_identical() -> Result<()> {
    let dir = Scratch::new();
    create(dir.path(), &manifest())?;
    let db = design()?;
    assert_eq!(save(dir.path(), &db)?, db.revision()?);
    let (_, loaded) = load(dir.path())?;
    assert_eq!(loaded, db);
    Ok(())
}

#[test]
fn competing_checked_saves_preserve_the_winning_design() -> Result<()> {
    let dir = Scratch::new();
    create(dir.path(), &manifest())?;
    let (identity, base, _) = load_with_technology(dir.path())?;
    let mut first = base.clone();
    first.create_library("first")?;
    let mut second = base.clone();
    second.create_library("second")?;
    let both_ready = Barrier::new(2);
    let (first_save, second_save) = thread::scope(|scope| {
        let first_save = scope.spawn(|| {
            both_ready.wait();
            save_checked(dir.path(), &identity, &mut knows(&base), &first)
        });
        let second_save = scope.spawn(|| {
            both_ready.wait();
            save_checked(dir.path(), &identity, &mut knows(&base), &second)
        });
        (first_save.join(), second_save.join())
    });
    let first_save = first_save.map_err(|_| Refusal::io("test", "the first save thread panicked"))?;
    let second_save = second_save.map_err(|_| Refusal::io("test", "the second save thread panicked"))?;
    let (winner, loser) = if first_save.is_ok() {
        assert!(matches!(second_save, Err(Refusal::Conflict { .. })), "{second_save:?}");
        (first, second)
    } else {
        assert!(matches!(first_save, Err(Refusal::Conflict { .. })), "{first_save:?}");
        second_save?;
        (second, first)
    };
    assert_eq!(load(dir.path())?.1, winner);
    assert_eq!(winner.revision()?, loser.revision()?);
    assert!(
        matches!(save_checked(dir.path(), &identity, &mut knows(&loser), &base), Err(Refusal::Conflict { .. })),
        "equal revisions can hold different designs"
    );
    assert_eq!(load(dir.path())?.1, winner);
    Ok(())
}

#[test]
fn a_checked_save_can_retry_an_interrupted_commit() -> Result<()> {
    for step in ["renamed", "committed", "published", "durable", "retirement-renamed", "retirement-synced"] {
        let dir = Scratch::new();
        create(dir.path(), &manifest())?;
        let (identity, base, _) = load_with_technology(dir.path())?;
        let mut next = base.clone();
        next.create_library("extra")?;
        assert!(save_with(dir.path(), Some((&identity, &mut knows(&base))), &next, &mut Patience::new(), &crash_at(step)).is_err());
        let entries = fs::read_dir(dir.path()).map_err(|e| folder::io_error("test", dir.path(), e))?;
        let retired = entries.flatten().find(|entry| entry.file_name().to_string_lossy().starts_with(RETIRED_PREFIX));
        if step == "retirement-synced" {
            let entry = retired.as_ref().ok_or_else(|| Refusal::invalid("test", "missing retired journal"))?;
            let index = entry.path().join("changes.json");
            // Simulate an interruption halfway through deleting the durable retired journal.
            fs::remove_file(&index).map_err(|e| folder::io_error("test", &index, e))?;
        }
        assert_eq!(save_checked(dir.path(), &identity, &mut knows(&base), &next)?, next.revision()?);
        assert_eq!(load(dir.path())?.1, next);
        assert!(!dir.path().join(JOURNAL_DIR).exists());
        if step == "retirement-renamed" {
            let entry = retired.ok_or_else(|| Refusal::invalid("test", "missing retired journal"))?;
            assert!(entry.path().join("journal.json").is_file());
        }
    }
    Ok(())
}

#[test]
fn saving_keeps_user_files_at_preexisting_retirement_paths() -> Result<()> {
    let dir = Scratch::new();
    create(dir.path(), &manifest())?;
    let (identity, base, _) = load_with_technology(dir.path())?;
    let user_folder = dir.path().join(".siliconcraft-save-retired");
    fs::create_dir(&user_folder).map_err(|e| folder::io_error("test", &user_folder, e))?;
    let notes = user_folder.join("notes.txt");
    write(&notes, "keep this folder")?;

    save_checked(dir.path(), &identity, &mut knows(&base), &base)?;
    let mut next = base.clone();
    next.create_library("extra")?;
    save_checked(dir.path(), &identity, &mut knows(&base), &next)?;
    assert_eq!(load(dir.path())?.1, next);
    assert_eq!(fs::read(&notes).map_err(|e| folder::io_error("test", &notes, e))?, b"keep this folder");
    Ok(())
}

#[test]
fn a_save_error_before_publication_cleans_up_its_staging_data() -> Result<()> {
    let dir = Scratch::new();
    create(dir.path(), &manifest())?;
    let before = snapshot(dir.path());
    let next = design()?;

    for step in ["sibling", "changes", "journal", "prepared", "checked"] {
        assert!(save_with(dir.path(), None, &next, &mut Patience::new(), &crash_at(step)).is_err());
        assert_eq!(snapshot(dir.path()), before);
        assert!(!dir.path().join("layouts").exists(), "{step} left a new folder behind");
    }
    assert_eq!(save(dir.path(), &next)?, next.revision()?);
    Ok(())
}

#[test]
fn identical_designs_save_to_identical_bytes() -> Result<()> {
    let (a, b) = (Scratch::new(), Scratch::new());
    for dir in [&a, &b] {
        create(dir.path(), &manifest())?;
        save(dir.path(), &design()?)?;
    }
    let files = snapshot(a.path());
    assert_eq!(files, snapshot(b.path()));
    let names: Vec<&str> = files.iter().map(|(name, _)| name.as_str()).collect();
    assert_eq!(
        names,
        vec![
            ".gitattributes",
            "design.json",
            "layouts/V3.json",
            "layouts/V7.json",
            "libraries/L1.json",
            "libraries/L12.json",
            "project.toml",
            "schematics/V8.json",
            "views/V5.json",
        ]
    );
    // Saving again without changes rewrites nothing.
    save(a.path(), &design()?)?;
    assert_eq!(snapshot(a.path()), files);
    assert!(files.iter().all(|(_, bytes)| bytes.ends_with(b"\n") && !bytes.contains(&b'\r')));
    Ok(())
}

/// The files hold what a design is, not how it became so.
#[test]
fn a_design_saves_to_the_same_bytes_however_it_was_reached() -> Result<()> {
    let start = || -> Result<(Database, ViewId)> {
        let mut db = Database::new()?;
        let library = db.create_library("analog")?;
        let cell = db.create_cell(library, "amp")?;
        let view = db.add_view(cell, ViewKind::Layout)?;
        Ok((db, view))
    };
    let (mut straight, view) = start()?;
    for index in 0..1000 {
        straight.insert_shape(view, LayerId(3), rect(index + 1, 5))?;
    }
    let (mut detour, _) = start()?;
    let mut ids = Vec::new();
    for index in 0..3000 {
        ids.push(detour.insert_shape(view, LayerId(3), rect(index + 1, 5))?);
    }
    // Take shapes away from the end, and others that go away and come back with an earlier state.
    for &id in ids[1000..].iter().rev() {
        detour.remove_shape(view, id)?;
    }
    let earlier = detour.clone();
    for &id in ids[..1000].iter().step_by(3) {
        detour.remove_shape(view, id)?;
    }
    drop(std::mem::replace(&mut detour, earlier));
    // The two are the same design at other counters.
    let counters = |db: &Database| DatabaseParts { next_id: straight.next_id(), revision: Revision(0), ..db.to_parts() };
    let (straight, detour) = (Database::from_parts(counters(&straight))?, Database::from_parts(counters(&detour))?);
    assert_eq!(straight, detour);
    assert_eq!(format!("{straight:?}"), format!("{detour:?}"));
    let (a, b) = (Scratch::new(), Scratch::new());
    for (dir, db) in [(&a, &straight), (&b, &detour)] {
        create(dir.path(), &manifest())?;
        save(dir.path(), db)?;
    }
    assert_eq!(snapshot(a.path()), snapshot(b.path()));
    Ok(())
}

/// The files of a one-cell design as the first version of the format wrote them.
const EARLIER_FILES: [(&str, &str); 3] = [
    ("design.json", "{\n  \"format\": \"siliconcraft-design/1\",\n  \"next_id\": 6,\n  \"revision\": 6\n}\n"),
    (
        "libraries/L1.json",
        r#"{
  "library": {
    "id": 1,
    "name": "analog",
    "cells": [
      2
    ],
    "read_only": false
  },
  "cells": [
    {
      "id": 2,
      "library": 1,
      "name": "amp",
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
            "y": -5
          },
          "max": {
            "x": 52,
            "y": 40
          }
        }
      },
      "net": 5
    }
  ],
  "instances": [],
  "nets": [
    {
      "id": 5,
      "name": "out",
      "global": false
    }
  ],
  "ports": []
}
"#,
    ),
];

#[test]
fn earlier_files_load_and_save_to_the_same_bytes_and_then_take_edits() -> Result<()> {
    let dir = Scratch::new();
    create(dir.path(), &manifest())?;
    for (name, text) in EARLIER_FILES {
        let path = dir.path().join(name);
        fs::create_dir_all(path.parent().unwrap_or(dir.path())).map_err(|e| folder::io_error("test", &path, e))?;
        write(&path, text)?;
    }
    let earlier = snapshot(dir.path());
    let mut db = load(dir.path())?.1;
    let (view, shape, net) = (ViewId(3), ShapeId(4), NetId(5));
    assert_eq!(db.view(view)?.shapes.get(&shape).unwrap().net, Some(net));
    save(dir.path(), &db)?;
    assert_eq!(snapshot(dir.path()), earlier);

    db.set_shape_geometry(view, shape, rect(50, 40))?;
    db.set_shape_layer(view, shape, LayerId(12))?;
    db.create_port(view, "out", net, PortDirection::Output)?;
    save(dir.path(), &db)?;
    assert_eq!(load(dir.path())?.1, db);
    let changed: Vec<_> = snapshot(dir.path()).into_iter().filter(|file| !earlier.contains(file)).map(|(name, _)| name).collect();
    assert_eq!(changed, ["design.json", "layouts/V3.json"], "an edit in one cell touches only its own files");
    Ok(())
}

#[test]
fn ports_arrays_and_changed_shapes_reopen_identical_with_identical_bytes() -> Result<()> {
    let edited = || -> Result<Database> {
        let mut db = design()?;
        let library = db.libraries().next().map(|library| library.id).ok_or_else(|| Refusal::invalid("test", "no library"))?;
        let (nfet, amp): (CellId, CellId) = (db.find_cell(library, "nfet")?, db.find_cell(library, "amp")?);
        let layout = db.find_view(amp, ViewKind::Layout)?.ok_or_else(|| Refusal::invalid("test", "no layout"))?;
        let schematic = db.find_view(amp, ViewKind::Schematic)?.ok_or_else(|| Refusal::invalid("test", "no schematic"))?;
        let array = ArraySpec { columns: 3, rows: u32::MAX, column_pitch: Point { x: i64::MIN, y: 0 }, row_pitch: Point { x: 0, y: i64::MAX } };
        db.place_array_instance(layout, nfet, "array", Transform::default(), array)?;
        let (&label, _) = db.view(layout)?.shapes.first_key_value().ok_or_else(|| Refusal::invalid("test", "no label"))?;
        db.set_shape_geometry(layout, label, Geometry::Label { at: Point { x: i64::MIN, y: i64::MAX }, text: "out \u{3a9}".into() })?;
        let directions = [PortDirection::Input, PortDirection::Output, PortDirection::InOut, PortDirection::Supply, PortDirection::Ground];
        for (index, direction) in directions.into_iter().enumerate() {
            let net = db.create_net(schematic, &format!("n{index}"))?;
            db.create_port(schematic, &format!("p{index}"), net, direction)?;
        }
        Ok(db)
    };
    let (a, b) = (Scratch::new(), Scratch::new());
    for dir in [&a, &b] {
        create(dir.path(), &manifest())?;
        save(dir.path(), &edited()?)?;
    }
    assert_eq!(snapshot(a.path()), snapshot(b.path()));
    assert_eq!(load(a.path())?.1, edited()?);
    Ok(())
}

#[test]
fn a_save_removes_design_files_that_no_longer_exist_and_keeps_other_files() -> Result<()> {
    let dir = Scratch::new();
    create(dir.path(), &manifest())?;
    let db = design()?;
    save(dir.path(), &db)?;
    write(&dir.path().join("README.md"), "notes")?;
    write(&dir.path().join("layouts").join("notes.txt"), "mine")?;
    // Drop the empty "digital" library, which nothing refers to.
    let mut parts: DatabaseParts = db.to_parts();
    parts.libraries.retain(|l| l.name != "digital");
    let smaller = Database::from_parts(parts)?;
    save(dir.path(), &smaller)?;
    assert!(!dir.path().join("libraries").join("L12.json").exists());
    assert!(dir.path().join("README.md").exists());
    assert!(dir.path().join("layouts").join("notes.txt").exists());
    assert_eq!(load(dir.path())?.1, smaller);
    Ok(())
}

#[test]
fn an_interrupted_save_leaves_the_old_or_the_new_design() -> Result<()> {
    let old = design()?;
    let mut parts = old.to_parts();
    parts.libraries.retain(|l| l.name != "digital");
    let mut new = Database::from_parts(parts)?;
    // Change one existing file and add another as well as removing one.
    let analog = new.libraries().next().map(|l| l.id).ok_or_else(|| Refusal::invalid("test", "no library"))?;
    let amp = new.find_cell(analog, "amp")?;
    let view = new.find_view(amp, ViewKind::Layout)?.ok_or_else(|| Refusal::invalid("test", "no amp layout"))?;
    new.insert_shape(view, LayerId(1), rect(9, 9))?;
    new.add_view(amp, ViewKind::Abstract)?;
    let mut crash_at = 0;
    loop {
        let dir = Scratch::new();
        create(dir.path(), &manifest())?;
        save(dir.path(), &old)?;
        // The threads that publish the documents all stop at the first step after the crash.
        let calls = AtomicUsize::new(0);
        let crash = |_: &str| if calls.fetch_add(1, Ordering::Relaxed) >= crash_at { Err(Refusal::io("test", "simulated crash")) } else { Ok(()) };
        let finished = save_with(dir.path(), None, &new, &mut Patience::new(), &crash).is_ok();
        let (_, loaded) = load(dir.path())?;
        assert!(loaded == old || loaded == new, "crash after {crash_at} steps left a mixed design");
        assert!(!dir.path().join(JOURNAL_DIR).exists(), "loading completed or discarded the journal");
        if finished {
            assert_eq!(loaded, new);
            break;
        }
        // The next save after a crash works.
        save(dir.path(), &new)?;
        assert_eq!(load(dir.path())?.1, new);
        crash_at += 1;
    }
    assert!(crash_at > 15, "the save has several steps to interrupt, not {crash_at}");
    Ok(())
}

#[test]
fn recovery_stops_when_another_program_changed_a_file() -> Result<()> {
    let dir = Scratch::new();
    create(dir.path(), &manifest())?;
    let old = design()?;
    save(dir.path(), &old)?;
    let mut new = old.clone();
    new.create_library("extra")?;
    assert!(save_with(dir.path(), None, &new, &mut Patience::new(), &crash_at("committed")).is_err());
    write(&dir.path().join("design.json"), "{}")?;
    assert!(matches!(load(dir.path()), Err(Refusal::Conflict { .. })));
    assert!(dir.path().join(JOURNAL_DIR).exists(), "the journal is kept for a person to look at");
    Ok(())
}

#[test]
fn schemas_and_damage_are_refused() -> Result<()> {
    let dir = Scratch::new();
    assert!(matches!(load(dir.path()), Err(Refusal::Invalid { .. })), "no project here");
    create(dir.path(), &manifest())?;
    let newer = ProjectManifest { schema_version: SCHEMA_VERSION + 1, ..manifest() };
    write(&dir.path().join(PROJECT_FILE), &toml::to_string(&newer).map_err(|e| Refusal::invalid("test", e.to_string()))?)?;
    assert!(matches!(load(dir.path()), Err(Refusal::Unsupported { .. })));
    write(&dir.path().join(PROJECT_FILE), &toml::to_string(&manifest()).map_err(|e| Refusal::invalid("test", e.to_string()))?)?;
    save(dir.path(), &design()?)?;
    // A layout filed among the other views is refused, not silently re-filed.
    let layout = dir.path().join("layouts").join("V3.json");
    let moved = dir.path().join("views").join("V3.json");
    fs::rename(&layout, &moved).map_err(|e| Refusal::io("test", e.to_string()))?;
    assert!(matches!(load(dir.path()), Err(Refusal::Invalid { .. })));
    fs::rename(&moved, &layout).map_err(|e| Refusal::io("test", e.to_string()))?;
    assert!(load(dir.path()).is_ok());
    write(&dir.path().join("layouts").join("V3.json"), "{ not json")?;
    let refused = load(dir.path());
    assert!(matches!(&refused, Err(Refusal::Invalid { reason, .. }) if reason.contains("layouts/V3.json")), "{refused:?}");
    fs::remove_file(dir.path().join("layouts").join("V3.json")).map_err(|e| Refusal::io("test", e.to_string()))?;
    assert!(matches!(load(dir.path()), Err(Refusal::Invalid { .. })), "a missing view file leaves a dangling reference");
    Ok(())
}

#[test]
fn saved_shapes_are_subject_to_the_editing_rules() -> std::result::Result<(), Box<dyn std::error::Error>> {
    let dir = Scratch::new();
    create(dir.path(), &manifest())?;
    save(dir.path(), &design()?)?;
    let path = dir.path().join("layouts").join("V3.json");
    let mut layout: serde_json::Value = serde_json::from_slice(&fs::read(&path)?)?;
    layout["shapes"][0]["geometry"]["rect"]["max"]["x"] = (-1).into();
    fs::write(path, serde_json::to_vec(&layout)?)?;

    let result = load(dir.path());
    assert!(
        matches!(&result, Err(Refusal::Invalid { what: "storage::load", reason })
            if reason.contains("shape ShapeId(4) in view ViewId(3)") && reason.contains("inverted rectangle")),
        "{result:?}"
    );
    Ok(())
}

#[test]
fn the_technology_lock_round_trips() -> Result<()> {
    let dir = Scratch::new();
    create(dir.path(), &manifest())?;
    assert_eq!(read_optional_lock(dir.path())?, None);
    assert!(matches!(read_lock(dir.path()), Err(Refusal::Io { .. })));
    let lock = technology();
    write_lock(dir.path(), &lock)?;
    assert_eq!(read_lock(dir.path())?, lock);
    assert_eq!(read_optional_lock(dir.path())?, Some(lock));
    write(&dir.path().join(TECHNOLOGY_LOCK), "{ not TOML")?;
    assert!(matches!(read_optional_lock(dir.path()), Err(Refusal::Invalid { .. })));
    Ok(())
}

#[cfg(unix)]
#[test]
fn a_dangling_technology_lock_is_unreadable() -> Result<()> {
    let dir = Scratch::new();
    create(dir.path(), &manifest())?;
    let path = dir.path().join(TECHNOLOGY_LOCK);
    std::os::unix::fs::symlink("missing-lock.toml", &path).map_err(|e| folder::io_error("test", &path, e))?;
    assert!(matches!(read_optional_lock(dir.path()), Err(Refusal::Io { .. })));
    Ok(())
}

fn write(path: &Path, text: &str) -> Result<()> {
    fs::write(path, text).map_err(|e| Refusal::io("test", e.to_string()))
}
