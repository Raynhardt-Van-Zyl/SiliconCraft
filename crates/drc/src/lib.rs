//! Design rule checking: native geometric checks, coverage reports and comparison with reference decks
//!
//! - Design: DESIGN_SPEC.md §4.4
//! - Milestone: M3
//! - Reuse: Reference results come from KLayout run as a black box (`siliconcraft-adapters`); never read KLayout's DRC source (GPL).
//!
//! **Status: architectural skeleton.** The types below are the proposed design. Every function
//! returns [`Refusal::NotImplemented`] until someone implements it: pick one, read its spec
//! section, and send a PR with tests (CONTRIBUTING.md, "Finding work").
#![allow(unused_variables)] // Stub parameters. Remove once this crate's functions are implemented.

use siliconcraft_database::{CellId, Database, Provenance, ViewId};
use siliconcraft_geometry::{Coord, Polygon, Rect, Region};
use siliconcraft_pdk::{RuleCoverage, Technology};
pub use siliconcraft_refusal::{Refusal, Result};

/// A rule violation with marker geometry.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Violation {
    pub rule_id: String,
    pub message: String,
    pub cell: CellId,
    pub markers: Vec<Polygon>,
}

/// Which engine ran the check.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Engine {
    Native,
    KLayout,
}

/// The result of a DRC run. "Passed" only ever means "passed the covered rules" (§16.3).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DrcReport {
    pub engine: Engine,
    pub violations: Vec<Violation>,
    pub coverage: RuleCoverage,
    pub provenance: Provenance,
}

/// TODO(M3): Run every rule the engine covers on a view.
pub fn run(database: &Database, view: ViewId, technology: &Technology, engine: Engine) -> Result<DrcReport> {
    Err(Refusal::not_implemented("drc::run", "§4.4"))
}

/// TODO(M3): Markers where the region is narrower than `min`.
pub fn check_width(region: &Region, min: Coord) -> Result<Vec<Polygon>> {
    Err(Refusal::not_implemented("drc::check_width", "§4.4"))
}

/// TODO(M3): Markers where shapes are closer than `min` (within one region, or between two).
pub fn check_spacing(a: &Region, b: Option<&Region>, min: Coord) -> Result<Vec<Polygon>> {
    Err(Refusal::not_implemented("drc::check_spacing", "§4.4"))
}

/// TODO(M3): Markers where `outer` encloses `inner` by less than `min`.
pub fn check_enclosure(inner: &Region, outer: &Region, min: Coord) -> Result<Vec<Polygon>> {
    Err(Refusal::not_implemented("drc::check_enclosure", "§4.4"))
}

/// TODO(M3): Markers where `layer` extends past `over` by less than `min`.
pub fn check_extension(layer: &Region, over: &Region, min: Coord) -> Result<Vec<Polygon>> {
    Err(Refusal::not_implemented("drc::check_extension", "§4.4"))
}

/// TODO(M3): Polygons smaller than `min_nm2`.
pub fn check_area(region: &Region, min_nm2: i128) -> Result<Vec<Polygon>> {
    Err(Refusal::not_implemented("drc::check_area", "§4.4"))
}

/// TODO(M3): Windows whose density is outside the limits.
pub fn check_density(region: &Region, extent: &Rect, window: Coord, step: Coord, min_percent: u8, max_percent: u8) -> Result<Vec<Rect>> {
    Err(Refusal::not_implemented("drc::check_density", "§4.4"))
}

/// TODO(M3): Antenna ratio check per gate.
pub fn check_antenna(database: &Database, view: ViewId, technology: &Technology) -> Result<Vec<Violation>> {
    Err(Refusal::not_implemented("drc::check_antenna", "§4.4"))
}

/// TODO(M3): Differences between a native and a reference report: the differential test (§16.1).
pub fn compare(native: &DrcReport, reference: &DrcReport) -> Result<Vec<String>> {
    Err(Refusal::not_implemented("drc::compare", "§4.4"))
}
