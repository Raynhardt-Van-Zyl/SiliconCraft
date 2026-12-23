//! Guard rings: the bulk tap of a MOS device, drawn as a closed ring.

use std::collections::BTreeMap;

use siliconcraft_geometry::{Coord, Rect};
use siliconcraft_pdk::{LayerId, MosLayout, Technology};

use crate::mos::{Roles, mos_device};
use crate::place::{Area, Block, CutRow, Group, Span, cover};
use crate::rules::{Needs, Rules};
use crate::via_array::check_area;
use crate::write::{Drawing, Terminal, write};
use crate::{CellSource, GeneratedCell, Refusal, Result};

/// The least width of the ring's band, if the device has a tap. A rule that isn't declared doesn't
/// count.
pub(crate) fn least_width(rules: &Rules, layout: &MosLayout) -> Result<Option<i128>> {
    let Some(tap) = &layout.bulk_tap else { return Ok(None) };
    let via = rules.technology.via(&tap.via)?;
    let layers = [tap.active, via.top];
    let margin = layers.into_iter().filter_map(|layer| rules.enclosure(via.cut, layer)).fold(0, i128::max);
    let widths = layers.into_iter().filter_map(|layer| rules.width(layer));
    Ok(Some(rules.up(widths.fold(i128::from(via.cut_size) + 2 * margin, i128::max))))
}

/// The four sides between two rectangles. The bottom and top sides include the corners.
fn band<'a>(layer: LayerId, outer: Area, inner: Area) -> [Block<'a>; 4] {
    let across = |lo, hi| Area::new(outer.x, Span::new(lo, hi));
    let up = |lo, hi| Area::new(Span::new(lo, hi), inner.y);
    [across(outer.y.lo, inner.y.lo), up(outer.x.lo, inner.x.lo), up(inner.x.hi, outer.x.hi), across(inner.y.hi, outer.y.hi)]
        .map(|area| Block::one(layer, area))
}

pub(crate) fn draw(
    what: &'static str,
    technology: &Technology,
    source: CellSource,
    device: &str,
    around: &Rect,
    width: Coord,
) -> Result<GeneratedCell> {
    let (device, layout) = mos_device(what, technology, device)?;
    let mut rules = Rules::new(what, technology)?;
    let roles = Roles::read(&mut rules, device, layout, layout.bulk_tap.is_some())?;
    let Some(tap) = roles.tap else {
        let reason = format!("device {:?} declares no bulk_tap, which gives a guard ring its layers: declare one in the package", device.name);
        return Err(Refusal::unsupported(what, reason));
    };
    let metal = roles.check(&rules, device, &[("bulk_tap.via", tap.active, tap.via)])?;
    let cut = tap.via.cut;

    let mut needs = Needs::new(&rules);
    for layer in [Some(tap.active), Some(metal), tap.implant, roles.well].into_iter().flatten() {
        needs.width(layer);
    }
    needs.clearance(tap.active, tap.active, false);
    needs.clearance(metal, metal, false);
    if let Some(implant) = tap.implant {
        needs.spacing(implant, implant, false);
    }
    // The ring draws no gate and no implant of the device, so nothing of its own overlaps those.
    needs.clearance(tap.active, roles.active, false);
    needs.clearance(tap.active, roles.gate, false);
    if let Some(implant) = roles.implant {
        needs.spacing(implant, tap.active, false);
    }
    if let Some(implant) = tap.implant {
        needs.spacing(implant, roles.active, tap.active == roles.active);
    }
    if let (Some(a), Some(b)) = (roles.implant, tap.implant) {
        needs.spacing(a, b, false);
    }
    let margin = needs.enclosure(cut, tap.active, false).max(needs.enclosure(cut, metal, false));
    let implant_margin = tap.implant.map_or(0, |implant| needs.enclosure(tap.active, implant, false));
    if let Some(well) = roles.well {
        needs.enclosure(tap.active, well, false);
    }
    let gap = needs.cut_gap(cut);
    needs.finish()?;

    let around = check_area(&rules, "the area inside the ring", around)?;
    let width = i128::from(width);
    let least = least_width(&rules, layout)?.unwrap_or(0);
    if width < least || width % rules.grid != 0 {
        return Err(Refusal::invalid(what, format!("ring_width must be at least {least} nm in steps of {} nm, not {width}", rules.grid)));
    }
    let size = i128::from(tap.via.cut_size);
    let Some(across) = CutRow::fit(Span::new(0, width), margin, size, gap, &rules) else {
        return Err(Refusal::invalid(what, format!("a ring {width} nm wide has no room for a contact")));
    };
    // How far the outermost cuts stay inside the band, on the side where that is less.
    let inset = across.first.min(width - across.span().hi);

    // Whatever is inside may reach the edge of `around` on any layer, so each layer of the ring keeps
    // the widest spacing that names it. For the cuts that includes the spacing of every via on their
    // layer, because the contacts inside need not be the tap's via.
    let other_cuts = technology.vias.iter().filter(|other| other.cut == cut).map(|other| rules.up(i128::from(other.cut_spacing)));
    let cut_distance = other_cuts.fold(rules.widest_spacing(cut), i128::max) - inset;
    let implant_margin = tap.implant.map_or(0, |implant| {
        let metal_margin = rules.enclosure(metal, implant).unwrap_or(0);
        let cut_margin = rules.enclosure(cut, implant).unwrap_or(0) - inset;
        implant_margin.max(metal_margin).max(cut_margin)
    });
    let implant_distance = tap.implant.map_or(0, |implant| rules.widest_spacing(implant) + implant_margin);
    let distance = rules.widest_spacing(tap.active).max(rules.widest_spacing(metal)).max(cut_distance).max(implant_distance);
    let inner = around.grown(distance);
    let outer = inner.grown(width);
    let mut blocks = Vec::new();
    blocks.extend(band(tap.active, outer, inner));
    blocks.extend(band(metal, outer, inner));
    if let Some(implant) = tap.implant {
        let missing = rules.width(implant).unwrap_or(0) - (width + 2 * implant_margin);
        blocks.extend(band(implant, outer.grown(implant_margin + missing.max(0)), inner.grown(-implant_margin)));
    }

    // A block of cuts in every corner, and as many more as fit between two corners. The distance above
    // leaves more than two cut spacings there.
    let corners =
        |outer: Span, inner: Span| [CutRow { first: outer.lo + across.first, ..across }, CutRow { first: inner.hi + across.first, ..across }];
    let (columns, rows) = (corners(outer.x, inner.x), corners(outer.y, inner.y));
    let between = |[low, high]: [CutRow; 2]| CutRow::fit(Span::new(low.span().hi, high.first), gap, size, gap, &rules);
    for row in rows {
        blocks.extend(columns.into_iter().chain(between(columns)).map(|column| Block::cuts(tap.via, column, row)));
    }
    if let Some(row) = between(rows) {
        blocks.extend(columns.map(|column| Block::cuts(tap.via, column, row)));
    }
    if let Some(well) = roles.well {
        // Filled, so the ring contacts the well that the devices inside sit in.
        let area = cover(&rules, well, &Group::of(&blocks), &[])?;
        blocks.push(Block::one(well, area));
    }

    let name = device.terminals.get(3).cloned().unwrap_or_default();
    let bottom = Area::new(outer.x, Span::new(outer.y.lo, inner.y.lo));
    let islands = [Some(tap.active), Some(metal), tap.implant, roles.well].into_iter().flatten().map(|layer| (layer, 1));
    let terminals = vec![Terminal { name, layer: metal, areas: vec![bottom] }];
    write(&rules, source, Drawing { blocks, terminals, islands: BTreeMap::from_iter(islands), channels: None })
}
