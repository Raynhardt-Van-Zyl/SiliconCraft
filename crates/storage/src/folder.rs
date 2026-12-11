//! Crash-safe publication of a set of project documents.
//!
//! Follows the design of PCBCraft's `pcbcraft-storage` `folder.rs` (tangency-labs/pcbcraft, revision
//! 94de587, MIT OR Apache-2.0): stage every changed document and its previous bytes, publish a journal
//! by renaming the staging folder, then replay the journal. A save interrupted at any point is
//! completed by the next save or load, so the folder ends up wholly old or wholly new. A file changed by
//! something else in the meantime stops recovery rather than being overwritten.
//!
//! Payloads are compared byte for byte. Callers hold the project manifest lock throughout the
//! operation.

use std::collections::{BTreeMap, BTreeSet};
use std::fs::{self, OpenOptions};
use std::io::{ErrorKind, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};

use serde::{Deserialize, Serialize};
use siliconcraft_refusal::{Refusal, Result};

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

fn existing(path: &Path) -> Result<Option<Vec<u8>>> {
    match fs::symlink_metadata(path) {
        Err(e) if e.kind() == ErrorKind::NotFound => Ok(None),
        Err(e) => Err(io_error(WHAT, path, e)),
        Ok(metadata) if !metadata.is_file() => Err(io_error(WHAT, path, "not a regular file")),
        Ok(_) => fs::read(path).map(Some).map_err(|e| io_error(WHAT, path, e)),
    }
}

/// Every document currently in the folder.
pub(crate) fn read_documents(root: &Path) -> Result<Documents> {
    let mut documents = Documents::new();
    if let Some(bytes) = existing(&root.join("design.json"))? {
        documents.insert("design.json".to_string(), bytes);
    }
    for dir in DOCUMENT_DIRS {
        let folder = root.join(dir);
        let entries = match fs::read_dir(&folder) {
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
            if let Some(bytes) = existing(&entry.path())? {
                documents.insert(relative, bytes);
            }
        }
    }
    Ok(documents)
}

/// Write a new file and flush it to disk.
pub(crate) fn write_synced(what: &'static str, path: &Path, bytes: &[u8]) -> Result<()> {
    let mut file = OpenOptions::new().write(true).create_new(true).open(path).map_err(|e| io_error(what, path, e))?;
    file.write_all(bytes).and_then(|()| file.sync_all()).map_err(|e| io_error(what, path, e))
}

/// Make directory entry changes durable where the platform allows it.
fn sync_dir(path: &Path) -> Result<()> {
    #[cfg(unix)]
    fs::File::open(path).and_then(|file| file.sync_all()).map_err(|e| io_error(WHAT, path, e))?;
    #[cfg(not(unix))]
    let _ = path;
    Ok(())
}

/// Replace one file atomically: write a sibling, then rename it over the target.
pub(crate) fn write_atomic(what: &'static str, path: &Path, bytes: &[u8]) -> Result<()> {
    let mut temporary = path.as_os_str().to_owned();
    temporary.push(TEMP_SUFFIX);
    let temporary = PathBuf::from(temporary);
    let _ = fs::remove_file(&temporary);
    write_synced(what, &temporary, bytes)?;
    publish_file(what, &temporary, path)
}

/// Publish a synced sibling file and flush its parent directory.
pub(crate) fn publish_file(what: &'static str, from: &Path, path: &Path) -> Result<()> {
    fs::rename(from, path).map_err(|e| io_error(what, path, e))?;
    if let Some(parent) = path.parent() {
        sync_dir(parent)?;
    }
    Ok(())
}

fn relative_path(root: &Path, relative: &str) -> PathBuf {
    relative.split('/').fold(root.to_path_buf(), |path, piece| path.join(piece))
}

/// Reserve a fresh directory without moving or deleting any existing project entries.
pub(crate) fn reserve_dir(what: &'static str, root: &Path, prefix: &str) -> Result<PathBuf> {
    static NEXT: AtomicUsize = AtomicUsize::new(0);
    loop {
        let sequence = NEXT.fetch_add(1, Ordering::Relaxed);
        let path = root.join(format!("{prefix}{}-{sequence}", std::process::id()));
        match fs::create_dir(&path) {
            Ok(()) => return Ok(path),
            Err(error) if error.kind() == ErrorKind::AlreadyExists => {}
            Err(error) => return Err(io_error(what, &path, error)),
        }
    }
}

/// Publish `documents` as the folder's complete set of documents: changed ones are written, missing
/// ones removed, files that are not documents left alone.
pub(crate) fn save(root: &Path, baseline: &Documents, documents: &Documents, checkpoint: Checkpoint<'_>) -> Result<()> {
    if let Some(path) = documents.keys().find(|p| !is_document_path(p)) {
        return Err(Refusal::invalid(WHAT, format!("{path:?} is not a project document path")));
    }
    if baseline == documents {
        return Ok(());
    }
    let stage = reserve_dir(WHAT, root, STAGE_PREFIX)?;
    let journal_dir = root.join(JOURNAL_DIR);
    let publication = stage_documents(&stage, baseline, documents, checkpoint)
        .and_then(|()| fs::rename(&stage, &journal_dir).map_err(|e| io_error(WHAT, &journal_dir, e)));
    if let Err(error) = publication {
        let _ = fs::remove_dir_all(&stage);
        return Err(error);
    }
    // Renaming the staging folder into place is the commit point.
    sync_dir(root)?;
    checkpoint("journal")?;
    recover(root, checkpoint)
}

fn stage_documents(stage: &Path, baseline: &Documents, documents: &Documents, checkpoint: Checkpoint<'_>) -> Result<()> {
    let mut changes = Vec::new();
    let paths: BTreeSet<&String> = baseline.keys().chain(documents.keys()).collect();
    for path in paths {
        let (before, after) = (baseline.get(path), documents.get(path));
        if before == after {
            continue;
        }
        let index = changes.len();
        if let Some(bytes) = before {
            write_synced(WHAT, &stage.join(format!("{index}.old")), bytes)?;
        }
        if let Some(bytes) = after {
            write_synced(WHAT, &stage.join(format!("{index}.new")), bytes)?;
        }
        checkpoint("payload")?;
        changes.push(Change { path: path.clone(), before: before.is_some(), after: after.is_some() });
    }
    let journal = serde_json::to_vec(&Journal { version: 1, changes }).map_err(|e| Refusal::invalid(WHAT, e.to_string()))?;
    write_synced(WHAT, &stage.join("journal.json"), &journal)?;
    sync_dir(stage)?;
    checkpoint("staged")
}

/// Complete an interrupted save, if there is one. Every document named in the journal must still
/// hold its old or its new bytes; anything else means another program changed it, and recovery
/// stops without writing.
pub(crate) fn recover(root: &Path, checkpoint: Checkpoint<'_>) -> Result<()> {
    const WHAT: &str = RECOVER;
    let journal_dir = root.join(JOURNAL_DIR);
    if !has_journal(root)? {
        return Ok(());
    }
    let journal_path = journal_dir.join("journal.json");
    let bytes = fs::read(&journal_path).map_err(|e| io_error(WHAT, &journal_path, e))?;
    let journal: Journal = serde_json::from_slice(&bytes).map_err(|e| Refusal::invalid(WHAT, format!("unreadable save journal: {e}")))?;
    if journal.version != 1 {
        return Err(Refusal::unsupported(WHAT, format!("save journal version {}", journal.version)));
    }
    let payload = |index: usize, suffix: &str, present: bool| -> Result<Option<Vec<u8>>> {
        if !present {
            return Ok(None);
        }
        let path = journal_dir.join(format!("{index}.{suffix}"));
        fs::read(&path).map(Some).map_err(|e| io_error(WHAT, &path, e))
    };
    let mut plan = Vec::new();
    for (index, change) in journal.changes.iter().enumerate() {
        if !is_document_path(&change.path) {
            return Err(Refusal::invalid(WHAT, format!("save journal names {:?}, which is not a project document", change.path)));
        }
        let before = payload(index, "old", change.before)?;
        let after = payload(index, "new", change.after)?;
        let target = relative_path(root, &change.path);
        let current = existing(&target)?;
        if current != before && current != after {
            return Err(Refusal::conflict(WHAT, format!("{} changed outside the interrupted save; recovery stopped", change.path)));
        }
        plan.push((target, current, after));
    }
    for (target, current, after) in plan {
        let parent = target.parent().ok_or_else(|| Refusal::invalid(WHAT, "a project document has no parent directory"))?;
        let mut sync_parent = true;
        if current != after {
            match after {
                Some(bytes) => {
                    fs::create_dir_all(parent).map_err(|e| io_error(WHAT, parent, e))?;
                    write_atomic(WHAT, &target, &bytes)?;
                    sync_parent = false;
                }
                None => fs::remove_file(&target).map_err(|e| io_error(WHAT, &target, e))?,
            }
        }
        // A previous replay may have updated a file without flushing its directory.
        if sync_parent && parent.try_exists().map_err(|e| io_error(WHAT, parent, e))? {
            sync_dir(parent)?;
        }
        checkpoint("published")?;
    }
    // Persist any newly created document directories before the old journal can disappear.
    sync_dir(root)?;
    let retired = reserve_dir(WHAT, root, RETIRED_PREFIX)?;
    let retired_journal = retired.join(JOURNAL_DIR);
    fs::rename(&journal_dir, &retired_journal).map_err(|e| io_error(WHAT, &retired_journal, e))?;
    checkpoint("retirement-renamed")?;
    // A later operation leaves this directory alone, so a crash before the rename is durable
    // cannot leave a replayable journal with its payloads removed.
    sync_dir(&retired)?;
    sync_dir(root)?;
    checkpoint("retirement-synced")?;
    let _ = fs::remove_dir_all(&retired);
    checkpoint("completed")
}

pub(crate) fn has_journal(root: &Path) -> Result<bool> {
    let path = root.join(JOURNAL_DIR);
    path.try_exists().map_err(|e| io_error(RECOVER, &path, e))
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
