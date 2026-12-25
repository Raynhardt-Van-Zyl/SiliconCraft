//! Queries over authored layout geometry, including exact placed layer regions.

use std::collections::{BTreeMap, BTreeSet};

use siliconcraft_database::{CellView, Database, Geometry, Instance, Shape, ShapeId, ViewId, ViewKind};
use siliconcraft_geometry::{Path, Point, Polygon, Rect, Region, Transform, decompose_rectangles, difference, intersection, union, xor};
use siliconcraft_pdk::LayerId;

use crate::{BooleanOp, Refusal, Result, layout_view};

/// The most outline corners one query may place, which keeps its memory near 1 GiB. A larger
/// hierarchy is refused before any of it is expanded.
const MAX_PLACED_CORNERS: u128 = 1 << 24;

/// The most placed cells one query may walk through, which takes about 20 seconds. Cells nested very
/// deeply under a large array can ask for far more than they have corners.
const MAX_PLACEMENTS: u128 = 1 << 28;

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

/// The merged geometry of a layer and its placed hierarchy in the top layout's coordinates.
///
/// Materializes outlines for contributing placements and array elements, and refuses a hierarchy
/// that places more than 2^24 outline corners on the layer, has more than 2^28 placed cells above them
/// or merges into more than 2^23 rectangles ([`Region`]). Labels and zero-area rectangles contribute no
/// area. Paths must have supported exact outlines and polygons must be simple and Manhattan. Missing
/// layouts and unsupported geometry on the queried layer are refused, and the refusal names the shape.
pub fn merged_layer(database: &Database, view: ViewId, layer: LayerId) -> Result<Region> {
    const WHAT: &str = "layout::merged_layer";
    let top = layout_view(database, view, WHAT)?;
    merge_placed(database, top, layer, WHAT)
}

/// The geometry of [`merged_layer`] clipped to `area` in the top layout's coordinates. The limit
/// and refusals also cover geometry outside the clip, because clipping happens after merging.
/// A zero-area clip returns an empty region after validating the top view.
pub fn layer_region(database: &Database, view: ViewId, layer: LayerId, area: &Rect) -> Result<Region> {
    const WHAT: &str = "layout::layer_region";
    let top = layout_view(database, view, WHAT)?;
    let clip = Region::from_rectangles(vec![*area])?;
    if clip.is_empty() {
        return Ok(clip);
    }
    intersection(&merge_placed(database, top, layer, WHAT)?, &clip)
}

fn merge_placed(database: &Database, top: &CellView, layer: LayerId, what: &'static str) -> Result<Region> {
    let mut polygons = placed_polygons(database, top, &[layer], what)?;
    let merged = Region::from_polygons(polygons.remove(&layer).unwrap_or_default());
    merged.map_err(|refusal| name_shape(database, top, &[layer], what, refusal))
}

/// Put the first shape on `layers` whose own outline is unsupported or invalid into a refusal about the
/// merged outlines, which no longer know where they came from. An overflow is about where a shape is
/// placed, and not about its outline.
fn name_shape(database: &Database, top: &CellView, layers: &[LayerId], what: &'static str, refusal: Refusal) -> Refusal {
    name_first(database, top, layers, what, refusal, |polygon| decompose_rectangles(polygon).err())
}

/// As [`name_shape`], where `problem` says what is wrong with a polygon.
pub(crate) fn name_first(
    database: &Database,
    top: &CellView,
    layers: &[LayerId],
    what: &'static str,
    refusal: Refusal,
    problem: impl Fn(&Polygon) -> Option<Refusal>,
) -> Refusal {
    if matches!(refusal, Refusal::Overflow { .. }) {
        return refusal;
    }
    let problem = |shape: &Shape| match &shape.geometry {
        Geometry::Polygon(polygon) => problem(polygon),
        Geometry::Path(path) => path.to_polygon().and_then(|outline| decompose_rectangles(&outline)).err(),
        Geometry::Rect(_) | Geometry::Label { .. } => None,
    };
    for view in hierarchy_views(database, top, what).unwrap_or_default() {
        for shape in view.shapes.values().filter(|shape| has_area_on(shape, layers)) {
            let name = || database.cell(view.cell).map(|cell| cell.name.as_str()).unwrap_or_default();
            match problem(shape) {
                Some(Refusal::Unsupported { reason, .. }) => {
                    return Refusal::unsupported(what, format!("{:?} in cell {:?}: {reason}", shape.id, name()));
                }
                Some(Refusal::Invalid { reason, .. }) => return Refusal::invalid(what, format!("{:?} in cell {:?}: {reason}", shape.id, name())),
                _ => {}
            }
        }
    }
    refusal
}

/// A boolean on the two layers in the top layout's coordinates. Difference subtracts `b` from
/// `a`. Uses the same hierarchical area geometry and limit as [`merged_layer`], counting both layers.
pub fn boolean_layers(database: &Database, view: ViewId, a: LayerId, b: LayerId, op: BooleanOp) -> Result<Region> {
    const WHAT: &str = "layout::boolean_layers";
    let top = layout_view(database, view, WHAT)?;
    let mut polygons = placed_polygons(database, top, &[a, b], WHAT)?;
    let mut merged = |layer: LayerId| {
        let merged = Region::from_polygons(polygons.remove(&layer).unwrap_or_default());
        merged.map_err(|refusal| name_shape(database, top, &[layer], WHAT, refusal))
    };
    let left = merged(a)?;
    let apply = match op {
        BooleanOp::Union => union,
        BooleanOp::Intersection => intersection,
        BooleanOp::Difference => difference,
        BooleanOp::Xor => xor,
    };
    if a == b {
        return apply(&left, &left);
    }
    let right = merged(b)?;
    apply(&left, &right)
}

/// Unique reachable layouts, with masters before the layouts that place them.
pub(crate) fn hierarchy_views<'a>(database: &'a Database, top: &CellView, what: &'static str) -> Result<Vec<&'a CellView>> {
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

/// How many corners the shape's outline has at most.
fn outline_corners(shape: &Shape) -> u128 {
    match &shape.geometry {
        Geometry::Label { .. } => 0,
        Geometry::Rect(_) => 4,
        Geometry::Polygon(polygon) => polygon.points.len() as u128,
        Geometry::Path(path) => 2 * path.points.len() as u128,
    }
}

/// The outline of every placed shape with area on the queried layers.
fn placed_polygons(database: &Database, top: &CellView, layers: &[LayerId], what: &'static str) -> Result<BTreeMap<LayerId, Vec<Polygon>>> {
    let mut polygons = BTreeMap::<LayerId, Vec<Polygon>>::new();
    visit_placed(database, top, layers, what, |shape, _, to_top| {
        let outline = placed_outline(shape, to_top).map_err(|refusal| match shape.geometry {
            Geometry::Path(_) => name_shape(database, top, layers, what, refusal),
            _ => refusal,
        })?;
        if let Some(outline) = outline {
            polygons.entry(shape.layer).or_default().push(outline);
        }
        Ok(())
    })?;
    Ok(polygons)
}

/// The outline of a shape under a placement. A label has none.
pub(crate) fn placed_outline(shape: &Shape, to_top: &Transform) -> Result<Option<Polygon>> {
    match &shape.geometry {
        Geometry::Rect(rect) => rect.to_polygon()?.transformed(to_top).map(Some),
        Geometry::Polygon(polygon) => polygon.transformed(to_top).map(Some),
        Geometry::Path(path) => {
            let points = path.points.iter().map(|&point| to_top.apply(point)).collect::<Result<Vec<_>>>()?;
            Path { points, width: path.width, end: path.end }.to_polygon().map(Some)
        }
        Geometry::Label { .. } => Ok(None),
    }
}

/// Show every placed shape with area on the queried layers to `visit`, with the view it is drawn in and its placement.
///
/// Expand only placements that can contribute to the queried layers. Walk placements in top
/// coordinates, with one pending array element per active placement instead of a flattened design.
pub(crate) fn visit_placed<'a>(
    database: &'a Database,
    top: &'a CellView,
    layers: &[LayerId],
    what: &'static str,
    mut visit: impl FnMut(&'a Shape, &'a CellView, &Transform) -> Result<()>,
) -> Result<()> {
    let mut active = BTreeMap::new();
    // Masters come first, so each view's total can use the totals of the cells it places.
    let mut corners = BTreeMap::new();
    let mut placements = BTreeMap::new();
    for view in hierarchy_views(database, top, what)? {
        let own = view.shapes.values().filter(|shape| has_area_on(shape, layers)).map(outline_corners);
        let placed = view.instances.values().map(|instance| {
            let master = corners.get(&instance.master).copied().unwrap_or(0);
            u128::from(placement_count(instance)).saturating_mul(master)
        });
        let total = own.chain(placed).fold(0, u128::saturating_add);
        corners.insert(view.cell, total);
        if view.shapes.values().any(|shape| has_area_on(shape, layers))
            || view.instances.values().any(|instance| placement_count(instance) != 0 && active.contains_key(&instance.master))
        {
            // Only active cells are walked, so only they are in the map.
            let below = view.instances.values().map(|instance| {
                let master = placements.get(&instance.master).copied().unwrap_or(0);
                u128::from(placement_count(instance)).saturating_mul(master)
            });
            let walked = below.fold(1, u128::saturating_add);
            placements.insert(view.cell, walked);
            active.insert(view.cell, view);
        }
    }

    if !active.contains_key(&top.cell) {
        return Ok(());
    }
    let total = corners.get(&top.cell).copied().unwrap_or(0);
    if total > MAX_PLACED_CORNERS {
        return Err(Refusal::unsupported(
            what,
            format!("the placed hierarchy has {total} outline corners on the queried layers, more than the limit of {MAX_PLACED_CORNERS}"),
        ));
    }
    let walked = placements.get(&top.cell).copied().unwrap_or(0);
    if walked > MAX_PLACEMENTS {
        return Err(Refusal::unsupported(
            what,
            format!("the hierarchy places {walked} cells above the queried layers, more than the limit of {MAX_PLACEMENTS}"),
        ));
    }
    let mut pending = vec![Placement::View(top, Transform::default())];
    while let Some(placement) = pending.pop() {
        match placement {
            Placement::View(view, to_top) => {
                for shape in view.shapes.values().filter(|shape| has_area_on(shape, layers)) {
                    visit(shape, view, &to_top)?;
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
    Ok(())
}

enum Placement<'a> {
    View(&'a CellView, Transform),
    Instance { master: &'a CellView, instance: &'a Instance, to_top: Transform, element: u64 },
}

pub(crate) fn placement_count(instance: &Instance) -> u64 {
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
