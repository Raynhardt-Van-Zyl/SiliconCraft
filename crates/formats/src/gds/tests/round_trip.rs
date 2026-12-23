//! Random hierarchies with every kind of element, written and read back.

use proptest::prelude::*;

use super::*;

/// A cell before it is in a database: shapes with the index of their layer, and placements with the
/// index of an earlier cell.
type CellPlan = (Vec<(usize, Geometry)>, Vec<(prop::sample::Index, Transform, Option<ArraySpec>)>);

fn position() -> impl Strategy<Value = Point> {
    // Small coordinates make contacts and repeats likely. Large ones reach the ends of the format.
    let axis = || prop_oneof![-20i64..20, i64::from(i32::MIN)..=i64::from(i32::MAX)];
    (axis(), axis()).prop_map(|(x, y)| Point { x, y })
}

/// A simple counter-clockwise polygon: distinct directions around a centre, in order of their angle.
fn star() -> impl Strategy<Value = Geometry> {
    let spokes = prop::collection::vec((-30i64..=30, -30i64..=30), 3..12);
    (spokes, 1i64..30_000_000, -1_000_000_000i64..1_000_000_000).prop_filter_map("a polygon around its centre", |(mut spokes, scale, shift)| {
        spokes.retain(|&spoke| spoke != (0, 0));
        let below = |(x, y): (i64, i64)| y < 0 || (y == 0 && x < 0);
        spokes.sort_by(|&a, &b| below(a).cmp(&below(b)).then_with(|| (b.0 * a.1).cmp(&(a.0 * b.1))));
        spokes.dedup_by(|a, b| below(*a) == below(*b) && a.0 * b.1 == b.0 * a.1);
        let polygon = Polygon { points: spokes.iter().map(|&(x, y)| Point { x: x * scale + shift, y: y * scale - shift }).collect() };
        let simple = polygon.is_simple().is_ok_and(|simple| simple) && polygon.signed_area2().is_ok_and(|area| area > 0);
        simple.then_some(Geometry::Polygon(polygon))
    })
}

fn any_wire() -> impl Strategy<Value = Geometry> {
    let length = || prop_oneof![0i64..100, 0..=i64::from(i32::MAX)];
    let extension = || prop_oneof![-100i64..100, i64::from(i32::MIN)..=i64::from(i32::MAX)];
    let end = prop_oneof![
        Just(PathEnd::Flush),
        Just(PathEnd::HalfWidth),
        Just(PathEnd::Round),
        (extension(), extension()).prop_map(|(begin, end)| PathEnd::Extended { begin, end }),
    ];
    (prop::collection::vec(position(), 2..8), length(), end).prop_map(|(points, width, end)| Geometry::Path(Path { points, width, end }))
}

fn shape() -> impl Strategy<Value = Geometry> {
    prop_oneof![
        (position(), position())
            .prop_filter("a rectangle with area", |(a, b)| a.x != b.x && a.y != b.y)
            .prop_map(|(a, b)| Geometry::Rect(Rect::from_corners(a, b))),
        star(),
        any_wire(),
        (position(), prop::collection::vec(1u8..128, 1..40))
            .prop_map(|(at, text)| Geometry::Label { at, text: text.into_iter().map(char::from).collect() }),
    ]
}

fn placement() -> impl Strategy<Value = (prop::sample::Index, Transform, Option<ArraySpec>)> {
    let small = || (-1_000_000i64..1_000_000, -1_000_000i64..1_000_000).prop_map(|(x, y)| Point { x, y });
    let transform = (any::<bool>(), 0..4u8, small()).prop_map(|(mirror_x, turns, offset)| Transform {
        mirror_x,
        rotation: Rotation::from_quarter_turns(turns),
        offset,
    });
    let array = (1u32..=1000, 1u32..=1000, small(), -1i64..=1).prop_map(|(columns, rows, column_pitch, across)| {
        let row_pitch = Point { x: -column_pitch.y * across, y: column_pitch.x * across };
        ArraySpec { columns, rows, column_pitch, row_pitch }
    });
    (any::<prop::sample::Index>(), transform, prop::option::of(array))
}

fn cell() -> impl Strategy<Value = CellPlan> {
    (prop::collection::vec((0usize..3, shape()), 0..8), prop::collection::vec(placement(), 0..4))
}

/// What a round trip must keep. A rectangle and its polygon are the same boundary, and instance
/// names have no place in the format.
type CellContents = (String, Vec<(LayerId, Geometry)>, Vec<(String, Transform, Option<ArraySpec>)>);

fn contents(database: &Database, cell: CellId) -> Result<CellContents> {
    let view = super::super::layout(database, cell)?;
    let shapes = view.shapes.values().map(|shape| {
        let geometry = match &shape.geometry {
            Geometry::Rect(rect) => Geometry::Polygon(rect.to_polygon()?),
            other => other.clone(),
        };
        Ok((shape.layer, geometry))
    });
    let placements = view.instances.values().map(|placed| Ok((database.cell(placed.master)?.name.clone(), placed.transform, placed.array)));
    Ok((database.cell(cell)?.name.clone(), shapes.collect::<Result<_>>()?, placements.collect::<Result<_>>()?))
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(256))]

    #[test]
    fn every_element_kind_survives_export_and_import(
        cells in prop::collection::vec(cell(), 1..5),
        suffix in "[!-~]{0,60}",
        pairs in prop::collection::btree_set((any::<u16>(), any::<u16>()), 3),
    ) {
        let mut source = Database::new()?;
        let library = source.create_library("source")?;
        let mut created = Vec::new();
        for (index, (shapes, placements)) in cells.into_iter().enumerate() {
            let cell = source.create_cell(library, &format!("{index}{suffix}"))?;
            let view = source.add_view(cell, ViewKind::Layout)?;
            for (layer, geometry) in shapes {
                source.insert_shape(view, LayerId(layer as u32), geometry)?;
            }
            for (number, (master, transform, array)) in placements.into_iter().enumerate().filter(|_| index > 0) {
                let (master, name) = (*master.get(&created), format!("i{number}"));
                match array {
                    Some(array) => source.place_array_instance(view, master, &name, transform, array)?,
                    None => source.place_instance(view, master, &name, transform)?,
                };
            }
            created.push(cell);
        }
        let top = created[created.len() - 1];
        let gds = pairs.into_iter().map(|(layer, datatype)| GdsLayer { layer, datatype });
        let layer_map: BTreeMap<_, _> = gds.enumerate().map(|(index, pair)| (LayerId(index as u32), pair)).collect();
        let incoming = layer_map.iter().map(|(&native, &gds)| (gds, native)).collect();
        let mut options =
            GdsOptions { library_name: "RANDOM".into(), top_cells: vec![top], db_units_per_user_unit: 1000, layer_map, limits: GdsLimits::Current };
        let bytes = encode_gds(&source, &options)?;

        let mut imported = Database::new()?;
        let destination = imported.create_library("imported")?;
        let report = read_gds(bytes.as_slice(), &mut imported, destination, &incoming)?;
        prop_assert!(report.warnings.is_empty() && report.unsupported.is_empty(), "{:?}", report);
        let reachable = source.hierarchy(super::super::layout(&source, top)?.id)?;
        prop_assert_eq!(report.cells.len(), reachable.len());
        for (cell, _) in reachable {
            let copy = imported.find_cell(destination, &source.cell(cell)?.name)?;
            prop_assert_eq!(contents(&source, cell)?, contents(&imported, copy)?);
        }

        options.top_cells = vec![imported.find_cell(destination, &source.cell(top)?.name)?];
        prop_assert_eq!(encode_gds(&imported, &options)?, bytes, "a second export has the same bytes");
    }
}
