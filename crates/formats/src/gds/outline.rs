//! What the points of a `BOUNDARY` enclose, without changing the enclosed area.

use std::collections::BTreeMap;
use std::mem;

use siliconcraft_geometry::{Point, Rect, segments_intersect};

use crate::{Refusal, Result};

/// The ring without repeated points and zero-width spikes. Neither bounds any area, so the same
/// region stays enclosed. Points along a straight edge are kept, and so is the first point unless
/// it is the tip of a spike. Takes linear time.
pub(super) fn cleaned(what: &'static str, points: &[Point]) -> Result<Vec<Point>> {
    let mut ring: Vec<Point> = Vec::with_capacity(points.len());
    for &point in points {
        while let [.., before, tip] = ring[..]
            && doubles_back(what, before, tip, point)?
        {
            ring.pop();
        }
        if ring.last() != Some(&point) {
            ring.push(point);
        }
    }
    // The walk above never looked across the seam between the last point and the first.
    let mut start = 0;
    while ring.len() - start >= 3 {
        let (first, second, before, last) = (ring[start], ring[start + 1], ring[ring.len() - 2], ring[ring.len() - 1]);
        if first == last || doubles_back(what, before, last, first)? {
            ring.pop();
        } else if doubles_back(what, last, first, second)? {
            start += 1;
        } else {
            break;
        }
    }
    ring.drain(..start);
    Ok(ring)
}

/// Whether the walk `before`, `tip`, `after` turns around at `tip` and retraces its own line.
fn doubles_back(what: &'static str, before: Point, tip: Point, after: Point) -> Result<bool> {
    let from_tip = |point: Point| (i128::from(point.x) - i128::from(tip.x), i128::from(point.y) - i128::from(tip.y));
    let ((ax, ay), (bx, by)) = (from_tip(before), from_tip(after));
    let product = |a: i128, b: i128| a.checked_mul(b).ok_or(Refusal::overflow(what));
    if product(ax, by)? != product(ay, bx)? {
        return Ok(false);
    }
    // The points are collinear, so the two sums of the dot product never have opposite signs.
    Ok(product(ax, bx)? > 0 || product(ay, by)? > 0)
}

/// Whether a ring that encloses an area, without repeated points, is a simple polygon: its edges meet
/// only at the vertex two neighbours share.
///
/// Neighbours need no test of their own. Where one doubles back over the other, the shorter of the two
/// ends on the longer one, and the next edge starts there. Only pairs of edges whose bounds overlap get
/// the exact test, which makes a long boundary far cheaper than testing every pair.
pub(super) fn is_simple(points: &[Point]) -> Result<bool> {
    let count = points.len();
    if count < 3 {
        return Ok(false);
    }
    let edge = |index: usize| (points[index], points[(index + 1) % count]);
    let mut by_left: Vec<usize> = (0..count).collect();
    by_left.sort_unstable_by_key(|&index| {
        let (a, b) = edge(index);
        a.x.min(b.x)
    });
    let mut open: Vec<usize> = Vec::new();
    for index in by_left {
        let (a, b) = edge(index);
        let (left, bottom, top) = (a.x.min(b.x), a.y.min(b.y), a.y.max(b.y));
        open.retain(|&other| {
            let (c, d) = edge(other);
            c.x.max(d.x) >= left
        });
        for &other in &open {
            let (c, d) = edge(other);
            let neighbours = (index + 1) % count == other || (other + 1) % count == index;
            if !neighbours && c.y.max(d.y) >= bottom && c.y.min(d.y) <= top && segments_intersect((a, b), (c, d))? {
                return Ok(false);
            }
        }
        open.push(index);
    }
    Ok(true)
}

pub(super) fn is_manhattan(points: &[Point]) -> bool {
    points.iter().zip(points.iter().cycle().skip(1)).all(|(a, b)| a.x == b.x || a.y == b.y)
}

/// The rectangles with disjoint interiors that an axis-parallel ring encloses, by increasing
/// bottom, then left. A ring may touch itself, as one does that reaches a hole along a cut line.
///
/// Returns `None` when the ring winds around some area more than once, or around different areas in
/// different directions. Fill rules disagree on what such a ring covers. The number of rectangles
/// stays below twice the number of vertical edges, since each one starts where an edge starts or ends.
pub(super) fn rectangles(points: &[Point]) -> Option<Vec<Rect>> {
    struct Edge {
        x: i64,
        low: i64,
        high: i64,
        turn: i64,
    }

    let mut edges: Vec<Edge> = points
        .iter()
        .zip(points.iter().cycle().skip(1))
        .filter(|(a, b)| a.y != b.y)
        .map(|(a, b)| Edge { x: a.x, low: a.y.min(b.y), high: a.y.max(b.y), turn: if b.y < a.y { 1 } else { -1 } })
        .collect();
    edges.sort_unstable_by_key(|edge| edge.low);
    let mut levels: Vec<i64> = edges.iter().flat_map(|edge| [edge.low, edge.high]).collect();
    levels.sort_unstable();
    levels.dedup();

    let mut waiting = edges.into_iter().peekable();
    let mut active: Vec<Edge> = Vec::new();
    let mut direction = 0;
    // Horizontal spans of the slab below, with the height each one started at.
    let mut open: BTreeMap<(i64, i64), i64> = BTreeMap::new();
    let mut found = Vec::new();
    for &level in &levels {
        active.retain(|edge| edge.high > level);
        while let Some(edge) = waiting.next_if(|edge| edge.low <= level) {
            active.push(edge);
        }
        // Mostly sorted already, which the stable sort uses.
        active.sort_by_key(|edge| edge.x);

        let below = mem::take(&mut open);
        let mut winding = 0;
        let mut left = None;
        for (index, edge) in active.iter().enumerate() {
            winding += edge.turn;
            if active.get(index + 1).is_some_and(|next| next.x == edge.x) {
                continue;
            }
            if winding == 0 {
                if let Some(left) = left.take() {
                    let span = (left, edge.x);
                    open.insert(span, below.get(&span).copied().unwrap_or(level));
                }
                continue;
            }
            if direction == 0 {
                direction = winding;
            }
            if winding != direction || winding.abs() != 1 {
                return None;
            }
            left.get_or_insert(edge.x);
        }
        for ((left, right), bottom) in below {
            if !open.contains_key(&(left, right)) {
                found.push(Rect { min: Point { x: left, y: bottom }, max: Point { x: right, y: level } });
            }
        }
    }
    found.sort_unstable_by_key(|rect| (rect.min.y, rect.min.x));
    Some(found)
}

#[cfg(test)]
mod tests;
