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

/// Places where `outer` encloses `inner` by less than `min`, which must not be negative.
///
/// Every point of `inner` must be at least `min` away from uncovered area, diagonally too. Area of
/// `inner` without `outer` on it is reported at every limit.
pub fn check_enclosure(inner: &Region, outer: &Region, min: Coord) -> Result<Findings> {
    enclosure(inner, outer, min, MAX_MARKERS)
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

pub(crate) fn enclosure(inner: &Region, outer: &Region, min: Coord, cap: usize) -> Result<Findings> {
    const WHAT: &str = "drc::check_enclosure";
    refuse_negative(WHAT, "enclosure", min)?;
    Search::run(WHAT, cap, &[inner, outer], |search| find_enclosure(inner.rectangles(), outer.rectangles(), min, search))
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
pub(crate) fn quadrants(shape: &Rect, at: Point) -> u8 {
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
            // A corner outside this window is at least `min` away.
            let window = Rect { min: p, max: Point { x: p.x.saturating_add(min - 1), y: p.y.saturating_add(min - 1) } };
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
                let squared = |length: Coord| i128::from(length) * i128::from(length);
                // Each square is below 2^126, so the sum fits.
                if is_corner && squared(dx) + squared(dy) < squared(min) && counts(search, mirror, p, false)? {
                    let q = Point { x: p.x + dx, y: p.y + dy };
                    search.found(Fault::Distance { dx, dy }, mirror.rect(Rect { min: p, max: q }))?;
                }
            }
        }
    }
    Ok(())
}
