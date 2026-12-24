//! File operations that Windows denies, for a moment or for good.

use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet};
use std::rc::Rc;
use std::time::Duration;

use super::*;
use crate::export::publish_export_with;
use crate::retry::{Event, Fault, LIMIT};

const CODES: [i32; 3] = [5, 32, 33];

/// One kind of operation on one path. Reserved folders are named after the process and a counter, which
/// are left out.
pub(super) type Operation = (Step, String);

#[derive(Default)]
pub(super) struct Log {
    /// The operations tried, in order.
    tried: Vec<Operation>,
    /// The paths of the tries that a fault hit.
    faulted: Vec<PathBuf>,
    waited: Duration,
}

impl Log {
    pub(super) fn tried(&self) -> &[Operation] {
        &self.tried
    }
}

fn operation(step: Step, path: &Path) -> Operation {
    let names = path.iter().rev().take(3).map(|name| {
        let name = name.to_string_lossy();
        if name.starts_with(".siliconcraft-") {
            name.trim_end_matches(|c: char| c.is_ascii_digit() || c == '-').to_string()
        } else {
            name.into_owned()
        }
    });
    // Drop the names above the project folder, which every test creates as `Scratch`.
    let names: Vec<String> = names.take_while(|name| !name.starts_with("siliconcraft-storage-test")).collect();
    (step, names.into_iter().rev().collect::<Vec<_>>().join("/"))
}

/// Patience under the rules of Windows. `fault` decides about each try. `on_wait` replaces the waits that
/// follow a fault; a denial that is not the test's own gets a real wait. One wait follows all the denials of
/// a step with many files.
pub(super) fn rehearse(
    mut fault: impl FnMut(&Operation, &Path) -> Fault + 'static,
    mut on_wait: impl FnMut(Duration) + 'static,
) -> (Patience, Rc<RefCell<Log>>) {
    let log = Rc::new(RefCell::new(Log::default()));
    let shared = Rc::clone(&log);
    let (mut faulted, mut waited) = (false, false);
    let patience = Patience::rehearsed(true, move |event| match event {
        Event::Try(step, path) => {
            let operation = operation(step, path);
            let fault = fault(&operation, path);
            faulted = fault != Fault::None || (faulted && !waited);
            waited = false;
            let mut log = shared.borrow_mut();
            log.tried.push(operation);
            if fault != Fault::None {
                log.faulted.push(path.to_path_buf());
            }
            fault
        }
        Event::Wait(wait) => {
            shared.borrow_mut().waited += wait;
            waited = true;
            if faulted {
                on_wait(wait);
            } else {
                thread::sleep(wait);
            }
            Fault::None
        }
    });
    (patience, log)
}

/// Fault the first try of every operation that `applies`.
fn fault_first_tries(fault: impl Fn(i32) -> Fault + 'static, applies: impl Fn(&Operation) -> bool + 'static) -> (Patience, Rc<RefCell<Log>>) {
    let mut seen = BTreeSet::new();
    rehearse(
        move |operation, _| {
            let first = applies(operation) && seen.insert((format!("{:?}", operation.0), operation.1.clone()));
            if first { fault(CODES[seen.len() % CODES.len()]) } else { Fault::None }
        },
        |_| {},
    )
}

/// A design and a later version of it that changes, adds and removes documents.
pub(super) fn versions() -> Result<(Database, Database)> {
    let mut old = Database::new()?;
    old.create_library("kept")?;
    old.create_library("removed")?;
    let mut parts = old.to_parts();
    parts.libraries.retain(|library| library.name != "removed");
    let mut new = Database::from_parts(parts)?;
    new.create_library("added")?;
    Ok((old, new))
}

/// A project folder holding the design and a technology lock, written directly because flushing every
/// file would take most of the time of these tests.
pub(super) fn project(database: &Database) -> Result<Scratch> {
    let dir = Scratch::new();
    fs::create_dir_all(dir.path().join("libraries")).map_err(|e| folder::io_error("test", dir.path(), e))?;
    let toml = |text: std::result::Result<String, toml::ser::Error>| text.map_err(|e| Refusal::invalid("test", e.to_string()));
    write(&dir.path().join(PROJECT_FILE), &toml(toml::to_string(&manifest()))?)?;
    write(&dir.path().join(TECHNOLOGY_LOCK), &toml(toml::to_string(&technology()))?)?;
    for (path, bytes) in texts(database)? {
        fs::write(dir.path().join(&path), bytes).map_err(|e| folder::io_error("test", Path::new(&path), e))?;
    }
    Ok(dir)
}

fn save_through(dir: &Scratch, database: &Database, patience: &mut Patience) -> Result<Revision> {
    save_with(dir.path(), None, database, patience, &|_| Ok(()))
}

/// Everything in the project folder whose name is reserved for a save or a creation.
pub(super) fn leftovers(dir: &Path) -> Vec<String> {
    let reserved = |name: &str| name.starts_with(".siliconcraft-") || name.ends_with(folder::TEMP_SUFFIX);
    let mut found = Vec::new();
    for dir in [dir.to_path_buf(), dir.join("libraries")] {
        found.extend(fs::read_dir(dir).into_iter().flatten().flatten().map(|entry| entry.file_name().to_string_lossy().into_owned()));
    }
    found.retain(|name| reserved(name));
    found
}

pub(super) fn reason(result: Result<impl std::fmt::Debug>) -> String {
    match result {
        Err(Refusal::Io { reason, .. }) => reason,
        other => panic!("not a file error: {other:?}"),
    }
}

#[test]
fn a_save_survives_a_brief_denial_of_every_operation() -> Result<()> {
    let (old, new) = versions()?;
    let expected = snapshot(project(&new)?.path());
    // A folder that a denied try did create is left alone, because it could belong to another program.
    let not_reserving = |operation: &Operation| operation.0 != Step::Reserve;
    let faults = [fault_first_tries(Fault::Denied, |_| true), fault_first_tries(Fault::TookEffect, not_reserving)];
    for (mut patience, log) in faults {
        let dir = project(&old)?;
        assert_eq!(save_through(&dir, &new, &mut patience)?, new.revision()?);
        assert_eq!(snapshot(dir.path()), expected);
        assert_eq!(leftovers(dir.path()), Vec::<String>::new());
        let log = log.borrow();
        for step in [Step::Read, Step::CreateFolders, Step::Write, Step::Rename, Step::Remove, Step::Discard] {
            assert!(log.tried.iter().any(|(tried, _)| *tried == step), "{step:?} was not tried");
        }
        assert!(log.waited < LIMIT);
    }
    Ok(())
}

/// The file operations that a call hands to its [`Patience`]: the sorted paths of each kind of step. The
/// project folder itself is ".".
fn handed_over(call: impl FnOnce(&mut Patience) -> Result<()>) -> Result<Vec<String>> {
    let (mut patience, log) = rehearse(|_, _| Fault::None, |_| {});
    call(&mut patience)?;
    let mut paths: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for (step, path) in &log.borrow().tried {
        paths.entry(format!("{step:?}")).or_default().push(if path.is_empty() { ".".into() } else { path.clone() });
    }
    paths.values_mut().for_each(|paths| paths.sort());
    Ok(paths.into_iter().map(|(step, paths)| format!("{step}: {}", paths.join(" "))).collect())
}

/// The other tests deny only what is handed over, so they cannot see an operation that runs outside.
#[test]
fn every_file_operation_of_a_call_can_be_repeated() -> Result<()> {
    let (old, new) = versions()?;
    let dir = project(&old)?;
    assert_eq!(
        handed_over(|patience| save_through(&dir, &new, patience).map(drop))?,
        [
            "CreateFolders: libraries",
            "Discard: .siliconcraft-save-retired libraries/L2.json.siliconcraft-tmp",
            "Read: . .siliconcraft-save .siliconcraft-save-retired design.json design.json design.json.siliconcraft-tmp layouts libraries \
             libraries libraries/L1.json libraries/L2.json libraries/L2.json libraries/L3.json libraries/L3.json.siliconcraft-tmp \
             project.toml project.toml schematics views",
            "Remove: libraries/L2.json",
            "Rename: .siliconcraft-save .siliconcraft-save-retired design.json libraries/L3.json",
            "Reserve: .siliconcraft-stage",
            "Write: .siliconcraft-stage/changes.json .siliconcraft-stage/journal.json design.json.siliconcraft-tmp \
             libraries/L2.json.siliconcraft-tmp libraries/L3.json.siliconcraft-tmp",
        ]
    );
    let load = |patience: &mut Patience| load_project(dir.path(), patience).and_then(|_| read_technology_lock("test", dir.path(), patience));
    assert_eq!(
        handed_over(|patience| load(patience).map(drop))?,
        ["Read: .siliconcraft-save design.json layouts libraries libraries/L1.json libraries/L3.json project.toml project.toml schematics \
          technology.lock views"]
    );
    let created = Scratch::new();
    assert_eq!(
        handed_over(|patience| create_project("test", created.path(), &manifest(), Some(&technology()), patience))?,
        [
            "CreateFolders: .",
            "Discard: .siliconcraft-save-retired technology.lock.siliconcraft-tmp",
            "Read: . .siliconcraft-save-retired design.json design.json.siliconcraft-tmp",
            "Rename: .siliconcraft-save .siliconcraft-save-retired design.json project.toml technology.lock",
            "Reserve: .siliconcraft-create .siliconcraft-stage",
            "Write: .gitattributes .siliconcraft-create .siliconcraft-stage/changes.json .siliconcraft-stage/journal.json \
             design.json.siliconcraft-tmp technology.lock.siliconcraft-tmp",
        ]
    );
    let destination = created.path().join("chip.gds");
    assert_eq!(
        handed_over(|patience| publish_export_with(dir.path(), &destination, b"layout", patience))?,
        [
            "Discard: .siliconcraft-export .siliconcraft-export/output",
            "Link: chip.gds",
            "Read: . .",
            "Reserve: .siliconcraft-export",
            "Write: .siliconcraft-export/output",
        ]
    );
    Ok(())
}

#[test]
fn a_failed_call_repeats_its_cleanup() -> Result<()> {
    let (old, new) = versions()?;
    // The removal of a failed save's staging folder and of a failed creation's reservation is denied once.
    let cleanup = |operation: &Operation| operation.0 == Step::Discard;
    let dir = project(&old)?;
    let (mut patience, log) = fault_first_tries(Fault::Denied, cleanup);
    assert!(save_with(dir.path(), None, &new, &mut patience, &crash_at("prepared")).is_err());
    // Three siblings, one of them for the removed document, and the staging folder.
    assert_eq!((leftovers(dir.path()), log.borrow().faulted.len()), (Vec::new(), 4));

    let dir = Scratch::new();
    fs::create_dir(dir.path()).map_err(|e| folder::io_error("test", dir.path(), e))?;
    write(&dir.path().join("README.md"), "existing notes")?;
    let (mut patience, log) = fault_first_tries(Fault::Denied, cleanup);
    assert!(create_project("test", dir.path(), &manifest(), None, &mut patience).is_err());
    assert_eq!((leftovers(dir.path()), log.borrow().faulted.len()), (Vec::new(), 1));
    Ok(())
}

#[test]
fn a_technology_lock_without_the_new_text_is_not_taken_for_a_finished_write() -> Result<()> {
    let dir = project(&versions()?.0)?;
    let second = PdkLock { version: "2026.2".into(), ..technology() };
    // The rename has no effect, and a cleaner removes the temporary file during the wait.
    let temporary = folder::temporary_path(&dir.path().join(TECHNOLOGY_LOCK));
    let (mut patience, _) = rehearse(
        |operation, _| if *operation == (Step::Rename, TECHNOLOGY_LOCK.to_string()) { Fault::Denied(5) } else { Fault::None },
        move |_| drop(fs::remove_file(&temporary)),
    );
    assert!(matches!(write_lock_with(dir.path(), &second, &mut patience), Err(Refusal::Io { .. })));
    assert_eq!(read_lock(dir.path())?, technology());
    Ok(())
}

#[test]
fn a_reserved_folder_that_a_denied_try_created_is_not_taken_over() -> Result<()> {
    let (old, new) = versions()?;
    let expected = snapshot(project(&new)?.path());
    let dir = project(&old)?;
    let (mut patience, _) = fault_first_tries(Fault::TookEffect, |operation| *operation == (Step::Reserve, ".siliconcraft-stage".to_string()));
    assert_eq!(save_through(&dir, &new, &mut patience)?, new.revision()?);
    assert_eq!(snapshot(dir.path()), expected);
    // It stays behind empty, because it could be another program's.
    let left = leftovers(dir.path());
    assert!(matches!(&left[..], [name] if name.starts_with(folder::STAGE_PREFIX)), "{left:?}");
    Ok(())
}

#[test]
fn one_operation_that_took_effect_is_not_done_twice() -> Result<()> {
    let (old, new) = versions()?;
    let expected = snapshot(project(&new)?.path());
    // The operations that change something shared, each hit alone, so that nothing waited before them.
    let operations = [
        (Step::Rename, ".siliconcraft-save"),
        (Step::Rename, "design.json"),
        (Step::Remove, "libraries/L2.json"),
        (Step::Rename, "libraries/L3.json"),
        (Step::Rename, ".siliconcraft-save-retired"),
        (Step::Discard, ".siliconcraft-save-retired"),
    ];
    for (step, path) in operations {
        let dir = project(&old)?;
        let (mut patience, log) = fault_first_tries(Fault::TookEffect, move |operation| *operation == (step, path.to_string()));
        assert_eq!(save_through(&dir, &new, &mut patience)?, new.revision()?, "{step:?} {path}");
        assert_eq!(snapshot(dir.path()), expected);
        assert_eq!(leftovers(dir.path()), Vec::<String>::new());
        assert_eq!(log.borrow().faulted.len(), 1, "{step:?} {path}: {:?}", log.borrow().tried);
        let tries = log.borrow().tried.iter().filter(|operation| **operation == (step, path.to_string())).count();
        // Discarding what is gone is harmless. Nothing else runs again after it took effect.
        assert_eq!(tries, if step == Step::Discard { 2 } else { 1 }, "{step:?} {path}");
    }
    Ok(())
}

#[test]
fn a_lasting_denial_fails_within_the_limit_with_the_first_error() -> Result<()> {
    let (old, new) = versions()?;
    let expected = snapshot(project(&new)?.path());
    // Whether the save has been committed before the operation.
    let operations = [
        (Step::Read, "project.toml", false),
        (Step::Read, "design.json", false),
        (Step::Reserve, ".siliconcraft-stage", false),
        (Step::Write, "design.json.siliconcraft-tmp", false),
        (Step::Read, "design.json.siliconcraft-tmp", false),
        (Step::Write, ".siliconcraft-stage/changes.json", false),
        (Step::Write, ".siliconcraft-stage/journal.json", false),
        (Step::Rename, ".siliconcraft-save", false),
        (Step::Rename, "design.json", true),
        (Step::Remove, "libraries/L2.json", true),
        (Step::CreateFolders, "libraries", false),
        (Step::Rename, ".siliconcraft-save-retired", true),
    ];
    for (step, path, committed) in operations {
        let dir = project(&old)?;
        let mut tries = 0;
        let (mut patience, log) = rehearse(
            move |operation, _| {
                if *operation != (step, path.to_string()) {
                    return Fault::None;
                }
                tries += 1;
                Fault::Denied(if tries == 1 { 5 } else { 32 })
            },
            |_| {},
        );
        let failed = save_through(&dir, &new, &mut patience);
        let log = log.borrow();
        // The message of a single try, and what the project folder then holds.
        let (blocked, denied) = (&log.faulted[0], std::io::Error::from_raw_os_error(5));
        let expected_reason = if committed {
            let outcome = "the design is saved all the same, but the save is not finished. To finish it, save again or open the project.";
            format!("{}: {denied}; {outcome}", blocked.display())
        } else {
            nothing_saved(blocked, denied)
        };
        assert_eq!(failed, Err(Refusal::io("storage::save", expected_reason)));
        assert_eq!(log.waited, LIMIT, "{step:?} {path}");

        let (_, loaded) = load(dir.path())?;
        assert_eq!(&loaded, if committed { &new } else { &old }, "{step:?} {path}");
        save(dir.path(), &new)?;
        assert_eq!(snapshot(dir.path()), expected);
    }
    Ok(())
}

#[test]
fn leftovers_that_cannot_be_removed_do_not_fail_a_save() -> Result<()> {
    let (old, new) = versions()?;
    let dir = project(&old)?;
    // 145: the folder is not empty, because Windows still lists a removed file that someone has open.
    let (mut patience, log) = rehearse(
        |(step, path), _| if *step == Step::Discard && path == ".siliconcraft-save-retired" { Fault::Denied(145) } else { Fault::None },
        |_| {},
    );
    assert_eq!(save_through(&dir, &new, &mut patience)?, new.revision()?);
    // Cleaning up keeps half of the waiting for other steps.
    let waited = log.borrow().waited;
    assert!(waited >= LIMIT / 2 && waited < LIMIT, "{waited:?}");
    assert_eq!(load(dir.path())?.1, new);
    Ok(())
}

#[test]
fn cleanup_that_stays_denied_leaves_waiting_time_for_the_steps_after_it() -> Result<()> {
    let dir = Scratch::new();
    // Publishing the empty design leaves a journal that cannot be removed. The manifest follows, and is
    // denied once.
    let mut denied = false;
    let (mut patience, log) = rehearse(
        move |(step, path), _| match (step, path.as_str()) {
            (Step::Discard, ".siliconcraft-save-retired") => Fault::Denied(32),
            (Step::Rename, PROJECT_FILE) if !std::mem::replace(&mut denied, true) => Fault::Denied(5),
            _ => Fault::None,
        },
        |_| {},
    );
    create_project("test", dir.path(), &manifest(), None, &mut patience)?;
    assert!(log.borrow().waited < LIMIT);
    assert_eq!(load(dir.path())?.1, Database::new()?);
    Ok(())
}

#[test]
fn a_document_changed_during_a_wait_is_not_overwritten() -> Result<()> {
    let (old, new) = versions()?;
    // The document whose publication is denied once, and which another program writes meanwhile. A removal must
    // not take a foreign document away either.
    let cases = [(Step::Rename, "design.json"), (Step::Remove, "libraries/L2.json"), (Step::Rename, "libraries/L3.json")];
    // The save publishes its documents, or the next load does so after a crash. The load also waits while it
    // finds out what is left to do.
    let phases = [(false, None), (true, None), (true, Some((Step::Read, "libraries/L3.json.siliconcraft-tmp")))];
    for (step, changed) in cases {
        for (recovers, denied) in phases {
            let dir = project(&old)?;
            if recovers {
                assert!(save_with(dir.path(), None, &new, &mut Patience::new(), &crash_at("committed")).is_err());
            }
            let target = dir.path().join(changed);
            let foreign = target.clone();
            let (denied_step, denied) = denied.unwrap_or((step, changed));
            let mut left = 1;
            let (mut patience, _) = rehearse(
                move |operation, _| {
                    if left == 0 || *operation != (denied_step, denied.to_string()) {
                        return Fault::None;
                    }
                    left -= 1;
                    Fault::Denied(32)
                },
                move |_| write(&foreign, "written by another program").unwrap(),
            );
            let result = if recovers { load_project(dir.path(), &mut patience).map(drop) } else { save_through(&dir, &new, &mut patience).map(drop) };
            assert!(matches!(&result, Err(Refusal::Conflict { reason, .. }) if reason.contains(changed)), "{denied} {changed}: {result:?}");
            assert_eq!(fs::read_to_string(&target).ok().as_deref(), Some("written by another program"));
            assert!(dir.path().join(JOURNAL_DIR).exists(), "the journal is kept for a person to look at");
            assert!(matches!(load(dir.path()), Err(Refusal::Conflict { .. })));
        }
    }
    Ok(())
}

#[test]
fn a_design_replaced_before_the_journal_is_published_stays_usable() -> Result<()> {
    let (old, new) = versions()?;
    let mut foreign = old.clone();
    foreign.create_library("foreign")?;
    // The denied operation, during which a sync client replaces the design. Nothing is published yet, so
    // no journal may stay behind that recovery can never finish.
    let operations = [
        (Step::Reserve, ".siliconcraft-stage"),
        (Step::Write, "design.json.siliconcraft-tmp"),
        (Step::Write, ".siliconcraft-stage/journal.json"),
        (Step::Read, "libraries/L3.json.siliconcraft-tmp"),
        (Step::Rename, JOURNAL_DIR),
    ];
    for (step, denied) in operations {
        let dir = project(&old)?;
        let root = dir.path().to_path_buf();
        let replacement = texts(&foreign)?;
        let mut left = 1;
        let (mut patience, _) = rehearse(
            move |operation, _| {
                if left == 0 || *operation != (step, denied.to_string()) {
                    return Fault::None;
                }
                left -= 1;
                Fault::Denied(32)
            },
            move |_| replacement.iter().for_each(|(path, bytes)| fs::write(root.join(path), bytes).unwrap()),
        );
        let result = save_through(&dir, &new, &mut patience);
        assert!(matches!(&result, Err(Refusal::Conflict { reason, .. }) if reason.contains("libraries/L3.json")), "{step:?} {denied}: {result:?}");
        assert_eq!(leftovers(dir.path()), Vec::<String>::new(), "{step:?} {denied}");
        assert_eq!(load(dir.path())?.1, foreign, "{step:?} {denied}");
    }

    // Both readings of the old design wait. The second one has already read design.json when it is replaced.
    let dir = project(&old)?;
    let target = dir.path().join("design.json");
    let (mut tries, mut waits) = (0, 0);
    let (mut patience, _) = rehearse(
        move |operation, _| {
            if *operation != (Step::Read, "libraries/L1.json".to_string()) {
                return Fault::None;
            }
            tries += 1;
            if tries % 2 == 1 { Fault::Denied(32) } else { Fault::None }
        },
        move |_| {
            waits += 1;
            if waits == 2 {
                write(&target, "written by another program").unwrap();
            }
        },
    );
    let result = save_through(&dir, &new, &mut patience);
    assert!(matches!(&result, Err(Refusal::Conflict { reason, .. }) if reason.contains("design.json")), "{result:?}");
    assert_eq!(leftovers(dir.path()), Vec::<String>::new());
    Ok(())
}

/// One document or the commit has to wait, and another program changes a document that has been checked by then.
#[test]
fn a_wait_for_one_file_makes_the_save_look_at_the_others_again() -> Result<()> {
    let (old, new) = versions()?;
    // Whether the denied try took effect, and so whether the save is committed.
    for (step, denied, took_effect) in
        [(Step::Read, "libraries/L3.json", false), (Step::Rename, JOURNAL_DIR, false), (Step::Rename, JOURNAL_DIR, true)]
    {
        let dir = project(&old)?;
        let target = dir.path().join("design.json");
        let foreign = target.clone();
        let mut left = 1;
        let (mut patience, _) = rehearse(
            move |operation, _| {
                if left == 0 || *operation != (step, denied.to_string()) {
                    return Fault::None;
                }
                left -= 1;
                if took_effect { Fault::TookEffect(32) } else { Fault::Denied(32) }
            },
            move |_| write(&foreign, "written by another program").unwrap(),
        );
        let result = save_through(&dir, &new, &mut patience);
        assert!(matches!(&result, Err(Refusal::Conflict { reason, .. }) if reason.contains("design.json")), "{step:?} {denied}: {result:?}");
        assert_eq!(fs::read_to_string(&target).ok().as_deref(), Some("written by another program"));
        assert_eq!(dir.path().join(JOURNAL_DIR).exists(), took_effect);
    }
    Ok(())
}

/// Reading the design a second time would double the time and hold a copy of it in memory.
#[test]
fn a_checked_save_reads_a_document_that_did_not_change_once() -> Result<()> {
    let dir = project(&versions()?.0)?;
    let (identity, base, _) = load_with_technology(dir.path())?;
    let mut next = base.clone();
    next.create_cell(base.libraries().next().unwrap().id, "cell")?;
    let (mut patience, log) = rehearse(|_, _| Fault::None, |_| {});
    save_with(dir.path(), Some((&identity, &mut knows(&base))), &next, &mut patience, &|_| Ok(()))?;
    let reads = |path: &str| log.borrow().tried.iter().filter(|(step, tried)| *step == Step::Read && tried == path).count();
    // The two that change are read again just before the commit.
    assert_eq!([reads("libraries/L2.json"), reads("libraries/L1.json"), reads("design.json")], [1, 2, 2]);
    Ok(())
}

#[test]
fn an_abandoned_temporary_file_that_stays_in_use_is_named_with_the_denial() -> Result<()> {
    let dir = project(&versions()?.0)?;
    let temporary = folder::temporary_path(&dir.path().join(TECHNOLOGY_LOCK));
    write(&temporary, "left by a terminated process")?;
    let (mut patience, _) = rehearse(|operation, _| if operation.0 == Step::Discard { Fault::Denied(32) } else { Fault::None }, |_| {});
    let failed = reason(write_lock_with(dir.path(), &technology(), &mut patience));
    assert_eq!(failed, format!("{}: {}", temporary.display(), std::io::Error::from_raw_os_error(32)));
    Ok(())
}

#[test]
fn a_document_that_already_holds_the_new_bytes_needs_no_rename() -> Result<()> {
    let (old, new) = versions()?;
    let dir = project(&old)?;
    // A sync client puts the same new bytes in place while the rename waits.
    let target = dir.path().join("design.json");
    let bytes = texts(&new)?.remove("design.json").unwrap();
    let (mut patience, log) = rehearse(
        |operation, _| if *operation == (Step::Rename, "design.json".to_string()) { Fault::Denied(5) } else { Fault::None },
        move |_| fs::write(&target, &bytes).unwrap(),
    );
    assert_eq!(save_through(&dir, &new, &mut patience)?, new.revision()?);
    assert_eq!(log.borrow().faulted.len(), 1);
    assert_eq!(leftovers(dir.path()), Vec::<String>::new());
    assert_eq!(load(dir.path())?.1, new);
    Ok(())
}

#[test]
fn a_foreign_journal_is_not_taken_for_the_staged_one() -> Result<()> {
    let (old, new) = versions()?;
    let dir = project(&old)?;
    let root = dir.path().to_path_buf();
    // A cleaner moves the staging folder away and another journal appears, with other new bytes.
    let (mut patience, log) = rehearse(
        |operation, _| if *operation == (Step::Rename, JOURNAL_DIR.to_string()) { Fault::TookEffect(5) } else { Fault::None },
        move |_| write(&root.join(JOURNAL_DIR).join("changes.json"), "{}").unwrap(),
    );
    let failed = reason(save_through(&dir, &new, &mut patience));
    assert!(failed.starts_with(&dir.path().join(JOURNAL_DIR).display().to_string()), "{failed}");
    assert_eq!(log.borrow().faulted.len(), 2, "the second try finds no staging folder");
    Ok(())
}

#[test]
fn an_interrupted_save_is_recovered_through_brief_denials() -> Result<()> {
    let (old, new) = versions()?;
    for fault in [Fault::Denied, Fault::TookEffect] {
        let dir = project(&old)?;
        assert!(save_with(dir.path(), None, &new, &mut Patience::new(), &crash_at("committed")).is_err());
        let (mut patience, log) = fault_first_tries(fault, |operation| operation.0 != Step::Reserve);
        assert_eq!(load_project(dir.path(), &mut patience)?.2, new);
        assert_eq!(leftovers(dir.path()), Vec::<String>::new());
        assert!(log.borrow().faulted.len() > 10);
    }
    Ok(())
}

#[test]
fn a_design_replaced_while_a_load_waits_is_loaded_whole() -> Result<()> {
    let (old, new) = versions()?;
    // The denied read, during which a sync client replaces every document.
    for denied in ["design.json", "libraries", "libraries/L1.json", "libraries/L2.json", "layouts"] {
        let dir = project(&old)?;
        let root = dir.path().to_path_buf();
        let (before, after) = (texts(&old)?, texts(&new)?);
        let mut left = 1;
        let (mut patience, _) = rehearse(
            move |operation, _| {
                if left == 0 || *operation != (Step::Read, denied.to_string()) {
                    return Fault::None;
                }
                left -= 1;
                Fault::Denied(32)
            },
            move |_| {
                before.keys().for_each(|path| fs::remove_file(root.join(path)).unwrap());
                after.iter().for_each(|(path, bytes)| fs::write(root.join(path), bytes).unwrap());
            },
        );
        assert_eq!(load_project(dir.path(), &mut patience)?.2, new, "{denied}");
    }

    // A document that every reading has to wait for does not make a load read forever.
    let dir = project(&old)?;
    let mut tries = 0;
    let (mut patience, _) = rehearse(
        move |operation, _| {
            if *operation != (Step::Read, "libraries/L1.json".to_string()) {
                return Fault::None;
            }
            tries += 1;
            if tries % 2 == 1 { Fault::Denied(32) } else { Fault::None }
        },
        |_| {},
    );
    assert_eq!(load_project(dir.path(), &mut patience)?.2, old);
    // Two readings agree. Reading until the waiting is used up would take about a thousand.
    assert!(patience.waits() < 20, "{}", patience.waits());
    Ok(())
}

#[test]
fn creating_a_project_and_writing_its_lock_survive_brief_denials() -> Result<()> {
    let expected = Scratch::new();
    create_with_technology(expected.path(), &manifest(), &technology())?;
    let expected = snapshot(expected.path());
    let second = PdkLock { version: "2026.2".into(), ..technology() };
    for fault in [Fault::Denied, Fault::TookEffect] {
        // The reservation of a new project must not take effect in a denied try; see the next test.
        let applies = move |operation: &Operation| operation.0 != Step::Reserve || fault(0) == Fault::Denied(0);
        let dir = Scratch::new();
        let (mut patience, log) = fault_first_tries(fault, applies);
        create_project("test", dir.path(), &manifest(), Some(&technology()), &mut patience)?;
        assert_eq!(snapshot(dir.path()), expected);
        assert_eq!(leftovers(dir.path()), Vec::<String>::new());
        assert!(log.borrow().tried.contains(&(Step::Rename, PROJECT_FILE.to_string())));

        let (mut patience, log) = fault_first_tries(fault, applies);
        write_lock_with(dir.path(), &second, &mut patience)?;
        assert_eq!(read_lock(dir.path())?, second);
        assert_eq!(leftovers(dir.path()), Vec::<String>::new());
        assert!(log.borrow().faulted.len() >= 4);
    }
    Ok(())
}

/// The rename that commits a save takes effect and reports an error, and the journal cannot be compared with
/// the one staged. The save reports the error, so the next program must not finish it.
#[test]
fn a_save_that_does_not_know_of_its_commit_is_undone() -> Result<()> {
    let (old, new) = versions()?;
    let dir = project(&old)?;
    let before = snapshot(dir.path());
    let changes = dir.path().join(JOURNAL_DIR).join("changes.json");
    let hidden = dir.path().join("hidden");
    let (from, to) = (changes.clone(), hidden.clone());
    let (mut patience, _) = rehearse(
        |operation, _| if *operation == (Step::Rename, JOURNAL_DIR.to_string()) { Fault::TookEffect(5) } else { Fault::None },
        move |_| fs::rename(&from, &to).unwrap(),
    );
    assert!(reason(save_through(&dir, &new, &mut patience)).contains(JOURNAL_DIR));
    fs::rename(&hidden, &changes).map_err(|e| folder::io_error("test", &changes, e))?;
    assert_eq!(leftovers(dir.path()), [JOURNAL_DIR]);
    assert_eq!(load(dir.path())?.1, old);
    assert_eq!(snapshot(dir.path()), before);
    Ok(())
}

#[test]
fn a_new_project_never_takes_over_foreign_files() -> Result<()> {
    // A denied try created the reservation. It could as well be another program's, so it is refused.
    let dir = Scratch::new();
    let (mut patience, _) = fault_first_tries(Fault::TookEffect, |operation| *operation == (Step::Reserve, CREATE_FILE.to_string()));
    let result = create_project("test", dir.path(), &manifest(), None, &mut patience);
    assert!(matches!(&result, Err(Refusal::Invalid { reason, .. }) if reason.contains("is not empty")), "{result:?}");
    assert!(!dir.path().join(PROJECT_FILE).exists());

    // Another program writes a manifest while the new one, or a file written before it, waits.
    for denied in [PROJECT_FILE, "design.json"] {
        let dir = Scratch::new();
        let foreign = dir.path().join(PROJECT_FILE);
        let target = foreign.clone();
        let mut left = 1;
        let (mut patience, _) = rehearse(
            move |operation, _| {
                if left == 0 || *operation != (Step::Rename, denied.to_string()) {
                    return Fault::None;
                }
                left -= 1;
                Fault::Denied(5)
            },
            move |_| write(&target, "foreign").unwrap(),
        );
        let result = create_project("test", dir.path(), &manifest(), None, &mut patience);
        assert!(matches!(&result, Err(Refusal::Invalid { reason, .. }) if reason.contains("is not empty")), "{denied}: {result:?}");
        assert_eq!(fs::read_to_string(&foreign).ok().as_deref(), Some("foreign"), "{denied}");
    }

    // A creation that fails after its design is committed leaves no project, so it does not say that it does.
    let dir = Scratch::new();
    let (mut patience, _) =
        rehearse(|operation, _| if *operation == (Step::Rename, "design.json".to_string()) { Fault::Denied(5) } else { Fault::None }, |_| {});
    let failed = reason(create_project("test", dir.path(), &manifest(), None, &mut patience));
    assert_eq!(failed, format!("{}: {}", dir.path().join("design.json").display(), std::io::Error::from_raw_os_error(5)));

    // Another program writes a design while the reservation waits to be filled in.
    let dir = Scratch::new();
    let foreign = dir.path().join("design.json");
    let target = foreign.clone();
    let mut seen = false;
    let (mut patience, _) = rehearse(
        move |operation, _| {
            let first = *operation == (Step::Write, CREATE_FILE.to_string()) && !std::mem::replace(&mut seen, true);
            if first { Fault::Denied(5) } else { Fault::None }
        },
        move |_| write(&target, "foreign").unwrap(),
    );
    let result = create_project("test", dir.path(), &manifest(), None, &mut patience);
    assert!(matches!(&result, Err(Refusal::Conflict { reason, .. }) if reason.contains("design.json")), "{result:?}");
    assert_eq!(fs::read_to_string(&foreign).ok().as_deref(), Some("foreign"));
    assert_eq!(leftovers(dir.path()), Vec::<String>::new());
    Ok(())
}

#[test]
fn an_export_is_published_once_through_brief_denials() -> Result<()> {
    let dir = project(&versions()?.0)?;
    let output = Scratch::new();
    fs::create_dir(output.path()).map_err(|e| folder::io_error("test", output.path(), e))?;
    let destination = output.path().join("chip.gds");
    let assert_only = |name: &str, bytes: &[u8]| {
        assert_eq!(snapshot(output.path()), [(name.to_string(), bytes.to_vec())]);
        assert_eq!(leftovers(output.path()), Vec::<String>::new());
    };
    for (fault, took_effect) in [(Fault::Denied as fn(i32) -> Fault, false), (Fault::TookEffect, true)] {
        let (mut patience, log) = fault_first_tries(fault, move |operation| !took_effect || operation.0 != Step::Reserve);
        publish_export_with(dir.path(), &destination, b"layout", &mut patience)?;
        assert_only("chip.gds", b"layout");
        assert_eq!(log.borrow().tried.iter().filter(|(step, _)| *step == Step::Link).count() == 1, took_effect);

        // An existing file is refused at once and stays as it is.
        let (mut patience, log) = rehearse(|_, _| Fault::None, |_| {});
        let result = publish_export_with(dir.path(), &destination, b"other", &mut patience);
        assert!(matches!(&result, Err(Refusal::Invalid { reason, .. }) if reason.contains("already exists")), "{result:?}");
        assert_eq!(log.borrow().tried.iter().filter(|(step, _)| *step == Step::Link).count(), 1);
        assert_only("chip.gds", b"layout");
        fs::remove_file(&destination).map_err(|e| folder::io_error("test", &destination, e))?;
    }

    // A denied try published the export, and another program collected it during the wait.
    let link = |operation: &Operation| operation.0 == Step::Link;
    let collected = output.path().join("collected.gds");
    let (from, to) = (destination.clone(), collected.clone());
    let (mut patience, _) = {
        let fault = move |operation: &Operation, _: &Path| if link(operation) { Fault::TookEffect(5) } else { Fault::None };
        rehearse(fault, move |_| fs::rename(&from, &to).unwrap())
    };
    publish_export_with(dir.path(), &destination, b"layout", &mut patience)?;
    assert_only("collected.gds", b"layout");
    fs::remove_file(&collected).map_err(|e| folder::io_error("test", &collected, e))?;

    // Another program creates the destination while the export waits.
    let foreign = destination.clone();
    let mut denied = false;
    let (mut patience, _) = {
        let fault = move |operation: &Operation, _: &Path| {
            if link(operation) && !std::mem::replace(&mut denied, true) { Fault::Denied(5) } else { Fault::None }
        };
        rehearse(fault, move |_| write(&foreign, "foreign").unwrap())
    };
    let result = publish_export_with(dir.path(), &destination, b"layout", &mut patience);
    assert!(matches!(&result, Err(Refusal::Invalid { reason, .. }) if reason.contains("already exists")), "{result:?}");
    assert_only("chip.gds", b"foreign");
    Ok(())
}

/// Denials by a real open handle, judged by the rules of the system the tests run on.
#[cfg(windows)]
mod handles {
    use std::os::windows::fs::OpenOptionsExt;
    use std::sync::mpsc::{Receiver, Sender, channel};

    use super::*;

    /// Open a file as a program that lets others read and write it, but not rename or remove it.
    fn open_without_delete_sharing(path: &Path) -> File {
        const READ_AND_WRITE: u32 = 1 | 2;
        OpenOptions::new().read(true).share_mode(READ_AND_WRITE).open(path).unwrap()
    }

    /// Another thread that has a file open until it is told to close it.
    struct Holder {
        release: Sender<()>,
        thread: thread::JoinHandle<()>,
    }

    impl Holder {
        fn new(path: PathBuf) -> Holder {
            let (release, released): (Sender<()>, Receiver<()>) = channel();
            let (opened, ready) = channel();
            let thread = thread::spawn(move || {
                let file = open_without_delete_sharing(&path);
                opened.send(()).unwrap();
                let _ = released.recv();
                drop(file);
            });
            ready.recv().unwrap();
            Holder { release, thread }
        }
    }

    /// Patience under the rules of this system. The first try of `blocked` finds the file that
    /// `held` names open in another thread, which closes it in the third wait after that, if at all.
    fn blocked(blocked: (Step, &'static str), held: impl Fn(&Path) -> PathBuf + 'static, releases: bool) -> (Patience, Rc<RefCell<Vec<Duration>>>) {
        let waits = Rc::new(RefCell::new(Vec::new()));
        let log = Rc::clone(&waits);
        let mut holder: Option<Holder> = None;
        let mut held_before = false;
        let mut waits_while_held = 0;
        let patience = Patience::rehearsed(cfg!(windows), move |event| {
            match event {
                Event::Try(step, path) if !held_before && operation(step, path) == (blocked.0, blocked.1.to_string()) => {
                    held_before = true;
                    holder = Some(Holder::new(held(path)));
                }
                Event::Try(..) => {}
                Event::Wait(wait) => {
                    log.borrow_mut().push(wait);
                    // A denial that lasts is not worth waiting for in a test.
                    if releases || holder.is_none() {
                        thread::sleep(wait);
                    }
                    waits_while_held += u32::from(holder.is_some());
                    if releases
                        && waits_while_held == 3
                        && let Some(holder) = holder.take()
                    {
                        holder.release.send(()).unwrap();
                        holder.thread.join().unwrap();
                    }
                }
            }
            Fault::None
        });
        (patience, waits)
    }

    /// A file in the staging folder that is about to be renamed to `journal`.
    fn staged(journal: &Path) -> PathBuf {
        let mut entries = fs::read_dir(journal.parent().unwrap()).unwrap().flatten();
        entries.find(|entry| entry.file_name().to_string_lossy().starts_with(folder::STAGE_PREFIX)).unwrap().path().join("journal.json")
    }

    /// A file in the journal that is about to be moved to `retired`.
    fn journalled(retired: &Path) -> PathBuf {
        retired.parent().unwrap().join(JOURNAL_DIR).join("journal.json")
    }

    #[test]
    fn a_save_waits_until_another_program_closes_a_file() -> Result<()> {
        let (old, new) = versions()?;
        let expected = snapshot(project(&new)?.path());
        type Held = fn(&Path) -> PathBuf;
        let cases: [((Step, &'static str), Held); 5] = [
            ((Step::Rename, JOURNAL_DIR), staged),
            ((Step::Rename, "design.json"), Path::to_path_buf),
            ((Step::Remove, "libraries/L2.json"), Path::to_path_buf),
            ((Step::Rename, ".siliconcraft-save-retired"), journalled),
            ((Step::Discard, ".siliconcraft-save-retired"), |retired| retired.join("journal.json")),
        ];
        for (operation, held) in cases {
            let dir = project(&old)?;
            let (mut patience, waits) = blocked(operation, held, true);
            assert_eq!(save_through(&dir, &new, &mut patience)?, new.revision()?, "{operation:?}");
            assert!(waits.borrow().len() >= 3, "{operation:?} was not denied: {waits:?}");
            assert_eq!(snapshot(dir.path()), expected);
            assert_eq!(leftovers(dir.path()), Vec::<String>::new());
        }
        Ok(())
    }

    #[test]
    fn a_save_gives_up_on_a_file_that_stays_open() -> Result<()> {
        let (old, new) = versions()?;
        let dir = project(&old)?;
        let (mut patience, waits) = blocked((Step::Rename, JOURNAL_DIR), staged, false);
        let failed = reason(save_through(&dir, &new, &mut patience));
        let denied = std::io::Error::from_raw_os_error(5);
        assert_eq!(failed, nothing_saved(&dir.path().join(JOURNAL_DIR), denied));
        assert_eq!(waits.borrow().iter().sum::<Duration>(), LIMIT);
        assert_eq!(load(dir.path())?.1, old);

        // Dropping the patience closes the file, and the next save goes through.
        drop(patience);
        save(dir.path(), &new)?;
        assert_eq!(load(dir.path())?.1, new);
        Ok(())
    }

    #[test]
    fn a_technology_lock_and_an_export_wait_for_other_programs() -> Result<()> {
        let dir = project(&versions()?.0)?;
        let second = PdkLock { version: "2026.2".into(), ..technology() };
        let (mut patience, waits) = blocked((Step::Rename, TECHNOLOGY_LOCK), Path::to_path_buf, true);
        write_lock_with(dir.path(), &second, &mut patience)?;
        assert_eq!(read_lock(dir.path())?, second);
        assert!(waits.borrow().len() >= 3);

        // A scanner opens the staged file, which keeps it from being removed after the export.
        let output = Scratch::new();
        fs::create_dir(output.path()).map_err(|e| folder::io_error("test", output.path(), e))?;
        let destination = output.path().join("chip.gds");
        let (mut patience, waits) = blocked((Step::Discard, ".siliconcraft-export/output"), Path::to_path_buf, true);
        publish_export_with(dir.path(), &destination, b"layout", &mut patience)?;
        assert!(waits.borrow().len() >= 3);
        assert_eq!(snapshot(output.path()), [("chip.gds".to_string(), b"layout".to_vec())]);
        assert_eq!(leftovers(output.path()), Vec::<String>::new());
        Ok(())
    }

    #[test]
    fn a_technology_lock_that_took_effect_is_recognised_while_a_scanner_reads_it() -> Result<()> {
        let dir = project(&versions()?.0)?;
        let second = PdkLock { version: "2026.2".into(), ..technology() };
        let path = dir.path().join(TECHNOLOGY_LOCK);
        // The denied rename took effect. During the next wait a scanner has the new file to itself.
        let mut scanner = None;
        let mut scanned = false;
        let (mut patience, log) = rehearse(
            |operation, _| if *operation == (Step::Rename, TECHNOLOGY_LOCK.to_string()) { Fault::TookEffect(5) } else { Fault::None },
            move |_| {
                drop(scanner.take());
                if !std::mem::replace(&mut scanned, true) {
                    scanner = Some(OpenOptions::new().read(true).share_mode(0).open(&path).unwrap());
                }
            },
        );
        write_lock_with(dir.path(), &second, &mut patience)?;
        drop(patience);
        assert_eq!(log.borrow().faulted.len(), 1, "the finished rename ran again");
        assert_eq!(read_lock(dir.path())?, second);
        assert_eq!(leftovers(dir.path()), Vec::<String>::new());
        Ok(())
    }

    #[test]
    fn an_export_that_reads_a_manifest_waits_while_that_project_is_saved() -> Result<()> {
        let dir = project(&versions()?.0)?;
        // This name could be a design document, so the export checks which project the folder belongs to.
        let destination = dir.path().join("reports").join("V1.json");
        fs::create_dir(dir.path().join("reports")).map_err(|e| folder::io_error("test", &destination, e))?;
        let path = dir.path().join(PROJECT_FILE);
        let lock = File::open(&path).map_err(|e| folder::io_error("test", &path, e))?;
        lock.lock().map_err(|e| folder::io_error("test", &path, e))?;
        // The lock of a saving session denies reading the manifest until the save is over.
        let mut session = Some(lock);
        let mut patience = Patience::rehearsed(cfg!(windows), move |event| {
            if let Event::Wait(wait) = event {
                drop(session.take());
                thread::sleep(wait);
            }
            Fault::None
        });
        publish_export_with(dir.path(), &destination, b"report", &mut patience)?;
        assert!(patience.waits() > 0);
        assert_eq!(fs::read(&destination).ok().as_deref(), Some(b"report".as_slice()));
        Ok(())
    }

    #[test]
    fn a_read_only_manifest_does_not_slow_a_save_down() -> Result<()> {
        let (old, new) = versions()?;
        let dir = project(&old)?;
        let path = dir.path().join(PROJECT_FILE);
        let mut permissions = fs::metadata(&path).map_err(|e| folder::io_error("test", &path, e))?.permissions();
        permissions.set_readonly(true);
        fs::set_permissions(&path, permissions).map_err(|e| folder::io_error("test", &path, e))?;
        assert!(OpenOptions::new().write(true).open(&path).is_err());
        // The denied write access is no reason to wait: reading is enough to lock the manifest.
        let (mut patience, log) = rehearse(|_, _| Fault::None, |_| {});
        save_through(&dir, &new, &mut patience)?;
        assert!(log.borrow().waited < LIMIT);
        assert_eq!(load(dir.path())?.1, new);
        Ok(())
    }
}
