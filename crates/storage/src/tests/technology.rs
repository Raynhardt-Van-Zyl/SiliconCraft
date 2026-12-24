//! Adding a technology lock to a project that was made without one.

use super::denials::{leftovers, reason, rehearse};
use super::*;
use crate::retry::Fault;

const NOTHING: &str = "; nothing was added. Add the package again once this is solved.";
const ALL_THE_SAME: &str = "; the project has the package all the same, but a power loss can still take it away again. Add it again to make sure.";
const UNKNOWN: &str = "; it is not known whether the package was added. Add it again to make sure.";

/// A program that has the project open.
pub(super) struct Program {
    identity: ProjectIdentity,
    saved: SavedDesign,
    design: Database,
}

impl Program {
    pub(super) fn open(dir: &Path) -> Result<Self> {
        let (identity, design, _) = load_with_technology(dir)?;
        Ok(Self { identity, saved: SavedDesign::new(design.clone()), design })
    }

    fn add(&mut self, dir: &Path, lock: &PdkLock) -> Result<()> {
        add_technology(dir, &mut self.identity, &mut self.saved, lock)
    }

    pub(super) fn add_through(&mut self, dir: &Path, patience: &mut Patience) -> Result<()> {
        add_technology_with(dir, &mut self.identity, &mut self.saved, &technology(), patience, &|_| Ok(()))
    }

    /// Save this design, but stop after the commit.
    pub(super) fn cut_off(&mut self, dir: &Path, design: &Database) -> Result<Revision> {
        self.design = design.clone();
        save_with(dir, Some((&self.identity, &mut self.saved)), design, &mut Patience::new(), &crash_at("committed"))
    }

    /// Edit the design and save it.
    pub(super) fn edit(&mut self, dir: &Path, name: &str) -> Result<Revision> {
        self.design.create_library(name)?;
        save_checked(dir, &self.identity, &mut self.saved, &self.design)
    }
}

/// A saved project without a technology lock.
pub(super) fn unbound(database: &Database) -> Result<Scratch> {
    let dir = Scratch::new();
    create(dir.path(), &manifest())?;
    save(dir.path(), database)?;
    Ok(dir)
}

/// The files of a project that has no lock, with this one.
fn with_lock(mut files: Vec<(String, Vec<u8>)>, lock: &PdkLock) -> Vec<(String, Vec<u8>)> {
    files.push((TECHNOLOGY_LOCK.into(), toml::to_string(lock).unwrap().into_bytes()));
    files.sort();
    files
}

fn other_packages() -> [PdkLock; 3] {
    let first = technology();
    [
        PdkLock { name: "other".into(), ..first.clone() },
        PdkLock { version: "2026.2".into(), ..first.clone() },
        PdkLock { sha256: "cd".repeat(32), ..first },
    ]
}

#[test]
fn a_project_without_a_lock_gets_one_and_nothing_else_changes() -> Result<()> {
    let dir = unbound(&design()?)?;
    let expected = with_lock(snapshot(dir.path()), &technology());
    let mut program = Program::open(dir.path())?;
    program.design.create_library("unsaved")?;
    program.add(dir.path(), &technology())?;
    assert_eq!(snapshot(dir.path()), expected);
    assert_eq!((program.identity.technology(), program.saved.revision()?), (Some(&technology()), design()?.revision()?));
    // It is the lock of a project that was made with the package.
    let made = Scratch::new();
    create_with_technology(made.path(), &manifest(), &technology())?;
    assert_eq!(fs::read(made.path().join(TECHNOLOGY_LOCK)).unwrap(), fs::read(dir.path().join(TECHNOLOGY_LOCK)).unwrap());

    // The same package again changes nothing, and another one is refused with the one that is there.
    for again in [&mut Program::open(dir.path())?, &mut program] {
        again.add(dir.path(), &PdkLock { sha256: technology().sha256.to_uppercase(), ..technology() })?;
        for other in other_packages() {
            let has = format!("the project has the PDK package \"sky130\" version \"2026.1\" (SHA-256 {}) already", technology().sha256);
            assert_eq!(again.add(dir.path(), &other), Err(Refusal::conflict("storage::add_technology", has)));
        }
        assert_eq!(again.identity.technology(), Some(&technology()));
        assert_eq!(snapshot(dir.path()), expected);
    }
    let revision = program.edit(dir.path(), "later")?;
    let (_, opened, lock) = load_with_technology(dir.path())?;
    assert_eq!((opened.revision()?, opened, lock), (revision, program.design, Some(technology())));
    Ok(())
}

/// What another program can do to a project between its opening and the addition.
type Change = fn(&Path) -> Result<()>;

#[test]
fn a_project_that_is_not_the_one_that_was_opened_gets_no_lock() -> Result<()> {
    let cases: [(Change, &str); 6] = [
        (|dir| Program::open(dir)?.edit(dir, "theirs").map(drop), "the saved design differs from the one opened or last saved here"),
        (|dir| Program::open(dir)?.add(dir, &other_packages()[1]), "\"2026.2\" (SHA-256 abab"),
        (|dir| write(&dir.join(TECHNOLOGY_LOCK), "{ not TOML"), "technology.lock"),
        (|dir| write(&dir.join(PROJECT_FILE), &toml::to_string(&ProjectManifest { name: "other".into(), ..manifest() }).unwrap()), "manifest"),
        (|dir| write(&dir.join("design.json"), "{ not JSON"), "design.json"),
        (
            |dir| {
                fs::remove_dir_all(dir).map_err(|e| folder::io_error("test", dir, e))?;
                create(dir, &manifest())?;
                save(dir, &design()?).map(drop)
            },
            "changed or was replaced since opening",
        ),
    ];
    for (change, expected) in cases {
        let dir = unbound(&design()?)?;
        let mut program = Program::open(dir.path())?;
        change(dir.path())?;
        let theirs = snapshot(dir.path());
        for _ in 0..2 {
            let refusal = program.add(dir.path(), &technology()).unwrap_err();
            assert!(!matches!(refusal, Refusal::Io { .. }) && refusal.to_string().contains(expected), "{expected}: {refusal}");
        }
        assert_eq!(snapshot(dir.path()), theirs, "{expected}");
        assert_eq!(program.identity.technology(), None);
    }

    // Nor does the lock come back that a program has removed since.
    let dir = unbound(&design()?)?;
    let mut program = Program::open(dir.path())?;
    program.add(dir.path(), &technology())?;
    fs::remove_file(dir.path().join(TECHNOLOGY_LOCK)).map_err(|e| folder::io_error("test", dir.path(), e))?;
    let refused = program.add(dir.path(), &technology());
    assert!(matches!(&refused, Err(Refusal::Conflict { reason, .. }) if reason.contains("changed since opening")), "{refused:?}");
    assert_eq!(read_optional_lock(dir.path())?, None);
    Ok(())
}

#[test]
fn a_session_from_before_can_neither_save_nor_put_another_lock_there() -> Result<()> {
    let dir = unbound(&design()?)?;
    let (mut first, mut second, mut third) = (Program::open(dir.path())?, Program::open(dir.path())?, Program::open(dir.path())?);
    first.add(dir.path(), &technology())?;
    let bound = snapshot(dir.path());
    let refused = second.edit(dir.path(), "second");
    assert!(matches!(&refused, Err(Refusal::Conflict { reason, .. }) if reason.contains(TECHNOLOGY_LOCK)), "{refused:?}");
    let refused = second.add(dir.path(), &other_packages()[0]);
    assert!(
        matches!(&refused, Err(Refusal::Conflict { reason, .. }) if reason.ends_with("Another program has added it since this session opened the project")),
        "{refused:?}"
    );
    assert_eq!(snapshot(dir.path()), bound);
    // If it is the package that this session wanted, there is nothing left to do.
    third.add(dir.path(), &technology())?;
    assert_eq!((snapshot(dir.path()), third.identity.technology()), (bound, Some(&technology())));
    third.edit(dir.path(), "third")?;

    // Of two that come at the same time, one is told of the other.
    let dir = unbound(&design()?)?;
    let both_ready = Barrier::new(2);
    let results = thread::scope(|scope| {
        let [first, second] = [technology(), other_packages()[1].clone()].map(|lock| {
            let (dir, both_ready) = (dir.path(), &both_ready);
            scope.spawn(move || {
                let mut program = Program::open(dir)?;
                both_ready.wait();
                program.add(dir, &lock).map(|()| lock)
            })
        });
        [first.join().unwrap(), second.join().unwrap()]
    });
    let added: Vec<_> = results.iter().flatten().collect();
    assert_eq!(added, [&read_lock(dir.path())?], "{results:?}");
    assert!(results.iter().any(|result| matches!(result, Err(Refusal::Conflict { .. }))), "{results:?}");
    assert_eq!(leftovers(dir.path()), Vec::<String>::new());
    Ok(())
}

/// A save was cut off, of this session or of another program, and then a package is added.
#[test]
fn an_interrupted_save_is_finished_first() -> Result<()> {
    for own in [true, false] {
        let dir = unbound(&design()?)?;
        let mut program = Program::open(dir.path())?;
        let mut other = Program::open(dir.path())?;
        let mut edited = design()?;
        edited.create_library("cut off")?;
        let cut_off = if own { &mut program } else { &mut other }.cut_off(dir.path(), &edited);
        assert!(matches!(cut_off, Err(Refusal::Io { .. })), "{cut_off:?}");

        let result = program.add(dir.path(), &technology());
        assert_eq!(load(dir.path())?.1, edited);
        assert_eq!(leftovers(dir.path()), Vec::<String>::new());
        if own {
            result?;
            assert_eq!((read_lock(dir.path())?, program.saved.revision()?), (technology(), edited.revision()?));
            program.edit(dir.path(), "later")?;
        } else {
            // This session has not seen the design of the other one.
            assert!(matches!(result, Err(Refusal::Conflict { .. })), "{result:?}");
            assert_eq!(read_optional_lock(dir.path())?, None);
        }
    }
    Ok(())
}

/// The file operations of an addition, each denied for a moment, done with an error, and denied for good.
#[test]
fn an_addition_survives_brief_denials_and_a_lasting_one_changes_nothing() -> Result<()> {
    let dir = unbound(&design()?)?;
    let before = snapshot(dir.path());
    let expected = with_lock(before.clone(), &technology());
    let (mut patience, log) = rehearse(|_, _| Fault::None, |_| {});
    Program::open(dir.path())?.add_through(dir.path(), &mut patience)?;
    let mut tried = log.borrow().tried().to_vec();
    tried.sort_by_key(|operation| format!("{operation:?}"));
    tried.dedup();
    let own: Vec<_> = tried.iter().filter(|(_, path)| path.starts_with(TECHNOLOGY_LOCK)).map(|(step, path)| format!("{step:?} {path}")).collect();
    assert_eq!(own, ["Read technology.lock", "Rename technology.lock", "Write technology.lock.siliconcraft-tmp"]);

    for operation in &tried {
        for fault in [Fault::Denied(5), Fault::TookEffect(32)] {
            let dir = unbound(&design()?)?;
            let hit = operation.clone();
            let mut first = true;
            let deny =
                move |operation: &denials::Operation, _: &Path| if *operation == hit && std::mem::take(&mut first) { fault } else { Fault::None };
            let (mut patience, _) = rehearse(deny, |_| {});
            Program::open(dir.path())?.add_through(dir.path(), &mut patience)?;
            assert_eq!(snapshot(dir.path()), expected, "{operation:?} {fault:?}");
        }

        let dir = unbound(&design()?)?;
        let mut program = Program::open(dir.path())?;
        let hit = operation.clone();
        let (mut patience, _) = rehearse(move |operation, _| if *operation == hit { Fault::Denied(5) } else { Fault::None }, |_| {});
        let result = program.add_through(dir.path(), &mut patience);
        // The only one that an addition can do without is the look for what earlier saves have left behind.
        if *operation == (Step::Read, String::new()) {
            result?;
            continue;
        }
        let reason = reason(result);
        assert!(reason.contains(operation.1.rsplit('/').next().unwrap()) && reason.ends_with(NOTHING), "{operation:?}: {reason}");
        assert_eq!((snapshot(dir.path()), program.identity.technology()), (before.clone(), None), "{operation:?}");
        // The session goes on, and the next attempt succeeds.
        program.add(dir.path(), &technology())?;
        assert_eq!(snapshot(dir.path()), expected, "{operation:?}");
    }
    Ok(())
}

/// An error that no waiting helps against. After the rename has been done, or when nobody can tell, the message says so.
#[test]
fn a_rename_that_fails_says_what_became_of_it() -> Result<()> {
    const DEVICE_ERROR: i32 = 1117;
    let before = snapshot(unbound(&design()?)?.path());
    let failing = |fault: Fault, blocks: bool| -> Result<(Scratch, Program, String)> {
        let dir = unbound(&design()?)?;
        let mut program = Program::open(dir.path())?;
        let fail = move |operation: &denials::Operation, path: &Path| {
            if *operation != (Step::Rename, TECHNOLOGY_LOCK.into()) {
                return Fault::None;
            }
            if blocks {
                fs::create_dir(path).unwrap();
            }
            fault
        };
        let (mut patience, _) = rehearse(fail, |_| {});
        let reason = reason(program.add_through(dir.path(), &mut patience));
        Ok((dir, program, reason))
    };

    let (dir, program, reason) = failing(Fault::Denied(DEVICE_ERROR), false)?;
    assert!(reason.ends_with(NOTHING), "{reason}");
    assert_eq!((snapshot(dir.path()), program.identity.technology()), (before.clone(), None));

    let (dir, mut program, reason) = failing(Fault::TookEffect(DEVICE_ERROR), false)?;
    assert!(reason.ends_with(ALL_THE_SAME), "{reason}");
    assert_eq!((snapshot(dir.path()), program.identity.technology()), (with_lock(before, &technology()), Some(&technology())));
    program.edit(dir.path(), "later")?;

    // A folder has the name of the lock, so nobody can read what became of it.
    let (dir, mut program, reason) = failing(Fault::Denied(DEVICE_ERROR), true)?;
    assert!(reason.ends_with(UNKNOWN), "{reason}");
    assert_eq!((leftovers(dir.path()), program.identity.technology()), (Vec::new(), None));
    fs::remove_dir(dir.path().join(TECHNOLOGY_LOCK)).map_err(|e| folder::io_error("test", dir.path(), e))?;
    program.add(dir.path(), &technology())?;
    assert_eq!(read_lock(dir.path())?, technology());
    Ok(())
}

/// A disk or a network share goes away at the rename. What is on it then looks as if it did not exist, so a lock that is not
/// found proves nothing.
#[test]
fn it_is_not_known_whether_a_lock_is_on_a_disk_that_is_gone() -> Result<()> {
    for took_effect in [true, false] {
        let dir = unbound(&design()?)?;
        let mut program = Program::open(dir.path())?;
        let root = dir.path().to_path_buf();
        let goes_away = move |operation: &denials::Operation, path: &Path| {
            if *operation != (Step::Rename, TECHNOLOGY_LOCK.into()) {
                return Fault::None;
            }
            if took_effect {
                fs::rename(folder::temporary_path(path), path).unwrap();
            }
            fs::remove_dir_all(&root).unwrap();
            Fault::Denied(64)
        };
        let (mut patience, _) = rehearse(goes_away, |_| {});
        let reason = reason(program.add_through(dir.path(), &mut patience));
        assert!(!dir.path().exists() && reason.ends_with(UNKNOWN), "{took_effect}: {reason}");
        assert_eq!(program.identity.technology(), None);
    }
    Ok(())
}

/// Git or an editor puts a lock there without asking for the lock on the project: while the design is read, and
/// while the rename waits.
#[test]
fn a_lock_that_appears_during_an_addition_is_left_alone() -> Result<()> {
    let theirs = toml::to_string(&other_packages()[0]).unwrap();
    for at in [(Step::Read, "design.json"), (Step::Rename, TECHNOLOGY_LOCK)] {
        let dir = unbound(&design()?)?;
        let mut program = Program::open(dir.path())?;
        let (lock, text) = (dir.path().join(TECHNOLOGY_LOCK), theirs.clone());
        let appears = move |operation: &denials::Operation, _: &Path| {
            if (operation.0, operation.1.as_str()) != at || lock.exists() {
                return Fault::None;
            }
            fs::write(&lock, &text).unwrap();
            if at.0 == Step::Rename { Fault::Denied(5) } else { Fault::None }
        };
        let (mut patience, log) = rehearse(move |operation, path| appears(operation, path), |_| {});
        let refused = program.add_through(dir.path(), &mut patience);
        assert!(matches!(&refused, Err(Refusal::Conflict { reason, .. }) if reason.contains("changed since opening")), "{at:?}: {refused:?}");
        assert_eq!(read_lock(dir.path())?, other_packages()[0], "{at:?}: {:?}", log.borrow().tried());
        assert_eq!((leftovers(dir.path()), program.identity.technology()), (Vec::new(), None), "{at:?}");
    }
    Ok(())
}

#[test]
fn what_an_addition_that_was_cut_off_left_behind_is_removed_by_the_next_one_or_the_next_save() -> Result<()> {
    for saves in [false, true] {
        let dir = unbound(&design()?)?;
        let mut program = Program::open(dir.path())?;
        write(&folder::temporary_path(&dir.path().join(TECHNOLOGY_LOCK)), "name = \"cut o")?;
        if saves {
            program.edit(dir.path(), "later")?;
        } else {
            program.add(dir.path(), &technology())?;
        }
        assert_eq!(leftovers(dir.path()), Vec::<String>::new());
        assert_eq!(read_optional_lock(dir.path())?, (!saves).then(technology));
    }
    Ok(())
}
