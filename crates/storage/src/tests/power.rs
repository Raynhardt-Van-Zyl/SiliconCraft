//! What a power loss leaves of a save, at every moment and in every combination that the flushes allow.
//!
//! A save records its file operations, and a model of a disk replays them up to some moment. What was
//! flushed by then is certain. Of the rest, any part may have reached the disk. Every such state is written to
//! a fresh folder and opened, which must give the old or the new design.

use std::collections::BTreeSet;

use super::*;
use crate::disk::record::{Operation, operations};
use crate::folder::STAGE_PREFIX;

/// Which changes to names a power loss can undo.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Rules {
    /// Any of those made since their folder was flushed, in any combination. This is all that POSIX promises.
    Unordered,
    /// The latest ones: they last in the order they were made. NTFS and its log work like this, and folders
    /// cannot be flushed there.
    Ordered,
}

type Id = usize;

enum Node {
    /// What was last flushed. The contents of a file that never was are lost.
    File(Option<Vec<u8>>),
    Folder {
        now: BTreeMap<String, Id>,
        durable: BTreeMap<String, Id>,
    },
}

/// One change to names, which happens as a whole. It names what an entry of a folder refers to afterwards.
struct Renaming {
    entries: Vec<(Id, String, Option<Id>)>,
    /// The folders that have not been flushed since.
    unflushed: BTreeSet<Id>,
}

struct Disk {
    rules: Rules,
    root: PathBuf,
    nodes: Vec<Node>,
    renamings: Vec<Renaming>,
}

/// The files of a folder by their path, and its folders, which have no contents.
pub(super) type Tree = BTreeMap<String, Option<Vec<u8>>>;

pub(super) fn tree(root: &Path) -> Tree {
    let mut found = Tree::new();
    let mut folders = vec![(root.to_path_buf(), String::new())];
    while let Some((folder, name)) = folders.pop() {
        for entry in fs::read_dir(&folder).unwrap().flatten() {
            let name = format!("{name}{}", entry.file_name().to_string_lossy());
            if entry.path().is_dir() {
                folders.push((entry.path(), format!("{name}/")));
                found.insert(name, None);
            } else {
                found.insert(name, Some(fs::read(entry.path()).unwrap()));
            }
        }
    }
    found
}

pub(super) fn write_tree(root: &Path, tree: &Tree) {
    fs::create_dir_all(root).unwrap();
    for (path, contents) in tree {
        match contents {
            Some(contents) => fs::write(root.join(path), contents).unwrap(),
            None => fs::create_dir(root.join(path)).unwrap(),
        }
    }
}

impl Disk {
    /// A disk on which everything in the folder is safe.
    fn new(root: &Path, tree: &Tree, rules: Rules) -> Self {
        let empty = || Node::Folder { now: BTreeMap::new(), durable: BTreeMap::new() };
        let mut disk = Self { rules, root: root.to_path_buf(), nodes: vec![empty()], renamings: Vec::new() };
        for (path, contents) in tree {
            let (folder, name) = disk.entry(&root.join(path));
            let id = disk.nodes.len();
            disk.nodes.push(contents.clone().map_or_else(empty, |contents| Node::File(Some(contents))));
            if let Node::Folder { now, durable } = &mut disk.nodes[folder] {
                now.insert(name.clone(), id);
                durable.insert(name, id);
            }
        }
        disk
    }

    fn find(&self, path: &Path) -> Id {
        path.strip_prefix(&self.root).unwrap().iter().fold(0, |folder, name| match &self.nodes[folder] {
            Node::Folder { now, .. } => now[name.to_str().unwrap()],
            Node::File(_) => panic!("{} is in a file", path.display()),
        })
    }

    fn entry(&self, path: &Path) -> (Id, String) {
        (self.find(path.parent().unwrap()), path.file_name().unwrap().to_str().unwrap().to_string())
    }

    fn change(&mut self, entries: Vec<((Id, String), Option<Id>)>) {
        let entries: Vec<_> = entries.into_iter().map(|((folder, name), id)| (folder, name, id)).collect();
        for (folder, name, id) in &entries {
            if let Node::Folder { now, .. } = &mut self.nodes[*folder] {
                match id {
                    Some(id) => drop(now.insert(name.clone(), *id)),
                    None => drop(now.remove(name)),
                }
            }
        }
        let unflushed = entries.iter().map(|(folder, ..)| *folder).collect();
        self.renamings.push(Renaming { entries, unflushed });
    }

    fn create(&mut self, path: &Path, node: Node) {
        self.nodes.push(node);
        self.change(vec![(self.entry(path), Some(self.nodes.len() - 1))]);
    }

    fn apply(&mut self, operation: &Operation) {
        match operation {
            Operation::CreateFile(path) => self.create(path, Node::File(None)),
            Operation::CreateFolder(path) => self.create(path, Node::Folder { now: BTreeMap::new(), durable: BTreeMap::new() }),
            Operation::Flush(path, contents) => {
                let id = self.find(path);
                self.nodes[id] = Node::File(Some(contents.clone()));
            }
            Operation::Rename(from, to) => self.change(vec![(self.entry(from), None), (self.entry(to), Some(self.find(from)))]),
            Operation::Remove(path) => self.change(vec![(self.entry(path), None)]),
            Operation::SyncFolder(path) if self.rules == Rules::Unordered => {
                let flushed = self.find(path);
                let (nodes, renamings) = (&mut self.nodes, &mut self.renamings);
                renamings.iter_mut().for_each(|renaming| renaming.unflushed.retain(|folder| *folder != flushed));
                for renaming in renamings.extract_if(.., |renaming| renaming.unflushed.is_empty()) {
                    for (folder, name, id) in renaming.entries {
                        if let Node::Folder { durable, .. } = &mut nodes[folder] {
                            match id {
                                Some(id) => drop(durable.insert(name, id)),
                                None => drop(durable.remove(&name)),
                            }
                        }
                    }
                }
            }
            Operation::SyncFolder(_) => {}
        }
    }

    /// The disk after a power loss that keeps the renamings for which `kept` holds.
    fn after_power_loss(&self, kept: impl Fn(usize) -> bool) -> Tree {
        let mut found = Tree::new();
        let mut folders = vec![(0, String::new())];
        while let Some((folder, path)) = folders.pop() {
            let Node::Folder { durable, .. } = &self.nodes[folder] else { panic!("not a folder") };
            let mut names = durable.clone();
            for (_, renaming) in self.renamings.iter().enumerate().filter(|(index, _)| kept(*index)) {
                for (_, name, id) in renaming.entries.iter().filter(|(changed, ..)| *changed == folder) {
                    match id {
                        Some(id) => drop(names.insert(name.clone(), *id)),
                        None => drop(names.remove(name)),
                    }
                }
            }
            for (name, id) in names {
                let path = format!("{path}{name}");
                match &self.nodes[id] {
                    // Garbage of any kind can stand for contents that were never flushed.
                    Node::File(contents) => drop(found.insert(path, Some(contents.clone().unwrap_or_else(|| b"\0\0\0".to_vec())))),
                    Node::Folder { .. } => {
                        folders.push((id, format!("{path}/")));
                        found.insert(path, None);
                    }
                }
            }
        }
        found
    }

    /// States that a power loss can leave now: all combinations of a few renamings, and of many those that
    /// keep or lose one of them, or keep the ones up to some moment.
    fn after_any_power_loss(&self) -> Vec<Tree> {
        let count = self.renamings.len();
        let up_to = (0..=count).map(|end| self.after_power_loss(|index| index < end));
        if self.rules == Rules::Ordered {
            return up_to.collect();
        }
        if count <= 6 {
            return (0..1_u32 << count).map(|kept| self.after_power_loss(|index| kept >> index & 1 == 1)).collect();
        }
        let one = (0..count).flat_map(|one| [self.after_power_loss(|index| index == one), self.after_power_loss(|index| index != one)]);
        up_to.chain(one).collect()
    }
}

/// Two designs: the second one changes a layout, adds a schematic, the first in the project, and has another
/// library.
fn versions() -> Result<(Database, Database)> {
    let mut old = Database::new()?;
    let library = old.create_library("kept")?;
    let cell = old.create_cell(library, "cell")?;
    let layout = old.add_view(cell, ViewKind::Layout)?;
    old.create_library("removed")?;
    let mut parts = old.to_parts();
    parts.libraries.retain(|library| library.name != "removed");
    let mut new = Database::from_parts(parts)?;
    new.insert_shape(layout, LayerId(1), rect(5, 5))?;
    new.add_view(cell, ViewKind::Schematic)?;
    new.create_library("added")?;
    Ok((old, new))
}

/// The staging folders and retired journals of a disk with numbers from 0, so that two states that differ
/// only in those names are the same.
fn with_plain_names(tree: Tree) -> Tree {
    let reserved = |path: &str| [STAGE_PREFIX, RETIRED_PREFIX].into_iter().find(|prefix| path.starts_with(prefix));
    let mut folders = Vec::new();
    let mut plain = Tree::new();
    for (path, contents) in tree {
        let Some(prefix) = reserved(&path) else {
            plain.insert(path, contents);
            continue;
        };
        let (folder, rest) = path.split_once('/').map_or((&*path, None), |(folder, rest)| (folder, Some(rest)));
        let number = folders.iter().position(|known| known == folder).unwrap_or_else(|| {
            folders.push(folder.to_string());
            folders.len() - 1
        });
        plain.insert(rest.map_or(format!("{prefix}{number}"), |rest| format!("{prefix}{number}/{rest}")), contents);
    }
    plain
}

/// Two designs, and for every state of a disk that was opened whether it gave the second one.
struct Openings {
    versions: (Database, Database),
    known: BTreeMap<Tree, bool>,
}

impl Openings {
    fn new() -> Result<Self> {
        Ok(Self { versions: versions()?, known: BTreeMap::new() })
    }

    /// Open a disk in a fresh folder. It must give one of the two designs, and this returns whether it is the
    /// second.
    fn open(&mut self, left: Tree, context: &str) -> bool {
        let left = with_plain_names(left);
        if let Some(&known) = self.known.get(&left) {
            return known;
        }
        let context = || format!("{context}, which leaves {:?}", left.keys());
        let scratch = Scratch::new();
        write_tree(scratch.path(), &left);
        let opened = load(scratch.path()).unwrap_or_else(|refusal| panic!("{refusal}\n{}", context())).1;
        assert!(opened == self.versions.0 || opened == self.versions.1, "a mixed design\n{}", context());
        assert!(!scratch.path().join(JOURNAL_DIR).exists());
        let new = opened == self.versions.1;
        self.known.insert(left, new);
        new
    }

    /// Lose power at every moment of `work`, which leaves the second design in `dir`, and open what is left.
    /// Returns the number of states.
    fn lose_power_during(&mut self, dir: &Path, rules: Rules, work: impl FnOnce()) -> usize {
        let before = tree(dir);
        let done = operations(work);
        assert_eq!(load(dir).unwrap().1, self.versions.1);
        let mut disk = Disk::new(dir, &before, rules);
        let mut states = 0;
        for moment in 0..=done.len() {
            for left in disk.after_any_power_loss() {
                states += 1;
                let context = format!("{rules:?}, power lost after {:?}", &done[..moment]);
                let new = self.open(left, &context);
                // Where folders can be flushed, a finished save is also there to stay.
                assert!(moment < done.len() || rules == Rules::Ordered || new, "a lost save\n{context}");
            }
            if let Some(operation) = done.get(moment) {
                disk.apply(operation);
            }
        }
        states
    }
}

/// Patience that works on one file after the other, in the thread whose operations are recorded.
pub(super) fn one_thread() -> Patience {
    let mut patience = Patience::new();
    patience.threads = 1;
    patience
}

fn project(database: &Database) -> Result<Scratch> {
    let dir = Scratch::new();
    create(dir.path(), &manifest())?;
    save(dir.path(), database)?;
    Ok(dir)
}

#[test]
fn a_power_loss_during_a_save_leaves_the_old_or_the_new_design() -> Result<()> {
    let mut openings = Openings::new()?;
    let (old, new) = openings.versions.clone();
    for rules in [Rules::Unordered, Rules::Ordered] {
        let dir = project(&old)?;
        openings.lose_power_during(dir.path(), rules, || {
            save_with(dir.path(), None, &new, &mut one_thread(), &|_| Ok(())).unwrap();
        });
    }
    let saved = openings.known.values().filter(|new| **new).count();
    let undone = openings.known.len() - saved;
    assert!(saved > 10 && undone > 30, "{saved} and {undone}");
    Ok(())
}

#[test]
fn a_power_loss_while_an_interrupted_save_is_finished_leaves_the_old_or_the_new_design() -> Result<()> {
    let mut openings = Openings::new()?;
    let (old, new) = openings.versions.clone();
    for rules in [Rules::Unordered, Rules::Ordered] {
        for first_version in [false, true] {
            let dir = project(&old)?;
            if first_version {
                journals::write_first_version(dir.path(), &texts(&old)?, &texts(&new)?);
            } else {
                assert!(save_with(dir.path(), None, &new, &mut Patience::new(), &crash_at("committed")).is_err());
            }
            let states = openings.lose_power_during(dir.path(), rules, || drop(load_project(dir.path(), &mut one_thread()).unwrap()));
            assert!(states > 10, "{rules:?} left only {states} states");
        }
    }
    // The save was committed before the power failed.
    assert!(openings.known.len() > 20 && openings.known.values().all(|new| *new));
    Ok(())
}

/// The program can stop first, and the power can fail while the next one deals with what it left. Nothing of
/// that is flushed yet unless the first program did it.
#[test]
fn a_power_loss_after_a_crash_leaves_the_old_or_the_new_design() -> Result<()> {
    let mut openings = Openings::new()?;
    let (old, new) = openings.versions.clone();
    // A crash after every step from the commit on, so also after each of the documents. An earlier error is no
    // crash, because the save then takes its files away.
    let steps = {
        let steps = std::sync::Mutex::new(Vec::new());
        let note = |at: &str| {
            steps.lock().unwrap().push(at.to_string());
            Ok(())
        };
        save_with(project(&old)?.path(), None, &new, &mut one_thread(), &note)?;
        steps.into_inner().unwrap()
    };
    let commit = steps.iter().position(|step| step == "renamed").unwrap();
    assert_eq!(steps.iter().filter(|step| *step == "published").count(), 6, "{steps:?}");
    for (crash_after, step) in steps.iter().enumerate().skip(commit).filter(|(_, step)| *step != "completed") {
        // The next one opens the project or saves it. Or the same session saves again, which also takes away a
        // journal that was retired and not deleted.
        for (saves_again, same_session) in [(false, false), (true, false), (true, true)] {
            let dir = project(&old)?;
            let (identity, base, _) = load_with_technology(dir.path())?;
            let mut saved = knows(&base);
            let states = openings.lose_power_during(dir.path(), Rules::Unordered, || {
                let mut save = |crash: journal::Checkpoint<'_>| {
                    save_with(dir.path(), same_session.then_some((&identity, &mut saved)), &new, &mut one_thread(), crash)
                };
                let calls = AtomicUsize::new(0);
                let crash = |_: &str| {
                    if calls.fetch_add(1, Ordering::Relaxed) == crash_after { Err(Refusal::io("test", "simulated crash")) } else { Ok(()) }
                };
                assert!(save(&crash).is_err());
                if saves_again {
                    save(&|_| Ok(())).unwrap();
                } else {
                    load_project(dir.path(), &mut one_thread()).map(drop).unwrap();
                }
            });
            assert!(states > 20, "{step} left only {states} states");
            assert!(!same_session || snapshot(dir.path()) == snapshot(project(&new)?.path()), "{step} left something behind");
        }
    }
    Ok(())
}

/// The lock is one file, but the addition can also finish an interrupted save. What is left has the design as it was or as
/// that save makes it, and the whole lock or none. The program can stop at the same moments, so whatever is left takes the
/// package after all, and then holds what it holds without the loss.
#[test]
fn a_power_loss_while_a_package_is_added_leaves_the_project_with_or_without_it() -> Result<()> {
    let (old, new) = versions()?;
    for rules in [Rules::Unordered, Rules::Ordered] {
        for interrupted in [false, true] {
            let dir = technology::unbound(&old)?;
            let mut program = technology::Program::open(dir.path())?;
            if interrupted {
                assert!(program.cut_off(dir.path(), &new).is_err());
            }
            let before = tree(dir.path());
            let done = operations(|| program.add_through(dir.path(), &mut one_thread()).unwrap());
            let after = snapshot(dir.path());
            let mut disk = Disk::new(dir.path(), &before, rules);
            let (mut with, mut without) = (0, 0);
            for moment in 0..=done.len() {
                for left in disk.after_any_power_loss() {
                    let context = format!("{rules:?} {interrupted}, power lost after {:?}, which leaves {:?}", &done[..moment], left.keys());
                    let scratch = Scratch::new();
                    write_tree(scratch.path(), &left);
                    let (_, design, lock) = load_with_technology(scratch.path()).unwrap_or_else(|refusal| panic!("{refusal}\n{context}"));
                    assert_eq!(design, if interrupted { new.clone() } else { old.clone() }, "{context}");
                    assert!(lock.is_none() || lock == Some(super::technology()), "{context}");
                    // Where folders can be flushed, a finished addition is there to stay.
                    assert!(moment < done.len() || rules == Rules::Ordered || lock.is_some(), "a lost lock\n{context}");
                    *if lock.is_some() { &mut with } else { &mut without } += 1;
                    technology::Program::open(scratch.path())?.add_through(scratch.path(), &mut one_thread())?;
                    let mut found = snapshot(scratch.path());
                    // The retired journal of the interrupted save can stay until a save changes something.
                    found.retain(|(path, _)| !path.starts_with(RETIRED_PREFIX));
                    assert!(found == after, "{context}");
                }
                if let Some(operation) = done.get(moment) {
                    disk.apply(operation);
                }
            }
            assert!(with >= 1 && without >= 4, "{with} and {without}");
        }
    }
    Ok(())
}

/// What a merge replaces is in the copy or still in its place, also after another program has opened the project, saved
/// something else and cleaned up. A folder with the name of a copy is always a whole one.
#[test]
fn a_power_loss_takes_nothing_away_that_a_merge_replaces() -> Result<()> {
    let (old, new) = versions()?;
    let mut other = new.clone();
    other.create_library("other")?;
    for rules in [Rules::Unordered, Rules::Ordered] {
        let dir = project(&old)?;
        let (before, files) = (tree(dir.path()), snapshot(dir.path()));
        let copy: Tree = kept::copy_of(&files).into_iter().map(|(path, bytes)| (path, Some(bytes))).collect();
        let done = operations(|| drop(kept::replace(dir.path(), &new, &mut one_thread(), &|_| Ok(())).unwrap()));
        let mut disk = Disk::new(dir.path(), &before, rules);
        let (mut seen, mut replaced, mut undone) = (BTreeSet::new(), 0, 0);
        for moment in 0..=done.len() {
            for left in disk.after_any_power_loss().into_iter().map(with_plain_names) {
                let context = || format!("{rules:?}, power lost after {:?}, which leaves {:?}", &done[..moment], left.keys());
                let in_copy =
                    |(path, bytes): (&String, &Option<Vec<u8>>)| Some((path.strip_prefix("before-merge-1/")?.to_owned(), Some(bytes.clone()?)));
                let has_copy = left.contains_key("before-merge-1");
                assert!(!has_copy || left.iter().filter_map(in_copy).eq(copy.clone()), "a part of a copy\n{}", context());
                // Nothing can be lost yet while the old files are there and nothing asks for others.
                let is_untouched = !left.contains_key(JOURNAL_DIR) && before.iter().all(|(path, bytes)| left.get(path) == Some(bytes));
                if is_untouched || !seen.insert(left.clone()) {
                    continue;
                }
                let scratch = Scratch::new();
                write_tree(scratch.path(), &left);
                let opened = load(scratch.path()).unwrap_or_else(|refusal| panic!("{refusal}\n{}", context())).1;
                save(scratch.path(), &other)?;
                if opened == old {
                    undone += 1;
                } else {
                    replaced += 1;
                    assert_eq!(opened, new, "{}", context());
                    assert_eq!(snapshot(&scratch.path().join("before-merge-1")), kept::copy_of(&files), "{}", context());
                }
            }
            if let Some(operation) = done.get(moment) {
                disk.apply(operation);
            }
        }
        assert!(replaced > 5, "{rules:?}: {replaced} and {undone}");
    }
    Ok(())
}

/// A save that fails before its commit takes its copy away. A part of that copy may never have the name of a whole one.
#[test]
fn a_power_loss_after_a_failed_merge_leaves_no_part_of_a_copy() -> Result<()> {
    let (old, new) = versions()?;
    for rules in [Rules::Unordered, Rules::Ordered] {
        let dir = project(&old)?;
        let before = tree(dir.path());
        let copy: Tree = kept::copy_of(&snapshot(dir.path())).into_iter().map(|(path, bytes)| (path, Some(bytes))).collect();
        let done = operations(|| assert!(kept::replace(dir.path(), &new, &mut one_thread(), &crash_at("checked")).is_err()));
        assert_eq!(tree(dir.path()), before);
        let mut disk = Disk::new(dir.path(), &before, rules);
        let mut copies = 0;
        for moment in 0..=done.len() {
            for left in disk.after_any_power_loss() {
                let context = || format!("{rules:?}, power lost after {:?}, which leaves {:?}", &done[..moment], left.keys());
                assert!(before.iter().all(|(path, bytes)| left.get(path) == Some(bytes)), "the project has changed\n{}", context());
                if left.contains_key("before-merge-1") {
                    let in_copy =
                        |(path, bytes): (&String, &Option<Vec<u8>>)| Some((path.strip_prefix("before-merge-1/")?.to_owned(), Some(bytes.clone()?)));
                    assert!(left.iter().filter_map(in_copy).eq(copy.clone()), "a part of a copy\n{}", context());
                    copies += 1;
                }
            }
            if let Some(operation) = done.get(moment) {
                disk.apply(operation);
            }
        }
        assert!(copies > 0, "{rules:?}");
    }
    Ok(())
}

/// The program that added the package stopped before it flushed the folder. The next one that adds it does that.
#[test]
fn a_package_that_is_there_already_is_there_to_stay() -> Result<()> {
    let dir = technology::unbound(&versions()?.0)?;
    let before = tree(dir.path());
    let mut done = operations(|| technology::Program::open(dir.path()).unwrap().add_through(dir.path(), &mut one_thread()).unwrap());
    assert_eq!(done.pop(), Some(Operation::SyncFolder(dir.path().into())));
    done.extend(operations(|| technology::Program::open(dir.path()).unwrap().add_through(dir.path(), &mut one_thread()).unwrap()));
    let mut disk = Disk::new(dir.path(), &before, Rules::Unordered);
    done.iter().for_each(|operation| disk.apply(operation));
    for left in disk.after_any_power_loss() {
        assert!(left.contains_key(TECHNOLOGY_LOCK), "{:?}", left.keys());
    }
    Ok(())
}

/// A save must stay possible to finish when the disk is full, so nothing after its commit takes space.
#[test]
fn a_save_needs_no_space_after_its_commit_and_flushes_each_document_once() -> Result<()> {
    let (old, new) = versions()?;
    let dir = project(&old)?;
    let done = operations(|| assert!(save_with(dir.path(), None, &new, &mut one_thread(), &|_| Ok(())).is_ok()));
    let journal = dir.path().join(JOURNAL_DIR);
    let commit = done.iter().position(|operation| matches!(operation, Operation::Rename(_, to) if *to == journal)).unwrap();
    let takes_space = |operation: &&Operation| matches!(operation, Operation::CreateFile(_) | Operation::CreateFolder(_) | Operation::Flush(..));
    assert_eq!(done[commit..].iter().filter(takes_space).collect::<Vec<_>>(), Vec::<&Operation>::new());

    let mut flushed: Vec<_> =
        done.iter().filter_map(|operation| if let Operation::Flush(path, _) = operation { path.file_name() } else { None }).collect();
    flushed.sort();
    let expected = [
        "L1.json.siliconcraft-tmp",
        "L4.json.siliconcraft-tmp",
        "L7.json.siliconcraft-tmp",
        "V3.json.siliconcraft-tmp",
        "V6.json.siliconcraft-tmp",
        "changes.json",
        "design.json.siliconcraft-tmp",
        "journal.json",
    ];
    assert_eq!(flushed, expected);

    // A later change to one view costs the same however many documents there are.
    let mut next = new.clone();
    next.insert_shape(ViewId(3), LayerId(2), rect(6, 6))?;
    let (identity, base, _) = load_with_technology(dir.path())?;
    let done = operations(|| assert!(save_with(dir.path(), Some((&identity, &mut knows(&base))), &next, &mut one_thread(), &|_| Ok(())).is_ok()));
    let mut renamed: Vec<_> =
        done.iter().filter_map(|operation| if let Operation::Rename(_, to) = operation { to.file_name() } else { None }).collect();
    renamed.retain(|name| !name.to_string_lossy().starts_with(".siliconcraft"));
    assert_eq!(renamed, ["design.json", "V3.json"]);
    assert_eq!(done.iter().filter(|operation| matches!(operation, Operation::Flush(..))).count(), 4);
    Ok(())
}
