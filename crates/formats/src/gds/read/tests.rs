use std::io::{self, ErrorKind};

use siliconcraft_database::Revision;

use super::*;
use crate::{GdsLimits, GdsOptions, UnsupportedRecord, write_gds};

mod sloped;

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

/// Bytes written out in the manual's hexadecimal notation, with spaces for legibility.
fn hex(text: &str) -> Vec<u8> {
    let digits: Vec<_> = text.chars().filter(|c| !c.is_whitespace()).collect();
    assert!(digits.len().is_multiple_of(2));
    digits.chunks(2).map(|pair| u8::from_str_radix(&String::from_iter(pair), 16).unwrap()).collect()
}

/// Import one structure holding the given element bytes, and return its shapes with the report.
fn import_elements(units: &[u8; 16], elements: &[u8]) -> Result<(Vec<(LayerId, Geometry)>, ImportReport)> {
    let (mut database, library) = destination()?;
    let mut stream = header(units);
    stream.extend_from_slice(elements);
    let report = read_gds(complete(stream).as_slice(), &mut database, library, &mapping())?;
    let shapes = layout(&database, report.cells[0])?.shapes.values().map(|shape| (shape.layer, shape.geometry.clone())).collect();
    Ok((shapes, report))
}

fn boundary(points: &[(i32, i32)]) -> Vec<u8> {
    let mut element = Vec::new();
    append_boundary(&mut element, METAL_PAIR, points);
    element
}

fn polygon(points: &[(i64, i64)]) -> Geometry {
    Geometry::Polygon(Polygon { points: points.iter().map(|&(x, y)| Point { x, y }).collect() })
}

fn rect(x_min: i64, y_min: i64, x_max: i64, y_max: i64) -> Geometry {
    Geometry::Rect(Rect { min: Point { x: x_min, y: y_min }, max: Point { x: x_max, y: y_max } })
}

fn not_kept(record: &str, count: u64, location: &str) -> UnsupportedRecord {
    UnsupportedRecord { format: "GDSII", record: record.into(), count, location: location.into(), preserved: false }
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
        limits: GdsLimits::Release6,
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
fn only_known_releases_are_read() -> Result<()> {
    let written_by = |version: i16| {
        let mut stream = one_boundary();
        stream[4..6].copy_from_slice(&version.to_be_bytes());
        stream
    };
    for version in [0, 3, 4, 5, 6, 7, 600] {
        let (mut database, library) = destination()?;
        read_gds(written_by(version).as_slice(), &mut database, library, &mapping())?;
    }
    for version in [-1, 1, 2, 8, 599, 601] {
        unsupported(&written_by(version), &format!("at byte 0, GDSII version {version}, expected Release 6"))?;
    }
    Ok(())
}

#[test]
fn rejects_malformed_boundaries_and_unrepresentable_geometry() -> Result<()> {
    for (points, expected) in [
        (&[(0, 0), (3, 0), (0, 0)][..], "at least four complete coordinate pairs"),
        (&RECT[..4], "missing its closing coordinate"),
        (&[(4, 4), (4, 4), (4, 4), (4, 4)], "BOUNDARY encloses no area"),
        (&[(0, 0), (4, 4), (9, 9), (0, 0)], "BOUNDARY encloses no area"),
        (
            &[(0, 0), (4, 0), (4, 8), (8, 8), (8, 4), (0, 4), (0, 0)],
            "BOUNDARY winds more than once around an area or around areas in opposite directions",
        ),
        (
            &[(0, 0), (4, 0), (4, 4), (1, 4), (1, -1), (3, -1), (3, 3), (0, 3), (0, 0)],
            "BOUNDARY winds more than once around an area or around areas in opposite directions",
        ),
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
    begin_boundary(&mut stream, METAL_PAIR);
    append_xy(&mut stream, &RECT);
    append_xy(&mut stream, &RECT);
    unsupported(&complete(stream), "a second XY record in one element")?;
    Ok(())
}

#[test]
fn axis_aligned_boundaries_report_winding_or_empty_area() -> Result<()> {
    let square = [(0, 0), (4, 0), (4, 4), (0, 4)];
    let mut twice = square.repeat(2);
    twice.push(square[0]);
    let empty = [(0, 0), (4, 0), (8, 0), (0, 0)];
    for (points, reason) in [
        (twice.as_slice(), "BOUNDARY winds more than once around an area or around areas in opposite directions"),
        (empty.as_slice(), "BOUNDARY encloses no area"),
    ] {
        let mut stream = header(&CONVENTIONAL_UNITS);
        append_boundary(&mut stream, METAL_PAIR, points);
        invalid(&complete(stream), &format!("at byte 118, {reason}"))?;
    }
    Ok(())
}

#[test]
fn rejects_bad_names_and_used_map_aliases() -> Result<()> {
    for name in [&b"AB\0\0"[..], b"", b"\0\0", b"two words\0", b"caf\xc3\xa9\0", b"line\n\0"] {
        let mut stream = header(&CONVENTIONAL_UNITS);
        stream.truncate(stream.len() - 10); // Remove STRNAME and its six payload bytes.
        append_record(&mut stream, [0x06, 0x06], name);
        invalid(&complete(stream), "structure name")?;
    }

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
    let mut with_node = stream.clone();
    append_record(&mut with_node, [0x15, 0x00], &[]);
    unsupported(&complete(with_node), "NODE 0x1500 where an element or ENDSTR was required")?;

    let mut with_properties = stream.clone();
    begin_boundary(&mut with_properties, PIN_PAIR);
    append_xy(&mut with_properties, &RECT);
    append_record(&mut with_properties, [0x2b, 0x02], &[0, 1]);
    invalid(&complete(with_properties), "expected PROPVALUE, found ENDSTR")?;
    let mut multiple = stream.clone();
    append_record(&mut multiple, [0x07, 0x00], &[]);
    append_record(&mut multiple, [0x05, 0x02], &[0; 24]);
    invalid(&multiple, "truncated record header")?;
    let mut truncated = stream;
    truncated.extend_from_slice(&[0, 6, 0x05, 0x02, 0]);
    invalid(&truncated, "truncated record payload")?;
    let mut followed = one_boundary();
    followed.extend_from_slice(b"\x07 ");
    invalid(&followed, &format!("at byte {}, trailing data after ENDLIB: 0x07 where only null bytes may follow", followed.len() - 2))?;
    Ok(())
}

#[test]
fn null_bytes_after_the_library_are_read_and_anything_else_is_named() -> Result<()> {
    let plain = one_boundary();
    let (mut database, library) = destination()?;
    let report = read_gds(plain.as_slice(), &mut database, library, &mapping())?;
    let block = plain.len().next_multiple_of(2048) - plain.len();
    for padding in [1, 2, 3, block, block + 2048, 8191, 8192, 8193, 100_000] {
        // In one piece and byte by byte.
        let padded = [plain.clone(), vec![0; padding]].concat();
        for one_by_one in [false, true] {
            let (mut again, library) = destination()?;
            let input: Box<dyn Read> =
                if one_by_one { Box::new(OneByOne { bytes: &padded, interrupted: false }) } else { Box::new(padded.as_slice()) };
            assert_eq!(read_gds(input, &mut again, library, &mapping())?, report, "{padding} null bytes");
            assert_eq!(again, database);
        }
        let mut followed = padded;
        followed.extend_from_slice(&[4, 0]);
        invalid(&followed, &format!("at byte {}, trailing data after ENDLIB: 0x04", plain.len() + padding))?;
    }
    // The nulls have to come after ENDLIB.
    invalid(&[&plain[..plain.len() - 4], &[0; 2048]].concat(), "has invalid length 0")?;
    Ok(())
}

/// Input that comes byte by byte, with an interruption before each.
struct OneByOne<'a> {
    bytes: &'a [u8],
    interrupted: bool,
}

impl Read for OneByOne<'_> {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        self.interrupted = !self.interrupted;
        if self.interrupted { Err(ErrorKind::Interrupted.into()) } else { self.bytes.read(&mut buffer[..1]) }
    }
}

#[test]
fn null_bytes_without_an_end_are_refused_at_the_limit() -> Result<()> {
    let bytes = one_boundary();
    let (mut database, library) = destination()?;
    // A byte more than the limit, so that a missing limit fails here instead of reading for ever.
    let input = bytes.chain(io::repeat(0).take(record::MAX_PADDING + 1));
    let failure = assert_atomic_refusal(input, &mut database, library, &mapping())?;
    let expected = format!("at byte {}, more than 67108864 null bytes after ENDLIB", bytes.len());
    assert_eq!(failure, Refusal::unsupported(WHAT, expected));
    read_gds(bytes.chain(io::repeat(0).take(record::MAX_PADDING)), &mut database, library, &mapping())?;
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

fn cycle_with_itself() -> Vec<u8> {
    let mut stream = header(&CONVENTIONAL_UNITS);
    append_sref(&mut stream, b"BOX$?\0", (0, 0));
    stream
}

#[test]
fn missing_duplicate_and_cyclic_structure_references_are_atomic() -> Result<()> {
    let mut unknown = header(&CONVENTIONAL_UNITS);
    append_sref(&mut unknown, b"existing", (0, 0));
    // The headers take 102 bytes, of which the last 10 are STRNAME. A reference here takes 28.
    invalid(&complete(unknown), "at byte 102, unknown referenced structure \"existing\"")?;

    let mut duplicate = header(&CONVENTIONAL_UNITS);
    append_record(&mut duplicate, [0x07, 0x00], &[]);
    begin_structure(&mut duplicate, b"BOX$?\0");
    invalid(&complete(duplicate), "at byte 134, duplicate structure name")?;
    let mut empty = library_header(&CONVENTIONAL_UNITS);
    append_record(&mut empty, [0x04, 0x00], &[]);
    unsupported(&empty, "at byte 64, a library without a structure")?;

    let mut cycle = header(&CONVENTIONAL_UNITS);
    append_sref(&mut cycle, b"LEAF", (0, 0));
    append_record(&mut cycle, [0x07, 0x00], &[]);
    begin_structure(&mut cycle, b"LEAF");
    append_sref(&mut cycle, b"BOX$?\0", (0, 0));
    // The first of the two references is fine on its own. The second one starts at byte 170.
    invalid(&complete(cycle), "at byte 170, placing CellId")?;
    invalid(&complete(cycle_with_itself()), "at byte 102, placing CellId")?;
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
    unsupported(&with_sref([0, 0x04], [0x10, 0x03], &[0; 8]), "absolute STRANS")?;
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
    unsupported(&with_aref([0, 3, 0, 2], &[(0, 0), (0, 7), (4, 0)]), "not an integer number of nanometres")?;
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
    assert!(matches!(&failure, Refusal::Invalid { reason, .. } if reason.contains("at byte 92, a cell named \"BOX$?\" already exists")), "{failure}");
    Ok(())
}

#[test]
fn reads_each_element_from_bytes_laid_out_as_in_the_manual() -> Result<()> {
    // BOUNDARY, LAYER 5, DATATYPE 7, XY of a triangle in clockwise order, ENDEL.
    let boundary = hex("0004 0800  0006 0d02 0005  0006 0e02 0007
         0024 1003  00000000 00000000  fffffffd 00000008  0000000b 00000002  00000000 00000000
         0004 1100");
    // PATH, LAYER 5, DATATYPE 0, PATHTYPE 4, WIDTH 250, BGNEXTN -20, ENDEXTN 35, XY, ENDEL.
    let path = hex("0004 0900  0006 0d02 0005  0006 0e02 0000  0006 2102 0004  0008 0f03 000000fa
         0008 3003 ffffffec  0008 3103 00000023
         001c 1003  00000000 00000000  00000064 00000000  00000096 00000032
         0004 1100");
    // TEXT, LAYER 5, TEXTTYPE 7, XY, STRING "in" and STRING "vdd" with its padding null.
    let text = hex("0004 0c00  0006 0d02 0005  0006 1602 0007  000c 1003 ffffffff 00000002  0006 1906 696e  0004 1100
         0004 0c00  0006 0d02 0005  0006 1602 0007  000c 1003 00000003 fffffffc  0008 1906 76646400  0004 1100");
    // BOX, LAYER 5, BOXTYPE 0, XY with five pairs, ENDEL.
    let rectangle = hex("0004 2d00  0006 0d02 0005  0006 2e02 0000
         002c 1003  00000001 00000002  00000001 0000000a  00000007 0000000a  00000007 00000002  00000001 00000002
         0004 1100");
    let elements = [boundary, path, text, rectangle].concat();
    let (shapes, report) = import_elements(&CONVENTIONAL_UNITS, &elements)?;
    let points = vec![Point { x: 0, y: 0 }, Point { x: 100, y: 0 }, Point { x: 150, y: 50 }];
    let expected = [
        (PIN, polygon(&[(0, 0), (11, 2), (-3, 8)])),
        (METAL, Geometry::Path(Path { points, width: 250, end: PathEnd::Extended { begin: -20, end: 35 } })),
        (PIN, Geometry::Label { at: Point { x: -1, y: 2 }, text: "in".into() }),
        (PIN, Geometry::Label { at: Point { x: 3, y: -4 }, text: "vdd".into() }),
        (METAL, rect(1, 2, 7, 10)),
    ];
    assert_eq!(shapes, expected);
    assert!(report.unsupported.is_empty(), "{report:?}");
    let [warning] = report.warnings.as_slice() else {
        return Err(Refusal::invalid("test", format!("expected one warning, got {:?}", report.warnings)));
    };
    assert!(
        warning.starts_with("BOX elements that became rectangles") && warning.contains(": 1, first at byte 314 in structure \"BOX$?\""),
        "{warning}"
    );
    Ok(())
}

/// A PATH on `METAL` with the given records between DATATYPE and ENDEL.
fn path(records: &[([u8; 2], &[u8])]) -> Vec<u8> {
    let mut element = hex("0004 0900  0006 0d02 0005  0006 0e02 0000");
    for (code, payload) in records {
        append_record(&mut element, *code, payload);
    }
    append_record(&mut element, [0x11, 0x00], &[]);
    element
}

const LINE: ([u8; 2], &[u8]) = ([0x10, 0x03], &[0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 9, 0, 0, 0, 5]);

#[test]
fn path_defaults_types_and_extensions_follow_the_manual() -> Result<()> {
    let points = vec![Point { x: 0, y: 0 }, Point { x: 9, y: 5 }];
    let path_type = |value: &'static [u8; 2]| ([0x21, 0x02], &value[..]);
    let width = ([0x0f, 0x03], &[0, 0, 0, 3][..]);
    let begin = ([0x30, 0x03], &[0xff, 0xff, 0xff, 0xff][..]);
    let end = ([0x31, 0x03], &[0, 0, 0, 8][..]);
    let cases: [(&[_], i64, PathEnd); 9] = [
        (&[LINE], 0, PathEnd::Flush),
        (&[width, LINE], 3, PathEnd::Flush),
        (&[path_type(&[0, 0]), width, LINE], 3, PathEnd::Flush),
        (&[path_type(&[0, 1]), width, LINE], 3, PathEnd::Round),
        (&[width, path_type(&[0, 2]), LINE], 3, PathEnd::HalfWidth),
        (&[path_type(&[0, 4]), width, LINE], 3, PathEnd::Extended { begin: 0, end: 0 }),
        (&[path_type(&[0, 4]), width, begin, LINE], 3, PathEnd::Extended { begin: -1, end: 0 }),
        (&[path_type(&[0, 4]), width, end, LINE], 3, PathEnd::Extended { begin: 0, end: 8 }),
        (&[path_type(&[0, 4]), width, begin, end, LINE], 3, PathEnd::Extended { begin: -1, end: 8 }),
    ];
    for (records, width, end) in cases {
        let (shapes, report) = import_elements(&CONVENTIONAL_UNITS, &path(records))?;
        assert_eq!(shapes, [(METAL, Geometry::Path(Path { points: points.clone(), width, end }))]);
        assert_eq!((report.warnings, report.unsupported), (vec![], vec![]));
    }

    // An absolute width keeps its size. The report names what a magnified reference would change.
    let absolute = ([0x0f, 0x03], &i32::MIN.to_be_bytes()[..]);
    let (shapes, report) = import_elements(&CONVENTIONAL_UNITS, &path(&[absolute, LINE]))?;
    assert_eq!(shapes, [(METAL, Geometry::Path(Path { points, width: 1 << 31, end: PathEnd::Flush }))]);
    // HEADER 6, BGNLIB 28, LIBNAME 10, UNITS 20, BGNSTR 28 and STRNAME 10 bytes, then PATH 4, LAYER 6 and DATATYPE 6.
    assert_eq!(report.unsupported, [not_kept("absolute scaling of WIDTH on PATH", 1, "at byte 118 in structure \"BOX$?\"")]);

    let refused = |records: &[_]| {
        let mut stream = header(&CONVENTIONAL_UNITS);
        stream.extend(path(records));
        complete(stream)
    };
    unsupported(&refused(&[path_type(&[0, 3]), LINE]), "PATHTYPE 3, expected 0, 1, 2 or 4")?;
    unsupported(&refused(&[path_type(&[0xff, 0xff]), LINE]), "PATHTYPE -1")?;
    invalid(&refused(&[begin, LINE]), "BGNEXTN or ENDEXTN on a PATH whose PATHTYPE is not 4")?;
    invalid(&refused(&[path_type(&[0, 2]), end, LINE]), "whose PATHTYPE is not 4")?;
    let flush = path_type(&[0, 4]);
    for (repeated, name) in [(flush, "PATHTYPE"), (width, "WIDTH"), (begin, "BGNEXTN"), (end, "ENDEXTN")] {
        invalid(&refused(&[flush, width, begin, end, repeated, LINE]), &format!("a second {name} in one PATH"))?;
    }
    invalid(&refused(&[([0x0f, 0x03], &[0, 3]), LINE]), "needs a 4-byte payload")?;
    invalid(&refused(&[([0x10, 0x03], &[0; 8])]), "PATH XY needs at least two complete coordinate pairs")?;
    invalid(&refused(&[([0x10, 0x03], &[0; 20])]), "PATH XY needs at least two complete coordinate pairs")?;
    invalid(&refused(&[width]), "expected XY, found ENDEL")?;
    Ok(())
}

#[test]
fn a_boundary_without_corners_worth_keeping_loses_no_area() -> Result<()> {
    // Straight points stay. Repeated points and spikes go, and the report counts such boundaries.
    let straight = [(0, 0), (4, 0), (8, 0), (8, 6), (0, 6), (0, 0)];
    let repeated = [(0, 0), (4, 0), (4, 0), (8, 0), (8, 6), (0, 6), (0, 6), (0, 0)];
    let spiked = [(0, 0), (4, 0), (4, -9), (4, 0), (8, 0), (8, 6), (0, 6), (0, 0)];
    let expected = polygon(&[(0, 0), (4, 0), (8, 0), (8, 6), (0, 6)]);
    let once = [(0, 0), (4, 0), (8, 0), (8, 0), (8, 6), (0, 6), (0, 0)];
    let elements = [boundary(&straight), boundary(&once), boundary(&repeated), boundary(&spiked)].concat();
    let (shapes, report) = import_elements(&CONVENTIONAL_UNITS, &elements)?;
    assert_eq!(shapes, vec![(METAL, expected); 4]);
    // The first boundary starts at byte 102 and has 4 + 6 + 6 + 52 + 4 bytes.
    let warning = "BOUNDARY elements that lost repeated points or zero-width spikes, with the same area: 3, first at byte 174 in structure \"BOX$?\"";
    assert_eq!(report.warnings, [warning]);

    // The smallest clockwise boundary is half a square nanometre, and turns counter-clockwise.
    let (shapes, _) = import_elements(&CONVENTIONAL_UNITS, &boundary(&[(0, 0), (0, 1), (1, 0), (0, 0)]))?;
    assert_eq!(shapes, [(METAL, polygon(&[(0, 0), (1, 0), (0, 1)]))]);

    // A ring around a hole, reached by a cut line from the right edge.
    let ring = [(0, 0), (10, 0), (10, 5), (7, 5), (7, 3), (3, 3), (3, 7), (7, 7), (7, 5), (10, 5), (10, 10), (0, 10), (0, 0)];
    let (shapes, report) = import_elements(&CONVENTIONAL_UNITS, &boundary(&ring))?;
    let around = [rect(0, 0, 10, 3), rect(0, 3, 3, 7), rect(7, 3, 10, 7), rect(0, 7, 10, 10)];
    assert_eq!(shapes, around.map(|piece| (METAL, piece)));
    let warning = "BOUNDARY elements that touch themselves and became rectangles, with the same area: 1, first at byte 102 in structure \"BOX$?\"";
    assert_eq!(report.warnings, [warning]);
    Ok(())
}

#[test]
fn a_boundary_can_fill_a_whole_record() -> Result<()> {
    // 8191 pairs: a sawtooth with 8190 vertices and the closing point.
    let mut points = vec![(8188, -5), (8188, 0)];
    points.extend((0..8188).rev().map(|x| (x, x % 2)));
    points[8189] = (0, -5);
    points.push(points[0]);
    assert_eq!(points.len(), 8191);
    let mut element = Vec::new();
    append_boundary(&mut element, METAL_PAIR, &points);
    let (shapes, _) = import_elements(&CONVENTIONAL_UNITS, &element)?;
    let expected: Vec<_> = points[..8190].iter().map(|&(x, y)| (i64::from(x), i64::from(y))).collect();
    assert_eq!(shapes, [(METAL, polygon(&expected))]);
    Ok(())
}

#[test]
fn text_keeps_its_place_and_string_and_reports_its_appearance() -> Result<()> {
    // PRESENTATION, PATHTYPE, WIDTH, STRANS, MAG 1 and ANGLE 90 come between TEXTTYPE and XY.
    let text = hex("0004 0c00  0006 0d02 0005  0006 1602 0000
         0006 1701 0005  0006 2102 0001  0008 0f03 00000014  0006 1a01 8006  000c 1b05 41100000 00000000
         000c 1c05 425a0000 00000000
         000c 1003 00000001 00000002  0006 1906 6120  0004 1100");
    let (shapes, report) = import_elements(&CONVENTIONAL_UNITS, &[text.clone(), text].concat())?;
    let label = Geometry::Label { at: Point { x: 1, y: 2 }, text: "a ".into() };
    assert_eq!(shapes, [(METAL, label.clone()), (METAL, label)]);
    let at = |offset: u64| format!("at byte {offset} in structure \"BOX$?\"");
    let expected = [("PRESENTATION", 118), ("PATHTYPE", 124), ("WIDTH", 130), ("STRANS", 138), ("MAG", 144), ("ANGLE", 156)];
    assert_eq!(report.unsupported, expected.map(|(record, offset)| not_kept(&format!("{record} on TEXT"), 2, &at(offset))));
    assert!(report.warnings.is_empty());

    let with_string = |string: &[u8]| {
        let mut stream = header(&CONVENTIONAL_UNITS);
        stream.extend(hex("0004 0c00  0006 0d02 0005  0006 1602 0000  000c 1003 00000001 00000002"));
        append_record(&mut stream, [0x19, 0x06], string);
        append_record(&mut stream, [0x11, 0x00], &[]);
        complete(stream)
    };
    unsupported(&with_string(b""), "an empty TEXT string")?;
    unsupported(&with_string(b"\0\0"), "null byte")?;
    unsupported(&with_string(b"a\0b\0"), "null byte")?;
    unsupported(&with_string(b"5 \xb5m"), "outside ASCII")?;
    unsupported(&with_string(b"5 \xc2\xb5m\0"), "outside ASCII")?;
    Ok(())
}

#[test]
fn a_box_is_the_same_rectangle_from_any_corner_in_either_direction() -> Result<()> {
    let corners = [(-2, 1), (4, 1), (4, 9), (-2, 9)];
    for start in 0..4 {
        for step in [1, 3] {
            let points: Vec<_> = (0..5).map(|index| corners[(start + index * step) % 4]).collect();
            let mut element = hex("0004 2d00  0006 0d02 0005  0006 2e02 0000");
            append_xy(&mut element, &points);
            append_record(&mut element, [0x11, 0x00], &[]);
            assert_eq!(import_elements(&CONVENTIONAL_UNITS, &element)?.0, [(METAL, rect(-2, 1, 4, 9))], "{points:?}");
        }
    }
    Ok(())
}

#[test]
fn a_box_must_be_a_rectangle_along_the_axes() -> Result<()> {
    let with_points = |points: &[(i32, i32)]| {
        let mut stream = header(&CONVENTIONAL_UNITS);
        stream.extend(hex("0004 2d00  0006 0d02 0005  0006 2e02 0000"));
        append_xy(&mut stream, points);
        append_record(&mut stream, [0x11, 0x00], &[]);
        complete(stream)
    };
    invalid(&with_points(&RECT[..4]), "BOX XY needs exactly five coordinate pairs")?;
    for points in [
        [(0, 0), (4, 0), (4, 4), (0, 4), (1, 0)],
        [(0, 0), (4, 4), (0, 8), (-4, 4), (0, 0)],
        [(0, 0), (4, 0), (4, 4), (1, 4), (0, 0)],
        [(0, 0), (4, 0), (4, 0), (0, 0), (0, 0)],
        [(0, 0), (0, 0), (0, 4), (0, 4), (0, 0)],
        [(0, 0), (4, 0), (4, 0), (4, 4), (0, 0)],
    ] {
        unsupported(&with_points(&points), "a BOX that is not a closed rectangle parallel to the axes")?;
    }
    Ok(())
}

#[test]
fn optional_records_are_counted_in_the_report() -> Result<()> {
    let mut stream = Vec::new();
    append_record(&mut stream, [0x00, 0x02], &[0, 5]); // Version 5, which writes the same records.
    append_record(&mut stream, [0x01, 0x02], &FIXTURE_DATES);
    append_record(&mut stream, [0x39, 0x02], &[0, 9]);
    append_record(&mut stream, [0x3a, 0x06], b"RULE");
    append_record(&mut stream, [0x3b, 0x02], &[0, 1, 0, 1, 0, 7]);
    append_record(&mut stream, [0x02, 0x06], b"C:\\my chips\\A.DB");
    append_record(&mut stream, [0x1f, 0x06], &[0; 90]);
    append_record(&mut stream, [0x20, 0x06], &[0; 176]);
    append_record(&mut stream, [0x23, 0x06], &[0; 44]);
    append_record(&mut stream, [0x22, 0x02], &[0, 3]);
    append_record(&mut stream, [0x36, 0x02], &[0, 1]);
    append_record(&mut stream, [0x37, 0x06], b"1 5-7 ; 0-63");
    append_record(&mut stream, [0x37, 0x06], b"2 ; 0-63");
    append_record(&mut stream, [0x38, 0x00], &[]);
    append_record(&mut stream, [0x03, 0x05], &CONVENTIONAL_UNITS);
    begin_structure(&mut stream, b"TOP\0");
    append_record(&mut stream, [0x34, 0x01], &[0, 1]);
    let first_element = stream.len();
    let details = hex("0006 2601 0001  0008 2f03 00000009");
    let properties = hex("0006 2b02 0001  0006 2c06 5231  0006 2b02 0002  0004 2c06");
    for (begin, body) in [
        ("0004 0a00", "0008 1206 4c454146  000c 1003 00000000 00000000"),
        ("0004 0b00", "0008 1206 4c454146  0008 1302 0001 0001  001c 1003 00000000 00000000 00000005 00000000 00000000 00000005"),
        ("0004 0900", "0006 0d02 0005  0006 0e02 0000  0014 1003 00000000 00000000 00000005 00000000"),
    ] {
        stream.extend([hex(begin), details.clone(), hex(body), properties.clone(), hex("0004 1100")].concat());
    }
    append_record(&mut stream, [0x07, 0x00], &[]);
    begin_structure(&mut stream, b"LEAF");

    let (mut database, library) = destination()?;
    let report = read_gds(complete(stream).as_slice(), &mut database, library, &mapping())?;
    let kinds: Vec<_> = report.unsupported.iter().map(|item| (item.record.as_str(), item.count)).collect();
    let library_records = ["LIBDIRSIZE", "SRFNAME", "LIBSECUR", "REFLIBS", "FONTS", "ATTRTABLE", "GENERATIONS", "FORMAT"].map(|name| (name, 1));
    assert_eq!(kinds[..8], library_records);
    assert_eq!(kinds[8..11], [("MASK", 2), ("ENDMASKS", 1), ("STRCLASS", 1)]);
    let of_elements = ["SREF", "AREF", "PATH"]
        .iter()
        .flat_map(|name| [(format!("ELFLAGS on {name}"), 1), (format!("PLEX on {name}"), 1), (format!("PROPATTR and PROPVALUE on {name}"), 2)]);
    assert_eq!(kinds[11..], of_elements.collect::<Vec<_>>().iter().map(|(name, count)| (name.as_str(), *count)).collect::<Vec<_>>());
    assert_eq!(report.unsupported[0], not_kept("LIBDIRSIZE", 1, "at byte 34"));
    assert_eq!(report.unsupported[11], not_kept("ELFLAGS on SREF", 1, &format!("at byte {} in structure \"TOP\"", first_element + 4)));
    assert!(report.warnings.is_empty());
    let top = layout(&database, report.cells[0])?;
    assert_eq!((top.instances.len(), top.shapes.len()), (2, 1));
    Ok(())
}

#[test]
fn a_million_repeated_records_give_one_report_line() -> Result<()> {
    let mut element = hex("0004 0800  0006 0d02 0005  0006 0e02 0000");
    append_xy(&mut element, &RECT);
    for _ in 0..1_000_000 {
        element.extend_from_slice(&[0, 6, 0x2b, 0x02, 0, 1, 0, 6, 0x2c, 0x06, b'a', b'b']);
    }
    append_record(&mut element, [0x11, 0x00], &[]);
    let (shapes, report) = import_elements(&CONVENTIONAL_UNITS, &element)?;
    assert_eq!(shapes.len(), 1);
    assert_eq!(report.unsupported, [not_kept("PROPATTR and PROPVALUE on BOUNDARY", 1_000_000, "at byte 162 in structure \"BOX$?\"")]);
    Ok(())
}

#[test]
fn a_long_structure_name_does_not_fill_the_report() -> Result<()> {
    // Every kind of finding names a structure, and a name can take a whole record.
    let mut stream = library_header(&CONVENTIONAL_UNITS);
    let name = b"\"cell\"".repeat(10_000);
    begin_structure(&mut stream, &name);
    append_record(&mut stream, [0x34, 0x01], &[0, 1]);
    stream.extend(boundary(&[(0, 0), (4, 0), (4, 0), (4, 4), (0, 0)]));
    stream.extend(hex("0004 0800  0006 2601 0001  0008 2f03 00000009  0006 0d02 0005  0006 0e02 0000"));
    append_xy(&mut stream, &RECT);
    stream.extend(hex("0004 1100"));
    let (mut database, library) = destination()?;
    let report = read_gds(complete(stream).as_slice(), &mut database, library, &mapping())?;
    assert_eq!(database.cell(report.cells[0])?.name.as_bytes(), name, "the cell keeps the whole name");
    assert_eq!((report.warnings.len(), report.unsupported.len()), (1, 3));
    for text in report.warnings.iter().chain(report.unsupported.iter().map(|item| &item.location)) {
        assert!(text.len() < 1000, "{} characters", text.len());
        assert!(text.contains("at byte") && text.contains("in structure \"\\\"cell\\\"") && text.ends_with("..."), "{text}");
    }
    Ok(())
}

#[test]
fn records_out_of_place_are_refused_with_their_offset() -> Result<()> {
    let with_element = |element: Vec<u8>| {
        let mut stream = header(&CONVENTIONAL_UNITS);
        stream.extend(element);
        complete(stream)
    };
    invalid(&with_element(hex("0004 0900  0006 0e02 0000")), "at byte 106, expected LAYER, found DATATYPE")?;
    invalid(&with_element(hex("0004 0c00  0006 0d02 0005  0006 0e02 0000")), "expected TEXTTYPE, found DATATYPE")?;
    invalid(&with_element(hex("0004 2d00  0006 0d02 0005  0006 1602 0000")), "expected BOXTYPE, found TEXTTYPE")?;
    invalid(&with_element(hex("0004 0c00  0006 0d02 0005  0006 1602 0000  0006 1906 6162")), "expected XY, found STRING")?;
    invalid(&with_element(hex("0004 0800  0008 2601 00000001")), "record 0x2601 needs a 2-byte payload, found 4")?;
    invalid(&with_element(hex("0004 0800  0006 2602 0001")), "ELFLAGS has the wrong payload type")?;
    invalid(&with_element(hex("0006 0800 0000")), "needs a 0-byte payload")?;
    invalid(&with_element(hex("0004 1100")), "expected an element or ENDSTR, found ENDEL")?;
    unsupported(&with_element(hex("0004 4200")), "record 0x4200 where an element or ENDSTR was required")?;
    Ok(())
}

#[test]
fn layer_numbers_use_all_sixteen_bits_without_a_sign() -> Result<()> {
    let pairs = [(0, 64), (256, 0), (32767, 32768), (65535, 65535)].map(|(layer, datatype)| GdsLayer { layer, datatype });
    let mut stream = header(&CONVENTIONAL_UNITS);
    for pair in pairs {
        append_boundary(&mut stream, pair, &RECT);
    }
    let bytes = complete(stream);
    let (mut database, library) = destination()?;
    let map = pairs.into_iter().enumerate().map(|(index, pair)| (pair, LayerId(index as u32 + 100))).collect();
    let report = read_gds(bytes.as_slice(), &mut database, library, &map)?;
    let layers: Vec<_> = layout(&database, report.cells[0])?.shapes.values().map(|shape| shape.layer.0).collect();
    assert_eq!(layers, [100, 101, 102, 103]);
    invalid(&bytes, "unmapped GDSII pair GdsLayer { layer: 0, datatype: 64 } on BOUNDARY")?;
    Ok(())
}

#[test]
fn long_names_with_punctuation_are_read_and_duplicates_refused() -> Result<()> {
    let long = [b"sky130_fd_sc_hd__dfxtp_1.v-2$$[0]<3>/x#".repeat(8), vec![0]].concat();
    let named = |names: &[&[u8]]| {
        let mut stream = library_header(&CONVENTIONAL_UNITS);
        for (index, name) in names.iter().enumerate() {
            if index > 0 {
                append_record(&mut stream, [0x07, 0x00], &[]);
            }
            begin_structure(&mut stream, name);
        }
        complete(stream)
    };
    let (mut database, library) = destination()?;
    let long = &long[..long.len() - (long.len() % 2)];
    let report = read_gds(named(&[long, b"b.c\0"]).as_slice(), &mut database, library, &BTreeMap::new())?;
    assert_eq!(database.cell(report.cells[0])?.name.as_bytes(), long);
    assert_eq!(database.cell(report.cells[1])?.name, "b.c");
    invalid(&named(&[long, b"b.c\0", long]), "duplicate structure name")?;
    Ok(())
}

const FIVE_NM: &str = "3f147ae147ae147b 3a15798ee2308c3a";
const TENTH_NM: &str = "3d68db8bac710cb3 386df37f675ef6eb";

fn units(text: &str) -> [u8; 16] {
    hex(text).try_into().unwrap()
}

#[test]
fn coarser_and_finer_database_units_scale_every_length_exactly() -> Result<()> {
    let elements = |factor: i32| {
        let scaled = |points: &[(i32, i32)]| points.iter().map(|&(x, y)| (x * factor, y * factor)).collect::<Vec<_>>();
        let mut elements = boundary(&scaled(&[(0, 0), (7, 0), (3, 5), (0, 0)]));
        elements.extend(hex("0004 0900  0006 0d02 0005  0006 0e02 0000  0006 2102 0004"));
        append_record(&mut elements, [0x0f, 0x03], &(-3 * factor).to_be_bytes());
        append_record(&mut elements, [0x30, 0x03], &(-2 * factor).to_be_bytes());
        append_record(&mut elements, [0x31, 0x03], &(4 * factor).to_be_bytes());
        append_xy(&mut elements, &scaled(&[(0, 0), (7, 1)]));
        elements.extend(hex("0004 1100  0004 0c00  0006 0d02 0005  0006 1602 0000"));
        append_xy(&mut elements, &scaled(&[(-6, 6)]));
        elements.extend(hex("0006 1906 6162  0004 1100"));
        elements
    };
    let shapes = |unit: i64| {
        let at = |x: i64, y: i64| Point { x: x * unit, y: y * unit };
        let end = PathEnd::Extended { begin: -2 * unit, end: 4 * unit };
        [
            Geometry::Polygon(Polygon { points: vec![at(0, 0), at(7, 0), at(3, 5)] }),
            Geometry::Path(Path { points: vec![at(0, 0), at(7, 1)], width: 3 * unit, end }),
            Geometry::Label { at: at(-6, 6), text: "ab".into() },
        ]
        .map(|shape| (METAL, shape))
    };
    let (coarse, report) = import_elements(&units(FIVE_NM), &elements(1))?;
    assert_eq!(coarse, shapes(5));
    assert_eq!(report.warnings, ["coordinates were converted exactly from a database unit of 5 nm"]);
    let (fine, report) = import_elements(&units(TENTH_NM), &elements(10))?;
    assert_eq!(fine, shapes(1));
    assert_eq!(report.warnings, ["coordinates were converted exactly from a database unit of 1/10 nm"]);

    // A metre as the user unit only changes how numbers are shown, but the design does not say so.
    let (shown_in_metres, report) = import_elements(&units("3944b82fa09b5a53 3944b82fa09b5a53"), &elements(1))?;
    assert_eq!(shown_in_metres, shapes(1));
    assert_eq!(report.warnings, ["the file displays lengths in a user unit other than the micrometre, which was not kept"]);

    // The largest coordinate does not overflow, although it no longer fits an export.
    let (wide, _) = import_elements(&units(FIVE_NM), &boundary(&[(i32::MIN, 0), (i32::MAX, 0), (0, 1), (i32::MIN, 0)]))?;
    assert_eq!(wide, [(METAL, polygon(&[(5 * i64::from(i32::MIN), 0), (5 * i64::from(i32::MAX), 0), (0, 5)]))]);
    Ok(())
}

#[test]
fn a_boundary_with_an_area_beyond_i128_is_refused_where_it_occurs() -> Result<()> {
    // The widest square with a database unit of one metre has twice an area of almost 2^125. Five
    // turns around it exceed i128, which no simple boundary can.
    let (low, high) = (i32::MIN, i32::MAX);
    let square = [(low, low), (high, low), (high, high), (low, high)];
    for (turns, slope) in [(1, false), (4, false), (5, false), (5, true)] {
        let mut points = square.repeat(turns);
        if slope {
            points.push((0, 5));
        }
        points.push(square[0]);
        let mut stream = header(&units("3e4189374bc6a7f0 4110000000000000"));
        append_boundary(&mut stream, METAL_PAIR, &points);
        if turns == 1 {
            read_gds(complete(stream).as_slice(), &mut destination()?.0, LibraryId(1), &mapping())?;
        } else {
            let reason = if slope {
                "BOUNDARY with sloped edges: the contour winds more than once around an area"
            } else {
                "BOUNDARY winds more than once around an area or around areas in opposite directions"
            };
            invalid(&complete(stream), &format!("at byte 118, {reason}"))?;
        }
    }
    Ok(())
}

#[test]
fn a_length_between_two_nanometres_is_refused_where_it_occurs() -> Result<()> {
    let refused = |element: Vec<u8>, text: &str| {
        let mut stream = header(&units(TENTH_NM));
        stream.extend(boundary(&[(0, 0), (70, 0), (30, 50), (0, 0)]));
        stream.extend(element);
        unsupported(&complete(stream), text)
    };
    let between = "database units of 1/10 nm, which is not a whole number of nanometres";
    // The first boundary has 56 bytes and starts at byte 102. The second one's XY follows 16 bytes.
    refused(boundary(&[(0, 0), (70, 0), (30, 55), (31, 1), (0, 0)]), &format!("at byte 174, the y coordinate of XY pair 3 is 55 {between}"))?;
    refused(path(&[([0x0f, 0x03], &[0, 0, 0, 25]), LINE]), &format!("WIDTH is 25 {between}"))?;
    refused(path(&[([0x21, 0x02], &[0, 4]), ([0x31, 0x03], &[0xff, 0xff, 0xff, 0xff]), LINE]), &format!("ENDEXTN is -1 {between}"))?;
    let array = "0004 0b00  0008 1206 4c454146  0008 1302 0002 0001  001c 1003 00000000 00000000 0000000a 00000000 00000000 0000000a";
    refused(hex(array), "an AREF pitch that is not an integer number of nanometres")?;
    refused(hex("0004 0a00  0008 1206 4c454146  000c 1003 00000001 00000000"), &format!("the x coordinate of XY pair 1 is 1 {between}"))?;
    Ok(())
}

proptest::proptest! {
    #![proptest_config(proptest::prelude::ProptestConfig::with_cases(256))]

    /// No byte stream makes the reader panic, and a refusal always leaves the design as it was.
    /// Most streams start as valid ones, so that changes reach past the header.
    #[test]
    fn damaged_streams_are_read_or_refused_atomically(
        changes in proptest::collection::vec((proptest::prelude::any::<proptest::sample::Index>(), proptest::prelude::any::<u8>()), 0..6),
        cut in proptest::option::of(proptest::prelude::any::<proptest::sample::Index>()),
    ) {
        let mut stream = header(&CONVENTIONAL_UNITS);
        append_boundary(&mut stream, METAL_PAIR, &RECT);
        stream.extend(path(&[([0x21, 0x02], &[0, 4]), ([0x0f, 0x03], &[0, 0, 0, 3]), LINE]));
        stream.extend(hex("0004 0c00  0006 0d02 0005  0006 1602 0000  0006 1701 0005  000c 1003 00000001 00000002  0006 1906 6120  0004 1100"));
        append_sref(&mut stream, b"LEAF", (4, 4));
        append_record(&mut stream, [0x07, 0x00], &[]);
        begin_structure(&mut stream, b"LEAF");
        let mut bytes = complete(stream);
        for (position, value) in changes {
            let position = position.index(bytes.len());
            bytes[position] = value;
        }
        if let Some(cut) = cut {
            bytes.truncate(cut.index(bytes.len()));
        }
        let (mut database, library) = destination()?;
        let before = database.clone();
        if let Err(refusal) = read_gds(bytes.as_slice(), &mut database, library, &mapping()) {
            proptest::prop_assert_eq!(database, before);
            proptest::prop_assert!(refusal.to_string().contains("at byte"), "{}", refusal);
        }
    }
}
