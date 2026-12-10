//! Parametric cells: deterministic, versioned device generators, native and scripted
//!
//! - Design: DESIGN_SPEC.md §9
//! - Milestone: M2
//! - Reuse: Scripted PCells run in SolidCraft's sandboxed Rhai runtime `craft-script` (tangency-labs/solidcraft crates/script), as a git dependency.
//!
//! **Status: architectural skeleton.** The types below are the proposed design. Every function
//! returns [`Refusal::NotImplemented`] until someone implements it: pick one, read its spec
//! section, and send a PR with tests (CONTRIBUTING.md, "Finding work").
#![allow(unused_variables)] // Stub parameters. Remove once this crate's functions are implemented.

use siliconcraft_database::Geometry;
use siliconcraft_geometry::{Coord, Rect};
use siliconcraft_pdk::{LayerId, Technology};
pub use siliconcraft_refusal::{Refusal, Result};

/// MOSFET parameters (DESIGN_SPEC.md §9).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MosParams {
    pub device: String,
    pub width: Coord,
    pub length: Coord,
    pub fingers: u32,
    pub multiplier: u32,
    pub bulk_contact: bool,
}

/// A parameter value.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ParamValue {
    Length(Coord),
    Count(u32),
    Flag(bool),
    Text(String),
}

/// A parameter a generator accepts.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParamDef {
    pub name: String,
    pub default: ParamValue,
    pub description: String,
}

/// A pin of a generated cell.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GeneratedPin {
    pub name: String,
    pub layer: LayerId,
    pub area: Rect,
}

/// The output of a generator: geometry and pins, ready for the command layer.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct GeneratedCell {
    pub shapes: Vec<(LayerId, Geometry)>,
    pub pins: Vec<GeneratedPin>,
}

/// Guard ring types.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GuardRing {
    PTap,
    NTap,
}

/// A parametric cell generator. The same parameters and version always give the same cell.
pub trait Generator {
    /// The generator's name.
    fn name(&self) -> &str;
    /// Bumped whenever output changes for the same parameters.
    fn version(&self) -> u32;
    /// The parameters it accepts.
    fn parameters(&self) -> Vec<ParamDef>;
    /// Generate the cell.
    fn generate(&self, technology: &Technology, values: &[(String, ParamValue)]) -> Result<GeneratedCell>;
}

/// TODO(M2): An NMOS transistor.
pub fn nmos(technology: &Technology, params: &MosParams) -> Result<GeneratedCell> {
    Err(Refusal::not_implemented("pcell::nmos", "§9"))
}

/// TODO(M2): A PMOS transistor, with its well.
pub fn pmos(technology: &Technology, params: &MosParams) -> Result<GeneratedCell> {
    Err(Refusal::not_implemented("pcell::pmos", "§9"))
}

/// TODO(M2): A resistor of a PDK resistor device.
pub fn resistor(technology: &Technology, device: &str, width: Coord, length: Coord) -> Result<GeneratedCell> {
    Err(Refusal::not_implemented("pcell::resistor", "§9"))
}

/// TODO(M2): A capacitor of a PDK capacitor device.
pub fn capacitor(technology: &Technology, device: &str, width: Coord, length: Coord) -> Result<GeneratedCell> {
    Err(Refusal::not_implemented("pcell::capacitor", "§9"))
}

/// TODO(M2): The largest legal array of contacts or vias filling an area.
pub fn via_array(technology: &Technology, bottom: LayerId, top: LayerId, area: Rect) -> Result<GeneratedCell> {
    Err(Refusal::not_implemented("pcell::via_array", "§9"))
}

/// TODO(M2): A guard ring around an area.
pub fn guard_ring(technology: &Technology, kind: GuardRing, around: Rect, width: Coord) -> Result<GeneratedCell> {
    Err(Refusal::not_implemented("pcell::guard_ring", "§9"))
}

/// TODO(M2): Check values against a generator's parameters and the PDK's limits.
pub fn validate(generator: &dyn Generator, technology: &Technology, values: &[(String, ParamValue)]) -> Result<()> {
    Err(Refusal::not_implemented("pcell::validate", "§9"))
}

/// TODO(M2): Load a scripted generator (Rhai, via `craft-script`).
pub fn scripted(source: &str) -> Result<Box<dyn Generator>> {
    Err(Refusal::not_implemented("pcell::scripted", "§9"))
}
