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
//! other file in the folder alone.
#![allow(unused_variables)] // Stub parameters. Remove once this crate's functions are implemented.

use std::fs;
use std::io::ErrorKind;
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

fn read_toml<T: serde::de::DeserializeOwned>(what: &'static str, path: &Path) -> Result<T> {
    let text = fs::read_to_string(path).map_err(|e| folder::io_error(what, path, e))?;
    toml::from_str(&text).map_err(|e| Refusal::invalid(what, format!("{}: {e}", path.display())))
}

fn write_toml<T: Serialize>(what: &'static str, path: &Path, value: &T) -> Result<()> {
    let text = toml::to_string(value).map_err(|e| Refusal::invalid(what, e.to_string()))?;
    folder::write_atomic(what, path, text.as_bytes())
}

/// Read and check the manifest: a newer schema is refused, and so is an older one, because no
/// migration exists yet.
fn read_manifest(what: &'static str, dir: &Path) -> Result<ProjectManifest> {
    let path = dir.join(PROJECT_FILE);
    if !path.is_file() {
        return Err(Refusal::invalid(what, format!("{} is not a SiliconCraft project: it has no {PROJECT_FILE}", dir.display())));
    }
    let manifest: ProjectManifest = read_toml(what, &path)?;
    if manifest.schema_version > SCHEMA_VERSION {
        return Err(Refusal::unsupported(
            what,
            format!("the project uses schema {}, made by a newer SiliconCraft; this build reads schema {SCHEMA_VERSION}", manifest.schema_version),
        ));
    }
    if manifest.schema_version < SCHEMA_VERSION {
        return Err(Refusal::unsupported(what, format!("no migration from schema {} to {SCHEMA_VERSION} exists", manifest.schema_version)));
    }
    Ok(manifest)
}

/// Create a project folder holding the manifest and an empty design. The folder may exist only if it
/// is empty; the manifest must name the current schema.
pub fn create(dir: &Path, manifest: &ProjectManifest) -> Result<()> {
    const WHAT: &str = "storage::create";
    if manifest.name.trim().is_empty() {
        return Err(Refusal::invalid(WHAT, "the project needs a name"));
    }
    if manifest.schema_version != SCHEMA_VERSION {
        return Err(Refusal::invalid(WHAT, format!("new projects use schema {SCHEMA_VERSION}, not {}", manifest.schema_version)));
    }
    match fs::read_dir(dir) {
        Ok(mut entries) => {
            if entries.next().is_some() {
                return Err(Refusal::invalid(WHAT, format!("{} is not empty; choose a new or empty folder", dir.display())));
            }
        }
        Err(e) if e.kind() == ErrorKind::NotFound => fs::create_dir_all(dir).map_err(|e| folder::io_error(WHAT, dir, e))?,
        Err(e) => return Err(folder::io_error(WHAT, dir, e)),
    }
    write_toml(WHAT, &dir.join(PROJECT_FILE), manifest)?;
    folder::save(dir, &documents::to_documents(&Database::new()?)?, &mut |_| Ok(()))
}

/// Load a project, first completing any save that was interrupted. Refuses a newer schema, an older
/// one (until migrations exist) and any design that is inconsistent.
pub fn load(dir: &Path) -> Result<(ProjectManifest, Database)> {
    let manifest = read_manifest("storage::load", dir)?;
    folder::recover(dir, &mut |_| Ok(()))?;
    let database = documents::from_documents(&folder::read_documents(dir)?)?;
    Ok((manifest, database))
}

/// Save the design, crash-safely, with byte-identical output for identical designs (DB-009). Returns
/// the revision saved.
pub fn save(dir: &Path, database: &Database) -> Result<Revision> {
    save_with(dir, database, &mut |_| Ok(()))
}

fn save_with(dir: &Path, database: &Database, checkpoint: folder::Checkpoint<'_>) -> Result<Revision> {
    read_manifest("storage::save", dir)?;
    folder::save(dir, &documents::to_documents(database)?, checkpoint)?;
    database.revision()
}

/// Write `technology.lock`.
pub fn write_lock(dir: &Path, lock: &PdkLock) -> Result<()> {
    read_manifest("storage::write_lock", dir)?;
    write_toml("storage::write_lock", &dir.join(TECHNOLOGY_LOCK), lock)
}

/// Read `technology.lock`.
pub fn read_lock(dir: &Path) -> Result<PdkLock> {
    read_toml("storage::read_lock", &dir.join(TECHNOLOGY_LOCK))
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
