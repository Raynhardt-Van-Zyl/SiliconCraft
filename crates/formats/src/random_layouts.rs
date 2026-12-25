//! Random hierarchies with every kind of shape and placement, for tests that write and read files.

use std::ops::RangeInclusive;

use proptest::prelude::*;
use siliconcraft_database::{ArraySpec, CellId, Database, Geometry, LibraryId, ViewKind};
use siliconcraft_geometry::{Path, PathEnd, Point, Polygon, Rect, Rotation, Transform};
use siliconcraft_pdk::LayerId;

use crate::{Result, export};

/// A cell before it is in a database: shapes with the index of their layer, and placements with the index of an earlier
/// cell.
type CellPlan = (Vec<(usize, Geometry)>, Vec<(prop::sample::Index, Transform, Option<ArraySpec>)>);

/// What a format can hold.
#[derive(Debug, Clone)]
pub(crate) struct Range {
    /// The largest coordinate and its negative.
    pub(crate) most: i64,
    /// The characters of labels.
    pub(crate) characters: RangeInclusive<u8>,
    /// Whether the two pitches of an array can have any angle between them.
    pub(crate) any_lattice: bool,
}

fn position(most: i64) -> impl Strategy<Value = Point> {
    // Small coordinates make contacts and repeats likely. Large ones reach the ends of the format.
    let axis = move || prop_oneof![-20i64..20, -most - 1..=most];
    (axis(), axis()).prop_map(|(x, y)| Point { x, y })
}

/// A simple counter-clockwise polygon: distinct directions around a centre, in order of their angle.
fn star(most: i64) -> impl Strategy<Value = Geometry> {
    let spokes = prop::collection::vec((-30i64..=30, -30i64..=30), 3..12);
    (spokes, 1i64..most / 70, -most / 2..most / 2).prop_filter_map("a polygon around its centre", |(mut spokes, scale, shift)| {
        spokes.retain(|&spoke| spoke != (0, 0));
        let below = |(x, y): (i64, i64)| y < 0 || (y == 0 && x < 0);
        spokes.sort_by(|&a, &b| below(a).cmp(&below(b)).then_with(|| (b.0 * a.1).cmp(&(a.0 * b.1))));
        spokes.dedup_by(|a, b| below(*a) == below(*b) && a.0 * b.1 == b.0 * a.1);
        let polygon = Polygon { points: spokes.iter().map(|&(x, y)| Point { x: x * scale + shift, y: y * scale - shift }).collect() };
        let simple = polygon.is_simple().is_ok_and(|simple| simple) && polygon.signed_area2().is_ok_and(|area| area > 0);
        simple.then_some(Geometry::Polygon(polygon))
    })
}

fn any_wire(most: i64) -> impl Strategy<Value = Geometry> {
    let length = prop_oneof![0i64..100, 0..=most];
    let extension = move || prop_oneof![-100i64..100, -most - 1..=most];
    let end = prop_oneof![
        Just(PathEnd::Flush),
        Just(PathEnd::HalfWidth),
        Just(PathEnd::Round),
        (extension(), extension()).prop_map(|(begin, end)| PathEnd::Extended { begin, end }),
    ];
    (prop::collection::vec(position(most), 2..8), length, end).prop_map(|(points, width, end)| Geometry::Path(Path { points, width, end }))
}

fn shape(range: &Range) -> impl Strategy<Value = Geometry> + use<> {
    let most = range.most;
    prop_oneof![
        (position(most), position(most))
            .prop_filter("a rectangle with area", |(a, b)| a.x != b.x && a.y != b.y)
            .prop_map(|(a, b)| Geometry::Rect(Rect::from_corners(a, b))),
        star(most),
        any_wire(most),
        (position(most), prop::collection::vec(range.characters.clone(), 1..40))
            .prop_map(|(at, text)| Geometry::Label { at, text: text.into_iter().map(char::from).collect() }),
    ]
}

fn placement(any_lattice: bool) -> impl Strategy<Value = (prop::sample::Index, Transform, Option<ArraySpec>)> {
    let small = || (-1_000_000i64..1_000_000, -1_000_000i64..1_000_000).prop_map(|(x, y)| Point { x, y });
    let transform = (any::<bool>(), 0..4u8, small()).prop_map(|(mirror_x, turns, offset)| Transform {
        mirror_x,
        rotation: Rotation::from_quarter_turns(turns),
        offset,
    });
    let array = (1u32..=1000, 1u32..=1000, small(), small(), -1i64..=1).prop_map(move |(columns, rows, column_pitch, other, across)| {
        let across = Point { x: -column_pitch.y * across, y: column_pitch.x * across };
        ArraySpec { columns, rows, column_pitch, row_pitch: if any_lattice { other } else { across } }
    });
    (any::<prop::sample::Index>(), transform, prop::option::of(array))
}

pub(crate) fn cells(range: &Range) -> impl Strategy<Value = Vec<CellPlan>> + use<> {
    let shapes = prop::collection::vec((0usize..3, shape(range)), 0..8);
    prop::collection::vec((shapes, prop::collection::vec(placement(range.any_lattice), 0..4)), 1..5)
}

/// Make the cells, each with its index and the suffix as the name. The last one is the top cell.
pub(crate) fn create(cells: Vec<CellPlan>, suffix: &str) -> Result<(Database, CellId)> {
    let mut database = Database::new()?;
    let library = database.create_library("source")?;
    let mut created: Vec<CellId> = Vec::new();
    for (index, (shapes, placements)) in cells.into_iter().enumerate() {
        let cell = database.create_cell(library, &format!("{index}{suffix}"))?;
        let view = database.add_view(cell, ViewKind::Layout)?;
        for (layer, geometry) in shapes {
            database.insert_shape(view, LayerId(layer as u32), geometry)?;
        }
        for (number, (master, transform, array)) in placements.into_iter().enumerate().filter(|_| index > 0) {
            let (master, name) = (*master.get(&created), format!("i{number}"));
            match array {
                Some(array) => database.place_array_instance(view, master, &name, transform, array)?,
                None => database.place_instance(view, master, &name, transform)?,
            };
        }
        created.push(cell);
    }
    Ok((database, created[created.len() - 1]))
}

/// What a round trip must keep. A rectangle and its polygon are the same boundary, and instance names have no place in
/// the formats.
type CellContents = (String, Vec<(LayerId, Geometry)>, Vec<(String, Transform, Option<ArraySpec>)>);

fn contents(database: &Database, cell: CellId, array: fn(ArraySpec) -> Option<ArraySpec>) -> Result<CellContents> {
    let view = export::layout("test", database, cell)?;
    let shapes = view.shapes.values().map(|shape| {
        let geometry = match &shape.geometry {
            Geometry::Rect(rect) => Geometry::Polygon(rect.to_polygon()?),
            other => other.clone(),
        };
        Ok((shape.layer, geometry))
    });
    let placements =
        view.instances.values().map(|placed| Ok((database.cell(placed.master)?.name.clone(), placed.transform, placed.array.and_then(array))));
    Ok((database.cell(cell)?.name.clone(), shapes.collect::<Result<_>>()?, placements.collect::<Result<_>>()?))
}

/// Check that a library has every cell under a top cell with the same content, and return how many there are. `array`
/// gives the form in which two arrays are compared.
pub(crate) fn check_copy(
    source: &Database,
    top: CellId,
    copy: &Database,
    library: LibraryId,
    array: fn(ArraySpec) -> Option<ArraySpec>,
) -> std::result::Result<usize, TestCaseError> {
    let reachable = source.hierarchy(export::layout("test", source, top)?.id)?;
    for &(cell, _) in &reachable {
        let copied = copy.find_cell(library, &source.cell(cell)?.name)?;
        prop_assert_eq!(contents(source, cell, array)?, contents(copy, copied, array)?);
    }
    Ok(reachable.len())
}
