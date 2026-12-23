use siliconcraft_database::{ArraySpec, CellId, LibraryId};
use siliconcraft_geometry::{PathEnd, Rotation};

use super::*;

const METAL: LayerId = LayerId(1);
const CUT: LayerId = LayerId(2);
const OTHER: LayerId = LayerId(3);

fn point(x: i64, y: i64) -> Point {
    Point { x, y }
}

fn rect(x0: i64, y0: i64, x1: i64, y1: i64) -> Rect {
    Rect { min: point(x0, y0), max: point(x1, y1) }
}

fn polygon(points: &[(i64, i64)]) -> Geometry {
    Geometry::Polygon(Polygon { points: points.iter().map(|&(x, y)| point(x, y)).collect() })
}

fn layout_cell(database: &mut Database, library: LibraryId, name: &str) -> Result<(CellId, ViewId)> {
    let cell = database.create_cell(library, name)?;
    let view = database.add_view(cell, ViewKind::Layout)?;
    Ok((cell, view))
}

#[test]
fn clips_merged_layer_shapes_and_applies_booleans_without_editing() -> Result<()> {
    let mut db = Database::new()?;
    let lib = db.create_library("lib")?;
    let (_, top) = layout_cell(&mut db, lib, "top")?;
    let metal = db.insert_shape(top, METAL, Geometry::Rect(rect(0, 0, 6, 4)))?;
    let corner = db.insert_shape(top, METAL, polygon(&[(4, 1), (8, 1), (8, 3), (6, 3), (6, 5), (4, 5)]))?;
    let wire = db.insert_shape(top, METAL, Geometry::Path(Path { points: vec![point(8, 2), point(10, 2)], width: 2, end: PathEnd::Flush }))?;
    let label = db.insert_shape(top, METAL, Geometry::Label { at: point(40, 40), text: "tag".into() })?;
    let empty = db.insert_shape(top, METAL, Geometry::Rect(rect(11, 0, 11, 10)))?;
    db.insert_shape(top, CUT, Geometry::Rect(rect(5, -1, 7, 2)))?;
    // Neither the diagonal outline nor its layer contributes to these operations.
    db.insert_shape(top, OTHER, polygon(&[(0, 0), (5, 0), (5, 5)]))?;
    db.set_read_only(lib, true)?;
    let before = db.clone();

    assert_eq!(shapes_on_layer(&db, top, METAL, false)?, [metal, corner, wire, label, empty]);
    let clipped = layer_region(&db, top, METAL, &rect(2, 0, 9, 4))?;
    assert_eq!(clipped.area()?, 22);
    assert_eq!(clipped.bounding_box()?, rect(2, 0, 9, 4));
    assert!(layer_region(&db, top, METAL, &rect(10, 0, 12, 4))?.is_empty(), "boundary contact has no area");
    assert!(layer_region(&db, top, LayerId(99), &rect(0, 0, 10, 10))?.is_empty());

    for (op, area) in [(BooleanOp::Union, 37), (BooleanOp::Intersection, 3), (BooleanOp::Difference, 31), (BooleanOp::Xor, 34)] {
        assert_eq!(boolean_layers(&db, top, METAL, CUT, op)?.area()?, area, "{op:?}");
    }
    assert_eq!(boolean_layers(&db, top, CUT, METAL, BooleanOp::Difference)?.area()?, 3);
    assert_eq!(boolean_layers(&db, top, METAL, METAL, BooleanOp::Intersection)?.area()?, 34);
    assert!(boolean_layers(&db, top, METAL, METAL, BooleanOp::Xor)?.is_empty());
    assert_eq!(db, before);
    Ok(())
}

#[test]
fn walks_nested_array_placements_in_top_coordinates_without_transforming_other_layers() -> Result<()> {
    let mut db = Database::new()?;
    let library = db.create_library("lib")?;
    let (leaf, leaf_view) = layout_cell(&mut db, library, "leaf")?;
    let leaf_shape = db.insert_shape(leaf_view, METAL, Geometry::Rect(rect(0, 0, 2, 1)))?;
    db.insert_shape(leaf_view, OTHER, Geometry::Rect(rect(i64::MAX - 1, 0, i64::MAX, 1)))?;
    let label = db.insert_shape(leaf_view, METAL, Geometry::Label { at: point(i64::MAX, 0), text: "edge".into() })?;
    let (mid, mid_view) = layout_cell(&mut db, library, "mid")?;
    let array = db.place_instance(mid_view, leaf, "array", Transform { rotation: Rotation::R90, offset: point(10, 20), ..Transform::default() })?;
    let (_, top) = layout_cell(&mut db, library, "top")?;
    let local = db.insert_shape(top, METAL, Geometry::Rect(rect(-1, -1, 0, 0)))?;
    db.place_instance(top, mid, "mirror", Transform { rotation: Rotation::R90, mirror_x: true, offset: point(100, 0) })?;
    let mut parts = db.to_parts();
    let instance = parts
        .views
        .iter_mut()
        .find(|view| view.id == mid_view)
        .and_then(|view| view.instances.get_mut(&array))
        .ok_or_else(|| Refusal::invalid("test", "missing array instance"))?;
    instance.array = Some(ArraySpec { columns: 2, rows: 2, column_pitch: point(5, 0), row_pitch: point(0, 7) });
    let db = Database::from_parts(parts)?;

    assert_eq!(shapes_on_layer(&db, top, METAL, false)?, [local]);
    assert_eq!(shapes_on_layer(&db, top, METAL, true)?, [leaf_shape, label, local]);
    let clipped = layer_region(&db, top, METAL, &rect(121, 8, 128, 15))?;
    let expected = Region::from_rectangles(vec![rect(121, 9, 122, 10), rect(121, 14, 122, 15), rect(127, 9, 128, 10), rect(127, 14, 128, 15)])?;
    assert_eq!(clipped, expected);
    assert_eq!(boolean_layers(&db, top, METAL, CUT, BooleanOp::Union)?.area()?, 9);
    assert!(matches!(layer_region(&db, top, OTHER, &rect(120, 0, 130, 10)), Err(Refusal::Overflow { .. })));
    Ok(())
}

#[test]
fn skips_unrelated_subtrees_and_arrays_with_no_elements() -> Result<()> {
    let mut db = Database::new()?;
    let library = db.create_library("lib")?;
    let (other, other_view) = layout_cell(&mut db, library, "other")?;
    db.insert_shape(other_view, OTHER, Geometry::Rect(rect(0, 0, 1, 1)))?;
    let (mid, mid_view) = layout_cell(&mut db, library, "mid")?;
    db.place_instance(mid_view, other, "other", Transform { offset: point(2, 0), ..Transform::default() })?;
    let (empty_child, empty_view) = layout_cell(&mut db, library, "empty_array_master")?;
    let unplaced = db.insert_shape(empty_view, METAL, Geometry::Rect(rect(0, 0, 2, 2)))?;
    let (_, top) = layout_cell(&mut db, library, "top")?;
    let local = db.insert_shape(top, METAL, Geometry::Rect(rect(0, 0, 1, 1)))?;
    db.place_instance(top, mid, "far", Transform { offset: point(i64::MAX, 0), ..Transform::default() })?;
    let empty_array = db.place_instance(top, empty_child, "empty_array", Transform::default())?;
    let mut parts = db.to_parts();
    let instance = parts
        .views
        .iter_mut()
        .find(|view| view.id == top)
        .and_then(|view| view.instances.get_mut(&empty_array))
        .ok_or_else(|| Refusal::invalid("test", "missing empty array"))?;
    instance.array = Some(ArraySpec { columns: 0, rows: u32::MAX, column_pitch: point(0, 0), row_pitch: point(0, 0) });
    let db = Database::from_parts(parts)?;

    assert_eq!(shapes_on_layer(&db, top, METAL, true)?, [unplaced, local]);
    assert_eq!(layer_region(&db, top, METAL, &rect(0, 0, 3, 3))?.area()?, 1);
    assert!(matches!(boolean_layers(&db, top, METAL, OTHER, BooleanOp::Union), Err(Refusal::Overflow { .. })));
    Ok(())
}

#[test]
fn refuses_hierarchies_beyond_the_corner_limit_before_expanding_them() -> Result<()> {
    let mut db = Database::new()?;
    let library = db.create_library("lib")?;
    let (leaf, leaf_view) = layout_cell(&mut db, library, "leaf")?;
    db.insert_shape(leaf_view, METAL, Geometry::Rect(rect(0, 0, 1, 1)))?;
    // Nesting multiplies past any machine word: (2^32 - 1)^2 leaves in each of (2^32 - 1)^2 rows.
    let most = ArraySpec { columns: u32::MAX, rows: u32::MAX, column_pitch: point(0, 0), row_pitch: point(0, 0) };
    let (mid, mid_view) = layout_cell(&mut db, library, "mid")?;
    db.place_array_instance(mid_view, leaf, "leaves", Transform::default(), most)?;
    let (outer, outer_view) = layout_cell(&mut db, library, "outer")?;
    db.place_array_instance(outer_view, mid, "mids", Transform::default(), most)?;
    let (_, top) = layout_cell(&mut db, library, "top")?;
    db.place_array_instance(top, outer, "outers", Transform::default(), most)?;
    let refused = |result: Result<Region>| matches!(result, Err(Refusal::Unsupported { reason, .. }) if reason.contains("limit of 16777216"));
    assert!(refused(merged_layer(&db, top, METAL)));
    assert!(refused(layer_region(&db, top, METAL, &rect(0, 0, 1, 1))));
    assert!(refused(boolean_layers(&db, top, METAL, CUT, BooleanOp::Union)));
    assert!(merged_layer(&db, top, CUT)?.is_empty(), "layers without placed geometry are unaffected");
    assert_eq!(merged_layer(&db, leaf_view, METAL)?.area()?, 1);
    Ok(())
}

/// A large array of a deep chain of cells has few corners and very many placed cells.
#[test]
fn refuses_to_walk_through_more_placed_cells_than_the_limit() -> Result<()> {
    let mut db = Database::new()?;
    let library = db.create_library("lib")?;
    let (mut below, leaf_view) = layout_cell(&mut db, library, "leaf")?;
    // Without the limit, the first leaf that is placed overflows, so the walk ends at once.
    db.insert_shape(leaf_view, METAL, Geometry::Rect(rect(i64::MAX - 1, 0, i64::MAX, 1)))?;
    let side = |columns: u32| ArraySpec { columns, rows: 2048, column_pitch: point(0, 0), row_pitch: point(0, 0) };
    let mut walked = 1;
    for level in 0..64 {
        let (cell, view) = layout_cell(&mut db, library, &format!("level {level}"))?;
        let offset = point(i64::from(level == 0), 0);
        db.place_instance(view, below, "below", Transform { offset, ..Transform::default() })?;
        below = cell;
        walked += 1;
    }
    let (_, most) = layout_cell(&mut db, library, "most")?;
    db.place_array_instance(most, below, "array", Transform::default(), side(2016))?;
    assert!(walked * 2016 * 2048 < 1 << 28 && walked * 2048 * 2048 > 1 << 28);
    assert!(matches!(merged_layer(&db, most, METAL), Err(Refusal::Overflow { .. })), "this many are walked");
    let (_, beyond) = layout_cell(&mut db, library, "beyond")?;
    db.place_array_instance(beyond, below, "array", Transform::default(), side(2048))?;
    let refused = format!("places {} cells above the queried layers, more than the limit of 268435456", walked * 2048 * 2048 + 1);
    assert!(matches!(merged_layer(&db, beyond, METAL), Err(Refusal::Unsupported { reason, .. }) if reason.contains(&refused)));
    // Cells that hold nothing on the layer are not walked.
    assert!(merged_layer(&db, beyond, CUT)?.is_empty());
    Ok(())
}

/// The outlines of a merged layer do not know their shapes any more, but whoever has to fix one does
/// need to know which it is.
#[test]
fn a_refused_outline_is_named() -> Result<()> {
    let mut db = Database::new()?;
    let library = db.create_library("lib")?;
    let (leaf, view) = layout_cell(&mut db, library, "leaf")?;
    let (_, top) = layout_cell(&mut db, library, "top")?;
    db.place_instance(top, leaf, "leaf", Transform { offset: point(7, 0), ..Transform::default() })?;
    db.insert_shape(view, METAL, polygon(&[(0, 0), (4, 0), (4, 4), (0, 4)]))?;
    let wire = |points: Vec<Point>, width| Geometry::Path(Path { points, width, end: PathEnd::Flush });
    let cases = [
        (polygon(&[(0, 0), (4, 0), (4, 4)]), "non-Manhattan"),
        (polygon(&[(0, 0), (4, 0), (4, 4), (2, 4), (2, -2), (0, -2)]), "simple boundary"),
        (wire(vec![point(0, 0), point(4, 4)], 2), "non-Manhattan"),
        (wire(vec![point(0, 0), point(4, 0)], 3), "odd width"),
    ];
    for (geometry, reason) in cases {
        let shape = db.insert_shape(view, METAL, geometry)?;
        for result in [merged_layer(&db, top, METAL), boolean_layers(&db, top, CUT, METAL, BooleanOp::Union)] {
            let refusal = result.err().map(|refusal| refusal.to_string()).unwrap_or_default();
            assert!(refusal.contains(&format!("{shape:?} in cell \"leaf\": ")) && refusal.contains(reason), "{refusal}");
        }
        db.remove_shape(view, shape)?;
    }
    assert_eq!(merged_layer(&db, top, METAL)?.area()?, 16);
    Ok(())
}

#[test]
fn refuses_unsupported_selected_geometry_and_missing_layouts() -> Result<()> {
    let mut db = Database::new()?;
    let library = db.create_library("lib")?;
    let (cell, top) = layout_cell(&mut db, library, "top")?;
    let schematic = db.add_view(cell, ViewKind::Schematic)?;
    assert!(matches!(shapes_on_layer(&db, schematic, METAL, true), Err(Refusal::Invalid { .. })));

    let outside = Geometry::Path(Path { points: vec![point(50, 50), point(60, 50)], width: 2, end: PathEnd::Round });
    db.insert_shape(top, METAL, outside)?;
    assert!(matches!(layer_region(&db, top, METAL, &rect(0, 0, 2, 2)), Err(Refusal::Unsupported { .. })));
    assert!(layer_region(&db, top, METAL, &rect(0, 0, 0, 2))?.is_empty());
    assert!(matches!(layer_region(&db, top, CUT, &rect(5, 0, 0, 2)), Err(Refusal::Invalid { .. })));

    let missing = db.create_cell(library, "no_layout")?;
    db.place_instance(top, missing, "missing", Transform::default())?;
    assert!(shapes_on_layer(&db, top, CUT, false)?.is_empty());
    assert!(matches!(shapes_on_layer(&db, top, CUT, true), Err(Refusal::Invalid { .. })));
    assert!(matches!(layer_region(&db, top, CUT, &rect(0, 0, 2, 2)), Err(Refusal::Invalid { .. })));
    Ok(())
}
