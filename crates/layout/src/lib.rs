//! Physical layout editing: layer queries, booleans, arrays, alignment, grids, vias and matching
//!
//! - Design: DESIGN_SPEC.md §4.2
//! - Milestone: M1
//!
//! **Status: architectural skeleton.** The types below are the proposed design. Every function
//! returns [`Refusal::NotImplemented`] until someone implements it: pick one, read its spec
//! section, and send a PR with tests (CONTRIBUTING.md, "Finding work").
#![allow(unused_variables)] // Stub parameters. Remove once this crate's functions are implemented.

use siliconcraft_database::{Database, Geometry, ShapeId, ViewId};
use siliconcraft_geometry::{Coord, Point, Rect, Region};
use siliconcraft_pdk::{LayerId, Technology};
pub use siliconcraft_refusal::{Refusal, Result};

/// Boolean operations between layers.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BooleanOp {
    Union,
    Intersection,
    Difference,
    Xor,
}

/// Which edge to align shapes on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AlignEdge {
    Left,
    Right,
    Top,
    Bottom,
    CentreX,
    CentreY,
}

/// A proposed edit, for the command layer to apply.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ShapeEdit {
    pub shape: ShapeId,
    pub geometry: Geometry,
}

/// TODO(M1): Shapes on one layer of a view, optionally through the hierarchy.
pub fn shapes_on_layer(database: &Database, view: ViewId, layer: LayerId, hierarchical: bool) -> Result<Vec<ShapeId>> {
    Err(Refusal::not_implemented("layout::shapes_on_layer", "§4.2"))
}

/// TODO(M1): The merged region of one layer in an area.
pub fn layer_region(database: &Database, view: ViewId, layer: LayerId, area: &Rect) -> Result<Region> {
    Err(Refusal::not_implemented("layout::layer_region", "§4.2"))
}

/// TODO(M1): A boolean between two layers.
pub fn boolean_layers(database: &Database, view: ViewId, a: LayerId, b: LayerId, op: BooleanOp) -> Result<Region> {
    Err(Refusal::not_implemented("layout::boolean_layers", "§4.2"))
}

/// TODO(M1): Align shapes on an edge.
pub fn align(database: &Database, view: ViewId, shapes: &[ShapeId], edge: AlignEdge) -> Result<Vec<ShapeEdit>> {
    Err(Refusal::not_implemented("layout::align", "§4.2"))
}

/// TODO(M1): Snap geometry to the manufacturing grid.
pub fn snap(geometry: &Geometry, grid: Coord) -> Result<Geometry> {
    Err(Refusal::not_implemented("layout::snap", "§4.2"))
}

/// TODO(M1): Shapes with any vertex off the technology's grid.
pub fn off_grid(database: &Database, view: ViewId, technology: &Technology) -> Result<Vec<ShapeId>> {
    Err(Refusal::not_implemented("layout::off_grid", "§4.2"))
}

/// TODO(M1): The shapes of a via stack from `bottom` to `top` at a point.
pub fn via_stack(technology: &Technology, bottom: LayerId, top: LayerId, at: Point) -> Result<Vec<(LayerId, Geometry)>> {
    Err(Refusal::not_implemented("layout::via_stack", "§4.2"))
}

/// TODO(M1): Squared distance between two points, for the measure tool.
pub fn measure_squared(a: Point, b: Point) -> Result<i128> {
    Err(Refusal::not_implemented("layout::measure_squared", "§4.2"))
}

/// TODO(M1): Common-centroid placement for matched devices (advanced, M5).
pub fn common_centroid(units: &[ShapeId], rows: u32) -> Result<Vec<Point>> {
    Err(Refusal::not_implemented("layout::common_centroid", "§4.2"))
}

/// TODO(M1): Mirror-symmetric copy of a route about an axis (advanced, M5).
pub fn symmetric_copy(database: &Database, view: ViewId, shapes: &[ShapeId], axis_x: Coord) -> Result<Vec<Geometry>> {
    Err(Refusal::not_implemented("layout::symmetric_copy", "§4.2"))
}
