use siliconcraft_geometry::{Path, PathEnd, Point, Polygon, Rect, Rotation, Transform};
use siliconcraft_pdk::LayerId;

use crate::*;

const METAL1: LayerId = LayerId(1);

fn rect(x0: i64, y0: i64, x1: i64, y1: i64) -> Geometry {
    Geometry::Rect(Rect { min: Point { x: x0, y: y0 }, max: Point { x: x1, y: y1 } })
}

fn bounds(x0: i64, y0: i64, x1: i64, y1: i64) -> Rect {
    Rect { min: Point { x: x0, y: y0 }, max: Point { x: x1, y: y1 } }
}

fn at(x: i64, y: i64) -> Transform {
    Transform { offset: Point { x, y }, ..Transform::default() }
}

/// A library with one cell, and that cell's layout view.
fn layout_cell(db: &mut Database, library: LibraryId, name: &str) -> Result<(CellId, ViewId)> {
    let cell = db.create_cell(library, name)?;
    let view = db.add_view(cell, ViewKind::Layout)?;
    Ok((cell, view))
}

#[test]
fn a_new_database_is_empty_and_consistent() -> Result<()> {
    let db = Database::new()?;
    assert_eq!(db.revision()?, Revision(0));
    assert_eq!(db.libraries().count(), 0);
    assert!(db.dangling_references()?.is_empty());
    Ok(())
}

#[test]
fn names_are_checked_and_unique_in_their_scope() -> Result<()> {
    let mut db = Database::new()?;
    let lib = db.create_library("analog")?;
    assert!(matches!(db.create_library("analog"), Err(Refusal::Invalid { .. })));
    assert!(matches!(db.create_library(""), Err(Refusal::Invalid { .. })));
    assert!(matches!(db.create_library(" padded"), Err(Refusal::Invalid { .. })));
    let other = db.create_library("digital")?;
    let (cell, view) = layout_cell(&mut db, lib, "inv")?;
    // The same cell name in another library is a different cell.
    assert!(db.create_cell(other, "inv").is_ok());
    assert!(matches!(db.create_cell(lib, "inv"), Err(Refusal::Invalid { .. })));
    assert!(matches!(db.add_view(cell, ViewKind::Layout), Err(Refusal::Invalid { .. })));
    db.create_net(view, "vdd")?;
    assert!(matches!(db.create_net(view, "vdd"), Err(Refusal::Invalid { .. })));
    assert_eq!(db.find_cell(lib, "inv")?, cell);
    assert_eq!(db.find_view(cell, ViewKind::Layout)?, Some(view));
    assert_eq!(db.find_view(cell, ViewKind::Schematic)?, None);
    assert!(matches!(db.find_cell(lib, "nand2"), Err(Refusal::Invalid { .. })));
    Ok(())
}

#[test]
fn identifiers_are_never_reused_and_revisions_track_changes() -> Result<()> {
    let mut db = Database::new()?;
    let lib = db.create_library("lib")?;
    let (_, view) = layout_cell(&mut db, lib, "top")?;
    let first = db.insert_shape(view, METAL1, rect(0, 0, 1, 1))?;
    db.remove_shape(view, first)?;
    let second = db.insert_shape(view, METAL1, rect(0, 0, 1, 1))?;
    assert!(second > first, "a removed shape's id is not handed out again");
    let before = db.revision()?;
    assert!(db.create_library("lib").is_err());
    assert_eq!(db.revision()?, before, "a refused change does not advance the revision");
    db.insert_shape(view, METAL1, rect(0, 0, 2, 2))?;
    assert_eq!(db.revision()?, Revision(before.0 + 1));
    Ok(())
}

#[test]
fn edits_refuse_to_change_an_exhausted_revision() -> Result<()> {
    let mut db = Database::new()?;
    let lib = db.create_library("lib")?;
    let (cell, view) = layout_cell(&mut db, lib, "top")?;
    let leaf = db.create_cell(lib, "leaf")?;
    let shape = db.insert_shape(view, METAL1, rect(0, 0, 1, 1))?;
    let instance = db.place_instance(view, leaf, "i0", Transform::default())?;
    let net = db.create_net(view, "vdd")?;
    db.set_parameter(view, instance, "w", "1u")?;

    let mut parts = db.to_parts();
    parts.revision = Revision(u64::MAX - 1);
    let mut db = Database::from_parts(parts)?;
    db.create_library("last")?;
    assert_eq!(db.revision()?, Revision(u64::MAX));
    let exhausted = db.clone();

    let attempts = [
        ("create library", db.create_library("extra").map(|_| ())),
        ("set read-only", db.set_read_only(lib, true)),
        ("create cell", db.create_cell(lib, "other").map(|_| ())),
        ("add view", db.add_view(cell, ViewKind::Schematic).map(|_| ())),
        ("insert shape", db.insert_shape(view, METAL1, rect(0, 0, 2, 2)).map(|_| ())),
        ("remove shape", db.remove_shape(view, shape).map(|_| ())),
        ("place instance", db.place_instance(view, leaf, "i1", Transform::default()).map(|_| ())),
        ("remove instance", db.remove_instance(view, instance).map(|_| ())),
        ("move instance", db.move_instance(view, instance, at(5, 5)).map(|_| ())),
        ("add parameter", db.set_parameter(view, instance, "l", "180n").map(|_| ())),
        ("replace parameter", db.set_parameter(view, instance, "w", "2u").map(|_| ())),
        ("assign net", db.assign_net(view, shape, Some(net)).map(|_| ())),
        ("create net", db.create_net(view, "out").map(|_| ())),
    ];
    for (operation, result) in attempts {
        assert!(matches!(result, Err(Refusal::Overflow { .. })), "{operation} returned {result:?}");
    }

    assert!(matches!(db.create_library(""), Err(Refusal::Invalid { .. })));
    assert!(matches!(db.remove_shape(view, ShapeId(999)), Err(Refusal::Invalid { .. })));
    assert!(matches!(db.assign_net(view, shape, Some(NetId(999))), Err(Refusal::Invalid { .. })));
    assert_eq!(db, exhausted);
    Ok(())
}

#[test]
fn an_exhausted_id_counter_does_not_consume_the_last_revision() -> Result<()> {
    let mut db = Database::new()?;
    let library = db.create_library("lib")?;
    let mut parts = db.to_parts();
    parts.next_id = u64::MAX;
    parts.revision = Revision(u64::MAX - 1);
    let mut db = Database::from_parts(parts)?;
    let before = db.clone();
    assert!(matches!(db.create_library("extra"), Err(Refusal::Overflow { .. })));
    assert_eq!(db, before);
    db.set_read_only(library, true)?;
    assert_eq!(db.revision()?, Revision(u64::MAX));
    Ok(())
}

#[test]
fn shapes_are_validated_and_removed() -> Result<()> {
    let mut db = Database::new()?;
    let lib = db.create_library("lib")?;
    let (_, view) = layout_cell(&mut db, lib, "top")?;
    assert!(matches!(db.insert_shape(view, METAL1, rect(5, 0, 0, 5)), Err(Refusal::Invalid { .. })));
    let two_points = Geometry::Polygon(Polygon { points: vec![Point::default(), Point { x: 1, y: 0 }] });
    assert!(matches!(db.insert_shape(view, METAL1, two_points), Err(Refusal::Invalid { .. })));
    let shape = db.insert_shape(view, METAL1, rect(0, 0, 10, 10))?;
    assert_eq!(db.view(view)?.shapes.len(), 1);
    assert_eq!(db.remove_shape(view, shape)?.geometry, rect(0, 0, 10, 10));
    assert!(matches!(db.remove_shape(view, shape), Err(Refusal::Invalid { .. })));
    assert!(matches!(db.insert_shape(ViewId(999), METAL1, rect(0, 0, 1, 1)), Err(Refusal::Invalid { .. })));
    Ok(())
}

#[test]
fn read_only_libraries_refuse_edits() -> Result<()> {
    let mut db = Database::new()?;
    let pdk = db.create_library("pdk")?;
    let (_, view) = layout_cell(&mut db, pdk, "nfet")?;
    db.set_read_only(pdk, true)?;
    assert!(matches!(db.create_cell(pdk, "pfet"), Err(Refusal::Invalid { .. })));
    assert!(matches!(db.insert_shape(view, METAL1, rect(0, 0, 1, 1)), Err(Refusal::Invalid { .. })));
    // A read-only cell can still be placed elsewhere.
    let lib = db.create_library("design")?;
    let (_, top) = layout_cell(&mut db, lib, "top")?;
    let nfet = db.find_cell(pdk, "nfet")?;
    assert!(db.place_instance(top, nfet, "M1", Transform::default()).is_ok());
    Ok(())
}

#[test]
fn cyclic_placements_are_refused() -> Result<()> {
    let mut db = Database::new()?;
    let lib = db.create_library("lib")?;
    let (a, a_layout) = layout_cell(&mut db, lib, "a")?;
    let (b, b_layout) = layout_cell(&mut db, lib, "b")?;
    let b_schematic = db.add_view(b, ViewKind::Schematic)?;
    assert!(matches!(db.place_instance(a_layout, a, "self", Transform::default()), Err(Refusal::Invalid { .. })));
    db.place_instance(a_layout, b, "b0", Transform::default())?;
    assert!(matches!(db.place_instance(b_layout, a, "a0", Transform::default()), Err(Refusal::Invalid { .. })));
    // A cycle through a different kind of view is still a cycle.
    assert!(matches!(db.place_instance(b_schematic, a, "a0", Transform::default()), Err(Refusal::Invalid { .. })));
    assert!(matches!(db.place_instance(a_layout, b, "b0", Transform::default()), Err(Refusal::Invalid { .. })), "duplicate name");
    assert!(matches!(db.place_instance(a_layout, CellId(999), "x", Transform::default()), Err(Refusal::Invalid { .. })));
    Ok(())
}

/// `top` places `mid` and `leaf`; `mid` places `leaf` twice, once mirrored; `leaf` is a 10 x 20 rectangle.
fn three_levels(db: &mut Database) -> Result<(ViewId, CellId, CellId, CellId)> {
    let lib = db.create_library("lib")?;
    let (leaf, leaf_view) = layout_cell(db, lib, "leaf")?;
    db.insert_shape(leaf_view, METAL1, rect(0, 0, 10, 20))?;
    let (mid, mid_view) = layout_cell(db, lib, "mid")?;
    db.place_instance(mid_view, leaf, "l0", Transform::default())?;
    db.place_instance(mid_view, leaf, "l1", Transform { mirror_x: true, rotation: Rotation::R0, offset: Point { x: 50, y: 0 } })?;
    let (top, top_view) = layout_cell(db, lib, "top")?;
    db.insert_shape(top_view, METAL1, rect(-5, -5, 0, 0))?;
    db.place_instance(top_view, mid, "m0", at(1000, 0))?;
    db.place_instance(top_view, leaf, "l0", Transform { mirror_x: false, rotation: Rotation::R90, offset: Point { x: 100, y: 0 } })?;
    Ok((top_view, top, mid, leaf))
}

#[test]
fn hierarchy_lists_each_cell_at_its_deepest_level() -> Result<()> {
    let mut db = Database::new()?;
    let (top_view, top, mid, leaf) = three_levels(&mut db)?;
    assert_eq!(db.hierarchy(top_view)?, vec![(top, 0), (mid, 1), (leaf, 2)]);
    Ok(())
}

#[test]
fn flattening_moves_every_shape_into_the_top_coordinates() -> Result<()> {
    let mut db = Database::new()?;
    let (top_view, ..) = three_levels(&mut db)?;
    let flat = db.flatten(top_view)?;
    let mut geometries: Vec<_> = flat.iter().map(|f| (f.path.len(), f.shape.geometry.clone())).collect();
    geometries.sort_by_key(|(depth, g)| (*depth, format!("{g:?}")));
    assert_eq!(
        geometries,
        vec![
            (0, rect(-5, -5, 0, 0)),
            (1, rect(80, 0, 100, 10)),     // R90 about the origin, then +100 in x
            (2, rect(1000, 0, 1010, 20)),  // through mid at +1000
            (2, rect(1050, -20, 1060, 0)), // mirrored in mid, then +1000
        ]
    );
    Ok(())
}

#[test]
fn the_bounding_box_matches_the_flattened_shapes() -> Result<()> {
    let mut db = Database::new()?;
    let (top_view, ..) = three_levels(&mut db)?;
    let flat = db.flatten(top_view)?;
    let mut expected: Option<Rect> = None;
    for f in &flat {
        if let Geometry::Rect(r) = f.shape.geometry {
            expected = Some(match expected {
                Some(e) => e.union(&r)?,
                None => r,
            });
        }
    }
    assert_eq!(Some(db.bounding_box(top_view)?), expected);
    assert_eq!(db.bounding_box(top_view)?, bounds(-5, -20, 1060, 20));
    Ok(())
}

#[test]
fn arrays_expand_by_pitch_in_parent_coordinates() -> Result<()> {
    let mut db = Database::new()?;
    let lib = db.create_library("lib")?;
    let (leaf, leaf_view) = layout_cell(&mut db, lib, "leaf")?;
    db.insert_shape(leaf_view, METAL1, rect(0, 0, 10, 20))?;
    let (_, top_view) = layout_cell(&mut db, lib, "top")?;
    let array = ArraySpec { columns: 3, rows: 2, column_pitch: Point { x: 50, y: 0 }, row_pitch: Point { x: 0, y: 40 } };
    let revision = db.revision()?;
    let instance = db.place_array_instance(top_view, leaf, "arr", Transform { rotation: Rotation::R90, ..Transform::default() }, array)?;
    assert_eq!(db.revision()?, Revision(revision.0 + 1));
    assert_eq!(db.view(top_view)?.instances.get(&instance).and_then(|instance| instance.array), Some(array));
    let flat = db.flatten(top_view)?;
    assert_eq!(flat.len(), 6);
    let last = flat.iter().find(|f| f.path.first().is_some_and(|s| s.column == 2 && s.row == 1));
    assert_eq!(last.map(|f| f.shape.geometry.clone()), Some(rect(80, 40, 100, 50)));
    assert_eq!(db.bounding_box(top_view)?, bounds(-20, 0, 100, 50));
    Ok(())
}

#[test]
fn array_placement_refusals_leave_identifiers_and_revision_intact() -> Result<()> {
    let mut db = Database::new()?;
    let lib = db.create_library("lib")?;
    let (parent, parent_view) = layout_cell(&mut db, lib, "parent")?;
    let (master, master_view) = layout_cell(&mut db, lib, "master")?;
    let array = ArraySpec { columns: 2, rows: 3, column_pitch: Point { x: -10, y: 0 }, row_pitch: Point { x: 0, y: 20 } };
    let transform = Transform::default();
    db.place_array_instance(parent_view, master, "arr", transform, array)?;
    let before = db.clone();
    for invalid in [
        db.place_array_instance(parent_view, master, "empty", transform, ArraySpec { columns: 0, ..array }),
        db.place_array_instance(parent_view, master, "arr", transform, array),
        db.place_array_instance(master_view, parent, "cycle", transform, array),
        db.place_array_instance(parent_view, CellId(u64::MAX), "missing", transform, array),
    ] {
        assert!(matches!(invalid, Err(Refusal::Invalid { .. })));
    }
    assert_eq!(db, before);
    db.set_read_only(lib, true)?;
    let before = db.clone();
    assert!(matches!(db.place_array_instance(parent_view, master, "locked", transform, array), Err(Refusal::Invalid { .. })));
    assert_eq!(db, before);
    Ok(())
}

#[test]
fn a_schematic_draws_the_symbols_it_places_and_descends_into_schematics() -> Result<()> {
    let mut db = Database::new()?;
    let lib = db.create_library("lib")?;
    let device = db.create_cell(lib, "nch")?;
    let device_symbol = db.add_view(device, ViewKind::Symbol)?;
    db.insert_shape(device_symbol, METAL1, rect(-1, -1, 1, 1))?;
    let child = db.create_cell(lib, "inv")?;
    let schematic = db.add_view(child, ViewKind::Schematic)?;
    db.insert_shape(schematic, METAL1, rect(-9000, -9000, 9000, 9000))?;
    db.place_instance(schematic, device, "M1", Transform::default())?;
    let top = db.create_cell(lib, "top")?;
    let top_view = db.add_view(top, ViewKind::Schematic)?;
    let instance = db.place_instance(top_view, child, "X1", at(1000, 0))?;
    for refused in [db.flatten(top_view).map(|_| ()), db.bounding_box(top_view).map(|_| ())] {
        assert!(
            matches!(&refused, Err(Refusal::Invalid { reason, .. }) if reason.contains("\"inv\" is placed but has no Symbol view")),
            "{refused:?}"
        );
    }

    let symbol = db.add_view(child, ViewKind::Symbol)?;
    let body = db.insert_shape(symbol, METAL1, rect(0, 0, 400, 300))?;
    let flat: Vec<_> = db.flatten(top_view)?.into_iter().map(|f| (f.path, f.shape.id, f.shape.geometry)).collect();
    assert_eq!(flat, [(vec![PathStep { instance, column: 0, row: 0 }], body, rect(1000, 0, 1400, 300))]);
    assert_eq!(db.bounding_box(top_view)?, bounds(1000, 0, 1400, 300));
    assert_eq!(db.hierarchy(top_view)?, vec![(top, 0), (child, 1), (device, 2)]);
    Ok(())
}

#[test]
fn what_cannot_be_measured_is_refused() -> Result<()> {
    let mut db = Database::new()?;
    let lib = db.create_library("lib")?;
    let (_, empty) = layout_cell(&mut db, lib, "empty")?;
    assert!(matches!(db.bounding_box(empty), Err(Refusal::Invalid { .. })));
    // A placed cell with no layout view cannot be flattened into a layout.
    let symbol_only = db.create_cell(lib, "symbol_only")?;
    db.add_view(symbol_only, ViewKind::Symbol)?;
    let (_, top) = layout_cell(&mut db, lib, "top")?;
    db.place_instance(top, symbol_only, "s0", Transform::default())?;
    assert!(matches!(db.flatten(top), Err(Refusal::Invalid { .. })));
    let (_, wired) = layout_cell(&mut db, lib, "wired")?;
    let wire = Path { points: vec![Point::default(), Point { x: 100, y: 0 }], width: 10, end: PathEnd::Round };
    db.insert_shape(wired, METAL1, Geometry::Path(wire))?;
    assert!(matches!(db.bounding_box(wired), Err(Refusal::Unsupported { .. })));
    Ok(())
}

#[test]
fn bounding_boxes_include_wire_width_and_caps_through_hierarchy() -> Result<()> {
    let mut db = Database::new()?;
    let lib = db.create_library("lib")?;
    let (leaf, leaf_view) = layout_cell(&mut db, lib, "wired")?;
    let wire =
        Path { points: vec![Point::default(), Point { x: 10, y: 0 }, Point { x: 10, y: 8 }], width: 4, end: PathEnd::Extended { begin: 3, end: 5 } };
    db.insert_shape(leaf_view, METAL1, Geometry::Path(wire))?;
    assert_eq!(db.bounding_box(leaf_view)?, bounds(-3, -2, 12, 13));

    let (_, top_view) = layout_cell(&mut db, lib, "top")?;
    db.place_instance(top_view, leaf, "wired", Transform { mirror_x: true, rotation: Rotation::R90, offset: Point { x: 100, y: -50 } })?;
    assert_eq!(db.bounding_box(top_view)?, bounds(98, -53, 113, -38));
    Ok(())
}

#[test]
fn dangling_references_are_reported() -> Result<()> {
    let mut db = Database::new()?;
    let (top_view, _, mid, _) = three_levels(&mut db)?;
    assert!(db.dangling_references()?.is_empty());
    db.cells.remove(&mid);
    let found = db.dangling_references()?;
    assert!(found.iter().any(|f| f.contains("places missing cell")), "{found:?}");
    assert!(found.iter().any(|f| f.contains("lists cell")), "{found:?}");
    let net = NetId(12345);
    if let Some(shape) = db.views.get_mut(&top_view).and_then(|v| v.shapes.values_mut().next()) {
        shape.net = Some(net);
    }
    assert!(db.dangling_references()?.iter().any(|f| f.contains("missing net")));
    Ok(())
}

#[test]
fn the_same_edits_build_the_same_database() -> Result<()> {
    let mut a = Database::new()?;
    let mut b = Database::new()?;
    three_levels(&mut a)?;
    three_levels(&mut b)?;
    assert_eq!(a, b);
    Ok(())
}

#[test]
fn nested_transforms_apply_the_inner_placement_first() -> Result<()> {
    let mut db = Database::new()?;
    let lib = db.create_library("lib")?;
    let (leaf, leaf_view) = layout_cell(&mut db, lib, "leaf")?;
    db.insert_shape(leaf_view, METAL1, rect(0, 0, 10, 20))?;
    let (mid, mid_view) = layout_cell(&mut db, lib, "mid")?;
    db.place_instance(mid_view, leaf, "l0", Transform { mirror_x: false, rotation: Rotation::R90, offset: Point { x: 100, y: 0 } })?;
    let (_, top_view) = layout_cell(&mut db, lib, "top")?;
    db.place_instance(top_view, mid, "m0", Transform { mirror_x: true, rotation: Rotation::R0, offset: Point { x: 0, y: 1000 } })?;
    // (0,0) -> R90 + (100,0) = (100,0) -> mirror + (0,1000) = (100,1000);
    // (10,20) -> (80,10) -> (80,990).
    let flat = db.flatten(top_view)?;
    assert_eq!(flat.iter().map(|f| f.shape.geometry.clone()).collect::<Vec<_>>(), vec![rect(80, 990, 100, 1000)]);
    assert_eq!(db.bounding_box(top_view)?, bounds(80, 990, 100, 1000));
    Ok(())
}

#[test]
fn instances_move_and_take_parameters_and_shapes_take_nets() -> Result<()> {
    let mut db = Database::new()?;
    let lib = db.create_library("lib")?;
    let (leaf, _) = layout_cell(&mut db, lib, "leaf")?;
    let (_, top) = layout_cell(&mut db, lib, "top")?;
    let instance = db.place_instance(top, leaf, "l0", Transform::default())?;
    assert_eq!(db.move_instance(top, instance, at(5, 5))?, Transform::default());
    assert_eq!(db.view(top)?.instances.get(&instance).map(|i| i.transform), Some(at(5, 5)));
    assert_eq!(db.set_parameter(top, instance, "w", "1u")?, None);
    assert_eq!(db.set_parameter(top, instance, "l", "180n")?, None);
    assert_eq!(db.set_parameter(top, instance, "w", "2u")?, Some("1u".to_string()));
    let parameters = db.view(top)?.instances.get(&instance).map(|i| i.parameters.clone());
    assert_eq!(parameters, Some(vec![("w".to_string(), "2u".to_string()), ("l".to_string(), "180n".to_string())]));
    let shape = db.insert_shape(top, METAL1, rect(0, 0, 1, 1))?;
    let net = db.create_net(top, "out")?;
    assert_eq!(db.assign_net(top, shape, Some(net))?, None);
    assert_eq!(db.assign_net(top, shape, None)?, Some(net));
    assert!(matches!(db.assign_net(top, shape, Some(NetId(999))), Err(Refusal::Invalid { .. })));
    assert!(matches!(db.move_instance(top, InstanceId(999), at(0, 0)), Err(Refusal::Invalid { .. })));
    Ok(())
}

#[test]
fn restoring_never_repeats_an_id_or_a_revision() -> Result<()> {
    let mut db = Database::new()?;
    let lib = db.create_library("lib")?;
    let earlier = db.clone();
    let cell = db.create_cell(lib, "a")?;
    let revision = db.revision()?;
    db.restore(earlier)?;
    assert!(db.cell(cell).is_err(), "the cell is gone");
    assert!(db.revision()? > revision, "the revision moved forward");
    assert!(db.create_cell(lib, "b")? > cell, "the undone cell's id is not reused");
    Ok(())
}

#[test]
fn a_restore_that_would_exhaust_the_revision_leaves_the_design_intact() -> Result<()> {
    let mut earlier = Database::new()?;
    earlier.create_library("earlier")?;
    let mut parts = Database::new()?.to_parts();
    parts.revision = Revision(u64::MAX - 1);
    let mut current = Database::from_parts(parts)?;
    current.restore(earlier)?;
    assert_eq!(current.revision()?, Revision(u64::MAX));
    assert_eq!(current.libraries().count(), 1);

    let before = current.clone();
    assert!(matches!(current.restore(Database::new()?), Err(Refusal::Overflow { .. })));
    assert_eq!(current, before);
    Ok(())
}
