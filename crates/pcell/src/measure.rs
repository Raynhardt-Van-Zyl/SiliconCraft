//! The final check: asks native DRC whether the written rectangles keep every declared rule, and compares them
//! with the structure the cell must have. It takes the raw values of the rules, not the rounded ones the drawing
//! used, so a mistake in the drawing can't hide here.
//!
//! No rule is measured here. A second measurement would accept or refuse other cells than DRC does later.

use std::collections::{BTreeMap, BTreeSet};
use std::rc::Rc;

use siliconcraft_drc::{RuleCheck, check_rule};
use siliconcraft_geometry::{Coord, Rect, Region, intersection};
use siliconcraft_pdk::{DesignRule, LayerId, Permission, ViaDef};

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

/// One rectangle of a merged layer.
struct Piece {
    area: Area,
    /// Pieces of one island are connected by shared edges.
    island: usize,
}

/// The merged geometry of one layer.
struct Layer {
    region: Rc<Region>,
    pieces: Vec<Piece>,
    islands: usize,
}

/// The merged layers of one cell.
struct Layers(BTreeMap<LayerId, Layer>);

impl Layers {
    fn new(shapes: &[Shape]) -> Result<Self> {
        let mut drawn: BTreeMap<LayerId, Vec<Rect>> = BTreeMap::new();
        for shape in shapes {
            drawn.entry(shape.layer).or_default().push(shape.rect);
        }
        let mut layers = BTreeMap::new();
        for (id, rectangles) in drawn {
            let region = Region::from_rectangles(rectangles)?;
            let islands = region.islands();
            let pieces = islands.iter().enumerate();
            let pieces =
                pieces.flat_map(|(island, shape)| shape.rectangles().iter().map(move |rect| Piece { area: Area::of(rect), island })).collect();
            layers.insert(id, Layer { region: Rc::new(region), pieces, islands: islands.len() });
        }
        Ok(Self(layers))
    }

    fn has(&self, layer: LayerId) -> bool {
        self.0.contains_key(&layer)
    }

    fn region(&self, layer: LayerId) -> Rc<Region> {
        self.0.get(&layer).map(|layer| Rc::clone(&layer.region)).unwrap_or_default()
    }

    fn pieces(&self, layer: LayerId) -> &[Piece] {
        self.0.get(&layer).map_or(&[], |layer| &layer.pieces)
    }

    fn islands(&self, layer: LayerId) -> usize {
        self.0.get(&layer).map_or(0, |layer| layer.islands)
    }

    /// What native DRC says about a rule, which has this name in a refusal.
    fn check(&self, rules: &Rules, name: &str, rule: &DesignRule) -> Result<Outcome> {
        let checked = check_rule(rule, |layer| Ok(self.region(layer)));
        match checked.map_err(|refusal| Refusal::unsupported(rules.what, format!("{name} can't be checked on this cell: {refusal}")))? {
            RuleCheck::NotChecked { reason } => Ok(Outcome::Unchecked(reason)),
            RuleCheck::Checked { breaches, .. } => Ok(breaches.into_iter().next().map_or(Outcome::Met, |breach| {
                let place = breach.markers.first().map(|marker| format!(" at {}", text(marker)));
                Outcome::Broken(format!("{}: {}", place.unwrap_or_default(), breach.message))
            })),
        }
    }
}

/// What DRC says about a rule.
#[derive(PartialEq, Eq)]
enum Outcome {
    Met,
    /// The rule can't be checked, for this reason.
    Unchecked(String),
    /// Where the first breach is and what was measured there.
    Broken(String),
}

fn overlaps(a: &Area, b: &Area) -> bool {
    common(a.x, b.x).length() > 0 && common(a.y, b.y).length() > 0
}

fn common(a: Span, b: Span) -> Span {
    Span::new(a.lo.max(b.lo), a.hi.min(b.hi))
}

/// Whether pieces with disjoint interiors cover the whole area. Every piece has coordinates, so an
/// area that reaches past the coordinate range is never covered.
fn covered(area: &Area, pieces: &[Piece]) -> bool {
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
    pieces.iter().map(|piece| size(common(piece.area.x, x), common(piece.area.y, y))).sum::<u128>() == size(x, y)
}

/// Check a finished cell. Refuses it with every rule it breaks, in package order, and then at the first thing the
/// declared rules can't show.
pub(crate) fn measure(
    rules: &Rules,
    shapes: &[Shape],
    pins: &[GeneratedPin],
    islands: &BTreeMap<LayerId, usize>,
    channels: Option<&Channels>,
) -> Result<RuleReport> {
    let layers = Layers::new(shapes)?;
    let mut report = RuleReport { measured: Vec::new(), not_drawn: Vec::new(), unchecked: Vec::new() };
    let mut broken = Vec::new();
    for rule in &rules.technology.rules {
        let named = || named_layers(&rule.rule).into_iter().flatten();
        let name = format!("rule {:?}", rule.id);
        match layers.check(rules, &name, &rule.rule)? {
            Outcome::Unchecked(reason) => report.unchecked.push(UncheckedRule { id: rule.id.clone(), reason }),
            Outcome::Met if named().all(|layer| layers.has(layer)) => report.measured.push(rule.id.clone()),
            Outcome::Met => report.not_drawn.push(rule.id.clone()),
            Outcome::Broken(breach) => {
                let names: Vec<_> = named().map(|layer| rules.name(layer)).collect();
                let mut reason = format!("{name} on {}{breach}", names.join(" and "));
                if let Some((field, permitting)) = permitting(&rule.rule)
                    && layers.check(rules, &name, &permitting)? == Outcome::Met
                {
                    reason += &format!(". Only {field} = \"allowed\" in that rule lets this cell pass it");
                }
                broken.push(reason);
            }
        }
    }
    if !broken.is_empty() {
        return Err(Refusal::unsupported(rules.what, format!("the cell would break {}", broken.join(". It would also break "))));
    }
    check_structure(rules, &layers, shapes, pins, islands, channels)?;
    Ok(report)
}

/// The same rule with the permission that it doesn't give, and the name of that field.
fn permitting(rule: &DesignRule) -> Option<(&'static str, DesignRule)> {
    match *rule {
        DesignRule::MinSpacing { layer, other, overlap: Permission::Forbidden, spacing } => {
            Some(("overlap", DesignRule::MinSpacing { layer, other, overlap: Permission::Allowed, spacing }))
        }
        DesignRule::MinEnclosure { inner, outer, inner_beside_outer: Permission::Forbidden, enclosure } => {
            Some(("inner_beside_outer", DesignRule::MinEnclosure { inner, outer, inner_beside_outer: Permission::Allowed, enclosure }))
        }
        _ => None,
    }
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
    check_overlaps(rules, shapes)?;
    check_cuts(rules, layers, shapes)?;

    for (&layer, &expected) in islands {
        let found = layers.islands(layer);
        if found != expected {
            return refuse(format!("the cell has {found} separate shapes on {}, not {expected}", rules.name(layer)));
        }
    }
    // Every piece of the pins' metal holds exactly one pin island.
    let mut owners: BTreeMap<LayerId, BTreeSet<usize>> = BTreeMap::new();
    for island in pins.iter().flat_map(|pin| &pin.islands) {
        let area = Area::of(&island.area);
        let owner = layers.pieces(island.layer).iter().find(|piece| overlaps(&piece.area, &area));
        if !owner.is_some_and(|piece| owners.entry(island.layer).or_default().insert(piece.island)) {
            return refuse(format!("the pin at {} touches another pin", text(&island.area)));
        }
    }
    for (layer, owners) in owners {
        let found = layers.islands(layer);
        if owners.len() != found {
            return refuse(format!("the cell has {found} separate shapes on {}, but {} pins", rules.name(layer), owners.len()));
        }
    }

    if let Some(channels) = channels {
        let drawn = intersection(&layers.region(channels.gate), &layers.region(channels.active))?;
        if !drawn.rectangles().iter().map(Area::of).eq(channels.areas.iter().copied()) {
            return refuse("the gate doesn't cross the diffusion in exactly the channels asked for".to_owned());
        }
    }
    Ok(())
}

/// The rectangles of one layer are disjoint. They are compared along the longer side of the cell, where few of
/// them share a position.
fn check_overlaps(rules: &Rules, shapes: &[Shape]) -> Result<()> {
    let mut sorted: Vec<_> = shapes.iter().map(|shape| (shape.layer, Area::of(&shape.rect))).collect();
    let bounds = sorted.iter().map(|&(_, area)| area).reduce(Area::union);
    let axis = if bounds.is_some_and(|bounds| bounds.x.length() >= bounds.y.length()) { Axis::X } else { Axis::Y };
    sorted.sort_by_key(|(layer, area)| (*layer, area.along(axis)));
    for (index, (layer, a)) in sorted.iter().enumerate() {
        let mut near = sorted.iter().skip(index + 1).take_while(|(other, b)| other == layer && b.along(axis).lo < a.along(axis).hi);
        if let Some((_, b)) = near.find(|(_, b)| overlaps(a, b)) {
            let place = |area: &Area| format!("({}, {}, {}, {})", area.x.lo, area.y.lo, area.x.hi, area.y.hi);
            let reason = format!("the shapes at {} and {} overlap on {}", place(a), place(b), rules.name(*layer));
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
            if !covered(&cut.grown(margin), layers.pieces(layer)) {
                return refuse(format!("{place} is not enclosed by {margin} nm of {}", rules.name(layer)));
            }
        }
        let mut others = rules.vias.iter().filter(|other| other.bottom != via.bottom);
        if let Some(other) = others.find(|other| layers.pieces(other.bottom).iter().any(|piece| overlaps(&piece.area, &cut))) {
            return refuse(format!("{place} also touches {}", rules.name(other.bottom)));
        }
        *cut_counts.entry(via.cut).or_default() += 1;
    }
    for (id, cuts) in cut_counts {
        for via in rules.vias.iter().filter(|via| via.cut == id) {
            let spacing = DesignRule::MinSpacing { layer: id, other: None, overlap: Permission::Forbidden, spacing: via.cut_spacing };
            let name = format!("the cut spacing of the via {:?}", via.name);
            if let Outcome::Broken(breach) = layers.check(rules, &name, &spacing)? {
                return refuse(format!("the cell would break {name}{breach}"));
            }
        }
        let found = layers.islands(id);
        if found != cuts {
            return refuse(format!("{cuts} cuts on {} form {found} shapes", rules.name(id)));
        }
    }
    Ok(())
}
