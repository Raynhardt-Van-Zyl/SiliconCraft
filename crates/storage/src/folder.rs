//! The documents in a project folder: which files they are, reading all of them, and replacing one file.
//!
//! Publishing several documents together is in `journal.rs`. Callers hold the lock on the project manifest
//! throughout. File operations that Windows denies for a moment are repeated (see `retry.rs`).

use std::collections::BTreeMap;
use std::fs::{self, File};
use std::io::{self, ErrorKind, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};

use siliconcraft_refusal::{Refusal, Result};

use crate::disk;
use crate::fingerprint::{Fingerprint, Output, not_a_regular_file};
use crate::retry::{Look, Patience, Step};

/// A save's journal, present only while a save is being published.
pub(crate) const JOURNAL_DIR: &str = ".siliconcraft-save";
pub(crate) const RETIRED_PREFIX: &str = ".siliconcraft-save-retired-";
pub(crate) const STAGE_PREFIX: &str = ".siliconcraft-stage-";
pub(crate) const TEMP_SUFFIX: &str = ".siliconcraft-tmp";
pub(crate) const DOCUMENT_DIRS: [&str; 4] = ["libraries", "layouts", "schematics", "views"];
const WHAT: &str = "storage::save";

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
        Ok(metadata) if !metadata.is_file() => Err(not_a_regular_file()),
        Ok(_) => fs::read(path).map(Some),
    }
}

/// What the document files in a project folder hold.
pub(crate) struct Found<R> {
    /// Each document by its `/`-separated path relative to the project folder.
    pub(crate) documents: BTreeMap<String, (Fingerprint, R)>,
    /// Siblings with the new contents of numbered documents, which a save that was cut off never published.
    pub(crate) abandoned: Vec<PathBuf>,
}

impl<R> Found<R> {
    fn fingerprints(&self) -> BTreeMap<String, Fingerprint> {
        self.documents.iter().map(|(path, &(fingerprint, _))| (path.clone(), fingerprint)).collect()
    }
}

/// Every document currently in the folder, as `read` returns it. A wait gives another program time to
/// replace documents that were already read, which would mix two designs. The folder is then read again,
/// until a reading needs no wait or finds the same documents as the one before it.
pub(crate) fn read_documents<R: Send>(
    root: &Path,
    patience: &mut Patience,
    read: impl Fn(&str, &Path) -> io::Result<Option<(Fingerprint, R)>> + Sync,
) -> Result<Found<R>> {
    let mut earlier = None;
    loop {
        let since = patience.waits();
        let found = read_documents_once(root, patience, &read)?;
        if patience.waits() == since {
            return Ok(found);
        }
        let fingerprints = found.fingerprints();
        if earlier.as_ref() == Some(&fingerprints) {
            return Ok(found);
        }
        earlier = Some(fingerprints);
    }
}

fn read_documents_once<R: Send>(
    root: &Path,
    patience: &mut Patience,
    read: &(impl Fn(&str, &Path) -> io::Result<Option<(Fingerprint, R)>> + Sync),
) -> Result<Found<R>> {
    let mut paths = vec!["design.json".to_string()];
    let mut abandoned = Vec::new();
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
            if is_document_path(&relative) {
                paths.push(relative);
            } else if relative.strip_suffix(TEMP_SUFFIX).is_some_and(is_document_path) {
                abandoned.push(entry.path());
            }
        }
    }
    paths.sort_unstable();
    let documents = patience.each(&paths, |patience, relative| {
        let path = document_path(root, relative);
        patience.retry(Step::Read, &path, || read(relative, &path)).map_err(|e| io_error(WHAT, &path, e))
    })?;
    let documents = paths.into_iter().zip(documents).filter_map(|(path, document)| Some((path, document?))).collect();
    Ok(Found { documents, abandoned })
}

/// Copy every document to a folder that has the folders for them, flush the copies and return their fingerprints.
pub(crate) fn copy_documents(root: &Path, to: &Path, patience: &mut Patience) -> Result<BTreeMap<String, Fingerprint>> {
    let copy = |relative: &str, path: &Path| {
        match fs::symlink_metadata(path) {
            Err(e) if e.kind() == ErrorKind::NotFound => return Ok(None),
            Err(e) => return Err(e),
            Ok(metadata) if !metadata.is_file() => return Err(not_a_regular_file()),
            Ok(_) => {}
        }
        let contents = |output: &mut Output<&File>| io::copy(&mut File::open(path)?, output).map(drop);
        Ok(Some((create_anew(&document_path(to, relative), &contents)?, ())))
    };
    Ok(read_documents(root, patience, copy)?.fingerprints())
}

/// Write a new file that only this call uses, and flush it to disk.
pub(crate) fn write_synced(what: &'static str, path: &Path, bytes: &[u8], patience: &mut Patience) -> Result<()> {
    write_new(what, path, patience, |output| output.write_all(bytes)).map(drop)
}

/// Write a new file that only this call uses, flush it to disk and return the fingerprint of its contents.
pub(crate) fn write_new(
    what: &'static str,
    path: &Path,
    patience: &mut Patience,
    contents: impl Fn(&mut Output<&File>) -> io::Result<()>,
) -> Result<Fingerprint> {
    let mut denied_before = false;
    let write = || {
        if std::mem::replace(&mut denied_before, true) {
            // The denied try may have left a part of the file.
            match disk::remove_file(path) {
                Err(e) if e.kind() != ErrorKind::NotFound => return Err(e),
                _ => {}
            }
        }
        create_and_flush(path, &contents)
    };
    patience.retry(Step::Write, path, write).map_err(|e| io_error(what, path, e))
}

fn create_and_flush(path: &Path, contents: &impl Fn(&mut Output<&File>) -> io::Result<()>) -> io::Result<Fingerprint> {
    let file = disk::create_file(path)?;
    let fingerprint = Fingerprint::while_writing(&file, contents)?;
    disk::flush(&file, path)?;
    Ok(fingerprint)
}

/// As [`create_and_flush`], in place of a file that is there from an earlier try.
fn create_anew(path: &Path, contents: &impl Fn(&mut Output<&File>) -> io::Result<()>) -> io::Result<Fingerprint> {
    match create_and_flush(path, contents) {
        Err(e) if e.kind() == ErrorKind::AlreadyExists => {
            disk::remove_file(path)?;
            create_and_flush(path, contents)
        }
        result => result,
    }
}

/// Write and flush the sibling that holds the new contents of a document, in place of one that a save left
/// behind when it was cut off. The names of these siblings are reserved for saves.
pub(crate) fn write_sibling(
    what: &'static str,
    path: &Path,
    patience: &mut Patience,
    contents: impl Fn(&mut Output<&File>) -> io::Result<()>,
) -> Result<Fingerprint> {
    patience.retry(Step::Write, path, || create_anew(path, &contents)).map_err(|e| io_error(what, path, e))
}

pub(crate) fn sync_folder(path: &Path) -> Result<()> {
    disk::sync_folder(path).map_err(|e| io_error(WHAT, path, e))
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
    match patience.retry(Step::Discard, &temporary, || disk::remove_file(&temporary)) {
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
    patience.repeat(Step::Rename, path, since, || disk::rename(from, path), look, |e| io_error(what, path, e))?;
    if patience.waits() != since {
        // The look may have found the target in place without a rename, which leaves the sibling.
        patience.discard(from, || disk::remove_file(from));
    }
    if let Some(parent) = path.parent() {
        sync_folder(parent)?;
    }
    Ok(())
}

/// Where a document is in the project folder.
pub(crate) fn document_path(root: &Path, relative: &str) -> PathBuf {
    relative.split('/').fold(root.to_path_buf(), |path, piece| path.join(piece))
}

/// A name that this process has not used before.
fn fresh_name(root: &Path, prefix: &str) -> PathBuf {
    static NEXT: AtomicUsize = AtomicUsize::new(0);
    root.join(format!("{prefix}{}-{}", std::process::id(), NEXT.fetch_add(1, Ordering::Relaxed)))
}

/// A name that nothing in the folder has.
pub(crate) fn unused_name(root: &Path, prefix: &str, patience: &mut Patience) -> Result<PathBuf> {
    loop {
        let path = fresh_name(root, prefix);
        match patience.retry(Step::Read, &path, || fs::symlink_metadata(&path)) {
            Err(e) if e.kind() == ErrorKind::NotFound => return Ok(path),
            Err(e) => return Err(io_error(WHAT, &path, e)),
            Ok(_) => {}
        }
    }
}

/// The staging folders and retired journals that earlier saves left behind. While the caller holds the lock on the
/// project, no other save uses them. What cannot be listed is left for the next save, and the steps after this can
/// still wait.
pub(crate) fn abandoned_folders(root: &Path, patience: &mut Patience) -> Vec<PathBuf> {
    let is_reserved = |name: &str| {
        let number = |text: &str| !text.is_empty() && text.bytes().all(|b| b.is_ascii_digit());
        let rest = [STAGE_PREFIX, RETIRED_PREFIX].into_iter().find_map(|prefix| name.strip_prefix(prefix));
        rest.and_then(|rest| rest.split_once('-')).is_some_and(|(process, count)| number(process) && number(count))
    };
    let list = || {
        let mut found = Vec::new();
        for entry in fs::read_dir(root)? {
            let entry = entry?;
            if entry.file_name().to_str().is_some_and(is_reserved) && entry.file_type()?.is_dir() {
                found.push(entry.path());
            }
        }
        Ok(found)
    };
    patience.sparing(|patience| patience.retry(Step::Read, root, list)).unwrap_or_default()
}

/// Reserve a fresh directory without moving or deleting any existing project entries.
pub(crate) fn reserve_dir(what: &'static str, root: &Path, prefix: &str, patience: &mut Patience) -> Result<PathBuf> {
    loop {
        let path = fresh_name(root, prefix);
        // A directory left by a denied try counts as taken, like any other.
        match patience.retry(Step::Reserve, &path, || disk::create_folder(&path)) {
            Ok(()) => return Ok(path),
            Err(error) if error.kind() == ErrorKind::AlreadyExists => {}
            Err(error) => return Err(io_error(what, &path, error)),
        }
    }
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
