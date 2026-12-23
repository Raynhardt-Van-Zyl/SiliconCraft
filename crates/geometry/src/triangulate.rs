//! Exact triangulation for rendering (DESIGN_SPEC.md §7.2).

use std::cmp::Ordering;

use crate::arith::turn;
use crate::polygon::simple_corners;
use crate::{Point, Polygon, Refusal, Result};

#[cfg(test)]
mod tests;

const WHAT: &str = "geometry::triangulate";

/// Split a simple polygon with edges at any angle into triangles that cover it exactly.
///
/// Every triangle is counter-clockwise, has a nonzero area, and uses the polygon's own vertices, so
/// nothing is rounded. Repeated points and vertices on a straight edge are left out, and a polygon
/// with n corners left gives n - 2 triangles. Their interiors are disjoint, and two triangles that
/// touch along a line share that whole edge: no vertex lies partway along another triangle's edge.
/// Winding and the starting vertex change nothing. A boundary that is not simple is invalid.
///
/// Every decision is the sign of an exact 128-bit comparison, so the full coordinate range works.
///
/// The time is up to O(n²) for n vertices, because the ear clipping compares each candidate ear with
/// the vertices that turn inwards: about half a minute for a comb of 100,000 corners. The boundary check
/// before it is fast ([`Polygon::is_simple`]). The memory is O(n).
pub fn triangulate(polygon: &Polygon) -> Result<Vec<[Point; 3]>> {
    let corners = simple_corners(WHAT, polygon)?.points;
    let n = corners.len();
    let mut outline = Outline {
        previous: (0..n).map(|i| (i + n - 1) % n).collect(),
        next: (0..n).map(|i| (i + 1) % n).collect(),
        points: corners,
        blocking: Vec::new(),
    };
    outline.blocking = (0..n).filter(|&vertex| !outline.is_convex(vertex)).collect();

    // Clipping an ear only changes whether its two neighbours are ears, so a vertex is tried once at
    // the start and once more whenever a neighbour goes.
    let mut candidates: Vec<usize> = (0..n).rev().collect();
    let mut clipped = vec![false; n];
    let mut triangles = Vec::with_capacity(n.saturating_sub(2));
    while triangles.len() + 2 < n {
        // Every simple polygon has an ear, so the candidates can't run out before the triangles do.
        let Some(vertex) = candidates.pop() else {
            return Err(Refusal::invalid(WHAT, "no part of the boundary can be cut off as a triangle"));
        };
        if clipped[vertex] || !outline.is_ear(vertex) {
            continue;
        }
        let (before, after) = outline.clip(vertex);
        clipped[vertex] = true;
        triangles.push([before, vertex, after].map(|i| outline.points[i]));
        candidates.extend([before, after]);
    }
    Ok(triangles)
}

/// The part of the boundary that is not cut off yet, as a ring of vertex indices.
struct Outline {
    points: Vec<Point>,
    previous: Vec<usize>,
    next: Vec<usize>,
    /// The vertices with an interior angle of 180 degrees or more. Clipping only narrows angles, so
    /// vertices leave this list and never join it.
    blocking: Vec<usize>,
}

impl Outline {
    fn is_convex(&self, vertex: usize) -> bool {
        let [before, at, after] = [self.previous[vertex], vertex, self.next[vertex]].map(|i| self.points[i]);
        turn(before, at, after) == Ordering::Greater
    }

    /// Whether the triangle at a convex vertex holds no other vertex, inside or on its edges.
    ///
    /// Only blocking vertices need a look. If the triangle holds any vertex, take the one farthest
    /// from the edge opposite the tip. The boundary can't cross the two sides at the tip, so both edges
    /// of that vertex lead away from the tip or level with it, and its interior angle on the tip's
    /// side is at least 180 degrees.
    fn is_ear(&self, vertex: usize) -> bool {
        let (before, after) = (self.previous[vertex], self.next[vertex]);
        let [a, b, c] = [before, vertex, after].map(|i| self.points[i]);
        let holds = |p: Point| turn(a, b, p) != Ordering::Less && turn(b, c, p) != Ordering::Less && turn(c, a, p) != Ordering::Less;
        self.is_convex(vertex) && !self.blocking.iter().any(|&other| other != before && other != after && holds(self.points[other]))
    }

    /// Take an ear off the boundary and return its two neighbours.
    fn clip(&mut self, vertex: usize) -> (usize, usize) {
        let (before, after) = (self.previous[vertex], self.next[vertex]);
        self.next[before] = after;
        self.previous[after] = before;
        for neighbour in [before, after] {
            if self.is_convex(neighbour) {
                self.blocking.retain(|&other| other != neighbour);
            }
        }
        (before, after)
    }
}
