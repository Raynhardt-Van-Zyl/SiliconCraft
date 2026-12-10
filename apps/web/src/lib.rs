//! The browser build: the desktop app compiled to WebAssembly
//!
//! - Design: DESIGN_SPEC.md §13.3
//! - Milestone: M1
//! - Reuse: Follow PCBCraft's `pcbcraft-web` (tangency-labs/pcbcraft apps/pcbcraft-web) and SolidCraft's web build.
//!
//! **Status: architectural skeleton.** The types below are the proposed design. Every function
//! returns [`Refusal::NotImplemented`] until someone implements it: pick one, read its spec
//! section, and send a PR with tests (CONTRIBUTING.md, "Finding work").
#![allow(unused_variables)] // Stub parameters. Remove once this crate's functions are implemented.

pub use siliconcraft_refusal::{Refusal, Result};

/// TODO(M1): Start the app in a canvas element.
pub fn start(canvas_id: &str) -> Result<()> {
    Err(Refusal::not_implemented("web::start", "§13.3"))
}
