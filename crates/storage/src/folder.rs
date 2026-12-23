//! Crash-safe publication of a set of project documents.
//!
//! Follows the design of PCBCraft's `pcbcraft-storage` `folder.rs` (tangency-labs/pcbcraft, revision
//! 94de587, MIT OR Apache-2.0): stage every changed document and its previous bytes, publish a journal
//! by renaming the staging folder, then replay the journal. A save interrupted at any point is
//! completed by the next save or load, so the folder ends up wholly old or wholly new. A file changed by
//! something else in the meantime stops recovery rather than being overwritten.
//!
//! Payloads are compared byte for byte. Callers hold the project manifest lock throughout the
//! operation. File operations that Windows denies for a moment are repeated (see `retry.rs`).

use std::borrow::Cow;
use std::collections::{BTreeMap, BTreeSet};
use std::fs::{self, OpenOptions};
use std::io::{self, ErrorKind, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};

use serde::{Deserialize, Serialize};
use siliconcraft_refusal::{Refusal, Result};

use crate::retry::{Look, Patience, Step};

/// Documents by their `/`-separated path relative to the project folder.
pub(crate) type Documents = BTreeMap<String, Vec<u8>>;

/// A save's journal, present only while a save is being published.
pub(crate) const JOURNAL_DIR: &str = ".siliconcraft-save";
pub(crate) const RETIRED_PREFIX: &str = ".siliconcraft-save-retired-";
pub(crate) const STAGE_PREFIX: &str = ".siliconcraft-stage-";
pub(crate) const TEMP_SUFFIX: &str = ".siliconcraft-tmp";
pub(crate) const DOCUMENT_DIRS: [&str; 4] = ["libraries", "layouts", "schematics", "views"];
const WHAT: &str = "storage::save";
const RECOVER: &str = "storage::recover";

/// A hook called at each step of a save; returning an error simulates a crash there (tests).
pub(crate) type Checkpoint<'a> = &'a mut dyn FnMut(&str) -> Result<()>;

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Journal {
    version: u32,
    changes: Vec<Change>,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Change {
    path: String,
    before: bool,
    after: bool,
}

pub(crate) fn io_error(what: &'static str, path: &Path, error: impl std::fmt::Display) -> Refusal {
    Refusal::io(what, format!("{}: {error}", path.display()))
}

/// The paths SiliconCraft owns in a project folder; everything else is left alone.
pub(crate) fn is_document_path(path: &str) -> bool {
    let numbered = |name: &str, prefix: char| {
        name.strip_prefix(prefix)
            .and_then(|rest| rest.strip_suffix(".json"))
            .is_some_and(|digits| !digits.is_empty() && digits.bytes().all(|b| b.is_ascii_digit()))
    };
    match path.split_once('/') {
        None => path == "design.json",
        Some(("libraries", name)) => numbered(name, 'L'),
        Some(("layouts" | "schematics" | "views", name)) => numbered(name, 'V'),
        Some(_) => false,
    }
}

/// The bytes of a regular file, or `None` where nothing exists.
pub(crate) fn read_regular(path: &Path) -> io::Result<Option<Vec<u8>>> {
    match fs::symlink_metadata(path) {
        Err(e) if e.kind() == ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e),
        Ok(metadata) if !metadata.is_file() => Err(io::Error::other("not a regular file")),
        Ok(_) => fs::read(path).map(Some),
    }
}

fn existing(path: &Path, patience: &mut Patience) -> Result<Option<Vec<u8>>> {
    patience.retry(Step::Read, path, || read_regular(path)).map_err(|e| io_error(WHAT, path, e))
}

/// Every document currently in the folder. A wait gives another program time to replace documents that
/// were already read, which would mix two designs. The folder is then read again, until a reading
/// needs no wait or finds the same documents as the one before it.
pub(crate) fn read_documents(root: &Path, patience: &mut Patience) -> Result<Documents> {
    let mut earlier = None;
    loop {
        let since = patience.waits();
        let documents = read_documents_once(root, patience)?;
        if patience.waits() == since || earlier.as_ref() == Some(&documents) {
            return Ok(documents);
        }
        earlier = Some(documents);
    }
}

fn read_documents_once(root: &Path, patience: &mut Patience) -> Result<Documents> {
    let mut documents = Documents::new();
    if let Some(bytes) = existing(&root.join("design.json"), patience)? {
        documents.insert("design.json".to_string(), bytes);
    }
    for dir in DOCUMENT_DIRS {
        let folder = root.join(dir);
        let entries = match patience.retry(Step::Read, &folder, || fs::read_dir(&folder)) {
            Err(e) if e.kind() == ErrorKind::NotFound => continue,
            other => other.map_err(|e| io_error(WHAT, &folder, e))?,
        };
        for entry in entries {
            let entry = entry.map_err(|e| io_error(WHAT, &folder, e))?;
            let Some(name) = entry.file_name().to_str().map(str::to_string) else {
                continue;
            };
            let relative = format!("{dir}/{name}");
            if !is_document_path(&relative) {
                continue;
            }
            if let Some(bytes) = existing(&entry.path(), patience)? {
                documents.insert(relative, bytes);
            }
        }
    }
    Ok(documents)
}

/// Write a new file that only this call uses, and flush it to disk.
pub(crate) fn write_synced(what: &'static str, path: &Path, bytes: &[u8], patience: &mut Patience) -> Result<()> {
    let mut denied_before = false;
    let write = || {
        if std::mem::replace(&mut denied_before, true) {
            // The denied try may have left a part of the file.
            match fs::remove_file(path) {
                Err(e) if e.kind() != ErrorKind::NotFound => return Err(e),
                _ => {}
            }
        }
        let mut file = OpenOptions::new().write(true).create_new(true).open(path)?;
        file.write_all(bytes)?;
        file.sync_all()
    };
    patience.retry(Step::Write, path, write).map_err(|e| io_error(what, path, e))
}

/// Make directory entry changes durable where the platform allows it.
fn sync_dir(path: &Path) -> Result<()> {
    #[cfg(unix)]
    fs::File::open(path).and_then(|file| file.sync_all()).map_err(|e| io_error(WHAT, path, e))?;
    #[cfg(not(unix))]
    let _ = path;
    Ok(())
}

/// The sibling that holds the new contents of a file until it is renamed into place.
pub(crate) fn temporary_path(path: &Path) -> PathBuf {
    let mut temporary = path.as_os_str().to_owned();
    temporary.push(TEMP_SUFFIX);
    PathBuf::from(temporary)
}

/// Replace one file atomically: write a sibling, then rename it over the target. See [`publish_file`]
/// for `since` and `look`.
pub(crate) fn write_atomic(
    what: &'static str,
    path: &Path,
    bytes: &[u8],
    patience: &mut Patience,
    since: u32,
    look: impl FnMut() -> io::Result<Look<(), Refusal>>,
) -> Result<()> {
    let temporary = temporary_path(path);
    // An abandoned sibling is in the way, so unlike other cleanup this may use all the waiting that is left.
    match patience.retry(Step::Discard, &temporary, || fs::remove_file(&temporary)) {
        Err(e) if e.kind() != ErrorKind::NotFound => return Err(io_error(what, &temporary, e)),
        _ => {}
    }
    write_synced(what, &temporary, bytes, patience)?;
    publish_file(what, &temporary, path, patience, since, look)
}

/// Publish a synced sibling file and flush its parent directory. If this call has waited since its
/// wait count was `since`, `look` decides whether the target may still be replaced.
pub(crate) fn publish_file(
    what: &'static str,
    from: &Path,
    path: &Path,
    patience: &mut Patience,
    since: u32,
    look: impl FnMut() -> io::Result<Look<(), Refusal>>,
) -> Result<()> {
    patience.repeat(Step::Rename, path, since, || fs::rename(from, path), look, |e| io_error(what, path, e))?;
    if patience.waits() != since {
        // The look may have found the target in place without a rename, which leaves the sibling.
        patience.discard(from, || fs::remove_file(from));
    }
    if let Some(parent) = path.parent() {
        sync_dir(parent)?;
    }
    Ok(())
}

fn relative_path(root: &Path, relative: &str) -> PathBuf {
    relative.split('/').fold(root.to_path_buf(), |path, piece| path.join(piece))
}

/// Reserve a fresh directory without moving or deleting any existing project entries.
pub(crate) fn reserve_dir(what: &'static str, root: &Path, prefix: &str, patience: &mut Patience) -> Result<PathBuf> {
    static NEXT: AtomicUsize = AtomicUsize::new(0);
    loop {
        let sequence = NEXT.fetch_add(1, Ordering::Relaxed);
        let path = root.join(format!("{prefix}{}-{sequence}", std::process::id()));
        // A directory left by a denied try counts as taken, like any other.
        match patience.retry(Step::Reserve, &path, || fs::create_dir(&path)) {
            Ok(()) => return Ok(path),
            Err(error) if error.kind() == ErrorKind::AlreadyExists => {}
            Err(error) => return Err(io_error(what, &path, error)),
        }
    }
}

/// Publish `documents` as the folder's complete set of documents: changed ones are written, missing
/// ones removed, files that are not documents left alone. `since` is the wait count from before
/// `baseline` was read. After any later wait, a document that another program changed refuses the save
/// before its journal appears, because recovery could never finish it.
pub(crate) fn save(
    root: &Path,
    baseline: &Documents,
    documents: &Documents,
    since: u32,
    patience: &mut Patience,
    checkpoint: Checkpoint<'_>,
) -> Result<()> {
    if let Some(path) = documents.keys().find(|p| !is_document_path(p)) {
        return Err(Refusal::invalid(WHAT, format!("{path:?} is not a project document path")));
    }
    if baseline == documents {
        return Ok(());
    }
    let edits = edits(baseline, documents);
    let files = journal_files(&edits)?;
    let stage = reserve_dir(WHAT, root, STAGE_PREFIX, patience)?;
    let journal_dir = root.join(JOURNAL_DIR);
    let publication = stage_files(&stage, &files, patience, checkpoint).and_then(|()| {
        let changed = |path: &str| Refusal::conflict(WHAT, format!("{path} was changed by another program during the save; nothing was saved"));
        let checked = patience.waits();
        if checked != since
            && let Some(path) = foreign_change(root, &edits, |target| existing(target, patience))?
        {
            return Err(changed(path));
        }
        let look = || match fs::symlink_metadata(&stage) {
            Ok(_) => Ok(foreign_change(root, &edits, read_regular)?.map_or(Look::Ready, |path| Look::Refuse(changed(path)))),
            // The staging folder is gone: a denied try moved it, if the journal is the one staged.
            Err(e) if e.kind() == ErrorKind::NotFound => Ok(if holds_files(&journal_dir, &files)? { Look::Done(()) } else { Look::Ready }),
            Err(e) => Err(e),
        };
        patience.repeat(Step::Rename, &journal_dir, checked, || fs::rename(&stage, &journal_dir), look, |e| io_error(WHAT, &journal_dir, e))
    });
    if let Err(error) = publication {
        patience.discard(&stage, || fs::remove_dir_all(&stage));
        return Err(error);
    }
    // Renaming the staging folder into place is the commit point.
    sync_dir(root)?;
    checkpoint("journal")?;
    recover(root, patience, checkpoint)
}

/// A document that a save changes, with its previous and its new bytes.
struct Edit<'a> {
    path: &'a str,
    before: Option<&'a Vec<u8>>,
    after: Option<&'a Vec<u8>>,
}

fn edits<'a>(baseline: &'a Documents, documents: &'a Documents) -> Vec<Edit<'a>> {
    let paths: BTreeSet<&String> = baseline.keys().chain(documents.keys()).collect();
    let edits = paths.into_iter().map(|path| Edit { path, before: baseline.get(path), after: documents.get(path) });
    edits.filter(|edit| edit.before != edit.after).collect()
}

/// The first document that holds neither its previous nor its new bytes, by the rule of [`recover`].
fn foreign_change<'a, E>(
    root: &Path,
    edits: &[Edit<'a>],
    mut read: impl FnMut(&Path) -> std::result::Result<Option<Vec<u8>>, E>,
) -> std::result::Result<Option<&'a str>, E> {
    for edit in edits {
        let now = read(&relative_path(root, edit.path))?;
        if now.as_ref() != edit.before && now.as_ref() != edit.after {
            return Ok(Some(edit.path));
        }
    }
    Ok(None)
}

/// A journal's files by name: the previous and the new bytes of every changed document, then the
/// index that names the documents.
type JournalFiles<'a> = Vec<(String, Cow<'a, [u8]>)>;

fn journal_files<'a>(edits: &[Edit<'a>]) -> Result<JournalFiles<'a>> {
    let mut files = JournalFiles::new();
    let mut changes = Vec::new();
    for (index, edit) in edits.iter().enumerate() {
        if let Some(bytes) = edit.before {
            files.push((format!("{index}.old"), Cow::from(bytes)));
        }
        if let Some(bytes) = edit.after {
            files.push((format!("{index}.new"), Cow::from(bytes)));
        }
        changes.push(Change { path: edit.path.to_string(), before: edit.before.is_some(), after: edit.after.is_some() });
    }
    let journal = serde_json::to_vec(&Journal { version: 1, changes }).map_err(|e| Refusal::invalid(WHAT, e.to_string()))?;
    files.push(("journal.json".to_string(), Cow::from(journal)));
    Ok(files)
}

fn stage_files(stage: &Path, files: &JournalFiles<'_>, patience: &mut Patience, checkpoint: Checkpoint<'_>) -> Result<()> {
    for (name, bytes) in files {
        write_synced(WHAT, &stage.join(name), bytes, patience)?;
        checkpoint("payload")?;
    }
    sync_dir(stage)?;
    checkpoint("staged")
}

fn holds_files(dir: &Path, files: &JournalFiles<'_>) -> io::Result<bool> {
    for (name, bytes) in files {
        if read_regular(&dir.join(name))?.as_deref() != Some(&**bytes) {
            return Ok(false);
        }
    }
    Ok(true)
}

/// Complete an interrupted save, if there is one. Every document named in the journal must still
/// hold its old or its new bytes; anything else means another program changed it, and recovery
/// stops without writing. After any wait, each document is checked again before it is replaced or
/// removed.
pub(crate) fn recover(root: &Path, patience: &mut Patience, checkpoint: Checkpoint<'_>) -> Result<()> {
    const WHAT: &str = RECOVER;
    let journal_dir = root.join(JOURNAL_DIR);
    if !has_journal(root, patience)? {
        return Ok(());
    }
    let journal_path = journal_dir.join("journal.json");
    let bytes = patience.retry(Step::Read, &journal_path, || fs::read(&journal_path)).map_err(|e| io_error(WHAT, &journal_path, e))?;
    let journal: Journal = serde_json::from_slice(&bytes).map_err(|e| Refusal::invalid(WHAT, format!("unreadable save journal: {e}")))?;
    if journal.version != 1 {
        return Err(Refusal::unsupported(WHAT, format!("save journal version {}", journal.version)));
    }
    let payload = |index: usize, suffix: &str, present: bool, patience: &mut Patience| -> Result<Option<Vec<u8>>> {
        if !present {
            return Ok(None);
        }
        let path = journal_dir.join(format!("{index}.{suffix}"));
        patience.retry(Step::Read, &path, || fs::read(&path)).map(Some).map_err(|e| io_error(WHAT, &path, e))
    };
    let changed = |path: &str| Refusal::conflict(WHAT, format!("{path} changed outside the interrupted save; recovery stopped"));
    let checked = patience.waits();
    let mut plan = Vec::new();
    for (index, change) in journal.changes.iter().enumerate() {
        if !is_document_path(&change.path) {
            return Err(Refusal::invalid(WHAT, format!("save journal names {:?}, which is not a project document", change.path)));
        }
        let before = payload(index, "old", change.before, patience)?;
        let after = payload(index, "new", change.after, patience)?;
        let target = relative_path(root, &change.path);
        let current = existing(&target, patience)?;
        if current != before && current != after {
            return Err(changed(&change.path));
        }
        plan.push((&change.path, target, current, after));
    }
    for (path, target, current, after) in plan {
        let parent = target.parent().ok_or_else(|| Refusal::invalid(WHAT, "a project document has no parent directory"))?;
        let mut sync_parent = true;
        if current != after {
            let look = || {
                let now = read_regular(&target)?;
                Ok(if now == after {
                    Look::Done(())
                } else if now == current {
                    Look::Ready
                } else {
                    Look::Refuse(changed(path))
                })
            };
            match &after {
                Some(bytes) => {
                    patience.retry(Step::CreateFolders, parent, || fs::create_dir_all(parent)).map_err(|e| io_error(WHAT, parent, e))?;
                    write_atomic(WHAT, &target, bytes, patience, checked, look)?;
                    sync_parent = false;
                }
                None => patience.repeat(Step::Remove, &target, checked, || fs::remove_file(&target), look, |e| io_error(WHAT, &target, e))?,
            }
        }
        // A previous replay may have updated a file without flushing its directory.
        if sync_parent && patience.retry(Step::Read, parent, || parent.try_exists()).map_err(|e| io_error(WHAT, parent, e))? {
            sync_dir(parent)?;
        }
        checkpoint("published")?;
    }
    // Persist any newly created document directories before the old journal can disappear.
    sync_dir(root)?;
    let retired = reserve_dir(WHAT, root, RETIRED_PREFIX, patience)?;
    let retired_journal = retired.join(JOURNAL_DIR);
    // Only this call uses the directory just reserved, so a journal in it got there by a denied try.
    let look = || Ok(if retired_journal.try_exists()? { Look::Done(()) } else { Look::Ready });
    let since = patience.waits();
    patience.repeat(
        Step::Rename,
        &retired_journal,
        since,
        || fs::rename(&journal_dir, &retired_journal),
        look,
        |e| io_error(WHAT, &retired_journal, e),
    )?;
    checkpoint("retirement-renamed")?;
    // A later operation leaves this directory alone, so a crash before the rename is durable
    // cannot leave a replayable journal with its payloads removed.
    sync_dir(&retired)?;
    sync_dir(root)?;
    checkpoint("retirement-synced")?;
    patience.discard(&retired, || fs::remove_dir_all(&retired));
    checkpoint("completed")
}

pub(crate) fn has_journal(root: &Path, patience: &mut Patience) -> Result<bool> {
    let path = root.join(JOURNAL_DIR);
    patience.retry(Step::Read, &path, || path.try_exists()).map_err(|e| io_error(RECOVER, &path, e))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn document_paths() {
        for ok in ["design.json", "libraries/L1.json", "layouts/V22.json", "schematics/V3.json", "views/V4.json"] {
            assert!(is_document_path(ok), "{ok}");
        }
        for not in ["README.md", "libraries/x.json", "layouts/V.json", "layouts/V1.txt", "layouts/sub/V1.json", "other/V1.json", "../V1.json"] {
            assert!(!is_document_path(not), "{not}");
        }
    }
}
