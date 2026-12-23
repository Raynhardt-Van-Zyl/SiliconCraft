//! Sessions that go on after a save that failed, with another program that works on the same project.
//!
//! What the folder holds is found out independently of the session: a copy of the folder is opened.

use std::sync::Mutex;

use proptest::prelude::*;

use super::denials::{leftovers, project, reason, rehearse, versions};
use super::journals::{Edit, apply, edit};
use super::*;
use crate::folder::STAGE_PREFIX;
use crate::retry::Fault;

const NOTHING_SAVED: &str = "nothing was saved, and the project has the design from before";
const EARLIER_FIRST: &str = "nothing was saved, because an interrupted save has to be finished first";
const COMMITTED: &str = "the design is saved all the same";
const UNKNOWN: &str = "it is not known whether the design was saved";
const SAVED_BEFORE: &str = "the project had this design already";

/// A program that has the project open and an edited design in memory.
struct Program {
    identity: ProjectIdentity,
    saved: SavedDesign,
    design: Database,
}

impl Program {
    fn open(dir: &Path) -> Result<Self> {
        let (identity, design, _) = load_with_technology(dir)?;
        Ok(Self { identity, saved: SavedDesign::new(design.clone()), design })
    }

    fn add_library(&mut self, name: &str) -> Result<()> {
        self.design.create_library(name).map(drop)
    }

    fn save_through(&mut self, dir: &Path, patience: &mut Patience, checkpoint: journal::Checkpoint<'_>) -> Result<Revision> {
        save_with(dir, Some((&self.identity, &mut self.saved)), &self.design, patience, checkpoint)
    }

    fn save(&mut self, dir: &Path) -> Result<Revision> {
        self.save_through(dir, &mut Patience::new(), &|_| Ok(()))
    }

    /// Save, but fail from the step with this number on. Also returns the steps that were reached.
    fn save_until(&mut self, dir: &Path, stop: usize) -> (Result<Revision>, Vec<String>) {
        let steps = Mutex::new(Vec::new());
        let result = self.save_through(dir, &mut Patience::new(), &stop_at(stop, &steps));
        (result, steps.into_inner().unwrap())
    }
}

/// Note the steps, and fail from the one with this number on.
fn stop_at(stop: usize, steps: &Mutex<Vec<String>>) -> impl Fn(&str) -> Result<()> + Sync {
    move |at| {
        let mut steps = steps.lock().unwrap();
        steps.push(at.to_string());
        if steps.len() > stop { Err(Refusal::io("test", "simulated failure")) } else { Ok(()) }
    }
}

/// What the next program to open the project finds. This leaves the folder as it is.
fn next_opening(dir: &Path) -> Result<Database> {
    if !dir.join(JOURNAL_DIR).exists() {
        return load(dir).map(|(_, design)| design);
    }
    let copy = Scratch::new();
    power::write_tree(copy.path(), &power::tree(dir));
    load(copy.path()).map(|(_, design)| design)
}

/// Every file in a project that holds this design and was never disturbed.
fn undisturbed(design: &Database) -> Result<Vec<(String, Vec<u8>)>> {
    let toml =
        |text: std::result::Result<String, toml::ser::Error>| text.map(String::into_bytes).map_err(|e| Refusal::invalid("test", e.to_string()));
    let mut files = texts(design)?;
    files.insert(PROJECT_FILE.into(), toml(toml::to_string(&manifest()))?);
    files.insert(TECHNOLOGY_LOCK.into(), toml(toml::to_string(&technology()))?);
    Ok(files.into_iter().collect())
}

/// Check that the folder, what the program knows of it and what the save said agree. `before` is what the
/// folder held. Returns what it holds.
fn check(dir: &Path, program: &Program, before: &Database, result: &Result<Revision>, steps: &[String]) -> Result<Database> {
    let after = next_opening(dir)?;
    if matches!(result, Err(Refusal::Io { reason, .. }) if reason.contains(UNKNOWN)) {
        // The design counts as unsaved. This is only said when an earlier save of it was committed.
        assert_ne!(program.saved.revision()?, program.design.revision()?, "{result:?} {steps:?}");
        assert!(after == program.design && !steps.iter().any(|step| step == "renamed"), "{result:?} {steps:?}");
        return Ok(after);
    }
    assert_eq!(program.saved.revision()?, after.revision()?, "{result:?} {steps:?}");
    match result {
        Ok(revision) => {
            assert_eq!(*revision, program.design.revision()?);
            assert_eq!(after, program.design);
            assert!(!dir.join(JOURNAL_DIR).exists());
            // A save without a change may leave what a save of another program has left behind.
            assert!(leftovers(dir).is_empty() || *before == program.design);
        }
        Err(Refusal::Io { reason, .. }) => {
            let committed = steps.iter().any(|step| step == "renamed");
            assert_eq!(&after, if committed { &program.design } else { before }, "{reason} {steps:?}");
            if after == program.design {
                assert!(reason.contains(COMMITTED) || (!committed && reason.contains(SAVED_BEFORE)), "{reason} {steps:?}");
            } else {
                assert!(reason.contains(NOTHING_SAVED) || reason.contains(EARLIER_FIRST), "{reason} {steps:?}");
            }
        }
        other => panic!("{other:?}"),
    }
    Ok(after)
}

/// What another program does between a failed save and the next one.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Meanwhile {
    Nothing,
    Opens,
    /// It stops while it finishes the interrupted save, after this number of steps.
    StopsWhileItOpens(usize),
    OpensAndSaves,
    /// It has had the project open since before the failed save.
    SavesItsOldDesign,
}

/// What the person does in the session before the next save.
#[derive(Debug, Clone, Copy)]
enum Then {
    SavesAgain,
    Edits,
    /// The design is as before the failed save, but undo never rewinds the counters.
    Undoes,
}

#[test]
fn a_session_saves_on_after_a_save_that_failed_at_any_step() -> Result<()> {
    let (old, new) = versions()?;
    let undone = {
        let mut parts = old.to_parts();
        parts.next_id = new.next_id();
        parts.revision = Revision(new.revision()?.0 + 1);
        Database::from_parts(parts)?
    };
    let meanwhiles = [
        Meanwhile::Nothing,
        Meanwhile::Opens,
        Meanwhile::StopsWhileItOpens(1),
        Meanwhile::StopsWhileItOpens(4),
        Meanwhile::OpensAndSaves,
        Meanwhile::SavesItsOldDesign,
    ];
    let all = [Then::SavesAgain, Then::Edits, Then::Undoes];
    for (number, meanwhile) in meanwhiles.into_iter().enumerate() {
        // Everything is tried after every step when no other program is there, and one thing after each step else.
        for first in 0..if meanwhile == Meanwhile::Nothing { all.len() } else { 1 } {
            let (mut before_commit, mut after_commit) = (0, 0);
            for stop in 0.. {
                let then = all[if meanwhile == Meanwhile::Nothing { first } else { (number + stop) % all.len() }];
                let context = format!("{stop} {meanwhile:?} {then:?}");
                let dir = project(&old)?;
                let (mut ours, mut theirs) = (Program::open(dir.path())?, Program::open(dir.path())?);
                ours.design = new.clone();
                let (result, steps) = ours.save_until(dir.path(), stop);
                let held = check(dir.path(), &ours, &old, &result, &steps)?;
                if result.is_ok() {
                    break;
                }
                let committed = held == new;
                *(if committed { &mut after_commit } else { &mut before_commit }) += 1;

                let mut foreign = None;
                match meanwhile {
                    Meanwhile::Nothing => {}
                    Meanwhile::Opens => assert_eq!(load(dir.path())?.1, held, "{context}"),
                    Meanwhile::StopsWhileItOpens(steps) => {
                        let _ = journal::recover(dir.path(), &mut Patience::new(), &stop_at(steps, &Mutex::default()));
                    }
                    Meanwhile::OpensAndSaves | Meanwhile::SavesItsOldDesign => {
                        if meanwhile == Meanwhile::OpensAndSaves {
                            theirs = Program::open(dir.path())?;
                        }
                        theirs.add_library("theirs")?;
                        let result = theirs.save(dir.path());
                        if meanwhile == Meanwhile::SavesItsOldDesign && committed {
                            // The interrupted save came first, and finishing it is all that the other program may do.
                            assert!(matches!(result, Err(Refusal::Conflict { .. })), "{context}: {result:?}");
                            assert_eq!(next_opening(dir.path())?, new, "{context}");
                            assert!(!dir.path().join(JOURNAL_DIR).exists(), "{context}");
                        } else {
                            result?;
                            foreign = Some(undisturbed(&theirs.design)?);
                        }
                    }
                }

                match then {
                    Then::SavesAgain => {}
                    Then::Edits => ours.add_library("later")?,
                    Then::Undoes => ours.design = undone.clone(),
                }
                let result = ours.save(dir.path());
                if let Some(foreign) = foreign {
                    assert!(matches!(&result, Err(Refusal::Conflict { reason, .. }) if reason.contains("differs")), "{context}: {result:?}");
                    assert_eq!(snapshot(dir.path()), foreign, "{context}");
                    continue;
                }
                assert_eq!(result?, ours.design.revision()?, "{context}");
                assert_eq!(snapshot(dir.path()), undisturbed(&ours.design)?, "{context}");
                assert_eq!(leftovers(dir.path()), Vec::<String>::new(), "{context}");
                assert_eq!((load(dir.path())?.1, ours.saved.revision()?), (ours.design.clone(), ours.design.revision()?), "{context}");
            }
            assert!(before_commit > 5 && after_commit > 7, "{before_commit} and {after_commit}");
        }
    }
    Ok(())
}

/// The second save fails at each of its steps too, those of finishing the first one included.
#[test]
fn saves_that_fail_again_and_again_with_other_edits_in_between_lose_nothing() -> Result<()> {
    let (old, new) = versions()?;
    // The first save stops before its commit, right after it, with one document in place or at the end.
    let firsts = [("checked", true), ("committed", true), ("published", true), ("published", false), ("retirement-renamed", true)];
    for (first, edits_between) in firsts {
        for stop in 0.. {
            let dir = project(&old)?;
            let mut ours = Program::open(dir.path())?;
            ours.design = new.clone();
            let result = ours.save_through(dir.path(), &mut Patience::new(), &crash_at(first));
            let steps = if first == "checked" { vec![] } else { vec!["renamed".to_string()] };
            let mut held = check(dir.path(), &ours, &old, &result, &steps)?;
            if edits_between {
                ours.add_library("second")?;
            }
            let (result, steps) = ours.save_until(dir.path(), stop);
            held = check(dir.path(), &ours, &held, &result, &steps)?;
            let finished = result.is_ok();
            // Two more failures in a row, the last one without an edit before it.
            for (more, edits) in [(stop, true), (stop / 2, false)] {
                if edits {
                    ours.add_library(&format!("more {}", ours.design.next_id()))?;
                }
                let (result, steps) = ours.save_until(dir.path(), more);
                held = check(dir.path(), &ours, &held, &result, &steps)?;
            }
            ours.add_library("last")?;
            assert_eq!(ours.save(dir.path())?, ours.design.revision()?, "{first} {stop}");
            assert_eq!(snapshot(dir.path()), undisturbed(&ours.design)?, "{first} {stop}");
            assert_eq!(leftovers(dir.path()), Vec::<String>::new(), "{first} {stop}");
            if finished {
                break;
            }
        }
    }
    Ok(())
}

/// What happens to a project with two programs. A number says at which step a save stops, if at all.
#[derive(Debug, Clone)]
enum Action {
    Edit(usize, Edit),
    Save(usize, Option<usize>),
    /// The program closes the project without saving and opens it again.
    Reopen(usize),
    /// A third program opens the project and stops at this step of finishing an interrupted save.
    OpenAndStop(usize),
}

fn action() -> impl Strategy<Value = Action> {
    let program = 0..2_usize;
    let stop = prop_oneof![1 => Just(None), 3 => (0..26_usize).prop_map(Some)];
    prop_oneof![
        5 => (program.clone(), edit()).prop_map(|(program, edit)| Action::Edit(program, edit)),
        5 => (program.clone(), stop).prop_map(|(program, stop)| Action::Save(program, stop)),
        1 => program.prop_map(Action::Reopen),
        1 => (0..10_usize).prop_map(Action::OpenAndStop),
    ]
}

proptest! {
    #![proptest_config(ProptestConfig { cases: 24, ..ProptestConfig::default() })]

    /// The model knows nothing of journals: a save happens wholly or not at all, and a program may save if the
    /// folder holds the design that it last read or saved, or already the one it wants to save.
    #[test]
    fn two_programs_never_overwrite_each_other_whatever_fails(actions in prop::collection::vec(action(), 1..20)) {
        let mut held = versions()?.0;
        let dir = project(&held)?;
        let mut programs = [Program::open(dir.path())?, Program::open(dir.path())?];
        let mut known = [held.clone(), held.clone()];
        // What the sessions say, which is an earlier revision than that of the known design if they are in doubt.
        let mut said = [held.revision()?, held.revision()?];
        for action in actions {
            match action {
                Action::Edit(program, edit) => {
                    apply(&mut programs[program].design, &edit)?;
                    // No two programs ever make the same design, and an edit never leads back to an earlier one.
                    let mut parts = programs[program].design.to_parts();
                    parts.revision.0 = (parts.revision.0 | 1) + 1 + program as u64;
                    programs[program].design = Database::from_parts(parts)?;
                }
                Action::Save(number, stop) => {
                    let program = &mut programs[number];
                    let settles = !program.saved.is_settled();
                    let (result, steps) = program.save_until(dir.path(), stop.unwrap_or(usize::MAX));
                    prop_assert!(stop.is_some() || !matches!(result, Err(Refusal::Io { .. })), "{:?}", result);
                    let may_save = held == known[number] || held == program.design;
                    if let Err(Refusal::Conflict { .. }) = result {
                        prop_assert!(!may_save, "{:?}", result);
                        prop_assert_eq!(&next_opening(dir.path())?, &held);
                        prop_assert_eq!(program.saved.revision()?, said[number]);
                        continue;
                    }
                    if !may_save {
                        // It failed before it found that out.
                        let failed = reason(result);
                        prop_assert_eq!(&next_opening(dir.path())?, &held);
                        if failed.contains(UNKNOWN) {
                            prop_assert!(program.design == known[number] && program.saved.revision()? != known[number].revision()?);
                            said[number] = program.saved.revision()?;
                            continue;
                        }
                        let says = if program.design == known[number] { SAVED_BEFORE } else { "nothing was saved" };
                        prop_assert!(failed.contains(says), "{}", failed);
                        prop_assert_eq!(program.saved.revision()?, said[number]);
                        continue;
                    }
                    held = check(dir.path(), program, &held, &result, &steps)?;
                    prop_assert!(!settles || result.is_err() || leftovers(dir.path()).is_empty());
                    known[number] = held.clone();
                    said[number] = program.saved.revision()?;
                }
                Action::Reopen(program) => {
                    programs[program] = Program::open(dir.path())?;
                    prop_assert_eq!(&programs[program].design, &held);
                    known[program] = held.clone();
                    said[program] = held.revision()?;
                }
                Action::OpenAndStop(steps) => {
                    let _ = journal::recover(dir.path(), &mut Patience::new(), &stop_at(steps, &Mutex::default()));
                    prop_assert_eq!(&next_opening(dir.path())?, &held);
                }
            }
        }
    }
}

/// The failure that people meet: another program keeps a file open for longer than a save waits.
#[test]
fn a_session_saves_on_once_a_file_that_stayed_blocked_is_free() -> Result<()> {
    let (old, new) = versions()?;
    let operations = [
        (Step::Rename, "design.json"),
        (Step::Remove, "libraries/L2.json"),
        (Step::Rename, "libraries/L3.json"),
        (Step::Rename, ".siliconcraft-save-retired"),
    ];
    for (step, path) in operations {
        let dir = project(&old)?;
        let mut ours = Program::open(dir.path())?;
        ours.design = new.clone();
        let blocked = || rehearse(move |operation, _| if *operation == (step, path.to_string()) { Fault::Denied(32) } else { Fault::None }, |_| {}).0;
        let failed = reason(ours.save_through(dir.path(), &mut blocked(), &|_| Ok(())));
        assert!(failed.contains(COMMITTED), "{path}: {failed}");
        assert_eq!((ours.saved.revision()?, next_opening(dir.path())?), (new.revision()?, new.clone()), "{path}");
        // Nothing is different while the file is blocked: the same save again, and then one with an edit.
        let failed = reason(ours.save_through(dir.path(), &mut blocked(), &|_| Ok(())));
        assert!(failed.contains(COMMITTED), "{path}: {failed}");
        ours.add_library("later")?;
        let failed = reason(ours.save_through(dir.path(), &mut blocked(), &|_| Ok(())));
        assert!(failed.contains(EARLIER_FIRST), "{path}: {failed}");
        assert_eq!((ours.saved.revision()?, next_opening(dir.path())?), (new.revision()?, new.clone()), "{path}");
        let refused = reason(load_project(dir.path(), &mut blocked()).map(drop));
        assert!(refused.contains("an interrupted save has to be finished first"), "{refused}");

        assert_eq!(ours.save(dir.path())?, ours.design.revision()?, "{path}");
        assert_eq!(snapshot(dir.path()), undisturbed(&ours.design)?, "{path}");
        assert_eq!(leftovers(dir.path()), Vec::<String>::new(), "{path}");
    }
    Ok(())
}

/// The rename that commits a save takes effect and reports an error, and the journal cannot be read to find out.
/// Such a save takes its new contents away, so that it is undone. If they cannot be removed either, it is finished.
#[test]
fn a_session_saves_on_after_a_save_that_does_not_know_of_its_commit() -> Result<()> {
    let (old, new) = versions()?;
    for contents_stay in [false, true] {
        for edits in [false, true] {
            let dir = project(&old)?;
            let mut ours = Program::open(dir.path())?;
            ours.design = new.clone();
            let changes = dir.path().join(JOURNAL_DIR).join("changes.json");
            let hidden = dir.path().join("hidden");
            let (from, to) = (changes.clone(), hidden.clone());
            let mut committing = false;
            let (mut patience, _) = rehearse(
                move |(step, path), _| match step {
                    Step::Rename => {
                        committing = true;
                        Fault::TookEffect(5)
                    }
                    Step::Discard if committing && contents_stay && path.ends_with(folder::TEMP_SUFFIX) => Fault::Denied(5),
                    _ => Fault::None,
                },
                move |_| drop(fs::rename(&from, &to)),
            );
            let failed = reason(ours.save_through(dir.path(), &mut patience, &|_| Ok(())));
            assert!(failed.contains(JOURNAL_DIR) && failed.contains(UNKNOWN), "{failed}");
            fs::rename(&hidden, &changes).map_err(|e| folder::io_error("test", &changes, e))?;
            assert_eq!(next_opening(dir.path())?, if contents_stay { new.clone() } else { old.clone() });
            // It is the design that a save is still needed for, whatever the folder holds.
            assert_eq!(ours.saved.revision()?, old.revision()?);

            if edits {
                ours.add_library("later")?;
            }
            assert_eq!(ours.save(dir.path())?, ours.design.revision()?);
            assert_eq!(snapshot(dir.path()), undisturbed(&ours.design)?);
        }
    }
    Ok(())
}

/// A disk or a network share goes away just as the save is committed. What is on it then looks as if it did not exist,
/// so a journal that is not found proves nothing.
#[test]
fn a_commit_is_in_doubt_if_its_folder_is_gone_when_it_fails() -> Result<()> {
    let (old, new) = versions()?;
    // The step that fails, whether it took effect, whether the folder goes away, and what is known then.
    let failures = [
        (Step::Rename, Fault::TookEffect(64), true, true),
        (Step::Rename, Fault::Denied(64), true, true),
        (Step::Rename, Fault::Denied(64), false, false),
        (Step::Write, Fault::Denied(64), true, false),
    ];
    for (step, fault, goes_away, in_doubt) in failures {
        let (dir, away) = (project(&old)?, Scratch::new());
        let edits = plan("test", dir.path(), None, &new, &mut Patience::new())?.edits;
        let (from, to) = (dir.path().to_path_buf(), away.path().to_path_buf());
        let (mut failed, mut gone) = (false, false);
        let (mut patience, _) = rehearse(
            move |operation, _| {
                if failed && goes_away && !std::mem::replace(&mut gone, true) {
                    Patience::new().retry(Step::Rename, &to, || fs::rename(&from, &to)).unwrap();
                }
                let fails = !failed && operation.0 == step;
                failed |= fails;
                if fails { fault } else { Fault::None }
            },
            |_| {},
        );
        let result = journal::commit(dir.path(), &edits, &mut patience, &|_| Ok(()));
        let context = format!("{step:?} {fault:?} {goes_away}");
        assert_eq!(result.err().map(|uncommitted| uncommitted.in_doubt), Some(in_doubt), "{context}");
        if goes_away {
            Patience::new()
                .retry(Step::Rename, dir.path(), || fs::rename(away.path(), dir.path()))
                .map_err(|e| folder::io_error("test", dir.path(), e))?;
        }
        assert_eq!(next_opening(dir.path())?, if fault == Fault::TookEffect(64) { new.clone() } else { old.clone() }, "{context}");
    }
    Ok(())
}

/// Something removes the new contents after the commit, and the next program to look undoes the save.
#[test]
fn a_session_saves_on_after_its_committed_save_was_undone() -> Result<()> {
    let (old, new) = versions()?;
    for another_program_undoes_it in [false, true] {
        for edits in [false, true] {
            let dir = project(&old)?;
            let mut ours = Program::open(dir.path())?;
            ours.design = new.clone();
            assert!(reason(ours.save_through(dir.path(), &mut Patience::new(), &crash_at("committed"))).contains(COMMITTED));
            let sibling = folder::temporary_path(&dir.path().join("design.json"));
            fs::remove_file(&sibling).map_err(|e| folder::io_error("test", &sibling, e))?;
            if another_program_undoes_it {
                assert_eq!(load(dir.path())?.1, old);
            }
            if edits {
                ours.add_library("later")?;
            }
            assert_eq!(ours.save(dir.path())?, ours.design.revision()?);
            assert_eq!(snapshot(dir.path()), undisturbed(&ours.design)?);
        }
    }
    Ok(())
}

/// Something removes the new contents of a file after the commit and before the save has put them in place. The save can
/// then not be finished, so its design must not count as saved.
#[test]
fn a_save_that_loses_its_new_contents_does_not_call_the_design_saved() -> Result<()> {
    let (old, new) = versions()?;
    // The contents of all files are lost before any is in place, or those of one while it is blocked this many times.
    for denials in [0, 1, u32::MAX] {
        let all = denials == 0;
        let dir = project(&old)?;
        let mut ours = Program::open(dir.path())?;
        ours.design = new.clone();
        let siblings = ["design.json", "libraries/L3.json"].map(|path| folder::temporary_path(&folder::document_path(dir.path(), path)));
        let lost = siblings[0].clone();
        let (mut left, mut lose) = (denials, Some(lost));
        let (mut patience, _) = rehearse(
            move |operation, _| {
                let denied = left > 0 && *operation == (Step::Rename, "design.json".to_string());
                left -= u32::from(denied);
                if denied { Fault::Denied(32) } else { Fault::None }
            },
            move |_| lose.take().iter().for_each(|lost| fs::remove_file(lost).unwrap()),
        );
        let contents = fs::read(dir.path().join("design.json")).unwrap();
        let removes_them = |at: &str| {
            if all && at == "committed" {
                siblings.iter().for_each(|sibling| fs::remove_file(sibling).unwrap());
            }
            Ok(())
        };
        let result = ours.save_through(dir.path(), &mut patience, &removes_them);
        assert_eq!(next_opening(dir.path()).ok(), all.then(|| old.clone()), "{result:?}");
        assert!(matches!(&result, Err(Refusal::Conflict { reason, .. }) if reason.contains("design.json.siliconcraft-tmp")), "{denials}: {result:?}");
        assert_eq!((ours.saved.revision()?, ours.saved.opens()), (old.revision()?, false), "{denials}");

        ours.add_library("later")?;
        if !all {
            // The other files are new already. Nobody but a person can finish the save now, who is told how.
            let result = ours.save(dir.path());
            let says = |reason: &str| reason.contains("design.json.siliconcraft-tmp") && reason.contains("once this file holds");
            assert!(matches!(&result, Err(Refusal::Conflict { reason, .. }) if says(reason)), "{result:?}");
            assert_eq!(fs::read(dir.path().join("design.json")).unwrap(), contents);
            fs::write(&siblings[0], texts(&new)?.remove("design.json").unwrap()).unwrap();
        }
        assert_eq!(ours.save(dir.path())?, ours.design.revision()?, "{denials}");
        assert_eq!(snapshot(dir.path()), undisturbed(&ours.design)?, "{denials}");
    }
    Ok(())
}

/// A network folder can do a rename, lose its answer and be asked again. It then says that there is nothing to rename.
#[test]
fn new_contents_that_a_failed_rename_put_in_place_are_not_lost() -> Result<()> {
    let (old, new) = versions()?;
    let dir = project(&old)?;
    let mut ours = Program::open(dir.path())?;
    ours.design = new.clone();
    let took_effect = |operation: &(Step, String), _: &Path| {
        if *operation == (Step::Rename, "design.json".to_string()) { Fault::TookEffect(2) } else { Fault::None }
    };
    let failed = reason(ours.save_through(dir.path(), &mut rehearse(took_effect, |_| {}).0, &|_| Ok(())));
    assert!(failed.contains(COMMITTED), "{failed}");
    assert_eq!((ours.saved.revision()?, next_opening(dir.path())?), (new.revision()?, new));
    Ok(())
}

/// A folder that is gone looks as if the files to remove were removed. That does not make the save final: a server that
/// loses its power comes back with the design from before.
#[test]
fn a_session_saves_on_after_its_folder_went_away_and_came_back_without_the_save() -> Result<()> {
    let (old, new) = versions()?;
    let (dir, away) = (project(&old)?, Scratch::new());
    let mut ours = Program::open(dir.path())?;
    ours.design = new.clone();
    // A save has the manifest open, and Windows does not move the folder of an open file. So this does what a save does.
    let edits = plan("test", dir.path(), None, &new, &mut Patience::new())?.edits;
    let patience = &mut Patience::new();
    let committed = journal::commit(dir.path(), &edits, patience, &|_| Ok(())).map_err(|uncommitted| uncommitted.refusal)?;
    let rename = |from: &Scratch, to: &Scratch| Patience::new().retry(Step::Rename, to.path(), || fs::rename(from.path(), to.path())).unwrap();
    rename(&dir, &away);
    // Nothing says that another program has removed a file.
    reason(committed.finish(dir.path(), patience, &|_| Ok(())));
    ours.saved.commit(&new, committed.journal, committed.is_final(dir.path(), patience));
    rename(&away, &dir);
    // One document in place makes the save final.
    assert!(!committed.is_final(dir.path(), patience));
    let removed = dir.path().join("libraries/L2.json");
    let contents = fs::read(&removed).unwrap();
    fs::remove_file(&removed).unwrap();
    assert!(committed.is_final(dir.path(), patience));
    fs::write(&removed, contents).unwrap();

    fs::remove_dir_all(dir.path().join(JOURNAL_DIR)).unwrap();
    assert_eq!(next_opening(dir.path())?, old);
    ours.add_library("later")?;
    assert_eq!(ours.save(dir.path())?, ours.design.revision()?);
    assert_eq!(snapshot(dir.path()), undisturbed(&ours.design)?);
    Ok(())
}

/// The design was saved before, and saving it again fails before it could look. It must not say that nothing was saved.
#[test]
fn saving_a_saved_design_again_does_not_call_it_unsaved() -> Result<()> {
    let (old, new) = versions()?;
    let blocked = |path: &'static str| {
        rehearse(move |operation, _| if operation.0 == Step::Read && operation.1 == path { Fault::Denied(32) } else { Fault::None }, |_| {}).0
    };
    for interrupted in [false, true] {
        let dir = project(&old)?;
        let mut ours = Program::open(dir.path())?;
        ours.design = new.clone();
        if interrupted {
            assert!(ours.save_through(dir.path(), &mut Patience::new(), &crash_at("published")).is_err());
            load(dir.path())?;
        } else {
            ours.save(dir.path())?;
        }
        for path in [PROJECT_FILE, "libraries/L1.json"] {
            let failed = reason(ours.save_through(dir.path(), &mut blocked(path), &|_| Ok(())));
            assert!(failed.contains(SAVED_BEFORE), "{interrupted} {path}: {failed}");
            // The message and the revision tell the same.
            assert_eq!((ours.saved.revision()?, next_opening(dir.path())?), (new.revision()?, new.clone()), "{interrupted} {path}");
        }
        assert_eq!(ours.save(dir.path())?, new.revision()?);
    }
    Ok(())
}

/// A save was committed with none of its files in place, and is not waiting any more. It was finished or undone, and a
/// save that fails before it can look must not go on counting the design as saved.
#[test]
fn a_save_that_may_have_been_undone_counts_as_unsaved_until_the_next_one_looks() -> Result<()> {
    let (old, new) = versions()?;
    for undone in [false, true] {
        for another_program_does_it in [false, true] {
            let context = format!("{undone} {another_program_does_it}");
            let dir = project(&old)?;
            let mut ours = Program::open(dir.path())?;
            ours.design = new.clone();
            assert!(reason(ours.save_through(dir.path(), &mut Patience::new(), &crash_at("committed"))).contains(COMMITTED), "{context}");
            assert_eq!(ours.saved.revision()?, new.revision()?, "{context}");
            if undone {
                fs::remove_file(dir.path().join("design.json.siliconcraft-tmp")).unwrap();
            }
            if another_program_does_it {
                load(dir.path())?;
            }
            // The save finishes or undoes the earlier one if no other program has, and then cannot read a file.
            let blocked = |operation: &(Step, String), _: &Path| {
                if *operation == (Step::Read, "libraries/L1.json".to_string()) { Fault::Denied(32) } else { Fault::None }
            };
            for _ in 0..2 {
                let failed = reason(ours.save_through(dir.path(), &mut rehearse(blocked, |_| {}).0, &|_| Ok(())));
                assert!(failed.contains(UNKNOWN), "{context}: {failed}");
                assert_eq!(next_opening(dir.path())?, if undone { old.clone() } else { new.clone() }, "{context}");
                assert_eq!((ours.saved.revision()?, ours.saved.opens()), (old.revision()?, false), "{context}");
            }
            assert_eq!(ours.save(dir.path())?, new.revision()?, "{context}");
            assert_eq!((ours.saved.revision()?, ours.saved.opens()), (new.revision()?, true), "{context}");
            assert_eq!(snapshot(dir.path()), undisturbed(&new)?, "{context}");
        }
    }
    Ok(())
}

/// Looking for what earlier saves left behind is a courtesy, and must not use up the waiting that the save needs.
#[test]
fn a_folder_that_cannot_be_listed_does_not_fail_the_save() -> Result<()> {
    let (old, new) = versions()?;
    let dir = project(&old)?;
    let mut ours = Program::open(dir.path())?;
    ours.design = new;
    let mut blocked = false;
    let (mut patience, _) = rehearse(
        move |operation, _| match operation {
            (Step::Read, path) if path.is_empty() => Fault::Denied(5),
            (Step::Rename, path) if path == "design.json" && !std::mem::replace(&mut blocked, true) => Fault::Denied(32),
            _ => Fault::None,
        },
        |_| {},
    );
    assert_eq!(ours.save_through(dir.path(), &mut patience, &|_| Ok(()))?, ours.design.revision()?);
    assert_eq!(snapshot(dir.path()), undisturbed(&ours.design)?);
    Ok(())
}

/// Another program puts the design from before the failed save back. That is its own decision, and not a save
/// that was undone, once one of the new documents was in place or this session has seen the new design.
#[test]
fn an_earlier_design_that_another_program_puts_back_is_not_overwritten() -> Result<()> {
    let (old, new) = versions()?;
    let restored = undisturbed(&old)?;
    let restore = |dir: &Path| {
        assert_eq!(load(dir)?.1, new);
        save(dir, &old)
    };
    for failed_at in ["published", "durable", "completed"] {
        let dir = project(&old)?;
        let mut ours = Program::open(dir.path())?;
        ours.design = new.clone();
        assert!(ours.save_through(dir.path(), &mut Patience::new(), &crash_at(failed_at)).is_err());
        restore(dir.path())?;
        ours.add_library("later")?;
        let result = ours.save(dir.path());
        assert!(matches!(result, Err(Refusal::Conflict { .. })), "{failed_at}: {result:?}");
        assert_eq!(snapshot(dir.path()), restored);
    }

    let dir = project(&old)?;
    let mut ours = Program::open(dir.path())?;
    ours.design = new.clone();
    assert!(ours.save_through(dir.path(), &mut Patience::new(), &crash_at("committed")).is_err());
    ours.add_library("later")?;
    // This save finds the new design in the folder, and fails before its own commit.
    assert!(reason(ours.save_through(dir.path(), &mut Patience::new(), &crash_at("prepared"))).contains(NOTHING_SAVED));
    restore(dir.path())?;
    assert!(matches!(ours.save(dir.path()), Err(Refusal::Conflict { .. })));
    assert_eq!(snapshot(dir.path()), restored);
    Ok(())
}

/// Another program changes a document while the save puts its files in place.
#[test]
fn a_session_saves_on_once_a_document_that_stopped_its_save_is_put_right() -> Result<()> {
    let (old, new) = versions()?;
    for (put_back_new, edits) in [(false, false), (false, true), (true, false), (true, true)] {
        let dir = project(&old)?;
        let mut ours = Program::open(dir.path())?;
        ours.design = new.clone();
        let target = dir.path().join("design.json");
        let foreign = target.clone();
        let mut left = 1;
        let (mut patience, _) = rehearse(
            move |operation, _| {
                let denied = left > 0 && *operation == (Step::Rename, "design.json".to_string());
                left -= i32::from(denied);
                if denied { Fault::Denied(32) } else { Fault::None }
            },
            move |_| write(&foreign, "written by another program").unwrap(),
        );
        for later in if edits { &["", "later", "last"][..] } else { &[""] } {
            let result = if later.is_empty() {
                ours.save_through(dir.path(), &mut patience, &|_| Ok(()))
            } else {
                ours.add_library(later)?;
                ours.save(dir.path())
            };
            let named =
                matches!(&result, Err(Refusal::Conflict { reason, .. }) if reason.contains("design.json") && reason.contains("once this file holds"));
            assert!(named, "{result:?}");
            assert_eq!(fs::read_to_string(&target).ok().as_deref(), Some("written by another program"));
            // The project does not open, so the edits count as unsaved.
            assert!(next_opening(dir.path()).is_err());
            assert_eq!(ours.saved.revision()?, old.revision()?);
        }
        let contents = texts(if put_back_new { &new } else { &old })?.remove("design.json").unwrap();
        fs::write(&target, contents).map_err(|e| folder::io_error("test", &target, e))?;
        assert_eq!(next_opening(dir.path())?, new);
        assert_eq!(ours.save(dir.path())?, ours.design.revision()?);
        assert_eq!(snapshot(dir.path()), undisturbed(&ours.design)?);
        assert_eq!(leftovers(dir.path()), Vec::<String>::new());
    }
    Ok(())
}

/// The save is committed and fails, and the design counts as saved. Then another program changes one of its files, and
/// the project does not open any more until a person puts that right.
#[test]
fn a_committed_design_counts_as_unsaved_while_another_program_keeps_the_project_from_opening() -> Result<()> {
    let (old, new) = versions()?;
    let sibling = format!("libraries/L3.json{}", folder::TEMP_SUFFIX);
    // Where the save stops, what another program then changes or removes, and what the project needs to open again.
    let changes = [
        ("committed", "design.json", Some("written by another program"), texts(&old)?.remove("design.json")),
        ("published", "design.json", Some("written by another program"), texts(&new)?.remove("design.json")),
        ("durable", "libraries/L3.json", Some("written by another program"), texts(&new)?.remove("libraries/L3.json")),
        ("published", sibling.as_str(), None, texts(&new)?.remove("libraries/L3.json")),
    ];
    for (failed_at, changed, contents, right) in changes {
        for edits in [false, true] {
            let context = format!("{failed_at} {changed} {edits}");
            let dir = project(&old)?;
            let mut ours = Program::open(dir.path())?;
            ours.design = new.clone();
            assert!(reason(ours.save_through(dir.path(), &mut power::one_thread(), &crash_at(failed_at))).contains(COMMITTED), "{context}");
            assert_eq!((ours.saved.revision()?, ours.saved.opens()), (new.revision()?, true), "{context}");
            let target = folder::document_path(dir.path(), changed);
            contents
                .map_or_else(|| fs::remove_file(&target), |contents| fs::write(&target, contents))
                .map_err(|e| folder::io_error("test", &target, e))?;
            if edits {
                ours.add_library("later")?;
            }
            let stopped = snapshot(dir.path());
            for _ in 0..2 {
                let result = ours.save(dir.path());
                assert!(matches!(result, Err(Refusal::Conflict { .. })), "{context}: {result:?}");
                assert!(next_opening(dir.path()).is_err(), "{context}");
                assert_eq!((ours.saved.revision()?, ours.saved.opens()), (old.revision()?, false), "{context}");
                assert_eq!(snapshot(dir.path()), stopped, "{context}");
            }

            fs::write(&target, right.as_deref().unwrap_or_default()).map_err(|e| folder::io_error("test", &target, e))?;
            assert_eq!(next_opening(dir.path())?, new, "{context}");
            assert_eq!(ours.save(dir.path())?, ours.design.revision()?, "{context}");
            assert_eq!((ours.saved.revision()?, ours.saved.opens()), (ours.design.revision()?, true), "{context}");
            assert_eq!(snapshot(dir.path()), undisturbed(&ours.design)?, "{context}");
        }
    }
    Ok(())
}

/// Every file error of a checked save says what became of the design, also one that comes before the save has
/// looked at the folder.
#[test]
fn a_save_that_cannot_even_begin_says_what_the_folder_holds() -> Result<()> {
    let (old, new) = versions()?;
    let cannot_lock = || rehearse(|operation, _| if operation.1 == PROJECT_FILE { Fault::Denied(32) } else { Fault::None }, |_| {}).0;
    let dir = project(&old)?;
    let mut ours = Program::open(dir.path())?;
    ours.design = new;
    let failed = reason(ours.save_through(dir.path(), &mut cannot_lock(), &|_| Ok(())));
    assert!(failed.contains(NOTHING_SAVED), "{failed}");
    assert!(ours.save_through(dir.path(), &mut Patience::new(), &crash_at("committed")).is_err());
    let failed = reason(ours.save_through(dir.path(), &mut cannot_lock(), &|_| Ok(())));
    assert!(failed.contains(COMMITTED), "{failed}");
    // Another program finishes the save, which this one cannot see.
    load(dir.path())?;
    let failed = reason(ours.save_through(dir.path(), &mut cannot_lock(), &|_| Ok(())));
    assert!(failed.contains(UNKNOWN), "{failed}");
    ours.add_library("later")?;
    let failed = reason(ours.save_through(dir.path(), &mut cannot_lock(), &|_| Ok(())));
    assert!(failed.contains(NOTHING_SAVED), "{failed}");
    ours.save(dir.path())?;
    assert_eq!(snapshot(dir.path()), undisturbed(&ours.design)?);
    Ok(())
}

#[test]
fn folders_that_a_save_could_not_remove_are_taken_away_by_the_next_one() -> Result<()> {
    let (old, new) = versions()?;
    let dir = project(&old)?;
    // Not quite the names that saves use, and a file with such a name.
    let kept = [".siliconcraft-save-retired-1", ".siliconcraft-save-retired-1-b", ".siliconcraft-stage-", ".siliconcraft-stage-1-2-3"];
    for name in kept {
        let folder = dir.path().join(name);
        fs::create_dir(&folder).map_err(|e| folder::io_error("test", &folder, e))?;
        write(&folder.join("notes.txt"), "mine")?;
    }
    write(&dir.path().join(".siliconcraft-stage-7-7"), "a file")?;
    let mut ours = Program::open(dir.path())?;
    let stays = |prefix: &'static str| {
        let fault = move |operation: &(Step, String), _: &Path| {
            if operation.0 == Step::Discard && operation.1 == prefix.trim_end_matches('-') { Fault::Denied(145) } else { Fault::None }
        };
        rehearse(fault, |_| {}).0
    };
    let left = |prefix: &str| {
        let count = |name: &String| name.strip_prefix(prefix).is_some_and(|rest| rest.starts_with(&std::process::id().to_string()));
        leftovers(dir.path()).iter().filter(|name| count(name)).count()
    };
    ours.design = new;
    // A save that failed leaves its staging folder, and one that succeeded its journal.
    assert!(ours.save_through(dir.path(), &mut stays(STAGE_PREFIX), &crash_at("prepared")).is_err());
    assert_eq!((left(STAGE_PREFIX), left(RETIRED_PREFIX)), (1, 0));
    ours.save_through(dir.path(), &mut stays(RETIRED_PREFIX), &|_| Ok(()))?;
    assert_eq!((left(STAGE_PREFIX), left(RETIRED_PREFIX)), (0, 1));
    ours.save(dir.path())?;
    assert_eq!(left(RETIRED_PREFIX), 1, "a save without a change leaves the folder as it is");
    ours.add_library("later")?;
    ours.save(dir.path())?;
    assert_eq!((left(STAGE_PREFIX), left(RETIRED_PREFIX)), (0, 0));

    assert!(dir.path().join(".siliconcraft-stage-7-7").is_file());
    for name in kept {
        assert!(dir.path().join(name).join("notes.txt").is_file(), "{name}");
    }
    Ok(())
}

/// Programs that hold a file open for real, judged by the rules of Windows.
#[cfg(windows)]
#[test]
fn a_session_saves_on_after_another_program_held_a_file_open() -> Result<()> {
    use std::os::windows::fs::OpenOptionsExt;

    let (old, new) = versions()?;
    // This program lets others read and write the file but not take it away, or lets them do nothing.
    for share in [1 | 2, 0] {
        for held in ["design.json", "libraries/L2.json"] {
            let dir = project(&old)?;
            let mut ours = Program::open(dir.path())?;
            ours.design = new.clone();
            let path = folder::document_path(dir.path(), held);
            let holder = Mutex::new(None);
            let opens_it = |at: &str| {
                if at == "checked" {
                    *holder.lock().unwrap() = Some(OpenOptions::new().read(true).share_mode(share).open(&path).unwrap());
                }
                Ok(())
            };
            // A denial that lasts is not worth waiting for in a test.
            let impatient = || Patience::rehearsed(true, |_| Fault::None);
            let failed = reason(ours.save_through(dir.path(), &mut impatient(), &opens_it));
            assert!(failed.contains(held.rsplit('/').next().unwrap_or(held)) && failed.contains(COMMITTED), "{share} {held}: {failed}");
            assert_eq!(ours.saved.revision()?, new.revision()?);
            ours.add_library("later")?;
            let failed = reason(ours.save_through(dir.path(), &mut impatient(), &|_| Ok(())));
            assert!(failed.contains(EARLIER_FIRST), "{share} {held}: {failed}");

            drop(holder);
            assert_eq!(ours.save(dir.path())?, ours.design.revision()?);
            assert_eq!(snapshot(dir.path()), undisturbed(&ours.design)?);
        }
    }
    Ok(())
}
