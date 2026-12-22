//! Turns a finished drawing into a cell: counts it, writes the rectangles in order, finds the pins and
//! has the result measured.

use std::collections::BTreeMap;

use siliconcraft_database::Geometry;
use siliconcraft_geometry::Rect;
use siliconcraft_pdk::LayerId;

use crate::measure::{self, Shape};
use crate::place::{Area, Block, count};
use crate::rules::Rules;
use crate::{CellSource, GeneratedCell, GeneratedPin, MAX_SHAPES, PinIsland, Refusal, Result};

/// A drawing in folded blocks, with what must be true of its finished shapes.
pub(crate) struct Drawing<'a> {
    pub blocks: Vec<Block<'a>>,
    /// In the order the pins are listed.
    pub terminals: Vec<Terminal>,
    /// How many connected pieces a layer must have. A layer that isn't listed isn't counted.
    pub islands: BTreeMap<LayerId, usize>,
    pub channels: Option<Channels>,
}

/// A terminal and the metal rectangle that stands for each of its connected pieces.
pub(crate) struct Terminal {
    pub name: String,
    pub layer: LayerId,
    pub areas: Vec<Area>,
}

/// Exactly where gate and active must overlap, from left to right.
pub(crate) struct Channels {
    pub gate: LayerId,
    pub active: LayerId,
    pub areas: Vec<Area>,
}

/// Refuse a cell with too many rectangles. The count may be a lower bound.
pub(crate) fn check_size(what: &'static str, shapes: i128) -> Result<()> {
    if shapes > MAX_SHAPES as i128 {
        return Err(Refusal::unsupported(what, format!("the cell needs at least {shapes} rectangles, more than the limit of {MAX_SHAPES}")));
    }
    Ok(())
}

/// Write the drawing. The cell is refused if it breaks a declared rule.
pub(crate) fn write(rules: &Rules, source: CellSource, drawing: Drawing) -> Result<GeneratedCell> {
    check_size(rules.what, count(&drawing.blocks))?;
    let mut shapes = Vec::new();
    for block in drawing.blocks {
        for area in block.areas() {
            shapes.push(Shape { layer: block.layer, rect: area.to_rect(rules.what)?, via: block.via });
        }
    }
    shapes.sort_by_key(|shape| key(shape.layer, &shape.rect));

    let mut pins = Vec::with_capacity(drawing.terminals.len());
    for terminal in drawing.terminals {
        let mut islands = Vec::with_capacity(terminal.areas.len());
        for area in terminal.areas {
            let rect = area.to_rect(rules.what)?;
            let shape = shapes
                .binary_search_by_key(&key(terminal.layer, &rect), |shape| key(shape.layer, &shape.rect))
                .map_err(|_| Refusal::unsupported(rules.what, format!("the pin {:?} has no metal at {}", terminal.name, measure::text(&rect))))?;
            islands.push(PinIsland { shape, layer: terminal.layer, area: rect });
        }
        pins.push(GeneratedPin { name: terminal.name, islands });
    }

    let report = measure::measure(rules, &shapes, &pins, &drawing.islands, drawing.channels.as_ref())?;
    let shapes = shapes.into_iter().map(|Shape { layer, rect, .. }| (layer, Geometry::Rect(rect))).collect();
    Ok(GeneratedCell { source, shapes, pins, rules: report })
}

/// Shapes are in order of layer ID, then bottom, left, top and right.
fn key(layer: LayerId, rect: &Rect) -> (LayerId, i64, i64, i64, i64) {
    (layer, rect.min.y, rect.min.x, rect.max.y, rect.max.x)
}
