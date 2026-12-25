//! The native geometry kernel: exact integer polygons, paths, transforms and boolean operations
//!
//! - Design: DESIGN_SPEC.md §7
//! - Milestone: M0-M1
//! - Reuse: Nothing ported: PCBCraft's `pcbcraft-geometry` is floating-point B-rep through solidcore, and IC layout needs exact integer booleans. Differential-test against KLayout as a black box (AGENTS.md).
//!
//! **Status: implemented for M0-M1.** Working, with tests: grid checks and snapping, checked point
//! arithmetic, [`Rect`], [`Transform`], the [`Polygon`] predicates and measurements,
//! [`segments_intersect`], [`min_distance_squared`] (Manhattan) and Manhattan path lengths and
//! outlines ([`Path::length`], [`Path::to_polygon`]), the rectangles that a Manhattan path covers even
//! where it touches itself ([`Path::to_strips`]), Manhattan rectangle decomposition
//! ([`decompose_rectangles`]), exact Manhattan region booleans and sizing with square corners
//! ([`size`]), trapezoid decomposition with integer vertices ([`decompose_trapezoids`]), the exact
//! contact of polygons with edges at any angle ([`Slabs`]), triangulation of any simple polygon
//! ([`triangulate`]) and splitting of contours at any angle that touch themselves, such as a ring with
//! a cut line to its hole, into simple polygons ([`decompose_contour`]). Regions, paths and distances
//! are Manhattan only. Other input to them is refused, as are round path ends and sloped or round
//! corners when sizing.
//!
//! All arithmetic is exact: coordinates widen to `i128`, and a result that does not fit is a
//! [`Refusal::Overflow`], never a wrap.

use serde::{Deserialize, Serialize};
pub use siliconcraft_refusal::{Refusal, Result};

mod arith;
mod contour;
mod decompose;
mod effort;
mod grid;
mod line;
mod path;
mod polygon;
mod rect;
#[cfg(test)]
mod reference;
mod region;
mod segment;
mod slabs;
mod spans;
#[cfg(test)]
mod test_polygons;
mod transform;
mod trapezoids;
mod triangulate;

pub use contour::decompose_contour;
pub use decompose::decompose_rectangles;
pub use grid::{checked_add, is_on_grid, snap_to_grid};
pub use region::{Region, difference, intersection, size, union, xor};
pub use segment::{min_distance_squared, segments_intersect};
pub use slabs::{PartIn, Side, Slab, Slabs};
pub use trapezoids::decompose_trapezoids;
pub use triangulate::triangulate;

/// A coordinate in database units: whole nanometres (`siliconcraft-units`).
pub type Coord = i64;

/// A point in database units.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Point {
    pub x: Coord,
    pub y: Coord,
}

/// An axis-aligned rectangle from `min` (lower left) to `max` (upper right).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Rect {
    pub min: Point,
    pub max: Point,
}

/// A simple polygon: implicitly closed, no self-intersections, outer boundary counter-clockwise.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Polygon {
    pub points: Vec<Point>,
}

/// How a path's ends are drawn (GDSII PATHTYPE).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PathEnd {
    Flush,
    HalfWidth,
    Extended { begin: Coord, end: Coord },
    Round,
}

/// A wire: a centreline with a width, as a GDSII PATH.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Path {
    pub points: Vec<Point>,
    pub width: Coord,
    pub end: PathEnd,
}

/// Manhattan rotations, which is what IC layout hierarchy uses.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Rotation {
    #[default]
    R0,
    R90,
    R180,
    R270,
}

/// How a child cell is placed: mirror about the x axis, then rotate, then translate (GDSII order).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Transform {
    pub mirror_x: bool,
    pub rotation: Rotation,
    pub offset: Point,
}

/// Which algorithms a polygon qualifies for (Manhattan first, DESIGN_SPEC.md §7.2).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AngleClass {
    Manhattan,
    Diagonal45,
    Any,
}

/// Corner treatment when sizing a region. Only square corners are supported ([`size`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CornerStyle {
    Square,
    Octagonal,
    Round,
}
