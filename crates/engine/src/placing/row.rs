//! Where new cells go when nobody says: side by side, right of everything in the layout.

use std::collections::BTreeSet;

use siliconcraft_geometry::{Coord, Rect};
use siliconcraft_pdk::{DesignRule, Technology};

use crate::{LayerId, Point, Refusal, Result, Transform, UnsupportedRule, drc};

const WHAT: &str = "engine::Session::place_layouts";

/// The distance that the declared rules ask for between two cells, and what asks for it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Needed {
    pub distance: Coord,
    /// The rule or the via. `None` if nothing does, and the distance is one step of the grid.
    pub from: Option<String>,
}

/// The largest spacing that names a layer of the new cells. So boxes this far apart keep every spacing rule, whatever is
/// drawn at their edges.
pub(super) fn needed(technology: &Technology, drawn: &BTreeSet<LayerId>) -> Result<Needed> {
    let from_rules = technology.rules.iter().filter_map(|rule| match &rule.rule {
        DesignRule::MinSpacing { layer, other, spacing, .. } if drawn.contains(layer) || other.is_some_and(|other| drawn.contains(&other)) => {
            Some((*spacing, format!("rule {:?}", rule.id)))
        }
        _ => None,
    });
    let from_vias = technology.vias.iter().filter(|via| drawn.contains(&via.cut)).map(|via| (via.cut_spacing, format!("via {:?}", via.name)));
    let mut most: Option<(Coord, String)> = None;
    for (spacing, from) in from_rules.chain(from_vias) {
        if spacing > most.as_ref().map_or(0, |(most, _)| *most) {
            most = Some((spacing, from));
        }
    }
    let (spacing, from) = most.unzip();
    let distance = up(i128::from(spacing.unwrap_or(0)), technology.grid)?.max(technology.grid);
    Ok(Needed { distance, from })
}

/// The next free place of the row.
#[derive(Debug, Clone, Copy)]
pub(super) struct Row {
    left: i128,
    bottom: i128,
    distance: Coord,
    grid: Coord,
}

impl Row {
    /// Behind what the layout has already. In an empty one the row begins at the origin.
    pub fn behind(drawn: Option<Rect>, distance: Coord, grid: Coord) -> Self {
        let (left, bottom) = drawn.map_or((0, 0), |drawn| (i128::from(drawn.max.x) + i128::from(distance), i128::from(drawn.min.y)));
        Self { left, bottom, distance, grid }
    }

    /// Where a cell with these bounds goes, unturned. Its lower left corner is at the free place, or less than one step of the
    /// grid above or right of it, because its origin is on the grid.
    pub fn place(&mut self, bounds: &Rect) -> Result<Transform> {
        let x = up(self.left - i128::from(bounds.min.x), self.grid)?;
        let y = up(self.bottom - i128::from(bounds.min.y), self.grid)?;
        self.left = i128::from(x) + i128::from(bounds.max.x) + i128::from(self.distance);
        Ok(Transform { offset: Point { x, y }, ..Transform::default() })
    }
}

/// Round up to the grid.
fn up(value: i128, grid: Coord) -> Result<Coord> {
    let grid = i128::from(grid);
    if grid <= 0 {
        return Err(Refusal::invalid(WHAT, format!("the grid of the technology is {grid} nm")));
    }
    // The values here are sums of a few coordinates, far from the limits of i128.
    let rounded = value + (-value).rem_euclid(grid);
    Coord::try_from(rounded).map_err(|_| Refusal::overflow(WHAT))
}

/// The drawn layers whose distance to the next cell nobody checks, and the rules that nobody checks.
pub(super) fn unchecked(technology: &Technology, drawn: &BTreeSet<LayerId>) -> (Vec<String>, Vec<UnsupportedRule>) {
    let has_spacing = |layer: LayerId| {
        let is_cut = technology.vias.iter().any(|via| via.cut == layer);
        is_cut
            || technology.rules.iter().any(|rule| match &rule.rule {
                DesignRule::MinSpacing { layer: first, other, .. } => *first == layer && other.is_none_or(|other| other == layer),
                _ => false,
            })
    };
    let layers = technology.layers.iter().filter(|layer| drawn.contains(&layer.id) && !has_spacing(layer.id));
    (layers.map(|layer| layer.name.clone()).collect(), drc::coverage(technology).unsupported)
}

#[cfg(test)]
mod tests;
