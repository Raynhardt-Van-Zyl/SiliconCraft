use proptest::prelude::*;
use siliconcraft_database::{Geometry, LibraryId};
use siliconcraft_geometry::{Coord, Path, PathEnd, Point, Polygon, Rotation, Transform};

use super::*;

const METAL: LayerId = LayerId(5);

fn p(x: Coord, y: Coord) -> Point {
    Point { x, y }
}

fn rect(x0: Coord, y0: Coord, x1: Coord, y1: Coord) -> Rect {
    Rect { min: p(x0, y0), max: p(x1, y1) }
}

fn add_layout(database: &mut Database, library: LibraryId, name: &str) -> Result<(CellId, ViewId)> {
    let cell = database.create_cell(library, name)?;
    Ok((cell, database.add_view(cell, ViewKind::Layout)?))
}

#[test]
fn authored_geometry_and_clipped_candidate_bounds_remain_distinct() -> Result<()> {
    let mut database = Database::new()?;
    let library = database.create_library("native")?;
    let (_, view) = add_layout(&mut database, library, "top")?;
    let triangle = Geometry::Polygon(Polygon { points: vec![p(0, 0), p(10, 0), p(0, 10)] });
    let shape = database.insert_shape(view, METAL, triangle.clone())?;
    let label = database.insert_shape(view, LayerId(8), Geometry::Label { at: p(10, 10), text: "tag".into() })?;
    let snapshot = HierarchySpatialIndex::build(&database, view)?;

    // The triangle itself does not reach this window. Its bounds are a geometric candidate.
    let area = rect(9, 9, 12, 12);
    assert_eq!(
        snapshot.query(&area)?,
        [
            PlacedShapeBounds { view, shape, layer: METAL, path: vec![], clipped_bounds: rect(9, 9, 10, 10) },
            PlacedShapeBounds { view, shape: label, layer: LayerId(8), path: vec![], clipped_bounds: rect(10, 10, 10, 10) },
        ]
    );
    assert_eq!(database.view(view)?.shapes.get(&shape).unwrap().geometry, triangle);
    assert!(snapshot.query(&rect(10, 10, 10, 10))?.iter().all(|hit| hit.clipped_bounds == rect(10, 10, 10, 10)));
    assert!(matches!(snapshot.query(&rect(10, 9, 9, 12)), Err(Refusal::Invalid { .. })));
    Ok(())
}

#[test]
fn viewport_inverse_accepts_the_smallest_native_translation() -> Result<()> {
    let mut database = Database::new()?;
    let library = database.create_library("native")?;
    let (_, top) = add_layout(&mut database, library, "top")?;
    let (leaf, view) = add_layout(&mut database, library, "leaf")?;
    let shape = database.insert_shape(view, METAL, Geometry::Rect(rect(0, -3, 5, 7)))?;
    let transform = Transform { offset: p(Coord::MIN, 0), ..Transform::default() };
    assert!(matches!(transform.inverse(), Err(Refusal::Overflow { .. })));
    let instance = database.place_instance(top, leaf, "at limit", transform)?;
    let area = rect(Coord::MIN + 1, -1, Coord::MIN + 2, 2);
    let snapshot = HierarchySpatialIndex::build(&database, top)?;
    assert_eq!(
        snapshot.query(&area)?,
        [PlacedShapeBounds { view, shape, layer: METAL, path: vec![PathStep { instance, column: 0, row: 0 }], clipped_bounds: area }]
    );
    Ok(())
}

#[test]
fn oversized_array_shift_can_reenter_native_coordinates_in_a_grandchild() -> Result<()> {
    let mut database = Database::new()?;
    let library = database.create_library("native")?;
    let (_, top) = add_layout(&mut database, library, "top")?;
    let (middle, middle_view) = add_layout(&mut database, library, "middle")?;
    let (leaf, leaf_view) = add_layout(&mut database, library, "leaf")?;
    let shape = database.insert_shape(leaf_view, METAL, Geometry::Rect(rect(0, 0, 5, 2)))?;
    let hi = Coord::MAX;
    let inner_offset = Transform { offset: p(-hi, 0), ..Transform::default() };
    let inner = database.place_instance(middle_view, leaf, "cancel shift", inner_offset)?;
    let array = ArraySpec { columns: u32::MAX, rows: u32::MAX, column_pitch: p(hi, 0), row_pitch: p(0, -10) };
    let outer = database.place_array_instance(top, middle, "huge", Transform::default(), array)?;
    let snapshot = HierarchySpatialIndex::build(&database, top)?;
    let area = rect(hi, 0, hi, 2);
    assert_eq!(
        snapshot.query(&area)?,
        [PlacedShapeBounds {
            view: leaf_view,
            shape,
            layer: METAL,
            path: vec![PathStep { instance: outer, column: 2, row: 0 }, PathStep { instance: inner, column: 0, row: 0 }],
            clipped_bounds: area,
        }]
    );
    Ok(())
}

#[test]
fn near_parallel_diagonal_pitches_prune_a_giant_canceling_array() -> Result<()> {
    let mut database = Database::new()?;
    let library = database.create_library("native")?;
    let (_, top) = add_layout(&mut database, library, "top")?;
    let (leaf, view) = add_layout(&mut database, library, "leaf")?;
    let shape = database.insert_shape(view, METAL, Geometry::Label { at: p(0, 0), text: "pin".into() })?;
    let hi = Coord::MAX;
    let index = u32::MAX - 2;
    let array = ArraySpec { columns: u32::MAX, rows: u32::MAX, column_pitch: p(hi, hi), row_pitch: p(-hi, -hi + 1) };
    let transform = Transform { offset: p(0, -i64::from(index)), ..Transform::default() };
    let instance = database.place_array_instance(top, leaf, "canceling lattice", transform, array)?;
    let snapshot = HierarchySpatialIndex::build(&database, top)?;
    let area = rect(0, 0, 0, 0);
    assert_eq!(
        snapshot.query(&area)?,
        [PlacedShapeBounds { view, shape, layer: METAL, path: vec![PathStep { instance, column: index, row: index }], clipped_bounds: area }]
    );
    assert!(snapshot.query(&rect(1, 0, 1, 0))?.is_empty());
    Ok(())
}

#[test]
fn giant_parallel_arrays_prune_unattainable_offsets() -> Result<()> {
    let step = Coord::from(u32::MAX) + 1;
    for (column_pitch, row_pitch) in [(2, -2), (step, -step - 1)] {
        let mut database = Database::new()?;
        let library = database.create_library("native")?;
        let (_, top) = add_layout(&mut database, library, "top")?;
        let (leaf, view) = add_layout(&mut database, library, "leaf")?;
        database.insert_shape(view, METAL, Geometry::Label { at: p(0, 0), text: "pin".into() })?;
        let array = ArraySpec { columns: u32::MAX, rows: u32::MAX, column_pitch: p(column_pitch, 0), row_pitch: p(row_pitch, 0) };
        let instance = database.place_array_instance(top, leaf, "parallel", Transform::default(), array)?;
        let snapshot = HierarchySpatialIndex::build(&database, top)?;
        // The second pair of pitches is coprime, but column*step - row*(step+1) = 1
        // requires row >= step-1, beyond the array's last row.
        assert!(snapshot.query(&rect(1, 0, 1, 0))?.is_empty());
        let hit = snapshot.visit(&rect(0, 0, 0, 0), |hit| ControlFlow::Break(hit.path))?;
        assert_eq!(hit, ControlFlow::Break(vec![PathStep { instance, column: 0, row: 0 }]));
    }
    Ok(())
}

#[test]
fn giant_canceling_arrays_skip_repeated_misses_and_keep_occurrence_paths() -> Result<()> {
    let mut database = Database::new()?;
    let library = database.create_library("native")?;
    let (_, top) = add_layout(&mut database, library, "top")?;
    let (leaf, view) = add_layout(&mut database, library, "leaf")?;
    let left = database.insert_shape(view, METAL, Geometry::Label { at: p(0, 0), text: "left".into() })?;
    let array = ArraySpec { columns: u32::MAX, rows: u32::MAX, column_pitch: p(2, 0), row_pitch: p(-2, 0) };
    let instance = database.place_array_instance(top, leaf, "canceling", Transform::default(), array)?;
    for x in [2, 6] {
        let right = database.insert_shape(view, METAL, Geometry::Label { at: p(x, 0), text: "right".into() })?;
        let snapshot = HierarchySpatialIndex::build(&database, top)?;
        // The union box intersects the viewport at one or three reachable translations.
        assert!(snapshot.query(&rect(x / 2, 0, x / 2, 0))?.is_empty());
        database.remove_shape(view, right)?;
    }

    let snapshot = HierarchySpatialIndex::build(&database, top)?;
    let column = u32::MAX - 3;
    let x = 2 * Coord::from(column);
    let area = rect(x, 0, x, 0);
    let expected = [0, 1, 2].map(|row| PlacedShapeBounds {
        view,
        shape: left,
        layer: METAL,
        path: vec![PathStep { instance, column: column + row, row }],
        clipped_bounds: area,
    });
    assert_eq!(snapshot.query(&area)?, expected);
    let mut visited = Vec::new();
    assert_eq!(
        snapshot.visit(&area, |hit| {
            visited.push(hit);
            if visited.len() == 2 { ControlFlow::Break(()) } else { ControlFlow::Continue(()) }
        })?,
        ControlFlow::Break(())
    );
    assert_eq!(visited, expected[..2]);
    Ok(())
}

#[test]
fn parallel_pruning_handles_a_reflected_extreme_signed_pitch() -> Result<()> {
    let mut database = Database::new()?;
    let library = database.create_library("native")?;
    let (_, top) = add_layout(&mut database, library, "top")?;
    let (middle_cell, middle) = add_layout(&mut database, library, "middle")?;
    let (leaf, view) = add_layout(&mut database, library, "leaf")?;
    let shape = database.insert_shape(view, METAL, Geometry::Label { at: p(0, 0), text: "pin".into() })?;
    let positive = -(Coord::MIN / 2);
    let array = ArraySpec { columns: u32::MAX, rows: 2, column_pitch: p(Coord::MIN, Coord::MIN), row_pitch: p(positive, positive) };
    let outer = database.place_instance(top, middle_cell, "reflected", Transform { mirror_x: true, ..Transform::default() })?;
    let inner = database.place_array_instance(middle, leaf, "parallel", Transform::default(), array)?;
    let snapshot = HierarchySpatialIndex::build(&database, top)?;
    let area = rect(positive, -positive, positive, -positive);
    assert_eq!(
        snapshot.query(&area)?,
        [PlacedShapeBounds {
            view,
            shape,
            layer: METAL,
            path: vec![PathStep { instance: outer, column: 0, row: 0 }, PathStep { instance: inner, column: 0, row: 1 }],
            clipped_bounds: area,
        }]
    );
    assert!(snapshot.query(&rect(positive, -positive + 1, positive, -positive + 1))?.is_empty());
    Ok(())
}

#[test]
fn unrepresentable_projections_fall_back_to_exact_closed_box_checks() -> Result<()> {
    let mut database = Database::new()?;
    let library = database.create_library("native")?;
    let (_, top) = add_layout(&mut database, library, "top")?;
    let (leaf, view) = add_layout(&mut database, library, "leaf")?;
    let (lo, hi) = (Coord::MIN, Coord::MAX);
    let area = rect(lo, lo, hi, hi);
    let shape = database.insert_shape(view, METAL, Geometry::Rect(area))?;
    // The full viewport minus the leaf bounds spans both native coordinate ranges.
    // Projection onto either diagonal normal then exceeds i128.
    let array = ArraySpec { columns: 3, rows: 3, column_pitch: p(hi, hi), row_pitch: p(hi, -hi) };
    let instance = database.place_array_instance(top, leaf, "diagonal", Transform::default(), array)?;
    let snapshot = HierarchySpatialIndex::build(&database, top)?;
    let expected = [
        (0, 0, area),
        (0, 1, rect(-1, lo, hi, 0)),
        (0, 2, rect(hi - 1, lo, hi, -hi)),
        (1, 0, rect(-1, -1, hi, hi)),
        (1, 1, rect(hi - 1, lo, hi, hi)),
        (2, 0, rect(hi - 1, hi - 1, hi, hi)),
    ];
    let expected: Vec<_> = expected
        .into_iter()
        .map(|(column, row, clipped_bounds)| PlacedShapeBounds {
            view,
            shape,
            layer: METAL,
            path: vec![PathStep { instance, column, row }],
            clipped_bounds,
        })
        .collect();
    assert_eq!(snapshot.query(&area)?, expected);
    Ok(())
}

#[test]
fn visitor_can_stop_without_collecting_coincident_array_hits() -> Result<()> {
    let mut database = Database::new()?;
    let library = database.create_library("native")?;
    let (_, top) = add_layout(&mut database, library, "top")?;
    let (leaf, view) = add_layout(&mut database, library, "leaf")?;
    let shape = database.insert_shape(view, METAL, Geometry::Rect(rect(0, 0, 5, 3)))?;
    let array = ArraySpec { columns: u32::MAX, rows: u32::MAX, column_pitch: p(0, 0), row_pitch: p(0, 0) };
    let instance = database.place_array_instance(top, leaf, "coincident", Transform::default(), array)?;
    let snapshot = HierarchySpatialIndex::build(&database, top)?;
    let area = rect(1, 1, 3, 2);
    let first = PlacedShapeBounds { view, shape, layer: METAL, path: vec![PathStep { instance, column: 0, row: 0 }], clipped_bounds: area };
    assert_eq!(snapshot.visit(&area, ControlFlow::Break)?, ControlFlow::Break(first));
    Ok(())
}

#[test]
fn giant_coincident_blocks_skip_empty_master_bounds() -> Result<()> {
    let mut database = Database::new()?;
    let library = database.create_library("native")?;
    let (_, top) = add_layout(&mut database, library, "top")?;
    let (leaf, view) = add_layout(&mut database, library, "leaf")?;
    for x in [0, 2] {
        database.insert_shape(view, METAL, Geometry::Label { at: p(x, 0), text: "pin".into() })?;
    }
    let shape = database.insert_shape(top, METAL, Geometry::Label { at: p(1, 0), text: "top pin".into() })?;
    for (name, row_pitch) in [("coincident", p(0, 0)), ("repeated rows", p(0, 3))] {
        let array = ArraySpec { columns: u32::MAX, rows: u32::MAX, column_pitch: p(0, 0), row_pitch };
        database.place_array_instance(top, leaf, name, Transform::default(), array)?;
    }
    let area = rect(1, 0, 1, 0);
    let snapshot = HierarchySpatialIndex::build(&database, top)?;
    // An earlier hit at the top must not count as a hit in either array.
    assert_eq!(snapshot.query(&area)?, [PlacedShapeBounds { view: top, shape, layer: METAL, path: vec![], clipped_bounds: area }]);
    Ok(())
}

#[test]
fn snapshot_skips_legacy_arrays_with_no_elements() -> Result<()> {
    let mut database = Database::new()?;
    let library = database.create_library("native")?;
    let (_, top) = add_layout(&mut database, library, "top")?;
    let (leaf, view) = add_layout(&mut database, library, "leaf")?;
    let area = rect(0, 0, 5, 3);
    database.insert_shape(view, METAL, Geometry::Rect(area))?;
    let array = ArraySpec { columns: 1, rows: 1, column_pitch: p(0, 0), row_pitch: p(0, 0) };
    let instance = database.place_array_instance(top, leaf, "old array", Transform::default(), array)?;
    let mut parts = database.to_parts();
    let stored =
        parts.views.iter_mut().find_map(|view| view.instances.get_mut(&instance)).ok_or_else(|| Refusal::invalid("test", "missing array"))?;
    stored.array = Some(ArraySpec { rows: 0, ..array });
    let database = Database::from_parts(parts)?;
    let snapshot = HierarchySpatialIndex::build(&database, top)?;
    assert!(snapshot.query(&area)?.is_empty());
    Ok(())
}

#[test]
fn missing_layouts_and_unsupported_bounds_are_reported_at_snapshot_build() -> Result<()> {
    let mut database = Database::new()?;
    let library = database.create_library("native")?;
    let (_, top) = add_layout(&mut database, library, "top")?;
    let empty = HierarchySpatialIndex::build(&database, top)?;
    assert!(empty.query(&rect(0, 0, 0, 0))?.is_empty());
    let missing = database.create_cell(library, "symbol only")?;
    let symbol = database.add_view(missing, ViewKind::Symbol)?;
    assert!(matches!(HierarchySpatialIndex::build(&database, symbol), Err(Refusal::Invalid { .. })));
    let on_top = database.place_instance(top, missing, "offscreen", Transform { offset: p(100, 100), ..Transform::default() })?;
    assert!(matches!(HierarchySpatialIndex::build(&database, top), Err(Refusal::Invalid { reason, .. }) if reason.contains("has no layout view")));
    database.remove_instance(top, on_top)?;
    let (leaf, view) = add_layout(&mut database, library, "leaf")?;
    database.insert_shape(view, METAL, Geometry::Path(Path { points: vec![p(0, 0), p(10, 0)], width: 4, end: PathEnd::Round }))?;
    database.place_instance(top, leaf, "offscreen wire", Transform { offset: p(100, 100), ..Transform::default() })?;
    assert!(matches!(HierarchySpatialIndex::build(&database, top), Err(Refusal::Unsupported { .. })));
    Ok(())
}

/// With a shape on every level, the paths of the hits grow with the square of the depth.
#[test]
fn a_query_refuses_to_collect_more_than_its_limit() -> Result<()> {
    let mut database = Database::new()?;
    let library = database.create_library("native")?;
    let area = rect(0, 0, 1, 1);
    let mut below: Option<CellId> = None;
    let mut top = ViewId(0);
    for index in 0..60 {
        let (cell, view) = add_layout(&mut database, library, &format!("c{index}"))?;
        database.insert_shape(view, METAL, Geometry::Rect(area))?;
        if let Some(below) = below.replace(cell) {
            database.place_instance(view, below, "below", Transform::default())?;
        }
        top = view;
    }
    let snapshot = HierarchySpatialIndex::build(&database, top)?;
    let hits = snapshot.query(&area)?;
    let bytes = 60 * size_of::<PlacedShapeBounds>() + (60 * 59 / 2) * size_of::<PathStep>();
    assert_eq!(hits.len(), 60);
    assert_eq!(snapshot.query_within(&area, bytes)?, hits);
    assert!(matches!(snapshot.query_within(&area, bytes - 1), Err(Refusal::Unsupported { .. })));
    assert_eq!(snapshot.query_within(&rect(5, 5, 6, 6), 0)?, []);
    Ok(())
}

fn shapes() -> impl Strategy<Value = Vec<Geometry>> {
    prop::collection::vec(
        (0u8..4, -8i64..=8, -8i64..=8, 0i64..=8, 0i64..=8).prop_map(|(kind, x, y, width, height)| match kind {
            0 => Geometry::Rect(rect(x, y, x + width, y + height)),
            1 => Geometry::Label { at: p(x, y), text: "tag".into() },
            2 => Geometry::Path(Path { points: vec![p(x, y), p(x + 4, y)], width: 2, end: PathEnd::HalfWidth }),
            _ => Geometry::Polygon(Polygon { points: vec![p(x, y), p(x + width + 1, y), p(x, y + height + 1)] }),
        }),
        0..4,
    )
}

fn placements() -> impl Strategy<Value = (Transform, Option<ArraySpec>)> {
    let orientation = (any::<bool>(), 0u8..4, -15i64..=15, -15i64..=15).prop_map(|(mirror_x, turn, x, y)| Transform {
        mirror_x,
        rotation: Rotation::from_quarter_turns(turn),
        offset: p(x, y),
    });
    let pitches = prop_oneof![
        3 => (-8i64..=8, -8i64..=8, -8i64..=8, -8i64..=8).prop_map(|(cx, cy, rx, ry)| (p(cx, cy), p(rx, ry))),
        2 => (-3i64..=3, -3i64..=3, -3i64..=3, -3i64..=3)
            .prop_map(|(x, y, column, row)| (p(x * column, y * column), p(x * row, y * row))),
        1 => Just((p(0, 0), p(0, 0))),
    ];
    let arrays =
        (1u32..=4, 1u32..=4, pitches).prop_map(|(columns, rows, (column_pitch, row_pitch))| ArraySpec { columns, rows, column_pitch, row_pitch });
    (orientation, prop::option::of(arrays))
}

fn place(database: &mut Database, view: ViewId, master: CellId, name: &str, placement: (Transform, Option<ArraySpec>)) -> Result<()> {
    let (transform, array) = placement;
    match array {
        Some(array) => database.place_array_instance(view, master, name, transform, array)?,
        None => database.place_instance(view, master, name, transform)?,
    };
    Ok(())
}

fn order(hits: &mut [PlacedShapeBounds]) {
    hits.sort_unstable_by(|a, b| (&a.path, a.shape).cmp(&(&b.path, b.shape)));
}

/// A test-only closed-box intersection, independent of the wide viewport implementation.
fn overlap(a: Rect, b: Rect) -> Option<Rect> {
    let x = a.min.x.max(b.min.x)..=a.max.x.min(b.max.x);
    let y = a.min.y.max(b.min.y)..=a.max.y.min(b.max.y);
    (!x.is_empty() && !y.is_empty()).then(|| rect(*x.start(), *y.start(), *x.end(), *y.end()))
}

proptest! {
    #[test]
    fn viewport_matches_independently_flattened_bounds_for_small_dags(
        top_shapes in shapes(), mid_shapes in shapes(), leaf_shapes in shapes(),
        top_reference in placements(), mid_reference in placements(), direct_reference in placements(),
        windows in prop::collection::vec((-40i64..=40, -40i64..=40, 0i64..=20, 0i64..=20), 2..5),
        anchor in any::<u16>(),
    ) {
        let mut database = Database::new()?;
        let library = database.create_library("native")?;
        let (_, top) = add_layout(&mut database, library, "top")?;
        let (mid, middle) = add_layout(&mut database, library, "middle")?;
        let (leaf, bottom) = add_layout(&mut database, library, "leaf")?;
        let mut shape_views = BTreeMap::new();
        for (view, shapes, layer) in [(top, top_shapes, LayerId(2)), (middle, mid_shapes, LayerId(4)), (bottom, leaf_shapes, METAL)] {
            for geometry in shapes {
                shape_views.insert(database.insert_shape(view, layer, geometry)?, view);
            }
        }
        place(&mut database, middle, leaf, "leaf array", mid_reference)?;
        place(&mut database, top, mid, "middle array", top_reference)?;
        place(&mut database, top, leaf, "repeated leaf", direct_reference)?;

        let snapshot = HierarchySpatialIndex::build(&database, top)?;
        prop_assert_eq!(snapshot.layouts.len(), 3);
        let flat = database.flatten(top)?;
        let mut windows: Vec<_> = windows.into_iter().map(|(x, y, w, h)| rect(x, y, x + w, y + h)).collect();
        // Anchor one point query on a generated occurrence. Uniform viewport samples alone
        // would often land in empty space and miss contact and clipping regressions.
        if !flat.is_empty() {
            let corner = flat[usize::from(anchor) % flat.len()].shape.geometry.bounding_box()?.min;
            windows.push(Rect { min: corner, max: corner });
        }
        for area in windows {
            let mut reference = Vec::new();
            for flat in &flat {
                if let Some(clipped_bounds) = overlap(area, flat.shape.geometry.bounding_box()?) {
                    reference.push(PlacedShapeBounds {
                        view: shape_views[&flat.shape.id],
                        shape: flat.shape.id,
                        layer: flat.shape.layer,
                        path: flat.path.clone(),
                        clipped_bounds,
                    });
                }
            }
            order(&mut reference);
            prop_assert_eq!(snapshot.query(&area)?, &reference[..]);
            let mut visited = Vec::new();
            let flow = snapshot.visit(&area, |hit| { visited.push(hit); ControlFlow::<()>::Continue(()) })?;
            prop_assert_eq!(flow, ControlFlow::Continue(()));
            order(&mut visited);
            prop_assert_eq!(visited, reference);
        }
    }
}
