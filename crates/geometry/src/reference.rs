//! The implementations that merging, the booleans, [`Polygon::is_simple`] and the decompositions had
//! before they got faster ones. They look at every active crossing at every height and at every pair of
//! edges. The tests compare the results with theirs.

use std::cmp::Ordering;
use std::collections::{BTreeMap, BTreeSet};

use crate::arith::turn;
use crate::polygon::{neighbours, polygon_edges, without_repeats};
use crate::segment::segments_intersect;
use crate::spans::MAX_RECTANGLES;
use crate::{AngleClass, Coord, Point, Polygon, Rect, Refusal, Result};

mod trapezoids;

pub(crate) use trapezoids::decompose_trapezoids;

const WHAT: &str = "geometry::decompose_rectangles";

fn toggle(crossings: &mut BTreeSet<Coord>, x: Coord) {
    if !crossings.remove(&x) {
        crossings.insert(x);
    }
}

/// Output rectangles accumulated from successive horizontal slabs with sorted, disjoint spans.
struct RectangleSlabs {
    what: &'static str,
    limit: usize,
    rectangles: Vec<Rect>,
    /// The spans of the last slab from left to right, each with the index of its rectangle.
    previous: Vec<(Coord, Coord, usize)>,
}

impl RectangleSlabs {
    /// Collect at most `limit` rectangles for the operation `what`.
    fn new(what: &'static str, limit: usize) -> Self {
        Self { what, limit, rectangles: Vec::new(), previous: Vec::new() }
    }

    fn push(&mut self, bottom: Coord, top: Coord, spans: impl IntoIterator<Item = (Coord, Coord)>) -> Result<()> {
        let mut current = Vec::with_capacity(self.previous.len());
        let mut below = self.previous.iter().peekable();
        for (left, right) in spans {
            while below.next_if(|&&(start, ..)| start < left).is_some() {}
            let index = match below.peek() {
                Some(&&(start, end, index)) if (start, end) == (left, right) => {
                    self.rectangles[index].max.y = top;
                    index
                }
                _ => {
                    let index = self.rectangles.len();
                    if index >= self.limit {
                        return Err(Refusal::unsupported(self.what, format!("the result has more than the limit of {} rectangles", self.limit)));
                    }
                    self.rectangles.push(Rect { min: Point { x: left, y: bottom }, max: Point { x: right, y: top } });
                    index
                }
            };
            current.push((left, right, index));
        }
        // Keep only this slab's spans so an interval cannot bridge a gap.
        self.previous = current;
        Ok(())
    }

    fn into_rectangles(self) -> Vec<Rect> {
        self.rectangles
    }
}

pub(crate) fn decompose_rectangles(polygon: &Polygon) -> Result<Vec<Rect>> {
    if polygon.angle_class()? != AngleClass::Manhattan {
        return Err(Refusal::unsupported(WHAT, "non-Manhattan polygon edges"));
    }
    if !is_simple(polygon)? {
        return Err(Refusal::invalid(WHAT, "the polygon needs a simple boundary enclosing a nonzero area"));
    }

    // Each vertical edge changes the crossing set at both endpoints. A straight subdivision
    // contributes two changes at the same position and cancels out.
    let mut levels: BTreeMap<Coord, BTreeSet<Coord>> = BTreeMap::new();
    for (a, b) in polygon_edges(polygon) {
        if a.x == b.x && a.y != b.y {
            toggle(levels.entry(a.y).or_default(), a.x);
            toggle(levels.entry(b.y).or_default(), b.x);
        }
    }
    levels.retain(|_, changes| !changes.is_empty());
    let mut levels = levels.into_iter().peekable();
    let mut active = BTreeSet::new();
    let mut slabs = RectangleSlabs::new(WHAT, MAX_RECTANGLES);
    while let Some((bottom, changes)) = levels.next() {
        for x in changes {
            toggle(&mut active, x);
        }
        let Some(&(top, _)) = levels.peek() else {
            break;
        };

        // Within this open slab, sorted crossings alternate between entering and leaving the polygon.
        if active.len() % 2 != 0 {
            return Err(Refusal::invalid(WHAT, format!("an unpaired boundary crossing above y={bottom}")));
        }
        let mut crossings = active.iter().copied();
        slabs.push(bottom, top, std::iter::from_fn(|| crossings.next().zip(crossings.next())))?;
    }
    let rectangles = slabs.into_rectangles();
    if !active.is_empty() || rectangles.is_empty() {
        return Err(Refusal::invalid(WHAT, "the polygon needs a closed boundary enclosing a nonzero area"));
    }
    Ok(rectangles)
}

/// A horizontal interval that starts or ends at one sweep height.
struct IntervalChange {
    left: Coord,
    right: Coord,
    operand: usize,
    delta: isize,
}

/// Sweep positive-area rectangles using counts of each operand's coverage. Only coordinate
/// ordering is needed. Every y event and x crossing is grouped before making coverage decisions.
/// The sweep visits every active x crossing in each slab.
pub(crate) fn sweep(what: &'static str, limit: usize, a: &[Rect], b: &[Rect], select: impl Fn(bool, bool) -> bool) -> Result<Vec<Rect>> {
    let mut levels: BTreeMap<Coord, Vec<IntervalChange>> = BTreeMap::new();
    for (operand, rectangles) in [a, b].into_iter().enumerate() {
        for rect in rectangles {
            for (y, delta) in [(rect.min.y, 1), (rect.max.y, -1)] {
                levels.entry(y).or_default().push(IntervalChange { left: rect.min.x, right: rect.max.x, operand, delta });
            }
        }
    }

    // Each operand has at most isize::MAX rectangles. Its deltas and live counts fit in isize.
    let mut active: BTreeMap<Coord, [isize; 2]> = BTreeMap::new();
    let mut levels = levels.into_iter().peekable();
    let mut slabs = RectangleSlabs::new(what, limit);
    while let Some((bottom, changes)) = levels.next() {
        for change in changes {
            for (x, delta) in [(change.left, change.delta), (change.right, -change.delta)] {
                let deltas = active.entry(x).or_default();
                deltas[change.operand] += delta;
                if *deltas == [0, 0] {
                    active.remove(&x);
                }
            }
        }
        let Some(&(top, _)) = levels.peek() else {
            break;
        };

        let mut counts = [0, 0];
        let mut start = None;
        let spans = active.iter().filter_map(|(&x, &[left, right])| {
            counts[0] += left;
            counts[1] += right;
            if select(counts[0] > 0, counts[1] > 0) {
                start.get_or_insert(x);
                None
            } else {
                start.take().map(|left| (left, x))
            }
        });
        slabs.push(bottom, top, spans)?;
    }
    Ok(slabs.into_rectangles())
}

pub(crate) fn is_simple(polygon: &Polygon) -> Result<bool> {
    let points = without_repeats(&polygon.points);
    let n = points.len();
    if n < 3 {
        return Ok(false);
    }
    let manhattan = polygon_edges(&Polygon { points: points.clone() }).all(|(a, b)| a.x == b.x || a.y == b.y);
    // Adjacent edges share a vertex; they overlap if the path doubles back there.
    for (i, &vertex) in points.iter().enumerate() {
        let (before, after) = neighbours(&points, i);
        let direction = |point: Point| (point.x.cmp(&vertex.x), point.y.cmp(&vertex.y));
        if direction(before) == direction(after) && turn(vertex, before, after) == Ordering::Equal {
            return Ok(false);
        }
    }
    for i in 0..n {
        // Edge i and edge j are adjacent when j is the next edge, or when i is the first and j the last.
        for j in i + 2..n {
            if i == 0 && j == n - 1 {
                continue;
            }
            let a = (points[i], points[(i + 1) % n]);
            let b = (points[j], points[(j + 1) % n]);
            // An axis-aligned segment fills its bounding rectangle, so only sloped edges need more.
            let boxes_meet = Rect::from_corners(a.0, a.1).intersects(&Rect::from_corners(b.0, b.1))?;
            if boxes_meet && (manhattan || segments_intersect(a, b)?) {
                return Ok(false);
            }
        }
    }
    Ok(true)
}
