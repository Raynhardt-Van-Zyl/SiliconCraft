//! Interrupted saves of this and of the first version, and saves that cannot be done.

use std::collections::BTreeSet;

use proptest::prelude::*;
use siliconcraft_database::{Cell, LibraryId};

use super::*;
use crate::disk::record::{Operation, operations};
use crate::folder::{STAGE_PREFIX, TEMP_SUFFIX};
use crate::retry::{Event, Fault};

/// The journal that the first version of the save wrote: the previous and the new contents of every changed
/// document, and their paths.
pub(super) fn write_first_version(dir: &Path, old: &BTreeMap<String, Vec<u8>>, new: &BTreeMap<String, Vec<u8>>) {
    let journal = dir.join(JOURNAL_DIR);
    fs::create_dir(&journal).unwrap();
    let mut changes = Vec::new();
    for path in changed(old, new) {
        for (suffix, contents) in [("old", old.get(&path)), ("new", new.get(&path))] {
            if let Some(contents) = contents {
                fs::write(journal.join(format!("{}.{suffix}", changes.len())), contents).unwrap();
            }
        }
        changes.push(serde_json::json!({ "path": path, "before": old.contains_key(&path), "after": new.contains_key(&path) }));
    }
    fs::write(journal.join("journal.json"), serde_json::json!({ "version": 1, "changes": changes }).to_string()).unwrap();
}

fn changed(old: &BTreeMap<String, Vec<u8>>, new: &BTreeMap<String, Vec<u8>>) -> Vec<String> {
    let mut paths: Vec<_> = old.keys().chain(new.keys()).filter(|path| old.get(*path) != new.get(*path)).cloned().collect();
    paths.sort();
    paths.dedup();
    paths
}

/// A design with several cells, and a later version that changes, adds and removes documents in several folders.
fn versions(cells: usize) -> Result<(Database, Database)> {
    let mut old = Database::new()?;
    let library = old.create_library("lib")?;
    let mut layouts = Vec::new();
    for index in 0..cells {
        let cell = old.create_cell(library, &format!("cell_{index}"))?;
        layouts.push(old.add_view(cell, ViewKind::Layout)?);
        old.insert_shape(layouts[index], LayerId(1), rect(10, 10))?;
    }
    old.create_library("removed")?;
    let mut parts = old.to_parts();
    parts.libraries.retain(|library| library.name != "removed");
    let mut new = Database::from_parts(parts)?;
    for layout in layouts {
        new.insert_shape(layout, LayerId(2), rect(20, 20))?;
    }
    let added = new.create_library("added")?;
    let cell = new.create_cell(added, "cell")?;
    new.add_view(cell, ViewKind::Symbol)?;
    Ok((old, new))
}

fn project(database: &Database) -> Result<Scratch> {
    let dir = Scratch::new();
    create(dir.path(), &manifest())?;
    save(dir.path(), database)?;
    Ok(dir)
}

/// The files with a name that is reserved for saves.
fn leftovers(dir: &Path) -> Vec<String> {
    snapshot(dir).into_iter().map(|(name, _)| name).filter(|name| name.contains(".siliconcraft-")).collect()
}

fn publish_by_hand(dir: &Path, path: &str, new: &BTreeMap<String, Vec<u8>>) {
    let target = dir.join(path);
    match new.get(path) {
        Some(contents) => {
            fs::create_dir_all(target.parent().unwrap()).unwrap();
            fs::write(target, contents).unwrap();
        }
        None => fs::remove_file(target).unwrap(),
    }
}

#[test]
fn an_interrupted_save_of_the_first_version_is_finished() -> Result<()> {
    let (old, new) = versions(1)?;
    let (old_texts, new_texts) = (texts(&old)?, texts(&new)?);
    let expected = snapshot(project(&new)?.path());
    let changes = changed(&old_texts, &new_texts);
    assert_eq!(changes.len(), 5);
    for published in 0..1_u32 << changes.len() {
        let dir = project(&old)?;
        write_first_version(dir.path(), &old_texts, &new_texts);
        for (index, path) in changes.iter().enumerate() {
            if published >> index & 1 == 1 {
                publish_by_hand(dir.path(), path, &new_texts);
            } else if new_texts.contains_key(path) && dir.path().join(path).parent().unwrap().is_dir() {
                // The program stopped while it wrote the sibling.
                write(&folder::temporary_path(&dir.path().join(path)), "{ \"half")?;
            }
        }
        assert_eq!(load(dir.path())?.1, new, "{published:b}");
        assert_eq!(snapshot(dir.path()), expected, "{published:b}");
    }
    Ok(())
}

#[test]
fn a_crash_while_a_save_of_the_first_version_is_finished_loses_nothing() -> Result<()> {
    let (old, new) = versions(1)?;
    let mut steps = 0;
    loop {
        let dir = project(&old)?;
        write_first_version(dir.path(), &texts(&old)?, &texts(&new)?);
        let calls = AtomicUsize::new(0);
        let crash = |_: &str| if calls.fetch_add(1, Ordering::Relaxed) >= steps { Err(Refusal::io("test", "simulated crash")) } else { Ok(()) };
        let finished = journal::recover(dir.path(), &mut Patience::new(), &crash).is_ok();
        assert_eq!(load(dir.path())?.1, new, "crash after {steps} steps");
        if finished {
            break;
        }
        steps += 1;
    }
    assert!(steps > 8, "{steps}");
    Ok(())
}

#[test]
fn a_foreign_change_stops_the_recovery_of_a_save_of_the_first_version() -> Result<()> {
    let (old, new) = versions(1)?;
    let dir = project(&old)?;
    write_first_version(dir.path(), &texts(&old)?, &texts(&new)?);
    write(&dir.path().join("layouts").join("V3.json"), "written by another program")?;
    let before = snapshot(dir.path());
    assert!(matches!(load(dir.path()), Err(Refusal::Conflict { reason, .. }) if reason.contains("layouts/V3.json")));
    assert_eq!(snapshot(dir.path()), before);
    Ok(())
}

#[test]
fn a_journal_of_the_first_version_that_changes_while_it_is_finished_stops_the_recovery() -> Result<()> {
    let (old, new) = versions(1)?;
    let dir = project(&old)?;
    let before = snapshot(dir.path());
    write_first_version(dir.path(), &texts(&old)?, &texts(&new)?);
    // The first document is design.json, and its new contents have been read when its sibling is written.
    let source = dir.path().join(JOURNAL_DIR).join("0.new");
    let target = source.clone();
    let mut patience = Patience::rehearsed(cfg!(windows), move |event| {
        if matches!(event, Event::Try(Step::Write, path) if path.ends_with("design.json.siliconcraft-tmp")) {
            write(&target, "written by another program").unwrap();
        }
        Fault::None
    });
    let result = load_project(dir.path(), &mut patience).map(drop);
    assert!(matches!(&result, Err(Refusal::Conflict { reason, .. }) if reason.contains(&*source.to_string_lossy())), "{result:?}");
    let ours = |name: &str| !name.contains(".siliconcraft-");
    assert_eq!(snapshot(dir.path()).into_iter().filter(|(name, _)| ours(name)).collect::<Vec<_>>(), before);
    Ok(())
}

/// The first version reads `journal.json` into these types before it looks at anything else, and refuses
/// every version but 1. So it neither opens nor saves a project with a newer journal, and says why.
#[test]
fn the_first_version_refuses_a_journal_of_this_one() -> std::result::Result<(), Box<dyn std::error::Error>> {
    #[derive(Deserialize)]
    #[serde(deny_unknown_fields)]
    struct Journal {
        version: u32,
        #[serde(rename = "changes")]
        _changes: Vec<Change>,
    }
    #[derive(Deserialize)]
    #[serde(deny_unknown_fields)]
    struct Change {
        #[serde(rename = "path")]
        _path: String,
        #[serde(rename = "before")]
        _before: bool,
        #[serde(rename = "after")]
        _after: bool,
    }
    let (old, new) = versions(1)?;
    let dir = project(&old)?;
    assert!(save_with(dir.path(), None, &new, &mut Patience::new(), &crash_at("committed")).is_err());
    let journal: Journal = serde_json::from_slice(&fs::read(dir.path().join(JOURNAL_DIR).join("journal.json"))?)?;
    assert_eq!(journal.version, 2);
    Ok(())
}

#[test]
fn an_interrupted_save_is_undone_if_its_new_contents_are_lost_before_any_was_published() -> Result<()> {
    let (old, new) = versions(1)?;
    let expected = snapshot(project(&old)?.path());
    let damage: [fn(&Path); 3] = [
        |sibling| fs::remove_file(sibling).unwrap(),
        |sibling| fs::write(sibling, "").unwrap(),
        // As long as before, with one other byte.
        |sibling| {
            let mut contents = fs::read(sibling).unwrap();
            contents[20] ^= 1;
            fs::write(sibling, contents).unwrap();
        },
    ];
    for (index, damage) in damage.into_iter().enumerate() {
        for published in [None, Some("libraries/L5.json"), Some("libraries/L7.json")] {
            let dir = project(&old)?;
            assert!(save_with(dir.path(), None, &new, &mut Patience::new(), &crash_at("committed")).is_err());
            let sibling = folder::temporary_path(&dir.path().join("layouts").join("V3.json"));
            damage(&sibling);
            let Some(published) = published else {
                assert_eq!(load(dir.path())?.1, old, "damage {index}");
                assert_eq!(snapshot(dir.path()), expected, "damage {index}");
                continue;
            };
            // Now neither design is complete.
            publish_by_hand(dir.path(), published, &texts(&new)?);
            let before = snapshot(dir.path());
            let result = load(dir.path());
            assert!(matches!(&result, Err(Refusal::Conflict { reason, .. }) if reason.contains(&*sibling.to_string_lossy())), "{index}: {result:?}");
            assert_eq!(snapshot(dir.path()), before, "damage {index}");
        }
    }
    Ok(())
}

#[test]
fn a_journal_that_makes_no_sense_is_refused_and_changes_nothing() -> Result<()> {
    let (old, _) = versions(1)?;
    let before = r#"{"bytes":0,"sha256":"e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"}"#;
    let change = |path: &str| format!(r#"{{"path":"{path}","before":null,"after":{before}}}"#);
    let changes = |paths: &[&str]| format!(r#"{{"changes":[{}]}}"#, paths.iter().map(|path| change(path)).collect::<Vec<_>>().join(","));
    let second = r#"{"version":2,"changes":[]}"#;
    let first = |path: &str| format!(r#"{{"version":1,"changes":[{{"path":"{path}","before":false,"after":false}}]}}"#);
    let cases = [
        (r#"{"version":3,"changes":[]}"#.to_string(), None, "save journal version 3"),
        ("{".to_string(), None, "journal.json"),
        (second.to_string(), None, "changes.json"),
        (second.to_string(), Some("{".to_string()), "changes.json"),
        (second.to_string(), Some(changes(&["../V1.json"])), "../V1.json"),
        (second.to_string(), Some(changes(&["README.md"])), "README.md"),
        (second.to_string(), Some(changes(&["views/V1.json", "views/V1.json"])), "twice"),
        (second.to_string(), Some(changes(&["views/V2.json", "views/V1.json"])), "out of order"),
        (second.to_string(), Some(changes(&["views/V1.json"]).replace("e3b0", "e3")), "SHA-256"),
        (first("../../V1.json"), None, "../../V1.json"),
    ];
    for (journal, changes, expected) in cases {
        let dir = project(&old)?;
        let folder = dir.path().join(JOURNAL_DIR);
        fs::create_dir(&folder).map_err(|e| folder::io_error("test", &folder, e))?;
        write(&folder.join("journal.json"), &journal)?;
        if let Some(changes) = &changes {
            write(&folder.join("changes.json"), changes)?;
        }
        let before = snapshot(dir.path());
        for refused in [load(dir.path()).map(drop), save(dir.path(), &old).map(drop)] {
            let refused = refused.expect_err(expected).to_string();
            assert!(refused.contains(expected), "{journal} {changes:?}: {refused}");
        }
        assert_eq!(snapshot(dir.path()), before);
    }
    Ok(())
}

/// The other tests of a crash have so few documents that a thread rarely stops half-way through its share.
#[test]
fn a_crash_of_all_threads_leaves_the_old_or_the_new_design() -> Result<()> {
    let (old, new) = versions(40)?;
    let steps = AtomicUsize::new(0);
    save_with(project(&old)?.path(), None, &new, &mut Patience::new(), &|_| {
        steps.fetch_add(1, Ordering::Relaxed);
        Ok(())
    })?;
    let steps = steps.into_inner();
    assert!(steps > 90, "{steps}");
    let mut published_in_part = 0;
    for crash_at in (0..steps).step_by(7) {
        let dir = project(&old)?;
        let calls = AtomicUsize::new(0);
        let crash = |_: &str| if calls.fetch_add(1, Ordering::Relaxed) >= crash_at { Err(Refusal::io("test", "simulated crash")) } else { Ok(()) };
        assert!(save_with(dir.path(), None, &new, &mut Patience::new(), &crash).is_err());
        let siblings = leftovers(dir.path()).iter().filter(|name| name.ends_with(TEMP_SUFFIX)).count();
        published_in_part += usize::from((1..40).contains(&siblings));
        let loaded = load(dir.path())?.1;
        assert!(loaded == old || loaded == new, "crash after {crash_at} steps left a mixed design");
        assert_eq!(leftovers(dir.path()), Vec::<String>::new());
    }
    assert!(published_in_part > 3, "{published_in_part}");
    Ok(())
}

#[test]
fn a_full_disk_leaves_the_old_design_and_names_the_file() -> Result<()> {
    const FULL: i32 = if cfg!(windows) { 112 } else { 28 };
    let (old, new) = versions(2)?;
    // Each operation that takes space fails in turn.
    for failing in 0.. {
        let dir = project(&old)?;
        let before = snapshot(dir.path());
        let failed = std::rc::Rc::new(std::cell::RefCell::new(None));
        let (log, mut count) = (std::rc::Rc::clone(&failed), 0);
        let mut patience = Patience::rehearsed(cfg!(windows), move |event| {
            if let Event::Try(Step::Write | Step::Reserve | Step::CreateFolders, path) = event {
                count += 1;
                if count == failing + 1 {
                    *log.borrow_mut() = Some(path.to_path_buf());
                    return Fault::Denied(FULL);
                }
            }
            Fault::None
        });
        let result = save_with(dir.path(), None, &new, &mut patience, &|_| Ok(()));
        let Some(path) = failed.take() else {
            assert!(failing > 9, "only {failing} operations take space");
            assert_eq!(load(dir.path())?.1, new);
            return result.map(drop);
        };
        let reason = nothing_saved(&path, io::Error::from_raw_os_error(FULL));
        assert!(matches!(&result, Err(Refusal::Io { reason: given, .. }) if *given == reason), "{result:?} instead of {reason}");
        assert_eq!(snapshot(dir.path()), before);
        assert!(!dir.path().join("views").exists());
        assert_eq!(load(dir.path())?.1, old);
    }
    Ok(())
}

#[test]
fn new_contents_that_change_before_the_commit_refuse_the_save() -> Result<()> {
    let (old, new) = versions(2)?;
    let dir = project(&old)?;
    let before = snapshot(dir.path());
    let sibling = folder::temporary_path(&dir.path().join("layouts").join("V3.json"));
    let changes: [&(dyn Fn() + Sync); 2] = [&|| fs::remove_file(&sibling).unwrap(), &|| fs::write(&sibling, "{").unwrap()];
    for change in changes {
        let another_program = |at: &str| {
            if at == "prepared" {
                change();
            }
            Ok(())
        };
        let refused = save_with(dir.path(), None, &new, &mut Patience::new(), &another_program).expect_err("a damaged save").to_string();
        assert!(refused.contains(&*sibling.to_string_lossy()), "{refused}");
        assert_eq!(snapshot(dir.path()), before);
    }
    Ok(())
}

#[test]
fn a_change_by_another_program_is_noticed_even_if_size_and_time_stay_the_same() -> Result<()> {
    let old = design()?;
    let dir = project(&old)?;
    let (identity, base, _) = load_with_technology(dir.path())?;
    let mut new = base.clone();
    new.create_library("extra")?;
    let documents: Vec<_> = texts(&old)?.into_keys().collect();
    assert_eq!(documents.len(), 7);
    for path in documents {
        let path = dir.path().join(path);
        let original = fs::read(&path).map_err(|e| folder::io_error("test", &path, e))?;
        let modified = fs::metadata(&path).and_then(|metadata| metadata.modified()).map_err(|e| folder::io_error("test", &path, e))?;
        let put = |contents: &[u8]| {
            fs::write(&path, contents).and_then(|()| OpenOptions::new().write(true).open(&path)?.set_modified(modified)).unwrap();
        };
        // Another digit in the last number, or another letter in a file without one.
        let digit = original.iter().rposition(u8::is_ascii_digit).unwrap();
        let mut foreign = original.clone();
        foreign[digit] = if foreign[digit] == b'9' { b'8' } else { foreign[digit] + 1 };
        put(&foreign);
        let result = save_checked(dir.path(), &identity, &mut knows(&base), &new);
        assert!(matches!(result, Err(Refusal::Conflict { .. } | Refusal::Invalid { .. })), "{}: {result:?}", path.display());
        assert_eq!(fs::read(&path).ok(), Some(foreign));
        put(&original);
    }
    assert_eq!(leftovers(dir.path()), Vec::<String>::new());
    save_checked(dir.path(), &identity, &mut knows(&base), &new)?;
    Ok(())
}

/// The cells of the library stay the same.
#[test]
fn a_change_to_a_library_alone_is_saved() -> Result<()> {
    let dir = project(&design()?)?;
    let (identity, base, _) = load_with_technology(dir.path())?;
    let mut new = base.clone();
    new.set_read_only(LibraryId(1), true)?;
    save_checked(dir.path(), &identity, &mut knows(&base), &new)?;
    assert_eq!(load(dir.path())?.1, new);
    Ok(())
}

#[test]
fn the_same_design_in_another_notation_is_no_foreign_change() -> Result<()> {
    let dir = project(&design()?)?;
    // Git can check files out with other line ends.
    for path in texts(&design()?)?.keys() {
        let path = dir.path().join(path);
        let text = fs::read_to_string(&path).map_err(|e| folder::io_error("test", &path, e))?;
        write(&path, &text.replace('\n', "\r\n"))?;
    }
    let (identity, base, _) = load_with_technology(dir.path())?;
    assert_eq!(base, design()?);
    let before = snapshot(dir.path());
    save_checked(dir.path(), &identity, &mut knows(&base), &base)?;
    assert_eq!(snapshot(dir.path()), before, "a save without a change writes nothing");
    let mut new = base.clone();
    new.create_library("extra")?;
    save_checked(dir.path(), &identity, &mut knows(&base), &new)?;
    assert_eq!(snapshot(dir.path()), snapshot(project(&new)?.path()));
    Ok(())
}

#[test]
fn new_contents_that_a_save_left_behind_are_removed_by_the_next_one() -> Result<()> {
    let (old, new) = versions(2)?;
    let dir = project(&old)?;
    let abandoned = ["layouts/V3.json", "layouts/V99.json", "libraries/L98.json", "design.json"];
    for path in abandoned {
        write(&folder::temporary_path(&dir.path().join(path)), "{ \"half")?;
    }
    // Neither of these is the name of a sibling.
    for path in ["layouts/notes.siliconcraft-tmp", "V1.json.siliconcraft-tmp"] {
        write(&dir.path().join(path), "mine")?;
    }
    let before = snapshot(dir.path());
    assert_eq!(load(dir.path())?.1, old);
    save(dir.path(), &old)?;
    assert_eq!(snapshot(dir.path()), before, "without a change nothing is written");
    save(dir.path(), &new)?;
    assert_eq!(leftovers(dir.path()), ["V1.json.siliconcraft-tmp", "layouts/notes.siliconcraft-tmp"]);
    assert_eq!(load(dir.path())?.1, new);
    Ok(())
}

#[test]
fn a_project_folder_can_have_a_long_path_and_an_impossible_one_is_named() -> Result<()> {
    let (old, new) = versions(2)?;
    let dir = Scratch::new();
    // Longer than the 260 characters that Windows once allowed.
    let long = dir.path().join("a".repeat(150)).join("b".repeat(150));
    create(&long, &manifest())?;
    save(&long, &old)?;
    save(&long, &new)?;
    assert_eq!(load(&long)?.1, new);
    assert_eq!(leftovers(&long), Vec::<String>::new());

    let impossible = dir.path().join("c".repeat(300));
    let result = create(&impossible, &manifest());
    assert!(matches!(&result, Err(Refusal::Io { reason, .. }) if reason.contains(&*impossible.to_string_lossy())), "{result:?}");
    Ok(())
}

#[test]
fn a_save_into_a_folder_that_was_removed_is_refused() -> Result<()> {
    let (old, _) = versions(2)?;
    let dir = project(&old)?;
    let (identity, base, _) = load_with_technology(dir.path())?;
    let mut new = base.clone();
    new.create_library("extra")?;
    let layouts = dir.path().join("layouts");
    fs::remove_dir_all(&layouts).map_err(|e| folder::io_error("test", &layouts, e))?;
    let before = snapshot(dir.path());
    let result = save_checked(dir.path(), &identity, &mut knows(&base), &new);
    assert!(matches!(result, Err(Refusal::Invalid { .. })), "{result:?}");
    assert_eq!(snapshot(dir.path()), before);

    fs::remove_dir_all(dir.path()).map_err(|e| folder::io_error("test", dir.path(), e))?;
    let result = save_checked(dir.path(), &identity, &mut knows(&base), &new);
    assert!(matches!(&result, Err(Refusal::Invalid { reason, .. }) if reason.contains(&*dir.path().to_string_lossy())), "{result:?}");
    assert!(!dir.path().exists());
    Ok(())
}

/// Undoing the creation of a view and saving removes its file, and another program can do that first.
#[test]
fn a_document_to_remove_that_is_already_gone_does_not_fail_the_save() -> Result<()> {
    let (old, new) = versions(2)?;
    let removed = "libraries/L8.json";
    assert!(texts(&old)?.contains_key(removed) && !texts(&new)?.contains_key(removed));
    let expected = snapshot(project(&new)?.path());
    for step in ["prepared", "checked", "committed"] {
        for recovers in [false, true] {
            let dir = project(&old)?;
            let target = folder::document_path(dir.path(), removed);
            let another_program = |at: &str| {
                if at == step {
                    fs::remove_file(&target).unwrap();
                }
                if recovers && at == "committed" { Err(Refusal::io("test", "simulated crash")) } else { Ok(()) }
            };
            let result = save_with(dir.path(), None, &new, &mut Patience::new(), &another_program);
            assert_eq!(result.is_ok(), !recovers, "{step}: {result:?}");
            assert_eq!(load(dir.path())?.1, new);
            assert_eq!(snapshot(dir.path()), expected);
        }
    }
    Ok(())
}

#[test]
fn a_folder_removed_during_a_save_leaves_the_journal_unpublished() -> Result<()> {
    let (old, new) = versions(2)?;
    let dir = project(&old)?;
    let layouts = dir.path().join("layouts");
    let removed = |at: &str| {
        if at == "prepared" {
            fs::remove_dir_all(&layouts).unwrap();
        }
        Ok(())
    };
    let result = save_with(dir.path(), None, &new, &mut Patience::new(), &removed);
    assert!(matches!(&result, Err(Refusal::Conflict { reason, .. }) if reason.contains("layouts/V3.json")), "{result:?}");
    let left = snapshot(dir.path());
    assert!(!left.iter().any(|(name, _)| name.contains(JOURNAL_DIR) || name.contains(STAGE_PREFIX)), "{left:?}");
    Ok(())
}

#[cfg(windows)]
#[test]
fn a_file_that_cannot_be_replaced_refuses_the_save_and_leaves_the_old_design() -> Result<()> {
    use std::os::windows::fs::OpenOptionsExt;

    let (old, new) = versions(2)?;
    let dir = project(&old)?;
    let before = snapshot(dir.path());
    // One document is replaced and the other one removed.
    for path in ["layouts/V3.json", "libraries/L8.json"] {
        let path = folder::document_path(dir.path(), path);
        // As many editors do, this one lets others read and write the file, but not take it away.
        let editor = OpenOptions::new().read(true).share_mode(1 | 2).open(&path).map_err(|e| folder::io_error("test", &path, e))?;
        let result = save(dir.path(), &new);
        let expected = nothing_saved(&path, io::Error::from_raw_os_error(32));
        assert!(matches!(&result, Err(Refusal::Io { reason, .. }) if *reason == expected), "{result:?}");
        assert_eq!(snapshot(dir.path()), before);
        assert_eq!(load(dir.path())?.1, old);
        drop(editor);
    }

    let path = dir.path().join("layouts").join("V3.json");
    let set_read_only = |on: bool| {
        let mut permissions = fs::metadata(&path).unwrap().permissions();
        permissions.set_readonly(on);
        fs::set_permissions(&path, permissions).unwrap();
    };
    set_read_only(true);
    let mut patience = Patience::new();
    let result = save_with(dir.path(), None, &new, &mut patience, &|_| Ok(()));
    let expected = nothing_saved(&path, "the file is read-only");
    assert!(matches!(&result, Err(Refusal::Io { reason, .. }) if *reason == expected), "{result:?}");
    assert_eq!(patience.waits(), 0, "waiting does not help");
    assert_eq!(snapshot(dir.path()), before);
    set_read_only(false);

    // A document that the new design does not have can be removed all the same.
    let path = folder::document_path(dir.path(), "libraries/L8.json");
    let mut permissions = fs::metadata(&path).unwrap().permissions();
    permissions.set_readonly(true);
    fs::set_permissions(&path, permissions).unwrap();
    save(dir.path(), &new)?;
    assert!(!path.exists());
    assert_eq!(load(dir.path())?.1, new);
    Ok(())
}

#[cfg(unix)]
#[test]
fn a_folder_that_cannot_be_changed_refuses_the_save_and_leaves_the_old_design() -> Result<()> {
    use std::os::unix::fs::PermissionsExt;

    let (old, new) = versions(2)?;
    let dir = project(&old)?;
    // Only a removal in this folder: the later design keeps the first library and removes the second.
    let mut parts = old.to_parts();
    parts.libraries.retain(|library| library.name != "removed");
    let smaller = Database::from_parts(parts)?;
    for folder in ["libraries", "layouts", "."] {
        let folder = dir.path().join(folder);
        let allow = |mode: u32| fs::set_permissions(&folder, fs::Permissions::from_mode(mode)).unwrap();
        allow(0o555);
        // The superuser may do it all the same.
        let forbidden = fs::write(folder.join("probe"), "").is_err();
        if forbidden {
            for requested in [&new, &smaller] {
                let result = save(dir.path(), requested);
                allow(0o755);
                let refused = matches!(&result, Err(Refusal::Io { reason, .. }) if reason.contains(&*folder.to_string_lossy()));
                assert!(refused || result.is_ok() && folder.ends_with("layouts") && *requested == smaller, "{result:?}");
                assert_eq!(leftovers(dir.path()), Vec::<String>::new());
                save(dir.path(), &old)?;
                allow(0o555);
            }
        }
        allow(0o755);
        let _ = fs::remove_file(folder.join("probe"));
    }
    Ok(())
}

/// An edit that picks what it works on by a number.
#[derive(Debug, Clone)]
pub(super) enum Edit {
    AddLibrary,
    AddCell(usize),
    AddView(usize, ViewKind),
    AddShape(usize, i64),
    RemoveShape(usize),
    RemoveCell(usize),
    RemoveLibrary(usize),
}

pub(super) fn edit() -> impl Strategy<Value = Edit> {
    let kinds = prop::sample::select(vec![ViewKind::Layout, ViewKind::Schematic, ViewKind::Symbol, ViewKind::Abstract]);
    prop_oneof![
        1 => Just(Edit::AddLibrary),
        3 => any::<usize>().prop_map(Edit::AddCell),
        4 => (any::<usize>(), kinds).prop_map(|(cell, kind)| Edit::AddView(cell, kind)),
        4 => (any::<usize>(), 1_i64..100).prop_map(|(view, size)| Edit::AddShape(view, size)),
        1 => any::<usize>().prop_map(Edit::RemoveShape),
        1 => any::<usize>().prop_map(Edit::RemoveCell),
        1 => any::<usize>().prop_map(Edit::RemoveLibrary),
    ]
}

/// Do an edit, or nothing if there is nothing to do it on.
pub(super) fn apply(database: &mut Database, edit: &Edit) -> Result<()> {
    fn pick<T: Copy>(items: &[T], number: usize) -> Option<T> {
        items.get(number.checked_rem(items.len())?).copied()
    }
    let libraries: Vec<_> = database.libraries().map(|library| library.id).collect();
    let cells: Vec<_> = database.cells().map(|cell| cell.id).collect();
    match *edit {
        Edit::AddLibrary => drop(database.create_library(&format!("library {}", database.next_id()))?),
        Edit::AddCell(number) => {
            if let Some(library) = pick(&libraries, number) {
                database.create_cell(library, &format!("cell {}", database.next_id()))?;
            }
        }
        Edit::AddView(number, kind) => {
            if let Some(cell) = pick(&cells, number) {
                // A cell has at most one view of a kind.
                let _ = database.add_view(cell, kind);
            }
        }
        Edit::AddShape(number, size) => {
            let layouts: Vec<_> = database.views().filter(|view| view.kind == ViewKind::Layout).map(|view| view.id).collect();
            if let Some(view) = pick(&layouts, number) {
                database.insert_shape(view, LayerId(1), rect(size, size))?;
            }
        }
        Edit::RemoveShape(number) => {
            let shapes: Vec<_> = database.views().flat_map(|view| view.shapes.keys().map(|shape| (view.id, *shape))).collect();
            if let Some((view, shape)) = pick(&shapes, number) {
                database.remove_shape(view, shape)?;
            }
        }
        // Cells and libraries can only be left out of a new database, which shares nothing with the old one.
        Edit::RemoveCell(number) => {
            if let Some(removed) = pick(&cells, number) {
                remove_cells(database, |cell| cell.id == removed, None)?;
            }
        }
        Edit::RemoveLibrary(number) => {
            if let Some(removed) = pick(&libraries, number) {
                remove_cells(database, |cell| cell.library == removed, Some(removed))?;
            }
        }
    }
    Ok(())
}

fn remove_cells(database: &mut Database, removed: impl Fn(&Cell) -> bool, library: Option<LibraryId>) -> Result<()> {
    let mut parts = database.to_parts();
    let gone: BTreeSet<_> = parts.cells.iter().filter(|cell| removed(cell)).map(|cell| cell.id).collect();
    parts.cells.retain(|cell| !gone.contains(&cell.id));
    parts.views.retain(|view| !gone.contains(&view.cell));
    parts.libraries.retain(|kept| Some(kept.id) != library);
    parts.libraries.iter_mut().for_each(|library| library.cells.retain(|cell| !gone.contains(cell)));
    *database = Database::from_parts(parts)?;
    Ok(())
}

proptest! {
    #![proptest_config(ProptestConfig { cases: 24, ..ProptestConfig::default() })]

    /// The files of a project hold the text of its design, however the design came about, and a save touches
    /// exactly those that differ.
    #[test]
    fn a_save_changes_the_files_that_differ_and_no_other(saves in prop::collection::vec(prop::collection::vec(edit(), 0..8), 1..5)) {
        let dir = Scratch::new();
        create(dir.path(), &manifest())?;
        let (identity, mut base, _) = load_with_technology(dir.path())?;
        for edits in saves {
            let mut next = base.clone();
            for edit in &edits {
                apply(&mut next, edit)?;
            }
            let (before, after) = (texts(&base)?, texts(&next)?);
            let mut saved = Ok(Revision(0));
            let done = operations(|| {
                saved = save_with(dir.path(), Some((&identity, &mut knows(&base))), &next, &mut power::one_thread(), &|_| Ok(()));
            });
            prop_assert_eq!(saved?, next.revision()?);

            let relative = |path: &Path| path.strip_prefix(dir.path()).map(|path| path.to_string_lossy().replace('\\', "/")).unwrap_or_default();
            let mut touched: Vec<_> = done
                .iter()
                .filter_map(|operation| match operation {
                    Operation::Rename(_, path) | Operation::Remove(path) => Some(relative(path)),
                    _ => None,
                })
                .filter(|path| folder::is_document_path(path))
                .collect();
            touched.sort();
            prop_assert_eq!(touched, changed(&before, &after));

            let mut on_disk: BTreeMap<_, _> = snapshot(dir.path()).into_iter().collect();
            prop_assert!(on_disk.remove(PROJECT_FILE).is_some() && on_disk.remove(GIT_ATTRIBUTES_FILE).is_some());
            prop_assert_eq!(on_disk, after);
            prop_assert_eq!(&load(dir.path())?.1, &next);
            base = next;
        }
    }
}
