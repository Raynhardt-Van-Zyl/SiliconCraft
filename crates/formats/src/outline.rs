//! What the points of a GDSII `BOUNDARY` or of an OASIS or LEF `POLYGON` enclose, without changing the enclosed area.

use std::collections::BTreeMap;
use std::ops::Bound;

use siliconcraft_database::Geometry;
use siliconcraft_geometry::{Point, Polygon, Rect, decompose_contour};

use crate::{Refusal, Result};

/// How the shapes of a boundary differ from what the file says, with the same area.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Change {
    /// It lost repeated points or zero-width spikes.
    Cleaned,
    /// It is parallel to the axes, touches itself and became rectangles.
    Split,
    /// It has sloped edges, touches itself and became simple polygons.
    SplitSloped,
}

/// The shapes that cover what a boundary encloses: one counter-clockwise polygon that starts at the same point, or
/// several shapes if the boundary touches itself. `name` is what the format calls the boundary. A refusal does not say
/// where in the file it is. `note` hears what changes, before the work of dividing a boundary, and can refuse it.
pub(crate) fn shapes(what: &'static str, name: &str, points: &[Point], mut note: impl FnMut(Change) -> Result<()>) -> Result<Vec<Geometry>> {
    let ring = cleaned(what, points)?;
    if ring.len() != points.len() {
        note(Change::Cleaned)?;
    }
    let degenerate = || Refusal::invalid(what, format!("{name} is a degenerate or non-simple polygon"));
    let mut polygon = Polygon { points: ring };
    if polygon.is_simple()? {
        if polygon.signed_area2()? < 0 {
            polygon.points[1..].reverse();
        }
        return Ok(vec![Geometry::Polygon(polygon)]);
    }
    let pieces: Vec<_> = if is_manhattan(&polygon.points) {
        note(Change::Split)?;
        rectangles(&polygon.points).ok_or_else(degenerate)?.into_iter().map(Geometry::Rect).collect()
    } else {
        note(Change::SplitSloped)?;
        let polygons = decompose_contour(&polygon.points).map_err(|refusal| match refusal {
            Refusal::Invalid { reason, .. } => Refusal::invalid(what, format!("{name} with sloped edges: {reason}, in nanometres")),
            other => other,
        })?;
        polygons.into_iter().map(Geometry::Polygon).collect()
    };
    if pieces.is_empty() {
        return Err(degenerate());
    }
    Ok(pieces)
}

/// The ring without repeated points and zero-width spikes. Neither bounds any area, so the same
/// region stays enclosed. Points along a straight edge are kept, and so is the first point unless
/// it is the tip of a spike. Takes linear time.
pub(crate) fn cleaned(what: &'static str, points: &[Point]) -> Result<Vec<Point>> {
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

pub(crate) fn is_manhattan(points: &[Point]) -> bool {
    points.iter().zip(points.iter().cycle().skip(1)).all(|(a, b)| a.x == b.x || a.y == b.y)
}

/// The rectangles with disjoint interiors that an axis-parallel ring encloses, by increasing
/// bottom, then left. A ring may touch itself, as one does that reaches a hole along a cut line.
///
/// Returns `None` when the ring winds around some area more than once, or around different areas in
/// different directions. Fill rules disagree on what such a ring covers. The number of rectangles
/// stays below twice the number of vertical edges, since each one starts where an edge starts or ends.
///
/// For n points this takes O(n log n) time, however many edges are beside each other.
pub(crate) fn rectangles(points: &[Point]) -> Option<Vec<Rect>> {
    sweep(points, &mut 0)
}

/// Goes up through the ring and looks only at the vertical edges that start or end at each level. The other
/// edges can be thousands, at thousands of levels. `looks` counts the ends of edges that it looks at.
fn sweep(points: &[Point], looks: &mut usize) -> Option<Vec<Rect>> {
    // Where an edge starts or ends, and by how much that changes the winding number to the right of it.
    let mut ends: Vec<(i64, i64, i64)> = Vec::with_capacity(2 * points.len());
    for (a, b) in points.iter().zip(points.iter().cycle().skip(1)).filter(|(a, b)| a.y != b.y) {
        ends.extend([(a.y, a.x, -1), (b.y, b.x, 1)]);
    }
    ends.sort_unstable();

    // By how much the winding number changes at each x between this level and the next. Zeros are left out.
    let mut borders: BTreeMap<i64, i64> = BTreeMap::new();
    let mut direction = None;
    // The covered spans by their left end, with their right end and the height that they started at.
    let mut open: BTreeMap<i64, (i64, i64)> = BTreeMap::new();
    let mut found = Vec::new();
    for ends in ends.chunk_by(|a, b| a.0 == b.0) {
        let level = ends[0].0;
        *looks += ends.len();
        let changed: Vec<(i64, i64)> =
            ends.chunk_by(|a, b| a.1 == b.1).map(|here| (here[0].1, here.iter().map(|end| end.2).sum())).filter(|&(_, change)| change != 0).collect();
        for &(x, change) in &changed {
            let turn = borders.entry(x).or_default();
            *turn += change;
            if *turn == 0 {
                borders.remove(&x);
            }
            // A span ends if something changes in it or at its ends. All others go on.
            let span = open.range(..=x).next_back().map(|(&left, &(right, bottom))| (left, right, bottom));
            if let Some((left, right, bottom)) = span.filter(|&(_, right, _)| x <= right) {
                open.remove(&left);
                found.push(Rect { min: Point { x: left, y: bottom }, max: Point { x: right, y: level } });
            }
        }
        let Some((_, &first)) = borders.first_key_value() else {
            continue;
        };
        // Covered once and in one direction: the changes are 1 and -1 in turn, and start with the same one at
        // every level. What did not change was checked at an earlier level.
        let start = *direction.get_or_insert(first);
        if first != start {
            return None;
        }
        for &(x, _) in &changed {
            let before = borders.range(..x).next_back().map(|(&x, &turn)| (x, turn));
            let here = borders.get(&x).map(|&turn| (x, turn));
            let after = borders.range((Bound::Excluded(x), Bound::Unbounded)).next().map(|(&x, &turn)| (x, turn));
            let near: Vec<_> = [before, here, after].into_iter().flatten().collect();
            if near.iter().any(|(_, turn)| turn.abs() != 1) || near.windows(2).any(|pair| pair[0].1 == pair[1].1) {
                return None;
            }
            if let Some(pair) = near.windows(2).find(|pair| pair[0].1 == start) {
                open.insert(pair[0].0, (pair[1].0, level));
            }
        }
    }
    found.sort_unstable_by_key(|rect| (rect.min.y, rect.min.x));
    Some(found)
}

#[cfg(test)]
mod tests;
