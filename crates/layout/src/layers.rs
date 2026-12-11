//! Queries over authored layout geometry, including exact placed layer regions.

use std::collections::{BTreeMap, BTreeSet};

use siliconcraft_database::{CellView, Database, Geometry, Instance, Shape, ShapeId, ViewId, ViewKind};
use siliconcraft_geometry::{Path, Point, Polygon, Rect, Region, Transform, difference, intersection, union, xor};
use siliconcraft_pdk::LayerId;

use crate::{BooleanOp, Refusal, Result};

/// Stored shape IDs on one layer, in ID order, including labels. With hierarchy enabled, each
/// referenced layout view is queried once. IDs describe definitions, regardless of array size or
/// the number of times a cell is placed. A missing referenced layout is refused.
pub fn shapes_on_layer(database: &Database, view: ViewId, layer: LayerId, hierarchical: bool) -> Result<Vec<ShapeId>> {
    const WHAT: &str = "layout::shapes_on_layer";
    let top = layout_view(database, view, WHAT)?;
    let views = if hierarchical { hierarchy_views(database, top, WHAT)? } else { vec![top] };
    let ids: BTreeSet<_> =
        views.into_iter().flat_map(|view| view.shapes.values().filter(|shape| shape.layer == layer).map(|shape| shape.id)).collect();
    Ok(ids.into_iter().collect())
}

/// The merged geometry of a layer, clipped to `area` in the top layout's coordinates.
///
/// Materializes outlines for contributing placements and array elements before clipping. Labels and
/// zero-area rectangles contribute no area. Paths must have supported exact outlines and polygons
/// must be simple and Manhattan. Missing layouts and unsupported geometry on the queried layer
/// are refused, including geometry outside the clip.
/// A zero-area clip returns an empty region after validating the top view.
pub fn layer_region(database: &Database, view: ViewId, layer: LayerId, area: &Rect) -> Result<Region> {
    const WHAT: &str = "layout::layer_region";
    let top = layout_view(database, view, WHAT)?;
    let clip = Region::from_rectangles(vec![*area])?;
    if clip.is_empty() {
        return Ok(clip);
    }
    let mut polygons = placed_polygons(database, top, &[layer], WHAT)?;
    let region = Region::from_polygons(polygons.remove(&layer).unwrap_or_default())?;
    intersection(&region, &clip)
}

/// A boolean on the two layers in the top layout's coordinates. Difference subtracts `b` from
/// `a`. Uses the same hierarchical area geometry as [`layer_region`], without clipping.
pub fn boolean_layers(database: &Database, view: ViewId, a: LayerId, b: LayerId, op: BooleanOp) -> Result<Region> {
    const WHAT: &str = "layout::boolean_layers";
    let top = layout_view(database, view, WHAT)?;
    let mut polygons = placed_polygons(database, top, &[a, b], WHAT)?;
    let left = Region::from_polygons(polygons.remove(&a).unwrap_or_default())?;
    let apply = match op {
        BooleanOp::Union => union,
        BooleanOp::Intersection => intersection,
        BooleanOp::Difference => difference,
        BooleanOp::Xor => xor,
    };
    if a == b {
        return apply(&left, &left);
    }
    let right = Region::from_polygons(polygons.remove(&b).unwrap_or_default())?;
    apply(&left, &right)
}

fn layout_view<'a>(database: &'a Database, view: ViewId, what: &'static str) -> Result<&'a CellView> {
    let view = database.view(view)?;
    if view.kind != ViewKind::Layout {
        return Err(Refusal::invalid(what, format!("{:?} is a {:?} view, expected a layout", view.id, view.kind)));
    }
    Ok(view)
}

/// Unique reachable layouts, with masters before the layouts that place them.
fn hierarchy_views<'a>(database: &'a Database, top: &CellView, what: &'static str) -> Result<Vec<&'a CellView>> {
    database
        .hierarchy(top.id)?
        .into_iter()
        .rev()
        .map(|(cell, _)| {
            let view = database
                .find_view(cell, ViewKind::Layout)?
                .ok_or_else(|| Refusal::invalid(what, format!("placed cell {cell:?} has no layout view")))?;
            database.view(view)
        })
        .collect()
}

fn has_area_on(shape: &Shape, layers: &[LayerId]) -> bool {
    layers.contains(&shape.layer)
        && match &shape.geometry {
            Geometry::Label { .. } => false,
            Geometry::Rect(rect) => rect.min.x != rect.max.x && rect.min.y != rect.max.y,
            Geometry::Polygon(_) | Geometry::Path(_) => true,
        }
}

/// Expand only placements that can contribute to the queried layers. Walk placements in top
/// coordinates, with one pending array element per active placement instead of a flattened design.
fn placed_polygons(database: &Database, top: &CellView, layers: &[LayerId], what: &'static str) -> Result<BTreeMap<LayerId, Vec<Polygon>>> {
    let mut active = BTreeMap::new();
    for view in hierarchy_views(database, top, what)? {
        if view.shapes.values().any(|shape| has_area_on(shape, layers))
            || view.instances.values().any(|instance| placement_count(instance) != 0 && active.contains_key(&instance.master))
        {
            active.insert(view.cell, view);
        }
    }

    let mut polygons = BTreeMap::<LayerId, Vec<Polygon>>::new();
    if !active.contains_key(&top.cell) {
        return Ok(polygons);
    }
    let mut pending = vec![Placement::View(top, Transform::default())];
    while let Some(placement) = pending.pop() {
        match placement {
            Placement::View(view, to_top) => {
                for shape in view.shapes.values().filter(|shape| has_area_on(shape, layers)) {
                    let polygon = match &shape.geometry {
                        Geometry::Rect(rect) => rect.to_polygon()?.transformed(&to_top)?,
                        Geometry::Polygon(polygon) => polygon.transformed(&to_top)?,
                        Geometry::Path(path) => {
                            let points = path.points.iter().map(|&point| to_top.apply(point)).collect::<Result<Vec<_>>>()?;
                            Path { points, width: path.width, end: path.end }.to_polygon()?
                        }
                        Geometry::Label { .. } => continue,
                    };
                    polygons.entry(shape.layer).or_default().push(polygon);
                }
                for instance in view.instances.values().rev() {
                    if let Some(&master) = active.get(&instance.master)
                        && placement_count(instance) != 0
                    {
                        pending.push(Placement::Instance { master, instance, to_top, element: 0 });
                    }
                }
            }
            Placement::Instance { master, instance, to_top, element } => {
                let placement = instance_element(instance, element, what)?.compose(&to_top)?;
                if element + 1 < placement_count(instance) {
                    pending.push(Placement::Instance { master, instance, to_top, element: element + 1 });
                }
                pending.push(Placement::View(master, placement));
            }
        }
    }
    Ok(polygons)
}

enum Placement<'a> {
    View(&'a CellView, Transform),
    Instance { master: &'a CellView, instance: &'a Instance, to_top: Transform, element: u64 },
}

fn placement_count(instance: &Instance) -> u64 {
    instance.array.map_or(1, |array| u64::from(array.rows) * u64::from(array.columns))
}

fn instance_element(instance: &Instance, element: u64, what: &'static str) -> Result<Transform> {
    let Some(array) = instance.array else {
        return Ok(instance.transform);
    };
    // A scheduled element always belongs to a nonempty array.
    let columns = u64::from(array.columns);
    let (column, row) = (i128::from(element % columns), i128::from(element / columns));
    let offset =
        |column_pitch, row_pitch| i64::try_from(column * i128::from(column_pitch) + row * i128::from(row_pitch)).map_err(|_| Refusal::overflow(what));
    let shift = Point { x: offset(array.column_pitch.x, array.row_pitch.x)?, y: offset(array.column_pitch.y, array.row_pitch.y)? };
    instance.transform.compose(&Transform { offset: shift, ..Transform::default() })
}

#[cfg(test)]
mod tests;
