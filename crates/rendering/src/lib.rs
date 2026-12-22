//! Layout and schematic drawing data: layer styles, level of detail, tessellation and picking
//!
//! - Design: DESIGN_SPEC.md §13
//! - Milestone: M1
//! - Reuse: Draw through SolidCraft's shared viewport crates (`solidcraft-viewport`, `-viewport-gpu`, `-viewport-egui`, tangency-labs/solidcraft) as git dependencies, as PCBCraft does.
//! - Reuse: Nothing ported. The camera is SiliconCraft's own, because it has to stay accurate over the full `i64` nanometre range.
//!
//! **Status: partly implemented.** Working, with tests: the display [`Camera`], [`default_styles`],
//! [`tessellate`] for Manhattan shapes and [`pick()`] for one layout view. [`visible_shapes`] is still
//! a stub that returns [`Refusal::NotImplemented`], and its documentation says what it needs.
//!
//! Only the camera uses rounded floating point (DESIGN_SPEC.md §7.1). Mesh vertices and hit tests
//! are exact, or refused.

use siliconcraft_database::{Database, ShapeId, ViewId};
use siliconcraft_geometry::{Coord, Point, Rect};
use siliconcraft_pdk::LayerId;
pub use siliconcraft_refusal::{Refusal, Result};

mod camera;
mod mesh;
mod pick;
mod styles;

pub use mesh::{MAX_MESH_OFFSET, tessellate};
pub use pick::pick;
pub use styles::default_styles;

/// How a layer is drawn.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LayerStyle {
    pub layer: LayerId,
    pub rgba: [u8; 4],
    pub fill: Fill,
    pub visible: bool,
    pub selectable: bool,
}

/// Fill patterns.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Fill {
    Solid,
    Hatched,
    CrossHatched,
    Dotted,
    Outline,
}

/// A 2D camera over the layout. Floating point is fine here: it is display only (§7.1).
///
/// Screen positions are in pixels from the top left corner of the viewport, with x to the right and
/// y **down**. World positions are in nanometres with y **up**. The centre is drawn in the middle
/// of the viewport, at `(width / 2, height / 2)`.
///
/// The centre must lie in the `i64` coordinate range. The scale and the viewport size must be
/// positive and finite, and the size may not be a subnormal `f32`. Every method refuses a camera or
/// viewport that breaks this.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Camera {
    pub centre_x: f64,
    pub centre_y: f64,
    pub nm_per_pixel: f64,
}

/// Triangles for one layer, as a triangle list. A vertex `[x, y]` is the world point
/// `(origin.x + x, origin.y + y)` in nanometres, with y up. To draw it, add the vertex to the
/// position of `origin` relative to the camera centre.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct LayerMesh {
    pub origin: Point,
    pub vertices: Vec<[f32; 2]>,
    pub indices: Vec<u32>,
}

/// TODO(M1): Shapes to draw in an area, skipping cells smaller than `min_pixels` on screen (level of detail).
///
/// This stays a stub because its result cannot describe what to draw. A [`ShapeId`] names a shape in
/// a cell definition, not where that cell is placed, and a skipped cell would go unreported. It needs
/// to return placements and the cells it left out. `siliconcraft_layout::HierarchySpatialIndex`
/// already finds the placed shapes in an area.
#[allow(unused_variables)] // Stub parameters.
pub fn visible_shapes(database: &Database, view: ViewId, area: &Rect, nm_per_pixel: f64, min_pixels: f32) -> Result<Vec<ShapeId>> {
    Err(Refusal::not_implemented("rendering::visible_shapes", "§13"))
}
