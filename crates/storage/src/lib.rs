//! Native project folders: deterministic, Git-friendly saves, recovery, technology locks and archives
//!
//! - Design: DESIGN_SPEC.md §12.3
//! - Milestone: M0
//! - Reuse: Port PCBCraft's `pcbcraft-storage` (tangency-labs/pcbcraft crates/storage/src: folder.rs, recovery.rs, trash.rs, bound.rs) with attribution.
//!
//! **Status: architectural skeleton.** The types below are the proposed design. Every function
//! returns [`Refusal::NotImplemented`] until someone implements it: pick one, read its spec
//! section, and send a PR with tests (CONTRIBUTING.md, "Finding work").
#![allow(unused_variables)] // Stub parameters. Remove once this crate's functions are implemented.

use siliconcraft_database::{Database, Revision};
use siliconcraft_pdk::PdkLock;
pub use siliconcraft_refusal::{Refusal, Result};
use std::path::{Path, PathBuf};

/// The project manifest file.
pub const PROJECT_FILE: &str = "project.toml";
/// The PDK lock file.
pub const TECHNOLOGY_LOCK: &str = "technology.lock";
/// Folders of authored data in a project (DESIGN_SPEC.md §12.3).
pub const AUTHORED_DIRS: [&str; 6] = ["libraries", "schematics", "layouts", "testbenches", "constraints", "verification"];

/// The contents of `project.toml`.
#[derive(Debug, Clone, PartialEq, Eq)]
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

/// TODO(M0): Create an empty project folder. Refuse a folder that is not empty.
pub fn create(dir: &Path, manifest: &ProjectManifest) -> Result<()> {
    Err(Refusal::not_implemented("storage::create", "§12.3"))
}

/// TODO(M0): Load a project. Refuse a newer schema; migrate an older one explicitly.
pub fn load(dir: &Path) -> Result<(ProjectManifest, Database)> {
    Err(Refusal::not_implemented("storage::load", "§12.3"))
}

/// TODO(M0): Save atomically (write, then rename) with byte-identical output for identical designs (DB-009).
pub fn save(dir: &Path, database: &Database) -> Result<Revision> {
    Err(Refusal::not_implemented("storage::save", "§12.3"))
}

/// TODO(M0): Write `technology.lock`.
pub fn write_lock(dir: &Path, lock: &PdkLock) -> Result<()> {
    Err(Refusal::not_implemented("storage::write_lock", "§12.3"))
}

/// TODO(M0): Read `technology.lock`.
pub fn read_lock(dir: &Path) -> Result<PdkLock> {
    Err(Refusal::not_implemented("storage::read_lock", "§12.3"))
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
