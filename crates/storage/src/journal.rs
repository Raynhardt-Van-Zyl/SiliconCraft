//! Crash-safe publication of the documents that a save changes.
//!
//! The idea of a journal that is published by one rename and finished by whoever opens the folder next comes
//! from PCBCraft's `pcbcraft-storage` `folder.rs` (tangency-labs/pcbcraft, revision 94de587, MIT OR
//! Apache-2.0). The steps, and what each flush is for:
//!
//! 1. **Prepare.** Write the new contents of every changed document to a sibling (`V3.json.siliconcraft-tmp`)
//!    and flush each, on a few threads. Write the journal in a staging folder: for every document its
//!    fingerprint before and after. Flush it, and on Unix the staging folder and the folders with siblings.
//!    *Without these flushes a power loss after step 3 could leave a journal whose siblings are empty or
//!    missing.*
//! 2. **Check** that every document still holds what it held when the save read it, and that the system
//!    would let it be replaced.
//! 3. **Commit.** Rename the staging folder to `.siliconcraft-save` and, on Unix, flush the project folder.
//!    *Without this flush a renamed document could last where the journal does not.* It also covers the other
//!    new names in the project folder: until then no document has changed, so a journal that lasts without
//!    them is undone. A recovery begins with the same flush, because the program that renamed the journal may
//!    have stopped before it.
//! 4. **Publish.** Rename every sibling over its document and remove the documents that are gone, on a few
//!    threads. The order does not matter: until the journal is retired, the rest can be done by the next save
//!    or load.
//! 5. **Retire** the journal: on Unix flush the folders of the documents, *or the journal could be gone and
//!    a renamed document still old*. Then give the journal another name, flush that, *or it could come back
//!    with its files deleted*, and delete it.
//!
//! So a design is wholly old before step 3 and wholly new after it, and every document is flushed once.
//! Everything that needs space on the disk happens before the commit. Windows cannot flush a folder. NTFS
//! records changes to names in order, so a later rename does not outlast an earlier one there, but a save
//! that has just been reported as done can still be lost with the power.
//!
//! Something else than a save may change the files between the steps. A document that then holds neither the
//! old nor the new contents stops the save or its recovery, and is never overwritten.

use std::collections::BTreeSet;
use std::fs;
use std::io::{self, ErrorKind, Write};
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use siliconcraft_refusal::{Refusal, Result};

use crate::disk;
use crate::documents::Document;
use crate::fingerprint::Fingerprint;
use crate::folder::{
    JOURNAL_DIR, RETIRED_PREFIX, STAGE_PREFIX, document_path, io_error, is_document_path, reserve_dir, sync_folder, temporary_path, unused_name,
    write_new, write_sibling, write_synced,
};
use crate::retry::{Look, Patience, Step};

pub(crate) const SAVE: &str = "storage::save";
const RECOVER: &str = "storage::recover";
/// The journal's version, and in version 1 its documents.
const JOURNAL_FILE: &str = "journal.json";
/// The documents of a journal of version 2.
const CHANGES_FILE: &str = "changes.json";

/// A hook called at each step of a save, on any of its threads. Returning an error simulates a crash there
/// (tests).
pub(crate) type Checkpoint<'a> = &'a (dyn Fn(&str) -> Result<()> + Sync);

/// A document that a save writes, or removes if it has no new contents.
pub(crate) struct Edit<'a> {
    pub(crate) path: String,
    /// What the document on disk held when the save read it.
    pub(crate) before: Option<Fingerprint>,
    pub(crate) after: Option<Document<'a>>,
}

/// `journal.json`. The programs that know only version 1 read this file first, and say of any other version
/// that they do not support it. That is why version 2 keeps the file and lists its documents elsewhere.
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Journal {
    version: u32,
    changes: Vec<FirstVersionChange>,
}

/// A document of version 1. Its contents are in `<index>.old` and `<index>.new` in the journal.
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct FirstVersionChange {
    path: String,
    before: bool,
    after: bool,
}

/// `changes.json`, in the order of the paths.
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Changes<C> {
    changes: C,
}

/// A document that a save changes. Its new contents wait in its sibling.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Change {
    path: String,
    before: Option<Fingerprint>,
    after: Option<Fingerprint>,
}

/// What a save has put in the project folder before its commit, to take away if it fails.
#[derive(Default)]
struct Prepared {
    siblings: Vec<PathBuf>,
    stage: Option<PathBuf>,
    /// Document folders that did not exist.
    folders: Vec<PathBuf>,
    /// Whether the rename that commits the save has been tried.
    renames: bool,
}

impl Prepared {
    fn discard(self, patience: &mut Patience) {
        patience.discard_each(&self.siblings, disk::remove_file);
        if let Some(stage) = &self.stage {
            patience.discard(stage, || disk::remove_folder(stage));
        }
        // This fails, as it should, if something else has put a file there.
        patience.discard_each(&self.folders, |folder| fs::remove_dir(folder));
    }
}

/// A committed save. If it is not finished, the next save or load does that. It can only be undone while none of
/// the documents is in place, and only if their new contents are lost.
#[must_use]
pub(crate) struct Committed {
    changes: Vec<Change>,
    /// The list of the changes, which tells this journal from others.
    pub(crate) journal: Fingerprint,
    /// The wait count from before the documents were last checked.
    since: u32,
}

/// A save that failed at its commit or before.
pub(crate) struct Uncommitted {
    pub(crate) refusal: Refusal,
    /// Whether the edits can be committed all the same, because the rename that does it may have taken effect.
    pub(crate) in_doubt: bool,
}

/// Commit the edits, which are in the order of their paths, so that the folder will hold all of them. After an
/// error it holds none of them, unless that is in doubt.
pub(crate) fn commit(
    root: &Path,
    edits: &[Edit<'_>],
    patience: &mut Patience,
    checkpoint: Checkpoint<'_>,
) -> std::result::Result<Committed, Uncommitted> {
    if let Some(edit) = edits.iter().find(|edit| !is_document_path(&edit.path)) {
        let refusal = Refusal::invalid(SAVE, format!("{:?} is not a project document path", edit.path));
        return Err(Uncommitted { refusal, in_doubt: false });
    }
    let mut prepared = Prepared::default();
    prepare_and_commit(root, edits, &mut prepared, patience, checkpoint).map_err(|refusal| {
        // A rename of the staging folder that reports an error can have taken effect all the same. The journal then
        // finds no siblings, and the next save or load undoes the save. If they could not be removed, it finishes it.
        let renames = prepared.renames;
        prepared.discard(patience);
        Uncommitted { refusal, in_doubt: renames && may_have_journal(root, patience) }
    })
}

/// Whether there is a journal, or no way to tell.
fn may_have_journal(root: &Path, patience: &mut Patience) -> bool {
    has_journal(root, patience).unwrap_or(true) || !is_there(root, patience)
}

/// Whether the project folder can be seen. On a disk or a network share that is gone, its files look as if something
/// had removed them.
pub(crate) fn is_there(root: &Path, patience: &mut Patience) -> bool {
    patience.retry(Step::Read, root, || root.try_exists()).unwrap_or(false)
}

impl Committed {
    /// Put the new contents in place. The edits stay committed if this fails.
    pub(crate) fn finish(&self, root: &Path, patience: &mut Patience, checkpoint: Checkpoint<'_>) -> Result<()> {
        checkpoint("renamed")?;
        sync_folder(root)?;
        checkpoint("committed")?;
        publish(root, &self.changes.iter().collect::<Vec<_>>(), self.since, patience, checkpoint)?;
        retire(root, &self.changes, patience, checkpoint)
    }

    /// Whether a document already has its new contents, so that no recovery can undo the save any more. One that
    /// cannot be read counts as one that does not.
    pub(crate) fn is_final(&self, root: &Path, patience: &mut Patience) -> bool {
        let in_place = self.changes.iter().any(|change| {
            let target = document_path(root, &change.path);
            patience.retry(Step::Read, &target, || Fingerprint::of_file(&target)).is_ok_and(|now| now == change.after)
        });
        in_place && is_there(root, patience)
    }
}

/// Steps 1 to 3.
fn prepare_and_commit(
    root: &Path,
    edits: &[Edit<'_>],
    prepared: &mut Prepared,
    patience: &mut Patience,
    checkpoint: Checkpoint<'_>,
) -> Result<Committed> {
    let stage = reserve_dir(SAVE, root, STAGE_PREFIX, patience)?;
    prepared.stage = Some(stage.clone());
    let folders = folders(root, edits.iter().map(|edit| edit.path.as_str()));
    for folder in folders.iter().filter(|folder| *folder != root) {
        if create_folder(SAVE, folder, patience)? {
            prepared.folders.push(folder.clone());
        }
    }
    prepared.siblings = edits.iter().map(|edit| temporary_path(&document_path(root, &edit.path))).collect();
    let items: Vec<_> = edits.iter().zip(&prepared.siblings).collect();
    let fingerprints = patience.each(&items, |patience, (edit, sibling)| {
        let after = match &edit.after {
            Some(document) => Some(write_sibling(SAVE, sibling, patience, |output| document.write(output))?),
            None => {
                // Removing a document takes the right to change its folder. If that is missing, the save has
                // to fail before its commit.
                write_sibling(SAVE, sibling, patience, |_| Ok(()))?;
                patience.retry(Step::Discard, sibling, || disk::remove_file(sibling)).map_err(|e| io_error(SAVE, sibling, e))?;
                None
            }
        };
        checkpoint("sibling")?;
        Ok(after)
    })?;
    let changes: Vec<Change> =
        edits.iter().zip(fingerprints).map(|(edit, after)| Change { path: edit.path.clone(), before: edit.before, after }).collect();

    let written = write_new(SAVE, &stage.join(CHANGES_FILE), patience, |output| Ok(serde_json::to_writer(output, &Changes { changes: &changes })?))?;
    checkpoint("changes")?;
    let journal = serde_json::to_vec(&Journal { version: 2, changes: Vec::new() }).map_err(|e| Refusal::invalid(SAVE, e.to_string()))?;
    write_synced(SAVE, &stage.join(JOURNAL_FILE), &journal, patience)?;
    checkpoint("journal")?;
    for folder in folders.iter().chain([&stage]).filter(|folder| *folder != root) {
        sync_folder(folder)?;
    }
    checkpoint("prepared")?;

    let checked = patience.waits();
    patience.each(&changes, |patience, change| ready_to_publish(root, change, patience))?;
    checkpoint("checked")?;
    let journal_dir = root.join(JOURNAL_DIR);
    let look = || match fs::symlink_metadata(&stage) {
        Ok(_) => Ok(foreign_change(root, &changes)?.map_or(Look::Ready, |path| Look::Refuse(changed_during_save(path)))),
        // The staging folder is gone: a denied try moved it, if the journal is the one staged.
        Err(e) if e.kind() == ErrorKind::NotFound => {
            let staged = Fingerprint::of_file(&journal_dir.join(CHANGES_FILE))? == Some(written)
                && Fingerprint::of_file(&journal_dir.join(JOURNAL_FILE))? == Some(Fingerprint::of(&journal));
            Ok(if staged { Look::Done(()) } else { Look::Ready })
        }
        Err(e) => Err(e),
    };
    let commit = || disk::rename(&stage, &journal_dir);
    prepared.renames = true;
    patience.repeat(Step::Rename, &journal_dir, checked, commit, look, |e| io_error(SAVE, &journal_dir, e))?;
    Ok(Committed { changes, journal: written, since: checked })
}

/// The folders of some documents, each once.
fn folders<'a>(root: &Path, paths: impl Iterator<Item = &'a str>) -> Vec<PathBuf> {
    let names: BTreeSet<&str> = paths.map(|path| path.split_once('/').map_or("", |(folder, _)| folder)).collect();
    names.into_iter().map(|name| if name.is_empty() { root.to_path_buf() } else { root.join(name) }).collect()
}

/// Create a document folder where it is missing. Returns whether it was.
pub(crate) fn create_folder(what: &'static str, folder: &Path, patience: &mut Patience) -> Result<bool> {
    match patience.retry(Step::CreateFolders, folder, || disk::create_folder(folder)) {
        Ok(()) => Ok(true),
        Err(e) if e.kind() == ErrorKind::AlreadyExists => Ok(false),
        Err(e) => Err(io_error(what, folder, e)),
    }
}

pub(crate) fn changed_during_save(path: &str) -> Refusal {
    Refusal::conflict(SAVE, format!("{path} was changed by another program during the save; nothing was saved"))
}

/// Refuse a save while it can still be refused: if another program changed the document since the save read
/// it, if the document cannot be replaced, or if its new contents are gone.
fn ready_to_publish(root: &Path, change: &Change, patience: &mut Patience) -> Result<()> {
    let target = document_path(root, &change.path);
    let look = || Fingerprint::of_expendable_file(&target, change.after.is_some());
    let now = patience.retry(Step::Read, &target, look).map_err(|e| io_error(SAVE, &target, e))?;
    if now != change.before && now != change.after {
        return Err(changed_during_save(&change.path));
    }
    if let Some(after) = change.after {
        let sibling = temporary_path(&target);
        let length = patience.retry(Step::Read, &sibling, || fs::symlink_metadata(&sibling)).map_err(|e| io_error(SAVE, &sibling, e))?.len();
        if length != after.bytes {
            return Err(Refusal::conflict(SAVE, format!("{} was changed by another program during the save; nothing was saved", sibling.display())));
        }
    }
    Ok(())
}

/// The first document that holds neither its previous nor its new contents.
fn foreign_change<'a>(root: &Path, changes: &'a [Change]) -> io::Result<Option<&'a str>> {
    enum Stop<'a> {
        Changed(&'a str),
        Unknown(io::Error),
    }
    let looked = Patience::single_try().each(&changes.iter().collect::<Vec<_>>(), |_, change| {
        let now = Fingerprint::of_file(&document_path(root, &change.path)).map_err(Stop::Unknown)?;
        if now != change.before && now != change.after { Err(Stop::Changed(change.path.as_str())) } else { Ok(()) }
    });
    match looked {
        Ok(_) => Ok(None),
        Err(Stop::Changed(path)) => Ok(Some(path)),
        Err(Stop::Unknown(error)) => Err(error),
    }
}

/// Step 4: put the new contents of every change in place. After any wait since the wait count was `since`,
/// each document is checked again before it is replaced or removed.
fn publish(root: &Path, changes: &[&Change], since: u32, patience: &mut Patience, checkpoint: Checkpoint<'_>) -> Result<()> {
    patience.each(changes, |patience, change| {
        let target = document_path(root, &change.path);
        let look = || {
            let now = Fingerprint::of_file(&target)?;
            Ok(if now == change.after {
                Look::Done(())
            } else if now != change.before {
                Look::Refuse(changed_during_recovery(&change.path))
            } else if is_lost(root, change) {
                Look::Refuse(lost_during_save(&target))
            } else {
                Look::Ready
            })
        };
        let refuse = |e: io::Error| match e.kind() {
            ErrorKind::NotFound if is_lost(root, change) => lost_during_save(&target),
            _ => io_error(RECOVER, &target, e),
        };
        if change.after.is_some() {
            let sibling = temporary_path(&target);
            patience.repeat(Step::Rename, &target, since, || disk::rename(&sibling, &target), look, refuse)?;
            if patience.waits() != since {
                // The look may have found the new contents in place without a rename, which leaves the sibling.
                patience.discard(&sibling, || disk::remove_file(&sibling));
            }
        } else {
            let remove = || match disk::remove_file(&target) {
                // Another program has removed it since the check, which is all that was wanted.
                Err(e) if e.kind() == ErrorKind::NotFound => Ok(()),
                result => result,
            };
            patience.repeat(Step::Remove, &target, since, remove, look, refuse)?;
        }
        checkpoint("published")
    })?;
    Ok(())
}

/// Whether something has removed the new contents of a document before they were put in place.
fn is_lost(root: &Path, change: &Change) -> bool {
    let target = document_path(root, &change.path);
    change.after.is_some()
        && fs::symlink_metadata(temporary_path(&target)).is_err_and(|e| e.kind() == ErrorKind::NotFound)
        && Fingerprint::of_file(&target).is_ok_and(|now| now != change.after)
        && is_there(root, &mut Patience::single_try())
}

/// The next save or load finds out what this means: it undoes the save, or stops if other documents are in place.
fn lost_during_save(target: &Path) -> Refusal {
    let reason = format!(
        "another program removed {} before a save had put it in place, so the design of that save is not saved. Save again or open the \
         project to go on from what is there",
        temporary_path(target).display()
    );
    Refusal::conflict(RECOVER, reason)
}

fn changed_during_recovery(path: &str) -> Refusal {
    let reason = format!(
        "another program changed {path} before an interrupted save had put its files in place. The project can be opened and saved \
         again once this file holds what it held before that save or what the save was to write"
    );
    Refusal::conflict(RECOVER, reason)
}

/// Step 5: make the published documents durable and take the journal away.
fn retire(root: &Path, changes: &[Change], patience: &mut Patience, checkpoint: Checkpoint<'_>) -> Result<()> {
    // This includes documents that were found in place: an interrupted save may have renamed them without
    // flushing their folder.
    for folder in folders(root, changes.iter().map(|change| change.path.as_str())).iter().filter(|folder| *folder != root) {
        // Someone may have removed the folder of a document that is gone.
        if patience.retry(Step::Read, folder, || folder.try_exists()).map_err(|e| io_error(RECOVER, folder, e))? {
            sync_folder(folder)?;
        }
    }
    sync_folder(root)?;
    checkpoint("durable")?;
    let journal_dir = root.join(JOURNAL_DIR);
    // Nothing had this name, so a denied try gave it to the journal if something has it now. Renaming takes
    // no space on the disk, which may be full by now.
    let retired = unused_name(root, RETIRED_PREFIX, patience)?;
    let look = || Ok(if retired.try_exists()? { Look::Done(()) } else { Look::Ready });
    let since = patience.waits();
    patience.repeat(Step::Rename, &retired, since, || disk::rename(&journal_dir, &retired), look, |e| io_error(RECOVER, &retired, e))?;
    checkpoint("retirement-renamed")?;
    // Nothing in this directory is deleted before this flush, here or by a later save, which flushes the
    // project folder first. So a crash cannot leave a replayable journal with its files removed.
    sync_folder(root)?;
    checkpoint("retirement-synced")?;
    patience.discard(&retired, || disk::remove_folder(&retired));
    checkpoint("completed")
}

/// Where a document of an interrupted save stands.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Progress {
    /// It holds its new contents.
    Published,
    /// It holds its previous contents, and the new ones are ready.
    Pending,
    /// It holds its previous contents, and the new ones are missing or damaged.
    Lost,
}

/// Complete an interrupted save, if there is one. Every document named in the journal must still hold its old
/// or its new contents; anything else means another program changed it, and recovery stops without writing.
///
/// If new contents are missing, the save cannot be completed. It is undone when no document has changed yet,
/// which leaves the old design whole. Otherwise recovery stops, and keeps the journal for a person to look at.
pub(crate) fn recover(root: &Path, patience: &mut Patience, checkpoint: Checkpoint<'_>) -> Result<()> {
    if !has_journal(root, patience)? {
        return Ok(());
    }
    let journal_dir = root.join(JOURNAL_DIR);
    let journal: Journal = read_json(&journal_dir.join(JOURNAL_FILE), patience)?;
    let checked = patience.waits();
    let changes = match journal.version {
        1 => first_version_changes(&journal_dir, &journal.changes, patience)?,
        2 => read_json::<Changes<Vec<Change>>>(&journal_dir.join(CHANGES_FILE), patience)?.changes,
        version => return Err(Refusal::unsupported(RECOVER, format!("save journal version {version}"))),
    };
    check_paths(&changes)?;
    let first_version = journal.version == 1;
    let progress = patience.each(&changes, |patience, change| progress(root, change, first_version, patience))?;
    let pending: Vec<(usize, &Change)> =
        changes.iter().enumerate().zip(&progress).filter(|(_, at)| **at == Progress::Pending).map(|(change, _)| change).collect();
    let lost = changes.iter().zip(&progress).find(|(_, at)| **at == Progress::Lost).map(|(change, _)| change);
    if let Some(lost) = lost {
        if progress.contains(&Progress::Published) {
            let reason = format!(
                "another program changed or removed {} before an interrupted save had put it in place, and other files are new already. \
                 The project can be opened and saved again once this file holds what that save wrote to it",
                temporary_path(&document_path(root, &lost.path)).display()
            );
            return Err(Refusal::conflict(RECOVER, reason));
        }
        retire(root, &changes, patience, checkpoint)?;
        let siblings: Vec<PathBuf> = changes.iter().map(|change| temporary_path(&document_path(root, &change.path))).collect();
        patience.discard_each(&siblings, disk::remove_file);
        return Ok(());
    }
    sync_folder(root)?;
    if first_version {
        // The new contents are in the journal, which stays until the documents are in place.
        for folder in folders(root, pending.iter().map(|(_, change)| change.path.as_str())).iter().filter(|folder| *folder != root) {
            create_folder(RECOVER, folder, patience)?;
        }
        patience.each(&pending, |patience, (index, change)| copy_to_sibling(root, &journal_dir, *index, change, patience))?;
        checkpoint("copied")?;
    }
    publish(root, &pending.into_iter().map(|(_, change)| change).collect::<Vec<_>>(), checked, patience, checkpoint)?;
    retire(root, &changes, patience, checkpoint)
}

pub(crate) fn has_journal(root: &Path, patience: &mut Patience) -> Result<bool> {
    let path = root.join(JOURNAL_DIR);
    patience.retry(Step::Read, &path, || path.try_exists()).map_err(|e| io_error(RECOVER, &path, e))
}

/// Whether this is the journal in the folder. It is not if that cannot be read.
pub(crate) fn is_current(root: &Path, journal: Fingerprint, patience: &mut Patience) -> bool {
    let path = root.join(JOURNAL_DIR).join(CHANGES_FILE);
    patience.retry(Step::Read, &path, || Fingerprint::of_file(&path)).is_ok_and(|current| current == Some(journal))
}

fn read_json<T: serde::de::DeserializeOwned>(path: &Path, patience: &mut Patience) -> Result<T> {
    let bytes = patience.retry(Step::Read, path, || fs::read(path)).map_err(|e| io_error(RECOVER, path, e))?;
    serde_json::from_slice(&bytes).map_err(|e| Refusal::invalid(RECOVER, format!("unreadable save journal: {}: {e}", path.display())))
}

/// Refuse a journal that names a file twice, because the documents are worked on side by side, or that names
/// anything but documents.
fn check_paths(changes: &[Change]) -> Result<()> {
    if let Some(change) = changes.iter().find(|change| !is_document_path(&change.path)) {
        return Err(Refusal::invalid(RECOVER, format!("save journal names {:?}, which is not a project document", change.path)));
    }
    if let Some([_, change]) = changes.array_windows().find(|[a, b]| a.path >= b.path) {
        return Err(Refusal::invalid(RECOVER, format!("save journal names {:?} twice or out of order", change.path)));
    }
    Ok(())
}

fn progress(root: &Path, change: &Change, first_version: bool, patience: &mut Patience) -> Result<Progress> {
    let target = document_path(root, &change.path);
    let mut fingerprint = |path: &Path| patience.retry(Step::Read, path, || Fingerprint::of_file(path)).map_err(|e| io_error(RECOVER, path, e));
    let now = fingerprint(&target)?;
    if now == change.after {
        return Ok(Progress::Published);
    }
    if now != change.before {
        return Err(changed_during_recovery(&change.path));
    }
    let ready = first_version || change.after.is_none() || fingerprint(&temporary_path(&target))? == change.after;
    Ok(if ready { Progress::Pending } else { Progress::Lost })
}

/// The changes of a journal that an earlier version of SiliconCraft wrote. It holds the previous and the new
/// contents of every document.
fn first_version_changes(journal_dir: &Path, changes: &[FirstVersionChange], patience: &mut Patience) -> Result<Vec<Change>> {
    let changes: Vec<_> = changes.iter().enumerate().collect();
    patience.each(&changes, |patience, (index, change)| {
        let mut contents = |suffix: &str, present: bool| {
            if !present {
                return Ok(None);
            }
            let path = journal_dir.join(format!("{index}.{suffix}"));
            let read = || Fingerprint::of_file(&path)?.map(Some).ok_or_else(|| ErrorKind::NotFound.into());
            patience.retry(Step::Read, &path, read).map_err(|e| io_error(RECOVER, &path, e))
        };
        Ok(Change { path: change.path.clone(), before: contents("old", change.before)?, after: contents("new", change.after)? })
    })
}

/// Copy the new contents of a document from a journal of version 1 to its sibling.
fn copy_to_sibling(root: &Path, journal_dir: &Path, index: usize, change: &Change, patience: &mut Patience) -> Result<()> {
    let Some(after) = change.after else { return Ok(()) };
    let from = journal_dir.join(format!("{index}.new"));
    let sibling = temporary_path(&document_path(root, &change.path));
    let copied = write_sibling(RECOVER, &sibling, patience, |output| io::copy(&mut fs::File::open(&from)?, output).and_then(|_| output.flush()))?;
    if copied != after {
        return Err(Refusal::conflict(RECOVER, format!("{} changed during recovery; recovery stopped", from.display())));
    }
    Ok(())
}
