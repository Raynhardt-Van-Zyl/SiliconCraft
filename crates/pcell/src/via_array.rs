//! Arrays of one via filling an area.

use std::collections::BTreeMap;

use siliconcraft_geometry::Rect;
use siliconcraft_pdk::{Technology, ViaDef};

use crate::place::{Area, Block, CutRow};
use crate::rules::{Needs, Rules};
use crate::write::{Drawing, write};
use crate::{CellSource, GeneratedCell, Refusal, Result};

/// The least width and height of an array. A rule that isn't declared doesn't count.
pub(crate) fn least_side(rules: &Rules, via: &ViaDef) -> i128 {
    let layers = [via.bottom, via.top];
    let margin = layers.into_iter().filter_map(|layer| rules.enclosure(via.cut, layer)).fold(0, i128::max);
    let widths = layers.into_iter().filter_map(|layer| rules.width(layer));
    rules.up(widths.fold(i128::from(via.cut_size) + 2 * margin, i128::max))
}

/// Refuse an area that can't be drawn as it was given.
pub(crate) fn check_area(rules: &Rules, name: &str, rect: &Rect) -> Result<Area> {
    let area = Area::of(rect);
    if area.x.length() <= 0 || area.y.length() <= 0 {
        return Err(Refusal::invalid(rules.what, format!("{name} must have a positive width and height, not {rect:?}")));
    }
    if [area.x.lo, area.x.hi, area.y.lo, area.y.hi].iter().any(|value| value.rem_euclid(rules.grid) != 0) {
        return Err(Refusal::invalid(rules.what, format!("{name} must lie on the {} nm manufacturing grid, not {rect:?}", rules.grid)));
    }
    Ok(area)
}

pub(crate) fn draw(what: &'static str, technology: &Technology, source: CellSource, via: &str, area: &Rect) -> Result<GeneratedCell> {
    let mut rules = Rules::new(what, technology)?;
    let via = rules.draw_via(via)?;
    let mut needs = Needs::new(&rules);
    needs.width(via.bottom);
    needs.width(via.top);
    let margin = needs.enclosure(via.cut, via.bottom, false).max(needs.enclosure(via.cut, via.top, false));
    let gap = needs.cut_gap(via.cut);
    needs.finish()?;

    let pads = check_area(&rules, "the area", area)?;
    let least = least_side(&rules, via);
    let row = |span| CutRow::fit(span, margin, i128::from(via.cut_size), gap, &rules);
    let (Some(columns), Some(rows), true) = (row(pads.x), row(pads.y), pads.x.length().min(pads.y.length()) >= least) else {
        let reason = format!("one {:?} needs an area of {least} by {least} nm, not {} by {} nm", via.name, pads.x.length(), pads.y.length());
        return Err(Refusal::invalid(what, reason));
    };
    let blocks = vec![Block::one(via.bottom, pads), Block::one(via.top, pads), Block::cuts(via, columns, rows)];
    write(&rules, source, Drawing { blocks, terminals: Vec::new(), islands: BTreeMap::from([(via.bottom, 1), (via.top, 1)]), channels: None })
}
