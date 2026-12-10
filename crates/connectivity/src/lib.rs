//! Connectivity extracted from layout geometry, updated incrementally, with shorts and opens
//!
//! - Design: DESIGN_SPEC.md §6.2
//! - Milestone: M2
//!
//! **Status: architectural skeleton.** The types below are the proposed design. Every function
//! returns [`Refusal::NotImplemented`] until someone implements it: pick one, read its spec
//! section, and send a PR with tests (CONTRIBUTING.md, "Finding work").
#![allow(unused_variables)] // Stub parameters. Remove once this crate's functions are implemented.

use siliconcraft_database::{Database, ShapeId, ViewId};
use siliconcraft_geometry::Point;
use siliconcraft_pdk::{LayerId, Technology};
pub use siliconcraft_refusal::{Refusal, Result};

/// A net found from geometry. Kept apart from the intended (schematic) nets until LVS (§6.2).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExtractedNet {
    pub labels: Vec<String>,
    pub shapes: Vec<ShapeId>,
}

/// Two or more labelled nets joined by geometry.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Short {
    pub labels: Vec<String>,
    pub path: Vec<ShapeId>,
}

/// One label whose shapes are not connected.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Open {
    pub label: String,
    pub islands: usize,
}

/// The extracted connectivity of one view.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Connectivity {
    pub nets: Vec<ExtractedNet>,
}

impl Connectivity {
    /// TODO(M2): Update after shapes changed, without re-extracting the whole view (DB-006).
    pub fn update(&mut self, database: &Database, changed: &[ShapeId]) -> Result<()> {
        Err(Refusal::not_implemented("connectivity::Connectivity::update", "§6.2"))
    }

    /// TODO(M2): The net touching a point on a layer.
    pub fn net_at(&self, database: &Database, layer: LayerId, at: Point) -> Result<Option<usize>> {
        Err(Refusal::not_implemented("connectivity::Connectivity::net_at", "§6.2"))
    }

    /// TODO(M2): Labelled nets joined by geometry.
    pub fn shorts(&self) -> Result<Vec<Short>> {
        Err(Refusal::not_implemented("connectivity::Connectivity::shorts", "§6.2"))
    }

    /// TODO(M2): Labels split into islands.
    pub fn opens(&self) -> Result<Vec<Open>> {
        Err(Refusal::not_implemented("connectivity::Connectivity::opens", "§6.2"))
    }
}

/// TODO(M2): Extract connectivity through conducting layers and vias, hierarchically.
pub fn extract(database: &Database, view: ViewId, technology: &Technology) -> Result<Connectivity> {
    Err(Refusal::not_implemented("connectivity::extract", "§6.2"))
}
