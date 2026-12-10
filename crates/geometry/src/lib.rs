//! The native geometry kernel: exact integer polygons, paths, transforms and boolean operations
//!
//! - Design: DESIGN_SPEC.md §7
//! - Milestone: M0-M1
//! - Reuse: Nothing ported: PCBCraft's `pcbcraft-geometry` is floating-point B-rep through solidcore, and IC layout needs exact integer booleans. Differential-test against KLayout as a black box (AGENTS.md).
//!
//! **Status: partly implemented.** Working, with tests: grid checks and snapping, checked point
//! arithmetic, [`Rect`], [`Transform`], the [`Polygon`] predicates and measurements,
//! [`segments_intersect`], [`min_distance_squared`] (Manhattan) and [`Path::length`] (Manhattan).
//! Every other function returns [`Refusal::NotImplemented`] until someone implements it: pick one,
//! read its spec section, and send a PR with tests (CONTRIBUTING.md, "Finding work").
//!
//! All arithmetic is exact: coordinates widen to `i128`, and a result that does not fit is a
//! [`Refusal::Overflow`], never a wrap.
#![allow(unused_variables)] // Stub parameters. Remove once this crate's functions are implemented.

use serde::{Deserialize, Serialize};
pub use siliconcraft_refusal::{Refusal, Result};

mod arith;
mod grid;
mod path;
mod polygon;
mod rect;
mod segment;
mod transform;

pub use grid::{checked_add, is_on_grid, snap_to_grid};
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

/// Merged polygons on one layer with holes resolved: the result of every boolean operation.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Region {
    pub polygons: Vec<Polygon>,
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

impl Path {
    /// TODO(M0-M1): The outline of the wire, honouring its end style. Refuse widths that give off-grid vertices.
    pub fn to_polygon(&self) -> Result<Polygon> {
        Err(Refusal::not_implemented("geometry::Path::to_polygon", "§7"))
    }
}

impl Region {
    /// TODO(M0-M1): Merge overlapping polygons into a canonical region.
    pub fn from_polygons(polygons: Vec<Polygon>) -> Result<Region> {
        Err(Refusal::not_implemented("geometry::Region::from_polygons", "§7"))
    }

    /// TODO(M0-M1): Total area in square nanometres, exact.
    pub fn area(&self) -> Result<i128> {
        Err(Refusal::not_implemented("geometry::Region::area", "§7"))
    }

    /// TODO(M0-M1): The bounding box of the whole region.
    pub fn bounding_box(&self) -> Result<Rect> {
        Err(Refusal::not_implemented("geometry::Region::bounding_box", "§7"))
    }

    /// TODO(M0-M1): Split into polygons that each have no holes, for GDSII export.
    pub fn without_holes(&self) -> Result<Vec<Polygon>> {
        Err(Refusal::not_implemented("geometry::Region::without_holes", "§7"))
    }
}

/// TODO(M0-M1): Boolean OR of two regions. Manhattan first; exact for every input it accepts.
pub fn union(a: &Region, b: &Region) -> Result<Region> {
    Err(Refusal::not_implemented("geometry::union", "§7.2"))
}

/// TODO(M0-M1): Boolean AND of two regions.
pub fn intersection(a: &Region, b: &Region) -> Result<Region> {
    Err(Refusal::not_implemented("geometry::intersection", "§7.2"))
}

/// TODO(M0-M1): Boolean A NOT B.
pub fn difference(a: &Region, b: &Region) -> Result<Region> {
    Err(Refusal::not_implemented("geometry::difference", "§7.2"))
}

/// TODO(M0-M1): Boolean XOR: the layout-compare primitive.
pub fn xor(a: &Region, b: &Region) -> Result<Region> {
    Err(Refusal::not_implemented("geometry::xor", "§7.2"))
}

/// TODO(M0-M1): Grow (positive) or shrink (negative) a region by `delta` nanometres.
pub fn size(region: &Region, delta: Coord, corners: CornerStyle) -> Result<Region> {
    Err(Refusal::not_implemented("geometry::size", "§7.2"))
}

/// TODO(M0-M1): Decompose a Manhattan polygon into non-overlapping rectangles.
pub fn decompose_rectangles(polygon: &Polygon) -> Result<Vec<Rect>> {
    Err(Refusal::not_implemented("geometry::decompose_rectangles", "§7.2"))
}

/// TODO(M0-M1): Decompose any polygon into trapezoids (for rendering and some rule checks).
pub fn decompose_trapezoids(polygon: &Polygon) -> Result<Vec<Polygon>> {
    Err(Refusal::not_implemented("geometry::decompose_trapezoids", "§7.2"))
}
