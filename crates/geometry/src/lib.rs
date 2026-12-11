//! The native geometry kernel: exact integer polygons, paths, transforms and boolean operations
//!
//! - Design: DESIGN_SPEC.md §7
//! - Milestone: M0-M1
//! - Reuse: Nothing ported: PCBCraft's `pcbcraft-geometry` is floating-point B-rep through solidcore, and IC layout needs exact integer booleans. Differential-test against KLayout as a black box (AGENTS.md).
//!
//! **Status: partly implemented.** Working, with tests: grid checks and snapping, checked point
//! arithmetic, [`Rect`], [`Transform`], the [`Polygon`] predicates and measurements,
//! [`segments_intersect`], [`min_distance_squared`] (Manhattan) and Manhattan path lengths and
//! outlines ([`Path::length`], [`Path::to_polygon`]), Manhattan rectangle decomposition
//! ([`decompose_rectangles`]) and exact Manhattan region booleans.
//! Every other function returns [`Refusal::NotImplemented`] until someone implements it: pick one,
//! read its spec section, and send a PR with tests (CONTRIBUTING.md, "Finding work").
//!
//! All arithmetic is exact: coordinates widen to `i128`, and a result that does not fit is a
//! [`Refusal::Overflow`], never a wrap.
#![allow(unused_variables)] // Stub parameters. Remove once this crate's functions are implemented.

use serde::{Deserialize, Serialize};
pub use siliconcraft_refusal::{Refusal, Result};

mod arith;
mod decompose;
mod grid;
mod path;
mod polygon;
mod rect;
mod region;
mod segment;
mod transform;

pub use decompose::decompose_rectangles;
pub use grid::{checked_add, is_on_grid, snap_to_grid};
pub use region::{Region, difference, intersection, union, xor};
pub use segment::{min_distance_squared, segments_intersect};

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

/// Corner treatment when sizing a region.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CornerStyle {
    Square,
    Octagonal,
    Round,
}

/// TODO(M0-M1): Grow (positive) or shrink (negative) a region by `delta` nanometres.
pub fn size(region: &Region, delta: Coord, corners: CornerStyle) -> Result<Region> {
    Err(Refusal::not_implemented("geometry::size", "§7.2"))
}

/// TODO(M0-M1): Decompose any polygon into trapezoids (for rendering and some rule checks).
pub fn decompose_trapezoids(polygon: &Polygon) -> Result<Vec<Polygon>> {
    Err(Refusal::not_implemented("geometry::decompose_trapezoids", "§7.2"))
}
