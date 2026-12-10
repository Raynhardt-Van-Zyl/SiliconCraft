//! The desktop app: schematic, layout, simulation and verification workspaces
//!
//! - Design: DESIGN_SPEC.md §13
//! - Milestone: M1
//! - Reuse: Build on SolidCraft's shared UI crates (`solidcraft-ui-kit`, `-theme`, `-ui-text`, `-ui-registry`, `-viewport-egui`; tangency-labs/solidcraft) as git dependencies, pinned to a revision where they are MIT OR Apache-2.0, as PCBCraft does.
//! - Reuse: Do not use `solidcraft-look`: its icon artwork is under the SolidCraft Brand Licence. SiliconCraft installs its own icon set into the UI kit.
//!
//! **Status: architectural skeleton.** The types below are the proposed design. Every function
//! returns [`Refusal::NotImplemented`] until someone implements it: pick one, read its spec
//! section, and send a PR with tests (CONTRIBUTING.md, "Finding work").
#![allow(unused_variables)] // Stub parameters. Remove once this crate's functions are implemented.

pub use siliconcraft_refusal::{Refusal, Result};

/// The workspaces (DESIGN_SPEC.md §13.1).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Workspace {
    Project,
    Schematic,
    Layout,
    Library,
    Simulation,
    Waveforms,
    Verification,
    Digital,
    Timing,
    Export,
}

/// TODO(M1): Start the app.
pub fn run() -> Result<()> {
    Err(Refusal::not_implemented("desktop::run", "§13"))
}
