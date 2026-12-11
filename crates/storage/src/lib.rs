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
mod folder;
#[cfg(test)]
mod tests;

pub use documents::DESIGN_FORMAT;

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
    const WHAT: &str = "storage::create";
    if manifest.name.trim().is_empty() {
        return Err(Refusal::invalid(WHAT, "the project needs a name"));
    }
    if manifest.schema_version != SCHEMA_VERSION {
        return Err(Refusal::invalid(WHAT, format!("new projects use schema {SCHEMA_VERSION}, not {}", manifest.schema_version)));
    }
    let text = toml::to_string(manifest).map_err(|e| Refusal::invalid(WHAT, e.to_string()))?;
    fs::create_dir_all(dir).map_err(|e| folder::io_error(WHAT, dir, e))?;
    let nonempty = || Refusal::invalid(WHAT, format!("{} is not empty; choose a new or empty folder", dir.display()));
    let pending = dir.join(CREATE_FILE);
    let mut file = OpenOptions::new().write(true).create_new(true).open(&pending).map_err(|e| match e.kind() {
        ErrorKind::AlreadyExists => nonempty(),
        _ => folder::io_error(WHAT, &pending, e),
    })?;
    let result = (|| {
        for entry in fs::read_dir(dir).map_err(|e| folder::io_error(WHAT, dir, e))? {
            if entry.map_err(|e| folder::io_error(WHAT, dir, e))?.file_name() != CREATE_FILE {
                return Err(nonempty());
            }
        }
        file.write_all(text.as_bytes()).and_then(|()| file.sync_all()).map_err(|e| folder::io_error(WHAT, &pending, e))?;
        folder::save(dir, &folder::Documents::new(), &documents::to_documents(&Database::new()?)?, &mut |_| Ok(()))
    })();
    drop(file);
    if let Err(err) = result {
        let _ = fs::remove_file(&pending);
        return Err(err);
    }
    // Other operations can only open the project after its design is ready.
    folder::publish_file(WHAT, &pending, &dir.join(PROJECT_FILE))
}

/// Load a project, first completing any save that was interrupted. Refuses a newer schema, an older
/// one (until migrations exist) and any design that is inconsistent.
pub fn load(dir: &Path) -> Result<(ProjectManifest, Database)> {
    let (manifest, database, _) = load_project(dir, false)?;
    Ok((manifest, database))
}

/// Load the manifest, design and optional technology lock as one snapshot. A present lock must be
/// readable and valid.
pub fn load_with_technology(dir: &Path) -> Result<(ProjectManifest, Database, Option<PdkLock>)> {
    load_project(dir, true)
}

fn load_project(dir: &Path, include_technology: bool) -> Result<(ProjectManifest, Database, Option<PdkLock>)> {
    const WHAT: &str = "storage::load";
    let (lock, manifest) = lock_project(WHAT, dir, ProjectLock::Shared)?;
    let (_lock, manifest) = if folder::has_journal(dir)? {
        drop(lock);
        let locked = lock_project(WHAT, dir, ProjectLock::Exclusive)?;
        folder::recover(dir, &mut |_| Ok(()))?;
        locked
    } else {
        (lock, manifest)
    };
    let database = documents::from_documents(&folder::read_documents(dir)?)?;
    let technology = if include_technology { read_optional_lock(dir)? } else { None };
    Ok((manifest, database, technology))
}

/// Save the design, crash-safely, with byte-identical output for identical designs (DB-009). Returns
/// the revision saved.
pub fn save(dir: &Path, database: &Database) -> Result<Revision> {
    save_with(dir, None, database, &mut |_| Ok(()))
}

/// Save only if the current manifest and design match the ones opened. When the manifest still
/// matches, a retry succeeds if the requested design is already on disk.
pub fn save_checked(dir: &Path, manifest: &ProjectManifest, base: &Database, database: &Database) -> Result<Revision> {
    save_with(dir, Some((manifest, base)), database, &mut |_| Ok(()))
}

fn save_with(dir: &Path, base: Option<(&ProjectManifest, &Database)>, database: &Database, checkpoint: folder::Checkpoint<'_>) -> Result<Revision> {
    let what = if base.is_some() { "storage::save_checked" } else { "storage::save" };
    let (_lock, manifest) = lock_project(what, dir, ProjectLock::Exclusive)?;
    if let Some((expected, _)) = base
        && manifest != *expected
    {
        return Err(Refusal::conflict(what, format!("the project manifest in {} changed since opening", dir.display())));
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
    let text = toml::to_string(lock).map_err(|e| Refusal::invalid(WHAT, e.to_string()))?;
    folder::write_atomic(WHAT, &dir.join(TECHNOLOGY_LOCK), text.as_bytes())
}

/// Read `technology.lock`.
pub fn read_lock(dir: &Path) -> Result<PdkLock> {
    const WHAT: &str = "storage::read_lock";
    let path = dir.join(TECHNOLOGY_LOCK);
    read_optional_lock(dir)?.ok_or_else(|| folder::io_error(WHAT, &path, std::io::Error::from(ErrorKind::NotFound)))
}

/// Read `technology.lock`, distinguishing an absent lock from an unreadable or malformed one.
pub fn read_optional_lock(dir: &Path) -> Result<Option<PdkLock>> {
    const WHAT: &str = "storage::read_lock";
    let path = dir.join(TECHNOLOGY_LOCK);
    let metadata = match fs::symlink_metadata(&path) {
        Ok(metadata) => metadata,
        Err(e) if e.kind() == ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(folder::io_error(WHAT, &path, e)),
    };
    let metadata = if metadata.is_symlink() { fs::metadata(&path).map_err(|e| folder::io_error(WHAT, &path, e))? } else { metadata };
    if !metadata.is_file() {
        return Err(folder::io_error(WHAT, &path, "not a regular file"));
    }
    let text = fs::read_to_string(&path).map_err(|e| folder::io_error(WHAT, &path, e))?;
    parse_toml(WHAT, &path, &text).map(Some)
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
