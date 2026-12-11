//! Native project folders: deterministic, Git-friendly saves, recovery, technology locks and archives
//!
//! - Design: DESIGN_SPEC.md §12.3
//! - Milestone: M0
//! - Reuse: the crash-safe save follows PCBCraft's `pcbcraft-storage` `folder.rs` (tangency-labs/pcbcraft,
//!   revision 94de587) with attribution; see `folder.rs` and ATTRIBUTION.md.
//!
//! **Status: create, load, save and technology locks are implemented; autosave recovery and archives
//! are stubs.** The folder layout is recorded in `docs/adr/0002-project-folder-format.md`:
//!
//! ```text
//! amplifier/
//! ├── project.toml           the manifest
//! ├── technology.lock        the PDK lock, once a PDK is chosen
//! ├── design.json            format tag, id counter and revision
//! ├── libraries/L<id>.json   a library and its cells
//! ├── layouts/V<id>.json     layout views
//! ├── schematics/V<id>.json  schematic views
//! └── views/V<id>.json       symbol, abstract, behavioural and extracted views
//! ```
//!
//! A save writes only files that changed, removes design files that no longer exist, and leaves every
//! other file in the folder alone. The names `.siliconcraft-create`, `.siliconcraft-save`,
//! `.siliconcraft-save-retired-*`, `.siliconcraft-stage-*` and `*.siliconcraft-tmp` are reserved
//! for project creation and saving.
#![allow(unused_variables)] // Stub parameters. Remove once this crate's functions are implemented.

use std::fs::{self, File, OpenOptions};
use std::io::{ErrorKind, Read, Write};
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use siliconcraft_database::{Database, Revision, SCHEMA_VERSION};
use siliconcraft_pdk::PdkLock;
pub use siliconcraft_refusal::{Refusal, Result};

mod documents;
mod export;
mod folder;
#[cfg(test)]
mod tests;

pub use documents::DESIGN_FORMAT;
pub use export::publish_export;

/// The project manifest file.
pub const PROJECT_FILE: &str = "project.toml";
/// The PDK lock file.
pub const TECHNOLOGY_LOCK: &str = "technology.lock";
/// Reserves an empty project folder while its initial design is written.
const CREATE_FILE: &str = ".siliconcraft-create";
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
    toml::from_str(text).map_err(|e| Refusal::invalid(what, format!("{}: {e}", path.display())))
}

enum ProjectLock {
    Shared,
    Exclusive,
}

/// Hold the manifest open and locked until the caller finishes accessing the project. No storage
/// operation replaces the manifest once it has been published.
fn lock_project(what: &'static str, dir: &Path, mode: ProjectLock) -> Result<(File, ProjectManifest)> {
    let path = dir.join(PROJECT_FILE);
    let regular_file = match fs::metadata(&path) {
        Ok(metadata) => metadata.is_file(),
        Err(e) if e.kind() == ErrorKind::NotFound => false,
        Err(e) => return Err(folder::io_error(what, &path, e)),
    };
    if !regular_file {
        return Err(Refusal::invalid(what, format!("{} is not a SiliconCraft project: it has no {PROJECT_FILE}", dir.display())));
    }
    let mut file = match mode {
        ProjectLock::Shared => File::open(&path),
        ProjectLock::Exclusive => match OpenOptions::new().read(true).write(true).open(&path) {
            // Some filesystems require write access to acquire an exclusive lock. Locally a
            // read-only manifest can still serve as the lock when the project folder is writable.
            Err(e) if matches!(e.kind(), ErrorKind::PermissionDenied | ErrorKind::ReadOnlyFilesystem) => File::open(&path),
            result => result,
        },
    }
    .map_err(|e| folder::io_error(what, &path, e))?;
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

/// Create a project folder holding the manifest and an empty design. The folder may exist only if it
/// is empty; the manifest must name the current schema. If creation is interrupted before the
/// manifest is published, it can leave temporary files or an empty design. Retry in a new or empty
/// folder.
pub fn create(dir: &Path, manifest: &ProjectManifest) -> Result<()> {
    create_project("storage::create", dir, manifest, None)
}

/// Create a project with an empty design and a pinned technology in a new or empty folder. The
/// manifest is published after the design and lock are durable.
pub fn create_with_technology(dir: &Path, manifest: &ProjectManifest, lock: &PdkLock) -> Result<()> {
    create_project("storage::create_with_technology", dir, manifest, Some(lock))
}

fn create_project(what: &'static str, dir: &Path, manifest: &ProjectManifest, technology: Option<&PdkLock>) -> Result<()> {
    if manifest.name.trim().is_empty() {
        return Err(Refusal::invalid(what, "the project needs a name"));
    }
    if manifest.schema_version != SCHEMA_VERSION {
        return Err(Refusal::invalid(what, format!("new projects use schema {SCHEMA_VERSION}, not {}", manifest.schema_version)));
    }
    let text = toml::to_string(manifest).map_err(|e| Refusal::invalid(what, e.to_string()))?;
    fs::create_dir_all(dir).map_err(|e| folder::io_error(what, dir, e))?;
    let nonempty = || Refusal::invalid(what, format!("{} is not empty; choose a new or empty folder", dir.display()));
    let pending = dir.join(CREATE_FILE);
    let mut file = OpenOptions::new().write(true).create_new(true).open(&pending).map_err(|e| match e.kind() {
        ErrorKind::AlreadyExists => nonempty(),
        _ => folder::io_error(what, &pending, e),
    })?;
    let result = (|| {
        for entry in fs::read_dir(dir).map_err(|e| folder::io_error(what, dir, e))? {
            if entry.map_err(|e| folder::io_error(what, dir, e))?.file_name() != CREATE_FILE {
                return Err(nonempty());
            }
        }
        file.write_all(text.as_bytes()).and_then(|()| file.sync_all()).map_err(|e| folder::io_error(what, &pending, e))?;
        folder::save(dir, &folder::Documents::new(), &documents::to_documents(&Database::new()?)?, &mut |_| Ok(()))?;
        if let Some(technology) = technology {
            write_technology_lock(what, dir, technology)?;
        }
        Ok(())
    })();
    drop(file);
    if let Err(err) = result {
        let _ = fs::remove_file(&pending);
        return Err(err);
    }
    // Other operations can only open the project after its design and optional lock are ready.
    folder::publish_file(what, &pending, &dir.join(PROJECT_FILE))
}

/// Load a project, first completing any save that was interrupted. Refuses a newer schema, an older
/// one (until migrations exist) and any design that is inconsistent.
pub fn load(dir: &Path) -> Result<(ProjectManifest, Database)> {
    let (_lock, manifest, database) = load_project(dir)?;
    Ok((manifest, database))
}

/// Load the project identity, design and optional technology lock as one snapshot. A present lock
/// must be readable and valid.
pub fn load_with_technology(dir: &Path) -> Result<(ProjectIdentity, Database, Option<PdkLock>)> {
    let (lock, manifest, database) = load_project(dir)?;
    let technology = read_optional_lock(dir)?;
    let project = ProjectIdentity::from_locked_file(manifest, technology.clone(), lock)
        .map_err(|e| folder::io_error("storage::load", &dir.join(PROJECT_FILE), e))?;
    Ok((project, database, technology))
}

fn load_project(dir: &Path) -> Result<(File, ProjectManifest, Database)> {
    const WHAT: &str = "storage::load";
    let (lock, manifest) = lock_project(WHAT, dir, ProjectLock::Shared)?;
    let (lock, manifest) = if folder::has_journal(dir)? {
        drop(lock);
        let locked = lock_project(WHAT, dir, ProjectLock::Exclusive)?;
        folder::recover(dir, &mut |_| Ok(()))?;
        locked
    } else {
        (lock, manifest)
    };
    let database = documents::from_documents(&folder::read_documents(dir)?)?;
    Ok((lock, manifest, database))
}

/// Save the design, crash-safely, with byte-identical output for identical designs (DB-009). Returns
/// the revision saved.
pub fn save(dir: &Path, database: &Database) -> Result<Revision> {
    save_with(dir, None, database, &mut |_| Ok(()))
}

/// Save only if the manifest's identity and contents and the technology lock match the opened project
/// and the design matches `base`. A retry succeeds if the project still matches and the requested
/// design is already on disk.
pub fn save_checked(dir: &Path, project: &ProjectIdentity, base: &Database, database: &Database) -> Result<Revision> {
    save_with(dir, Some((project, base)), database, &mut |_| Ok(()))
}

fn save_with(dir: &Path, base: Option<(&ProjectIdentity, &Database)>, database: &Database, checkpoint: folder::Checkpoint<'_>) -> Result<Revision> {
    let what = if base.is_some() { "storage::save_checked" } else { "storage::save" };
    let (lock, manifest) = lock_project(what, dir, ProjectLock::Exclusive)?;
    if let Some((project, _)) = base {
        let path = dir.join(PROJECT_FILE);
        let same_file = project.matches_file(&lock).map_err(|e| folder::io_error(what, &path, e))?;
        if !same_file || manifest != *project.manifest() {
            return Err(Refusal::conflict(what, format!("the project manifest at {} changed or was replaced since opening", path.display())));
        }
        if read_technology_lock(what, dir)? != project.technology {
            let path = dir.join(TECHNOLOGY_LOCK);
            return Err(Refusal::conflict(what, format!("the technology lock at {} changed since opening", path.display())));
        }
    }
    folder::recover(dir, &mut |_| Ok(()))?;
    let baseline = folder::read_documents(dir)?;
    if let Some((_, base)) = base {
        let current = documents::from_documents(&baseline)?;
        if current == *database {
            return database.revision();
        }
        if current != *base {
            return Err(Refusal::conflict(
                what,
                format!(
                    "the saved design differs from the one opened (revision {} on disk, revision {} when opened)",
                    current.revision()?.0,
                    base.revision()?.0
                ),
            ));
        }
    }
    folder::save(dir, &baseline, &documents::to_documents(database)?, checkpoint)?;
    database.revision()
}

/// Write `technology.lock`.
pub fn write_lock(dir: &Path, lock: &PdkLock) -> Result<()> {
    const WHAT: &str = "storage::write_lock";
    let (_lock, _) = lock_project(WHAT, dir, ProjectLock::Exclusive)?;
    write_technology_lock(WHAT, dir, lock)
}

fn write_technology_lock(what: &'static str, dir: &Path, lock: &PdkLock) -> Result<()> {
    let text = toml::to_string(lock).map_err(|e| Refusal::invalid(what, e.to_string()))?;
    folder::write_atomic(what, &dir.join(TECHNOLOGY_LOCK), text.as_bytes())
}

/// Read `technology.lock`.
pub fn read_lock(dir: &Path) -> Result<PdkLock> {
    const WHAT: &str = "storage::read_lock";
    let path = dir.join(TECHNOLOGY_LOCK);
    read_optional_lock(dir)?.ok_or_else(|| folder::io_error(WHAT, &path, std::io::Error::from(ErrorKind::NotFound)))
}

/// Read `technology.lock`, distinguishing an absent lock from an unreadable or malformed one.
pub fn read_optional_lock(dir: &Path) -> Result<Option<PdkLock>> {
    read_technology_lock("storage::read_lock", dir)
}

fn read_technology_lock(what: &'static str, dir: &Path) -> Result<Option<PdkLock>> {
    let path = dir.join(TECHNOLOGY_LOCK);
    let metadata = match fs::symlink_metadata(&path) {
        Ok(metadata) => metadata,
        Err(e) if e.kind() == ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(folder::io_error(what, &path, e)),
    };
    let metadata = if metadata.is_symlink() { fs::metadata(&path).map_err(|e| folder::io_error(what, &path, e))? } else { metadata };
    if !metadata.is_file() {
        return Err(folder::io_error(what, &path, "not a regular file"));
    }
    let text = fs::read_to_string(&path).map_err(|e| folder::io_error(what, &path, e))?;
    parse_toml(what, &path, &text).map(Some)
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
