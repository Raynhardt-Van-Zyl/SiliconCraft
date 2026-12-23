//! Whether the shapes on pin and label layers lie on the conductors that these layers belong to.

use std::collections::{BTreeMap, BTreeSet};

use siliconcraft_geometry::{Point, Rect};
use siliconcraft_pdk::LayerId;

use crate::expand::{Placed, PlacedPin};
use crate::tree::{Tree, around, covers_beside};
use crate::{Refusal, Result, UncoveredPin};

/// The pins that the shapes placed on their conductors do not cover whole, in the order of `pins`.
///
/// Every shape on a conductor counts, before a separation cuts it: the pin of a gate that runs across diffusion does
/// not depend on who asks. All pins together may take up to `limit` lookups of a conductor.
pub(crate) fn uncovered(what: &'static str, pins: Vec<PlacedPin>, placed: &Placed, limit: u64) -> Result<Vec<UncoveredPin>> {
    let mut on: BTreeMap<LayerId, Vec<(Rect, usize)>> = BTreeMap::new();
    let conductors: BTreeSet<LayerId> = pins.iter().map(|pin| pin.conductor).collect();
    if conductors.is_empty() {
        return Ok(Vec::new());
    }
    for (node, shape) in placed.shapes.iter().enumerate() {
        if conductors.contains(&shape.layer) {
            let pieces = placed.starts[node]..placed.starts[node + 1];
            on.entry(shape.layer).or_default().extend(pieces.map(|piece| (placed.pieces[piece], piece)));
        }
    }
    let sheets: BTreeMap<LayerId, Tree> = on.into_iter().map(|(layer, items)| (layer, Tree::new(items))).collect();

    let mut lookups = 0;
    let mut find = |layer: LayerId, corner: Point| {
        lookups += 1;
        if lookups > limit {
            let reason = format!("checking that every pin lies on its conductor takes more than the limit of {limit} lookups");
            return Err(Refusal::unsupported(what, reason));
        }
        let piece = sheets.get(&layer).and_then(|sheet| sheet.find(|rect| covers_beside(rect, corner, true, true)));
        Ok(piece.map(|piece| placed.pieces[piece]))
    };
    let mut found = Vec::new();
    for PlacedPin { placed: pin, conductor, pieces } in pins {
        let mut gap: Option<Point> = None;
        for piece in &pieces {
            if let Some(other) = first_gap(piece, |corner| find(conductor, corner))? {
                gap = Some(gap.map_or(other, |gap| if (other.y, other.x) < (gap.y, gap.x) { other } else { gap }));
            }
        }
        if let (Some(gap), Some(bounds)) = (gap, around(pieces.into_iter())) {
            found.push(UncoveredPin { pin, conductor, bounds, gap });
        }
    }
    Ok(found)
}

/// The lower left corner of the lowest, then leftmost unit square of the rectangle that nothing covers. `find` gives
/// a rectangle that covers the square with this corner.
///
/// The rectangle is covered up to `y`, and in the row above also from its left side to `x`. What `find` gives moves
/// `x` on. The row goes up to the lowest top of what covers it, so each row is covered whole before the next one
/// starts, and the answer does not depend on which of several rectangles `find` gives.
fn first_gap(rect: &Rect, mut find: impl FnMut(Point) -> Result<Option<Rect>>) -> Result<Option<Point>> {
    let mut y = rect.min.y;
    while y < rect.max.y {
        let (mut x, mut top) = (rect.min.x, rect.max.y);
        while x < rect.max.x {
            let corner = Point { x, y };
            let Some(cover) = find(corner)? else {
                return Ok(Some(corner));
            };
            // A cover of the square reaches beyond its corner in both directions, so both loops go on.
            (x, top) = (cover.max.x, top.min(cover.max.y));
        }
        y = top;
    }
    Ok(None)
}
