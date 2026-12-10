//! Floorplanning: die and core areas, rows, IO placement, macros and power distribution
//!
//! - Design: DESIGN_SPEC.md §11.1
//! - Milestone: M6
//!
//! **Status: architectural skeleton.** The types below are the proposed design. Every function
//! returns [`Refusal::NotImplemented`] until someone implements it: pick one, read its spec
//! section, and send a PR with tests (CONTRIBUTING.md, "Finding work").
#![allow(unused_variables)] // Stub parameters. Remove once this crate's functions are implemented.

use siliconcraft_database::Geometry;
use siliconcraft_geometry::{Coord, Point, Rect};
use siliconcraft_pdk::{LayerId, Technology};
pub use siliconcraft_refusal::{Refusal, Result};
use siliconcraft_synthesis::GateNetlist;

/// A placement row of standard-cell sites.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Row {
    pub origin: Point,
    pub site_width: Coord,
    pub sites: u32,
    pub flipped: bool,
}

/// An IO pin on the die boundary.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IoPin {
    pub name: String,
    pub layer: LayerId,
    pub at: Point,
}

/// A floorplan.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Floorplan {
    pub die: Rect,
    pub core: Rect,
    pub rows: Vec<Row>,
    pub io: Vec<IoPin>,
}

/// A power grid specification.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PowerGridSpec {
    pub rings: Vec<(LayerId, Coord)>,
    pub straps: Vec<(LayerId, Coord, Coord)>,
}

/// TODO(M6): Size a floorplan from a netlist, target utilisation and aspect ratio.
pub fn create(netlist: &GateNetlist, technology: &Technology, utilisation_percent: u8, aspect_permille: u32) -> Result<Floorplan> {
    Err(Refusal::not_implemented("floorplan::create", "§11.1"))
}

/// TODO(M6): Place IO pins around the boundary.
pub fn place_io(floorplan: &mut Floorplan, pins: &[String], technology: &Technology) -> Result<()> {
    Err(Refusal::not_implemented("floorplan::place_io", "§11.1"))
}

/// TODO(M6): Generate power rings and straps.
pub fn power_grid(floorplan: &Floorplan, spec: &PowerGridSpec) -> Result<Vec<(LayerId, Geometry)>> {
    Err(Refusal::not_implemented("floorplan::power_grid", "§11.1"))
}
