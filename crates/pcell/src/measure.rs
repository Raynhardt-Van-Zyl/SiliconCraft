//! The final check: measures the written rectangles against every declared rule a generator
//! understands, and against the structure the cell must have. It takes the raw values of the rules, not
//! the rounded ones the drawing used, so a mistake in the drawing can't hide here.
//!
//! docs/pdk-package-format.md says what each rule kind means. The pieces of a merged layer can be shorter
//! than the shape they are part of, so a legal cell may be refused, such as a small guard ring whose
//! opening is lower than the minimum width of its sides.

use std::collections::{BTreeMap, BTreeSet};

use siliconcraft_geometry::{Coord, Rect, Region, intersection};
use siliconcraft_pdk::{DesignRule, LayerId, ViaDef};

use crate::place::{Area, Axis, Span};
use crate::rules::Rules;
use crate::write::Channels;
use crate::{GeneratedPin, Refusal, Result, RuleReport, UncheckedRule};

/// A written rectangle, and the via whose cut it is.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Shape<'a> {
    pub layer: LayerId,
    pub rect: Rect,
    pub via: Option<&'a ViaDef>,
}

/// A rectangle as a refusal shows it.
pub(crate) fn text(rect: &Rect) -> String {
    format!("({}, {}, {}, {})", rect.min.x, rect.min.y, rect.max.x, rect.max.y)
}

fn area_text(area: &Area) -> String {
    format!("({}, {}, {}, {})", area.x.lo, area.y.lo, area.x.hi, area.y.hi)
}

/// One rectangle of a merged layer.
#[derive(Debug, Clone, Copy)]
struct Piece {
    area: Area,
    /// Pieces of one island are connected by shared edges.
    island: usize,
}

/// The merged geometry of one layer.
struct Layer {
    region: Region,
    /// Sorted along the longer axis of the cell, so a scan along it can stop early.
    pieces: Vec<Piece>,
    islands: Vec<Vec<Area>>,
}

/// What a rule says about the drawn layers.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Outcome {
    Met,
    /// The rule names a layer without shapes.
    NotDrawn,
    /// The rule can't be measured on one cell, for this reason.
    Unchecked(String),
    /// What was measured and what was required.
    Broken(String),
}

/// The merged layers of one cell.
pub(crate) struct Layers {
    layers: BTreeMap<LayerId, Layer>,
    axis: Axis,
}

impl Layers {
    pub fn new(shapes: impl IntoIterator<Item = (LayerId, Rect)>) -> Result<Self> {
        let mut drawn: BTreeMap<LayerId, Vec<Rect>> = BTreeMap::new();
        let mut bounds: Option<Area> = None;
        for (layer, rect) in shapes {
            let area = Area::of(&rect);
            bounds = Some(bounds.map_or(area, |bounds| bounds.union(area)));
            drawn.entry(layer).or_default().push(rect);
        }
        let axis = if bounds.is_some_and(|bounds| bounds.x.length() >= bounds.y.length()) { Axis::X } else { Axis::Y };
        let mut layers = BTreeMap::new();
        for (id, rectangles) in drawn {
            let region = Region::from_rectangles(rectangles)?;
            let islands: Vec<Vec<Area>> = region.islands().iter().map(|island| island.rectangles().iter().map(Area::of).collect()).collect();
            let mut pieces: Vec<_> =
                islands.iter().enumerate().flat_map(|(island, areas)| areas.iter().map(move |&area| Piece { area, island })).collect();
            pieces.sort_by_key(|piece| piece.area.along(axis));
            layers.insert(id, Layer { region, pieces, islands });
        }
        Ok(Self { layers, axis })
    }

    pub fn outcome(&self, rule: &DesignRule) -> Outcome {
        let layer = |id: LayerId| self.layers.get(&id);
        let broken = match *rule {
            DesignRule::MinWidth { layer: id, width } => layer(id).map(|layer| self.narrow(layer, i128::from(width))),
            DesignRule::MinSpacing { layer: id, other, spacing } => match other.filter(|&other| other != id) {
                None => layer(id).map(|layer| self.close(layer, i128::from(spacing))),
                Some(other) => layer(id).zip(layer(other)).map(|(a, b)| self.close_between(a, b, i128::from(spacing))),
            },
            DesignRule::MinEnclosure { inner, outer, enclosure } => {
                layer(inner).zip(layer(outer)).map(|(inner, outer)| self.exposed(inner, outer, i128::from(enclosure)))
            }
            DesignRule::MinExtension { layer: id, over, extension } => {
                layer(id).zip(layer(over)).map(|(layer, over)| self.short_of(layer, over, i128::from(extension)))
            }
            DesignRule::MinArea { layer: id, area_nm2 } => layer(id).map(|layer| undersized(layer, area_nm2)),
            DesignRule::Density { .. } => {
                return Outcome::Unchecked("density depends on what surrounds the cell".to_owned());
            }
            DesignRule::Unsupported { ref description } => {
                return Outcome::Unchecked(format!("the package gives this rule only as text: {description}"));
            }
        };
        match broken {
            None => Outcome::NotDrawn,
            Some(None) => Outcome::Met,
            Some(Some(reason)) => Outcome::Broken(reason),
        }
    }

    /// Pairs of pieces of one layer whose gap along the scan axis is below `reach`.
    fn near<'l>(&self, pieces: &'l [Piece], reach: i128) -> impl Iterator<Item = (&'l Piece, &'l Piece)> {
        let axis = self.axis;
        pieces.iter().enumerate().flat_map(move |(index, a)| {
            let end = a.area.along(axis).hi + reach;
            pieces.iter().skip(index + 1).take_while(move |b| b.area.along(axis).lo < end).map(move |b| (a, b))
        })
    }

    /// Pairs of pieces of two layers whose gap along the scan axis is below `reach`.
    fn near_between<'l>(&self, a: &'l [Piece], b: &'l [Piece], reach: i128) -> impl Iterator<Item = (&'l Piece, &'l Piece)> {
        let axis = self.axis;
        let start = move |piece: &Piece| piece.area.along(axis).lo;
        // Each pair is found once, from the piece that starts first. On a tie, that is the one in `a`.
        let from_a = a.iter().flat_map(move |first| {
            let (lo, end) = (start(first), first.area.along(axis).hi + reach);
            let from = b.partition_point(|second| start(second) < lo);
            b.iter().skip(from).take_while(move |second| start(second) < end).map(move |second| (first, second))
        });
        let from_b = b.iter().flat_map(move |first| {
            let (lo, end) = (start(first), first.area.along(axis).hi + reach);
            let from = a.partition_point(|second| start(second) <= lo);
            a.iter().skip(from).take_while(move |second| start(second) < end).map(move |second| (second, first))
        });
        from_a.chain(from_b)
    }

    /// A piece narrower than `least`, or two that join along a shorter edge. Horizontal and vertical
    /// chords alone would miss a neck between two squares that overlap at a corner.
    fn narrow(&self, layer: &Layer, least: i128) -> Option<String> {
        let need = |found: i128, place: String| format!("{place} is {found} nm wide, less than {least} nm");
        for Piece { area, .. } in &layer.pieces {
            let side = area.x.length().min(area.y.length());
            if side < least {
                return Some(need(side, format!("the shape at {}", area_text(area))));
            }
        }
        for (a, b) in self.near(&layer.pieces, 1) {
            if let Some(edge) = shared_edge(&a.area, &b.area).filter(|&edge| edge < least) {
                return Some(need(edge, format!("the neck between {} and {}", area_text(&a.area), area_text(&b.area))));
            }
        }
        None
    }

    /// Two pieces of one layer that are closer than `least` and share no edge, or a notch.
    fn close(&self, layer: &Layer, least: i128) -> Option<String> {
        self.near(&layer.pieces, least)
            .find(|(a, b)| gap(&a.area, &b.area) < least && shared_edge(&a.area, &b.area).is_none())
            .map(|(a, b)| too_close(&a.area, &b.area, least))
    }

    /// Two islands of different layers that are closer than `least`. A pair is exempt only if one
    /// island lies wholly inside the other, such as a contact in its own pad. A contact in one gate
    /// still has to clear the next gate.
    fn close_between(&self, a: &Layer, b: &Layer, least: i128) -> Option<String> {
        let mut nested = BTreeMap::new();
        for (first, second) in self.near_between(&a.pieces, &b.pieces, least) {
            if overlaps(&first.area, &second.area) || gap(&first.area, &second.area) >= least {
                continue;
            }
            let nested = nested.entry((first.island, second.island)).or_insert_with(|| {
                let (one, other) = (&a.islands[first.island], &b.islands[second.island]);
                let inside = |inner: &[Area], outer: &[Area]| inner.iter().all(|area| covered(area, outer));
                inside(one, other) || inside(other, one)
            });
            if !*nested {
                return Some(too_close(&first.area, &second.area, least));
            }
        }
        None
    }

    /// An island of `inner` that overlaps `outer` without the margin `least` on every side, corners
    /// included. An island beside `outer` is exempt, because one cut layer serves several contacts.
    fn exposed(&self, inner: &Layer, outer: &Layer, least: i128) -> Option<String> {
        let touched: BTreeSet<_> =
            self.near_between(&inner.pieces, &outer.pieces, 0).filter(|(a, b)| overlaps(&a.area, &b.area)).map(|(a, _)| a.island).collect();
        let outer: Vec<_> = outer.pieces.iter().map(|piece| piece.area).collect();
        let area = touched.into_iter().flat_map(|island| &inner.islands[island]).find(|area| !covered(&area.grown(least), &outer))?;
        let place = format!("the shape at {}", area_text(area));
        Some(match largest(least, |margin| covered(&area.grown(margin), &outer)) {
            Some(margin) => format!("{place} is enclosed by {margin} nm, less than {least} nm"),
            None => format!("{place} is only partly covered, and needs an enclosure of {least} nm"),
        })
    }

    /// Where `layer` crosses `over`, it has to pass two opposite sides of it, by `least` on every side
    /// it passes. That makes a gate over active an end cap, active over gate a source and drain length,
    /// and an implant over active an enclosure.
    fn short_of(&self, layer: &Layer, over: &Layer, least: i128) -> Option<String> {
        let cover: Vec<_> = layer.pieces.iter().map(|piece| piece.area).collect();
        for (a, b) in self.near_between(&layer.pieces, &over.pieces, 0).filter(|(a, b)| overlaps(&a.area, &b.area)) {
            let (a, b) = (a.area, b.area);
            let shared = Area::new(common(a.x, b.x), common(a.y, b.y));
            let place = format!("the shape at {} over {}", area_text(&a), area_text(&b));
            let [left, right, bottom, top] = [a.x.lo <= b.x.lo, a.x.hi >= b.x.hi, a.y.lo <= b.y.lo, a.y.hi >= b.y.hi];
            if !(left && right || bottom && top) {
                return Some(format!("{place} doesn't pass two opposite sides of it, and has to by {least} nm"));
            }
            let strips = |depth: i128| {
                [
                    (left, Area::new(Span::new(b.x.lo - depth, b.x.lo), shared.y)),
                    (right, Area::new(Span::new(b.x.hi, b.x.hi + depth), shared.y)),
                    (bottom, Area::new(shared.x, Span::new(b.y.lo - depth, b.y.lo))),
                    (top, Area::new(shared.x, Span::new(b.y.hi, b.y.hi + depth))),
                ]
            };
            let passes = |depth: i128| strips(depth).into_iter().all(|(reached, strip)| !reached || covered(&strip, &cover));
            if !passes(least) {
                let depth = largest(least, passes).unwrap_or(0);
                return Some(format!("{place} passes it by {depth} nm, less than {least} nm"));
            }
        }
        None
    }
}

/// An island with less area than `least`. An area beyond `i128` is larger than any limit.
fn undersized(layer: &Layer, least: i128) -> Option<String> {
    let area = |area: &Area| area.x.length().saturating_mul(area.y.length());
    layer.islands.iter().find_map(|island| {
        let total = island.iter().map(area).fold(0, i128::saturating_add);
        let first = island.first().filter(|_| total < least)?;
        Some(format!("the shape at {} has an area of {total} nm^2, less than {least} nm^2", area_text(first)))
    })
}

/// The largest value below `limit` that passes, if 0 does. Whatever passes also passes below that.
fn largest(limit: i128, passes: impl Fn(i128) -> bool) -> Option<i128> {
    if !passes(0) {
        return None;
    }
    let (mut good, mut bad) = (0, limit);
    while bad - good > 1 {
        let middle = good + (bad - good) / 2;
        if passes(middle) { good = middle } else { bad = middle }
    }
    Some(good)
}

fn common(a: Span, b: Span) -> Span {
    Span::new(a.lo.max(b.lo), a.hi.min(b.hi))
}

fn overlaps(a: &Area, b: &Area) -> bool {
    common(a.x, b.x).length() > 0 && common(a.y, b.y).length() > 0
}

/// The larger of the gaps along x and y. It never exceeds the real distance.
fn gap(a: &Area, b: &Area) -> i128 {
    let along = |a: Span, b: Span| (-common(a, b).length()).max(0);
    along(a.x, b.x).max(along(a.y, b.y))
}

/// The length of the edge two merged pieces share. Contact at a point is not an edge.
fn shared_edge(a: &Area, b: &Area) -> Option<i128> {
    let (x, y) = (common(a.x, b.x).length(), common(a.y, b.y).length());
    (x.min(y) == 0 && x.max(y) > 0).then_some(x.max(y))
}

fn too_close(a: &Area, b: &Area, least: i128) -> String {
    format!("the shapes at {} and {} are {} nm apart, less than {least} nm", area_text(a), area_text(b), gap(a, b))
}

/// Whether pieces with disjoint interiors cover the whole area. Every piece has coordinates, so an
/// area that reaches past the coordinate range is never covered.
fn covered(area: &Area, pieces: &[Area]) -> bool {
    let (x, y) = (area.x, area.y);
    if x.length() <= 0 || y.length() <= 0 {
        return true;
    }
    let (least, most) = (i128::from(Coord::MIN), i128::from(Coord::MAX));
    if x.lo < least || y.lo < least || x.hi > most || y.hi > most {
        return false;
    }
    // Both sides are below 2^64, so their product fits in u128.
    let size = |x: Span, y: Span| x.length().max(0).unsigned_abs() * y.length().max(0).unsigned_abs();
    pieces.iter().map(|piece| size(common(piece.x, x), common(piece.y, y))).sum::<u128>() == size(x, y)
}

/// Measure a finished cell. Refuses it at the first rule it breaks, in package order, and then at the
/// first thing the declared rules can't show.
pub(crate) fn measure(
    rules: &Rules,
    shapes: &[Shape],
    pins: &[GeneratedPin],
    islands: &BTreeMap<LayerId, usize>,
    channels: Option<&Channels>,
) -> Result<RuleReport> {
    let layers = Layers::new(shapes.iter().map(|shape| (shape.layer, shape.rect)))?;
    let mut report = RuleReport { measured: Vec::new(), not_drawn: Vec::new(), unchecked: Vec::new() };
    for rule in &rules.technology.rules {
        match layers.outcome(&rule.rule) {
            Outcome::Met => report.measured.push(rule.id.clone()),
            Outcome::NotDrawn => report.not_drawn.push(rule.id.clone()),
            Outcome::Unchecked(reason) => report.unchecked.push(UncheckedRule { id: rule.id.clone(), reason }),
            Outcome::Broken(reason) => {
                let names: Vec<_> = named_layers(&rule.rule).into_iter().flatten().map(|layer| rules.name(layer)).collect();
                let reason = format!("the cell would break rule {:?} on {}: {reason}", rule.id, names.join(" and "));
                return Err(Refusal::unsupported(rules.what, reason));
            }
        }
    }
    check_structure(rules, &layers, shapes, pins, islands, channels)?;
    Ok(report)
}

fn named_layers(rule: &DesignRule) -> [Option<LayerId>; 2] {
    match *rule {
        DesignRule::MinWidth { layer, .. } | DesignRule::MinArea { layer, .. } | DesignRule::Density { layer, .. } => [Some(layer), None],
        DesignRule::MinSpacing { layer, other, .. } => [Some(layer), other],
        DesignRule::MinEnclosure { inner, outer, .. } => [Some(inner), Some(outer)],
        DesignRule::MinExtension { layer, over, .. } => [Some(layer), Some(over)],
        DesignRule::Unsupported { .. } => [None, None],
    }
}

/// What the declared rules can't show. Two nets that touch would merge into one shape and keep every
/// spacing, and a via's own cut spacing isn't in the rule list.
fn check_structure(
    rules: &Rules,
    layers: &Layers,
    shapes: &[Shape],
    pins: &[GeneratedPin],
    islands: &BTreeMap<LayerId, usize>,
    channels: Option<&Channels>,
) -> Result<()> {
    let refuse = |reason: String| Err(Refusal::unsupported(rules.what, reason));
    for shape in shapes {
        let area = Area::of(&shape.rect);
        if [area.x.lo, area.x.hi, area.y.lo, area.y.hi].iter().any(|value| value.rem_euclid(rules.grid) != 0) {
            return refuse(format!("the shape at {} is off the {} nm manufacturing grid", text(&shape.rect), rules.grid));
        }
        if area.x.length() <= 0 || area.y.length() <= 0 {
            return refuse(format!("the shape at {} has no area", text(&shape.rect)));
        }
    }
    check_overlaps(rules, layers.axis, shapes)?;
    check_cuts(rules, layers, shapes)?;

    let found = |layer: LayerId| layers.layers.get(&layer).map_or(0, |layer| layer.islands.len());
    for (&layer, &expected) in islands {
        if found(layer) != expected {
            return refuse(format!("the cell has {} separate shapes on {}, not {expected}", found(layer), rules.name(layer)));
        }
    }
    // Every piece of the pins' metal holds exactly one pin island.
    let mut owners: BTreeMap<LayerId, BTreeSet<usize>> = BTreeMap::new();
    for island in pins.iter().flat_map(|pin| &pin.islands) {
        let area = Area::of(&island.area);
        let owner = layers.layers.get(&island.layer).and_then(|layer| layer.pieces.iter().find(|piece| overlaps(&piece.area, &area)));
        if !owner.is_some_and(|piece| owners.entry(island.layer).or_default().insert(piece.island)) {
            return refuse(format!("the pin at {} touches another pin", text(&island.area)));
        }
    }
    for (layer, owners) in owners {
        if owners.len() != found(layer) {
            return refuse(format!("the cell has {} separate shapes on {}, but {} pins", found(layer), rules.name(layer), owners.len()));
        }
    }

    if let Some(channels) = channels {
        let region = |layer: LayerId| layers.layers.get(&layer).map(|layer| layer.region.clone()).unwrap_or_default();
        let drawn = intersection(&region(channels.gate), &region(channels.active))?;
        if !drawn.rectangles().iter().map(Area::of).eq(channels.areas.iter().copied()) {
            return refuse("the gate doesn't cross the diffusion in exactly the channels asked for".to_owned());
        }
    }
    Ok(())
}

fn check_overlaps(rules: &Rules, axis: Axis, shapes: &[Shape]) -> Result<()> {
    let mut sorted: Vec<_> = shapes.iter().map(|shape| (shape.layer, Area::of(&shape.rect))).collect();
    sorted.sort_by_key(|(layer, area)| (*layer, area.along(axis)));
    for (index, (layer, a)) in sorted.iter().enumerate() {
        let mut near = sorted.iter().skip(index + 1).take_while(|(other, b)| other == layer && b.along(axis).lo < a.along(axis).hi);
        if let Some((_, b)) = near.find(|(_, b)| overlaps(a, b)) {
            let reason = format!("the shapes at {} and {} overlap on {}", area_text(a), area_text(b), rules.name(*layer));
            return Err(Refusal::unsupported(rules.what, reason));
        }
    }
    Ok(())
}

/// Every cut has its via's size, lies in that via's two layers with the declared enclosures, touches no
/// other via's bottom layer, and keeps the cut spacing of every via the cell draws on its layer.
fn check_cuts(rules: &Rules, layers: &Layers, shapes: &[Shape]) -> Result<()> {
    let refuse = |reason: String| Err(Refusal::unsupported(rules.what, reason));
    let mut cut_counts: BTreeMap<LayerId, usize> = BTreeMap::new();
    let pieces: BTreeMap<_, Vec<_>> = layers.layers.iter().map(|(&id, layer)| (id, layer.pieces.iter().map(|piece| piece.area).collect())).collect();
    let on = |layer: LayerId| pieces.get(&layer).map_or(&[][..], Vec::as_slice);
    for shape in shapes {
        let Some(via) = shape.via else { continue };
        let cut = Area::of(&shape.rect);
        let place = format!("the cut of the via {:?} at {}", via.name, text(&shape.rect));
        let size = i128::from(via.cut_size);
        if cut.x.length() != size || cut.y.length() != size || shape.layer != via.cut {
            return refuse(format!("{place} is not a {size} nm square on {}", rules.name(via.cut)));
        }
        for layer in [via.bottom, via.top] {
            let margin = rules.enclosure(via.cut, layer).unwrap_or(0);
            if !covered(&cut.grown(margin), on(layer)) {
                return refuse(format!("{place} is not enclosed by {margin} nm of {}", rules.name(layer)));
            }
        }
        let mut others = rules.vias.iter().filter(|other| other.bottom != via.bottom);
        if let Some(other) = others.find(|other| on(other.bottom).iter().any(|area| overlaps(area, &cut))) {
            return refuse(format!("{place} also touches {}", rules.name(other.bottom)));
        }
        *cut_counts.entry(via.cut).or_default() += 1;
    }
    for (id, cuts) in cut_counts {
        let Some(layer) = layers.layers.get(&id) else { continue };
        for via in rules.vias.iter().filter(|via| via.cut == id) {
            if let Some(reason) = layers.close(layer, i128::from(via.cut_spacing)) {
                return refuse(format!("the cell would break the cut spacing of the via {:?}: {reason}", via.name));
            }
        }
        if layer.islands.len() != cuts {
            return refuse(format!("{cuts} cuts on {} form {} shapes", rules.name(id), layer.islands.len()));
        }
    }
    Ok(())
}
