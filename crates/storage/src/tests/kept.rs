//! Saves that keep what they replace. The project as it was is then in a folder of its own (ADR 0008).

use super::denials::{leftovers, reason, rehearse};
use super::*;
use crate::kept::GIT_IGNORE;
use crate::retry::Fault;

type Files = Vec<(String, Vec<u8>)>;

pub(super) fn replace(dir: &Path, database: &Database, patience: &mut Patience, checkpoint: journal::Checkpoint<'_>) -> Result<Option<String>> {
    save_and_keep(dir, None, database, true, patience, checkpoint).map(|(_, kept)| kept)
}

/// The files that a copy has of a project with these.
pub(super) fn copy_of(files: &Files) -> Files {
    let is_copied = |path: &str| [PROJECT_FILE, TECHNOLOGY_LOCK].contains(&path) || folder::is_document_path(path);
    let mut copy: Files = files.iter().filter(|(path, _)| is_copied(path)).cloned().collect();
    copy.push((".gitignore".into(), GIT_IGNORE.into()));
    copy.sort();
    copy
}

fn project(database: &Database) -> Result<Scratch> {
    let dir = Scratch::new();
    create_with_technology(dir.path(), &manifest(), &technology())?;
    save(dir.path(), database)?;
    Ok(dir)
}

/// The design with one more library, so that some of its files change and others do not.
fn next(design: &Database) -> Result<Database> {
    let mut next = design.clone();
    next.create_library("next")?;
    Ok(next)
}

#[test]
fn a_replaced_design_is_in_a_project_of_its_own() -> Result<()> {
    let (old, new) = (design()?, next(&design()?)?);
    let dir = project(&old)?;
    let others = [("notes.md", "by hand\r\n"), ("layouts/notes.txt", "about a layout"), ("layouts/V3.json~HEAD", "from Git"), ("before-merge-x", "")];
    for (path, text) in others {
        write(&dir.path().join(path), text)?;
    }
    let before = snapshot(dir.path());
    let (identity, opened, _) = load_with_technology(dir.path())?;
    assert_eq!(last_kept(dir.path())?, None);
    assert_eq!(replace_design(dir.path(), Some((&identity, &mut knows(&opened))), &new)?.as_deref(), Some("before-merge-1"));
    let first = snapshot(&dir.path().join("before-merge-1"));
    assert_eq!(first, copy_of(&before));
    // Git reads the last lines of the file, and the first ones are for the person.
    assert!(GIT_IGNORE.ends_with("\n*\n") && GIT_IGNORE.lines().rev().skip(1).all(|line| line.starts_with('#')));
    let (kept, design, lock) = load_with_technology(&dir.path().join("before-merge-1"))?;
    assert_eq!((kept.manifest(), design, lock), (&manifest(), old.clone(), Some(technology())));
    assert_eq!(load(dir.path())?.1, new);

    // There is nothing to keep if nothing is replaced.
    let after = snapshot(dir.path());
    assert_eq!(replace_design(dir.path(), None, &new)?, None);
    assert_eq!(snapshot(dir.path()), after);

    // Damage of any kind is kept to the byte, and the first copy stays as it is.
    write(&dir.path().join("design.json"), "{\r\n<<<<<<< HEAD\r\n")?;
    write(&dir.path().join("layouts/V003.json"), "\u{feff}no JSON")?;
    fs::remove_file(dir.path().join("libraries/L1.json")).map_err(|e| folder::io_error("test", dir.path(), e))?;
    let before = snapshot(dir.path());
    assert_eq!(replace_design(dir.path(), None, &old)?.as_deref(), Some("before-merge-2"));
    let kept = snapshot(&dir.path().join("before-merge-2"));
    let damaged = |files: &Files| files.iter().filter(|(_, bytes)| bytes.starts_with(b"{\r\n<<<") || bytes.starts_with(b"\xef\xbb\xbfno")).count();
    assert_eq!((damaged(&kept), &kept), (2, &copy_of(&before)));
    assert_eq!(snapshot(&dir.path().join("before-merge-1")), first);
    assert_eq!(last_kept(dir.path())?.as_deref(), Some("before-merge-2"));

    // Everything else is as it was.
    let found: Files = snapshot(dir.path()).into_iter().filter(|(path, _)| !path.starts_with("before-merge-") || path == "before-merge-x").collect();
    let mut expected: Files = texts(&old)?.into_iter().collect();
    expected.extend(before.into_iter().filter(|(path, _)| !folder::is_document_path(path) && !path.starts_with("before-merge-1/")));
    expected.sort();
    assert_eq!(found, expected);

    // Somebody has removed the file that every design has. The others are still theirs.
    fs::remove_file(dir.path().join("design.json")).map_err(|e| folder::io_error("test", dir.path(), e))?;
    let before = snapshot(dir.path());
    assert_eq!(replace_design(dir.path(), None, &new)?.as_deref(), Some("before-merge-3"));
    assert_eq!(snapshot(&dir.path().join("before-merge-3")), copy_of(&before));
    Ok(())
}

/// The names belong to the person, who can have used them or removed some of the folders.
#[test]
fn a_copy_gets_a_name_that_nothing_has() -> Result<()> {
    let dir = project(&design()?)?;
    let (taken, file) = (dir.path().join("before-merge-7"), dir.path().join("before-merge-8"));
    fs::create_dir(&taken).map_err(|e| folder::io_error("test", &taken, e))?;
    write(&file, "a list")?;
    assert_eq!(last_kept(dir.path())?.as_deref(), Some("before-merge-7"), "a file is no copy");
    let in_capitals = dir.path().join("BEFORE-MERGE-9");
    write(&in_capitals, "of the person")?;
    let expected = if dir.path().join("before-merge-9").exists() { "before-merge-10" } else { "before-merge-9" };
    assert_eq!(replace_design(dir.path(), None, &next(&design()?)?)?.as_deref(), Some(expected));
    assert_eq!((fs::read_dir(&taken).unwrap().count(), fs::read_to_string(&file).unwrap().as_str()), (0, "a list"));
    assert_eq!(fs::read_to_string(&in_capitals).unwrap(), "of the person");

    let highest = dir.path().join(format!("before-merge-{}", u64::MAX));
    fs::create_dir(&highest).map_err(|e| folder::io_error("test", &highest, e))?;
    let before = snapshot(dir.path());
    let refused = replace_design(dir.path(), None, &design()?);
    let expected = format!("{} has the highest number that such a folder can have. Give it another name and save again", highest.display());
    assert_eq!(refused, Err(Refusal::invalid("storage::save", expected)));
    assert_eq!((snapshot(dir.path()), leftovers(dir.path())), (before, vec![]));
    Ok(())
}

#[test]
fn a_copy_stays_only_if_something_can_have_been_replaced() -> Result<()> {
    let (old, new) = (design()?, next(&design()?)?);
    for (step, is_committed) in [
        ("kept", false),
        ("sibling", false),
        ("journal", false),
        ("checked", false),
        ("renamed", true),
        ("committed", true),
        ("published", true),
        ("durable", true),
        ("completed", true),
    ] {
        let dir = project(&old)?;
        let before = snapshot(dir.path());
        let refused = reason(replace(dir.path(), &new, &mut Patience::new(), &crash_at(step)));
        // There is no report of such a save, so its message has to say where the copy is.
        let place = format!(" The project as it was is in {}.", dir.path().join("before-merge-1").display());
        assert_eq!(refused.ends_with(&place), is_committed, "{step}: {refused}");
        if is_committed {
            assert_eq!(snapshot(&dir.path().join("before-merge-1")), copy_of(&before), "{step}");
            assert_eq!((load(dir.path())?.1, last_kept(dir.path())?.as_deref()), (new.clone(), Some("before-merge-1")), "{step}");
        } else {
            assert_eq!((snapshot(dir.path()), leftovers(dir.path())), (before, vec![]), "{step}");
        }
        // Whatever is there, another run ends with the design and a whole copy of what was there first.
        replace_design(dir.path(), None, &new)?;
        assert_eq!(load(dir.path())?.1, new);
        assert_eq!(load(&dir.path().join("before-merge-1"))?.1, old, "{step}");
    }
    Ok(())
}

/// The rename that commits the save reports an error although it took effect. The next program finishes that save, or undoes it
/// if its new contents are gone. So the copy stays, and the message names it.
#[test]
fn a_copy_stays_if_it_is_not_known_whether_the_save_is_committed() -> Result<()> {
    let (old, new) = (design()?, next(&design()?)?);
    for contents_stay in [false, true] {
        let dir = project(&old)?;
        let (before, copy) = (snapshot(dir.path()), dir.path().join("before-merge-1"));
        let mut commits = false;
        let (mut patience, _) = rehearse(
            move |(step, path), _| match step {
                Step::Rename if path == folder::JOURNAL_DIR => {
                    commits = true;
                    Fault::TookEffect(64)
                }
                Step::Discard if commits && contents_stay && path.ends_with(folder::TEMP_SUFFIX) => Fault::Denied(5),
                _ => Fault::None,
            },
            |_| {},
        );
        let refused = reason(replace(dir.path(), &new, &mut patience, &|_| Ok(())));
        assert!(refused.contains("it is not known whether the design was saved") && refused.contains(&copy.display().to_string()), "{refused}");
        assert_eq!(load(dir.path())?.1, if contents_stay { new.clone() } else { old.clone() });
        assert_eq!(snapshot(&copy), copy_of(&before));
    }
    Ok(())
}

/// Git or an editor does not know the lock of the project. What such a program writes is either in the copy or stays.
#[test]
fn a_file_that_changes_beside_the_copy_is_not_replaced() -> Result<()> {
    let (old, new) = (design()?, next(&design()?)?);
    // Before the files are copied, and when the copy is whole. The first change would be taken back by then, so that only the
    // copy differs from what the save replaces.
    for moment in [(Step::Reserve, ".siliconcraft-stage"), (Step::Rename, "before-merge-1")] {
        let dir = project(&old)?;
        let target = dir.path().join("design.json");
        let (foreign, original) = (target.clone(), fs::read_to_string(&target).unwrap());
        let mut is_first = true;
        let (mut patience, _) = rehearse(
            move |(step, path), _| {
                if is_first && (*step, path.as_str()) == moment {
                    is_first = false;
                    write(&foreign, "from another program").unwrap();
                } else if (*step, path.as_str()) == (Step::Rename, "before-merge-1") {
                    write(&foreign, &original).unwrap();
                }
                Fault::None
            },
            |_| {},
        );
        let refused = replace(dir.path(), &new, &mut patience, &|_| Ok(()));
        assert!(matches!(&refused, Err(Refusal::Conflict { reason, .. }) if reason.starts_with("design.json was changed")), "{refused:?}");
        assert_eq!(fs::read_to_string(&target).unwrap(), "from another program");
        assert_eq!((last_kept(dir.path())?, leftovers(dir.path())), (None, vec![]));
    }
    // A session knows the design that it has opened, and any other one is refused before there is a copy.
    let dir = project(&old)?;
    let (identity, opened, _) = load_with_technology(dir.path())?;
    save(dir.path(), &new)?;
    let before = snapshot(dir.path());
    assert!(matches!(replace_design(dir.path(), Some((&identity, &mut knows(&opened))), &design()?), Err(Refusal::Conflict { .. })));
    assert_eq!(snapshot(dir.path()), before);
    Ok(())
}

#[test]
fn a_copy_survives_brief_denials_and_a_lasting_one_changes_nothing() -> Result<()> {
    let (old, new) = (design()?, next(&design()?)?);
    // Every operation that the copy adds to a save, each denied alone.
    let copying = [
        (Step::Reserve, ".siliconcraft-stage"),
        (Step::Write, ".siliconcraft-stage/.gitignore"),
        (Step::Write, ".siliconcraft-stage/project.toml"),
        (Step::Read, "technology.lock"),
        (Step::Write, ".siliconcraft-stage/technology.lock"),
        (Step::CreateFolders, ".siliconcraft-stage/layouts"),
        (Step::Read, "layouts/V3.json"),
        (Step::Read, "before-merge-1"),
        (Step::Rename, "before-merge-1"),
    ];
    for (step, path) in copying {
        for (lasts, fault) in [(false, Fault::Denied as fn(i32) -> Fault), (false, Fault::TookEffect), (true, Fault::Denied)] {
            if (step, fault(5)) == (Step::Reserve, Fault::TookEffect(5)) {
                continue; // It leaves an empty folder, as every save does.
            }
            let dir = project(&old)?;
            let before = snapshot(dir.path());
            let mut left = if lasts { u32::MAX } else { 1 };
            let (mut patience, log) = rehearse(
                move |(tried, at), _| {
                    if left == 0 || (*tried, at.as_str()) != (step, path) {
                        return Fault::None;
                    }
                    left -= 1;
                    fault(32)
                },
                |_| {},
            );
            let result = replace(dir.path(), &new, &mut patience, &|_| Ok(()));
            assert!(log.borrow().tried().contains(&(step, path.to_owned())), "{step:?} {path} was not tried");
            if lasts {
                let reason = reason(result);
                assert!(
                    reason.ends_with("; nothing was saved, and the project has the design from before. Save again once this is solved."),
                    "{reason}"
                );
                assert_eq!(snapshot(dir.path()), before, "{step:?} {path}");
            } else {
                assert_eq!(result?.as_deref(), Some("before-merge-1"), "{step:?} {path}");
                assert_eq!(snapshot(&dir.path().join("before-merge-1")), copy_of(&before));
                assert_eq!(load(dir.path())?.1, new);
            }
            assert_eq!(leftovers(dir.path()), Vec::<String>::new(), "{step:?} {path}");
        }
    }
    Ok(())
}
