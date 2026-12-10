//! Standard-cell placement: global placement, legalisation, detailed placement and clock trees
//!
//! - Design: DESIGN_SPEC.md §11.1
//! - Milestone: M6
//!
//! **Status: architectural skeleton.** The types below are the proposed design. Every function
//! returns [`Refusal::NotImplemented`] until someone implements it: pick one, read its spec
//! section, and send a PR with tests (CONTRIBUTING.md, "Finding work").
#![allow(unused_variables)] // Stub parameters. Remove once this crate's functions are implemented.

use siliconcraft_floorplan::Floorplan;
use siliconcraft_geometry::{Point, Rotation};
pub use siliconcraft_refusal::{Refusal, Result};
use siliconcraft_synthesis::GateNetlist;

/// Where each cell instance is.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Placement {
    pub cells: Vec<(String, Point, Rotation, bool)>,
}

/// A synthesised clock tree: inserted buffers and their placement.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ClockTree {
    pub buffers: Vec<(String, Point)>,
    pub skew_ps: i64,
}

/// TODO(M6): Global placement minimising wirelength and density overflow.
pub fn global(netlist: &GateNetlist, floorplan: &Floorplan) -> Result<Placement> {
    Err(Refusal::not_implemented("placement::global", "§11.1"))
}

/// TODO(M6): Snap cells onto rows and sites without overlap.
pub fn legalise(placement: &Placement, floorplan: &Floorplan) -> Result<Placement> {
    Err(Refusal::not_implemented("placement::legalise", "§11.1"))
}

/// TODO(M6): Local improvement after legalisation.
pub fn detailed(placement: &Placement, netlist: &GateNetlist, floorplan: &Floorplan) -> Result<Placement> {
    Err(Refusal::not_implemented("placement::detailed", "§11.1"))
}

/// TODO(M6): Half-perimeter wirelength, the placement metric.
pub fn hpwl(netlist: &GateNetlist, placement: &Placement) -> Result<i64> {
    Err(Refusal::not_implemented("placement::hpwl", "§11.1"))
}

/// TODO(M6): Clock tree synthesis for one clock net.
pub fn clock_tree(netlist: &GateNetlist, placement: &Placement, clock: &str) -> Result<ClockTree> {
    Err(Refusal::not_implemented("placement::clock_tree", "§11.1"))
}
