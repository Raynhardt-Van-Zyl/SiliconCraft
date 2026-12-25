use proptest::prelude::*;
use siliconcraft_database::{ArraySpec, LibraryId, ViewKind};
use siliconcraft_geometry::{Path, PathEnd, Rotation, Transform};

use super::*;
use crate::merged_layer;

const GATE: LayerId = LayerId(1);
const OTHER: LayerId = LayerId(2);

fn p(x: i64, y: i64) -> Point {
    Point { x, y }
}

fn rect(x0: i64, y0: i64, x1: i64, y1: i64) -> Rect {
    Rect { min: p(x0, y0), max: p(x1, y1) }
}

fn polygon(points: &[(i64, i64)]) -> Geometry {
    Geometry::Polygon(Polygon { points: points.iter().map(|&(x, y)| p(x, y)).collect() })
}

fn cell(database: &mut Database, library: LibraryId, name: &str) -> Result<(CellId, ViewId)> {
    let cell = database.create_cell(library, name)?;
    Ok((cell, database.add_view(cell, ViewKind::Layout)?))
}

/// A cell in a top view, and the top view.
fn leaf_in_top() -> Result<(Database, CellId, [ViewId; 2])> {
    let mut database = Database::new()?;
    let library = database.create_library("lib")?;
    let (leaf, below) = cell(&mut database, library, "leaf")?;
    let (_, top) = cell(&mut database, library, "top")?;
    Ok((database, leaf, [below, top]))
}

fn region(rectangles: &[Rect]) -> Region {
    Region::from_rectangles(rectangles.to_vec()).unwrap()
}

/// Straight up to y = 240, then a bend to the right.
fn bent() -> Geometry {
    polygon(&[(100, -20), (200, -20), (200, 240), (260, 300), (160, 300), (100, 240)])
}

#[test]
fn a_bend_beside_the_area_leaves_a_rectangle_in_it() -> Result<()> {
    for way in 0..8 {
        let (mut database, leaf, [below, top]) = leaf_in_top()?;
        let shape = database.insert_shape(below, GATE, bent())?;
        database.insert_shape(below, GATE, Geometry::Rect(rect(-50, 100, 120, 110)))?;
        let to_top = Transform { mirror_x: way >= 4, rotation: Rotation::from_quarter_turns(way % 4), offset: p(1000, -500) };
        database.place_instance(top, leaf, "leaf", to_top)?;
        let placed = |rectangles: &[Rect]| -> Result<Region> {
            let moved = |rect: &Rect| Ok(Rect::from_corners(to_top.apply(rect.min)?, to_top.apply(rect.max)?));
            Region::from_rectangles(rectangles.iter().map(moved).collect::<Result<_>>()?)
        };
        let found = layer_over(&database, top, GATE, &placed(&[rect(0, 0, 300, 240)])?)?;
        assert_eq!(found, placed(&[rect(100, 0, 200, 240), rect(0, 100, 100, 110)])?);
        assert!(layer_over(&database, top, GATE, &placed(&[rect(0, 250, 110, 400)])?)?.is_empty());

        // The refusal has the edge and the area in the coordinates of the top view.
        let text = layer_over(&database, top, GATE, &placed(&[rect(0, 0, 300, 241)])?).unwrap_err().to_string();
        // Both edges of the bend run through it, and either can be named.
        let mut ends = Vec::new();
        for (a, b) in [(p(100, 240), p(160, 300)), (p(200, 240), p(260, 300))] {
            let (a, b) = (to_top.apply(a)?, to_top.apply(b)?);
            ends.extend([(a, b), (b, a)].map(|(a, b)| format!("from ({}, {}) to ({}, {}) runs through", a.x, a.y, b.x, b.y)));
        }
        assert!(text.contains(&format!("layout::layer_over does not support this: {shape:?} in cell \"leaf\": its sloped edge")), "{text}");
        assert!(ends.iter().any(|ends| text.contains(ends)) && text.contains("that layer 1 is cut to"), "{text}");
    }
    Ok(())
}

#[test]
fn a_refusal_names_the_shape_that_it_is_about() -> Result<()> {
    let (mut database, leaf, [below, top]) = leaf_in_top()?;
    let over = region(&[rect(0, 0, 300, 240)]);
    // A bend that does no harm comes first.
    database.insert_shape(top, GATE, bent())?;
    database.place_instance(top, leaf, "leaf", Transform::default())?;
    let wire = |points, width, end| Geometry::Path(Path { points, width, end });
    for (geometry, reason) in [
        (polygon(&[(0, 0), (30, 0), (0, 30)]), "its sloped edge from (30, 0) to (0, 30) runs through"),
        (polygon(&[(0, 0), (4, 4), (4, 0), (0, 4)]), "simple boundary"),
        (polygon(&[(0, 0), (4, 0), (4, 4), (2, 4), (2, -2), (0, -2)]), "simple boundary"),
        (wire(vec![p(900, 900), p(910, 910)], 2, PathEnd::Flush), "non-Manhattan"),
        (wire(vec![p(900, 900), p(910, 900)], 2, PathEnd::Round), "round"),
    ] {
        let shape = database.insert_shape(below, GATE, geometry)?;
        let text = layer_over(&database, top, GATE, &over).unwrap_err().to_string();
        assert!(text.contains(&format!("{shape:?} in cell \"leaf\": ")) && text.contains(reason), "{reason}: {text}");
        database.remove_shape(below, shape)?;
    }
    assert_eq!(layer_over(&database, top, GATE, &over)?, region(&[rect(100, 0, 200, 240)]));
    assert!(layer_over(&database, top, OTHER, &over)?.is_empty());
    assert!(layer_over(&database, top, GATE, &Region::default())?.is_empty());
    Ok(())
}

#[test]
fn the_first_sloped_shape_is_one_that_is_really_placed() -> Result<()> {
    let (mut database, leaf, [below, top]) = leaf_in_top()?;
    let edge = [p(200, 240), p(260, 300)];
    let shape = database.insert_shape(below, GATE, bent())?;
    let first = |database: &Database, layer| first_sloped_shape(database, top, layer);
    assert_eq!(first(&database, GATE)?, None);
    // An array without elements places nothing, and neither do shapes without a slope count.
    let array = |columns| ArraySpec { columns, rows: 1, column_pitch: p(1000, 0), row_pitch: p(0, 0) };
    let placed = database.place_array_instance(top, leaf, "two", Transform::default(), array(2))?;
    database.insert_shape(top, GATE, Geometry::Rect(rect(0, 0, 9, 9)))?;
    database.insert_shape(top, GATE, polygon(&[(0, 0), (9, 0), (9, 5), (5, 5), (5, 9), (0, 9)]))?;
    let mut parts = database.to_parts();
    let instance = parts.views.iter_mut().find_map(|view| view.instances.get_mut(&placed)).unwrap();
    instance.array = Some(array(0));
    assert_eq!(first(&Database::from_parts(parts)?, GATE)?, None);
    assert_eq!((first(&database, GATE)?, first(&database, OTHER)?), (Some(SlopedShape { shape, cell: leaf, edge }), None));
    // The top view comes before what it places.
    let own = database.insert_shape(top, GATE, bent())?;
    assert_eq!(first(&database, GATE)?.map(|found| found.shape), Some(own));
    Ok(())
}

#[test]
fn both_limits_are_checked_at_their_exact_count() -> Result<()> {
    let (mut database, leaf, [below, top]) = leaf_in_top()?;
    // Two slabs, the upper one beside the area. The box of the lower one meets all three rectangles, and it has area in two.
    database.insert_shape(below, GATE, bent())?;
    database.place_instance(top, leaf, "leaf", Transform::default())?;
    let over = region(&[rect(0, 0, 150, 10), rect(0, 20, 150, 30), rect(200, 40, 300, 50)]);
    let run = |parts, compared| layer_over_within(&database, top, GATE, &over, Limits { parts, compared });
    assert_eq!(run(2, 3)?, region(&[rect(100, 0, 150, 10), rect(100, 20, 150, 30)]));
    let text = |result: Result<Region>| result.unwrap_err().to_string();
    assert!(text(run(1, 3)).contains("layer 1 have more than the limit of 1 pieces in the rectangles they are cut to"));
    assert!(text(run(2, 2)).contains("layer 1 have more than the limit of 2 pieces close to the rectangles they are cut to"));
    Ok(())
}

/// A rectangle, an L or a plate with a corner cut off.
fn shape() -> impl Strategy<Value = Geometry> {
    (0i64..12, 0i64..12, 2i64..7, 2i64..7, 0u8..4).prop_map(|(x, y, width, height, kind)| {
        let (right, top) = (x + width, y + height);
        match kind {
            0 => Geometry::Rect(rect(x, y, right, top)),
            1 => polygon(&[(x, y), (right, y), (right, y + 1), (x + 1, y + 1), (x + 1, top), (x, top)]),
            2 => polygon(&[(x, y), (right, y), (right, top - 1), (x + 1, top), (x, top)]),
            _ => polygon(&[(x, y), (right, y), (right + 2, top), (x + 2, top)]),
        }
    })
}

fn is_sloped(shape: &Geometry) -> bool {
    matches!(shape, Geometry::Polygon(polygon) if polygon.angle_class() != Ok(AngleClass::Manhattan))
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(600))]

    /// Without slopes this is the merged layer cut to the area. With slopes it is what the layer has with steps of a unit
    /// square in place of them, because no slope is in the area.
    #[test]
    fn it_is_the_merged_layer_cut_to_the_area(
        shapes in prop::collection::vec(shape(), 1..7),
        areas in prop::collection::vec((-15i64..25, -15i64..25, 1i64..14, 1i64..14), 1..4),
        way in 0u8..8,
        slopes in any::<bool>(),
    ) {
        let (mut database, leaf, [below, top]) = leaf_in_top()?;
        let (mut stepped, leaf_again, [below_again, top_again]) = leaf_in_top()?;
        for shape in shapes.into_iter().filter(|shape| slopes || !is_sloped(shape)) {
            database.insert_shape(below, GATE, shape.clone())?;
            let outline = match &shape {
                Geometry::Polygon(polygon) if is_sloped(&shape) => polygon.clone(),
                _ => {
                    stepped.insert_shape(below_again, GATE, shape)?;
                    continue;
                }
            };
            // The squares that it covers whole. Each has all its corners and the middle of each side in the polygon.
            let bounds = outline.bounding_box()?;
            for (x, y) in (bounds.min.x..bounds.max.x).flat_map(|x| (bounds.min.y..bounds.max.y).map(move |y| (x, y))) {
                let corners = [p(x, y), p(x + 1, y), p(x + 1, y + 1), p(x, y + 1)];
                if corners.iter().all(|&corner| outline.contains(corner) == Ok(true)) {
                    stepped.insert_shape(below_again, GATE, Geometry::Rect(rect(x, y, x + 1, y + 1)))?;
                }
            }
        }
        let to_top = Transform { mirror_x: way >= 4, rotation: Rotation::from_quarter_turns(way % 4), offset: p(3, -4) };
        database.place_instance(top, leaf, "leaf", to_top)?;
        stepped.place_instance(top_again, leaf_again, "leaf", to_top)?;
        let over = region(&areas.iter().map(|&(x, y, width, height)| rect(x, y, x + width, y + height)).collect::<Vec<_>>());
        let expected = intersection(&merged_layer(&stepped, top_again, GATE)?, &over)?;
        match layer_over(&database, top, GATE, &over) {
            Ok(found) => prop_assert_eq!(found, expected),
            Err(refusal) => prop_assert!(slopes && refusal.to_string().contains("sloped edge"), "{}", refusal),
        }
    }
}
