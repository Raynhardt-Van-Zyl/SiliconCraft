use std::fs;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc::TryRecvError;

use siliconcraft_commands::{AuditAction, Command, Created};
use siliconcraft_database::{ArraySpec, ViewKind};
use siliconcraft_geometry::{Path as WirePath, PathEnd, Point, Polygon, Rect, Rotation, Transform};
use siliconcraft_pcell::{GeneratedCell, MosParams};

use super::*;

mod cross_probe;
mod lef;
mod lvs;
mod nets;
mod saves;
mod schematics;
mod shapes;
mod simulation;

struct Scratch(PathBuf);

impl Scratch {
    fn new() -> std::io::Result<Self> {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let index = NEXT.fetch_add(1, Ordering::Relaxed);
        let path = std::env::temp_dir().join(format!("siliconcraft-engine-test-{}-{index}", std::process::id()));
        fs::create_dir(&path)?;
        Ok(Self(path))
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn transaction(base: Revision, commands: Vec<Command>) -> Transaction {
    Transaction { label: "design edit".to_owned(), origin: Origin::Script { name: "engine test".to_owned() }, base, commands }
}

fn create_library(name: &str) -> Command {
    Command::CreateLibrary { name: name.to_owned() }
}

#[test]
fn project_edits_persist_with_stable_ids_after_reopening() -> std::result::Result<(), Box<dyn std::error::Error>> {
    let scratch = Scratch::new()?;
    let dir = scratch.0.join("amplifier");
    let mut session = Session::create(&dir, "Amplifier", None)?;
    assert_eq!(session.summary()?, ProjectSummary { name: "Amplifier".into(), revision: Revision(0), technology: None, libraries: vec![] });
    let changes = session.execute(transaction(Revision(0), vec![create_library("analog")]))?;
    let [Created::Library(library)] = changes.created.as_slice() else {
        return Err("expected a new library".into());
    };
    let changes = session.execute(transaction(changes.revision, vec![Command::CreateCell { library: *library, name: "amp".into() }]))?;
    let [Created::Cell(cell)] = changes.created.as_slice() else {
        return Err("expected a new cell".into());
    };
    let changes = session.execute(transaction(changes.revision, vec![Command::AddView { cell: *cell, kind: ViewKind::Layout }]))?;
    let [Created::View(view)] = changes.created.as_slice() else {
        return Err("expected a new view".into());
    };

    assert_eq!(session.save()?, changes.revision);
    let mut reopened = Session::open(&dir)?;
    assert_eq!(reopened.database()?, session.database()?);
    assert_eq!(reopened.database()?.view(*view)?.cell, *cell);
    assert_eq!(reopened.database()?.cell(*cell)?.library, *library);
    assert_eq!(reopened.summary()?.libraries, ["analog"]);
    assert_eq!(reopened.undo()?, None);
    assert!(reopened.audit_log()?.is_empty());
    Ok(())
}

#[test]
fn events_and_audit_follow_successful_history_operations() -> std::result::Result<(), Box<dyn std::error::Error>> {
    let scratch = Scratch::new()?;
    let mut session = Session::create(&scratch.0, "Amplifier", None)?;
    let library_change = session.execute(transaction(Revision(0), vec![create_library("analog")]))?;
    let [Created::Library(library)] = library_change.created.as_slice() else {
        return Err("expected a new library".into());
    };
    let events = session.subscribe()?;
    drop(session.subscribe()?);

    let cell_edit = transaction(library_change.revision, vec![Command::CreateCell { library: *library, name: "amp".into() }]);
    let preview = session.preview(&cell_edit)?;
    assert_eq!(events.try_recv(), Err(TryRecvError::Empty));
    let edit = session.execute(cell_edit.clone())?;
    assert_eq!(edit, preview.changes);
    assert!(matches!(session.execute(cell_edit), Err(Refusal::Conflict { .. })));
    session.execute(transaction(edit.revision, Vec::new()))?;

    let undo = session.undo()?.ok_or("missing undo")?;
    let redo = session.redo()?.ok_or("missing redo")?;
    assert!(undo.revision > edit.revision && redo.revision > undo.revision);
    assert_eq!(session.redo()?, None);
    let saved = session.save()?;

    for changes in [edit, undo, redo] {
        assert_eq!(events.try_recv()?, Event::Changed(changes.clone()));
        assert_eq!(events.try_recv()?, Event::ResultsStale { cells: changes.cells });
    }
    assert_eq!(events.try_recv()?, Event::Saved { revision: saved });
    assert_eq!(events.try_recv(), Err(TryRecvError::Empty));
    let audit = session.audit_log()?;
    assert_eq!(
        audit.iter().map(|entry| entry.action).collect::<Vec<_>>(),
        [AuditAction::Commit, AuditAction::Commit, AuditAction::Undo, AuditAction::Redo]
    );
    Ok(())
}

#[test]
fn undo_and_redo_record_who_asked_and_the_saved_revision_follows_saves() -> std::result::Result<(), Box<dyn std::error::Error>> {
    let scratch = Scratch::new()?;
    let mut session = Session::create(&scratch.0, "Amplifier", None)?;
    let agent = Origin::Agent { client: "layout agent".into() };
    assert_eq!(session.undo_as(agent.clone())?, None);
    session.execute(transaction(Revision(0), vec![create_library("analog")]))?;
    let undone = session.undo_as(agent.clone())?.ok_or("missing undo")?;
    let redone = session.redo_as(agent.clone())?.ok_or("missing redo")?;
    session.undo()?.ok_or("missing undo")?;
    let origins: Vec<_> = session.audit_log()?.into_iter().map(|entry| entry.origin).collect();
    assert_eq!(origins, [Origin::Script { name: "engine test".into() }, agent.clone(), agent, Origin::Person]);

    assert!(undone.revision < redone.revision);
    assert_eq!(session.saved_revision()?, Revision(0));
    let saved = session.save()?;
    assert_eq!((session.saved_revision()?, saved), (saved, session.database()?.revision()?));
    let reach = session.undo_reach();
    assert_eq!((reach.undo_steps, reach.redo_steps, reach.undo_bytes, reach.explanation()), (0, 1, 0, None));
    Ok(())
}

#[test]
fn a_stale_session_cannot_overwrite_saved_edits() -> std::result::Result<(), Box<dyn std::error::Error>> {
    let scratch = Scratch::new()?;
    let mut first = Session::create(&scratch.0, "Amplifier", None)?;
    let mut second = Session::open(&scratch.0)?;
    let first_edit = first.execute(transaction(Revision(0), vec![create_library("first")]))?;
    let second_edit = second.execute(transaction(Revision(0), vec![create_library("second")]))?;
    assert_eq!(first_edit.revision, second_edit.revision);

    first.save()?;
    let events = second.subscribe()?;
    assert!(matches!(second.save(), Err(Refusal::Conflict { .. })));
    assert_eq!(events.try_recv(), Err(TryRecvError::Empty));
    assert_eq!(second.summary()?.libraries, ["second"]);
    assert_eq!(Session::open(&scratch.0)?.summary()?.libraries, ["first"]);
    Ok(())
}

#[test]
fn a_stale_session_cannot_save_to_a_replacement_project() -> std::result::Result<(), Box<dyn std::error::Error>> {
    let scratch = Scratch::new()?;
    let original_dir = scratch.0.join("amplifier");
    let moved_dir = scratch.0.join("moved");
    let mut original = Session::create(&original_dir, "Amplifier", None)?;
    fs::rename(&original_dir, &moved_dir)?;
    let replacement = Session::create(&original_dir, "Amplifier", None)?;
    assert_eq!(fs::read(moved_dir.join(storage::PROJECT_FILE))?, fs::read(original_dir.join(storage::PROJECT_FILE))?);
    assert_eq!(original.database()?, replacement.database()?);

    assert!(matches!(original.save(), Err(Refusal::Conflict { .. })), "check file identity even when the requested design is already on disk");
    original.execute(transaction(Revision(0), vec![create_library("analog")]))?;
    let events = original.subscribe()?;
    assert!(matches!(original.save(), Err(Refusal::Conflict { .. })));
    assert_eq!(events.try_recv(), Err(TryRecvError::Empty));
    assert_eq!(Session::open(&original_dir)?.summary()?, replacement.summary()?);
    assert_eq!(Session::open(&moved_dir)?.summary()?.revision, Revision(0));
    Ok(())
}

#[test]
fn technology_locks_remain_visible_without_an_installed_package() -> std::result::Result<(), Box<dyn std::error::Error>> {
    let scratch = Scratch::new()?;
    let dir = scratch.0.join("amplifier");
    assert!(matches!(Session::create(&dir, "Amplifier", Some(&scratch.0)), Err(Refusal::Invalid { reason, .. }) if reason.contains("pdk.toml")));
    assert!(!dir.exists());
    Session::create(&dir, "Amplifier", None)?;

    let lock = PdkLock { name: "test-pdk".into(), version: "1".into(), sha256: "a".repeat(64) };
    storage::write_lock(&dir, &lock)?;
    let session = Session::open(&dir)?;
    assert_eq!(session.summary()?.technology, Some(lock));
    assert!(matches!(session.technology(), Err(Refusal::Unsupported { .. })));

    fs::write(dir.join(storage::TECHNOLOGY_LOCK), "invalid TOML")?;
    assert!(matches!(Session::open(&dir), Err(Refusal::Invalid { .. })));
    assert_eq!(storage::load(&dir)?.1.revision()?, Revision(0));
    Ok(())
}

fn write_installed_pdk(dir: &Path) -> std::io::Result<()> {
    fs::create_dir(dir)?;
    fs::write(dir.join("pdk.toml"), "schema = 1\nname = 'example'\nversion = '1'\nprocess = 'Test process'\ngrid_nm = 5\n")?;
    fs::write(
        dir.join("layers.toml"),
        "[[layers]]\nid = 11\nname = 'metal1'\ngds_layer = 5\ngds_datatype = 0\npurpose = 'drawing'\nconducting = true\n",
    )?;
    fs::write(dir.join("models.spice"), "synthetic test model\n")
}

#[test]
fn create_binds_the_package_and_reopening_verifies_its_contents() -> std::result::Result<(), Box<dyn std::error::Error>> {
    let scratch = Scratch::new()?;
    let package = scratch.0.join("package");
    let relocated = scratch.0.join("relocated");
    write_installed_pdk(&package)?;
    write_installed_pdk(&relocated)?;
    let project = scratch.0.join("amplifier");
    let mut created = Session::create(&project, "Amplifier", Some(&package))?;
    let technology = created.technology()?.clone();
    assert_eq!(technology.grid, 5);
    assert_eq!(technology.layer("metal1")?.gds, GdsLayer { layer: 5, datatype: 0 });
    assert_eq!(storage::read_lock(&project)?, technology.lock);
    assert_eq!(Session::open(&project)?.summary()?.technology, Some(technology.lock.clone()));
    assert_eq!(Session::open_with_pdk(&project, &relocated)?.technology()?, &technology);

    fs::write(relocated.join("models.spice"), "modified test model\n")?;
    assert!(matches!(Session::open_with_pdk(&project, &relocated), Err(Refusal::Invalid { .. })));
    let unbound = scratch.0.join("unbound");
    Session::create(&unbound, "Unbound", None)?;
    assert!(matches!(Session::open_with_pdk(&unbound, &package), Err(Refusal::Unsupported { .. })));

    created.execute(transaction(Revision(0), vec![create_library("analog")]))?;
    let replacement = PdkLock { version: "2".to_owned(), ..technology.lock };
    storage::write_lock(&project, &replacement)?;
    assert!(matches!(created.save(), Err(Refusal::Conflict { .. })));
    let disk = Session::open(&project)?.summary()?;
    assert_eq!(disk.technology, Some(replacement));
    assert_eq!(disk.revision, Revision(0));
    Ok(())
}

/// The message is for people who never heard of a lock: what is the matter, that it stays so, and the way out.
#[test]
fn a_project_without_a_package_says_so_and_how_to_make_one_with_it() -> std::result::Result<(), Box<dyn std::error::Error>> {
    let scratch = Scratch::new()?;
    let (package, project) = (scratch.0.join("package"), scratch.0.join("bare"));
    write_installed_pdk(&package)?;
    let bare = Session::create(&project, "Bare", None)?;
    let expected = "the project was made without a PDK package, and one cannot be added later. To work with a package, make a new project with it: \
                    siliconcraft-cli new <new folder> --pdk <package folder>";
    let refused = Session::open_with_pdk(&project, &package).unwrap_err();
    assert_eq!(refused, Refusal::unsupported("engine::Session::open_with_pdk", expected));
    // It is no use to correct a package that the project cannot take.
    assert_eq!(Session::open_with_pdk(&project, &scratch.0.join("missing")).unwrap_err(), refused);

    let needed = Refusal::unsupported("engine::Session::technology", expected);
    assert_eq!(bare.technology().unwrap_err(), needed);
    assert_eq!(bare.run_drc(ViewId(0)).unwrap_err(), needed);
    assert_eq!(bare.drc_coverage().unwrap_err(), needed);
    Ok(())
}

#[test]
fn a_package_that_is_not_the_one_of_the_project_is_refused_with_what_differs() -> std::result::Result<(), Box<dyn std::error::Error>> {
    let scratch = Scratch::new()?;
    let (package, project) = (scratch.0.join("package"), scratch.0.join("chip"));
    write_installed_pdk(&package)?;
    let lock = Session::create(&project, "Chip", Some(&package))?.technology()?.lock.clone();
    let refusal = || match Session::open_with_pdk(&project, &package) {
        Err(Refusal::Invalid { what: "engine::Session::open_with_pdk", reason }) => reason,
        other => panic!("{other:?}"),
    };
    let start = format!("the project was made with the PDK package \"example\" version \"1\" (SHA-256 {}), and ", lock.sha256);
    let end = "Open the project with the package that it was made with, unchanged. It cannot change to another one";

    let model = package.join("models.spice");
    fs::write(&model, "another test model\n")?;
    let changed = siliconcraft_pdk::load(&package)?.lock.sha256;
    let folder = package.display();
    let same_name = format!("the package in {folder} has the same name and version, but not the same files (SHA-256 {changed}). ");
    assert_eq!(refusal(), format!("{start}{same_name}{end}"));

    fs::write(&model, "synthetic test model\n")?;
    let manifest = fs::read_to_string(package.join("pdk.toml"))?;
    let [name, version] = ["name = 'example'", "version = '1'"];
    // The last two read the same if the name and the version are not kept apart.
    for (new_name, new_version, found) in [
        (name, "version = '1.1'", r#""example" version "1.1""#),
        ("name = 'other'", version, r#""other" version "1""#),
        ("name = 'kit 2'", "version = '0'", r#""kit 2" version "0""#),
        ("name = 'kit'", "version = '2 0'", r#""kit" version "2 0""#),
    ] {
        fs::write(package.join("pdk.toml"), manifest.replace(name, new_name).replace(version, new_version))?;
        let changed = siliconcraft_pdk::load(&package)?.lock.sha256;
        assert_eq!(refusal(), format!("{start}{folder} holds another one, {found} (SHA-256 {changed}). {end}"));
    }

    // The case of the digits is no difference.
    fs::write(package.join("pdk.toml"), &manifest)?;
    storage::write_lock(&project, &PdkLock { sha256: lock.sha256.to_uppercase(), ..lock })?;
    Session::open_with_pdk(&project, &package)?;

    // The lock comes with the project, from anyone. What it holds cannot act on a terminal or look like more text.
    storage::write_lock(&project, &PdkLock { name: "a\n\u{1b}[2J".into(), version: "\"1".into(), sha256: "\u{7}\n".into() })?;
    assert!(
        refusal().starts_with(r#"the project was made with the PDK package "a\n\u{1b}[2J" version "\"1" (SHA-256 \u{7}\n), and "#),
        "{}",
        refusal()
    );
    let Refusal::Unsupported { reason, .. } = Session::open(&project)?.technology().unwrap_err() else { return Err("another refusal".into()) };
    let expected = "the technology of the project is not loaded: open the project with its installed PDK package, --pdk <folder> of ";
    assert_eq!(reason, format!(r#"{expected}"a\n\u{{1b}}[2J" version "\"1""#));
    Ok(())
}

fn rect(x0: i64, y0: i64, x1: i64, y1: i64) -> Rect {
    Rect { min: Point { x: x0, y: y0 }, max: Point { x: x1, y: y1 } }
}

fn boolean_project(dir: &Path, read_only: bool) -> Result<(Session, LayerBooleanEdit)> {
    Session::create(dir, "Layout", None)?;
    let mut database = Database::new()?;
    let library = database.create_library("layout")?;
    let cell = database.create_cell(library, "top")?;
    let view = database.add_view(cell, ViewKind::Layout)?;
    let edit = LayerBooleanEdit { view, left: LayerId(1), right: LayerId(2), operation: BooleanOp::Difference, output: LayerId(3) };
    database.insert_shape(view, edit.left, Geometry::Rect(rect(0, 0, 6, 6)))?;
    database.insert_shape(view, edit.right, Geometry::Rect(rect(2, 2, 4, 4)))?;
    database.insert_shape(view, edit.output, Geometry::Rect(rect(20, 20, 22, 22)))?;
    let diagonal = Polygon { points: vec![Point { x: 0, y: 0 }, Point { x: 5, y: 0 }, Point { x: 5, y: 5 }] };
    database.insert_shape(view, LayerId(4), Geometry::Polygon(diagonal))?;
    database.set_read_only(library, read_only)?;
    storage::save(dir, &database)?;
    Ok((Session::open(dir)?, edit))
}

#[test]
fn drc_needs_the_verified_technology_and_follows_unsaved_edits() -> std::result::Result<(), Box<dyn std::error::Error>> {
    let scratch = Scratch::new()?;
    let package = scratch.0.join("package");
    write_installed_pdk(&package)?;
    let manifest = fs::read_to_string(package.join("pdk.toml"))?;
    fs::write(package.join("pdk.toml"), format!("{manifest}rules_file = 'rules.toml'\n"))?;
    fs::write(package.join("rules.toml"), "[[rules]]\nid = 'M1.area'\nkind = 'min_area'\nlayer = 11\narea_nm2 = 100\n")?;
    let project = scratch.0.join("amplifier");
    let mut session = Session::create(&project, "Amplifier", Some(&package))?;
    let library = session.execute(transaction(Revision(0), vec![create_library("analog")]))?;
    let [Created::Library(id)] = library.created[..] else { return Err("expected a library".into()) };
    let cells = ["AMP", "EMPTY"].map(|name| Command::CreateCell { library: id, name: name.into() });
    let cells = session.execute(transaction(library.revision, cells.into()))?;
    let Created::Cell(cell) = cells.created[0] else { return Err("expected a cell".into()) };
    let views = session.execute(transaction(cells.revision, vec![Command::AddView { cell, kind: ViewKind::Layout }]))?;
    let view = session.find_layout("analog", "AMP")?;
    assert_eq!(views.views, [view]);
    assert!(matches!(session.find_layout("analog", "EMPTY"), Err(Refusal::Invalid { reason, .. }) if reason.contains("no layout view")));
    assert!(matches!(session.find_layout("digital", "AMP"), Err(Refusal::Invalid { .. })));

    let add = |x| Command::AddShape { view, layer: LayerId(11), geometry: Geometry::Rect(rect(x, 0, x + 10, 5)) };
    let half = session.execute(transaction(views.revision, vec![add(0)]))?;
    let failed = session.run_drc(view)?;
    assert_eq!((failed.status(), failed.violations.len()), (DrcStatus::Failed, 1));
    assert_eq!(failed.provenance.revision, half.revision);
    let whole = session.execute(transaction(half.revision, vec![add(10)]))?;
    let passed = session.run_drc(view)?;
    assert_eq!(passed.status(), DrcStatus::PassedCoveredRules);
    assert_eq!(passed.provenance.revision, whole.revision);
    assert_eq!(passed.provenance.pdk, session.technology()?.lock);

    session.save()?;
    assert!(matches!(Session::open(&project)?.run_drc(view), Err(Refusal::Unsupported { .. })));
    Ok(())
}

#[test]
fn layer_boolean_appends_one_undoable_transaction_and_persists() -> std::result::Result<(), Box<dyn std::error::Error>> {
    let scratch = Scratch::new()?;
    let (mut session, edit) = boolean_project(&scratch.0, false)?;
    let base = session.database()?.revision()?;
    let before = session.database()?.view(edit.view)?.clone();
    let events = session.subscribe()?;
    let origin = Origin::Script { name: "make ring".into() };
    let changes = session.apply_layer_boolean(edit, base, origin.clone())?;
    let after = session.database()?.view(edit.view)?.clone();
    let expected = [rect(0, 0, 6, 2), rect(0, 2, 2, 4), rect(4, 2, 6, 4), rect(0, 4, 6, 6)];
    assert_eq!(changes.created.len(), expected.len());
    assert_eq!(changes.revision, Revision(base.0 + 4));
    assert_eq!(changes.views, [edit.view]);
    assert_eq!(changes.cells, [before.cell]);
    assert_eq!(after.shapes.len(), before.shapes.len() + expected.len());
    for (id, shape) in &before.shapes {
        assert_eq!(after.shapes.get(id), Some(shape));
    }
    for (created, expected) in changes.created.iter().zip(expected) {
        let Created::Shape(id) = created else {
            return Err("expected a created rectangle".into());
        };
        let shape = after.shapes.get(id).ok_or("missing boolean rectangle")?;
        assert_eq!(shape.layer, edit.output);
        assert_eq!(shape.geometry, Geometry::Rect(expected));
        assert_eq!(shape.net, None);
    }
    let audit = session.audit_log()?;
    assert_eq!(audit.len(), 1);
    assert_eq!(audit[0].origin, origin);
    assert_eq!(audit[0].action, AuditAction::Commit);
    assert_eq!(events.try_recv()?, Event::Changed(changes));
    assert_eq!(events.try_recv()?, Event::ResultsStale { cells: vec![before.cell] });
    assert_eq!(events.try_recv(), Err(TryRecvError::Empty));

    let undone = session.undo()?.ok_or("missing boolean undo")?;
    assert_eq!(session.database()?.view(edit.view)?, &before);
    let undo_audit = session.audit_log()?;
    let events = session.subscribe()?;
    let no_result = LayerBooleanEdit { right: edit.left, operation: BooleanOp::Xor, ..edit };
    let empty = session.apply_layer_boolean(no_result, undone.revision, Origin::Person)?;
    assert_eq!(empty, ChangeSet { revision: undone.revision, ..ChangeSet::default() });
    assert_eq!(session.audit_log()?, undo_audit);
    assert_eq!(events.try_recv(), Err(TryRecvError::Empty));
    let redone = session.redo()?.ok_or("the empty result must preserve redo")?;
    assert_eq!(session.database()?.view(edit.view)?, &after);

    assert_eq!(session.save()?, redone.revision);
    assert_eq!(Session::open(&scratch.0)?.database()?, session.database()?);
    Ok(())
}

/// A few crossing wires can make very many rectangles, and each would become a shape.
#[test]
fn a_layer_boolean_of_too_many_rectangles_adds_nothing() -> std::result::Result<(), Box<dyn std::error::Error>> {
    let scratch = Scratch::new()?;
    let (mut session, edit) = boolean_project(&scratch.0, false)?;
    let before = session.database()?.clone();
    let base = before.revision()?;
    let refused = session.apply_layer_boolean_within(3, edit, base, Origin::Person);
    assert!(matches!(&refused, Err(Refusal::Unsupported { reason, .. }) if reason.contains("4 rectangles, more than the limit of 3")), "{refused:?}");
    assert_eq!(session.database()?, &before);
    assert!(session.audit_log()?.is_empty());
    assert_eq!(session.apply_layer_boolean_within(4, edit, base, Origin::Person)?.created.len(), 4);
    Ok(())
}

#[test]
fn layer_boolean_refusals_leave_the_session_intact() -> std::result::Result<(), Box<dyn std::error::Error>> {
    let scratch = Scratch::new()?;
    let (mut session, edit) = boolean_project(&scratch.0, true)?;
    let before = session.database()?.clone();
    let base = before.revision()?;
    let events = session.subscribe()?;
    let unsupported = LayerBooleanEdit { left: LayerId(4), ..edit };
    assert!(matches!(session.apply_layer_boolean(unsupported, Revision(0), Origin::Person), Err(Refusal::Conflict { .. })));
    assert!(matches!(session.apply_layer_boolean(unsupported, base, Origin::Person), Err(Refusal::Unsupported { .. })));
    let read_only = session.apply_layer_boolean(edit, base, Origin::Person);
    assert!(matches!(&read_only, Err(Refusal::Invalid { reason, .. }) if reason.contains("read-only")), "{read_only:?}");
    assert_eq!(session.database()?, &before);
    assert!(session.audit_log()?.is_empty());
    assert_eq!(session.undo()?, None);
    assert_eq!(session.redo()?, None);
    assert_eq!(events.try_recv(), Err(TryRecvError::Empty));
    Ok(())
}

#[test]
fn layout_spatial_index_uses_authored_bounds_and_keeps_its_revision() -> std::result::Result<(), Box<dyn std::error::Error>> {
    let scratch = Scratch::new()?;
    Session::create(&scratch.0, "Layout", None)?;
    let mut database = Database::new()?;
    let library = database.create_library("layout")?;
    let cell = database.create_cell(library, "top")?;
    let view = database.add_view(cell, ViewKind::Layout)?;
    let symbol = database.add_view(cell, ViewKind::Symbol)?;
    let child = database.create_cell(library, "child")?;
    let child_view = database.add_view(child, ViewKind::Layout)?;
    let layer = LayerId(1);
    database.insert_shape(child_view, layer, Geometry::Rect(rect(2, -2, 3, 0)))?;
    database.place_instance(view, child, "placed", Transform::default())?;
    let anchor = Point { x: -1, y: 3 };
    let label = database.insert_shape(view, layer, Geometry::Label { at: anchor, text: "input".to_owned() })?;
    let path = WirePath { points: vec![Point { x: 4, y: 0 }, Point { x: 8, y: 0 }], width: 4, end: PathEnd::HalfWidth };
    let wire = database.insert_shape(view, layer, Geometry::Path(path.clone()))?;
    let triangle = Polygon { points: vec![Point { x: -20, y: -20 }, Point { x: -10, y: -20 }, Point { x: -10, y: -10 }] };
    let polygon = database.insert_shape(view, layer, Geometry::Polygon(triangle))?;
    storage::save(&scratch.0, &database)?;

    let mut session = Session::open(&scratch.0)?;
    let snapshot = session.layout_spatial_index(view)?;
    assert_eq!(snapshot.view(), view);
    assert_eq!(snapshot.revision(), session.database()?.revision()?);
    assert_eq!(snapshot.query(&rect(2, -2, 2, -2))?, [wire]);
    assert_eq!(snapshot.query(&Rect::from_corners(anchor, anchor))?, [label]);
    assert_eq!(snapshot.query(&rect(-20, -10, -20, -10))?, [polygon]);
    assert_eq!(snapshot.nearest(Point { x: 1, y: 0 }, 2)?, [wire, label]);
    assert!(matches!(session.layout_spatial_index(symbol), Err(Refusal::Invalid { .. })));

    let touched = rect(1, -3, 2, -2);
    let change = session.execute(transaction(snapshot.revision(), vec![Command::AddShape { view, layer, geometry: Geometry::Rect(touched) }]))?;
    let [Created::Shape(added)] = change.created.as_slice() else {
        return Err("expected a created rectangle".into());
    };
    let edited = session.layout_spatial_index(view)?;
    assert_eq!(edited.revision(), change.revision);
    assert_eq!(edited.query(&touched)?, [wire, *added]);
    assert_eq!(snapshot.query(&touched)?, [wire]);

    let undo = session.undo()?.ok_or("missing shape undo")?;
    let undone = session.layout_spatial_index(view)?;
    assert_eq!(undone.revision(), undo.revision);
    assert_eq!(undone.query(&touched)?, [wire]);
    assert_eq!(edited.query(&touched)?, [wire, *added]);

    let round = WirePath { end: PathEnd::Round, ..path };
    session.execute(transaction(undo.revision, vec![Command::AddShape { view, layer, geometry: Geometry::Path(round) }]))?;
    assert!(matches!(session.layout_spatial_index(view), Err(Refusal::Unsupported { .. })));
    Ok(())
}

#[test]
fn hierarchical_viewport_snapshots_follow_session_revisions_and_keep_prior_hits() -> std::result::Result<(), Box<dyn std::error::Error>> {
    let scratch = Scratch::new()?;
    Session::create(&scratch.0, "Viewport", None)?;
    let mut database = Database::new()?;
    let library = database.create_library("layout")?;
    let top = database.create_cell(library, "top")?;
    let view = database.add_view(top, ViewKind::Layout)?;
    let leaf = database.create_cell(library, "leaf")?;
    let leaf_view = database.add_view(leaf, ViewKind::Layout)?;
    let layer = LayerId(3);
    let shape = database.insert_shape(leaf_view, layer, Geometry::Rect(rect(0, 0, 4, 7)))?;
    let array = ArraySpec { columns: 2, rows: 1, column_pitch: Point { x: 30, y: 0 }, row_pitch: Point::default() };
    let transform = Transform { mirror_x: true, rotation: Rotation::R90, offset: Point { x: 14, y: -8 } };
    let instance = database.place_array_instance(view, leaf, "repeated", transform, array)?;
    storage::save(&scratch.0, &database)?;

    let mut session = Session::open(&scratch.0)?;
    let snapshot = session.layout_hierarchy_spatial_index(view)?;
    assert_eq!(snapshot.view(), view);
    assert_eq!(snapshot.revision(), session.database()?.revision()?);
    let initial = rect(15, -8, 17, -7);
    let expected =
        [PlacedShapeBounds { view: leaf_view, shape, layer, path: vec![PathStep { instance, column: 0, row: 0 }], clipped_bounds: initial }];
    assert_eq!(snapshot.query(&initial)?, expected);

    let next = Transform { offset: Point { x: 60, y: -8 }, ..transform };
    let moved = session.execute(transaction(snapshot.revision(), vec![Command::MoveInstance { view, instance, transform: next }]))?;
    let edited = session.layout_hierarchy_spatial_index(view)?;
    assert_eq!(edited.revision(), moved.revision);
    assert!(edited.query(&initial)?.is_empty());
    let new_bounds = rect(61, -8, 63, -7);
    assert_eq!(edited.query(&new_bounds)?, [PlacedShapeBounds { clipped_bounds: new_bounds, ..expected[0].clone() }]);
    assert_eq!(snapshot.query(&initial)?, expected);

    let undo = session.undo()?.ok_or("missing array move undo")?;
    assert_eq!(session.layout_hierarchy_spatial_index(view)?.query(&initial)?, expected);
    assert_eq!(session.save()?, undo.revision);
    let reopened = Session::open(&scratch.0)?.layout_hierarchy_spatial_index(view)?;
    assert_eq!(reopened.revision(), undo.revision);
    assert_eq!(reopened.query(&initial)?, expected);
    assert!(edited.query(&initial)?.is_empty());
    Ok(())
}

fn gds_import_fixture() -> Result<(Vec<u8>, BTreeMap<GdsLayer, LayerId>)> {
    let mut source = Database::new()?;
    let library = source.create_library("source")?;
    let top = source.create_cell(library, "AMP")?;
    let leaf = source.create_cell(library, "DEVICE")?;
    let top_view = source.add_view(top, ViewKind::Layout)?;
    let leaf_view = source.add_view(leaf, ViewKind::Layout)?;
    let layer = LayerId(3);
    let pair = GdsLayer { layer: 5, datatype: 2 };
    source.insert_shape(leaf_view, layer, Geometry::Rect(rect(0, 0, 5, 7)))?;
    let array = ArraySpec { columns: 2, rows: 2, column_pitch: Point { x: -12, y: 0 }, row_pitch: Point { x: 0, y: 20 } };
    source.place_array_instance(top_view, leaf, "array", Transform::default(), array)?;
    let options = GdsOptions {
        library_name: "SOURCE".into(),
        top_cells: vec![top],
        db_units_per_user_unit: 1000,
        layer_map: BTreeMap::from([(layer, pair)]),
        limits: GdsLimits::Release6,
    };
    Ok((encode_gds(&source, &options)?, BTreeMap::from([(pair, LayerId(17))])))
}

#[test]
fn gds_import_publishes_one_undoable_edit_with_rebased_instances() -> std::result::Result<(), Box<dyn std::error::Error>> {
    let scratch = Scratch::new()?;
    let mut session = Session::create(&scratch.0, "Import", None)?;
    let libraries = session.execute(transaction(Revision(0), vec![create_library("untouched"), create_library("analog")]))?;
    let [Created::Library(_), Created::Library(library)] = libraries.created[..] else {
        return Err("expected two libraries".into());
    };
    let (stream, layer_map) = gds_import_fixture()?;
    let events = session.subscribe()?;
    let audit_before = session.audit_log()?.len();
    let import = session.import_gds("analog", stream.as_slice(), &layer_map, libraries.revision, Origin::Person)?;
    assert_eq!((import.warnings, import.not_kept), (vec![], vec![]));
    let changes = import.changes;
    let database = session.database()?;
    let top = database.find_cell(library, "AMP")?;
    let leaf = database.find_cell(library, "DEVICE")?;
    let top_view = database.find_view(top, ViewKind::Layout)?.ok_or("missing top layout")?;
    let leaf_view = database.find_view(leaf, ViewKind::Layout)?.ok_or("missing leaf layout")?;
    assert_eq!(changes.cells, [leaf, top]);
    assert_eq!(changes.views, [leaf_view, top_view]);
    let instance = database.view(top_view)?.instances.values().next().ok_or("missing array")?;
    assert_eq!(instance.master, leaf);
    assert_eq!(instance.array.ok_or("missing array pitch")?.column_pitch.x, -12);
    let flat = database.flatten(top_view)?;
    assert_eq!(flat.len(), 4);
    assert!(flat.iter().all(|placed| placed.shape.layer == LayerId(17)));
    assert_eq!(session.audit_log()?.len(), audit_before + 1);
    assert_eq!(events.try_recv()?, Event::Changed(changes.clone()));
    assert_eq!(events.try_recv()?, Event::ResultsStale { cells: changes.cells });
    assert_eq!(events.try_recv(), Err(TryRecvError::Empty));
    session.undo()?.ok_or("import should be undoable")?;
    assert!(session.database()?.find_cell(library, "DEVICE").is_err());
    assert!(session.database()?.find_cell(library, "AMP").is_err());
    session.redo()?.ok_or("import should be redoable")?;
    assert_eq!(session.database()?.flatten(top_view)?, flat);
    session.save()?;
    assert_eq!(Session::open(&scratch.0)?.database()?, session.database()?);
    Ok(())
}

#[test]
fn gds_import_reports_what_it_did_not_keep_and_exports_the_rest() -> std::result::Result<(), Box<dyn std::error::Error>> {
    let scratch = Scratch::new()?;
    let mut session = Session::create(&scratch.0, "Import", None)?;
    let changes = session.execute(transaction(Revision(0), vec![create_library("analog")]))?;
    let (mut stream, _) = gds_import_fixture()?;
    // Put a label with a PRESENTATION and a property before the ENDSTR and ENDLIB of the last cell.
    stream.truncate(stream.len() - 8);
    let property_owner = stream.len();
    let records: [(u16, &[u8]); 9] = [
        (0x0c00, &[]),
        (0x0d02, &[0, 5]),
        (0x1602, &[0, 9]),
        (0x1701, &[0, 5]),
        (0x1003, &[0, 0, 0, 1, 0, 0, 0, 2]),
        (0x1906, b"bias"),
        (0x2b02, &[0, 1]),
        (0x2c06, b"NC"),
        (0x1100, &[]),
    ];
    for (code, payload) in records.into_iter().chain([(0x0700, &[][..]), (0x0400, &[])]) {
        stream.extend_from_slice(&(payload.len() as u16 + 4).to_be_bytes());
        stream.extend_from_slice(&code.to_be_bytes());
        stream.extend_from_slice(payload);
    }
    let layer_map = BTreeMap::from([(GdsLayer { layer: 5, datatype: 2 }, LayerId(17)), (GdsLayer { layer: 5, datatype: 9 }, LayerId(18))]);
    let import = session.import_gds("analog", stream.as_slice(), &layer_map, changes.revision, Origin::Person)?;
    let not_kept = |record: &str, offset: usize| UnsupportedRecord {
        format: "GDSII",
        record: record.into(),
        count: 1,
        location: format!("at byte {offset} in structure \"AMP\""),
        preserved: false,
    };
    // The label's PRESENTATION follows 16 bytes. Its property follows 6 + 12 + 8 more.
    let expected = [not_kept("PRESENTATION on TEXT", property_owner + 16), not_kept("PROPATTR and PROPVALUE on TEXT", property_owner + 42)];
    assert_eq!(import.not_kept, expected);
    assert!(import.warnings.is_empty());

    let view = session.find_layout("analog", "AMP")?;
    let label = Geometry::Label { at: Point { x: 1, y: 2 }, text: "bias".into() };
    assert!(session.database()?.view(view)?.shapes.values().any(|shape| shape.layer == LayerId(18) && shape.geometry == label));
    let outgoing = layer_map.iter().map(|(&gds, &native)| (native, gds)).collect();
    let exported = session.export_gds("analog", "AMP", "SOURCE", outgoing, GdsLimits::default())?;
    assert_eq!(exported.len(), stream.len() - 6 - 12, "only the PRESENTATION and the property are missing");
    Ok(())
}

#[test]
fn gds_import_splits_a_sloped_ring_in_a_padded_file() -> std::result::Result<(), Box<dyn std::error::Error>> {
    let scratch = Scratch::new()?;
    let mut session = Session::create(&scratch.0, "Import", None)?;
    let changes = session.execute(transaction(Revision(0), vec![create_library("analog"), create_library("again")]))?;
    let (mut stream, layer_map) = gds_import_fixture()?;
    // Put a triangle with a triangular hole before the ENDSTR and ENDLIB of the last cell, in one boundary
    // with a cut line from the top. Then fill the last block.
    stream.truncate(stream.len() - 8);
    let ring_at = stream.len();
    let points = [(0i32, 0i32), (30, 0), (15, 30), (15, 20), (20, 10), (10, 10), (15, 20), (15, 30), (0, 0)];
    let xy: Vec<u8> = points.iter().flat_map(|&(x, y)| [x.to_be_bytes(), y.to_be_bytes()].concat()).collect();
    let records: [(u16, &[u8]); 7] =
        [(0x0800, &[]), (0x0d02, &[0, 5]), (0x0e02, &[0, 2]), (0x1003, &xy), (0x1100, &[]), (0x0700, &[]), (0x0400, &[])];
    for (code, payload) in records {
        stream.extend_from_slice(&(payload.len() as u16 + 4).to_be_bytes());
        stream.extend_from_slice(&code.to_be_bytes());
        stream.extend_from_slice(payload);
    }
    stream.resize(stream.len().next_multiple_of(2048), 0);

    let import = session.import_gds("analog", stream.as_slice(), &layer_map, changes.revision, Origin::Person)?;
    assert!(import.not_kept.is_empty());
    let warning = "BOUNDARY elements with sloped edges that touch themselves and became simple polygons, with the same area: 1";
    assert_eq!(import.warnings, [format!("{warning}, first at byte {ring_at} in structure \"AMP\"")]);
    let shapes = |session: &Session, library: &str| -> Result<Vec<Geometry>> {
        let view = session.find_layout(library, "AMP")?;
        Ok(session.database()?.view(view)?.shapes.values().map(|shape| shape.geometry.clone()).collect())
    };
    let polygon = |points: &[(i64, i64)]| Geometry::Polygon(Polygon { points: points.iter().map(|&(x, y)| Point { x, y }).collect() });
    let expected = [polygon(&[(0, 0), (30, 0), (20, 10), (10, 10), (15, 20), (15, 30)]), polygon(&[(30, 0), (15, 30), (15, 20), (20, 10)])];
    assert_eq!(shapes(&session, "analog")?, expected);

    // Exported and imported again, the shapes are the same, and there is nothing left to report.
    let outgoing = layer_map.iter().map(|(&gds, &native)| (native, gds)).collect();
    let exported = session.export_gds("analog", "AMP", "SOURCE", outgoing, GdsLimits::default())?;
    let again = session.import_gds("again", exported.as_slice(), &layer_map, import.changes.revision, Origin::Person)?;
    assert_eq!((again.warnings, again.not_kept), (vec![], vec![]));
    assert_eq!(shapes(&session, "again")?, expected);

    session.undo()?.ok_or("import should be undoable")?;
    session.undo()?.ok_or("import should be undoable")?;
    assert!(session.find_layout("analog", "AMP").is_err());
    Ok(())
}

struct FailedGdsRead;

impl Read for FailedGdsRead {
    fn read(&mut self, _output: &mut [u8]) -> std::io::Result<usize> {
        Err(std::io::Error::other("test stream read error"))
    }
}

#[test]
fn gds_import_refusals_leave_history_events_and_project_unchanged() -> std::result::Result<(), Box<dyn std::error::Error>> {
    let scratch = Scratch::new()?;
    let mut session = Session::create(&scratch.0, "Import", None)?;
    let changes = session.execute(transaction(Revision(0), vec![create_library("analog")]))?;
    let [Created::Library(library)] = changes.created[..] else {
        return Err("expected a destination library".into());
    };
    let revision = session.execute(transaction(changes.revision, vec![Command::CreateCell { library, name: "AMP".into() }]))?.revision;
    session.save()?;
    let (stream, layer_map) = gds_import_fixture()?;
    let before = session.database()?.clone();
    let audit = session.audit_log()?;
    let events = session.subscribe()?;
    let mut import = |stream: &mut dyn Read, base| session.import_gds("analog", stream, &layer_map, base, Origin::Person);
    assert!(matches!(import(&mut FailedGdsRead, Revision(0)), Err(Refusal::Conflict { .. })));
    assert!(matches!(import(&mut FailedGdsRead, revision), Err(Refusal::Io { .. })));
    assert!(matches!(import(&mut &stream[..stream.len() - 1], revision), Err(Refusal::Invalid { .. })));
    assert!(matches!(import(&mut stream.as_slice(), revision), Err(Refusal::Invalid { reason, .. }) if reason.contains("AMP")));
    assert_eq!(session.database()?, &before);
    assert_eq!(Session::open(&scratch.0)?.database()?, &before);
    assert_eq!(session.audit_log()?, audit);
    assert_eq!(events.try_recv(), Err(TryRecvError::Empty));
    Ok(())
}

#[test]
fn a_successful_import_cannot_save_over_another_sessions_edit() -> std::result::Result<(), Box<dyn std::error::Error>> {
    let scratch = Scratch::new()?;
    let mut existing = Session::create(&scratch.0, "Import", None)?;
    existing.execute(transaction(Revision(0), vec![create_library("analog")]))?;
    let base = existing.save()?;
    let mut importing = Session::open(&scratch.0)?;
    let (stream, layer_map) = gds_import_fixture()?;
    importing.import_gds("analog", stream.as_slice(), &layer_map, base, Origin::Person)?;

    existing.execute(transaction(base, vec![create_library("later")]))?;
    existing.save()?;
    assert!(matches!(importing.save(), Err(Refusal::Conflict { .. })));
    assert_eq!(Session::open(&scratch.0)?.database()?, existing.database()?);
    assert!(importing.undo()?.is_some());
    Ok(())
}

/// Write the package that docs/pdk-package-format.md describes.
fn write_documented_pdk(dir: &Path) -> std::result::Result<(), Box<dyn std::error::Error>> {
    fs::create_dir_all(dir.join("models"))?;
    for (fence, comment) in [("```toml\n", "# "), ("```spice\n", "* ")] {
        for block in include_str!("../../../docs/pdk-package-format.md").split(fence).skip(1) {
            let text = block.split("```").next().ok_or("an open block")?;
            let name = text.lines().next().and_then(|line| line.strip_prefix(comment)).ok_or("a block without a file name")?;
            fs::write(dir.join(name), text)?;
        }
    }
    Ok(())
}

#[test]
fn a_session_says_what_drc_would_check_before_there_is_a_layout() -> std::result::Result<(), Box<dyn std::error::Error>> {
    let scratch = Scratch::new()?;
    let (package, project) = (scratch.0.join("package"), scratch.0.join("empty"));
    write_documented_pdk(&package)?;
    let session = Session::create(&project, "Empty", Some(&package))?;
    let coverage = session.drc_coverage()?;
    let [landing] = &coverage.unsupported[..] else { return Err(format!("{:?}", coverage.unsupported).into()) };
    assert_eq!((landing.rule_id.as_str(), landing.reason.as_str()), ("contact.landing", "Every contact lies on exactly one of active and gate"));
    assert_eq!(coverage.checked.len() + 1, session.technology()?.rules.len());
    let gate = Exemption { rule_id: "gate.active_space".into(), what: "area that layers 2 and 1 share is not judged".into() };
    let contact =
        Exemption { rule_id: "contact.in_active".into(), what: "a shape of layer 10 that shares no area with layer 1 is not judged".into() };
    assert_eq!((coverage.exempt.len(), &coverage.exempt[0], &coverage.exempt[3]), (11, &gate, &contact));

    // Without the package, both refuse for the same reason.
    let closed = Session::open(&project)?;
    let refused = closed.drc_coverage().unwrap_err();
    assert_eq!(closed.run_drc(ViewId(0)).unwrap_err(), refused);
    assert!(matches!(&refused, Refusal::Unsupported { reason, .. } if reason.contains("open the project with its installed PDK")), "{refused}");
    Ok(())
}

/// The devices of a CMOS inverter, from an empty project to a saved layout and a GDSII file.
#[test]
fn generated_transistors_become_cells_that_can_be_placed_saved_and_exported() -> std::result::Result<(), Box<dyn std::error::Error>> {
    let scratch = Scratch::new()?;
    let (package, project) = (scratch.0.join("package"), scratch.0.join("inverter"));
    write_documented_pdk(&package)?;
    let mut session = Session::create(&project, "Inverter", Some(&package))?;
    let library = session.execute(transaction(Revision(0), vec![create_library("analog")]))?;
    let [Created::Library(id)] = library.created[..] else { return Err("expected a library".into()) };

    let nmos = MosParams { device: "nmos_core".into(), finger_width: 300, length: 150, fingers: 2, multiplier: 1, bulk_contact: true };
    let pmos = MosParams { device: "pmos_low_vt".into(), ..nmos.clone() };
    let cells = [siliconcraft_pcell::nmos(session.technology()?, &nmos)?, siliconcraft_pcell::pmos(session.technology()?, &pmos)?];
    let [first, second] = &cells;
    let define = |name: &str, cell: &GeneratedCell| LayoutDefinition { name: name.into(), shapes: cell.shapes.clone(), placements: vec![] };
    let place = |name: &str, master, y| LayoutPlacement {
        name: name.into(),
        master,
        transform: Transform { offset: Point { x: 0, y }, ..Transform::default() },
        array: None,
    };

    // On its own in a transaction, the cell and its view come first, so a pin's shape is easy to find.
    let layouts = vec![define("NMOS", first)];
    let alone = session.execute(transaction(library.revision, vec![Command::AppendLayouts { library: id, layouts }]))?;
    let view = session.find_layout("analog", "NMOS")?;
    for island in first.pins.iter().flat_map(|pin| &pin.islands) {
        let Created::Shape(shape) = alone.created[2 + island.shape] else { return Err("expected a shape".into()) };
        let shape = &session.database()?.view(view)?.shapes.get(&shape).unwrap();
        assert_eq!((shape.layer, &shape.geometry), (island.layer, &Geometry::Rect(island.area)));
    }
    let undone = session.undo()?.ok_or("nothing to undo")?;

    let top = LayoutDefinition { name: "INV".into(), shapes: vec![], placements: vec![place("MN", 0, 0), place("MP", 1, 3000)] };
    let layouts = vec![define("NMOS", first), define("PMOS", second), top];
    session.execute(transaction(undone.revision, vec![Command::AppendLayouts { library: id, layouts }]))?;
    session.save()?;

    let reopened = Session::open_with_pdk(&project, &package)?;
    assert_eq!(reopened.database()?, session.database()?);
    for (name, cell) in ["NMOS", "PMOS"].into_iter().zip(&cells) {
        let view = reopened.database()?.view(reopened.find_layout("analog", name)?)?;
        let saved: Vec<_> = view.shapes.values().map(|shape| (shape.layer, shape.geometry.clone())).collect();
        assert_eq!(saved, cell.shapes, "{name}");
    }
    let view = reopened.find_layout("analog", "INV")?;
    assert_eq!(reopened.database()?.flatten(view)?.len(), first.shapes.len() + second.shapes.len());
    let report = reopened.run_drc(view)?;
    assert_eq!((report.status(), &report.violations[..]), (DrcStatus::PassedCoveredRules, &[][..]));
    assert_eq!(report.coverage, reopened.drc_coverage()?);
    let declared = reopened.technology()?.rules.iter().map(|rule| rule.id.as_str());
    assert!(report.coverage.checked.iter().map(String::as_str).eq(declared.filter(|&id| id != "contact.landing")));
    let layer_map: BTreeMap<_, _> = reopened.technology()?.layers.iter().map(|layer| (layer.id, layer.gds)).collect();
    assert!(!reopened.export_gds("analog", "INV", "INVERTER", layer_map, GdsLimits::default())?.is_empty());
    Ok(())
}
