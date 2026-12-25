//! Native project folders: deterministic, Git-friendly saves, recovery, technology locks and archives
//!
//! - Design: DESIGN_SPEC.md §12.3
//! - Milestone: M0
//! - Reuse: the crash-safe save follows PCBCraft's `pcbcraft-storage` `folder.rs` (tangency-labs/pcbcraft,
//!   revision 94de587) with attribution; see `journal.rs` and ATTRIBUTION.md.
//!
//! **Status: create, load, save and technology locks are implemented; autosave recovery and archives
//! are stubs.** The folder layout is recorded in `docs/adr/0002-project-folder-format.md`:
//!
//! ```text
//! amplifier/
//! ├── project.toml           the manifest
//! ├── .gitattributes         how Git treats the design files
//! ├── technology.lock        the PDK lock, once a PDK is chosen
//! ├── design.json            format tag, id counter and revision
//! ├── libraries/L<id>.json   a library and its cells
//! ├── layouts/V<id>.json     layout views
//! ├── schematics/V<id>.json  schematic views
//! ├── views/V<id>.json       symbol, abstract, behavioural and extracted views
//! └── before-merge-<n>/      the project as it was before a merge, which nothing else reads
//! ```
//!
//! Git merges text, and two designs that are merged as text can fail to open or be a drawing that nobody made.
//! So a new project has a `.gitattributes` that keeps Git from joining two versions of one design file. Nothing
//! else reads it. A file that Git has left with conflict marks, or a design whose files do not fit together, is
//! refused with a message that names the merge command (`docs/adr/0008-merging-branches.md`). [`replace_design`]
//! copies the project to a folder of its own before it saves (`kept.rs`). Such a folder is the person's to remove.
//!
//! A save writes only files that changed, removes design files that no longer exist, and leaves every
//! other file in the folder alone. The names `.siliconcraft-create`, `.siliconcraft-save`,
//! `.siliconcraft-save-retired-*`, `.siliconcraft-stage-*` and `*.siliconcraft-tmp` are reserved
//! for project creation and saving.
//!
//! [`add_technology`] adds the PDK lock to a project that was made without one. It changes no other file, and after a
//! crash or a power loss the project has the whole lock or none.
//!
//! After a crash or a power loss at any moment the project opens with the whole old or the whole new design.
//! `journal.rs` states the steps of a save and which flush each of them rests on. Windows cannot flush a
//! folder, so there a power loss can undo the last save, and the rest relies on NTFS to keep changes to names
//! in order.
//!
//! A save can fail after its commit too, for example when another program keeps a file open. The error then says
//! that the design is saved, and the next save or load finishes the work. The session that failed can edit on and
//! save again after any failure, because [`SavedDesign`] keeps which designs the folder can hold (`saved.rs`).
//!
//! A checked save reads every design file to see whether another program has changed one, and compares it
//! with the design that was opened by length and SHA-256. It writes and flushes the files that changed on
//! eight threads. In memory it holds these fingerprints, the paths and a small buffer for each thread, but
//! no copy of the design: about 1 KB for each file. Loading holds the text of at most eight files at a time,
//! beside the design. A save that finds other bytes than it expects loads the design on disk once more to
//! compare the two.
//!
//! On Windows another program, such as a virus scanner, can block a file for a moment. File operations
//! that fail this way are repeated for up to two seconds per call before the error is reported.
#![allow(unused_variables)] // Stub parameters. Remove once this crate's functions are implemented.

use std::collections::BTreeMap;
use std::fs::{self, File, OpenOptions};
use std::io::{self, ErrorKind, Read, Seek, Write};
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use siliconcraft_database::{Database, DatabaseParts, Revision, SCHEMA_VERSION};
use siliconcraft_pdk::PdkLock;
pub use siliconcraft_refusal::{Refusal, Result};

mod disk;
mod documents;
mod export;
#[cfg(feature = "fault-injection")]
pub mod faults;
mod fingerprint;
mod folder;
mod journal;
mod kept;
mod retry;
mod saved;
#[cfg(test)]
mod tests;

use documents::Document;
pub use documents::{DESIGN_FORMAT, document_path};
pub use export::publish_export;
#[cfg(feature = "fault-injection")]
use faults::at_step;
use fingerprint::Fingerprint;
use journal::{Edit, Uncommitted};
use retry::{Look, Patience, Step};
use saved::Outcome;
pub use saved::SavedDesign;

/// The project manifest file.
pub const PROJECT_FILE: &str = "project.toml";
/// The PDK lock file.
pub const TECHNOLOGY_LOCK: &str = "technology.lock";
/// Reserves an empty project folder while its initial design is written.
const CREATE_FILE: &str = ".siliconcraft-create";
/// Tells Git to take a design file whole from one branch, with a conflict if both have changed it.
const GIT_ATTRIBUTES_FILE: &str = ".gitattributes";
const GIT_ATTRIBUTES: &str = "\
# Git must not join two versions of a design file: the result can be a drawing that nobody made.
# After a Git merge, siliconcraft-cli merge --help says how to combine the designs of both branches.
/design.json text eol=lf -merge
/libraries/*.json text eol=lf -merge
/layouts/*.json text eol=lf -merge
/schematics/*.json text eol=lf -merge
/views/*.json text eol=lf -merge
";
/// Folders of authored data in a project (DESIGN_SPEC.md §12.3). `libraries`, `layouts` and
/// `schematics` hold design files today; the rest are reserved.
pub const AUTHORED_DIRS: [&str; 6] = ["libraries", "schematics", "layouts", "testbenches", "constraints", "verification"];

/// The contents of `project.toml`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ProjectManifest {
    pub name: String,
    pub schema_version: u32,
    pub created_with: String,
}

/// The manifest, filesystem identity and technology lock captured when opening a project for checked saves.
#[derive(Debug)]
pub struct ProjectIdentity {
    manifest: ProjectManifest,
    technology: Option<PdkLock>,
    // Keep the inode allocated even if the manifest is unlinked. An unlocked file handle
    // does not prevent renaming or unlinking on Unix.
    #[cfg(unix)]
    file: File,
    // Windows may refuse to move a directory containing open files.
    #[cfg(windows)]
    file_id: WindowsFileId,
}

impl ProjectIdentity {
    /// The manifest as read when opening the project.
    pub fn manifest(&self) -> &ProjectManifest {
        &self.manifest
    }

    /// The technology lock that the project had when it was opened, or that [`add_technology`] has added since.
    pub fn technology(&self) -> Option<&PdkLock> {
        self.technology.as_ref()
    }

    fn from_locked_file(manifest: ProjectManifest, technology: Option<PdkLock>, file: File) -> std::io::Result<Self> {
        #[cfg(unix)]
        {
            file.unlock()?;
            Ok(Self { manifest, technology, file })
        }
        #[cfg(windows)]
        {
            let file_id = WindowsFileId::read(&file)?;
            Ok(Self { manifest, technology, file_id })
        }
        #[cfg(not(any(unix, windows)))]
        {
            Err(ErrorKind::Unsupported.into())
        }
    }

    fn matches_file(&self, file: &File) -> std::io::Result<bool> {
        #[cfg(unix)]
        {
            use std::os::unix::fs::MetadataExt;
            let original = self.file.metadata()?;
            let current = file.metadata()?;
            Ok(original.dev() == current.dev() && original.ino() == current.ino())
        }
        #[cfg(windows)]
        {
            Ok(self.file_id == WindowsFileId::read(file)?)
        }
        #[cfg(not(any(unix, windows)))]
        {
            Err(ErrorKind::Unsupported.into())
        }
    }
}

#[cfg(windows)]
#[derive(Debug, PartialEq, Eq)]
struct WindowsFileId {
    volume: u64,
    index: u64,
    created: Option<u64>,
}

#[cfg(windows)]
impl WindowsFileId {
    fn read(file: &File) -> std::io::Result<Self> {
        let information = winapi_util::file::information(file)?;
        // Creation time helps distinguish file indexes reused after a manifest is deleted.
        Ok(Self { volume: information.volume_serial_number(), index: information.file_index(), created: information.creation_time() })
    }
}

/// A recoverable autosave.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RecoveryPoint {
    pub revision: Revision,
    pub path: PathBuf,
}

fn parse_toml<T: serde::de::DeserializeOwned>(what: &'static str, path: &Path, text: &str) -> Result<T> {
    toml::from_str(text).map_err(|e| {
        let reason = documents::conflict_marks(path.display(), text.as_bytes())
            .map_or_else(|| format!("{}: {e}", path.display()), |marks| format!("{marks} Keep the lines of one version and remove the marks."));
        Refusal::invalid(what, reason)
    })
}

enum ProjectLock {
    Shared,
    Exclusive,
}

/// Hold the manifest open and locked until the caller finishes accessing the project. No storage
/// operation replaces the manifest once it has been published.
fn lock_project(what: &'static str, dir: &Path, mode: ProjectLock, patience: &mut Patience) -> Result<(File, ProjectManifest)> {
    let path = dir.join(PROJECT_FILE);
    let is_regular_file = || match fs::metadata(&path) {
        Ok(metadata) => Ok(metadata.is_file()),
        Err(e) if e.kind() == ErrorKind::NotFound => Ok(false),
        Err(e) => Err(e),
    };
    let regular_file = patience.retry(Step::Read, &path, is_regular_file).map_err(|e| folder::io_error(what, &path, e))?;
    if !regular_file {
        return Err(Refusal::invalid(what, format!("{} is not a SiliconCraft project: it has no {PROJECT_FILE}", dir.display())));
    }
    let open = || match mode {
        ProjectLock::Shared => File::open(&path),
        ProjectLock::Exclusive => match OpenOptions::new().read(true).write(true).open(&path) {
            // Some filesystems require write access to acquire an exclusive lock. Locally a
            // read-only manifest can still serve as the lock when the project folder is writable.
            // Falling back at once keeps saves of such a project from waiting.
            Err(e) if matches!(e.kind(), ErrorKind::PermissionDenied | ErrorKind::ReadOnlyFilesystem) => File::open(&path),
            result => result,
        },
    };
    let mut file = patience.retry(Step::Read, &path, open).map_err(|e| folder::io_error(what, &path, e))?;
    match mode {
        ProjectLock::Shared => file.lock_shared(),
        ProjectLock::Exclusive => file.lock(),
    }
    .map_err(|e| folder::io_error(what, &path, e))?;
    let mut text = String::new();
    file.read_to_string(&mut text).map_err(|e| folder::io_error(what, &path, e))?;
    let manifest: ProjectManifest = parse_toml(what, &path, &text)?;
    if manifest.schema_version > SCHEMA_VERSION {
        return Err(Refusal::unsupported(
            what,
            format!("the project uses schema {}, made by a newer SiliconCraft; this build reads schema {SCHEMA_VERSION}", manifest.schema_version),
        ));
    }
    if manifest.schema_version < SCHEMA_VERSION {
        return Err(Refusal::unsupported(what, format!("no migration from schema {} to {SCHEMA_VERSION} exists", manifest.schema_version)));
    }
    Ok((file, manifest))
}

/// Read the manifest alone, also of a project whose design does not open.
pub fn read_manifest(dir: &Path) -> Result<ProjectManifest> {
    lock_project("storage::read_manifest", dir, ProjectLock::Shared, &mut Patience::new()).map(|(_, manifest)| manifest)
}

/// Read the design files of a project whose design does not open. Files that cannot be read are left out, and whether they fit
/// together is not checked. If Git has left two versions of the counter and the revision in `design.json`, these are the
/// higher ones, and they are 0 if it cannot be read at all.
pub fn read_parts(dir: &Path) -> Result<DatabaseParts> {
    let patience = &mut Patience::new();
    let _lock = lock_project("storage::read_parts", dir, ProjectLock::Shared, patience)?;
    let read = |name: &str, path: &Path| {
        let bytes = folder::read_regular(path)?;
        let contents = |bytes: &[u8]| match documents::decode(name, bytes) {
            Err(_) if name == documents::DESIGN_FILE => documents::design_with_marks(bytes),
            contents => contents.ok(),
        };
        Ok(bytes.map(|bytes| (Fingerprint::of(&bytes), contents(&bytes))))
    };
    let found = folder::read_documents(dir, patience, read)?.documents;
    let mut parts = DatabaseParts { next_id: 0, revision: Revision(0), libraries: vec![], cells: vec![], views: vec![] };
    found.into_values().filter_map(|(_, contents)| contents).for_each(|contents| contents.add_to(&mut parts));
    Ok(parts)
}

/// Create a project folder holding the manifest, an empty design and a `.gitattributes`. The folder may exist only if it
/// is empty; the manifest must name the current schema. If creation is interrupted before the
/// manifest is published, it can leave temporary files or an empty design. Retry in a new or empty
/// folder.
pub fn create(dir: &Path, manifest: &ProjectManifest) -> Result<()> {
    create_project("storage::create", dir, manifest, None, &mut Patience::new())
}

/// Create a project with an empty design and a pinned technology in a new or empty folder. The
/// manifest is published after the design and lock are durable.
pub fn create_with_technology(dir: &Path, manifest: &ProjectManifest, lock: &PdkLock) -> Result<()> {
    create_project("storage::create_with_technology", dir, manifest, Some(lock), &mut Patience::new())
}

fn create_project(what: &'static str, dir: &Path, manifest: &ProjectManifest, technology: Option<&PdkLock>, patience: &mut Patience) -> Result<()> {
    if manifest.name.trim().is_empty() {
        return Err(Refusal::invalid(what, "the project needs a name"));
    }
    if manifest.schema_version != SCHEMA_VERSION {
        return Err(Refusal::invalid(what, format!("new projects use schema {SCHEMA_VERSION}, not {}", manifest.schema_version)));
    }
    let text = toml::to_string(manifest).map_err(|e| Refusal::invalid(what, e.to_string()))?;
    patience.retry(Step::CreateFolders, dir, || fs::create_dir_all(dir)).map_err(|e| folder::io_error(what, dir, e))?;
    let nonempty = || Refusal::invalid(what, format!("{} is not empty; choose a new or empty folder", dir.display()));
    let pending = dir.join(CREATE_FILE);
    let reserve = || OpenOptions::new().write(true).create_new(true).open(&pending);
    // After a denied try, a file that is there now may belong to another program, so it is not taken over.
    let mut file = patience.retry(Step::Reserve, &pending, reserve).map_err(|e| match e.kind() {
        ErrorKind::AlreadyExists => nonempty(),
        _ => folder::io_error(what, &pending, e),
    })?;
    let checked = patience.waits();
    let result = (|| {
        for entry in patience.retry(Step::Read, dir, || fs::read_dir(dir)).map_err(|e| folder::io_error(what, dir, e))? {
            if entry.map_err(|e| folder::io_error(what, dir, e))?.file_name() != CREATE_FILE {
                return Err(nonempty());
            }
        }
        let write = || {
            // A denied try may have written a part.
            file.rewind()?;
            file.set_len(0)?;
            file.write_all(text.as_bytes())?;
            disk::flush(&file, &pending)
        };
        patience.retry(Step::Write, &pending, write).map_err(|e| folder::io_error(what, &pending, e))?;
        let empty = Database::new()?;
        let edits: Vec<_> =
            documents::documents(&empty)?.into_iter().map(|(path, document)| Edit { path, before: None, after: Some(document) }).collect();
        let committed = journal::commit(dir, &edits, patience, &|_| Ok(())).map_err(|uncommitted| uncommitted.refusal)?;
        committed.finish(dir, patience, &|_| Ok(()))?;
        if let Some(technology) = technology {
            write_technology_lock(what, dir, technology, patience)?;
        }
        folder::write_synced(what, &dir.join(GIT_ATTRIBUTES_FILE), GIT_ATTRIBUTES.as_bytes(), patience)
    })();
    drop(file);
    if let Err(err) = result {
        patience.discard(&pending, || fs::remove_file(&pending));
        return Err(err);
    }
    let published = dir.join(PROJECT_FILE);
    let look = || {
        Ok(match folder::read_regular(&published)? {
            None => Look::Ready,
            Some(bytes) if bytes == text.as_bytes() => Look::Done(()),
            // Another program put a manifest here during a wait.
            Some(_) => Look::Refuse(nonempty()),
        })
    };
    // Other operations can only open the project after its design and optional lock are ready.
    folder::publish_file(what, &pending, &published, patience, checked, look)
}

/// Load a project, first completing any save that was interrupted, or undoing it if its new contents are lost
/// and no document has changed yet. Refuses a newer schema, an older one (until migrations exist) and any
/// design that is inconsistent.
pub fn load(dir: &Path) -> Result<(ProjectManifest, Database)> {
    let (_lock, manifest, database) = load_project(dir, &mut Patience::new())?;
    Ok((manifest, database))
}

/// Load the project identity, design and optional technology lock as one snapshot. A present lock
/// must be readable and valid.
pub fn load_with_technology(dir: &Path) -> Result<(ProjectIdentity, Database, Option<PdkLock>)> {
    let patience = &mut Patience::new();
    let (lock, manifest, database) = load_project(dir, patience)?;
    let technology = read_technology_lock(READ_LOCK, dir, patience)?;
    let project = ProjectIdentity::from_locked_file(manifest, technology.clone(), lock)
        .map_err(|e| folder::io_error("storage::load", &dir.join(PROJECT_FILE), e))?;
    Ok((project, database, technology))
}

fn load_project(dir: &Path, patience: &mut Patience) -> Result<(File, ProjectManifest, Database)> {
    const WHAT: &str = "storage::load";
    let (lock, manifest) = lock_project(WHAT, dir, ProjectLock::Shared, patience)?;
    let (lock, manifest) = if journal::has_journal(dir, patience)? {
        drop(lock);
        let locked = lock_project(WHAT, dir, ProjectLock::Exclusive, patience)?;
        journal::recover(dir, patience, &|_| Ok(())).map_err(|refusal| match refusal {
            Refusal::Io { reason, .. } => {
                Refusal::io(WHAT, format!("{reason}; an interrupted save has to be finished first. Open the project again once this is solved."))
            }
            other => other,
        })?;
        locked
    } else {
        (lock, manifest)
    };
    let database = read_design(dir, patience)?.0;
    Ok((lock, manifest, database))
}

/// The fingerprints of the documents on disk by their paths.
type Fingerprints = BTreeMap<String, Fingerprint>;

/// The design in the folder, the fingerprints of its documents, and the siblings that a save left behind.
fn read_design(dir: &Path, patience: &mut Patience) -> Result<(Database, Fingerprints, Vec<PathBuf>)> {
    let read = |name: &str, path: &Path| {
        let bytes = folder::read_regular(path)?;
        Ok(bytes.map(|bytes| (Fingerprint::of(&bytes), documents::decode(name, &bytes))))
    };
    let found = folder::read_documents(dir, patience, read)?;
    let (mut fingerprints, mut contents) = (BTreeMap::new(), BTreeMap::new());
    for (path, (fingerprint, content)) in found.documents {
        fingerprints.insert(path.clone(), fingerprint);
        contents.insert(path, content);
    }
    Ok((documents::assemble(contents)?, fingerprints, found.abandoned))
}

/// Save the design, crash-safely, with byte-identical output for identical designs (DB-009). Returns
/// the revision saved.
///
/// The message of a file error says what the project folder holds. After an error before the commit that is the
/// earlier design. After one that comes later it is the new design, and the next save or load finishes the save.
///
/// If another program changes a document while a committed save waits, the save stops half-way with a conflict
/// that names the document. The project then opens only once that document holds its earlier or its new contents
/// again. It is a conflict too if another program removes new contents that are not in place yet. The design is not
/// saved then.
pub fn save(dir: &Path, database: &Database) -> Result<Revision> {
    save_with(dir, None, database, &mut Patience::new(), &at_step())
}

/// Save as [`save`] does, but only if the project is as this session knows it: the manifest's identity and
/// contents and the technology lock are those of the opened project, and the folder holds the design in `saved`
/// or already the requested one.
///
/// `saved` is up to date afterwards, whether the save succeeds or not. So a session can edit on after any
/// failure and save again with the same `saved`, any number of times. If the failed save was committed, the next
/// one finishes it and goes on from there, also if another program has finished it meanwhile. If that program
/// then saved something else, the save is refused as a conflict.
pub fn save_checked(dir: &Path, project: &ProjectIdentity, saved: &mut SavedDesign, database: &Database) -> Result<Revision> {
    save_with(dir, Some((project, saved)), database, &mut Patience::new(), &at_step())
}

/// Put the design in the place of whatever design files the project folder has, and keep those: before the first of them
/// changes, all are copied to a new folder `before-merge-<number>` in the project, byte by byte. With the manifest and the
/// technology lock beside them it is a project of its own, and a `.gitignore` keeps it out of commits. No save removes it.
///
/// Returns the name of that folder, or `None` if the project had this design already and nothing was written. `opened` is
/// the project as this session knows it, if its design opens. The save is then a checked one, as [`save_checked`].
///
/// If this fails before its commit, the project is as it was, without a copy. After any later error the copy is there, and the
/// message names it. After a crash [`last_kept`] does.
pub fn replace_design(dir: &Path, opened: Option<(&ProjectIdentity, &mut SavedDesign)>, database: &Database) -> Result<Option<String>> {
    save_and_keep(dir, opened, database, true, &mut Patience::new(), &at_step()).map(|(_, kept)| kept)
}

/// The name of the last folder that [`replace_design`] has made in this project, if one is there.
pub fn last_kept(dir: &Path) -> Result<Option<String>> {
    Ok(kept::last(dir, &mut Patience::new())?.map(|(_, name)| name))
}

/// What a save does at each of its steps: nothing, unless a test wants to stop it there.
#[cfg(not(feature = "fault-injection"))]
fn at_step() -> impl Fn(&str) -> Result<()> + Sync {
    |_: &str| Ok(())
}

fn save_with(
    dir: &Path,
    known: Option<(&ProjectIdentity, &mut SavedDesign)>,
    database: &Database,
    patience: &mut Patience,
    checkpoint: journal::Checkpoint<'_>,
) -> Result<Revision> {
    save_and_keep(dir, known, database, false, patience, checkpoint).map(|(revision, _)| revision)
}

/// Save, and if `keeps` is set, first copy the project. Returns the name of the folder with the copy too.
fn save_and_keep(
    dir: &Path,
    known: Option<(&ProjectIdentity, &mut SavedDesign)>,
    database: &Database,
    keeps: bool,
    patience: &mut Patience,
    checkpoint: journal::Checkpoint<'_>,
) -> Result<(Revision, Option<String>)> {
    let what = if known.is_some() { "storage::save_checked" } else { "storage::save" };
    let (project, mut saved) = known.unzip();
    let early = |outcome, refusal, saved: Option<&mut SavedDesign>, patience: &mut Patience| match refusal {
        Refusal::Io { .. } => before_commit(dir, saved, database, outcome, patience).explain(what, refusal),
        other => other,
    };

    let lock = lock_opened(what, dir, project, patience).map_err(|e| early(Outcome::NothingSaved, e, saved.as_deref_mut(), patience))?;
    if let Err(refusal) = journal::recover(dir, patience, checkpoint) {
        if let (Some(saved), false) = (saved.as_deref_mut(), matches!(refusal, Refusal::Io { .. })) {
            saved.doubt();
        }
        return Err(early(Outcome::EarlierSaveFirst, refusal, saved, patience));
    }
    // The save that settles what a failed one left open also takes away what that one could not.
    let settles = saved.as_deref().is_some_and(|saved| !saved.is_settled());
    let Plan { edits, mut siblings, folders } =
        plan(what, dir, saved.as_deref_mut(), database, patience).map_err(|e| early(Outcome::NothingSaved, e, saved.as_deref_mut(), patience))?;

    let mut kept = None;
    if !edits.is_empty() {
        if keeps {
            let copied = kept::keep(dir, &lock, &edits, patience, checkpoint);
            kept = Some(copied.map_err(|refusal| Outcome::NothingSaved.explain(what, refusal))?);
        }
        // There is no result to name the copy if the save fails from here on, and it can have replaced files.
        let with_copy = |refusal| kept.iter().fold(refusal, |refusal, name| kept::name_in(refusal, dir, name));
        let committed = match journal::commit(dir, &edits, patience, checkpoint) {
            Ok(committed) => committed,
            Err(Uncommitted { refusal, in_doubt: false }) => {
                if let Some(kept) = &kept {
                    kept::discard(dir, kept, patience);
                }
                return Err(Outcome::NothingSaved.explain(what, refusal));
            }
            Err(Uncommitted { refusal, in_doubt: true }) => {
                if let Some(saved) = saved {
                    saved.leave_open(database);
                }
                return Err(with_copy(Outcome::Unknown.explain(what, refusal)));
            }
        };
        if let Err(refusal) = committed.finish(dir, patience, checkpoint) {
            if let Some(saved) = saved {
                saved.commit(database, committed.journal, committed.is_final(dir, patience));
                if !matches!(refusal, Refusal::Io { .. }) {
                    saved.doubt();
                }
            }
            return Err(with_copy(Outcome::Committed.explain(what, refusal)));
        }
    }
    if let Some(saved) = saved {
        saved.settle(database);
    }
    if settles {
        siblings.push(folder::temporary_path(&dir.join(documents::DESIGN_FILE)));
    }
    if !edits.is_empty() || settles {
        patience.discard_each(&siblings, disk::remove_file);
        // The journal could come back with its files deleted if its retirement did not last.
        if !folders.is_empty() && disk::sync_folder(dir).is_ok() {
            patience.discard_each(&folders, disk::remove_folder);
        }
    }
    Ok((database.revision()?, kept))
}

/// Lock the project for a save, which only the one that was opened may be used for.
fn lock_opened(what: &'static str, dir: &Path, project: Option<&ProjectIdentity>, patience: &mut Patience) -> Result<File> {
    let (lock, manifest) = lock_project(what, dir, ProjectLock::Exclusive, patience)?;
    if let Some(project) = project {
        check_manifest(what, dir, project, &lock, &manifest)?;
        if read_technology_lock(what, dir, patience)? != project.technology {
            return Err(technology_changed(what, dir));
        }
    }
    Ok(lock)
}

/// Whether the locked project is the one that was opened.
fn check_manifest(what: &'static str, dir: &Path, project: &ProjectIdentity, lock: &File, manifest: &ProjectManifest) -> Result<()> {
    let path = dir.join(PROJECT_FILE);
    let same_file = project.matches_file(lock).map_err(|e| folder::io_error(what, &path, e))?;
    if !same_file || manifest != project.manifest() {
        return Err(Refusal::conflict(what, format!("the project manifest at {} changed or was replaced since opening", path.display())));
    }
    Ok(())
}

fn technology_changed(what: &'static str, dir: &Path) -> Refusal {
    Refusal::conflict(what, format!("the technology lock at {} changed since opening", dir.join(TECHNOLOGY_LOCK).display()))
}

/// What a file error before the commit means. That is `otherwise`, unless the project may have this very design
/// already.
fn before_commit(dir: &Path, saved: Option<&mut SavedDesign>, database: &Database, otherwise: Outcome, patience: &mut Patience) -> Outcome {
    match saved {
        Some(saved) if saved.is_open(database) => Outcome::Unknown,
        Some(saved) if saved.is_saved(database) => match saved.unfinished_journal() {
            Some(journal) if journal::is_current(dir, journal, patience) => Outcome::Committed,
            // That save may have been finished or undone since, or its journal cannot be read.
            Some(_) if saved.can_be_undone() => {
                saved.doubt();
                Outcome::Unknown
            }
            _ => Outcome::SavedBefore,
        },
        _ => otherwise,
    }
}

/// What a save does to the folder, and what earlier saves have left there to take away.
struct Plan<'a> {
    edits: Vec<Edit<'a>>,
    siblings: Vec<PathBuf>,
    folders: Vec<PathBuf>,
}

/// Compare the folder with the requested design. In a checked save, find out which design it holds.
fn plan<'a>(what: &'static str, dir: &Path, saved: Option<&mut SavedDesign>, database: &'a Database, patience: &mut Patience) -> Result<Plan<'a>> {
    let requested = documents::documents(database)?;
    let found = folder::read_documents(dir, patience, |_, path| Ok(Fingerprint::of_file(path)?.map(|fingerprint| (fingerprint, ()))))?;
    let mut on_disk: Fingerprints = found.documents.into_iter().map(|(path, (fingerprint, ()))| (path, fingerprint)).collect();
    let mut siblings = found.abandoned;
    let edits = match saved {
        None => edits_to(requested, on_disk, patience)?,
        Some(saved) => {
            let mut as_written = None;
            for known in saved.known() {
                if on_disk == fingerprints(&documents::documents(known)?, patience)? {
                    as_written = Some(known.clone());
                    break;
                }
            }
            if let Some(opened) = as_written {
                saved.settle(&opened);
                edits_between(&documents::documents(&opened)?, requested, &on_disk)
            } else {
                // The design can still be one of them, written in another way, or already the requested one.
                let current;
                (current, on_disk, siblings) = read_design(dir, patience)?;
                let Some(opened) = [database].into_iter().chain(saved.known()).find(|known| **known == current).cloned() else {
                    return Err(Refusal::conflict(
                        what,
                        format!(
                            "the saved design differs from the one opened or last saved here (revision {} on disk, revision {} here)",
                            current.revision()?.0,
                            saved.revision()?.0
                        ),
                    ));
                };
                saved.settle(&opened);
                if opened == *database { Vec::new() } else { edits_to(requested, on_disk, patience)? }
            }
        }
    };
    // Writing the technology lock can be cut off too, and no journal lists its sibling.
    let lock_sibling = folder::temporary_path(&dir.join(TECHNOLOGY_LOCK));
    if lock_sibling.exists() {
        siblings.push(lock_sibling);
    }
    Ok(Plan { edits, siblings, folders: folder::abandoned_folders(dir, patience) })
}

/// The fingerprints of the text of some documents.
fn fingerprints(documents: &BTreeMap<String, Document<'_>>, patience: &mut Patience) -> Result<Fingerprints> {
    let documents: Vec<_> = documents.iter().collect();
    let fingerprints = patience.each(&documents, |_, (path, document)| {
        Fingerprint::of_written(|output| document.write(output)).map_err(|e| Refusal::invalid("storage::save", format!("{path}: {e}")))
    })?;
    Ok(documents.into_iter().map(|(path, _)| path.clone()).zip(fingerprints).collect())
}

/// What turns the documents on disk into the requested ones, found by comparing the text of all of them.
fn edits_to<'a>(requested: BTreeMap<String, Document<'a>>, mut on_disk: Fingerprints, patience: &mut Patience) -> Result<Vec<Edit<'a>>> {
    let wanted = fingerprints(&requested, patience)?;
    let mut edits: BTreeMap<_, _> = requested
        .into_iter()
        .map(|(path, document)| (path, Some(document)))
        .filter_map(|(path, after)| {
            let before = on_disk.remove(&path);
            (before.as_ref() != wanted.get(&path)).then_some((path, (before, after)))
        })
        .collect();
    edits.extend(on_disk.into_iter().map(|(path, fingerprint)| (path, (Some(fingerprint), None))));
    Ok(edits.into_iter().map(|(path, (before, after))| Edit { path, before, after }).collect())
}

/// What turns the opened design, which is the one on disk, into the requested one.
fn edits_between<'a>(opened: &BTreeMap<String, Document<'_>>, requested: BTreeMap<String, Document<'a>>, on_disk: &Fingerprints) -> Vec<Edit<'a>> {
    let removed = opened.keys().filter(|path| !requested.contains_key(*path)).map(|path| (path.clone(), None));
    let mut edits: BTreeMap<_, _> = removed.collect();
    let changed = |(path, document): &(String, Document<'_>)| opened.get(path).is_none_or(|earlier| !earlier.same(document));
    edits.extend(requested.into_iter().filter(changed).map(|(path, document)| (path, Some(document))));
    edits.into_iter().map(|(path, after)| Edit { before: on_disk.get(&path).copied(), path, after }).collect()
}

/// Add a technology lock to a project that has none. If the project has a lock of the same package already, nothing
/// changes, and a lock of another package or version is a conflict.
///
/// The project must be as this session knows it, as for [`save_checked`], and the folder must hold one of the designs of
/// [`SavedDesign::known`]. So a caller can compare them with the package before this call. An interrupted save is
/// finished first.
///
/// The lock is one file, and a rename puts it in place. After a crash or a power loss at any moment the project has the
/// package or it has none, with the same design. A session that opened the project without the lock can't save to it
/// afterwards, because [`save_checked`] compares the lock.
///
/// [`ProjectIdentity::technology`] is up to date afterwards, whether this succeeds or not. The message of a file error
/// says whether the package was added.
pub fn add_technology(dir: &Path, project: &mut ProjectIdentity, saved: &mut SavedDesign, lock: &PdkLock) -> Result<()> {
    add_technology_with(dir, project, saved, lock, &mut Patience::new(), &at_step())
}

const NOTHING_ADDED: &str = "nothing was added. Add the package again once this is solved";
const ADDED_ALL_THE_SAME: &str = "the project has the package all the same, but a power loss can still take it away again. Add it again to make sure";
const PERHAPS_ADDED: &str = "it is not known whether the package was added. Add it again to make sure";

fn add_technology_with(
    dir: &Path,
    project: &mut ProjectIdentity,
    saved: &mut SavedDesign,
    lock: &PdkLock,
    patience: &mut Patience,
    checkpoint: journal::Checkpoint<'_>,
) -> Result<()> {
    const WHAT: &str = "storage::add_technology";
    let explain = |refusal, outcome: &str| match refusal {
        Refusal::Io { reason, .. } => Refusal::io(WHAT, format!("{reason}; {outcome}.")),
        other => other,
    };
    let nothing_added = |refusal| explain(refusal, NOTHING_ADDED);

    let (file, manifest) = lock_project(WHAT, dir, ProjectLock::Exclusive, patience).map_err(nothing_added)?;
    check_manifest(WHAT, dir, project, &file, &manifest).map_err(nothing_added)?;
    let found = read_technology_lock(WHAT, dir, patience).map_err(nothing_added)?;
    if project.technology.is_some() && found != project.technology {
        return Err(technology_changed(WHAT, dir));
    }
    if let Some(found) = found.as_ref().filter(|found| !found.is_same_package(lock)) {
        let since = if project.technology.is_none() { ". Another program has added it since this session opened the project" } else { "" };
        let reason = format!(
            "the project has the PDK package {:?} version {:?} (SHA-256 {}) already{since}",
            found.name,
            found.version,
            found.sha256.escape_debug()
        );
        return Err(Refusal::conflict(WHAT, reason));
    }
    if project.technology.is_none() {
        if let Err(refusal) = journal::recover(dir, patience, checkpoint) {
            if !matches!(refusal, Refusal::Io { .. }) {
                saved.doubt();
            }
            return Err(nothing_added(refusal));
        }
        // Only to find out which design is there.
        let design = saved.design().clone();
        plan(WHAT, dir, Some(saved), &design, patience).map_err(nothing_added)?;
    }
    if found.is_some() {
        project.technology = found;
        // The program that added it may have been cut off before it did this.
        return folder::sync_folder(dir).map_err(|refusal| explain(refusal, ADDED_ALL_THE_SAME));
    }

    let result = checkpoint("package-checked").and_then(|()| publish_technology_lock(WHAT, dir, lock, patience));
    let Err(refusal) = result.and_then(|()| checkpoint("package-added")) else {
        project.technology = Some(lock.clone());
        return Ok(());
    };
    // Whatever failed, the file itself says what became of it. On a disk that is gone there only seems to be none.
    let outcome = match read_technology_lock(WHAT, dir, &mut Patience::single_try()) {
        Ok(Some(found)) if found == *lock => {
            project.technology = Some(found);
            ADDED_ALL_THE_SAME
        }
        Ok(None) if !journal::is_there(dir, &mut Patience::single_try()) => PERHAPS_ADDED,
        Ok(_) => NOTHING_ADDED,
        Err(_) => PERHAPS_ADDED,
    };
    let sibling = folder::temporary_path(&dir.join(TECHNOLOGY_LOCK));
    patience.discard(&sibling, || disk::remove_file(&sibling));
    Err(explain(refusal, outcome))
}

/// Write `technology.lock` where there is none. One that another program puts there meanwhile is left alone.
fn publish_technology_lock(what: &'static str, dir: &Path, lock: &PdkLock, patience: &mut Patience) -> Result<()> {
    let text = toml::to_string(lock).map_err(|e| Refusal::invalid(what, e.to_string()))?;
    let path = dir.join(TECHNOLOGY_LOCK);
    let sibling = folder::temporary_path(&path);
    folder::write_sibling(what, &sibling, patience, |output| output.write_all(text.as_bytes()))?;
    let look = || {
        Ok(match folder::read_regular(&path)? {
            None => Look::Ready,
            // A denied rename took effect.
            Some(bytes) if bytes == text.as_bytes() => Look::Done(()),
            Some(_) => Look::Refuse(technology_changed(what, dir)),
        })
    };
    // Reading the design took time in which a program that ignores the lock on the project may have been at work.
    if let Look::Refuse(refusal) = patience.retry(Step::Read, &path, look).map_err(|e| folder::io_error(what, &path, e))? {
        return Err(refusal);
    }
    let since = patience.waits();
    folder::publish_file(what, &sibling, &path, patience, since, look)
}

/// Write `technology.lock`.
pub fn write_lock(dir: &Path, lock: &PdkLock) -> Result<()> {
    write_lock_with(dir, lock, &mut Patience::new())
}

fn write_lock_with(dir: &Path, lock: &PdkLock, patience: &mut Patience) -> Result<()> {
    const WHAT: &str = "storage::write_lock";
    let (_lock, _) = lock_project(WHAT, dir, ProjectLock::Exclusive, patience)?;
    write_technology_lock(WHAT, dir, lock, patience)
}

fn write_technology_lock(what: &'static str, dir: &Path, lock: &PdkLock, patience: &mut Patience) -> Result<()> {
    let text = toml::to_string(lock).map_err(|e| Refusal::invalid(what, e.to_string()))?;
    let path = dir.join(TECHNOLOGY_LOCK);
    let temporary = folder::temporary_path(&path);
    // The new lock replaces whatever is there, so only a finished rename stops another try.
    let look = || match fs::symlink_metadata(&temporary) {
        Ok(_) => Ok(Look::Ready),
        // The sibling is gone: a denied try renamed it, if the lock holds the new text. While the lock
        // cannot be read this is not known, and a second rename would fail for want of the sibling.
        Err(e) if e.kind() == ErrorKind::NotFound => Ok(if fs::read(&path)? == text.as_bytes() { Look::Done(()) } else { Look::Ready }),
        Err(e) => Err(e),
    };
    let since = patience.waits();
    folder::write_atomic(what, &path, text.as_bytes(), patience, since, look)
}

const READ_LOCK: &str = "storage::read_lock";

/// Read `technology.lock`.
pub fn read_lock(dir: &Path) -> Result<PdkLock> {
    let path = dir.join(TECHNOLOGY_LOCK);
    read_optional_lock(dir)?.ok_or_else(|| folder::io_error(READ_LOCK, &path, std::io::Error::from(ErrorKind::NotFound)))
}

/// Read `technology.lock`, distinguishing an absent lock from an unreadable or malformed one.
pub fn read_optional_lock(dir: &Path) -> Result<Option<PdkLock>> {
    read_technology_lock(READ_LOCK, dir, &mut Patience::new())
}

fn read_technology_lock(what: &'static str, dir: &Path, patience: &mut Patience) -> Result<Option<PdkLock>> {
    let path = dir.join(TECHNOLOGY_LOCK);
    let read = || {
        let metadata = match fs::symlink_metadata(&path) {
            Ok(metadata) => metadata,
            Err(e) if e.kind() == ErrorKind::NotFound => return Ok(None),
            Err(e) => return Err(e),
        };
        let metadata = if metadata.is_symlink() { fs::metadata(&path)? } else { metadata };
        if !metadata.is_file() {
            return Err(io::Error::other("not a regular file"));
        }
        fs::read_to_string(&path).map(Some)
    };
    let text = patience.retry(Step::Read, &path, read).map_err(|e| folder::io_error(what, &path, e))?;
    text.map(|text| parse_toml(what, &path, &text)).transpose()
}

/// TODO(M0): Autosaves newer than the last save.
pub fn recovery_points(dir: &Path) -> Result<Vec<RecoveryPoint>> {
    Err(Refusal::not_implemented("storage::recovery_points", "§12.3"))
}

/// TODO(M0): Restore an autosave.
pub fn recover(dir: &Path, point: &RecoveryPoint) -> Result<Database> {
    Err(Refusal::not_implemented("storage::recover", "§12.3"))
}

/// TODO(M0): Pack a project into one portable archive, without generated data.
pub fn export_archive(dir: &Path, archive: &Path) -> Result<()> {
    Err(Refusal::not_implemented("storage::export_archive", "§12.3"))
}

/// TODO(M0): Unpack a portable archive into an empty folder.
pub fn import_archive(archive: &Path, dir: &Path) -> Result<()> {
    Err(Refusal::not_implemented("storage::import_archive", "§12.3"))
}
