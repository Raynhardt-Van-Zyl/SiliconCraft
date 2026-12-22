//! Passes over the rectangles or the sides of one or two layers, from the bottom up.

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

/// The span between two places, if they are less than `min` apart.
pub(crate) fn near(left: Coord, right: Coord, min: Coord) -> Option<Span> {
    (i128::from(right) - i128::from(left) < i128::from(min)).then_some(Span { right, tag: 0 })
}

/// Decides whether a span starts at a change in the row, given the cover to the right of it.
///
/// It may look at the cover next to the span and at no more than [`MAX_INSIDE`] changes inside it, and the
/// spans it finds in one row may not touch each other. [`scan`] relies on both to look only near what changed.
pub(crate) type Find<'a> = &'a dyn Fn(&Row, Coord, Cover) -> Option<Span>;

/// Most changes between the two ends of a span.
const MAX_INSIDE: usize = 1;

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
                if let Some((rect, tag)) = change(spans, left, now, y) {
                    emit(search, index, turned(rect, exchanged), tag)?;
                }
            }
        }
    }
    Ok(())
}

/// Note which span starts at `left` from the height `y` up. Returns the one that ends there, if it was another.
fn change(spans: &mut BTreeMap<Coord, Open>, left: Coord, now: Option<Span>, y: Coord) -> Option<(Rect, u8)> {
    if now == spans.get(&left).map(|open| open.span) {
        return None;
    }
    let before = match now {
        Some(span) => spans.insert(left, Open { span, bottom: y }),
        None => spans.remove(&left),
    };
    before.map(|Open { span, bottom }| (Rect { min: Point { x: left, y: bottom }, max: Point { x: span.right, y } }, span.tag))
}

/// Report every gap shorter than `min` from a side in `from` to the next side in `to` on its right, as a rectangle
/// that is as tall as the gap stays the same. If another side of `from` lies between the two, or at the same place as
/// the second, that one is nearer and has a gap of its own.
///
/// A side is a rectangle without width, and no two in one list overlap. With `exchanged`, a side has no height and the
/// gaps go up. Only sides are in the row, so for n of them this is O(n log n), however often their layers cross.
pub(crate) fn scan_sides(
    from: &[Rect],
    to: &[Rect],
    exchanged: bool,
    min: Coord,
    search: &mut Search,
    emit: &mut dyn FnMut(&mut Search, Rect) -> Step,
) -> Step {
    let mut ends = Vec::with_capacity(2 * (from.len() + to.len()));
    for (is_to, sides) in [(false, from), (true, to)] {
        for &side in sides {
            let Rect { min, max } = turned(side, exchanged);
            ends.extend([(min.y, min.x, is_to), (max.y, min.x, is_to)]);
        }
    }
    ends.sort_unstable();
    // Whether a side of `from` and one of `to` is at a place.
    let mut row: BTreeMap<Coord, Cover> = BTreeMap::new();
    let mut open = BTreeMap::new();
    let mut anchors = Vec::new();
    for level in ends.chunk_by(|one, next| one.0 == next.0) {
        let Some(&(y, ..)) = level.first() else {
            continue;
        };
        search.step(level.len())?;
        for &(_, x, is_to) in level {
            let sides = row.entry(x).or_default();
            let flag = if is_to { &mut sides.1 } else { &mut sides.0 };
            *flag = !*flag;
            if *sides == Cover::default() {
                row.remove(&x);
            }
        }
        // A gap depends on the sides at its two ends and on nothing else, so it changes only if one of them did, or
        // if there is a new side inside it.
        anchors.clear();
        for &(_, x, _) in level {
            anchors.extend([x].into_iter().chain(row.range(..x).next_back().map(|(&x, _)| x)));
        }
        anchors.sort_unstable();
        anchors.dedup();
        for &left in &anchors {
            let now = gap(&row, left).and_then(|right| near(left, right, min));
            if let Some((rect, _)) = change(&mut open, left, now, y) {
                emit(search, turned(rect, exchanged))?;
            }
        }
    }
    Ok(())
}

/// The side of the second kind that faces the side of the first kind at `left`.
fn gap(row: &BTreeMap<Coord, Cover>, left: Coord) -> Option<Coord> {
    match row.get(&left)? {
        (false, _) => None,
        (true, true) => Some(left),
        (true, false) => {
            let (&right, &sides) = row.range((Bound::Excluded(left), Bound::Unbounded)).next()?;
            (sides == (false, true)).then_some(right)
        }
    }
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
