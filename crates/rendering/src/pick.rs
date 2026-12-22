//! Exact hit tests (DESIGN_SPEC.md §13).

use siliconcraft_database::{Database, ShapeId};
use siliconcraft_geometry::Rect;
use siliconcraft_layout::ViewSpatialIndex;

use crate::mesh::filled_rectangles;
use crate::{Coord, Point, Refusal, Result};

/// The squared distance from a point to a closed rectangle, or `None` when it is more than `reach`.
/// Gaps within reach are below 2^63, so the sum of their squares fits.
fn squared_distance(point: Point, rect: &Rect, reach: u64) -> Option<u128> {
    let x = point.x.abs_diff(point.x.clamp(rect.min.x, rect.max.x));
    let y = point.y.abs_diff(point.y.clamp(rect.min.y, rect.max.y));
    if x > reach || y > reach {
        return None;
    }
    let squared = u128::from(x).pow(2) + u128::from(y).pow(2);
    (squared <= u128::from(reach).pow(2)).then_some(squared)
}

/// The shapes no more than `tolerance` nanometres from a point, nearest first, with equal distances
/// in ID order.
///
/// The index chooses the view. Only shapes authored in that view count, not those of the cells
/// placed in it. Rebuild the index after an edit: one from another revision is refused with
/// [`Refusal::Conflict`]. The index must come from the same design. One from another design at the
/// same revision cannot be recognised, and shapes can then be missing from the result.
///
/// Distances are exact and Euclidean, to the filled shape instead of its bounding box, and 0 inside
/// it or on its edge. A label counts as its anchor point. Layer visibility and
/// [`LayerStyle::selectable`](crate::LayerStyle::selectable) are for the caller to apply.
///
/// A negative tolerance is refused. If the bounds of a shape are within reach but its distance is
/// not exact, as for a diagonal polygon, the whole pick is refused and names the shape.
pub fn pick(database: &Database, index: &ViewSpatialIndex, at: Point, tolerance: Coord) -> Result<Vec<ShapeId>> {
    const WHAT: &str = "rendering::pick";
    let reach = u64::try_from(tolerance).map_err(|_| Refusal::invalid(WHAT, format!("the tolerance cannot be negative: {tolerance}")))?;
    let (indexed, current) = (index.revision(), database.revision()?);
    if indexed != current {
        return Err(Refusal::conflict(WHAT, format!("the design is at revision {}, the spatial index at {}", current.0, indexed.0)));
    }
    let shapes = &database.view(index.view())?.shapes;

    // No shape lies beyond the coordinate range, so stopping there loses nothing.
    let area = Rect {
        min: Point { x: at.x.saturating_sub(tolerance), y: at.y.saturating_sub(tolerance) },
        max: Point { x: at.x.saturating_add(tolerance), y: at.y.saturating_add(tolerance) },
    };
    let mut hits = Vec::new();
    for id in index.query(&area)? {
        let shape = shapes.get(&id).ok_or_else(|| Refusal::invalid(WHAT, format!("the spatial index has {id:?}, which is not in the view")))?;
        // The corners of the search area are farther away than the tolerance.
        if squared_distance(at, &shape.geometry.bounding_box()?, reach).is_none() {
            continue;
        }
        let parts = filled_rectangles(&shape.geometry)
            .map_err(|reason| Refusal::unsupported(WHAT, format!("{id:?} is near the point but has no exact distance: {reason}")))?;
        if let Some(distance) = parts.iter().filter_map(|part| squared_distance(at, part, reach)).min() {
            hits.push((distance, id));
        }
    }
    hits.sort_unstable();
    Ok(hits.into_iter().map(|(_, id)| id).collect())
}

#[cfg(test)]
mod tests {
    use proptest::prelude::*;
    use siliconcraft_database::{Geometry, LibraryId, ViewId, ViewKind};
    use siliconcraft_geometry::{Path, PathEnd, Polygon, Transform};
    use siliconcraft_pdk::LayerId;

    use super::*;

    const METAL: LayerId = LayerId(1);

    fn p(x: Coord, y: Coord) -> Point {
        Point { x, y }
    }

    fn rect(x0: Coord, y0: Coord, x1: Coord, y1: Coord) -> Geometry {
        Geometry::Rect(Rect { min: p(x0, y0), max: p(x1, y1) })
    }

    fn polygon(points: &[(Coord, Coord)]) -> Geometry {
        Geometry::Polygon(Polygon { points: points.iter().map(|&(x, y)| p(x, y)).collect() })
    }

    /// A design with one empty layout view.
    fn design() -> Result<(Database, LibraryId, ViewId)> {
        let mut database = Database::new()?;
        let library = database.create_library("lib")?;
        let cell = database.create_cell(library, "top")?;
        let view = database.add_view(cell, ViewKind::Layout)?;
        Ok((database, library, view))
    }

    fn pick_once(database: &Database, view: ViewId, at: Point, tolerance: Coord) -> Result<Vec<ShapeId>> {
        pick(database, &ViewSpatialIndex::build(database, view)?, at, tolerance)
    }

    #[test]
    fn hits_are_nearest_first_with_ties_in_id_order() -> Result<()> {
        let (mut db, _, view) = design()?;
        let far = db.insert_shape(view, METAL, rect(10, 0, 20, 10))?;
        let near = db.insert_shape(view, LayerId(2), rect(4, 0, 6, 10))?;
        let around = db.insert_shape(view, METAL, rect(-5, -5, 5, 5))?;
        let touching = db.insert_shape(view, METAL, rect(0, 0, 1, 1))?;
        assert_eq!(pick_once(&db, view, p(0, 0), 100)?, [around, touching, near, far]);
        assert_eq!(pick_once(&db, view, p(0, 0), 0)?, [around, touching]);
        assert_eq!(pick_once(&db, view, p(500, 0), 100)?, []);
        Ok(())
    }

    #[test]
    fn the_tolerance_is_an_inclusive_straight_line_distance() -> Result<()> {
        let (mut db, _, view) = design()?;
        let shape = db.insert_shape(view, METAL, rect(3, 4, 9, 9))?;
        assert_eq!(pick_once(&db, view, p(0, 0), 5)?, [shape], "3-4-5 from the corner");
        assert_eq!(pick_once(&db, view, p(0, 0), 4)?, [], "inside the search box, beyond the tolerance");
        assert!(matches!(pick_once(&db, view, p(5, 5), -1), Err(Refusal::Invalid { .. })));
        Ok(())
    }

    #[test]
    fn distances_are_to_the_filled_shape_not_its_bounds() -> Result<()> {
        let (mut db, _, view) = design()?;
        let channel = db.insert_shape(view, METAL, polygon(&[(0, 0), (30, 0), (30, 30), (20, 30), (20, 5), (10, 5), (10, 30), (0, 30)]))?;
        let wire =
            db.insert_shape(view, METAL, Geometry::Path(Path { points: vec![p(0, 50), p(40, 50), p(40, 90)], width: 4, end: PathEnd::Flush }))?;
        let line = db.insert_shape(view, METAL, rect(100, 0, 100, 50))?;
        let label = db.insert_shape(view, METAL, Geometry::Label { at: p(200, 200), text: "vdd".into() })?;
        assert_eq!(pick_once(&db, view, p(15, 20), 4)?, [], "between the arms");
        assert_eq!(pick_once(&db, view, p(15, 20), 5)?, [channel]);
        assert_eq!(pick_once(&db, view, p(20, 80), 17)?, [], "inside the bend of the wire");
        assert_eq!(pick_once(&db, view, p(20, 80), 18)?, [wire]);
        assert_eq!(pick_once(&db, view, p(103, 25), 3)?, [line], "a rectangle without width is still selectable");
        assert_eq!(pick_once(&db, view, p(197, 196), 5)?, [label]);
        Ok(())
    }

    #[test]
    fn only_shapes_authored_in_the_view_are_hit() -> Result<()> {
        let (mut db, library, top) = design()?;
        let leaf = db.create_cell(library, "leaf")?;
        let leaf_view = db.add_view(leaf, ViewKind::Layout)?;
        let inner = db.insert_shape(leaf_view, METAL, rect(0, 0, 5, 5))?;
        db.place_instance(top, leaf, "x1", Transform::default())?;
        assert_eq!(pick_once(&db, top, p(1, 1), 10)?, []);
        assert_eq!(pick_once(&db, leaf_view, p(1, 1), 10)?, [inner]);
        Ok(())
    }

    #[test]
    fn an_index_from_another_revision_or_without_the_same_shapes_is_refused() -> Result<()> {
        let (mut db, _, view) = design()?;
        db.insert_shape(view, METAL, rect(0, 0, 5, 5))?;
        let index = ViewSpatialIndex::build(&db, view)?;
        // Another design at the same revision, whose view has a net instead of the shape.
        let (mut other, _, _) = design()?;
        other.create_net(view, "vdd")?;
        assert_eq!(other.revision()?, index.revision());
        assert!(matches!(pick(&other, &index, p(1, 1), 0), Err(Refusal::Invalid { .. })));
        db.insert_shape(view, METAL, rect(0, 0, 9, 9))?;
        assert!(matches!(pick(&db, &index, p(1, 1), 0), Err(Refusal::Conflict { .. })));
        Ok(())
    }

    #[test]
    fn a_shape_without_an_exact_distance_is_refused_only_when_in_reach() -> Result<()> {
        let (mut db, _, view) = design()?;
        let square = db.insert_shape(view, METAL, rect(0, 0, 10, 10))?;
        let triangle = db.insert_shape(view, METAL, polygon(&[(20, 0), (30, 0), (20, 10)]))?;
        assert_eq!(pick_once(&db, view, p(5, 5), 14)?, [square]);
        let refused = pick_once(&db, view, p(5, 5), 15);
        assert!(matches!(&refused, Err(Refusal::Unsupported { reason, .. }) if reason.contains(&format!("{triangle:?}"))), "{refused:?}");
        // The corner of the triangle's bounds at (30, 10) is 5 from (33, 14), though each gap is only 3 or 4.
        assert_eq!(pick_once(&db, view, p(33, 14), 4)?, []);
        assert!(matches!(pick_once(&db, view, p(33, 14), 5), Err(Refusal::Unsupported { .. })));
        Ok(())
    }

    #[test]
    fn distances_do_not_overflow_at_the_ends_of_the_range() -> Result<()> {
        let (mut db, _, view) = design()?;
        let (min, max) = (Coord::MIN, Coord::MAX);
        let low = db.insert_shape(view, METAL, rect(min, min, min + 1, min + 1))?;
        let high = db.insert_shape(view, METAL, rect(max - 1, max - 1, max, max))?;
        let ell = db.insert_shape(view, METAL, polygon(&[(min, min), (max, min), (max, 0), (0, 0), (0, max), (min, max)]))?;
        assert_eq!(pick_once(&db, view, p(min, min), max)?, [low, ell]);
        assert_eq!(pick_once(&db, view, p(max, max), 0)?, [high]);
        // The corner of the L at the origin is farther than the tolerance, and its arms are at it.
        assert_eq!(pick_once(&db, view, p(max, max), max)?, [high, ell]);
        assert_eq!(pick_once(&db, view, p(max, max), max - 1)?, [high]);
        // Both gaps to the low square are within reach, but not the straight line.
        assert_eq!(pick_once(&db, view, p(-3, -3), max - 1)?, [ell]);
        Ok(())
    }

    /// Small Manhattan shapes: rectangles, some without area, and skylines of columns.
    fn shapes() -> impl Strategy<Value = Geometry> {
        let corner = || (-12i64..12, -12i64..12);
        prop_oneof![
            (corner(), 0i64..8, 0i64..8).prop_map(|((x, y), width, height)| rect(x, y, x + width, y + height)),
            (corner(), prop::collection::vec((1i64..4, 1i64..9), 1..5)).prop_map(|((x, y), columns)| {
                let mut right = x + columns.iter().map(|&(width, _)| width).sum::<Coord>();
                let mut points = vec![(x, y), (right, y)];
                for &(width, height) in columns.iter().rev() {
                    points.push((right, y + height));
                    right -= width;
                    points.push((right, y + height));
                }
                polygon(&points)
            }),
        ]
    }

    proptest! {
        #[test]
        fn picks_agree_with_a_search_over_every_covered_grid_point(
            shapes in prop::collection::vec(shapes(), 0..12),
            x in -15i64..15,
            y in -15i64..15,
            tolerance in 0i64..12,
        ) {
            let (mut db, _, view) = design()?;
            let mut expected = Vec::new();
            for geometry in shapes {
                let bounds = geometry.bounding_box()?;
                // Corners are whole, so the point of the shape nearest to a whole point is whole too.
                let mut nearest = Coord::MAX;
                for sx in bounds.min.x..=bounds.max.x {
                    for sy in bounds.min.y..=bounds.max.y {
                        let covered = match &geometry {
                            Geometry::Polygon(polygon) => polygon.contains(p(sx, sy))?,
                            _ => true,
                        };
                        if covered {
                            nearest = nearest.min((sx - x).pow(2) + (sy - y).pow(2));
                        }
                    }
                }
                let id = db.insert_shape(view, METAL, geometry)?;
                if nearest <= tolerance.pow(2) {
                    expected.push((nearest, id));
                }
            }
            expected.sort_unstable();
            prop_assert_eq!(pick_once(&db, view, p(x, y), tolerance)?, expected.into_iter().map(|(_, id)| id).collect::<Vec<_>>());
        }
    }
}
