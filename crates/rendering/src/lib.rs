//! Layout drawing without an interface library: what is visible, level of detail, pictures, picking and the state of a viewer
//!
//! - Design: DESIGN_SPEC.md §13
//! - Milestone: M1
//! - Reuse: Nothing ported. The camera is SiliconCraft's own, because it has to stay accurate over the full `i64` nanometre range. A later graphics-card viewport can draw through SolidCraft's shared viewport crates (docs/adr/0004-desktop-interface.md).
//!
//! **Status: implemented for layouts.** [`Viewer`] is everything that a window remembers: the open layout,
//! where it is looked at, the layers, the selection and the sentences for the reader. Apps pass events to it
//! and show what it answers. Below it are [`SceneIndex`], which draws a layout with everything placed in it on
//! a [`PixelGrid`] and says what it merged, approximated or left out, and [`paint()`], which turns that into a
//! [`Picture`]. For apps that draw on a graphics card there are the [`Camera`], [`tessellate`] for Manhattan
//! shapes and [`pick()`] for one layout view. Schematics are not drawn yet.
//!
//! Which pixels a shape lights is decided with integers. Only the camera and the size of a pixel in text use
//! rounded floating point (DESIGN_SPEC.md §7.1). Mesh vertices and hit tests are exact, or refused.

use siliconcraft_database::{Database, ViewId};
use siliconcraft_geometry::{Coord, Point, Rect};
use siliconcraft_pdk::LayerId;
pub use siliconcraft_refusal::{Refusal, Result};

mod camera;
#[cfg(test)]
mod designs;
#[cfg(test)]
mod exact;
mod facts;
mod grid;
mod hits;
mod labels;
mod mask;
mod mesh;
mod outline;
mod paint;
mod pick;
mod png;
mod raster;
mod scene;
mod styles;
mod text;
mod viewer;

pub use facts::{ShapeFacts, ShapeKind};
pub use grid::{MAX_CANVAS_PIXELS, MAX_CANVAS_SIDE, PixelGrid, TICKS_PER_NM};
pub use hits::{Hit, Hits};
pub use labels::{Labels, SceneLabel, fit_labels};
pub use mask::Mask;
pub use mesh::{MAX_MESH_OFFSET, tessellate};
pub use paint::{Picture, Theme, paint};
pub use pick::pick;
pub use scene::{Counts, FRAME_STEPS, Frame, SceneIndex};
pub use styles::{default_styles, project_styles};
pub use text::{LengthUnit, length_number, length_text, shown_text, with_glyphs};
pub use viewer::{LayerRow, LayoutEntry, Selection, Viewer};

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
