//! Physical layout editing: layer queries, booleans, arrays, alignment, grids, vias and matching
//!
//! - Design: DESIGN_SPEC.md §4.2
//! - Milestone: M1
//!
//! **Status:** layer queries, layer booleans, the part of a layer over other geometry where the layer
//! may have sloped edges elsewhere ([`layer_over`]), spatial snapshots, groups of placed shapes for
//! drawing, alignment, grid snapping, off-grid checks and point measurement are implemented. Via
//! stacks, common-centroid placement and symmetric copies are planned.
#![allow(unused_variables)] // Stub parameters. Remove once the planned helpers are implemented.

use siliconcraft_database::{CellView, Database, Geometry, ShapeId, ViewId, ViewKind};
use siliconcraft_geometry::{Coord, Point};
use siliconcraft_pdk::{LayerId, Technology};
pub use siliconcraft_refusal::{Refusal, Result};

mod edit;
mod layers;
mod over;
mod spatial;
mod viewport;

pub use edit::{align, measure_squared, off_grid, snap};
pub use layers::{boolean_layers, layer_region, merged_layer, shapes_on_layer};
pub use over::{SlopedShape, first_sloped_shape, layer_over};
pub use spatial::ViewSpatialIndex;
pub use viewport::{
    Cover, Detail, Group, GroupedShape, HierarchySpatialIndex, LayerSet, LayoutGroups, LeftOut, Place, PlacedShapeBounds, Placement, Repeat, Step,
    Walker, WideBox,
};

fn layout_view<'a>(database: &'a Database, view: ViewId, what: &'static str) -> Result<&'a CellView> {
    let view = database.view(view)?;
    if view.kind != ViewKind::Layout {
        return Err(Refusal::invalid(what, format!("{:?} is a {:?} view, expected a layout", view.id, view.kind)));
    }
    Ok(view)
}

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

/// TODO(M1): The shapes of a via stack from `bottom` to `top` at a point.
pub fn via_stack(technology: &Technology, bottom: LayerId, top: LayerId, at: Point) -> Result<Vec<(LayerId, Geometry)>> {
    Err(Refusal::not_implemented("layout::via_stack", "§4.2"))
}

/// TODO(M1): Common-centroid placement for matched devices (advanced, M5).
pub fn common_centroid(units: &[ShapeId], rows: u32) -> Result<Vec<Point>> {
    Err(Refusal::not_implemented("layout::common_centroid", "§4.2"))
}

/// TODO(M1): Mirror-symmetric copy of a route about an axis (advanced, M5).
pub fn symmetric_copy(database: &Database, view: ViewId, shapes: &[ShapeId], axis_x: Coord) -> Result<Vec<Geometry>> {
    Err(Refusal::not_implemented("layout::symmetric_copy", "§4.2"))
}
