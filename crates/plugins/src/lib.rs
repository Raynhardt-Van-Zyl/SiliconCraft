//! Plugins: manifests, permissions and command plugins
//!
//! - Design: DESIGN_SPEC.md §14.2
//! - Milestone: M7
//! - Reuse: Build on SolidCraft's app-independent `craft-plugin` contracts (tangency-labs/solidcraft crates/craft-plugin) as a git dependency.
//!
//! **Status: architectural skeleton.** The types below are the proposed design. Every function
//! returns [`Refusal::NotImplemented`] until someone implements it: pick one, read its spec
//! section, and send a PR with tests (CONTRIBUTING.md, "Finding work").
#![allow(unused_variables)] // Stub parameters. Remove once this crate's functions are implemented.

pub use siliconcraft_refusal::{Refusal, Result};
use std::path::{Path, PathBuf};

/// What a plugin may do. Granted explicitly by the person (DESIGN_SPEC.md §14.2).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Capability {
    ReadDesign,
    EditDesign,
    RunTools,
    Network,
    Files(PathBuf),
}

/// A plugin manifest.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Manifest {
    pub name: String,
    pub version: String,
    pub capabilities: Vec<Capability>,
    pub commands: Vec<String>,
}

/// TODO(M7): Read and validate a manifest.
pub fn load_manifest(path: &Path) -> Result<Manifest> {
    Err(Refusal::not_implemented("plugins::load_manifest", "§14.2"))
}

/// TODO(M7): Refuse a plugin that asks for more than was granted.
pub fn check_capabilities(manifest: &Manifest, granted: &[Capability]) -> Result<()> {
    Err(Refusal::not_implemented("plugins::check_capabilities", "§14.2"))
}

/// TODO(M7): Install a plugin into the plugin folder.
pub fn install(package: &Path, plugins_dir: &Path) -> Result<Manifest> {
    Err(Refusal::not_implemented("plugins::install", "§14.2"))
}
