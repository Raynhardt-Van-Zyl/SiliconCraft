use std::io;

use siliconcraft_database::Revision;
use siliconcraft_geometry::Rect;

use super::*;
use crate::{GdsOptions, write_gds};

const METAL: LayerId = LayerId(14);
const PIN: LayerId = LayerId(31);
const METAL_PAIR: GdsLayer = GdsLayer { layer: 5, datatype: 0 };
const PIN_PAIR: GdsLayer = GdsLayer { layer: 5, datatype: 7 };
const RECT: [(i32, i32); 5] = [(-20, -10), (80, -10), (80, 40), (-20, 40), (-20, -10)];
const CONVENTIONAL_UNITS: [u8; 16] = [0x3e, 0x41, 0x89, 0x37, 0x4b, 0xc6, 0xa7, 0xf0, 0x39, 0x44, 0xb8, 0x2f, 0xa0, 0x9b, 0x5a, 0x53];

fn mapping() -> BTreeMap<GdsLayer, LayerId> {
    BTreeMap::from([(METAL_PAIR, METAL), (PIN_PAIR, PIN)])
}

fn destination() -> Result<(Database, LibraryId)> {
    let mut database = Database::new()?;
    let library = database.create_library("destination")?;
    database.create_cell(library, "existing")?;
    Ok((database, library))
}

// These fixtures use independently supplied record codes, names and dates. The writer is
// used separately to test interoperability between the two public functions.
fn append_record(stream: &mut Vec<u8>, code: [u8; 2], payload: &[u8]) {
    assert!(payload.len().is_multiple_of(2) && payload.len() <= 65530);
    stream.extend_from_slice(&((payload.len() + 4) as u16).to_be_bytes());
    stream.extend_from_slice(&code);
    stream.extend_from_slice(payload);
}

fn header(units: &[u8; 16]) -> Vec<u8> {
    let mut stream = library_header(units);
    begin_structure(&mut stream, b"BOX$?\0");
    stream
}

const FIXTURE_DATES: [u8; 24] = [0, 125, 0, 5, 0, 8, 0, 12, 0, 1, 0, 2, 0, 125, 0, 5, 0, 8, 0, 12, 0, 1, 0, 2];

fn library_header(units: &[u8; 16]) -> Vec<u8> {
    let mut stream = Vec::new();
    append_record(&mut stream, [0x00, 0x02], &[0x02, 0x58]);
    append_record(&mut stream, [0x01, 0x02], &FIXTURE_DATES);
    append_record(&mut stream, [0x02, 0x06], b"LAB.DB");
    append_record(&mut stream, [0x03, 0x05], units);
    stream
}

fn begin_structure(stream: &mut Vec<u8>, structure_name: &[u8]) {
    append_record(stream, [0x05, 0x02], &FIXTURE_DATES);
    append_record(stream, [0x06, 0x06], structure_name);
}

fn begin_reference(stream: &mut Vec<u8>, kind: u8, master: &[u8]) {
    append_record(stream, [kind, 0x00], &[]);
    append_record(stream, [0x12, 0x06], master);
}

fn append_sref(stream: &mut Vec<u8>, master: &[u8], origin: (i32, i32)) {
    begin_reference(stream, 0x0a, master);
    append_xy(stream, &[origin]);
    append_record(stream, [0x11, 0x00], &[]);
}

fn begin_boundary(stream: &mut Vec<u8>, pair: GdsLayer) {
    append_record(stream, [0x08, 0x00], &[]);
    append_record(stream, [0x0d, 0x02], &pair.layer.to_be_bytes());
    append_record(stream, [0x0e, 0x02], &pair.datatype.to_be_bytes());
}

fn append_xy(stream: &mut Vec<u8>, points: &[(i32, i32)]) {
    let payload: Vec<_> = points.iter().flat_map(|&(x, y)| x.to_be_bytes().into_iter().chain(y.to_be_bytes())).collect();
    append_record(stream, [0x10, 0x03], &payload);
}

fn append_boundary(stream: &mut Vec<u8>, pair: GdsLayer, points: &[(i32, i32)]) {
    begin_boundary(stream, pair);
    append_xy(stream, points);
    append_record(stream, [0x11, 0x00], &[]);
}

fn complete(mut stream: Vec<u8>) -> Vec<u8> {
    append_record(&mut stream, [0x07, 0x00], &[]);
    append_record(&mut stream, [0x04, 0x00], &[]);
    stream
}

fn one_boundary() -> Vec<u8> {
    let mut stream = header(&CONVENTIONAL_UNITS);
    append_boundary(&mut stream, METAL_PAIR, &RECT);
    complete(stream)
}

fn layout(database: &Database, cell: siliconcraft_database::CellId) -> Result<&siliconcraft_database::CellView> {
    let view = database.find_view(cell, ViewKind::Layout)?.ok_or_else(|| Refusal::invalid("test", "layout was not imported"))?;
    database.view(view)
}

fn assert_atomic_refusal(input: impl Read, database: &mut Database, library: LibraryId, map: &BTreeMap<GdsLayer, LayerId>) -> Result<Refusal> {
    let before = database.clone();
    let result = read_gds(input, database, library, map);
    assert_eq!(*database, before, "a refusal must leave the entire destination intact");
    result.err().ok_or_else(|| Refusal::invalid("test", "expected GDSII import to fail"))
}

fn invalid(data: &[u8], text: &str) -> Result<()> {
    let (mut database, library) = destination()?;
    let failure = assert_atomic_refusal(data, &mut database, library, &mapping())?;
    assert!(matches!(&failure, Refusal::Invalid { what: WHAT, reason } if reason.contains(text) && reason.contains("at byte")), "{failure}");
    Ok(())
}

fn unsupported(data: &[u8], text: &str) -> Result<()> {
    let (mut database, library) = destination()?;
    let failure = assert_atomic_refusal(data, &mut database, library, &mapping())?;
    assert!(matches!(&failure, Refusal::Unsupported { what: WHAT, reason } if reason.contains(text) && reason.contains("at byte")), "{failure}");
    Ok(())
}

#[test]
fn reads_independent_flat_geometry_with_signed_coordinates_and_winding() -> Result<()> {
    let (mut database, library) = destination()?;
    let existing = database.find_cell(library, "existing")?;
    let old_cell = database.cell(existing)?.clone();
    let mut stream = header(&CONVENTIONAL_UNITS);
    append_boundary(&mut stream, METAL_PAIR, &RECT);
    append_boundary(&mut stream, METAL_PAIR, &RECT);
    let clockwise = [(i32::MIN, -1), (i32::MIN, 1), (i32::MAX, 1), (i32::MAX, -1), (i32::MIN, -1)];
    let highest_pair = GdsLayer { layer: 63, datatype: 63 };
    append_boundary(&mut stream, highest_pair, &clockwise);
    let mut max_points: Vec<_> = (0..197).map(|x| (x, 0)).collect();
    max_points.extend([(196, 1), (0, 1), (0, 0)]);
    append_boundary(&mut stream, highest_pair, &max_points);
    let mut map = mapping();
    map.insert(highest_pair, PIN); // An alias of the unused pair is harmless.
    let report = read_gds(complete(stream).as_slice(), &mut database, library, &map)?;
    let cell = database.find_cell(library, "BOX$?")?;
    assert_eq!(report, ImportReport { cells: vec![cell], ..ImportReport::default() });
    assert_eq!(database.cell(existing)?, &old_cell);
    let shapes: Vec<_> = layout(&database, cell)?.shapes.values().collect();
    assert_eq!(shapes.iter().map(|shape| shape.layer).collect::<Vec<_>>(), [METAL, METAL, PIN, PIN]);

    let Geometry::Polygon(first) = &shapes[0].geometry else {
        return Err(Refusal::invalid("test", "expected a polygon"));
    };
    let points: Vec<_> = RECT[..4].iter().map(|&(x, y)| Point { x: x.into(), y: y.into() }).collect();
    assert_eq!(first.points, points);
    let Geometry::Polygon(last) = &shapes[2].geometry else {
        return Err(Refusal::invalid("test", "expected a polygon"));
    };
    assert_eq!(last.points.len(), 4);
    assert_eq!(last.points[0], Point { x: i32::MIN.into(), y: -1 });
    assert_eq!(last.points[1], Point { x: i32::MAX.into(), y: -1 });
    assert!(last.signed_area2()? > 0);
    let Geometry::Polygon(maximum) = &shapes[3].geometry else {
        return Err(Refusal::invalid("test", "expected a polygon"));
    };
    assert_eq!(maximum.points.len(), 199);
    Ok(())
}

#[test]
fn reads_empty_structures_and_exact_nominal_unit_encodings() -> Result<()> {
    for step in [-1_i8, 0, 1] {
        let mut units = CONVENTIONAL_UNITS;
        units[7] = units[7].wrapping_add_signed(step);
        units[15] = units[15].wrapping_add_signed(step);
        let (mut database, library) = destination()?;
        let bytes = complete(header(&units));
        let report = read_gds(bytes.as_slice(), &mut database, library, &BTreeMap::new())?;
        assert!(layout(&database, report.cells[0])?.shapes.is_empty());
    }
    for index in [7, 15] {
        let mut units = CONVENTIONAL_UNITS;
        units[index] -= 2;
        unsupported(&complete(header(&units)), "UNITS other than")?;
    }
    let mut units = CONVENTIONAL_UNITS;
    units[8] |= 0x80;
    invalid(&complete(header(&units)), "positive, normalized Real8")?;
    Ok(())
}

#[test]
fn roundtrips_the_writer_output() -> Result<()> {
    let (mut source, library) = destination()?;
    let cell = source.create_cell(library, "AMP")?;
    let view = source.add_view(cell, ViewKind::Layout)?;
    let min = Point { x: -20, y: -10 };
    let max = Point { x: 80, y: 40 };
    source.insert_shape(view, METAL, Geometry::Rect(Rect { min, max }))?;
    let polygon = Polygon {
        points: vec![
            Point { x: 100, y: 0 },
            Point { x: 140, y: 0 },
            Point { x: 140, y: 20 },
            Point { x: 120, y: 20 },
            Point { x: 120, y: 50 },
            Point { x: 100, y: 50 },
        ],
    };
    source.insert_shape(view, PIN, Geometry::Polygon(polygon.clone()))?;
    let map = mapping();
    let mut options = GdsOptions {
        library_name: "LAB".into(),
        top_cells: vec![cell],
        db_units_per_user_unit: 1000,
        layer_map: map.iter().map(|(&gds, &native)| (native, gds)).collect(),
    };
    let mut bytes = Vec::new();
    write_gds(&source, &options, &mut bytes)?;

    let (mut imported, library) = destination()?;
    let report = read_gds(bytes.as_slice(), &mut imported, library, &map)?;
    let view = layout(&imported, report.cells[0])?;
    let shapes: Vec<_> = view.shapes.values().collect();
    assert_eq!(shapes[0].layer, METAL);
    assert_eq!(shapes[0].geometry, Geometry::Polygon(Polygon { points: vec![min, Point { x: max.x, y: min.y }, max, Point { x: min.x, y: max.y }] }));
    assert_eq!(shapes[1].layer, PIN);
    assert_eq!(shapes[1].geometry, Geometry::Polygon(polygon));

    options.top_cells = report.cells;
    let mut exported = Vec::new();
    write_gds(&imported, &options, &mut exported)?;
    assert_eq!(bytes, exported);
    Ok(())
}

#[test]
fn rejects_bad_framing_and_out_of_order_records() -> Result<()> {
    invalid(&[0, 2, 0, 2], "invalid length 2")?;
    invalid(&[0, 5, 0, 2, 0], "invalid length 5")?;
    invalid(&[0, 6, 0], "truncated record header")?;
    invalid(&[0, 6, 0, 2, 0], "truncated record payload")?;
    invalid(&[0, 6, 0, 3, 2, 88], "HEADER has the wrong payload type")?;
    invalid(&[0, 4, 0, 2], "needs a 2-byte payload")?;
    unsupported(&[0, 6, 0, 2, 0x02, 0x1c], "expected Release 6")?;

    let mut stream = header(&CONVENTIONAL_UNITS);
    append_record(&mut stream, [0x08, 0x00], &[]);
    append_record(&mut stream, [0x0d, 0x02], &[0, 5]);
    append_record(&mut stream, [0x0d, 0x02], &[0, 5]);
    invalid(&complete(stream), "expected DATATYPE, found LAYER")?;

    let mut stream = header(&CONVENTIONAL_UNITS);
    begin_boundary(&mut stream, METAL_PAIR);
    append_xy(&mut stream, &RECT);
    invalid(&complete(stream), "expected ENDEL, found ENDSTR")?;
    Ok(())
}

#[test]
fn rejects_malformed_boundaries_and_unrepresentable_geometry() -> Result<()> {
    for (points, expected) in [
        (&[(0, 0), (3, 0), (0, 0)][..], "at least four complete coordinate pairs"),
        (&RECT[..4], "missing its closing coordinate"),
        (&[(0, 0), (4, 0), (4, 0), (4, 4), (0, 4), (0, 0)], "zero-length edge"),
        (&[(0, 0), (3, 3), (0, 3), (3, 0), (0, 0)], "degenerate or non-simple"),
        (&[(0, 0), (4, 0), (4, 4), (1, 4), (1, -1), (3, -1), (3, 3), (0, 3), (0, 0)], "degenerate or non-simple"),
    ] {
        let mut stream = header(&CONVENTIONAL_UNITS);
        append_boundary(&mut stream, METAL_PAIR, points);
        invalid(&complete(stream), expected)?;
    }
    let mut stream = header(&CONVENTIONAL_UNITS);
    begin_boundary(&mut stream, METAL_PAIR);
    append_record(&mut stream, [0x10, 0x03], &[0; 34]);
    invalid(&complete(stream), "complete coordinate pairs")?;

    let mut stream = header(&CONVENTIONAL_UNITS);
    append_boundary(&mut stream, METAL_PAIR, &[(0, 0), (4, 0), (2, 2), (0, 0)]);
    unsupported(&complete(stream), "non-Manhattan")?;

    let mut long: Vec<_> = (0..198).map(|x| (x, 0)).collect();
    long.extend([(197, 1), (0, 1), (0, 0)]);
    let mut stream = header(&CONVENTIONAL_UNITS);
    append_boundary(&mut stream, METAL_PAIR, &long);
    unsupported(&complete(stream), "at most 199 vertices")?;
    Ok(())
}

#[test]
fn rejects_bad_names_layer_values_and_used_map_aliases() -> Result<()> {
    let mut stream = header(&CONVENTIONAL_UNITS);
    stream.truncate(stream.len() - 10); // Remove STRNAME and its six payload bytes.
    append_record(&mut stream, [0x06, 0x06], b"AB\0\0");
    invalid(&complete(stream), "structure name")?;

    let mut stream = header(&CONVENTIONAL_UNITS);
    append_boundary(&mut stream, GdsLayer { layer: 64, datatype: 0 }, &RECT);
    invalid(&complete(stream), "found 64")?;
    let mut stream = header(&CONVENTIONAL_UNITS);
    append_boundary(&mut stream, GdsLayer { layer: 0, datatype: u16::MAX }, &RECT);
    invalid(&complete(stream), "found -1")?;

    let mut stream = header(&CONVENTIONAL_UNITS);
    append_boundary(&mut stream, METAL_PAIR, &RECT);
    append_boundary(&mut stream, PIN_PAIR, &RECT);
    let bytes = complete(stream);
    let (mut database, library) = destination()?;
    let mut map = BTreeMap::from([(METAL_PAIR, METAL)]);
    let failure = assert_atomic_refusal(bytes.as_slice(), &mut database, library, &map)?;
    assert!(matches!(&failure, Refusal::Invalid { reason, .. } if reason.contains("unmapped GDSII pair") && reason.contains("datatype: 7")));
    map.insert(PIN_PAIR, METAL);
    let failure = assert_atomic_refusal(bytes.as_slice(), &mut database, library, &map)?;
    assert!(matches!(&failure, Refusal::Invalid { reason, .. } if reason.contains("both map to LayerId(14)")));
    Ok(())
}

#[test]
fn late_unsupported_records_truncation_and_trailing_data_are_atomic() -> Result<()> {
    let mut stream = header(&CONVENTIONAL_UNITS);
    append_boundary(&mut stream, METAL_PAIR, &RECT);
    let mut with_path = stream.clone();
    append_record(&mut with_path, [0x09, 0x00], &[]);
    unsupported(&complete(with_path), "PATH 0x0900")?;

    let mut with_properties = stream.clone();
    begin_boundary(&mut with_properties, PIN_PAIR);
    append_xy(&mut with_properties, &RECT);
    append_record(&mut with_properties, [0x2b, 0x02], &[0, 1]);
    unsupported(&complete(with_properties), "PROPATTR 0x2b02")?;
    let mut multiple = stream.clone();
    append_record(&mut multiple, [0x07, 0x00], &[]);
    append_record(&mut multiple, [0x05, 0x02], &[0; 24]);
    invalid(&multiple, "truncated record header")?;
    let mut truncated = stream;
    truncated.extend_from_slice(&[0, 6, 0x05, 0x02, 0]);
    invalid(&truncated, "truncated record payload")?;
    let mut padded = one_boundary();
    padded.extend_from_slice(&[0, 0]);
    invalid(&padded, "trailing data after ENDLIB")?;
    Ok(())
}

#[test]
fn reads_a_forward_reflected_rotated_array_using_parent_pitch() -> Result<()> {
    let mut stream = library_header(&CONVENTIONAL_UNITS);
    begin_structure(&mut stream, b"TOP\0");
    // Placement records from a GDSTK 1.0.0 reference with local spacing (5,-8) nm,
    // reflection, a positive quarter turn, and an origin at (-7,13) nm.
    begin_reference(&mut stream, 0x0b, b"LEAF");
    append_record(&mut stream, [0x1a, 0x01], &[0x80, 0]);
    append_record(&mut stream, [0x1c, 0x05], &[0x42, 0x5a, 0, 0, 0, 0, 0, 0]);
    append_record(&mut stream, [0x13, 0x02], &[0, 3, 0, 2]);
    append_xy(&mut stream, &[(-7, 13), (-7, 28), (-23, 13)]);
    append_record(&mut stream, [0x11, 0x00], &[]);
    append_record(&mut stream, [0x07, 0x00], &[]);
    begin_structure(&mut stream, b"LEAF");
    append_boundary(&mut stream, METAL_PAIR, &[(0, 0), (3, 0), (3, 2), (0, 2), (0, 0)]);

    let (mut database, library) = destination()?;
    let report = read_gds(complete(stream).as_slice(), &mut database, library, &mapping())?;
    let [top, leaf] = report.cells.as_slice() else {
        return Err(Refusal::invalid("test", "expected TOP followed by LEAF"));
    };
    assert_eq!(database.cell(*top)?.name, "TOP");
    assert_eq!(database.cell(*leaf)?.name, "LEAF");
    let top = layout(&database, *top)?;
    let placed: Vec<_> = top.instances.values().collect();
    assert_eq!(placed.len(), 1);
    assert_eq!(placed[0].name, "reference_1");
    assert_eq!(placed[0].master, *leaf);
    assert_eq!(placed[0].transform, Transform { mirror_x: true, rotation: Rotation::R90, offset: Point { x: -7, y: 13 } });
    assert_eq!(placed[0].array, Some(ArraySpec { columns: 3, rows: 2, column_pitch: Point { x: 0, y: 5 }, row_pitch: Point { x: -8, y: 0 } }));
    let mut corners = Vec::new();
    for placed in database.flatten(top.id)? {
        let Geometry::Polygon(polygon) = placed.shape.geometry else {
            return Err(Refusal::invalid("test", "expected a placed boundary"));
        };
        let corner = polygon.bounding_box()?.min;
        corners.push((corner.x, corner.y));
    }
    corners.sort_unstable();
    assert_eq!(corners, [(-15, 13), (-15, 18), (-15, 23), (-7, 13), (-7, 18), (-7, 23)]);
    Ok(())
}

#[test]
fn missing_duplicate_and_cyclic_structure_references_are_atomic() -> Result<()> {
    let mut unknown = header(&CONVENTIONAL_UNITS);
    append_sref(&mut unknown, b"existing", (0, 0));
    invalid(&complete(unknown), "unknown referenced structure \"existing\"")?;

    let mut duplicate = header(&CONVENTIONAL_UNITS);
    append_record(&mut duplicate, [0x07, 0x00], &[]);
    begin_structure(&mut duplicate, b"BOX$?\0");
    invalid(&complete(duplicate), "duplicate structure name")?;

    let mut cycle = header(&CONVENTIONAL_UNITS);
    append_sref(&mut cycle, b"LEAF", (0, 0));
    append_record(&mut cycle, [0x07, 0x00], &[]);
    begin_structure(&mut cycle, b"LEAF");
    append_sref(&mut cycle, b"BOX$?\0", (0, 0));
    invalid(&complete(cycle), "would make the hierarchy cyclic")?;
    Ok(())
}

#[test]
fn reference_field_refusals_keep_the_entire_database_unchanged() -> Result<()> {
    let with_sref = |flags: [u8; 2], record_type, payload: &[u8]| {
        let mut stream = header(&CONVENTIONAL_UNITS);
        append_boundary(&mut stream, METAL_PAIR, &RECT);
        begin_reference(&mut stream, 0x0a, b"LEAF");
        append_record(&mut stream, [0x1a, 0x01], &flags);
        append_record(&mut stream, record_type, payload);
        complete(stream)
    };
    unsupported(&with_sref([0, 0x02], [0x10, 0x03], &[0; 8]), "absolute STRANS")?;
    invalid(&with_sref([0, 0x01], [0x10, 0x03], &[0; 8]), "STRANS contains reserved bits")?;
    unsupported(&with_sref([0; 2], [0x1b, 0x05], &[0x41, 0x20, 0, 0, 0, 0, 0, 0]), "magnification other than 1")?;
    unsupported(&with_sref([0; 2], [0x1c, 0x05], &[0x42, 0x5a, 0, 0, 0, 0, 0, 1]), "ANGLE that is not an exact quarter turn")?;
    invalid(&with_sref([0; 2], [0x10, 0x03], &[0; 16]), "needs a 8-byte payload")?;

    let with_aref = |count: [u8; 4], positions: &[(i32, i32)]| {
        let mut stream = header(&CONVENTIONAL_UNITS);
        append_boundary(&mut stream, METAL_PAIR, &RECT);
        begin_reference(&mut stream, 0x0b, b"LEAF");
        append_record(&mut stream, [0x13, 0x02], &count);
        append_xy(&mut stream, positions);
        complete(stream)
    };
    let lattice = [(0, 0), (6, 0), (0, 4)];
    invalid(&with_aref([0, 0, 0, 2], &lattice), "column count 0")?;
    invalid(&with_aref([0, 3, 0x80, 0], &lattice), "row count -32768")?;
    invalid(&with_aref([0, 3, 0, 2], &lattice[..2]), "exactly three coordinate pairs")?;
    unsupported(&with_aref([0, 3, 0, 2], &[(0, 0), (7, 0), (0, 4)]), "not an integer number of nanometres")?;
    unsupported(&with_aref([0, 3, 0, 2], &[(0, 0), (6, 0), (2, 4)]), "nonorthogonal AREF lattice")?;
    Ok(())
}

#[test]
fn exact_signed_and_large_angles_reduce_to_quarter_turns() -> Result<()> {
    let angle = |data: [u8; 8]| rotation(&Record { offset: 12, code: 0x1c05, payload: data.to_vec() });
    assert_eq!(angle([0xc2, 0x5a, 0, 0, 0, 0, 0, 0])?, Rotation::R270); // -90
    assert_eq!(angle([0x43, 0x1c, 0x20, 0, 0, 0, 0, 0])?, Rotation::R90); // 450
    assert_eq!(angle([0x7f, 0x5a, 0, 0, 0, 0, 0, 0])?, Rotation::R0); // 90 * 16^61
    assert!(matches!(angle([0x01, 0xf0, 0, 0, 0, 0, 0, 0]), Err(Refusal::Unsupported { .. })));
    assert!(matches!(angle([0x42, 0x00, 1, 0, 0, 0, 0, 0]), Err(Refusal::Invalid { .. })));
    Ok(())
}

#[test]
fn read_errors_during_the_stream_or_at_eof_are_atomic() -> Result<()> {
    struct Broken;

    impl Read for Broken {
        fn read(&mut self, _buf: &mut [u8]) -> io::Result<usize> {
            Err(io::Error::new(ErrorKind::BrokenPipe, "test input closed"))
        }
    }

    let bytes = one_boundary();
    let (mut database, library) = destination()?;
    for length in [bytes.len() - 2, bytes.len()] {
        let failure = assert_atomic_refusal(bytes[..length].chain(Broken), &mut database, library, &mapping())?;
        assert!(matches!(&failure, Refusal::Io { what: WHAT, reason } if reason.contains("test input closed")));
    }
    Ok(())
}

#[test]
fn destination_refusals_and_counter_exhaustion_are_atomic() -> Result<()> {
    let (database, library) = destination()?;
    let mut stream = header(&CONVENTIONAL_UNITS);
    append_boundary(&mut stream, METAL_PAIR, &RECT);
    append_boundary(&mut stream, PIN_PAIR, &RECT);
    let bytes = complete(stream);
    let map = mapping();
    // Leave space for the cell, view and one boundary before the second boundary fails.
    for exhaust_revision in [false, true] {
        let mut parts = database.to_parts();
        if exhaust_revision {
            parts.revision = Revision(u64::MAX - 3);
        } else {
            parts.next_id = u64::MAX - 3;
        }
        let mut exhausted = Database::from_parts(parts)?;
        let failure = assert_atomic_refusal(bytes.as_slice(), &mut exhausted, library, &map)?;
        assert_eq!(failure, Refusal::overflow("database::Database::insert_shape"));
    }
    let mut locked = database.clone();
    locked.set_read_only(library, true)?;
    let failure = assert_atomic_refusal(bytes.as_slice(), &mut locked, library, &map)?;
    assert!(matches!(&failure, Refusal::Invalid { reason, .. } if reason.contains("read-only")));
    let mut duplicate = database;
    duplicate.create_cell(library, "BOX$?")?;
    let failure = assert_atomic_refusal(bytes.as_slice(), &mut duplicate, library, &map)?;
    assert!(matches!(&failure, Refusal::Invalid { reason, .. } if reason.contains("already exists")));
    Ok(())
}
