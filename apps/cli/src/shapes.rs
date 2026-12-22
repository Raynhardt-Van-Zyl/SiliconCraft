//! Listing the shapes of one cell, checking them against the manufacturing grid and snapping them.

use std::path::Path;

use serde_json::{Value, json};
use siliconcraft_engine::{Geometry, LayerId, Origin, Refusal, Result, Session, Shape, ShapeId};

pub(crate) fn parse_layer(value: &str) -> Result<LayerId> {
    let invalid = |_| Refusal::invalid("cli::parse_args", format!("--layer {value:?} must be a decimal native layer ID"));
    value.parse().map(LayerId).map_err(invalid)
}

pub(crate) fn parse_shape(value: &str) -> Result<ShapeId> {
    let invalid = |_| Refusal::invalid("cli::parse_args", format!("--shape {value:?} must be a decimal shape ID from the shapes command"));
    value.parse().map(ShapeId).map_err(invalid)
}

/// The shapes authored in a cell's layout, on one layer or on all of them.
pub(crate) fn list(dir: &Path, library: &str, cell: &str, layer: Option<LayerId>, json: bool) -> Result<String> {
    let session = Session::open(dir)?;
    let database = session.database()?;
    let view = database.view(session.find_layout(library, cell)?)?;
    let shapes: Vec<_> = view.shapes.values().filter(|shape| layer.is_none_or(|layer| shape.layer == layer)).collect();
    let (revision, placed) = (database.revision()?.0, view.instances.len());
    if json {
        return Ok(json!({
            "library": library,
            "cell": cell,
            "shapes": shapes.into_iter().map(shape_json).collect::<Vec<_>>(),
            "placed_instances": placed,
            "revision": revision,
        })
        .to_string());
    }
    let on_layer = layer.map(|layer| format!(" on layer {}", layer.0)).unwrap_or_default();
    let mut lines = vec![format!("{} shape(s){on_layer} in cell {cell:?} of library {library:?} at revision {revision}", shapes.len())];
    lines.extend(shapes.into_iter().map(shape_text));
    if placed > 0 {
        lines.push(format!("Shapes inside the {placed} placed instance(s) are not listed"));
    }
    Ok(lines.join("\n"))
}

/// A report of the shapes off the grid, and whether there are any.
pub(crate) fn off_grid(dir: &Path, library: &str, cell: &str, pdk: &Path, json: bool) -> Result<(String, bool)> {
    let session = Session::open_with_pdk(dir, pdk)?;
    let id = session.find_layout(library, cell)?;
    let database = session.database()?;
    let view = database.view(id)?;
    let found: Vec<_> = session.off_grid_shapes(id)?.iter().filter_map(|shape| view.shapes.get(shape)).collect();
    let checked = view.shapes.values().filter(|shape| !matches!(shape.geometry, Geometry::Label { .. })).count();
    let (revision, placed, any) = (database.revision()?.0, view.instances.len(), !found.is_empty());
    let technology = session.technology()?;
    let (grid, lock) = (technology.grid, &technology.lock);
    if json {
        let report = json!({
            "library": library,
            "cell": cell,
            "grid_nm": grid,
            "checked_shapes": checked,
            "off_grid": found.into_iter().map(shape_json).collect::<Vec<_>>(),
            "placed_instances": placed,
            "revision": revision,
            "technology": lock,
        });
        return Ok((report.to_string(), any));
    }
    let mut lines = vec![
        format!("Grid check of cell {cell:?} in library {library:?} at revision {revision}"),
        format!("{} of {checked} shape(s) off the {grid} nm grid", found.len()),
    ];
    lines.extend(found.into_iter().map(shape_text));
    lines.push(if placed > 0 { format!("Labels and {placed} placed instance(s) are not checked") } else { "Labels are not checked".to_owned() });
    lines.push(format!("Technology {} {} (SHA-256 {})", lock.name, lock.version, lock.sha256));
    Ok((lines.join("\n"), any))
}

/// Snap the selected shapes, or every shape off the grid if none is selected, and save the project.
pub(crate) fn snap(dir: &Path, library: &str, cell: &str, pdk: &Path, selected: &[ShapeId], json: bool) -> Result<String> {
    let mut session = Session::open_with_pdk(dir, pdk)?;
    let id = session.find_layout(library, cell)?;
    let mut selected = if selected.is_empty() { session.off_grid_shapes(id)? } else { selected.to_vec() };
    selected.sort_unstable();
    let base = session.database()?.revision()?;
    let shapes = &session.database()?.view(id)?.shapes;
    let before: Vec<_> = selected.iter().filter_map(|shape| shapes.get(shape).cloned()).collect();
    session.snap_shapes(id, &selected, base, Origin::Script { name: "siliconcraft-cli".to_owned() })?;
    let revision = session.save()?.0;

    let view = session.database()?.view(id)?;
    let placed = view.instances.len();
    let snapped: Vec<_> = before.iter().filter_map(|old| view.shapes.get(&old.id).filter(|&shape| shape != old)).collect();
    let technology = session.technology()?;
    let grid = technology.grid;
    if json {
        return Ok(json!({
            "library": library,
            "cell": cell,
            "grid_nm": grid,
            "snapped": snapped.into_iter().map(shape_json).collect::<Vec<_>>(),
            "placed_instances": placed,
            "revision": revision,
            "technology": technology.lock,
        })
        .to_string());
    }
    let mut lines =
        vec![format!("Snapped {} shape(s) in cell {cell:?} of library {library:?} to the {grid} nm grid at revision {revision}", snapped.len())];
    lines.extend(snapped.into_iter().map(shape_text));
    if placed > 0 {
        lines.push(format!("Shapes inside the {placed} placed instance(s) are not snapped"));
    }
    Ok(lines.join("\n"))
}

fn kind(geometry: &Geometry) -> &'static str {
    match geometry {
        Geometry::Rect(_) => "rect",
        Geometry::Polygon(_) => "polygon",
        Geometry::Path(_) => "path",
        Geometry::Label { .. } => "label",
    }
}

/// Bounds are null when the outline of a path is unsupported, and `bounds_refusal` says why.
fn shape_json(shape: &Shape) -> Value {
    let mut entry = json!({ "id": shape.id.0, "layer": shape.layer.0, "kind": kind(&shape.geometry), "bounds_nm": null });
    match shape.geometry.bounding_box() {
        Ok(bounds) => entry["bounds_nm"] = json!([[bounds.min.x, bounds.min.y], [bounds.max.x, bounds.max.y]]),
        Err(refusal) => entry["bounds_refusal"] = json!(refusal.to_string()),
    }
    entry
}

fn shape_text(shape: &Shape) -> String {
    let bounds = match shape.geometry.bounding_box() {
        Ok(bounds) => format!("({}, {}) to ({}, {}) nm", bounds.min.x, bounds.min.y, bounds.max.x, bounds.max.y),
        Err(refusal) => format!("bounds unknown: {refusal}"),
    };
    format!("  ID {}: layer {}, {}, {bounds}", shape.id.0, shape.layer.0, kind(&shape.geometry))
}
