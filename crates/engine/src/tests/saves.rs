//! Sessions that go on after a save that failed. The storage crate tests what happens to the files. These tests
//! are about what a session does and says.

use std::sync::mpsc::Receiver;
use std::sync::{Arc, Mutex};

use siliconcraft_storage::faults::during_saves;

use super::*;

type TestResult = std::result::Result<(), Box<dyn std::error::Error>>;

/// Save, but fail from the step with this number on. Also returns whether the save was committed.
fn save_until(session: &mut Session, stop: usize) -> (Result<Revision>, bool) {
    let steps = Arc::new(Mutex::new(Vec::new()));
    let log = Arc::clone(&steps);
    let stop_there = move |step: &str| {
        let mut log = log.lock().unwrap();
        log.push(step.to_owned());
        if log.len() > stop { Err(Refusal::io("test", "simulated failure")) } else { Ok(()) }
    };
    let result = during_saves(stop_there, || session.save());
    let committed = steps.lock().unwrap().iter().any(|step| step == "renamed");
    (result, committed)
}

fn copy_folder(from: &Path, to: &Path) -> std::io::Result<()> {
    fs::create_dir(to)?;
    for entry in fs::read_dir(from)? {
        let entry = entry?;
        let target = to.join(entry.file_name());
        if entry.file_type()?.is_dir() {
            copy_folder(&entry.path(), &target)?;
        } else {
            fs::copy(entry.path(), target)?;
        }
    }
    Ok(())
}

/// What another program finds that opens the project now. This leaves the folder as it is.
fn next_opening(dir: &Path) -> std::result::Result<Database, Box<dyn std::error::Error>> {
    let copy = Scratch::new()?;
    copy_folder(dir, &copy.0.join("copy"))?;
    Ok(Session::open(&copy.0.join("copy"))?.database()?.clone())
}

/// The files of a project by their path, without the manifest.
fn files(dir: &Path) -> std::io::Result<BTreeMap<PathBuf, Vec<u8>>> {
    let mut found = BTreeMap::new();
    let mut folders = vec![dir.to_path_buf()];
    while let Some(folder) = folders.pop() {
        for entry in fs::read_dir(folder)? {
            let path = entry?.path();
            if path.is_dir() {
                // A folder with one of these names is something that a save left behind.
                let name = path.file_name().unwrap_or_default().to_string_lossy().into_owned();
                assert!(!name.starts_with(".siliconcraft"), "{name} was left behind");
                folders.push(path);
            } else if !path.ends_with(storage::PROJECT_FILE) {
                found.insert(path.strip_prefix(dir).unwrap().to_path_buf(), fs::read(&path)?);
            }
        }
    }
    Ok(found)
}

fn saved_events(events: &Receiver<Event>) -> Vec<Revision> {
    events.try_iter().filter_map(|event| if let Event::Saved { revision } = event { Some(revision) } else { None }).collect()
}

fn add_library(session: &mut Session, name: &str) -> Result<ChangeSet> {
    let base = session.database()?.revision()?;
    session.execute(transaction(base, vec![create_library(name)]))
}

/// A project with a saved cell, and a session with it open.
fn open_project(dir: &Path) -> Result<Session> {
    let mut session = Session::create(dir, "Amplifier", None)?;
    let [Created::Library(library)] = *add_library(&mut session, "analog")?.created else {
        return Err(Refusal::invalid("test", "expected a new library"));
    };
    let base = session.database()?.revision()?;
    session.execute(transaction(base, vec![Command::CreateCell { library, name: "amp".into() }]))?;
    session.save()?;
    Ok(session)
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum Then {
    SavesAgain,
    Edits,
    Undoes,
    UndoesAndRedoes,
}

#[test]
fn a_session_goes_on_after_a_save_that_failed_at_any_step() -> TestResult {
    for then in [Then::SavesAgain, Then::Edits, Then::Undoes, Then::UndoesAndRedoes] {
        for another_program_saves in [false, true] {
            let mut failed = [0, 0];
            for stop in 0.. {
                let context = format!("{then:?} {another_program_saves} {stop}");
                let scratch = Scratch::new()?;
                let dir = scratch.0.join("amplifier");
                let mut session = open_project(&dir)?;
                let earlier = session.database()?.clone();
                let events = session.subscribe()?;
                let edited = add_library(&mut session, "digital")?.revision;
                let design = session.database()?.clone();

                let (result, committed) = save_until(&mut session, stop);
                assert_eq!(next_opening(&dir)?, if committed { design.clone() } else { earlier.clone() }, "{context}");
                // The session tells the same, in all of the ways it has.
                let held = if committed { edited } else { earlier.revision()? };
                assert_eq!(session.saved_revision()?, held, "{context}");
                assert_eq!(saved_events(&events), if committed { vec![edited] } else { vec![] }, "{context}");
                let Err(refusal) = result else { break };
                let message = refusal.to_string();
                assert!(message.contains(if committed { "the design is saved all the same" } else { "nothing was saved" }), "{context}: {message}");
                assert_eq!(session.database()?, &design);
                failed[usize::from(committed)] += 1;

                match then {
                    Then::SavesAgain => {}
                    Then::Edits => drop(add_library(&mut session, "later")?),
                    Then::Undoes | Then::UndoesAndRedoes => {
                        session.undo()?.ok_or("nothing to undo")?;
                        assert_eq!(session.summary()?.libraries, ["analog"]);
                        if then == Then::UndoesAndRedoes {
                            session.redo()?.ok_or("nothing to redo")?;
                            assert_eq!(session.summary()?.libraries, ["analog", "digital"]);
                        }
                    }
                }
                let unsaved = session.saved_revision()? != session.database()?.revision()?;
                assert_eq!(unsaved, then != Then::SavesAgain || !committed, "{context}");

                if another_program_saves {
                    let mut other = Session::open(&dir)?;
                    assert_eq!(other.summary()?.revision, held, "{context}");
                    add_library(&mut other, "theirs")?;
                    other.save()?;
                    let theirs = files(&dir)?;
                    for _ in 0..2 {
                        assert!(matches!(session.save(), Err(Refusal::Conflict { .. })), "{context}");
                        assert_eq!((session.saved_revision()?, saved_events(&events)), (held, vec![]), "{context}");
                    }
                    assert_eq!(files(&dir)?, theirs, "{context}");
                    continue;
                }
                let revision = session.save()?;
                assert_eq!((revision, saved_events(&events)), (session.database()?.revision()?, vec![revision]), "{context}");
                assert_eq!(session.saved_revision()?, revision, "{context}");
                assert_eq!(Session::open(&dir)?.database()?, session.database()?, "{context}");
                let copy = scratch.0.join("fresh");
                Session::create(&copy, "Amplifier", None)?;
                storage::save(&copy, session.database()?)?;
                assert_eq!(files(&dir)?, files(&copy)?, "{context}");

                // The history goes on as if nothing had happened.
                add_library(&mut session, "last")?;
                session.undo()?.ok_or("nothing to undo")?;
                session.save()?;
                assert_eq!(Session::open(&dir)?.summary()?, session.summary()?, "{context}");
            }
            assert!(failed[0] > 4 && failed[1] > 6, "{failed:?}");
        }
    }
    Ok(())
}

/// Another program changes a file before a committed save is finished. The project does not open then, so the session
/// must not go on calling its design saved, and must not announce the earlier one either.
#[test]
fn a_design_that_another_program_keeps_from_opening_is_not_called_saved() -> TestResult {
    let scratch = Scratch::new()?;
    let dir = scratch.0.join("amplifier");
    let mut session = open_project(&dir)?;
    let earlier = session.saved_revision()?;
    let events = session.subscribe()?;
    let revision = add_library(&mut session, "digital")?.revision;
    let is_committed = |step: &str| if step == "committed" { Err(Refusal::io("test", "simulated failure")) } else { Ok(()) };
    assert!(during_saves(is_committed, || session.save()).is_err());
    assert_eq!((session.saved_revision()?, saved_events(&events)), (revision, vec![revision]));

    let target = dir.join("design.json");
    let contents = fs::read(&target)?;
    fs::write(&target, "written by another program")?;
    for _ in 0..2 {
        assert!(matches!(session.save(), Err(Refusal::Conflict { reason, .. }) if reason.contains("design.json")));
        assert_eq!((session.saved_revision()?, saved_events(&events)), (earlier, vec![]));
    }

    fs::write(&target, contents)?;
    assert_eq!(session.save()?, revision);
    assert_eq!((session.saved_revision()?, saved_events(&events)), (revision, vec![revision]));
    assert_eq!(Session::open(&dir)?.database()?, session.database()?);
    Ok(())
}

/// Another program removes the new contents that a committed save has not put in place yet, which undoes the save.
#[test]
fn a_design_whose_new_contents_are_lost_is_not_called_saved() -> TestResult {
    let scratch = Scratch::new()?;
    let dir = scratch.0.join("amplifier");
    let mut session = open_project(&dir)?;
    let earlier = session.database()?.clone();
    let events = session.subscribe()?;
    add_library(&mut session, "digital")?;
    let sibling = dir.join("design.json.siliconcraft-tmp");
    let removes_it = move |step: &str| {
        if step == "committed" {
            // The files are put in place on several threads, so remove all of them.
            fs::remove_file(&sibling).unwrap();
            for entry in fs::read_dir(sibling.with_file_name("libraries")).unwrap().flatten() {
                if entry.path().extension().is_some_and(|extension| extension == "siliconcraft-tmp") {
                    fs::remove_file(entry.path()).unwrap();
                }
            }
        }
        Ok(())
    };
    let result = during_saves(removes_it, || session.save());
    assert!(matches!(&result, Err(Refusal::Conflict { reason, .. }) if reason.contains("is not saved")), "{result:?}");
    assert_eq!(next_opening(&dir)?, earlier);
    assert_eq!((session.saved_revision()?, saved_events(&events)), (earlier.revision()?, vec![]));

    add_library(&mut session, "later")?;
    let revision = session.save()?;
    assert_eq!((session.saved_revision()?, saved_events(&events)), (revision, vec![revision]));
    assert_eq!(Session::open(&dir)?.database()?, session.database()?);
    Ok(())
}

/// The process ends after a save that failed: the next session has the committed design, and nothing of the edits
/// that came after it.
#[test]
fn a_session_that_ends_after_a_committed_save_failed_leaves_that_design() -> TestResult {
    let scratch = Scratch::new()?;
    let dir = scratch.0.join("amplifier");
    let mut session = open_project(&dir)?;
    add_library(&mut session, "digital")?;
    let design = session.database()?.clone();
    let is_committed = |step: &str| if step == "committed" { Err(Refusal::io("test", "simulated failure")) } else { Ok(()) };
    assert!(during_saves(is_committed, || session.save()).is_err());
    add_library(&mut session, "later")?;
    // The first step of the next save is a step of finishing this one.
    let (result, committed) = save_until(&mut session, 0);
    let message = result.unwrap_err().to_string();
    assert!(!committed && message.contains("an interrupted save has to be finished first"), "{message}");
    assert_eq!(session.saved_revision()?, design.revision()?);
    drop(session);
    let mut next = Session::open(&dir)?;
    assert_eq!(next.database()?, &design);
    add_library(&mut next, "next")?;
    next.save()?;
    assert_eq!(Session::open(&dir)?.summary()?.libraries, ["analog", "digital", "next"]);
    Ok(())
}
