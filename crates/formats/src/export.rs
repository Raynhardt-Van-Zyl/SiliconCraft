//! What the exports of a layout check in the same way, whatever the format.

use std::cmp::Reverse;
use std::collections::{BTreeMap, BTreeSet};

use siliconcraft_database::{CellId, CellView, Database, Instance, Shape, ShapeId, ViewKind};
use siliconcraft_geometry::{Path, Polygon, Rect};
use siliconcraft_pdk::{GdsLayer, LayerId};

use crate::{Refusal, Result};

/// The layout of a cell.
pub(crate) fn layout<'a>(what: &'static str, database: &'a Database, cell: CellId) -> Result<&'a CellView> {
    let view = database.find_view(cell, ViewKind::Layout)?.ok_or_else(|| {
        let name = database.cell(cell).map(|cell| cell.name.as_str()).unwrap_or_default();
        Refusal::invalid(what, format!("cell {name:?} has no layout view"))
    })?;
    database.view(view)
}

/// The layout of the cell `top` and of every cell that it places, directly or not, with their names. Masters come
/// before their placements, and the order of otherwise unrelated cells is always the same.
pub(crate) fn reachable<'a>(what: &'static str, database: &'a Database, top: &CellView) -> Result<Vec<(&'a str, &'a CellView)>> {
    let mut layouts = database
        .hierarchy(top.id)?
        .into_iter()
        .map(|(cell, depth)| Ok((depth, database.cell(cell)?.name.as_str(), layout(what, database, cell)?)))
        .collect::<Result<Vec<_>>>()?;
    layouts.sort_unstable_by_key(|&(depth, name, _)| (Reverse(depth), name));
    Ok(layouts.into_iter().map(|(_, name, view)| (name, view)).collect())
}

/// The names and layer numbers that one file uses, to refuse two things that would become one.
pub(crate) struct Used<'a> {
    what: &'static str,
    names: BTreeSet<&'a str>,
    layer_map: &'a BTreeMap<LayerId, GdsLayer>,
    layers: BTreeMap<GdsLayer, LayerId>,
}

impl<'a> Used<'a> {
    pub(crate) fn new(what: &'static str, layer_map: &'a BTreeMap<LayerId, GdsLayer>) -> Self {
        Self { what, names: BTreeSet::new(), layer_map, layers: BTreeMap::new() }
    }

    /// Check a cell before it is written. `kind` is what the format calls the name.
    pub(crate) fn cell(&mut self, kind: &str, name: &'a str, view: &CellView) -> Result<()> {
        if !self.names.insert(name) {
            return Err(Refusal::invalid(self.what, format!("reachable cells share the {kind} name {name:?}")));
        }
        if !view.nets.is_empty() || !view.ports.is_empty() {
            return Err(Refusal::unsupported(self.what, format!("layout {name:?} contains nets or ports")));
        }
        Ok(())
    }

    /// The numbers that the layer map gives a shape.
    pub(crate) fn mapped(&self, shape: &Shape) -> Result<GdsLayer> {
        let unmapped = || Refusal::invalid(self.what, format!("shape {:?} uses unmapped layer {:?}", shape.id, shape.layer));
        self.layer_map.get(&shape.layer).copied().ok_or_else(unmapped)
    }

    /// Take the numbers for the layer of the shape. No other native layer may have them.
    pub(crate) fn layer(&mut self, shape: &Shape, layer: GdsLayer) -> Result<()> {
        match self.layers.insert(layer, shape.layer) {
            Some(previous) if previous != shape.layer => {
                Err(Refusal::invalid(self.what, format!("native layers {previous:?} and {:?} both map to {layer:?}", shape.layer)))
            }
            _ => Ok(()),
        }
    }
}

pub(crate) fn check_rectangle(what: &'static str, id: ShapeId, Rect { min, max }: Rect) -> Result<()> {
    if min.x >= max.x || min.y >= max.y {
        return Err(Refusal::invalid(what, format!("shape {id:?} has a rectangle without positive area")));
    }
    Ok(())
}

pub(crate) fn check_vertices(what: &'static str, id: ShapeId, Polygon { points }: &Polygon) -> Result<()> {
    if points.len() < 3 || points.first() == points.last() || points.windows(2).any(|edge| edge[0] == edge[1]) {
        return Err(Refusal::invalid(what, format!("shape {id:?} must have at least three vertices and no zero-length polygon edges")));
    }
    Ok(())
}

pub(crate) fn check_boundary(what: &'static str, id: ShapeId, polygon: &Polygon) -> Result<()> {
    if polygon.signed_area2()? == 0 || !polygon.is_simple()? {
        return Err(Refusal::invalid(what, format!("shape {id:?} is a degenerate or non-simple polygon")));
    }
    Ok(())
}

pub(crate) fn check_length(what: &'static str, id: ShapeId, path: &Path) -> Result<()> {
    if path.points.len() < 2 {
        return Err(Refusal::unsupported(what, format!("shape {id:?} is a path with fewer than two points")));
    }
    Ok(())
}

pub(crate) fn check_width(what: &'static str, id: ShapeId, path: &Path) -> Result<()> {
    if path.width < 0 {
        return Err(Refusal::invalid(what, format!("shape {id:?} is a path of negative width {}", path.width)));
    }
    Ok(())
}

pub(crate) fn check_instance(what: &'static str, instance: &Instance) -> Result<()> {
    if !instance.parameters.is_empty() {
        return Err(Refusal::unsupported(what, format!("instance {:?} has parameters", instance.id)));
    }
    Ok(())
}
