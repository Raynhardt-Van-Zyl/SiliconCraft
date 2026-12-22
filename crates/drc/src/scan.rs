//! One pass over the rectangles of one or two layers, from the bottom up.

use std::collections::BTreeMap;
use std::ops::Bound;

use siliconcraft_geometry::{Coord, Point, Rect};

use crate::places::{Search, Step};

/// Whether the first and the second layer cover a place.
pub(crate) type Cover = (bool, bool);

/// The cover along one horizontal line: every x where it changes, with the cover to the right of it.
/// Left of the first change and right of the last one nothing is covered.
#[derive(Debug, Default)]
pub(crate) struct Row(BTreeMap<Coord, Cover>);

impl Row {
    /// The cover just left of `x`.
    pub(crate) fn left_of(&self, x: Coord) -> Cover {
        self.0.range(..x).next_back().map(|(_, &cover)| cover).unwrap_or_default()
    }

    /// The next change to the right of `x`, with the cover behind it.
    pub(crate) fn after(&self, x: Coord) -> Option<(Coord, Cover)> {
        self.0.range((Bound::Excluded(x), Bound::Unbounded)).next().map(|(&x, &cover)| (x, cover))
    }

    /// Put a change at `x` even if the cover is the same on both sides, for [`Self::flip`].
    fn split(&mut self, x: Coord) {
        let cover = self.0.range(..=x).next_back().map(|(_, &cover)| cover).unwrap_or_default();
        self.0.entry(x).or_insert(cover);
    }

    /// Turn one layer on or off between two places, and note every change that this touches.
    fn flip(&mut self, second: bool, left: Coord, right: Coord, touched: &mut Vec<Coord>) {
        self.split(left);
        self.split(right);
        for (&x, cover) in self.0.range_mut(left..right) {
            let flag = if second { &mut cover.1 } else { &mut cover.0 };
            *flag = !*flag;
            touched.push(x);
        }
        touched.push(right);
    }
}

/// A part of a [`Row`] that a [`Find`] reports: from the change where it was asked to `right`, which may
/// be the same place. The tag tells apart parts that must not be joined.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Span {
    pub right: Coord,
    pub tag: u8,
}

/// Decides whether a span starts at a change in the row, given the cover to the right of it.
///
/// It may look at the cover next to the span and at no more than [`MAX_INSIDE`] changes inside it, and the
/// spans it finds in one row may not touch each other. [`scan`] relies on both to look only near what changed.
pub(crate) type Find<'a> = &'a dyn Fn(&Row, Coord, Cover) -> Option<Span>;

/// Most changes between the two ends of a span.
const MAX_INSIDE: usize = 2;

/// Takes the index of a [`Find`], a rectangle and the tag of its span.
pub(crate) type Emit<'a> = &'a mut dyn FnMut(&mut Search, usize, Rect, u8) -> Step;

struct Open {
    span: Span,
    bottom: Coord,
}

/// Report every span as a rectangle that is as tall as the span stays the same.
///
/// The rectangles of each layer have disjoint interiors. With `exchanged`, the pass runs with x and y
/// exchanged, so it finds vertical spans, and reports them in the original coordinates.
///
/// The pass goes up through the heights where rectangles start or end. At each one it updates the row
/// where a layer starts or ends and asks again only at those places and next to them. For n rectangles
/// on one layer that is O(n log n), however many are side by side. With two layers, every place where a
/// side of one crosses the start or end of the other costs a step more.
pub(crate) fn scan(a: &[Rect], b: &[Rect], exchanged: bool, finds: &[Find], search: &mut Search, emit: Emit) -> Step {
    let mut row = Row::default();
    let mut open: Vec<BTreeMap<Coord, Open>> = finds.iter().map(|_| BTreeMap::new()).collect();
    let (mut touched, mut anchors) = (Vec::new(), Vec::new());
    for level in sides(a, b, exchanged).chunk_by(|one, next| one.0 == next.0) {
        let Some(&(y, ..)) = level.first() else {
            continue;
        };
        touched.clear();
        for layer in level.chunk_by(|one, next| one.1 == next.1) {
            // Where an even number of rectangles start or end, the layer changes on both sides or on
            // neither. The other places bound the parts where it changes, in pairs.
            let mut ends = layer.chunk_by(|one, next| one.2 == next.2).filter(|same| same.len() % 2 == 1).filter_map(|same| same.first());
            while let Some((&(_, second, left), &(_, _, right))) = ends.next().zip(ends.next()) {
                let before = touched.len();
                row.flip(second, left, right, &mut touched);
                search.step(touched.len() - before)?;
            }
        }
        touched.sort_unstable();
        touched.dedup();
        for &x in &touched {
            if row.0.get(&x) == Some(&row.left_of(x)) {
                row.0.remove(&x);
            }
        }

        // A span depends on the changes at its ends, on those inside it and on the cover next to it. If any
        // of that changed, a touched place lies on the span.
        anchors.clear();
        for &x in &touched {
            anchors.extend(row.0.range(..=x).rev().take(MAX_INSIDE + 2).map(|(&x, _)| x));
            anchors.extend(open.iter().filter_map(|spans| spans.range(..=x).next_back()).filter(|(_, open)| x <= open.span.right).map(|(&x, _)| x));
        }
        anchors.sort_unstable();
        anchors.dedup();
        for &left in &anchors {
            let cover = row.0.get(&left).copied();
            for (index, (find, spans)) in finds.iter().zip(&mut open).enumerate() {
                let now = cover.and_then(|cover| find(&row, left, cover));
                if now == spans.get(&left).map(|open| open.span) {
                    continue;
                }
                if let Some(Open { span, bottom }) = spans.remove(&left) {
                    let rect = Rect { min: Point { x: left, y: bottom }, max: Point { x: span.right, y } };
                    emit(search, index, turned(rect, exchanged), span.tag)?;
                }
                if let Some(span) = now {
                    spans.insert(left, Open { span, bottom: y });
                }
            }
        }
    }
    Ok(())
}

/// The corners of all rectangles as (y, whether it is the second layer, x), sorted.
fn sides(a: &[Rect], b: &[Rect], exchanged: bool) -> Vec<(Coord, bool, Coord)> {
    let mut sides = Vec::with_capacity(4 * (a.len() + b.len()));
    for (second, rectangles) in [(false, a), (true, b)] {
        for &rect in rectangles {
            let Rect { min, max } = turned(rect, exchanged);
            sides.extend([(min.y, second, min.x), (min.y, second, max.x), (max.y, second, min.x), (max.y, second, max.x)]);
        }
    }
    sides.sort_unstable();
    sides
}

/// The rectangle with x and y exchanged, if `exchanged`.
fn turned(rect: Rect, exchanged: bool) -> Rect {
    let turn = |point: Point| if exchanged { Point { x: point.y, y: point.x } } else { point };
    Rect { min: turn(rect.min), max: turn(rect.max) }
}
