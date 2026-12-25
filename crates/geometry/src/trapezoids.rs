//! Exact trapezoid decomposition of sloped polygons (DESIGN_SPEC.md §7.2).

use std::cmp::Ordering;

use crate::arith::turn;
use crate::line::Line;
use crate::polygon::{polygon_edges, simple_corners};
use crate::{Coord, Point, Polygon, Refusal, Result};

#[cfg(test)]
mod tests;

const WHAT: &str = "geometry::decompose_trapezoids";

/// A polygon edge that is not horizontal, directed upwards.
pub(crate) struct Rising {
    pub(crate) bottom: Point,
    pub(crate) top: Point,
    /// Whether the polygon is on its right.
    enters: bool,
}

impl Rising {
    /// Whether this edge runs left of `other` just above the bottom of `other`. This edge reaches
    /// above that height, and simple polygon edges meet only at a shared vertex.
    fn is_left_of(&self, other: &Rising) -> bool {
        match turn(self.bottom, self.top, other.bottom) {
            Ordering::Equal => turn(self.bottom, self.top, other.top) == Ordering::Less,
            side => side == Ordering::Less,
        }
    }

    /// Whether this edge runs left of a point at a height within its extent.
    fn passes_left_of(&self, point: Point) -> bool {
        turn(self.bottom, self.top, point) == Ordering::Less
    }

    /// The point where this edge crosses `y`, a height within its extent.
    fn at(&self, y: Coord) -> Result<Point> {
        let run = u128::from(self.bottom.x.abs_diff(self.top.x));
        let rise = u128::from(self.bottom.y.abs_diff(self.top.y));
        // Both factors fit u64, so the product is exact, and the quotient is at most `run`.
        let scaled = run * u128::from(self.bottom.y.abs_diff(y));
        if !scaled.is_multiple_of(rise) {
            let (from, to) = (self.bottom, self.top);
            return Err(Refusal::unsupported(
                WHAT,
                format!(
                    "the horizontal cut at y={y} crosses the edge from ({}, {}) to ({}, {}) between whole nanometres",
                    from.x, from.y, to.x, to.y
                ),
            ));
        }
        let offset = u64::try_from(scaled / rise).map_err(|_| Refusal::overflow(WHAT))?;
        let x = if self.top.x < self.bottom.x { self.bottom.x.checked_sub_unsigned(offset) } else { self.bottom.x.checked_add_unsigned(offset) };
        Ok(Point { x: x.ok_or(Refusal::overflow(WHAT))?, y })
    }
}

/// The area between two edges that stay neighbours from one height to another.
pub(crate) struct Piece {
    pub(crate) left: usize,
    pub(crate) right: usize,
    pub(crate) bottom: Coord,
    pub(crate) top: Coord,
}

/// Decompose a simple polygon into trapezoids and triangles with disjoint interiors that cover it
/// exactly. Every part has a horizontal bottom and a horizontal top, one of which is a single point
/// in a triangle. Parts are counter-clockwise from their lowest, then leftmost vertex, and ordered by
/// increasing bottom, then left. Winding, repeated points and collinear vertices change nothing.
///
/// The cuts are the horizontal lines from each corner through the inside of the polygon to the first
/// edge on that side, so an edge is not cut at the heights of corners that lie beyond another edge.
/// The polygon is refused as unsupported exactly when one of those cuts meets a sloped edge at an x
/// that is not a whole number of nanometres. The cut is never rounded. Manhattan and 45-degree
/// polygons are always accepted, over the full coordinate range. A boundary that is not simple is
/// invalid.
///
/// For n vertices this takes O(n log n) comparisons and gives O(n) parts. Like the boundary check
/// ([`Polygon::is_simple`]), it also moves up to O(√n) numbers in memory for each vertex.
pub fn decompose_trapezoids(polygon: &Polygon) -> Result<Vec<Polygon>> {
    let (edges, pieces) = sweep(WHAT, &simple_corners(WHAT, polygon)?)?;
    pieces
        .into_iter()
        .map(|Piece { left, right, bottom, top }| {
            let (left, right) = (&edges[left], &edges[right]);
            let mut points = vec![left.at(bottom)?, right.at(bottom)?, right.at(top)?, left.at(top)?];
            points.dedup();
            Ok(Polygon { points })
        })
        .collect()
}

/// The edges of a simple polygon that are not horizontal, and the areas between them that cover it. They are ordered by
/// increasing bottom, then from left to right. The corners go around counter-clockwise, and none lies on a straight side.
pub(crate) fn sweep(what: &'static str, corners: &Polygon) -> Result<(Vec<Rising>, Vec<Piece>)> {
    let mut edges = Vec::new();
    // The ends of the edges by height, then from left to right, and whether the edge starts there.
    let mut ends: Vec<(Point, bool, usize)> = Vec::new();
    for (a, b) in polygon_edges(corners) {
        // Going around counter-clockwise, the inside is on the left.
        let (bottom, top, enters) = match a.y.cmp(&b.y) {
            Ordering::Less => (a, b, false),
            Ordering::Greater => (b, a, true),
            Ordering::Equal => continue,
        };
        ends.extend([(bottom, true, edges.len()), (top, false, edges.len())]);
        edges.push(Rising { bottom, top, enters });
    }
    ends.sort_unstable_by_key(|&(point, starts, edge)| (point.y, point.x, starts, edge));

    // The edges crossing the current slab, which alternate between entering and leaving the polygon.
    let mut line = Line::new(edges.len());
    let mut pieces: Vec<Piece> = Vec::new();
    // The piece on the right of each entering edge.
    let mut open: Vec<Option<usize>> = vec![None; edges.len()];
    for level in ends.chunk_by(|a, b| a.0.y == b.0.y) {
        let y = level[0].0.y;
        for &(point, _, edge) in level.iter().filter(|end| !end.1) {
            // Of two edges that end at one corner, the left one goes first.
            line.remove(line.find(|other| edges[other].passes_left_of(point)));
            if let Some(piece) = open[edge].take() {
                pieces[piece].top = y;
            }
        }
        for &(.., edge) in level.iter().filter(|end| end.1) {
            line.insert(line.find(|other| edges[other].is_left_of(&edges[edge])), [edge]);
        }

        // A corner on the line between two edges puts other edges between them, so a pair that stays
        // has no cut, and only the neighbours of a corner can have another partner than before.
        for &(point, ..) in level {
            let mut place = line.find(|other| edges[other].passes_left_of(point));
            let mut left = line.before(place);
            loop {
                let right = line.at(place);
                if let Some(left) = left.filter(|&left| edges[left].enters) {
                    let right = right.ok_or_else(|| Refusal::invalid(what, format!("an unpaired boundary crossing above y={y}")))?;
                    if open[left].is_none_or(|piece| pieces[piece].right != right) {
                        if let Some(piece) = open[left].replace(pieces.len()) {
                            pieces[piece].top = y;
                        }
                        pieces.push(Piece { left, right, bottom: y, top: y });
                    }
                }
                // The edges that start at the corner come first.
                left = right.filter(|&right| edges[right].bottom == point);
                if left.is_none() {
                    break;
                }
                place = line.next(place);
            }
        }
    }
    Ok((edges, pieces))
}
