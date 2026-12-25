//! Walks over deep, large and random hierarchies, compared with recursive ones.

use proptest::prelude::*;
use siliconcraft_geometry::{Path, PathEnd, Polygon, Rotation};
use siliconcraft_pdk::LayerId;

use super::*;
use crate::ArraySpec;

const METAL: LayerId = LayerId(1);

fn point(x: i64, y: i64) -> Point {
    Point { x, y }
}

fn rect(x0: i64, y0: i64, x1: i64, y1: i64) -> Geometry {
    Geometry::Rect(Rect { min: point(x0, y0), max: point(x1, y1) })
}

fn at(x: i64, y: i64) -> Transform {
    Transform { offset: point(x, y), ..Transform::default() }
}

fn row(columns: u32) -> ArraySpec {
    ArraySpec { columns, rows: 1, column_pitch: point(1, 0), row_pitch: point(0, 1) }
}

fn cells(db: &mut Database, count: usize) -> Result<Vec<(CellId, ViewId)>> {
    let library = db.create_library("lib")?;
    let mut layout = |index| {
        let cell = db.create_cell(library, &format!("c{index}"))?;
        Ok((cell, db.add_view(cell, ViewKind::Layout)?))
    };
    (0..count).map(&mut layout).collect()
}

/// All elements of an instance with their transforms, listed before any is used.
fn all_elements(instance: &Instance, corners_only: bool) -> Result<Vec<(u32, u32, Transform)>> {
    let Some(array) = instance.array else {
        return Ok(vec![(0, 0, instance.transform)]);
    };
    let wanted = |index: u32, count: u32| !corners_only || index == 0 || index == count - 1;
    let mut out = Vec::new();
    for row in (0..array.rows).filter(|&row| wanted(row, array.rows)) {
        for column in (0..array.columns).filter(|&column| wanted(column, array.columns)) {
            let offset = |c: i64, r: i64| {
                let sum = i128::from(column) * i128::from(c) + i128::from(row) * i128::from(r);
                i64::try_from(sum).map_err(|_| Refusal::overflow(if corners_only { "box" } else { "flat" }))
            };
            let shift = at(offset(array.column_pitch.x, array.row_pitch.x)?, offset(array.column_pitch.y, array.row_pitch.y)?);
            out.push((column, row, instance.transform.compose(&shift)?));
        }
    }
    Ok(out)
}

fn flatten_recursively(db: &Database, view: ViewId, to_top: &Transform, path: &[PathStep], out: &mut Vec<FlatShape>) -> Result<()> {
    let here = db.view(view)?;
    for shape in here.shapes.values() {
        out.push(FlatShape { path: path.to_vec(), shape: Shape { geometry: transform_geometry(&shape.geometry, to_top)?, ..shape.clone() } });
    }
    for instance in here.instances.values() {
        let master = db.master_view("flat", instance.master, here.kind)?;
        for (column, row, element) in all_elements(instance, false)? {
            let path = [path, &[PathStep { instance: instance.id, column, row }]].concat();
            flatten_recursively(db, master, &element.compose(to_top)?, &path, out)?;
        }
    }
    Ok(())
}

fn box_recursively(db: &Database, view: ViewId) -> Result<Option<Rect>> {
    let here = db.view(view)?;
    let mut bounds = None;
    for shape in here.shapes.values() {
        bounds = grow(bounds, shape.geometry.bounding_box()?)?;
    }
    for instance in here.instances.values() {
        if let Some(inner) = box_recursively(db, db.master_view("box", instance.master, here.kind)?)? {
            for (_, _, element) in all_elements(instance, true)? {
                bounds = grow(bounds, Rect::from_corners(element.apply(inner.min)?, element.apply(inner.max)?))?;
            }
        }
    }
    Ok(bounds)
}

fn placements_recursively(db: &Database, view: ViewId) -> Result<u128> {
    let here = db.view(view)?;
    // Flattening does not look into the master of an array without elements.
    here.instances.values().filter(|instance| element_count(instance) != 0).try_fold(0, |total, instance| {
        let below = placements_recursively(db, db.master_view("flat", instance.master, here.kind)?)?;
        Ok(total + u128::from(element_count(instance)) * (1 + below))
    })
}

/// The name of the model's operation in place of the real one, which the model does not know.
fn renamed<T>(result: Result<T>, what: &'static str) -> Result<T> {
    result.map_err(|refusal| match refusal {
        Refusal::Invalid { what: "database::Database::flatten" | "database::Database::bounding_box", reason } => Refusal::Invalid { what, reason },
        Refusal::Overflow { what: "database::Database::flatten" | "database::Database::bounding_box" } => Refusal::overflow(what),
        other => other,
    })
}

/// Mostly small numbers, and some at the ends of the range.
fn coordinate() -> impl Strategy<Value = i64> {
    prop_oneof![30 => -20i64..20, 1 => (i64::MAX - 20)..=i64::MAX, 1 => i64::MIN..(i64::MIN + 20)]
}

fn any_point() -> impl Strategy<Value = Point> {
    (coordinate(), coordinate()).prop_map(|(x, y)| point(x, y))
}

fn any_geometry() -> impl Strategy<Value = Geometry> {
    prop_oneof![
        4 => (any_point(), any_point()).prop_map(|(a, b)| Geometry::Rect(Rect::from_corners(a, b))),
        1 => prop::collection::vec(any_point(), 3..6).prop_map(|points| Geometry::Polygon(Polygon { points })),
        1 => (any_point(), 0i64..9).prop_map(|(from, length)| {
            let to = point(from.x, from.y.saturating_add(length));
            Geometry::Path(Path { points: vec![from, to], width: 2, end: PathEnd::Flush })
        }),
        1 => (any_point(), "[a-z]{1,9}").prop_map(|(at, text)| Geometry::Label { at, text }),
    ]
}

fn any_placement() -> impl Strategy<Value = (prop::sample::Index, Transform, Option<ArraySpec>)> {
    let transform = (any::<bool>(), 0u8..4, any_point()).prop_map(|(mirror_x, turns, offset)| Transform {
        mirror_x,
        rotation: Rotation::from_quarter_turns(turns),
        offset,
    });
    let array = (0u32..4, 0u32..4, any_point(), any_point()).prop_map(|(columns, rows, column_pitch, row_pitch)| ArraySpec {
        columns,
        rows,
        column_pitch,
        row_pitch,
    });
    (any::<prop::sample::Index>(), transform, prop::option::of(array))
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(1500))]

    /// The same shapes, paths and boxes in the same order, and the same first refusal.
    #[test]
    fn random_hierarchies_match_a_recursive_walk(
        contents in prop::collection::vec(
            (prop::collection::vec(any_geometry(), 0..3), prop::collection::vec(any_placement(), 0..3), prop::bool::weighted(0.97)),
            1..5,
        ),
    ) {
        let mut db = Database::new()?;
        let library = db.create_library("lib")?;
        let mut cells: Vec<CellId> = Vec::new();
        let mut arrays = BTreeMap::new();
        let mut top = None;
        for (index, (shapes, placements, has_layout)) in contents.into_iter().enumerate() {
            let cell = db.create_cell(library, &format!("c{index}"))?;
            if has_layout {
                let view = db.add_view(cell, ViewKind::Layout)?;
                for geometry in shapes {
                    db.insert_shape(view, METAL, geometry)?;
                }
                for (step, (master, transform, array)) in placements.into_iter().enumerate().filter(|_| !cells.is_empty()) {
                    let instance = db.place_instance(view, cells[master.index(cells.len())], &format!("i{step}"), transform)?;
                    arrays.insert(instance, array);
                }
                top = Some(view);
            }
            cells.push(cell);
        }
        // Arrays without elements cannot be placed, only loaded.
        let mut parts = db.to_parts();
        parts.views.iter_mut().flat_map(|view| view.instances.values_mut()).for_each(|instance| instance.array = arrays[&instance.id]);
        let db = Database::from_parts(parts)?;
        let Some(top) = top else {
            return Ok(());
        };

        let mut expected = Vec::new();
        let expected = flatten_recursively(&db, top, &Transform::default(), &[], &mut expected).map(|()| expected);
        let flat = db.flatten(top);
        prop_assert_eq!(renamed(flat.clone(), "flat"), expected);
        let empty = || Refusal::invalid("box", "the view and everything under it is empty");
        prop_assert_eq!(renamed(db.bounding_box(top), "box"), box_recursively(&db, top).and_then(|bounds| bounds.ok_or_else(empty)));

        if let Ok(flat) = flat {
            let size = db.flat_size(db.view(top)?)?;
            let steps: usize = flat.iter().map(|shape| shape.path.len()).sum();
            prop_assert_eq!((size.shapes, size.steps), (flat.len() as u128, steps as u128));
            prop_assert_eq!(size.placements, placements_recursively(&db, top)?);
            prop_assert_eq!(db.placed_count(top)?, flat.len() as u128 + size.placements);
            let contents: usize = flat.iter().map(|shape| match &shape.shape.geometry {
                Geometry::Rect(_) => 0,
                Geometry::Polygon(polygon) => 16 * polygon.points.len(),
                Geometry::Path(path) => 16 * path.points.len(),
                Geometry::Label { text, .. } => text.len(),
            }).sum();
            prop_assert_eq!(size.bytes(), (flat.len() * size_of::<FlatShape>() + steps * size_of::<PathStep>() + contents) as u128);
            // Exactly as much as there is fits within a limit.
            prop_assert_eq!(db.flatten_within(top, size.bytes(), size.placements)?, flat);
            for (max_bytes, max_placements) in [(size.bytes().checked_sub(1), Some(u128::MAX)), (Some(u128::MAX), size.placements.checked_sub(1))] {
                if let (Some(max_bytes), Some(max_placements)) = (max_bytes, max_placements) {
                    let refused = db.flatten_within(top, max_bytes, max_placements);
                    prop_assert!(matches!(&refused, Err(Refusal::Unsupported { what: "database::Database::flatten", .. })), "{:?}", refused);
                }
            }
        }
    }
}

/// Each of 100,000 cells places the next. The walks, loading and one more placement manage it, far
/// beyond what fits on the call stack.
#[test]
fn a_design_nested_100_000_deep_is_loaded_measured_and_flattened() -> Result<()> {
    const DEPTH: usize = 100_000;
    let mut db = Database::new()?;
    let cells = cells(&mut db, DEPTH)?;
    for pair in cells.windows(2) {
        db.place_instance(pair[0].1, pair[1].0, "below", at(1, 0))?;
    }
    let ((first, top), (last, bottom)) = (cells[0], cells[DEPTH - 1]);
    db.insert_shape(bottom, METAL, rect(0, 0, 5, 5))?;
    let cyclic = db.place_instance(bottom, first, "loop", Transform::default());
    assert!(matches!(&cyclic, Err(Refusal::Invalid { reason, .. }) if reason.contains("cyclic")), "{cyclic:?}");

    let mut parts = db.to_parts();
    let loaded = Database::from_parts(parts.clone())?;
    assert!(loaded == db);
    let moved = DEPTH as i64 - 1;
    let hierarchy = loaded.hierarchy(top)?;
    assert_eq!((hierarchy.len(), hierarchy.first(), hierarchy.last()), (DEPTH, Some(&(first, 0)), Some(&(last, DEPTH - 1))));
    assert_eq!(loaded.bounding_box(top)?, Rect { min: point(moved, 0), max: point(moved + 5, 5) });
    let flat = loaded.flatten(top)?;
    assert_eq!(flat.iter().map(|shape| (shape.path.len(), &shape.shape.geometry)).collect::<Vec<_>>(), [(DEPTH - 1, &rect(moved, 0, moved + 5, 5))]);

    // With the last cell placing the first, every cell contains itself.
    let looping = Instance {
        id: InstanceId(parts.next_id),
        name: "loop".into(),
        master: first,
        transform: at(0, 0),
        array: None,
        parameters: Vec::new(),
        placed_for: None,
    };
    parts.next_id += 1;
    parts.views.iter_mut().filter(|view| view.id == bottom).for_each(|view| view.instances.extend([(looping.id, looping.clone())]));
    let refused = Database::from_parts(parts);
    assert!(matches!(&refused, Err(Refusal::Invalid { reason, .. }) if reason == "instance \"below\" makes the hierarchy cyclic"), "{refused:?}");
    Ok(())
}

#[test]
fn a_result_beyond_the_limits_is_refused_before_it_is_expanded() -> Result<()> {
    let mut db = Database::new()?;
    let cells = cells(&mut db, 200)?;
    let limit = |refused: Result<Vec<FlatShape>>, text: &str| {
        let refused = refused.map(|flat| flat.len());
        assert!(matches!(&refused, Err(Refusal::Unsupported { reason, .. }) if reason.contains(text)), "{refused:?} without {text:?}");
    };
    // An array of an empty cell takes no memory, only time.
    let (empty, top) = (cells[1].0, cells[0].1);
    db.place_array_instance(top, empty, "row", at(0, 0), row(1 << 24))?;
    assert_eq!(db.flatten(top)?, []);
    db.place_instance(top, empty, "one more", at(0, 0))?;
    limit(db.flatten(top), "more than 16777216 instances");
    assert!(matches!(db.bounding_box(top), Err(Refusal::Invalid { .. })), "nothing to measure");

    // Each cell places the next twice, so there are more placements than a u128 counts.
    for (index, pair) in cells[2..].windows(2).enumerate() {
        db.place_instance(pair[0].1, pair[1].0, "left", at(0, 0))?;
        db.place_array_instance(pair[0].1, pair[1].0, "right", at(1 << (index % 60), 0), row(1))?;
    }
    db.insert_shape(cells[199].1, METAL, rect(0, 0, 1, 1))?;
    assert_eq!(db.flat_size(db.view(cells[2].1)?)?.placements, u128::MAX);
    assert_eq!(db.placed_count(cells[2].1)?, u128::MAX);
    assert_eq!(db.flatten(cells[190].1)?.len(), 1 << 9);
    limit(db.flatten_within(cells[190].1, 50_000, 1 << 24), "more than 50000 bytes");
    Ok(())
}

/// A shape on every level is a short file, but the paths to the shapes grow with the square of the depth.
#[test]
fn paths_count_towards_the_size_of_a_deep_result() -> Result<()> {
    let mut db = Database::new()?;
    let cells = cells(&mut db, 500)?;
    for (index, &(_, view)) in cells.iter().enumerate() {
        db.insert_shape(view, METAL, rect(0, 0, 1, 1))?;
        if let Some(&(next, _)) = cells.get(index + 1) {
            db.place_instance(view, next, "below", at(0, 0))?;
        }
    }
    let size = db.flat_size(db.view(cells[0].1)?)?;
    assert_eq!((size.shapes, size.steps, size.placements), (500, 500 * 499 / 2, 499));
    assert_eq!(db.flatten(cells[0].1)?.len(), 500);
    assert!(matches!(db.flatten_within(cells[0].1, 500 * 499 / 2 * 16, u128::MAX), Err(Refusal::Unsupported { .. })));
    Ok(())
}

#[test]
fn sizes_beyond_the_range_stay_at_its_end() {
    let mut size = FlatSize { shapes: u128::MAX / 2, ..FlatSize::default() };
    size.place(FlatSize { placements: 1, shapes: u128::MAX / 2, steps: u128::MAX, contents: 0 }, u128::from(u64::MAX));
    assert_eq!((size.placements, size.shapes, size.steps), (2 * u128::from(u64::MAX), u128::MAX, u128::MAX));
    assert_eq!(size.bytes(), u128::MAX);
}

/// The paths to 12,000 shapes take more than 1 GiB. A cell without a layout comes first on the way down,
/// so without the limit this ends at once with another refusal, and never takes the memory.
#[test]
fn the_public_limit_on_the_result_is_one_gibibyte() -> Result<()> {
    let mut db = Database::new()?;
    let cells = cells(&mut db, 12_000)?;
    let library = db.cell(cells[0].0)?.library;
    let bare = db.create_cell(library, "without a layout")?;
    db.place_instance(cells[0].1, bare, "first", at(0, 0))?;
    for (index, &(_, view)) in cells.iter().enumerate() {
        db.insert_shape(view, METAL, rect(0, 0, 1, 1))?;
        if let Some(&(next, _)) = cells.get(index + 1) {
            db.place_instance(view, next, "below", at(0, 0))?;
        }
    }
    let refused = db.flatten(cells[0].1);
    assert!(matches!(&refused, Err(Refusal::Unsupported { reason, .. }) if reason.contains("more than 1073741824 bytes")), "{refused:?}");
    // Below the first cell nothing is without a layout, and the last 1,000 shapes fit.
    assert_eq!(db.flatten(cells[11_000].1)?.len(), 1_000);
    Ok(())
}

/// The largest array has more elements than a `u32` counts. Its corners are still found exactly.
#[test]
fn the_box_of_the_largest_array_comes_from_its_corners() -> Result<()> {
    let mut db = Database::new()?;
    let cells = cells(&mut db, 2)?;
    db.insert_shape(cells[1].1, METAL, rect(0, 0, 1, 1))?;
    let array = ArraySpec { columns: u32::MAX, rows: u32::MAX, column_pitch: point(2, 0), row_pitch: point(0, -3) };
    db.place_array_instance(cells[0].1, cells[1].0, "all", at(0, 0), array)?;
    let last = i64::from(u32::MAX - 1);
    assert_eq!(db.bounding_box(cells[0].1)?, Rect { min: point(0, -3 * last), max: point(2 * last + 1, 1) });
    assert_eq!(db.flat_size(db.view(cells[0].1)?)?.placements, u128::from(u32::MAX).pow(2));
    Ok(())
}

/// A schematic draws the symbols it places, so those are what its size counts, and not the circuits behind
/// them.
#[test]
fn the_size_of_a_schematic_is_that_of_its_symbols() -> Result<()> {
    let mut db = Database::new()?;
    let library = db.create_library("lib")?;
    let part = db.create_cell(library, "part")?;
    let (symbol, circuit) = (db.add_view(part, ViewKind::Symbol)?, db.add_view(part, ViewKind::Schematic)?);
    for _ in 0..10 {
        db.insert_shape(symbol, METAL, rect(0, 0, 1, 1))?;
    }
    db.insert_shape(circuit, METAL, rect(0, 0, 1, 1))?;
    let top = db.create_cell(library, "top")?;
    let sheet = db.add_view(top, ViewKind::Schematic)?;
    db.place_instance(sheet, part, "u1", at(0, 0))?;

    let ten = 10 * (size_of::<FlatShape>() + size_of::<PathStep>()) as u128;
    assert_eq!(db.flatten_within(sheet, ten, 1)?.len(), 10);
    let refused = db.flatten_within(sheet, ten - 1, 1);
    assert!(matches!(&refused, Err(Refusal::Unsupported { reason, .. }) if reason.contains("bytes")), "{refused:?}");
    Ok(())
}
