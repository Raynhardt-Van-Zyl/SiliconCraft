//! The project as it was before a merge, in a folder of its own (`docs/adr/0008-merging-branches.md`).
//!
//! A merge takes the place of whatever design files Git and people have left, and nothing can tell for certain that all
//! of it is saved elsewhere. So before the first of them changes, all are copied to the folder `before-merge-<number>` in
//! the project. With the manifest and the technology lock beside them, that is a project too, which opens if this one did.
//! Its `.gitignore` keeps it out of commits. No command removes it.
//!
//! The copy is made in a staging folder, as the journal of a save is, and gets its name once it is whole and flushed. So a
//! folder with that name is never a part of a copy. On Unix the project folder is flushed after that too. *Without this
//! flush the commit of the save could last where the name does not, and the next save would take the copy away with the
//! other staging folders.*

use std::fs::{self, File};
use std::io::{self, ErrorKind, Read, Seek};
use std::path::Path;

use crate::disk;
use crate::folder::{self, DOCUMENT_DIRS, STAGE_PREFIX, io_error};
use crate::journal::{Checkpoint, Edit, SAVE, changed_during_save, create_folder};
use crate::retry::{Look, Patience, Step};
use crate::{PROJECT_FILE, Refusal, Result, TECHNOLOGY_LOCK};

const PREFIX: &str = "before-merge-";
pub(crate) const GIT_IGNORE: &str = "\
# The project as it was before siliconcraft-cli merge replaced its design. Git leaves this folder out.
# Remove it when you need it no longer.
*
";

/// Copy the project to a new folder in it, before a save makes these edits. Returns the name of that folder. After an
/// error there is none, and the project is as it was.
///
/// `manifest` is the open and locked manifest, because Windows lets nobody read a locked file in another way.
pub(crate) fn keep(root: &Path, manifest: &File, edits: &[Edit<'_>], patience: &mut Patience, checkpoint: Checkpoint<'_>) -> Result<String> {
    let stage = folder::reserve_dir(SAVE, root, STAGE_PREFIX, patience)?;
    let named = copy_project(root, manifest, &stage, edits, patience).and_then(|()| publish(root, &stage, patience));
    let name = named.inspect_err(|_| patience.discard(&stage, || disk::remove_folder(&stage)))?;
    match folder::sync_folder(root).and_then(|()| checkpoint("kept")) {
        Ok(()) => Ok(name),
        Err(refusal) => {
            discard(root, &name, patience);
            Err(refusal)
        }
    }
}

/// Say where the copy is, in the message of a save that failed after its commit or does not know of it.
pub(crate) fn name_in(mut refusal: Refusal, root: &Path, name: &str) -> Refusal {
    if let Refusal::Io { reason, .. } | Refusal::Conflict { reason, .. } = &mut refusal {
        let end = if reason.ends_with('.') { "" } else { "." };
        *reason += &format!("{end} The project as it was is in {}.", root.join(name).display());
    }
    refusal
}

/// Take the copy away after a save that has changed nothing. It gets another name first, and keeps that after a power
/// loss, so that a part of it is never taken for the whole. What cannot be removed is left for the next save.
pub(crate) fn discard(root: &Path, name: &str, patience: &mut Patience) {
    let Ok(stage) = folder::unused_name(root, STAGE_PREFIX, patience) else { return };
    let kept = root.join(name);
    patience.discard(&kept, || disk::rename(&kept, &stage));
    if disk::sync_folder(root).is_ok() {
        patience.discard(&stage, || disk::remove_folder(&stage));
    }
}

/// The folder of the last copy, if there is one.
pub(crate) fn last(root: &Path, patience: &mut Patience) -> Result<Option<(u64, String)>> {
    let list = || {
        let mut last = None;
        for entry in fs::read_dir(root)? {
            let entry = entry?;
            let number = |name: &str| name.strip_prefix(PREFIX)?.parse().ok();
            let found = entry.file_name().to_str().and_then(|name| Some((number(name)?, name.to_owned())));
            if found.is_some() && entry.file_type()?.is_dir() {
                last = last.max(found);
            }
        }
        Ok(last)
    };
    patience.retry(Step::Read, root, list).map_err(|e| io_error(SAVE, root, e))
}

fn copy_project(root: &Path, mut manifest: &File, stage: &Path, edits: &[Edit<'_>], patience: &mut Patience) -> Result<()> {
    folder::write_synced(SAVE, &stage.join(".gitignore"), GIT_IGNORE.as_bytes(), patience)?;
    let mut text = Vec::new();
    manifest.rewind().and_then(|()| manifest.read_to_end(&mut text)).map_err(|e| io_error(SAVE, &root.join(PROJECT_FILE), e))?;
    folder::write_synced(SAVE, &stage.join(PROJECT_FILE), &text, patience)?;
    let lock = root.join(TECHNOLOGY_LOCK);
    let read = || match fs::read(&lock) {
        Err(e) if e.kind() == ErrorKind::NotFound => Ok(None),
        text => text.map(Some),
    };
    if let Some(text) = patience.retry(Step::Read, &lock, read).map_err(|e| io_error(SAVE, &lock, e))? {
        folder::write_synced(SAVE, &stage.join(TECHNOLOGY_LOCK), &text, patience)?;
    }

    let folders = DOCUMENT_DIRS.map(|name| stage.join(name));
    for folder in &folders {
        create_folder(SAVE, folder, patience)?;
    }
    let copied = folder::copy_documents(root, stage, patience)?;
    // The commit compares each file with the same fingerprint. So what it lets the save replace is what has been copied.
    if let Some(edit) = edits.iter().find(|edit| edit.before.is_some() && copied.get(&edit.path) != edit.before.as_ref()) {
        return Err(changed_during_save(&edit.path));
    }
    folders.iter().map(|folder| folder.as_path()).chain([stage]).try_for_each(folder::sync_folder)
}

/// Give the finished copy the next name that nothing in the project has.
fn publish(root: &Path, stage: &Path, patience: &mut Patience) -> Result<String> {
    let mut number = last(root, patience)?.map_or(0, |(number, _)| number);
    let (name, path) = loop {
        number = number.checked_add(1).ok_or_else(|| {
            let highest = root.join(format!("{PREFIX}{number}"));
            let reason = format!("{} has the highest number that such a folder can have. Give it another name and save again", highest.display());
            Refusal::invalid(SAVE, reason)
        })?;
        let name = format!("{PREFIX}{number}");
        let path = root.join(&name);
        match patience.retry(Step::Read, &path, || fs::symlink_metadata(&path)) {
            Err(e) if e.kind() == ErrorKind::NotFound => break (name, path),
            Err(e) => return Err(io_error(SAVE, &path, e)),
            // Such as a file, or a folder with the same name in capitals.
            Ok(_) => {}
        }
    };
    // Only a denied try can have moved the staging folder.
    let look = || io::Result::Ok(if stage.try_exists()? { Look::Ready } else { Look::Done(()) });
    let since = patience.waits();
    patience.repeat(Step::Rename, &path, since, || disk::rename(stage, &path), look, |e| io_error(SAVE, &path, e))?;
    Ok(name)
}
