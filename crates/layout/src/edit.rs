//! Aligning, grid snapping, off-grid checks and measuring for authored shapes (DESIGN_SPEC.md §4.2).
//!
//! Nothing here changes a design: `align` and `snap` return geometry for the caller to apply.

use std::collections::BTreeMap;

use siliconcraft_database::{Database, Geometry, ShapeId, ViewId};
use siliconcraft_geometry::{AngleClass, Coord, Path, PathEnd, Point, Polygon, Rect, is_on_grid, snap_to_grid};
use siliconcraft_pdk::Technology;

use crate::{AlignEdge, Refusal, Result, ShapeEdit, layout_view};

/// Propose moves that bring every selected shape to one edge or centre line of the selection.
///
/// `Left`, `Right`, `Top` and `Bottom` move each shape so its bounds meet the lowest or highest x
/// or y of the selection, with y pointing up. `CentreX` and `CentreY` centre each shape's bounds
/// on the x or y centre of the selection's combined bounds. Shapes only move along that axis.
///
/// Bounds are [`Geometry::bounding_box`], as in the spatial snapshots: a path is bounded by its
/// outline, with its width and end extensions, and a label by its anchor. A path whose outline is
/// unsupported or leaves the coordinate range is refused, and the refusal names it.
///
/// The edits are in shape ID order, whatever the selection order, and leave out shapes already in
/// place. If any shape needs a shift that is not a whole nanometre, the call is refused and names
/// it. An empty selection, a repeated shape and a shape outside the view are refused too. The
/// manufacturing grid is not considered: a centred shape can land off it.
pub fn align(database: &Database, view: ViewId, shapes: &[ShapeId], edge: AlignEdge) -> Result<Vec<ShapeEdit>> {
    const WHAT: &str = "layout::align";
    let layout = layout_view(database, view, WHAT)?;
    let mut selected = BTreeMap::new();
    let mut combined: Option<Rect> = None;
    for &id in shapes {
        let shape = layout.shapes.get(&id).ok_or_else(|| Refusal::invalid(WHAT, format!("{id:?} is not a shape in {view:?}")))?;
        let bounds = shape.geometry.bounding_box().map_err(|refusal| about_shape(WHAT, id, refusal))?;
        if selected.insert(id, (&shape.geometry, bounds)).is_some() {
            return Err(Refusal::invalid(WHAT, format!("{id:?} is selected more than once")));
        }
        combined = Some(combined.map_or(Ok(bounds), |combined| combined.union(&bounds))?);
    }
    let Some(combined) = combined else {
        return Err(Refusal::invalid(WHAT, "the selection is empty"));
    };

    // Doubled positions keep centres whole.
    let (horizontal, doubled): (bool, fn(&Rect) -> i128) = match edge {
        AlignEdge::Left => (true, |r| 2 * i128::from(r.min.x)),
        AlignEdge::Right => (true, |r| 2 * i128::from(r.max.x)),
        AlignEdge::CentreX => (true, |r| i128::from(r.min.x) + i128::from(r.max.x)),
        AlignEdge::Bottom => (false, |r| 2 * i128::from(r.min.y)),
        AlignEdge::Top => (false, |r| 2 * i128::from(r.max.y)),
        AlignEdge::CentreY => (false, |r| i128::from(r.min.y) + i128::from(r.max.y)),
    };
    let target = doubled(&combined);
    let mut edits = Vec::new();
    for (shape, (geometry, bounds)) in selected {
        let doubled_shift = target - doubled(&bounds);
        if doubled_shift == 0 {
            continue;
        }
        if doubled_shift % 2 != 0 {
            return Err(Refusal::unsupported(WHAT, format!("{shape:?} would move by {doubled_shift}/2 nm, which is not a whole nanometre")));
        }
        let shift = doubled_shift / 2;
        let (dx, dy) = if horizontal { (shift, 0) } else { (0, shift) };
        edits.push(ShapeEdit { shape, geometry: translated(WHAT, geometry, dx, dy)? });
    }
    Ok(edits)
}

/// Move every vertex to the nearest point of the manufacturing grid, with ties away from zero, as
/// [`snap_to_grid`] does. Valid geometry already on the grid comes back unchanged. If any vertex of
/// a polygon or path moves, consecutive vertices on the same grid point are merged, so details
/// smaller than the grid can disappear.
///
/// - A rectangle must keep a positive width and height.
/// - A polygon must be simple before and after, and keep its winding. A Manhattan polygon stays
///   Manhattan, and a 45-degree polygon may not become any-angle. The checks take quadratic time in
///   the number of vertices.
/// - A path's centreline vertices move. Its width and end extensions never change, so the call is
///   refused if they leave an outline corner off the grid: the width has to be an even multiple of
///   the grid. The snapped path also needs a supported outline ([`Path::to_polygon`]). An end
///   extension longer than half the width is refused if its leg changes direction, for example
///   because the leg collapses: the extension would turn with it.
/// - A label's anchor moves.
pub fn snap(geometry: &Geometry, grid: Coord) -> Result<Geometry> {
    const WHAT: &str = "layout::snap";
    match geometry {
        Geometry::Rect(rect) => {
            let snapped = Rect { min: snap_to_grid(rect.min, grid)?, max: snap_to_grid(rect.max, grid)? };
            if snapped.min.x >= snapped.max.x || snapped.min.y >= snapped.max.y {
                return Err(Refusal::invalid(WHAT, format!("the rectangle has no positive width and height on the {grid} nm grid: {snapped:?}")));
            }
            Ok(Geometry::Rect(snapped))
        }
        Geometry::Polygon(polygon) => Ok(Geometry::Polygon(snap_polygon(WHAT, polygon, grid)?)),
        Geometry::Path(path) => {
            let snapped = Path { points: snap_points(&path.points, grid)?, ..path.clone() };
            if !path_on_grid(&snapped, grid).map_err(|refusal| in_context(WHAT, "the snapped path".into(), refusal))? {
                let reason = format!("width {} and {:?} ends leave the path's outline off the {grid} nm grid", path.width, path.end);
                return Err(Refusal::unsupported(WHAT, reason));
            }
            if turns_an_extension(path, &snapped) {
                let reason = format!("an end leg of the path changes direction on the {grid} nm grid and would turn its extension");
                return Err(Refusal::unsupported(WHAT, reason));
            }
            Ok(Geometry::Path(snapped))
        }
        Geometry::Label { at, text } => Ok(Geometry::Label { at: snap_to_grid(*at, grid)?, text: text.clone() }),
    }
}

/// The shapes authored in this view with a vertex off the technology's manufacturing grid, in ID
/// order.
///
/// A path is listed if a centreline vertex or an outline corner is off the grid, so its width and
/// end extensions count. An odd width is always off the grid, even where the wire touches itself.
/// Labels are never listed, because an anchor is not manufactured. Placed instances are not checked.
///
/// If the centreline is on the grid but the outline is otherwise unsupported
/// ([`Path::to_polygon`]), the corners are unknown, so the whole call is refused. The refusal names
/// the shape.
pub fn off_grid(database: &Database, view: ViewId, technology: &Technology) -> Result<Vec<ShapeId>> {
    const WHAT: &str = "layout::off_grid";
    let layout = layout_view(database, view, WHAT)?;
    let grid = technology.grid;
    if grid <= 0 {
        return Err(Refusal::invalid(WHAT, format!("the technology's grid must be a positive number of nanometres, not {grid}")));
    }
    let mut found = Vec::new();
    for shape in layout.shapes.values() {
        let on_grid = match &shape.geometry {
            Geometry::Rect(rect) => all_on_grid(&[rect.min, rect.max], grid)?,
            Geometry::Polygon(polygon) => all_on_grid(&polygon.points, grid)?,
            Geometry::Path(path) => path_on_grid(path, grid).map_err(|refusal| about_shape(WHAT, shape.id, refusal))?,
            Geometry::Label { .. } => true,
        };
        if !on_grid {
            found.push(shape.id);
        }
    }
    Ok(found)
}

/// The exact squared distance between two points, in square nanometres. Points so far apart that
/// it exceeds `i128` are refused.
pub fn measure_squared(a: Point, b: Point) -> Result<i128> {
    let squared = |from: Coord, to: Coord| {
        let delta = i128::from(to) - i128::from(from);
        delta.checked_mul(delta)
    };
    squared(a.x, b.x).zip(squared(a.y, b.y)).and_then(|(x, y)| x.checked_add(y)).ok_or(Refusal::overflow("layout::measure_squared"))
}

/// The refusal of one shape in a design, always with its ID. An overflow has no reason to add the ID
/// to, so it becomes an unsupported shape.
fn about_shape(what: &'static str, shape: ShapeId, refusal: Refusal) -> Refusal {
    match refusal {
        Refusal::Overflow { .. } => Refusal::unsupported(what, format!("{shape:?}: {refusal}")),
        other => in_context(what, format!("{shape:?}"), other),
    }
}

/// The refusal as this operation's own, saying what it is about. An overflow has no reason to add to
/// and passes through.
fn in_context(what: &'static str, subject: String, refusal: Refusal) -> Refusal {
    match refusal {
        Refusal::Unsupported { reason, .. } => Refusal::unsupported(what, format!("{subject}: {reason}")),
        Refusal::Invalid { reason, .. } => Refusal::invalid(what, format!("{subject}: {reason}")),
        other => other,
    }
}

fn translated(what: &'static str, geometry: &Geometry, dx: i128, dy: i128) -> Result<Geometry> {
    let shift = |value: Coord, by: i128| Coord::try_from(i128::from(value) + by).map_err(|_| Refusal::overflow(what));
    let place = |point: Point| -> Result<Point> { Ok(Point { x: shift(point.x, dx)?, y: shift(point.y, dy)? }) };
    let place_all = |points: &[Point]| points.iter().map(|&point| place(point)).collect::<Result<Vec<_>>>();
    Ok(match geometry {
        Geometry::Rect(rect) => Geometry::Rect(Rect { min: place(rect.min)?, max: place(rect.max)? }),
        Geometry::Polygon(polygon) => Geometry::Polygon(Polygon { points: place_all(&polygon.points)? }),
        Geometry::Path(path) => Geometry::Path(Path { points: place_all(&path.points)?, ..path.clone() }),
        Geometry::Label { at, text } => Geometry::Label { at: place(*at)?, text: text.clone() },
    })
}

/// Snapped vertices. If any moved, consecutive repeats are merged.
fn snap_points(points: &[Point], grid: Coord) -> Result<Vec<Point>> {
    let mut snapped = points.iter().map(|&point| snap_to_grid(point, grid)).collect::<Result<Vec<_>>>()?;
    if snapped != points {
        snapped.dedup();
    }
    Ok(snapped)
}

fn snap_polygon(what: &'static str, polygon: &Polygon, grid: Coord) -> Result<Polygon> {
    if !polygon.is_simple()? {
        return Err(Refusal::invalid(what, "the polygon is degenerate or self-intersecting"));
    }
    let mut snapped = Polygon { points: snap_points(&polygon.points, grid)? };
    if snapped == *polygon {
        return Ok(snapped);
    }
    if snapped.points.len() > 1 && snapped.points.first() == snapped.points.last() {
        snapped.points.pop();
    }
    if !snapped.is_simple()? {
        return Err(Refusal::unsupported(what, format!("the polygon collapses or touches itself on the {grid} nm grid")));
    }
    // Equal coordinates snap to equal coordinates and never change order, so a Manhattan polygon
    // stays Manhattan and keeps its winding. Sloping edges give neither guarantee.
    let (before, after) = (polygon.angle_class()?, snapped.angle_class()?);
    let generalised = match before {
        AngleClass::Manhattan => after != AngleClass::Manhattan,
        AngleClass::Diagonal45 => after == AngleClass::Any,
        AngleClass::Any => false,
    };
    if generalised {
        return Err(Refusal::unsupported(what, format!("a {before:?} polygon becomes {after:?} on the {grid} nm grid")));
    }
    if before != AngleClass::Manhattan && polygon.signed_area2()?.signum() != snapped.signed_area2()?.signum() {
        return Err(Refusal::unsupported(what, format!("the polygon turns inside out on the {grid} nm grid")));
    }
    Ok(snapped)
}

fn all_on_grid(points: &[Point], grid: Coord) -> Result<bool> {
    for &point in points {
        if !is_on_grid(point, grid)? {
            return Ok(false);
        }
    }
    Ok(true)
}

/// Whether an end extension that reaches past the wire's half width would point another way.
/// A shorter one stays within the square of the wire's width around the end point.
fn turns_an_extension(before: &Path, after: &Path) -> bool {
    let PathEnd::Extended { begin, end } = before.end else {
        return false;
    };
    let drawn = |leg: &&[Point]| leg[0] != leg[1];
    let heading = |leg: &[Point]| (leg[1].x.cmp(&leg[0].x), leg[1].y.cmp(&leg[0].y));
    let first = |path: &Path| path.points.windows(2).find(drawn).map(heading);
    let last = |path: &Path| path.points.windows(2).rfind(drawn).map(heading);
    let reaches_out = |extension: Coord| extension > before.width / 2;
    (reaches_out(begin) && first(before) != first(after)) || (reaches_out(end) && last(before) != last(after))
}

/// Whether a path's centreline vertices and outline corners are all on the grid.
fn path_on_grid(path: &Path, grid: Coord) -> Result<bool> {
    if !all_on_grid(&path.points, grid)? {
        return Ok(false);
    }
    // The sides of an odd-width wire run half a nanometre off every whole coordinate, so corners are
    // off the grid even if its legs overlap. The kernel has no outline for one. The narrowest wire it
    // does outline shows whether the centreline and ends are supported.
    let odd = path.width > 0 && path.width % 2 != 0;
    let outline = Path { width: if odd { 2 } else { path.width }, ..path.clone() }.to_polygon()?;
    Ok(!odd && all_on_grid(&outline.points, grid)?)
}

#[cfg(test)]
mod tests;
