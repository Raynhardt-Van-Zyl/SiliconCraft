//! The part of a layer that lies over other geometry, where the layer may have sloped edges elsewhere.

use std::collections::btree_map::Entry;
use std::collections::{BTreeMap, BTreeSet};

use siliconcraft_database::{CellId, CellView, Database, Geometry, Shape, ShapeId, ViewId};
use siliconcraft_geometry::{AngleClass, PartIn, Point, Polygon, Rect, Region, Side, Slabs, decompose_rectangles, intersection, union};
use siliconcraft_pdk::LayerId;
use siliconcraft_spatial::RTree;

use crate::layers::{hierarchy_views, name_first, placed_outline, placement_count, visit_placed};
use crate::{Refusal, Result, layout_view};

/// How much one query may cut out.
#[derive(Clone, Copy)]
struct Limits {
    /// Pieces of sloped polygons in the rectangles of the region.
    parts: usize,
    /// Pieces compared with rectangles that their boxes meet. This takes a few seconds.
    compared: usize,
}

const LIMITS: Limits = Limits { parts: 1 << 22, compared: 1 << 26 };

/// A polygon with a sloped edge, as it is drawn in its cell.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SlopedShape {
    pub shape: ShapeId,
    pub cell: CellId,
    /// Its first sloped edge, in the coordinates of the cell.
    pub edge: [Point; 2],
}

fn sloped_edge(shape: &Shape) -> Option<[Point; 2]> {
    let Geometry::Polygon(polygon) = &shape.geometry else {
        return None;
    };
    let points = &polygon.points;
    let mut edges = points.iter().zip(points.iter().cycle().skip(1));
    edges.find(|(from, to)| from.x != to.x && from.y != to.y).map(|(&from, &to)| [from, to])
}

/// The first polygon with a sloped edge on a layer of a layout or of a cell that is placed under it. Cells come before
/// those they place. A cell that only an array without elements places does not count.
pub fn first_sloped_shape(database: &Database, view: ViewId, layer: LayerId) -> Result<Option<SlopedShape>> {
    const WHAT: &str = "layout::first_sloped_shape";
    let top = layout_view(database, view, WHAT)?;
    let mut placed = BTreeSet::from([top.cell]);
    for view in hierarchy_views(database, top, WHAT)?.into_iter().rev() {
        if !placed.contains(&view.cell) {
            continue;
        }
        let on_layer = view.shapes.values().filter(|shape| shape.layer == layer);
        if let Some((shape, edge)) = on_layer.filter_map(|shape| Some((shape.id, sloped_edge(shape)?))).next() {
            return Ok(Some(SlopedShape { shape, cell: view.cell, edge }));
        }
        placed.extend(view.instances.values().filter(|instance| placement_count(instance) != 0).map(|instance| instance.master));
    }
    Ok(None)
}

/// The part of a layer and its placed hierarchy that lies in `over`, in the top layout's coordinates. It is that of
/// [`merged_layer`](crate::merged_layer), but the polygons on the layer may have edges at any angle beside `over`.
///
/// A sloped edge that runs through the inside of `over` is refused with its shape, even where another shape of the layer
/// covers it. It may touch the boundary. The other refusals are those of `merged_layer`. Besides that, the sloped polygons
/// may have at most 2^22 pieces in the rectangles of `over`, and at most 2^26 pairs of the two whose boxes meet.
pub fn layer_over(database: &Database, view: ViewId, layer: LayerId, over: &Region) -> Result<Region> {
    layer_over_within(database, view, layer, over, LIMITS)
}

fn layer_over_within(database: &Database, view: ViewId, layer: LayerId, over: &Region, limits: Limits) -> Result<Region> {
    const WHAT: &str = "layout::layer_over";
    let top = layout_view(database, view, WHAT)?;
    let is_sloped = |polygon: &Polygon| polygon.angle_class().is_ok_and(|class| class != AngleClass::Manhattan);
    let name = |refusal| {
        let problem = |polygon: &Polygon| if is_sloped(polygon) { Slabs::new(polygon).err() } else { decompose_rectangles(polygon).err() };
        name_first(database, top, &[layer], WHAT, refusal, problem)
    };
    let (mut upright, mut sloped) = (Vec::new(), Vec::new());
    // Each polygon is divided once, however often it is placed.
    let mut divided = BTreeMap::new();
    visit_placed(database, top, &[layer], WHAT, |shape, view, to_top| {
        match &shape.geometry {
            Geometry::Polygon(polygon) if is_sloped(polygon) => {
                if let Entry::Vacant(entry) = divided.entry(shape.id) {
                    entry.insert(Slabs::new(polygon).map_err(name)?);
                }
                sloped.push((shape, view, *to_top));
            }
            _ => upright.extend(placed_outline(shape, to_top).map_err(name)?),
        }
        Ok(())
    })?;
    let upright = intersection(&Region::from_polygons(upright).map_err(name)?, over)?;
    if sloped.is_empty() {
        return Ok(upright);
    }

    let rectangles = over.rectangles();
    let index = RTree::bulk_load(rectangles.iter().enumerate().map(|(key, &bbox)| siliconcraft_spatial::Entry { bbox, key }).collect())?;
    let (mut parts, mut compared) = (Vec::new(), 0);
    let too_many = |what: &str, limit: usize| {
        let reason = format!("the polygons with sloped edges on layer {} have more than the limit of {limit} {what}", layer.0);
        Refusal::unsupported(WHAT, reason)
    };
    for (shape, view, to_top) in sloped {
        let Some(slabs) = divided.get(&shape.id) else {
            continue;
        };
        for slab in slabs.placed(&to_top)? {
            let near = index.query(&slab.bounds())?;
            compared += near.len();
            if compared > limits.compared {
                return Err(too_many("pieces close to the rectangles they are cut to", limits.compared));
            }
            for area in near.into_iter().map(|at| &rectangles[at]) {
                match slab.part_in(area) {
                    PartIn::Nothing => {}
                    PartIn::Rect(part) => parts.push(part),
                    PartIn::Crossed(side) => return Err(crossed(database, view, shape, &side, area)),
                }
            }
            if parts.len() > limits.parts {
                return Err(too_many("pieces in the rectangles they are cut to", limits.parts));
            }
        }
    }
    union(&upright, &Region::from_rectangles(parts)?)
}

fn crossed(database: &Database, view: &CellView, shape: &Shape, side: &Side, area: &Rect) -> Refusal {
    let ([from, to], Rect { min, max }) = (side.ends(), area);
    let cell = database.cell(view.cell).map(|cell| cell.name.as_str()).unwrap_or_default();
    let reason = format!(
        "{:?} in cell {cell:?}: its sloped edge from ({}, {}) to ({}, {}) runs through the area from ({}, {}) to ({}, {}) that layer {} is cut to",
        shape.id, from.x, from.y, to.x, to.y, min.x, min.y, max.x, max.y, shape.layer.0
    );
    Refusal::unsupported("layout::layer_over", reason)
}

#[cfg(test)]
mod tests;
