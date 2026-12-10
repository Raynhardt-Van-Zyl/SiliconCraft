//! Crash-safe publication of a set of project documents.
//!
//! Follows the design of PCBCraft's `pcbcraft-storage` `folder.rs` (tangency-labs/pcbcraft, revision
//! 94de587, MIT OR Apache-2.0): stage every changed document and its previous bytes, publish a journal
//! by renaming the staging folder, then replay the journal. A save interrupted at any point is
//! completed by the next save or load, so the folder ends up wholly old or wholly new. A file changed by
//! something else in the meantime stops recovery rather than being overwritten.
//!
//! Simplified from PCBCraft: payloads are compared byte for byte instead of by SHA-256, there is no
//! folder lock and no handle-bound directory traversal. ATTRIBUTION.md records the differences.

use std::collections::{BTreeMap, BTreeSet};
use std::fs::{self, OpenOptions};
use std::io::{ErrorKind, Write};
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use siliconcraft_refusal::{Refusal, Result};

/// Documents by their `/`-separated path relative to the project folder.
pub(crate) type Documents = BTreeMap<String, Vec<u8>>;

/// A save's journal, present only while a save is being published.
pub(crate) const JOURNAL_DIR: &str = ".siliconcraft-save";
const STAGE_PREFIX: &str = ".siliconcraft-stage-";
const WHAT: &str = "storage::save";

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
    for dir in ["libraries", "layouts", "schematics", "views"] {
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
fn write_synced(path: &Path, bytes: &[u8]) -> Result<()> {
    let mut file = OpenOptions::new().write(true).create_new(true).open(path).map_err(|e| io_error(WHAT, path, e))?;
    file.write_all(bytes).and_then(|()| file.sync_all()).map_err(|e| io_error(WHAT, path, e))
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
    temporary.push(".siliconcraft-tmp");
    let temporary = PathBuf::from(temporary);
    let _ = fs::remove_file(&temporary);
    write_synced(&temporary, bytes).map_err(|e| match e {
        Refusal::Io { reason, .. } => Refusal::io(what, reason),
        other => other,
    })?;
    fs::rename(&temporary, path).map_err(|e| io_error(what, path, e))?;
    if let Some(parent) = path.parent() {
        sync_dir(parent)?;
    }
    Ok(())
}

fn relative_path(root: &Path, relative: &str) -> PathBuf {
    relative.split('/').fold(root.to_path_buf(), |path, piece| path.join(piece))
}

/// Publish `documents` as the folder's complete set of documents: changed ones are written, missing
/// ones removed, files that are not documents left alone.
pub(crate) fn save(root: &Path, documents: &Documents, checkpoint: Checkpoint<'_>) -> Result<()> {
    if let Some(path) = documents.keys().find(|p| !is_document_path(p)) {
        return Err(Refusal::invalid(WHAT, format!("{path:?} is not a project document path")));
    }
    recover(root, &mut |_| Ok(()))?;
    let baseline = read_documents(root)?;
    if &baseline == documents {
        return Ok(());
    }
    let stage = root.join(format!("{STAGE_PREFIX}{}", std::process::id()));
    if stage.exists() {
        fs::remove_dir_all(&stage).map_err(|e| io_error(WHAT, &stage, e))?;
    }
    fs::create_dir(&stage).map_err(|e| io_error(WHAT, &stage, e))?;
    let mut changes = Vec::new();
    let paths: BTreeSet<&String> = baseline.keys().chain(documents.keys()).collect();
    for path in paths {
        let (before, after) = (baseline.get(path), documents.get(path));
        if before == after {
            continue;
        }
        let index = changes.len();
        if let Some(bytes) = before {
            write_synced(&stage.join(format!("{index}.old")), bytes)?;
        }
        if let Some(bytes) = after {
            write_synced(&stage.join(format!("{index}.new")), bytes)?;
        }
        checkpoint("payload")?;
        changes.push(Change { path: path.clone(), before: before.is_some(), after: after.is_some() });
    }
    let journal = serde_json::to_vec(&Journal { version: 1, changes }).map_err(|e| Refusal::invalid(WHAT, e.to_string()))?;
    write_synced(&stage.join("journal.json"), &journal)?;
    sync_dir(&stage)?;
    checkpoint("staged")?;
    // Renaming the staging folder into place is the commit point.
    let journal_dir = root.join(JOURNAL_DIR);
    fs::rename(&stage, &journal_dir).map_err(|e| io_error(WHAT, &journal_dir, e))?;
    sync_dir(root)?;
    checkpoint("journal")?;
    recover(root, checkpoint)
}

/// Complete an interrupted save, if there is one. Every document named in the journal must still
/// hold its old or its new bytes; anything else means another program changed it, and recovery
/// stops without writing.
pub(crate) fn recover(root: &Path, checkpoint: Checkpoint<'_>) -> Result<()> {
    const WHAT: &str = "storage::recover";
    let journal_dir = root.join(JOURNAL_DIR);
    if !journal_dir.exists() {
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
        if current != after {
            match after {
                Some(bytes) => {
                    if let Some(parent) = target.parent() {
                        fs::create_dir_all(parent).map_err(|e| io_error(WHAT, parent, e))?;
                    }
                    write_atomic(WHAT, &target, &bytes)?;
                }
                None => fs::remove_file(&target).map_err(|e| io_error(WHAT, &target, e))?,
            }
        }
        checkpoint("published")?;
    }
    fs::remove_dir_all(&journal_dir).map_err(|e| io_error(WHAT, &journal_dir, e))?;
    sync_dir(root)?;
    checkpoint("completed")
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
