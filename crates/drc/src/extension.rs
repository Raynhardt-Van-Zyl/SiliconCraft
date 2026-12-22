//! Extension: how far one layer goes on past another that it crosses, such as a gate past active.
//!
//! Three kinds of findings:
//!
//! - **Straight.** A side of `over` counts where `layer` covers the area just inside it. From there
//!   `layer` has to go on for at least the limit. Another `over` shape on the way changes nothing.
//! - **Diagonal.** The same from a corner of `over` that `layer` covers on all sides, to the nearest
//!   notch in `layer`.
//! - **Incomplete crossing.** `layer` ends on `over`, whatever the limit.

use siliconcraft_geometry::{Coord, Rect, Region};

use crate::facing::{BESIDE, Mirror, Solids, UPPER_RIGHT, across, bounds, find_corners, near, quadrants, refuse_negative, uncovered};
use crate::places::{Fault, Findings, Groups, MAX_MARKERS, Search, Step};
use crate::scan::{Cover, Find, Row, Span, scan};
use crate::{Refusal, Result};

#[cfg(test)]
mod tests;

/// Most rectangles that the shared area of the two layers and the rest of `over` may have together.
const MAX_OVERLAPS: usize = 1 << 20;

/// Places where `layer` extends past `over` by less than `min`, which must not be negative, and places
/// where it ends on `over` instead of crossing it.
///
/// Only the side of `over` nearest to an end of `layer` is reported. Sides of `layer` that run across
/// `over` are not measured, and nothing is checked where the two layers share no area. A bend or a step
/// of `layer` on `over` is a complete crossing if every arm leaves `over`. A turn back, like a U or a
/// ring, is reported as an end even then.
pub fn check_extension(layer: &Region, over: &Region, min: Coord) -> Result<Findings> {
    extension(layer, over, min, MAX_MARKERS)
}

pub(crate) fn extension(layer: &Region, over: &Region, min: Coord, cap: usize) -> Result<Findings> {
    const WHAT: &str = "drc::check_extension";
    refuse_negative(WHAT, "extension", min)?;
    Search::run(WHAT, cap, &[layer, over], |search| find_extension(layer.rectangles(), over.rectangles(), min, search))
}

pub(crate) fn find_extension(layer: &[Rect], over: &[Rect], min: Coord, search: &mut Search) -> Step {
    let past_right = |row: &Row, left: Coord, cover: Cover| past_right(row, left, cover, min);
    let past_left = |row: &Row, left: Coord, cover: Cover| past_left(row, left, cover, min);
    let mut crossings = Crossings::default();
    // The shared area and the rest of `over` only matter for the incomplete crossings, so one pass is
    // enough for them.
    let finds: [Find; 4] = [&past_right, &past_left, &shared, &bare];
    scan(layer, over, false, &finds, search, &mut |search, index, rect, tag| match index {
        0 | 1 => search.found(across(rect, false), rect),
        2 => crossings.add(search.what(), Some(tag), rect),
        _ => crossings.add(search.what(), None, rect),
    })?;
    for piece in crossings.incomplete() {
        search.found(Fault::Ends, piece)?;
    }
    if min == 0 {
        return Ok(());
    }
    scan(layer, over, true, &finds[..2], search, &mut |search, _, strip, _| search.found(across(strip, true), strip))?;

    let Some(frame) = bounds(&[layer, over]).filter(|_| !layer.is_empty()) else {
        return Ok(());
    };
    let outside = uncovered(layer, frame, search)?;
    let notches = Solids::new(&[(&outside, true)]);
    let mut shapes = Solids::new(&[(over, false)]);
    find_corners(over, notches, &Mirror::ALL, true, min, search, |search, mirror, corner, at_notch| {
        // `layer` covers the quadrants around the corner. It is a corner of `over` alone if no `over`
        // shape covers the other three, except under a notch that starts right there.
        let around = shapes.near(Rect { min: corner, max: corner }, mirror, search)?.fold(0, |all, (shape, _)| all | quadrants(&shape, corner));
        Ok(around & BESIDE == 0 && (at_notch || around & UPPER_RIGHT == 0))
    })
}

const BOTH: Cover = (true, true);
const LAYER_ONLY: Cover = (true, false);
const OVER_ONLY: Cover = (false, true);

/// The part of `layer` from a right side of `over` to the right end of `layer`, if it is too short.
fn past_right(row: &Row, side: Coord, cover: Cover, min: Coord) -> Option<Span> {
    if row.left_of(side) != BOTH || cover.1 {
        return None;
    }
    if cover != LAYER_ONLY {
        return near(side, side, min);
    }
    let (end, behind) = row.after(side)?;
    if behind != BOTH {
        return near(side, end, min);
    }
    // `layer` runs onto another `over` shape. Unless it ends there, a side of that shape is nearer.
    row.after(end).filter(|&(_, behind)| behind == OVER_ONLY).and_then(|(end, _)| near(side, end, min))
}

/// The part of `layer` from its left end to the nearest left side of `over`, if it is too short.
fn past_left(row: &Row, end: Coord, cover: Cover, min: Coord) -> Option<Span> {
    let before = row.left_of(end);
    if before.0 || !cover.0 {
        return None;
    }
    if cover == LAYER_ONLY {
        return row.after(end).filter(|&(_, behind)| behind == BOTH).and_then(|(side, _)| near(end, side, min));
    }
    if before != OVER_ONLY {
        return near(end, end, min);
    }
    // `layer` ends on an `over` shape. The next one counts if `layer` reaches it.
    let (gap, _) = row.after(end).filter(|&(_, behind)| behind == LAYER_ONLY)?;
    row.after(gap).filter(|&(_, behind)| behind == BOTH).and_then(|(side, _)| near(end, side, min))
}

/// Tags of shared area: `over` goes on past the left or the right side.
const ON_LEFT: u8 = 1;
const ON_RIGHT: u8 = 2;

fn shared(row: &Row, left: Coord, cover: Cover) -> Option<Span> {
    if cover != BOTH {
        return None;
    }
    let (right, behind) = row.after(left)?;
    let tag = if row.left_of(left).1 { ON_LEFT } else { 0 } | if behind.1 { ON_RIGHT } else { 0 };
    Some(Span { right, tag })
}

/// `over` without `layer` on it.
fn bare(row: &Row, left: Coord, cover: Cover) -> Option<Span> {
    (cover == OVER_ONLY).then(|| row.after(left)).flatten().map(|(right, _)| Span { right, tag: 0 })
}

/// The area that the two layers share, and where `over` goes on around it.
///
/// An island of shared area is crossed completely if its corners say so. Only corners count that have
/// `over` across both of their edges, because there `layer` itself turns. The island is incomplete if
///
/// - one edge has convex counted corners at both ends and `over` across all of it: a stub, an end of
///   `layer`, or a turn back like a U. The boundary near such an edge looks the same for all three, so none
///   of them passes, or
/// - one of its boundaries has more convex than concave counted corners: `layer` has a free corner on
///   `over` that no bend explains. Every boundary is judged on its own, because the four concave corners
///   of a hole in `layer` would hide a free corner on another boundary.
///
/// To follow a boundary, the sides of the pieces are the steps. Going around with the shared area on the
/// left, a right side leads up and a left side leads down. Between two of them the boundary runs along
/// the top or the bottom of a piece. Where two pieces only touch at a point, it stays with its own piece.
#[derive(Default)]
struct Crossings {
    /// Maximal horizontal spans of shared area, split where `over` starts or stops beside them.
    pieces: Vec<(Rect, u8)>,
    /// Maximal horizontal spans of `over` without `layer`.
    bare: Vec<Rect>,
}

impl Crossings {
    fn add(&mut self, what: &'static str, shared: Option<u8>, rect: Rect) -> Step {
        if self.pieces.len() + self.bare.len() == MAX_OVERLAPS {
            let reason = format!("where the two layers cross, there are more pieces than the limit of {MAX_OVERLAPS}");
            return Err(Refusal::unsupported(what, reason).into());
        }
        match shared {
            Some(tag) => self.pieces.push((rect, tag)),
            None => self.bare.push(rect),
        }
        Ok(())
    }

    /// The islands of shared area where `layer` ends on `over`, as rectangles from the bottom up.
    fn incomplete(self) -> Vec<Rect> {
        let count = self.pieces.len();
        let outline = Outline::new(self);
        let mut islands = Groups::new(count);
        let mut failed = Vec::new();
        let mut seen = vec![false; 2 * count];
        // The sides along one boundary, with whether `over` lies across them and the edge that follows.
        let mut sides: Vec<(bool, Option<Run>)> = Vec::new();
        for first in 0..2 * count {
            sides.clear();
            let mut side = first;
            while !seen[side] {
                seen[side] = true;
                // The two sides of a piece join the boundary around an island and those of its holes.
                islands.join(first / 2, side / 2);
                let next = outline.next(side);
                sides.push((outline.on_over(side), next.run));
                side = next.side;
            }
            // One round adds up the turns. The second one closes the edge that the first began on.
            let mut turns = Turns::default();
            for (index, &(on_over, run)) in sides.iter().enumerate().chain(sides.iter().enumerate()) {
                turns.side(on_over);
                if let Some(run) = run {
                    turns.turn(run.first, on_over && run.starts_on_over);
                    turns.side(run.on_over);
                    turns.turn(run.last, run.ends_on_over && sides[(index + 1) % sides.len()].0);
                }
            }
            if turns.incomplete() {
                failed.push(first / 2);
            }
        }

        let mut incomplete = vec![false; count];
        for piece in failed {
            incomplete[islands.root(piece)] = true;
        }
        let pieces = outline.crossings.pieces.iter().enumerate();
        joined_upwards(pieces.filter(|&(piece, _)| incomplete[islands.root(piece)]).map(|(_, &(rect, _))| rect).collect())
    }
}

/// Join rectangles that stand on each other and are equally wide.
fn joined_upwards(mut rectangles: Vec<Rect>) -> Vec<Rect> {
    rectangles.sort_unstable_by_key(|rect| (rect.min.x, rect.max.x, rect.min.y));
    rectangles.dedup_by(|above, below| {
        let joined = (above.min.x, above.max.x, above.min.y) == (below.min.x, below.max.x, below.max.y);
        if joined {
            below.max.y = above.max.y;
        }
        joined
    });
    rectangles.sort_unstable_by_key(|rect| (rect.min.y, rect.min.x));
    rectangles
}

/// The counted corners along one boundary. A turn is 1 at a convex corner of the island and -1 at a concave
/// one.
#[derive(Default)]
struct Turns {
    sum: i64,
    /// The last counted corner, while the boundary has not left `over` since.
    last: Option<i8>,
    /// Whether one edge joins two convex counted corners.
    stub: bool,
}

impl Turns {
    /// Go along an edge.
    fn side(&mut self, on_over: bool) {
        if !on_over {
            self.last = None;
        }
    }

    fn turn(&mut self, turn: i8, counts: bool) {
        if counts {
            self.sum += i64::from(turn);
            self.stub |= turn == 1 && self.last == Some(1);
        }
        self.last = counts.then_some(turn);
    }

    fn incomplete(&self) -> bool {
        self.stub || self.sum > 0
    }
}

/// One step along a boundary: from a side of a piece to the next.
struct Next {
    side: usize,
    /// The horizontal edge in between. Without it the next side goes straight on.
    run: Option<Run>,
}

#[derive(Clone, Copy)]
struct Run {
    /// The turns before and after the edge.
    first: i8,
    last: i8,
    starts_on_over: bool,
    ends_on_over: bool,
    /// Whether `over` lies across the whole edge.
    on_over: bool,
}

/// The pieces, found by where they start and end. The sides of piece `i` are `2 * i` (left) and
/// `2 * i + 1` (right).
struct Outline {
    crossings: Crossings,
    /// The pieces by bottom and then left, and by top and then left.
    by_bottom: Vec<usize>,
    by_top: Vec<usize>,
    /// The same orders of the area where only `over` is.
    bare_by_bottom: Vec<Rect>,
    bare_by_top: Vec<Rect>,
}

impl Outline {
    fn new(mut crossings: Crossings) -> Self {
        let mut by_bottom: Vec<usize> = (0..crossings.pieces.len()).collect();
        let mut by_top = by_bottom.clone();
        by_bottom.sort_unstable_by_key(|&piece| (crossings.pieces[piece].0.min.y, crossings.pieces[piece].0.min.x));
        by_top.sort_unstable_by_key(|&piece| (crossings.pieces[piece].0.max.y, crossings.pieces[piece].0.min.x));
        let mut bare_by_bottom = std::mem::take(&mut crossings.bare);
        let mut bare_by_top = bare_by_bottom.clone();
        bare_by_bottom.sort_unstable_by_key(|rect| (rect.min.y, rect.min.x));
        bare_by_top.sort_unstable_by_key(|rect| (rect.max.y, rect.min.x));
        Self { crossings, by_bottom, by_top, bare_by_bottom, bare_by_top }
    }

    fn rect(&self, piece: usize) -> Rect {
        self.crossings.pieces[piece].0
    }

    /// Whether `over` lies across this side.
    fn on_over(&self, side: usize) -> bool {
        let tag = if side.is_multiple_of(2) { ON_LEFT } else { ON_RIGHT };
        self.crossings.pieces[side / 2].1 & tag != 0
    }

    /// The last piece that starts at height `y` and whose given end is left of `x`.
    fn starting_left_of(&self, y: Coord, x: Coord, end: fn(&Rect) -> Coord) -> Option<usize> {
        let past = self.by_bottom.partition_point(|&piece| {
            let rect = self.rect(piece);
            (rect.min.y, end(&rect)) < (y, x)
        });
        past.checked_sub(1).map(|index| self.by_bottom[index]).filter(|&piece| self.rect(piece).min.y == y)
    }

    /// The first piece that ends at height `y` and whose given end is right of `x`.
    fn ending_right_of(&self, y: Coord, x: Coord, end: fn(&Rect) -> Coord) -> Option<usize> {
        let first = self.by_top.partition_point(|&piece| {
            let rect = self.rect(piece);
            (rect.max.y, end(&rect)) <= (y, x)
        });
        self.by_top.get(first).copied().filter(|&piece| self.rect(piece).max.y == y)
    }

    fn next(&self, side: usize) -> Next {
        let piece = side / 2;
        let rect = self.rect(piece);
        if side.is_multiple_of(2) {
            // Down the left side. The piece below may go on to the left.
            let (x, y) = (rect.min.x, rect.min.y);
            match self.ending_right_of(y, x, |rect| rect.max.x).map(|below| (below, self.rect(below).min.x)) {
                Some((below, start)) if start == x => Next { side: 2 * below, run: None },
                Some((below, start)) if start < x => self.along_top(below, x, -1),
                _ => self.along_bottom(piece, x, 1),
            }
        } else {
            // Up the right side. The piece above may go on to the right.
            let (x, y) = (rect.max.x, rect.max.y);
            match self.starting_left_of(y, x, |rect| rect.min.x).map(|above| (above, self.rect(above).max.x)) {
                Some((above, end)) if end == x => Next { side: 2 * above + 1, run: None },
                Some((above, end)) if end > x => self.along_bottom(above, x, -1),
                _ => self.along_top(piece, x, 1),
            }
        }
    }

    /// Go left along the top of a piece, up to a piece that stands on it or to its left side.
    fn along_top(&self, piece: usize, from: Coord, first: i8) -> Next {
        let rect = self.rect(piece);
        let above = self.starting_left_of(rect.max.y, from, |rect| rect.max.x).filter(|&above| self.rect(above).max.x > rect.min.x);
        let (to, side, last) = above.map_or((rect.min.x, 2 * piece, 1), |above| (self.rect(above).max.x, 2 * above + 1, -1));
        let (ends_on_over, starts_on_over, on_over) = across_run(&self.bare_by_bottom, |bare| bare.min.y, rect.max.y, to, from);
        Next { side, run: Some(Run { first, last, starts_on_over, ends_on_over, on_over }) }
    }

    /// Go right along the bottom of a piece, up to a piece that it stands on or to its right side.
    fn along_bottom(&self, piece: usize, from: Coord, first: i8) -> Next {
        let rect = self.rect(piece);
        let below = self.ending_right_of(rect.min.y, from, |rect| rect.min.x).filter(|&below| self.rect(below).min.x < rect.max.x);
        let (to, side, last) = below.map_or((rect.max.x, 2 * piece + 1, 1), |below| (self.rect(below).min.x, 2 * below, -1));
        let (starts_on_over, ends_on_over, on_over) = across_run(&self.bare_by_top, |bare| bare.max.y, rect.min.y, from, to);
        Next { side, run: Some(Run { first, last, starts_on_over, ends_on_over, on_over }) }
    }
}

/// Whether bare `over` lies across the left end, the right end and the whole of a horizontal edge at
/// height `y`. Bare `over` across an edge of shared area starts or ends at that edge, so only the spans
/// with that height matter. They are maximal, so one of them covers the edge or none does.
fn across_run(bare: &[Rect], height: fn(&Rect) -> Coord, y: Coord, left: Coord, right: Coord) -> (bool, bool, bool) {
    let at = |index: usize| bare.get(index).filter(|&rect| height(rect) == y);
    // The first span that goes on past the left end, and the first that reaches the right end.
    let first = at(bare.partition_point(|rect| (height(rect), rect.max.x) <= (y, left))).filter(|rect| rect.min.x <= left);
    let last = at(bare.partition_point(|rect| (height(rect), rect.max.x) < (y, right))).filter(|rect| rect.min.x < right);
    (first.is_some(), last.is_some(), first.is_some_and(|rect| rect.max.x >= right))
}
