use std::fs;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc::TryRecvError;

use siliconcraft_commands::{AuditAction, Command, Created};
use siliconcraft_database::ViewKind;

use super::*;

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
fn technology_locks_are_visible_and_loading_a_pdk_is_refused() -> std::result::Result<(), Box<dyn std::error::Error>> {
    let scratch = Scratch::new()?;
    let dir = scratch.0.join("amplifier");
    assert!(matches!(Session::create(&dir, "Amplifier", Some(&scratch.0)), Err(Refusal::Unsupported { .. })));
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
