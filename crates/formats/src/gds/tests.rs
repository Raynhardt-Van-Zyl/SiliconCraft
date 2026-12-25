use std::collections::BTreeMap;
use std::io;

use siliconcraft_database::{ArraySpec, CellId, CellView, ViewId, ViewKind};
use siliconcraft_geometry::{Rect, Transform};
use siliconcraft_pdk::{GdsLayer, LayerId};

use super::*;

mod round_trip;

const METAL: LayerId = LayerId(11);
const PIN: LayerId = LayerId(27);

fn layout_of(database: &Database, cell: CellId) -> Result<&CellView> {
    export::layout(WHAT, database, cell)
}

fn layout(name: &str) -> Result<(Database, GdsOptions, ViewId)> {
    let mut database = Database::new()?;
    let library = database.create_library("native_design")?;
    let cell = database.create_cell(library, name)?;
    let view = database.add_view(cell, ViewKind::Layout)?;
    let options = GdsOptions {
        library_name: "LAB".into(),
        top_cells: vec![cell],
        db_units_per_user_unit: 1000,
        layer_map: BTreeMap::from([(METAL, GdsLayer { layer: 5, datatype: 0 }), (PIN, GdsLayer { layer: 5, datatype: 7 })]),
        limits: GdsLimits::default(),
    };
    Ok((database, options, view))
}

fn rect(x_min: i64, y_min: i64, x_max: i64, y_max: i64) -> Geometry {
    Geometry::Rect(Rect { min: Point { x: x_min, y: y_min }, max: Point { x: x_max, y: y_max } })
}

fn polygon(points: &[(i64, i64)]) -> Geometry {
    Geometry::Polygon(Polygon { points: points.iter().map(|&(x, y)| Point { x, y }).collect() })
}

fn wire(points: &[(i64, i64)], width: i64, end: PathEnd) -> Geometry {
    Geometry::Path(Path { points: points.iter().map(|&(x, y)| Point { x, y }).collect(), width, end })
}

fn label(text: impl Into<String>) -> Geometry {
    Geometry::Label { at: Point { x: -3, y: 9 }, text: text.into() }
}

/// The records of the only element in a layout that holds one shape on `METAL`.
fn element(geometry: Geometry) -> Result<Vec<(u16, Vec<u8>)>> {
    let (mut database, options, view) = layout("top")?;
    database.insert_shape(view, METAL, geometry)?;
    let bytes = encode_gds(&database, &options)?;
    let records = records(&bytes);
    Ok(records[6..records.len() - 2].iter().map(|&(code, payload)| (code, payload.to_vec())).collect())
}

fn records(mut stream: &[u8]) -> Vec<(u16, &[u8])> {
    let mut result = Vec::new();
    while !stream.is_empty() {
        assert!(stream.len() >= 4, "incomplete record header");
        let length = usize::from(u16::from_be_bytes([stream[0], stream[1]]));
        assert!((4..=stream.len()).contains(&length) && length.is_multiple_of(2), "invalid record length {length}");
        result.push((u16::from_be_bytes([stream[2], stream[3]]), &stream[4..length]));
        stream = &stream[length..];
    }
    result
}

fn xy(points: &[(i32, i32)]) -> Vec<u8> {
    points.iter().flat_map(|(x, y)| x.to_be_bytes().into_iter().chain(y.to_be_bytes())).collect()
}

fn assert_refused(database: &Database, options: &GdsOptions, expected: &str) {
    let mut bytes = vec![0xaa, 0x55];
    let result = write_gds(database, options, &mut bytes);
    assert!(
        matches!(&result, Err(Refusal::Invalid { what: "formats::write_gds", reason } | Refusal::Unsupported { what: "formats::write_gds", reason })
            if reason.contains(expected)),
        "expected {expected:?}, got {result:?}"
    );
    assert_eq!(bytes, [0xaa, 0x55], "a refusal must leave the output untouched");
}

#[test]
fn writes_a_deterministic_release_6_library_with_exact_geometry() -> Result<()> {
    let (mut database, options, view) = layout("UNIT")?;
    database.insert_shape(view, METAL, rect(-20, -10, 80, 40))?;
    database.insert_shape(view, PIN, polygon(&[(100, 0), (140, 0), (140, 20), (120, 20), (120, 50), (100, 50)]))?;
    let mut bytes = Vec::new();
    write_gds(&database, &options, &mut bytes)?;
    let mut again = Vec::new();
    write_gds(&database, &options, &mut again)?;
    assert_eq!(bytes, again);

    let dates = [0x00, 0x64, 0, 1, 0, 1, 0, 0, 0, 0, 0, 0, 0x00, 0x64, 0, 1, 0, 1, 0, 0, 0, 0, 0, 0];
    let rectangle = xy(&[(-20, -10), (80, -10), (80, 40), (-20, 40), (-20, -10)]);
    let concave = xy(&[(100, 0), (140, 0), (140, 20), (120, 20), (120, 50), (100, 50), (100, 0)]);
    let expected: &[(u16, &[u8])] = &[
        (0x0002, &[0x02, 0x58]),
        (0x0102, &dates),
        (0x0206, b"LAB\0"),
        (0x0305, &[0x3e, 0x41, 0x89, 0x37, 0x4b, 0xc6, 0xa7, 0xf0, 0x39, 0x44, 0xb8, 0x2f, 0xa0, 0x9b, 0x5a, 0x53]),
        (0x0502, &dates),
        (0x0606, b"UNIT"),
        (0x0800, &[]),
        (0x0d02, &[0, 5]),
        (0x0e02, &[0, 0]),
        (0x1003, &rectangle),
        (0x1100, &[]),
        (0x0800, &[]),
        (0x0d02, &[0, 5]),
        (0x0e02, &[0, 7]),
        (0x1003, &concave),
        (0x1100, &[]),
        (0x0700, &[]),
        (0x0400, &[]),
    ];
    assert_eq!(records(&bytes), expected);
    Ok(())
}

#[test]
fn writes_wires_labels_and_sloped_boundaries_with_their_own_records() -> Result<()> {
    let metal = |rest: &[(u16, Vec<u8>)], first: u16, kind: u16| {
        let mut all = vec![(first, vec![]), (0x0d02, vec![0, 5]), (kind, vec![0, 0])];
        all.extend_from_slice(rest);
        all.push((0x1100, vec![]));
        all
    };
    let triangle = xy(&[(0, 0), (7, 0), (3, 5), (0, 0)]);
    assert_eq!(element(polygon(&[(0, 0), (7, 0), (3, 5)]))?, metal(&[(0x1003, triangle)], 0x0800, 0x0e02));

    let line = [(0, 0), (30, 0), (30, 0), (47, 19)];
    let points = xy(&[(0, 0), (30, 0), (30, 0), (47, 19)]);
    for (end, path_type) in [(PathEnd::Flush, 0u8), (PathEnd::Round, 1), (PathEnd::HalfWidth, 2)] {
        let expected = metal(&[(0x2102, vec![0, path_type]), (0x0f03, vec![0, 0, 0, 9]), (0x1003, points.clone())], 0x0900, 0x0e02);
        assert_eq!(element(wire(&line, 9, end))?, expected);
    }
    let expected =
        [(0x2102, vec![0, 4]), (0x0f03, vec![0, 0, 1, 44]), (0x3003, vec![0xff, 0xff, 0xff, 0xfe]), (0x3103, vec![0, 0, 0, 7]), (0x1003, points)];
    assert_eq!(element(wire(&line, 300, PathEnd::Extended { begin: -2, end: 7 }))?, metal(&expected, 0x0900, 0x0e02));

    let at = xy(&[(-3, 9)]);
    assert_eq!(element(label("vdd"))?, metal(&[(0x1003, at.clone()), (0x1906, b"vdd\0".to_vec())], 0x0c00, 0x1602));
    assert_eq!(element(label(" in<1> "))?, metal(&[(0x1003, at), (0x1906, b" in<1> \0".to_vec())], 0x0c00, 0x1602));
    Ok(())
}

#[test]
fn accepts_classic_field_limits_and_ignores_unused_layer_mappings() -> Result<()> {
    let (mut database, mut options, view) = layout(&"a".repeat(32))?;
    options.limits = GdsLimits::Release6;
    options.library_name = "B".repeat(32);
    options.layer_map.insert(METAL, GdsLayer { layer: 63, datatype: 63 });
    options.layer_map.insert(PIN, GdsLayer { layer: 64, datatype: 64 });
    options.layer_map.insert(LayerId(42), GdsLayer { layer: 63, datatype: 63 });
    let mut points: Vec<_> = (0..197).map(|x| (x, 0)).collect();
    points.extend([(196, 1), (0, 1)]);
    database.insert_shape(view, METAL, polygon(&points))?;
    database.insert_shape(view, METAL, rect(i32::MIN.into(), -1, i32::MAX.into(), 1))?;

    let mut bytes = Vec::new();
    write_gds(&database, &options, &mut bytes)?;
    let records = records(&bytes);
    assert_eq!(records[9].1.len(), 200 * 8);
    assert_eq!(records[9].1.first_chunk::<8>(), records[9].1.last_chunk::<8>());
    let widest = xy(&[(i32::MIN, -1), (i32::MAX, -1), (i32::MAX, 1), (i32::MIN, 1), (i32::MIN, -1)]);
    assert_eq!(records[14].1, widest);
    Ok(())
}

#[test]
fn refuses_invalid_options_and_names() -> Result<()> {
    let (database, options, _) = layout("okay_$?")?;
    write_gds(&database, &options, io::sink())?;

    let mut invalid = options.clone();
    invalid.top_cells.clear();
    assert_refused(&database, &invalid, "select exactly one");
    invalid.top_cells.extend(options.top_cells.iter().cycle().take(2).copied());
    assert_refused(&database, &invalid, "select exactly one");

    let mut invalid = options.clone();
    invalid.db_units_per_user_unit = 2000;
    assert_refused(&database, &invalid, "requires 1000 database units");
    for name in [String::new(), "a".repeat(33), "a\0b".into(), "two words".into(), "café".into(), "a.b".into(), "a$".into()] {
        let mut invalid = options.clone();
        invalid.library_name = name;
        invalid.limits = GdsLimits::Release6;
        assert_refused(&database, &invalid, "library name");
    }
    for name in ["a".repeat(33), "a\0b".into(), "with space".into(), "café".into(), "a.b".into(), "bus<3>".into()] {
        let (database, mut options, _) = layout(&name)?;
        options.limits = GdsLimits::Release6;
        assert_refused(&database, &options, "structure name");
    }
    // Any other limits allow long names and other printable characters, and nothing more.
    for name in [String::new(), "a".repeat(65_531), "a\0b".into(), "two words".into(), "café".into()] {
        let mut invalid = options.clone();
        invalid.library_name = name;
        assert_refused(&database, &invalid, "library name");
    }
    for name in ["a".repeat(65_531), "a\0b".into(), "with space".into(), "café".into()] {
        let (database, options, _) = layout(&name)?;
        assert_refused(&database, &options, "structure name");
    }
    Ok(())
}

#[test]
fn writes_the_names_and_layer_numbers_of_current_tools() -> Result<()> {
    for name in ["sky130_fd_sc_hd__dfxtp_1_with_a_longer_suffix", "via$$1.2-x|[0]<3>#\"/", &"n".repeat(65_530)] {
        let (mut database, mut options, view) = layout(name)?;
        options.library_name = name.into();
        options.layer_map.insert(METAL, GdsLayer { layer: 235, datatype: 32768 });
        options.layer_map.insert(PIN, GdsLayer { layer: 65535, datatype: 0 });
        database.insert_shape(view, METAL, rect(0, 0, 1, 1))?;
        database.insert_shape(view, PIN, label("a"))?;
        let bytes = encode_gds(&database, &options)?;
        let records = records(&bytes);
        let mut padded = name.as_bytes().to_vec();
        padded.resize(name.len().next_multiple_of(2), 0);
        assert_eq!((records[2], records[5]), ((0x0206, padded.as_slice()), (0x0606, padded.as_slice())));
        let numbers: Vec<_> = records.iter().filter(|(code, _)| matches!(code, 0x0d02 | 0x0e02 | 0x1602)).copied().collect();
        assert_eq!(numbers, [(0x0d02, &[0, 235][..]), (0x0e02, &[0x80, 0]), (0x0d02, &[0xff, 0xff]), (0x1602, &[0, 0])]);
        options.limits = GdsLimits::Release6;
        assert_refused(&database, &options, "library name");
    }
    Ok(())
}

/// A simple comb with `teeth` teeth and `4 * teeth + 2` vertices.
fn comb(teeth: i64) -> Vec<(i64, i64)> {
    let mut points = vec![(0, 0), (4 * teeth, 0)];
    for tooth in (0..teeth).rev() {
        points.extend([(4 * tooth + 3, 5), (4 * tooth + 2, 1), (4 * tooth + 1, 1), (4 * tooth, 5)]);
    }
    points
}

#[test]
fn long_records_need_the_callers_choice() -> Result<()> {
    let zigzag = |count: i64| (0..count).map(|x| (x, x % 2)).collect::<Vec<_>>();
    // Each shape is the longest one its element allows, followed by one that is one longer.
    let largest = polygon(&comb(2047)); // 8190 vertices and the closing point
    let mut too_many = comb(2047);
    too_many.insert(1, (4, 0));
    let cases = [
        (polygon(&too_many), "8191 vertices", "supports at most 199", "supports at most 8190"),
        (wire(&zigzag(8192), 1, PathEnd::Flush), "8192 points", "supports at most 200", "supports at most 8191"),
        (label("x".repeat(65_531)), "65531 label characters", "supports at most 512", "supports at most 65530"),
    ];
    for (shape, found, short, long) in cases {
        let (mut database, mut options, view) = layout("top")?;
        database.insert_shape(view, METAL, shape)?;
        for limits in [GdsLimits::Release6, GdsLimits::Current] {
            options.limits = limits;
            assert_refused(&database, &options, short);
            assert_refused(&database, &options, "The long-records limits (GdsLimits::LongRecords) allow");
        }
        options.limits = GdsLimits::LongRecords;
        assert_refused(&database, &options, long);
        assert_refused(&database, &options, found);
        let refusal = encode_gds(&database, &options).err().map(|refusal| refusal.to_string()).unwrap_or_default();
        assert!(!refusal.contains("long-records"), "nothing longer is left to suggest: {refusal}");
    }

    let mut longest = vec![(largest, 8191 * 8), (wire(&zigzag(8191), 1, PathEnd::Round), 8191 * 8), (label("x".repeat(65_530)), 65_530)];
    for (index, (shape, size)) in longest.drain(..).enumerate() {
        let (mut database, mut options, view) = layout("top")?;
        database.insert_shape(view, METAL, shape.clone())?;
        assert_refused(&database, &options, "GdsLimits::LongRecords");
        options.limits = GdsLimits::LongRecords;
        let bytes = encode_gds(&database, &options)?;
        assert_eq!(records(&bytes).iter().map(|(_, payload)| payload.len()).max(), Some(size));

        let destination = database.create_library("round_trip")?;
        let map = BTreeMap::from([(GdsLayer { layer: 5, datatype: 0 }, METAL)]);
        let report = read_gds(bytes.as_slice(), &mut database, destination, &map)?;
        let imported = layout_of(&database, report.cells[0])?.shapes.values().next().map(|shape| shape.geometry.clone());
        assert_eq!(imported, Some(shape), "shape {index}");
    }
    for limits in [GdsLimits::Release6, GdsLimits::Current] {
        let (mut database, mut options, view) = layout("top")?;
        options.limits = limits;
        database.insert_shape(view, METAL, wire(&zigzag(200), 1, PathEnd::Flush))?;
        database.insert_shape(view, METAL, label("x".repeat(512)))?;
        encode_gds(&database, &options)?;
    }
    Ok(())
}

#[test]
fn refuses_invalid_used_layer_mappings_without_partial_output() -> Result<()> {
    let (mut database, options, view) = layout("top")?;
    database.insert_shape(view, METAL, rect(0, 0, 1, 1))?;
    database.insert_shape(view, PIN, rect(1, 1, 2, 2))?;

    let mut invalid = options.clone();
    invalid.layer_map.remove(&PIN);
    assert_refused(&database, &invalid, "uses unmapped layer LayerId(27)");
    for target in [GdsLayer { layer: 64, datatype: 0 }, GdsLayer { layer: 0, datatype: 64 }] {
        let mut invalid = options.clone();
        invalid.limits = GdsLimits::Release6;
        invalid.layer_map.insert(PIN, target);
        assert_refused(&database, &invalid, "layers and datatypes must be in 0..=63");
    }
    let mut invalid = options;
    invalid.layer_map.insert(PIN, GdsLayer { layer: 5, datatype: 0 });
    assert_refused(&database, &invalid, "native layers LayerId(11) and LayerId(27) both map");
    Ok(())
}

#[test]
fn refuses_malformed_or_unsupported_shapes_without_partial_output() -> Result<()> {
    let (mut database, options, view) = layout("top")?;
    database.insert_shape(view, METAL, rect(0, 0, 1, 1))?;
    let mut too_many: Vec<_> = (0..198).map(|x| (x, 0)).collect();
    too_many.extend([(197, 1), (0, 1)]);

    let inputs = [
        (rect(0, 0, 0, 1), "rectangle without positive area"),
        (rect(0, 0, 1, 0), "rectangle without positive area"),
        (rect(0, 0, i64::from(i32::MAX) + 1, 1), "outside the signed 32-bit GDSII range"),
        (rect(0, i64::from(i32::MIN) - 1, 1, 0), "outside the signed 32-bit GDSII range"),
        (polygon(&[(0, 0), (2, 0), (2, 0), (2, 2), (0, 2)]), "zero-length polygon edges"),
        (polygon(&[(0, 0), (2, 0), (2, 2), (0, 2), (0, 0)]), "zero-length polygon edges"),
        (polygon(&[(0, 0), (4, 0), (4, 4), (1, 4), (1, -1), (3, -1), (3, 3), (0, 3)]), "non-simple polygon"),
        (polygon(&[(0, 0), (4, 0), (4, 4), (4, 9), (4, 4), (0, 4)]), "non-simple polygon"),
        (polygon(&[(0, 0), (4, 0), (4, 9), (4, 4), (0, 4)]), "non-simple polygon"),
        (polygon(&[(0, 0), (7, 0), (4, 0), (0, 4)]), "non-simple polygon"),
        (polygon(&[(0, 0), (4, 4), (4, 0), (0, 4)]), "non-simple polygon"),
        (polygon(&[(0, 0), (6, 0), (3, 4), (6, 8), (0, 8), (3, 4)]), "non-simple polygon"),
        (polygon(&[(0, 0), (5, 5), (9, 9)]), "non-simple polygon"),
        (polygon(&too_many), "supports at most 199"),
        (polygon(&[(0, 0), (9, 0), (0, i64::MAX)]), "outside the signed 32-bit GDSII range"),
        (wire(&[(0, 0)], 2, PathEnd::Flush), "path with fewer than two points"),
        (wire(&[(0, 0), (0, i64::MIN)], 2, PathEnd::Flush), "outside the signed 32-bit GDSII range"),
        (wire(&[(0, 0), (0, 1)], 1 << 31, PathEnd::Flush), "path width of 2147483648 outside the signed 32-bit GDSII range"),
        (wire(&[(0, 0), (0, 1)], 2, PathEnd::Extended { begin: i64::MIN, end: 0 }), "path begin extension of -9223372036854775808 outside"),
        (wire(&[(0, 0), (0, 1)], 2, PathEnd::Extended { begin: 0, end: 1 << 31 }), "path end extension of 2147483648 outside"),
        (label("50 µm"), "outside ASCII"),
        (label("a\0"), "null byte"),
        (Geometry::Label { at: Point { x: 1 << 31, y: 0 }, text: "tag".into() }, "outside the signed 32-bit GDSII range"),
    ];
    for (shape, error) in inputs {
        let mut edited = database.clone();
        edited.insert_shape(view, METAL, shape)?;
        assert_refused(&edited, &options, error);
    }
    Ok(())
}

#[test]
fn refuses_missing_layouts_and_native_connectivity() -> Result<()> {
    let (database, mut options, view) = layout("top")?;
    let library = database.cell(options.top_cells[0])?.library;
    let mut hierarchy = database.clone();
    let master = hierarchy.create_cell(library, "master")?;
    hierarchy.place_instance(view, master, "i0", Transform::default())?;
    assert_refused(&hierarchy, &options, "has no layout view");
    options.top_cells = vec![master];
    assert_refused(&hierarchy, &options, "has no layout view");

    let (mut database, options, view) = layout("top")?;
    database.create_net(view, "gnd")?;
    assert_refused(&database, &options, "contains nets or ports");
    Ok(())
}

#[test]
fn exports_only_reachable_structures_and_round_trips_hierarchy_and_placements() -> Result<()> {
    let (mut database, mut options, top_view) = layout("TOP")?;
    let library = database.cell(options.top_cells[0])?.library;
    let masters = database.create_library("masters")?;
    let leaf = database.create_cell(masters, "LEAF")?;
    let mid = database.create_cell(library, "MID")?;
    let leaf_view = database.add_view(leaf, ViewKind::Layout)?;
    let mid_view = database.add_view(mid, ViewKind::Layout)?;
    database.create_cell(library, "UNREACHABLE")?;
    database.insert_shape(leaf_view, PIN, polygon(&[(0, 0), (3, 0), (3, 2), (0, 2)]))?;

    let array = ArraySpec { columns: 3, rows: 2, column_pitch: Point { x: 0, y: 5 }, row_pitch: Point { x: -8, y: 0 } };
    let array_transform = Transform { mirror_x: true, rotation: Rotation::R90, offset: Point { x: -7, y: 13 } };
    database.place_array_instance(mid_view, leaf, "array", array_transform, array)?;
    let nested = Transform { mirror_x: false, rotation: Rotation::R270, offset: Point { x: 31, y: -21 } };
    database.place_instance(top_view, mid, "nested", nested)?;
    let mut transforms = Vec::new();
    for mirror_x in [false, true] {
        for turns in 0..4 {
            let transform = Transform { mirror_x, rotation: Rotation::from_quarter_turns(turns), offset: Point { x: 19, y: i64::from(turns) * 7 } };
            transforms.push(transform);
            database.place_instance(top_view, leaf, &format!("direct_{mirror_x}_{turns}"), transform)?;
        }
    }
    let bytes = encode_gds(&database, &options)?;
    let elements = records(&bytes);
    let names: Vec<_> = elements.iter().filter(|&&(code, _)| code == 0x0606).map(|&(_, name)| name).collect();
    assert_eq!(names, [b"LEAF".as_slice(), b"MID\0", b"TOP\0"]);
    assert_eq!(elements.iter().filter(|&&(code, _)| code == 0x0a00).count(), 9);
    let array_position = elements.iter().position(|&(code, _)| code == 0x0b00).ok_or_else(|| Refusal::invalid("test", "missing AREF"))?;
    let expected_xy = xy(&[(-7, 13), (-7, 28), (-23, 13)]);
    assert_eq!(
        &elements[array_position..array_position + 7],
        &[
            (0x0b00, &[][..]),
            (0x1206, b"LEAF"),
            (0x1a01, &[0x80, 0]),
            (0x1c05, &[0x42, 0x5a, 0, 0, 0, 0, 0, 0]),
            (0x1302, &[0, 3, 0, 2]),
            (0x1003, &expected_xy),
            (0x1100, &[]),
        ]
    );

    let mut imported = Database::new()?;
    let destination = imported.create_library("imported")?;
    let layers = options.layer_map.iter().map(|(&native, &gds)| (gds, native)).collect();
    let report = read_gds(bytes.as_slice(), &mut imported, destination, &layers)?;
    assert_eq!(report.cells.len(), 3);
    let imported_top = imported.find_cell(destination, "TOP")?;
    let imported_mid = imported.find_cell(destination, "MID")?;
    let imported_leaf = imported.find_cell(destination, "LEAF")?;
    let view = layout_of(&imported, imported_top)?;
    let placements: Vec<_> = view.instances.values().collect();
    assert_eq!((placements[0].master, placements[0].transform), (imported_mid, nested));
    assert_eq!(
        placements[1..].iter().map(|p| (p.master, p.transform)).collect::<Vec<_>>(),
        transforms.into_iter().map(|t| (imported_leaf, t)).collect::<Vec<_>>()
    );
    let mid = layout_of(&imported, imported_mid)?;
    let placement = mid.instances.values().next().ok_or_else(|| Refusal::invalid("test", "missing imported array"))?;
    assert_eq!((placement.master, placement.array, placement.transform), (imported_leaf, Some(array), array_transform));
    let flattened = |db: &Database, view| -> Result<Vec<_>> {
        Ok(db.flatten(view)?.into_iter().map(|placed| (placed.shape.layer, placed.shape.geometry)).collect())
    };
    assert_eq!(flattened(&database, top_view)?, flattened(&imported, view.id)?);
    assert_eq!(database.bounding_box(top_view)?, imported.bounding_box(view.id)?);
    options.top_cells = vec![imported_top];
    assert_eq!(encode_gds(&imported, &options)?, bytes);
    Ok(())
}

#[test]
fn refuses_invalid_descendant_data_and_placement_fields_before_writing() -> Result<()> {
    let (mut database, options, top_view) = layout("TOP")?;
    let library = database.cell(options.top_cells[0])?.library;
    let leaf = database.create_cell(library, "LEAF")?;
    let leaf_view = database.add_view(leaf, ViewKind::Layout)?;
    let layer = LayerId(100);
    database.insert_shape(leaf_view, layer, rect(0, 0, 1, 1))?;
    let mut with_unmapped_layer = database.clone();
    with_unmapped_layer.place_instance(top_view, leaf, "leaf", Transform::default())?;
    assert_refused(&with_unmapped_layer, &options, "uses unmapped layer LayerId(100)");
    let mut options = options;
    options.layer_map.insert(layer, GdsLayer { layer: 8, datatype: 0 });

    let mut with_duplicate_name = database.clone();
    let other_library = with_duplicate_name.create_library("other")?;
    let other_leaf = with_duplicate_name.create_cell(other_library, "LEAF")?;
    with_duplicate_name.add_view(other_leaf, ViewKind::Layout)?;
    with_duplicate_name.place_instance(top_view, leaf, "first", Transform::default())?;
    with_duplicate_name.place_instance(top_view, other_leaf, "second", Transform::default())?;
    assert_refused(&with_duplicate_name, &options, "share the GDSII structure name");

    let mut with_parameters = database.clone();
    let reference = with_parameters.place_instance(top_view, leaf, "leaf", Transform::default())?;
    with_parameters.set_parameter(top_view, reference, "width", "2")?;
    assert_refused(&with_parameters, &options, "has parameters");

    let mut with_large_origin = database.clone();
    let transform = Transform { offset: Point { x: i64::MAX, y: 0 }, ..Transform::default() };
    with_large_origin.place_instance(top_view, leaf, "large", transform)?;
    assert_refused(&with_large_origin, &options, "outside the signed 32-bit GDSII range");

    let valid = ArraySpec { columns: 2, rows: 3, column_pitch: Point { x: 3, y: 0 }, row_pitch: Point { x: 0, y: 3 } };
    for (array, reason) in [
        (ArraySpec { columns: 32768, ..valid }, "column count 32768"),
        (ArraySpec { column_pitch: Point { x: i64::from(i32::MAX), y: 0 }, ..valid }, "array endpoint"),
        (ArraySpec { row_pitch: Point { x: 1, y: 3 }, ..valid }, "nonorthogonal array lattice"),
    ] {
        let mut edited = database.clone();
        edited.place_array_instance(top_view, leaf, "invalid", Transform::default(), array)?;
        assert_refused(&edited, &options, reason);
    }
    Ok(())
}

#[test]
fn preserves_signed_endpoint_and_count_limits_of_aref() -> Result<()> {
    let (mut database, options, top) = layout("TOP")?;
    let library = database.cell(options.top_cells[0])?.library;
    let leaf = database.create_cell(library, "LEAF")?;
    database.add_view(leaf, ViewKind::Layout)?;
    let (lo, hi) = (i32::MIN, i32::MAX);
    let transform = Transform { offset: Point { x: lo.into(), y: hi.into() }, ..Transform::default() };
    let array =
        ArraySpec { columns: 1, rows: 32767, column_pitch: Point { x: i64::from(hi) - i64::from(lo), y: 0 }, row_pitch: Point { x: 0, y: -1 } };
    database.place_array_instance(top, leaf, "large", transform, array)?;
    let bytes = encode_gds(&database, &options)?;
    let elements = records(&bytes);
    let array_position = elements.iter().position(|&(code, _)| code == 0x0b00).ok_or_else(|| Refusal::invalid("test", "missing AREF"))?;
    let expected_xy = xy(&[(lo, hi), (hi, hi), (lo, hi - 32767)]);
    assert_eq!(elements[array_position + 2], (0x1302, &[0, 1, 0x7f, 0xff][..]));
    assert_eq!(elements[array_position + 3], (0x1003, expected_xy.as_slice()));
    let destination = database.create_library("round_trip")?;
    read_gds(bytes.as_slice(), &mut database, destination, &BTreeMap::new())?;
    let top = database.find_cell(destination, "TOP")?;
    let placement = layout_of(&database, top)?.instances.values().next().ok_or_else(|| Refusal::invalid("test", "missing imported array"))?;
    assert_eq!((placement.array, placement.transform), (Some(array), transform));
    Ok(())
}

#[test]
fn returns_a_typed_output_failure() -> Result<()> {
    struct FailingWriter;

    impl Write for FailingWriter {
        fn write(&mut self, _: &[u8]) -> io::Result<usize> {
            Err(io::Error::new(io::ErrorKind::BrokenPipe, "test output closed"))
        }

        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }

    let (database, options, _) = layout("top")?;
    assert!(
        matches!(write_gds(&database, &options, FailingWriter), Err(Refusal::Io { what: "formats::write_gds", reason }) if reason.contains("test output closed"))
    );
    Ok(())
}
