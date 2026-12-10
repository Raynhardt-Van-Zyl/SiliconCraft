//! Routing: interactive analog routes, global and detailed digital routing, congestion
//!
//! - Design: DESIGN_SPEC.md §11.1
//! - Milestone: M2-M6
//!
//! **Status: architectural skeleton.** The types below are the proposed design. Every function
//! returns [`Refusal::NotImplemented`] until someone implements it: pick one, read its spec
//! section, and send a PR with tests (CONTRIBUTING.md, "Finding work").
#![allow(unused_variables)] // Stub parameters. Remove once this crate's functions are implemented.

use siliconcraft_database::{Database, Geometry, NetId, ViewId};
use siliconcraft_floorplan::Floorplan;
use siliconcraft_geometry::{Path, Point};
use siliconcraft_pdk::{LayerId, Technology};
use siliconcraft_placement::Placement;
pub use siliconcraft_refusal::{Refusal, Result};
use siliconcraft_synthesis::GateNetlist;

/// One routed net.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RoutedNet {
    pub net: String,
    pub wires: Vec<(LayerId, Path)>,
    pub vias: Vec<(String, Point)>,
}

/// Global routing guides per net.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Guides {
    pub nets: Vec<(String, Vec<(LayerId, Geometry)>)>,
}

/// Routing demand over capacity per region.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct CongestionMap {
    pub columns: u32,
    pub rows: u32,
    pub overflow: Vec<f32>,
}

/// TODO(M2-M6): Route one net between two points in a layout, obeying the PDK's rules (`layout.route_net`, M2).
pub fn route_net(database: &Database, view: ViewId, net: NetId, from: Point, to: Point, technology: &Technology) -> Result<RoutedNet> {
    Err(Refusal::not_implemented("routing::route_net", "§4.2"))
}

/// TODO(M2-M6): Global routing.
pub fn global(netlist: &GateNetlist, placement: &Placement, floorplan: &Floorplan, technology: &Technology) -> Result<Guides> {
    Err(Refusal::not_implemented("routing::global", "§11.1"))
}

/// TODO(M2-M6): Detailed routing within the guides.
pub fn detailed(guides: &Guides, technology: &Technology) -> Result<Vec<RoutedNet>> {
    Err(Refusal::not_implemented("routing::detailed", "§11.1"))
}

/// TODO(M2-M6): Congestion estimate for a placement.
pub fn congestion(netlist: &GateNetlist, placement: &Placement, floorplan: &Floorplan) -> Result<CongestionMap> {
    Err(Refusal::not_implemented("routing::congestion", "§11.1"))
}
