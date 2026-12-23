//! Whether a closed boundary touches itself.

use std::cmp::Ordering;

use crate::arith::turn;
use crate::effort::look;
use crate::line::Line;
use crate::segment::segments_intersect;
use crate::{Point, Rect, Result};

/// Up to this many corners, comparing every pair of edges is faster than the sweep.
const FEW: usize = 16;

/// Whether two edges that are not neighbours share a point. The boundary has at least three vertices,
/// no vertex equal to the next one, and no edge that doubles back over its neighbour.
pub(super) fn touches_itself(points: &[Point]) -> Result<bool> {
    if points.len() <= FEW { any_pair_meets(points) } else { sweep(points) }
}

fn edge(points: &[Point], index: usize) -> (Point, Point) {
    (points[index], points[if index + 1 == points.len() { 0 } else { index + 1 }])
}

fn edges_meet(points: &[Point], first: usize, second: usize) -> Result<bool> {
    look();
    let (a, b) = (edge(points, first), edge(points, second));
    Ok(Rect::from_corners(a.0, a.1).intersects(&Rect::from_corners(b.0, b.1))? && segments_intersect(a, b)?)
}

fn are_neighbours(points: &[Point], first: usize, second: usize) -> bool {
    let apart = first.abs_diff(second);
    apart == 1 || apart == points.len() - 1
}

fn any_pair_meets(points: &[Point]) -> Result<bool> {
    for first in 0..points.len() {
        for second in first + 2..points.len() {
            if !are_neighbours(points, first, second) && edges_meet(points, first, second)? {
                return Ok(true);
            }
        }
    }
    Ok(false)
}

/// A line sweeps over the vertices by increasing y, and from left to right along one height. That is
/// the order of a line tilted by less than any two vertices can tell, so to the sweep no edge is level
/// and no two vertices are at one height. Tilting the plane changes neither what meets what nor which
/// way three points turn.
///
/// The line keeps the edges that it crosses in order, and compares two of them when they become
/// neighbours on it. That finds a contact if there is one. Take the first point p in sweep order that
/// two edges share without being neighbours on the boundary. Below p the order is right, and the edges
/// that reach p from below are side by side on the line just before p.
///
/// - If they are not just one edge, or two that end at p where the boundary joins them, two that are
///   side by side are not neighbours on the boundary. Those have been compared.
/// - Otherwise another edge starts at p. If its vertex is the only one at p, it lies inside the one edge
///   that reaches p. The search for its place finds that edge, and a new one is compared with it.
/// - If there are more vertices at p, they come one after the other.
///
/// In a boundary without contacts, the edges that end at a vertex are found where the vertex is, and two
/// of them side by side. So anything else is a contact as well.
fn sweep(points: &[Point]) -> Result<bool> {
    let count = points.len();
    let height = |point: Point| (point.y, point.x);
    let mut order: Vec<(Point, usize)> = points.iter().enumerate().map(|(index, &point)| (point, index)).collect();
    order.sort_unstable_by_key(|&(point, _)| height(point));
    if order.windows(2).any(|pair| pair[0].0 == pair[1].0) {
        return Ok(true);
    }

    let side = |edge_index: usize, point: Point| {
        let (a, b) = edge(points, edge_index);
        // The edge spans the height of the point, so only a point within its width needs a product.
        if point.x < a.x.min(b.x) {
            Ordering::Less
        } else if point.x > a.x.max(b.x) {
            Ordering::Greater
        } else if height(a) < height(b) {
            turn(a, point, b)
        } else {
            turn(b, point, a)
        }
    };
    let meet = |first: Option<usize>, second: Option<usize>| match (first, second) {
        (Some(first), Some(second)) if !are_neighbours(points, first, second) => edges_meet(points, first, second),
        _ => Ok(false),
    };

    let mut line = Line::new(count);
    for (point, index) in order {
        // The edges at this vertex, and whether each goes on above it.
        let (before, after) = (if index == 0 { count - 1 } else { index - 1 }, index);
        let previous = points[before];
        let (_, next) = edge(points, after);
        let place = line.find(|other| side(other, point) == Ordering::Greater);
        let found = line.at(place);
        let left = line.before(place);
        match (height(previous) > height(point), height(next) > height(point)) {
            (true, true) => {
                // If the vertex lies on an edge, that is the one found, and the comparison sees it.
                let new = if turn(point, previous, next) == Ordering::Less { [before, after] } else { [after, before] };
                line.insert(place, new);
                if meet(left, Some(new[0]))? || meet(Some(new[1]), found)? {
                    return Ok(true);
                }
            }
            (false, false) => {
                let right = line.next(place);
                let pair = (found, line.at(right));
                if pair != (Some(before), Some(after)) && pair != (Some(after), Some(before)) {
                    return Ok(true);
                }
                if meet(left, line.at(line.next(right)))? {
                    return Ok(true);
                }
                line.remove(right);
                line.remove(place);
            }
            (goes_back, _) => {
                let (old, new) = if goes_back { (after, before) } else { (before, after) };
                if found != Some(old) {
                    return Ok(true);
                }
                line.replace(place, new);
                if meet(left, Some(new))? || meet(Some(new), line.at(line.next(place)))? {
                    return Ok(true);
                }
            }
        }
    }
    Ok(false)
}

#[cfg(test)]
mod tests;
