//! Layout and schematic drawing data: layer styles, level of detail, tessellation and picking
//!
//! - Design: DESIGN_SPEC.md §13
//! - Milestone: M1
//! - Reuse: Draw through SolidCraft's shared viewport crates (`solidcraft-viewport`, `-viewport-gpu`, `-viewport-egui`, tangency-labs/solidcraft) as git dependencies, as PCBCraft does.
//! - Reuse: Port PCBCraft's 2D canvas camera (tangency-labs/pcbcraft crates/app/src/canvas_camera.rs) with attribution.
//!
//! **Status: architectural skeleton.** The types below are the proposed design. Every function
//! returns [`Refusal::NotImplemented`] until someone implements it: pick one, read its spec
//! section, and send a PR with tests (CONTRIBUTING.md, "Finding work").
#![allow(unused_variables)] // Stub parameters. Remove once this crate's functions are implemented.

use siliconcraft_database::{Database, Geometry, ShapeId, ViewId};
use siliconcraft_geometry::{Coord, Point, Rect};
use siliconcraft_pdk::{LayerId, Technology};
pub use siliconcraft_refusal::{Refusal, Result};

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
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Camera {
    pub centre_x: f64,
    pub centre_y: f64,
    pub nm_per_pixel: f64,
}

/// Triangles for one layer, in world coordinates relative to the camera centre.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct LayerMesh {
    pub vertices: Vec<[f32; 2]>,
    pub indices: Vec<u32>,
}

impl Camera {
    /// TODO(M1): World point under a screen pixel.
    pub fn screen_to_world(&self, x: f32, y: f32, width: f32, height: f32) -> Result<Point> {
        Err(Refusal::not_implemented("rendering::Camera::screen_to_world", "§13"))
    }

    /// TODO(M1): Screen pixel of a world point.
    pub fn world_to_screen(&self, point: Point, width: f32, height: f32) -> Result<(f32, f32)> {
        Err(Refusal::not_implemented("rendering::Camera::world_to_screen", "§13"))
    }

    /// TODO(M1): The world area currently visible.
    pub fn visible_area(&self, width: f32, height: f32) -> Result<Rect> {
        Err(Refusal::not_implemented("rendering::Camera::visible_area", "§13"))
    }
}

/// TODO(M1): Default layer styles for a technology.
pub fn default_styles(technology: &Technology) -> Result<Vec<LayerStyle>> {
    Err(Refusal::not_implemented("rendering::default_styles", "§13"))
}

/// TODO(M1): Shapes to draw in an area, skipping cells smaller than `min_pixels` on screen (level of detail).
pub fn visible_shapes(database: &Database, view: ViewId, area: &Rect, nm_per_pixel: f64, min_pixels: f32) -> Result<Vec<ShapeId>> {
    Err(Refusal::not_implemented("rendering::visible_shapes", "§13"))
}

/// TODO(M1): Triangulate geometry for the GPU.
pub fn tessellate(geometry: &Geometry) -> Result<LayerMesh> {
    Err(Refusal::not_implemented("rendering::tessellate", "§13"))
}

/// TODO(M1): Shapes under a point, nearest first.
pub fn pick(database: &Database, view: ViewId, at: Point, tolerance: Coord) -> Result<Vec<ShapeId>> {
    Err(Refusal::not_implemented("rendering::pick", "§13"))
}
