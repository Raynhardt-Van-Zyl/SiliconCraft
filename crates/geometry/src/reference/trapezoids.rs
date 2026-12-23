//! The decomposition into trapezoids that looks at every pair of active edges in every slab.

use std::cmp::Ordering;
use std::collections::BTreeMap;

use crate::arith::turn;
use crate::polygon::{polygon_edges, simple_corners};
use crate::{Coord, Point, Polygon, Refusal, Result};

const WHAT: &str = "geometry::decompose_trapezoids";

/// A polygon edge that is not horizontal, directed upwards.
struct Rising {
    bottom: Point,
    top: Point,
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
struct Piece {
    left: usize,
    right: usize,
    bottom: Coord,
    top: Coord,
}

pub(crate) fn decompose_trapezoids(polygon: &Polygon) -> Result<Vec<Polygon>> {
    let corners = simple_corners(WHAT, polygon)?;
    let mut edges = Vec::new();
    let mut levels: BTreeMap<Coord, Vec<usize>> = BTreeMap::new();
    for (a, b) in polygon_edges(&corners) {
        let (bottom, top) = match a.y.cmp(&b.y) {
            Ordering::Less => (a, b),
            Ordering::Greater => (b, a),
            Ordering::Equal => continue,
        };
        levels.entry(bottom.y).or_default().push(edges.len());
        levels.entry(top.y).or_default();
        edges.push(Rising { bottom, top });
    }

    let mut levels = levels.into_iter().peekable();
    // The edges crossing the current slab from left to right, and the pieces it holds by edge pair.
    let mut active: Vec<usize> = Vec::new();
    let mut previous: BTreeMap<(usize, usize), usize> = BTreeMap::new();
    let mut pieces: Vec<Piece> = Vec::new();
    while let Some((bottom, starting)) = levels.next() {
        active.retain(|&edge| edges[edge].top.y != bottom);
        for edge in starting {
            let position = active.partition_point(|&other| edges[other].is_left_of(&edges[edge]));
            active.insert(position, edge);
        }
        let Some(&(top, _)) = levels.peek() else {
            break;
        };

        // The active edges alternate between entering and leaving the polygon. A corner on the line
        // between two edges puts other edges between them, so a pair that stays has no cut.
        let (pairs, unpaired) = active.as_chunks::<2>();
        if !unpaired.is_empty() {
            return Err(Refusal::invalid(WHAT, format!("an unpaired boundary crossing above y={bottom}")));
        }
        let mut current = BTreeMap::new();
        for &[left, right] in pairs {
            let index = previous.get(&(left, right)).copied().unwrap_or(pieces.len());
            match pieces.get_mut(index) {
                Some(piece) => piece.top = top,
                None => pieces.push(Piece { left, right, bottom, top }),
            }
            current.insert((left, right), index);
        }
        previous = current;
    }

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
