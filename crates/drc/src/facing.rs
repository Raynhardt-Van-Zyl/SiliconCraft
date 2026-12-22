//! Width, spacing and enclosure: facing edges and facing corners closer than a limit.
//!
//! Every distance is Euclidean and compared as exact integers, and a distance equal to the limit
//! passes. Two kinds of findings cover all cases:
//!
//! - **Facing edges.** In a strip of positive width, two sides face each other with only open area
//!   between them. The marker is the strip.
//! - **Facing corners.** Two corners lie diagonally opposite, or one straight above the other, and the
//!   closed box between them holds nothing else. The marker is the box. If something else reaches the
//!   box, a closer finding lies inside it.
//!
//! Two layers that may cross are different, because the area between two of their edges can be covered by
//! either of them. There, sides and corners face each other whatever lies between, and only a nearer pair of
//! the same kind replaces a finding.
//!
//! Everything outside the coordinate range counts as uncovered.

use siliconcraft_geometry::{Coord, Point, Rect, Region};

use crate::index::Index;
use crate::places::{Fault, Findings, MAX_MARKERS, Search, Step};
use crate::scan::{Cover, Find, Row, Span, scan};
use crate::{Refusal, Result};

#[cfg(test)]
mod tests;

/// Places where the region is narrower than `min`, which must be positive.
///
/// This covers parallel edges and the neck between two concave corners. Pieces of the region that
/// only touch at a point are 0 nm wide there. A plain corner of a wide shape is never reported.
pub fn check_width(region: &Region, min: Coord) -> Result<Findings> {
    width(region, min, MAX_MARKERS)
}

/// Places where shapes are closer than `min`, which must not be negative.
///
/// Within one region this covers separate islands and also notches, slots and holes of one island.
/// Islands that touch at a point are 0 nm apart. Between two regions, shared area is reported at every
/// limit, touching is a distance of 0, and distances within one of the regions are not checked.
pub fn check_spacing(a: &Region, b: Option<&Region>, min: Coord) -> Result<Findings> {
    spacing(a, b, min, MAX_MARKERS)
}

/// Places where two layers that may share area are closer than `min`, which must not be negative.
///
/// A violation is a side or an outward corner of each layer that face each other, whatever lies between
/// them. An outward corner is one where its layer covers a single quadrant, or two that only meet there. Where
/// one layer crosses the other nothing faces, so the crossing itself is no violation. If nothing is found, any
/// two shapes that share no area are at least `min` apart at every point. Shared area is never reported, however
/// small it is.
pub fn check_crossing_spacing(a: &Region, b: &Region, min: Coord) -> Result<Findings> {
    crossing_spacing(a, b, min, MAX_MARKERS)
}

/// Places where `outer` encloses `inner` by less than `min`, which must not be negative.
///
/// Every point of `inner` must be at least `min` away from uncovered area, diagonally too. Area of
/// `inner` without `outer` on it is reported at every limit.
pub fn check_enclosure(inner: &Region, outer: &Region, min: Coord) -> Result<Findings> {
    enclosure(inner, outer, min, MAX_MARKERS)
}

/// [`check_enclosure`] for the islands of `inner` that share area with `outer`. An island that lies beside
/// `outer`, or only touches it, is not judged. Any other island is judged as a whole.
pub fn check_enclosure_where_met(inner: &Region, outer: &Region, min: Coord) -> Result<Findings> {
    enclosure_where_met(inner, outer, min, MAX_MARKERS)
}

pub(crate) fn width(region: &Region, min: Coord, cap: usize) -> Result<Findings> {
    const WHAT: &str = "drc::check_width";
    if min <= 0 {
        return Err(Refusal::invalid(WHAT, format!("the minimum width must be positive, not {min} nm")));
    }
    Search::run(WHAT, cap, &[region], |search| find_width(region.rectangles(), min, search))
}

pub(crate) fn spacing(a: &Region, b: Option<&Region>, min: Coord, cap: usize) -> Result<Findings> {
    const WHAT: &str = "drc::check_spacing";
    refuse_negative(WHAT, "spacing", min)?;
    match b {
        None => Search::run(WHAT, cap, &[a], |search| find_spacing(a.rectangles(), min, search)),
        Some(b) => Search::run(WHAT, cap, &[a, b], |search| find_spacing_between(a.rectangles(), b.rectangles(), min, search)),
    }
}

pub(crate) fn crossing_spacing(a: &Region, b: &Region, min: Coord, cap: usize) -> Result<Findings> {
    const WHAT: &str = "drc::check_crossing_spacing";
    refuse_negative(WHAT, "spacing", min)?;
    Search::run(WHAT, cap, &[a, b], |search| find_crossing_spacing(a.rectangles(), b.rectangles(), min, search))
}

pub(crate) fn enclosure(inner: &Region, outer: &Region, min: Coord, cap: usize) -> Result<Findings> {
    const WHAT: &str = "drc::check_enclosure";
    refuse_negative(WHAT, "enclosure", min)?;
    Search::run(WHAT, cap, &[inner, outer], |search| find_enclosure(inner.rectangles(), outer.rectangles(), min, search))
}

pub(crate) fn enclosure_where_met(inner: &Region, outer: &Region, min: Coord, cap: usize) -> Result<Findings> {
    const WHAT: &str = "drc::check_enclosure_where_met";
    refuse_negative(WHAT, "enclosure", min)?;
    Search::run(WHAT, cap, &[inner, outer], |search| find_enclosure_where_met(inner, outer, min, search))
}

pub(crate) fn refuse_negative(what: &'static str, name: &str, min: Coord) -> Result<()> {
    if min < 0 {
        return Err(Refusal::invalid(what, format!("the minimum {name} must not be negative, not {min} nm")));
    }
    Ok(())
}

pub(crate) fn find_width(solid: &[Rect], min: Coord, search: &mut Search) -> Step {
    let sides = Sides { from: |cover| !cover.0, to: |cover| !cover.0, open: (true, false), contact: None };
    find_edges([solid, &[]], &sides, None, min, search)?;
    // The neck lies between corners of the uncovered area.
    let Some(frame) = bounds(&[solid]) else {
        return Ok(());
    };
    let outside = uncovered(solid, frame, search)?;
    let solids = Solids::new(&[(&outside, true)]);
    find_corners(&outside, solids, &Mirror::UPWARDS, false, min, search, |_, _, _, _| Ok(true))
}

pub(crate) fn find_spacing(solid: &[Rect], min: Coord, search: &mut Search) -> Step {
    let sides = Sides { from: |cover| cover.0, to: |cover| cover.0, open: (false, false), contact: None };
    find_edges([solid, &[]], &sides, None, min, search)?;
    let solids = Solids::new(&[(solid, true)]);
    find_corners(solid, solids, &Mirror::UPWARDS, false, min, search, |_, _, _, _| Ok(true))
}

pub(crate) fn find_spacing_between(a: &[Rect], b: &[Rect], min: Coord, search: &mut Search) -> Step {
    let sides = Sides { from: |cover| cover.0, to: |cover| cover.1, open: (false, false), contact: Some([(true, false), (false, true)]) };
    find_edges([a, b], &sides, Some(((true, true), Fault::Overlap)), min, search)?;
    let solids = Solids::new(&[(a, false), (b, true)]);
    find_corners(a, solids, &Mirror::ALL, false, min, search, |_, _, _, _| Ok(true))
}

pub(crate) fn find_crossing_spacing(a: &[Rect], b: &[Rect], min: Coord, search: &mut Search) -> Step {
    // Nothing is less than 0 apart.
    if min == 0 {
        return Ok(());
    }
    let from_a = |row: &Row, left: Coord, cover: Cover| facing(row, left, cover, min, |cover| cover.0, |cover| cover.1);
    let from_b = |row: &Row, left: Coord, cover: Cover| facing(row, left, cover, min, |cover| cover.1, |cover| cover.0);
    for exchanged in [false, true] {
        scan(a, b, exchanged, &[&from_a, &from_b], search, &mut |search, _, strip, _| search.found(across(strip, exchanged), strip))?;
    }
    let (from, to) = (outward_corners(a, search)?, outward_corners(b, search)?);
    // The opposite of a direction has the same place from the other end of the list.
    for ((from, to), mirror) in from.iter().zip(to.iter().rev()).zip(Mirror::ALL) {
        find_opposite_corners(from, to, mirror, min, search)?;
    }
    Ok(())
}

/// The span from an end of `one` at `left` to the first start of `two`, whatever covers the area between. If
/// `one` ends again before that, or right there, that end is nearer and has a span of its own.
fn facing(row: &Row, left: Coord, cover: Cover, min: Coord, one: fn(Cover) -> bool, two: fn(Cover) -> bool) -> Option<Span> {
    let (mut at, mut before, mut after) = (left, row.left_of(left), cover);
    if !one(before) || one(after) {
        return None;
    }
    // Until the span ends, `one` can start once and `two` can end once, so it has at most two changes inside.
    while two(before) || !two(after) {
        before = after;
        (at, after) = row.after(at)?;
        if one(before) && !one(after) {
            return None;
        }
    }
    near(left, at, min)
}

/// The outward corners of one layer for each direction of [`Mirror::ALL`], as rectangles without extent. The
/// layer covers the quadrant behind such a corner and neither of the two beside it. Another layer plays no
/// part, because a corner that it covers can still face one of its corners further on.
fn outward_corners(layer: &[Rect], search: &mut Search) -> Step<[Vec<Rect>; 4]> {
    let mut solids = Solids::new(&[(layer, true)]);
    let mut corners = [const { Vec::new() }; 4];
    for shape in layer {
        for (corners, mirror) in corners.iter_mut().zip(Mirror::ALL) {
            let corner = mirror.rect(*shape).max;
            if solids.around(corner, mirror, search)? & BESIDE == 0 {
                corners.push(mirror.rect(Rect { min: corner, max: corner }));
            }
        }
    }
    Ok(corners)
}

/// Report corners of `from`, which all point in the direction that `mirror` brings to up and right, and
/// corners of `to`, which point in the opposite direction, that lie less than `min` apart in that direction.
///
/// A pair is left out if a third corner of these two lists lies in the box between them, because one of the
/// two forms a nearer pair with it. Nothing else may hide a pair.
fn find_opposite_corners(from: &[Rect], to: &[Rect], mirror: Mirror, min: Coord, search: &mut Search) -> Step {
    let mut corners = Solids::new(&[(from, false), (to, true)]);
    let mut nearest: Vec<(Coord, Coord, bool)> = Vec::new();
    for corner in from {
        let p = mirror.rect(*corner).max;
        let window = window(p, min);
        if !corners.may_end(window, mirror, search)? {
            continue;
        }
        nearest.clear();
        // Both differences are below `min`, because the corners lie in the window.
        nearest.extend(corners.near(window, mirror, search)?.map(|(q, is_to)| (q.min.x - p.x, q.min.y - p.y, is_to)));
        nearest.sort_unstable();
        // From left to right, a corner has no other one in its box only if it is lower than all before it.
        let mut lowest = None;
        for &(dx, dy, is_to) in nearest.iter().filter(|&&found| found != (0, 0, false)) {
            if lowest.is_some_and(|lowest| lowest <= dy) {
                continue;
            }
            lowest = Some(dy);
            if is_to && is_nearer(dx, dy, min) {
                let q = Point { x: p.x + dx, y: p.y + dy };
                search.found(Fault::Distance { dx, dy }, mirror.rect(Rect { min: p, max: q }))?;
            }
        }
    }
    Ok(())
}

/// The area up and right of a corner that can hold a point less than `min` away.
fn window(corner: Point, min: Coord) -> Rect {
    Rect { min: corner, max: Point { x: corner.x.saturating_add(min - 1), y: corner.y.saturating_add(min - 1) } }
}

/// Whether a diagonal with this extent is shorter than `min`. All three are at least 0, so each square is
/// below 2^126 and the sum fits.
fn is_nearer(dx: Coord, dy: Coord, min: Coord) -> bool {
    let squared = |length: Coord| i128::from(length) * i128::from(length);
    squared(dx) + squared(dy) < squared(min)
}

/// The rectangles of the islands of `inner` that share area with `outer`.
fn meeting(inner: &Region, outer: &Region, search: &mut Search) -> Step<Vec<Rect>> {
    let index = Index::new(outer.rectangles().iter().copied());
    let mut met = Vec::new();
    for island in inner.islands() {
        for shape in island.rectangles() {
            // One nanometre smaller on each side, a shape touches exactly what it shares area with. The sides
            // of one that is 1 nm wide change places, but the comparison of the index still says the same.
            let inside = Rect { min: Point { x: shape.min.x + 1, y: shape.min.y + 1 }, max: Point { x: shape.max.x - 1, y: shape.max.y - 1 } };
            let (meets, visited) = index.any(&inside);
            search.step(visited)?;
            if meets {
                met.extend_from_slice(island.rectangles());
                break;
            }
        }
    }
    Ok(met)
}

pub(crate) fn find_enclosure_where_met(inner: &Region, outer: &Region, min: Coord, search: &mut Search) -> Step {
    let met = meeting(inner, outer, search)?;
    find_enclosure(&met, outer.rectangles(), min, search)
}

pub(crate) fn find_enclosure(inner: &[Rect], outer: &[Rect], min: Coord, search: &mut Search) -> Step {
    // The uncovered area behind the margin may hold another inner shape, which is a fault of its own.
    // An inner shape that sticks out of the outer layer has no margin at that place.
    let sides =
        Sides { from: |cover| cover == (true, true), to: |cover| !cover.1, open: (false, true), contact: Some([(true, true), (false, false)]) };
    find_edges([inner, outer], &sides, Some(((true, false), Fault::Outside)), min, search)?;
    // The frame holds both layers, so the area around any inner corner is known to be covered or not.
    let Some(frame) = bounds(&[inner, outer]).filter(|_| !inner.is_empty()) else {
        return Ok(());
    };
    let outside = uncovered(outer, frame, search)?;
    let solids = Solids::new(&[(inner, false), (&outside, true)]);
    find_corners(inner, solids, &Mirror::ALL, true, min, search, |_, _, _, _| Ok(true))
}

/// Which covers face each other over which open area.
struct Sides {
    from: fn(Cover) -> bool,
    to: fn(Cover) -> bool,
    open: Cover,
    /// The two covers that are 0 nm apart where they meet along an edge.
    contact: Option<[Cover; 2]>,
}

impl Sides {
    /// The gap that starts at `left`, if its sides face each other less than `min` apart.
    fn gap(&self, row: &Row, left: Coord, cover: Cover, min: Coord) -> Option<Span> {
        let before = row.left_of(left);
        let right = if cover == self.open {
            let (right, after) = row.after(left)?;
            let faces = ((self.from)(before) && (self.to)(after)) || ((self.to)(before) && (self.from)(after));
            faces.then_some(right)?
        } else {
            let [from, to] = self.contact?;
            ((before, cover) == (from, to) || (before, cover) == (to, from)).then_some(left)?
        };
        near(left, right, min)
    }
}

/// The span between two places, if they are less than `min` apart.
pub(crate) fn near(left: Coord, right: Coord, min: Coord) -> Option<Span> {
    (i128::from(right) - i128::from(left) < i128::from(min)).then_some(Span { right, tag: 0 })
}

/// Report facing edges along both axes, and the area with the given cover as a fault.
fn find_edges(layers: [&[Rect]; 2], sides: &Sides, area: Option<(Cover, Fault)>, min: Coord, search: &mut Search) -> Step {
    let [a, b] = layers;
    let gap = |row: &Row, left: Coord, cover: Cover| sides.gap(row, left, cover, min);
    let faulty = |row: &Row, left: Coord, cover: Cover| area.and_then(|(wanted, _)| covered(row, left, cover, wanted));
    let finds: &[Find] = if area.is_some() { &[&gap, &faulty] } else { &[&gap] };
    scan(a, b, false, finds, search, &mut |search, index, marker, _| match area {
        Some((_, fault)) if index == 1 => search.found(fault, marker),
        _ => search.found(across(marker, false), marker),
    })?;
    // Nothing is less than 0 apart.
    if min > 0 {
        scan(a, b, true, &[&gap], search, &mut |search, _, strip, _| search.found(across(strip, true), strip))?;
    }
    Ok(())
}

/// The fault of a strip between two sides that face each other in x, or in y if `exchanged`. The
/// strip is narrower than a limit, so its extent fits a [`Coord`].
pub(crate) fn across(strip: Rect, exchanged: bool) -> Fault {
    if exchanged { Fault::Distance { dx: 0, dy: strip.max.y - strip.min.y } } else { Fault::Distance { dx: strip.max.x - strip.min.x, dy: 0 } }
}

/// The span with exactly this cover that starts at `left`.
fn covered(row: &Row, left: Coord, cover: Cover, wanted: Cover) -> Option<Span> {
    (cover == wanted).then(|| row.after(left)).flatten().map(|(right, _)| Span { right, tag: 0 })
}

/// The smallest rectangle around all shapes.
pub(crate) fn bounds(layers: &[&[Rect]]) -> Option<Rect> {
    layers.iter().copied().flatten().copied().reduce(|a, b| Rect {
        min: Point { x: a.min.x.min(b.min.x), y: a.min.y.min(b.min.y) },
        max: Point { x: a.max.x.max(b.max.x), y: a.max.y.max(b.max.y) },
    })
}

/// The part of `frame` that `solid` leaves open, as rectangles in the same form as a region's. The
/// frame contains all of `solid`.
pub(crate) fn uncovered(solid: &[Rect], frame: Rect, search: &mut Search) -> Step<Vec<Rect>> {
    let mut outside = Vec::new();
    scan(solid, &[frame], false, &[&|row, left, cover| covered(row, left, cover, (false, true))], search, &mut |_, _, rect, _| {
        outside.push(rect);
        Ok(())
    })?;
    Ok(outside)
}

/// A reflection that brings one of the four diagonal directions to up and right. It is its own
/// inverse, keeps distances and can't overflow, because `!x` is `-x - 1`.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Mirror {
    x: bool,
    y: bool,
}

impl Mirror {
    /// Every pair of corners has one that lies below the other, or left of it at the same height, so
    /// two directions find every pair when both corners are of one kind.
    const UPWARDS: [Self; 2] = [Self { x: false, y: false }, Self { x: true, y: false }];
    pub(crate) const ALL: [Self; 4] =
        [Self { x: false, y: false }, Self { x: true, y: false }, Self { x: false, y: true }, Self { x: true, y: true }];

    pub(crate) fn rect(self, rect: Rect) -> Rect {
        let flip = |low: Coord, high: Coord, mirrored: bool| if mirrored { (!high, !low) } else { (low, high) };
        let ((left, right), (bottom, top)) = (flip(rect.min.x, rect.max.x, self.x), flip(rect.min.y, rect.max.y, self.y));
        Rect { min: Point { x: left, y: bottom }, max: Point { x: right, y: top } }
    }
}

pub(crate) const LOWER_LEFT: u8 = 1;
pub(crate) const UPPER_RIGHT: u8 = 2;
/// The two quadrants next to the lower left one.
pub(crate) const BESIDE: u8 = 4;

/// The quadrants around a point that a shape covers. The shape has a positive area, and the point is
/// inside it or on its edge.
fn quadrants(shape: &Rect, at: Point) -> u8 {
    let (left, right) = (shape.min.x < at.x, at.x < shape.max.x);
    let (below, above) = (shape.min.y < at.y, at.y < shape.max.y);
    let mut covered = 0;
    if left && below {
        covered |= LOWER_LEFT;
    }
    if right && above {
        covered |= UPPER_RIGHT;
    }
    if (left && above) || (right && below) {
        covered |= BESIDE;
    }
    covered
}

/// The shapes that can end a distance between corners or stand in its way, each with whether it is a `to`
/// shape. The others only stand in the way.
pub(crate) struct Solids {
    shapes: Vec<(Rect, bool)>,
    index: Index,
    /// The `to` shapes alone, if there are others.
    to: Option<Index>,
    near: Vec<usize>,
}

impl Solids {
    pub(crate) fn new(layers: &[(&[Rect], bool)]) -> Self {
        let shapes: Vec<_> = layers.iter().flat_map(|&(shapes, is_to)| shapes.iter().map(move |&shape| (shape, is_to))).collect();
        let index = Index::new(shapes.iter().map(|&(shape, _)| shape));
        let mixed = shapes.iter().any(|&(_, is_to)| !is_to);
        let to = mixed.then(|| Index::new(shapes.iter().filter(|&&(_, is_to)| is_to).map(|&(shape, _)| shape)));
        Self { shapes, index, to, near: Vec::new() }
    }

    /// Whether a `to` shape overlaps or touches an area seen through `mirror`. If all shapes are `to` shapes,
    /// it is true without a look, because [`Self::near`] answers the same.
    fn may_end(&self, area: Rect, mirror: Mirror, search: &mut Search) -> Step<bool> {
        let Some(to) = &self.to else {
            return Ok(true);
        };
        let (any, visited) = to.any(&mirror.rect(area));
        search.step(visited)?;
        Ok(any)
    }

    /// The shapes that overlap or touch an area. Both are seen through `mirror`.
    pub(crate) fn near(&mut self, area: Rect, mirror: Mirror, search: &mut Search) -> Step<impl Iterator<Item = (Rect, bool)>> {
        search.step(self.index.near(&mirror.rect(area), &mut self.near))?;
        let shapes = &self.shapes;
        Ok(self.near.iter().map(move |&position| (mirror.rect(shapes[position].0), shapes[position].1)))
    }

    /// The quadrants around a point that any of the shapes covers. The point and the quadrants are seen through
    /// `mirror`.
    pub(crate) fn around(&mut self, at: Point, mirror: Mirror, search: &mut Search) -> Step<u8> {
        Ok(self.near(Rect { min: at, max: at }, mirror, search)?.fold(0, |all, (shape, _)| all | quadrants(&shape, at)))
    }
}

/// Report corners of `from` that face a corner of a `to` shape less than `min` away.
///
/// A corner P counts if its shape is alone in the area around it: no solid covers the two quadrants
/// beside its own. With `apart`, no `to` shape may cover P's own quadrant either. A corner Q of a `to`
/// shape faces P if it lies in the opposite direction, or straight above or beside P, or at P itself, and
/// the closed box between them holds no other point of a solid. `counts` can rule out more corners. It
/// gets the direction, the mirrored corner and whether a `to` shape starts at the corner itself.
pub(crate) fn find_corners(
    from: &[Rect],
    mut solids: Solids,
    directions: &[Mirror],
    apart: bool,
    min: Coord,
    search: &mut Search,
    mut counts: impl FnMut(&mut Search, Mirror, Point, bool) -> Step<bool>,
) -> Step {
    if min <= 0 {
        return Ok(());
    }
    // The solids' points nearest to P: the distance in x and y, whether the shape starts there and
    // whether it is a `to` shape.
    let mut nearest: Vec<(Coord, Coord, bool, bool)> = Vec::new();
    for shape in from {
        for &mirror in directions {
            let p = mirror.rect(*shape).max;
            let window = window(p, min);
            // The window can hold thousands of shapes of a dense layer that only stand in the way.
            if !solids.may_end(window, mirror, search)? {
                continue;
            }
            let (mut any, mut to) = (0, 0);
            nearest.clear();
            for (solid, is_to) in solids.near(window, mirror, search)? {
                let (x, y) = (solid.min.x.max(p.x), solid.min.y.max(p.y));
                if (x, y) == (p.x, p.y) {
                    let covered = quadrants(&solid, p);
                    any |= covered;
                    if is_to {
                        to |= covered;
                    }
                } else {
                    // Both differences are below `min`, because the solid reaches the window.
                    nearest.push((x - p.x, y - p.y, (solid.min.x, solid.min.y) == (x, y), is_to));
                }
            }
            if any & BESIDE != 0 || (apart && to & LOWER_LEFT != 0) {
                continue;
            }
            if any & UPPER_RIGHT != 0 {
                if to & UPPER_RIGHT != 0 && counts(search, mirror, p, true)? {
                    search.found(Fault::Distance { dx: 0, dy: 0 }, mirror.rect(Rect { min: p, max: p }))?;
                }
                continue;
            }
            // From left to right, a point faces P only if it is lower than all points before it.
            nearest.sort_unstable();
            let mut lowest = None;
            for same in nearest.chunk_by(|one, next| (one.0, one.1) == (next.0, next.1)) {
                let Some(&(dx, dy, ..)) = same.first() else {
                    continue;
                };
                if lowest.is_some_and(|lowest| lowest <= dy) {
                    continue;
                }
                lowest = Some(dy);
                let is_corner = same.iter().all(|&(_, _, starts, _)| starts) && same.iter().any(|&(.., is_to)| is_to);
                if is_corner && is_nearer(dx, dy, min) && counts(search, mirror, p, false)? {
                    let q = Point { x: p.x + dx, y: p.y + dy };
                    search.found(Fault::Distance { dx, dy }, mirror.rect(Rect { min: p, max: q }))?;
                }
            }
        }
    }
    Ok(())
}
