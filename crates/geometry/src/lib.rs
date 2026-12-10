//! The native geometry kernel: exact integer polygons, paths, transforms and boolean operations
//!
//! - Design: DESIGN_SPEC.md §7
//! - Milestone: M0-M1
//! - Reuse: Nothing ported: PCBCraft's `pcbcraft-geometry` is floating-point B-rep through solidcore, and IC layout needs exact integer booleans. Differential-test against KLayout as a black box (AGENTS.md).
//!
//! **Status: architectural skeleton.** The types below are the proposed design. Every function
//! returns [`Refusal::NotImplemented`] until someone implements it: pick one, read its spec
//! section, and send a PR with tests (CONTRIBUTING.md, "Finding work").
#![allow(unused_variables)] // Stub parameters. Remove once this crate's functions are implemented.

pub use siliconcraft_refusal::{Refusal, Result};

/// A coordinate in database units: whole nanometres (`siliconcraft-units`).
pub type Coord = i64;

/// A point in database units.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, PartialOrd, Ord)]
pub struct Point {
    pub x: Coord,
    pub y: Coord,
}

/// An axis-aligned rectangle from `min` (lower left) to `max` (upper right).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Rect {
    pub min: Point,
    pub max: Point,
}

/// A simple polygon: implicitly closed, no self-intersections, outer boundary counter-clockwise.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Default)]
pub struct Polygon {
    pub points: Vec<Point>,
}

/// How a path's ends are drawn (GDSII PATHTYPE).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum PathEnd {
    Flush,
    HalfWidth,
    Extended { begin: Coord, end: Coord },
    Round,
}

/// A wire: a centreline with a width, as a GDSII PATH.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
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
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum Rotation {
    #[default]
    R0,
    R90,
    R180,
    R270,
}

/// How a child cell is placed: mirror about the x axis, then rotate, then translate (GDSII order).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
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

impl Rect {
    /// TODO(M0-M1): The rectangle's area in square nanometres, exact.
    pub fn area(&self) -> Result<i128> {
        Err(Refusal::not_implemented("geometry::Rect::area", "§7"))
    }

    /// TODO(M0-M1): Whether the two rectangles overlap or touch.
    pub fn intersects(&self, other: &Rect) -> Result<bool> {
        Err(Refusal::not_implemented("geometry::Rect::intersects", "§7"))
    }

    /// TODO(M0-M1): The smallest rectangle containing both.
    pub fn union(&self, other: &Rect) -> Result<Rect> {
        Err(Refusal::not_implemented("geometry::Rect::union", "§7"))
    }

    /// TODO(M0-M1): Whether the point is inside or on the boundary.
    pub fn contains(&self, point: Point) -> Result<bool> {
        Err(Refusal::not_implemented("geometry::Rect::contains", "§7"))
    }

    /// TODO(M0-M1): The rectangle as a four-point polygon, counter-clockwise.
    pub fn to_polygon(&self) -> Result<Polygon> {
        Err(Refusal::not_implemented("geometry::Rect::to_polygon", "§7"))
    }
}

impl Polygon {
    /// TODO(M0-M1): Twice the signed area, exact in i128 (positive when counter-clockwise).
    pub fn signed_area2(&self) -> Result<i128> {
        Err(Refusal::not_implemented("geometry::Polygon::signed_area2", "§7"))
    }

    /// TODO(M0-M1): The bounding box.
    pub fn bounding_box(&self) -> Result<Rect> {
        Err(Refusal::not_implemented("geometry::Polygon::bounding_box", "§7"))
    }

    /// TODO(M0-M1): Manhattan, 45-degree or any-angle.
    pub fn angle_class(&self) -> Result<AngleClass> {
        Err(Refusal::not_implemented("geometry::Polygon::angle_class", "§7"))
    }

    /// TODO(M0-M1): Whether the polygon is simple (no self-intersections, at least three distinct points).
    pub fn is_simple(&self) -> Result<bool> {
        Err(Refusal::not_implemented("geometry::Polygon::is_simple", "§7"))
    }

    /// TODO(M0-M1): Point-in-polygon, boundary counted as inside. Exact integer arithmetic.
    pub fn contains(&self, point: Point) -> Result<bool> {
        Err(Refusal::not_implemented("geometry::Polygon::contains", "§7"))
    }

    /// TODO(M0-M1): Canonical form: counter-clockwise, no collinear or repeated points, lowest point first.
    /// Two equal shapes must normalise to identical vertex lists (deterministic output, §3).
    pub fn normalized(&self) -> Result<Polygon> {
        Err(Refusal::not_implemented("geometry::Polygon::normalized", "§7"))
    }

    /// TODO(M0-M1): The polygon under a placement transform.
    pub fn transformed(&self, transform: &Transform) -> Result<Polygon> {
        Err(Refusal::not_implemented("geometry::Polygon::transformed", "§7"))
    }
}

impl Path {
    /// TODO(M0-M1): The outline of the wire, honouring its end style. Refuse widths that give off-grid vertices.
    pub fn to_polygon(&self) -> Result<Polygon> {
        Err(Refusal::not_implemented("geometry::Path::to_polygon", "§7"))
    }

    /// TODO(M0-M1): The centreline length in nanometres. Refuse non-Manhattan segments until lengths are defined for them.
    pub fn length(&self) -> Result<i64> {
        Err(Refusal::not_implemented("geometry::Path::length", "§7"))
    }
}

impl Transform {
    /// TODO(M0-M1): Apply the transform to a point.
    pub fn apply(&self, point: Point) -> Result<Point> {
        Err(Refusal::not_implemented("geometry::Transform::apply", "§7"))
    }

    /// TODO(M0-M1): This transform followed by `then`, as one transform (hierarchy flattening).
    pub fn compose(&self, then: &Transform) -> Result<Transform> {
        Err(Refusal::not_implemented("geometry::Transform::compose", "§7"))
    }

    /// TODO(M0-M1): The inverse transform.
    pub fn inverse(&self) -> Result<Transform> {
        Err(Refusal::not_implemented("geometry::Transform::inverse", "§7"))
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

/// TODO(M0-M1): The squared minimum distance between two polygons, exact (distances between integer points
/// are often irrational, so compare squares).
pub fn min_distance_squared(a: &Polygon, b: &Polygon) -> Result<i128> {
    Err(Refusal::not_implemented("geometry::min_distance_squared", "§7.2"))
}

/// TODO(M0-M1): Whether two segments intersect, using exact orientation tests.
pub fn segments_intersect(a: (Point, Point), b: (Point, Point)) -> Result<bool> {
    Err(Refusal::not_implemented("geometry::segments_intersect", "§7.2"))
}

/// TODO(M0-M1): Decompose a Manhattan polygon into non-overlapping rectangles.
pub fn decompose_rectangles(polygon: &Polygon) -> Result<Vec<Rect>> {
    Err(Refusal::not_implemented("geometry::decompose_rectangles", "§7.2"))
}

/// TODO(M0-M1): Decompose any polygon into trapezoids (for rendering and some rule checks).
pub fn decompose_trapezoids(polygon: &Polygon) -> Result<Vec<Polygon>> {
    Err(Refusal::not_implemented("geometry::decompose_trapezoids", "§7.2"))
}

/// TODO(M0-M1): Whether a point lies on the manufacturing grid.
pub fn is_on_grid(point: Point, grid: Coord) -> Result<bool> {
    Err(Refusal::not_implemented("geometry::is_on_grid", "§7.1"))
}

/// TODO(M0-M1): Snap a point to the nearest grid point; ties go away from zero.
pub fn snap_to_grid(point: Point, grid: Coord) -> Result<Point> {
    Err(Refusal::not_implemented("geometry::snap_to_grid", "§7.1"))
}

/// TODO(M0-M1): Checked addition of coordinates: overflow is a refusal, never a wrap.
pub fn checked_add(a: Point, b: Point) -> Result<Point> {
    Err(Refusal::not_implemented("geometry::checked_add", "§7.1"))
}
