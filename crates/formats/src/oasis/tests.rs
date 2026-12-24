use std::io;

use proptest::prelude::*;
use siliconcraft_database::{ArraySpec, LibraryId, ViewId, ViewKind};
use siliconcraft_geometry::{Path, PathEnd, Point, Polygon, Rect, Rotation, Transform};

use super::*;
use crate::random_layouts::{Range, cells, check_copy, create};
use crate::{GdsLimits, GdsOptions, ImportReport, encode_gds, read_gds};

const METAL: LayerId = LayerId(14);
const PIN: LayerId = LayerId(31);

/// A cell with an empty layout, and the options to export it.
fn design(name: &str) -> Result<(Database, OasisOptions, ViewId)> {
    let mut database = Database::new()?;
    let library = database.create_library("work")?;
    let cell = database.create_cell(library, name)?;
    let view = database.add_view(cell, ViewKind::Layout)?;
    let layer_map = BTreeMap::from([(METAL, GdsLayer { layer: 5, datatype: 0 }), (PIN, GdsLayer { layer: 5, datatype: 7 })]);
    Ok((database, OasisOptions { top_cells: vec![cell], layer_map }, view))
}

fn import(bytes: &[u8], layer_map: &BTreeMap<LayerId, GdsLayer>) -> Result<(Database, LibraryId, ImportReport)> {
    let mut database = Database::new()?;
    let library = database.create_library("imported")?;
    let incoming = layer_map.iter().map(|(&native, &layer)| (layer, native)).collect();
    let report = read_oasis(bytes, &mut database, library, &incoming)?;
    Ok((database, library, report))
}

/// An array without the distances that it does not use, and with a single column as a row. `None` is a single placement.
fn placed(array: ArraySpec) -> Option<ArraySpec> {
    let none = Point { x: 0, y: 0 };
    match (array.columns, array.rows) {
        (1, 1) => None,
        (_, 1) => Some(ArraySpec { row_pitch: none, ..array }),
        (1, rows) => Some(ArraySpec { columns: rows, rows: 1, column_pitch: array.row_pitch, row_pitch: none }),
        _ => Some(array),
    }
}

fn check_round_trip(database: &Database, options: &OasisOptions) -> std::result::Result<Vec<u8>, TestCaseError> {
    let bytes = encode_oasis(database, options)?;
    let top = options.top_cells[0];
    let (imported, library, report) = import(&bytes, &options.layer_map)?;
    prop_assert!(report.unsupported.is_empty(), "{:?}", report);
    prop_assert_eq!(report.cells.len(), check_copy(database, top, &imported, library, placed)?);
    let top_cells = vec![imported.find_cell(library, &database.cell(top)?.name)?];
    let again = encode_oasis(&imported, &OasisOptions { top_cells, layer_map: options.layer_map.clone() })?;
    prop_assert!(again == bytes, "a second export has the same bytes");
    Ok(bytes)
}

fn rect(x_min: i64, y_min: i64, x_max: i64, y_max: i64) -> Geometry {
    Geometry::Rect(Rect { min: Point { x: x_min, y: y_min }, max: Point { x: x_max, y: y_max } })
}

fn points(points: &[(i64, i64)]) -> Vec<Point> {
    points.iter().map(|&(x, y)| Point { x, y }).collect()
}

fn wire(corners: &[(i64, i64)], width: i64, end: PathEnd) -> Geometry {
    Geometry::Path(Path { points: points(corners), width, end })
}

fn label(text: &str) -> Geometry {
    Geometry::Label { at: Point { x: 1, y: 2 }, text: text.into() }
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(512))]

    #[test]
    fn every_element_survives_export_and_import(
        cells in cells(&Range { most: i64::MAX, characters: b' '..=b'~', any_lattice: true }),
        suffix in "[!-~]{0,60}",
        pairs in prop::collection::btree_set((any::<u16>(), any::<u16>()), 3),
    ) {
        let (database, top) = create(cells, &suffix)?;
        let pairs = pairs.into_iter().map(|(layer, datatype)| GdsLayer { layer, datatype });
        let layer_map = pairs.zip(0..).map(|(pair, layer)| (LayerId(layer), pair)).collect();
        check_round_trip(&database, &OasisOptions { top_cells: vec![top], layer_map })?;
    }

    #[test]
    fn a_design_is_the_same_from_gdsii_and_from_oasis(
        cells in cells(&Range { most: i32::MAX.into(), characters: b' '..=b'~', any_lattice: false }),
    ) {
        let (database, top) = create(cells, "")?;
        let layer_map: BTreeMap<_, _> = (0..3u8).map(|layer| (LayerId(layer.into()), GdsLayer { layer: layer.into(), datatype: 9 })).collect();
        let options = GdsOptions {
            library_name: "RANDOM".into(),
            top_cells: vec![top],
            db_units_per_user_unit: 1000,
            layer_map: layer_map.clone(),
            limits: GdsLimits::Current,
        };
        let mut from_gds = Database::new()?;
        let library = from_gds.create_library("imported")?;
        let incoming = layer_map.iter().map(|(&native, &layer)| (layer, native)).collect();
        let gds = read_gds(encode_gds(&database, &options)?.as_slice(), &mut from_gds, library, &incoming)?;
        let top_in_gds = from_gds.find_cell(library, &database.cell(top)?.name)?;

        let bytes = encode_oasis(&database, &OasisOptions { top_cells: vec![top], layer_map: layer_map.clone() })?;
        let (from_oasis, library, oasis) = import(&bytes, &layer_map)?;
        prop_assert_eq!(gds.cells.len(), oasis.cells.len());
        prop_assert_eq!(gds.cells.len(), check_copy(&from_gds, top_in_gds, &from_oasis, library, placed)?);
    }
}

/// CRC-32 bit by bit, from its definition.
fn slow_crc32(bytes: &[u8]) -> u32 {
    let bits = bytes.iter().flat_map(|byte| (0..8).map(move |bit| u32::from(byte >> bit & 1)));
    !bits.fold(u32::MAX, |crc, bit| if (crc ^ bit) & 1 == 1 { crc >> 1 ^ 0xedb8_8320 } else { crc >> 1 })
}

#[test]
fn a_small_file_has_the_bytes_worked_out_by_hand() -> Result<()> {
    let (mut database, mut options, view) = design("A")?;
    database.insert_shape(view, METAL, rect(0, 0, 10, 20))?;
    database.insert_shape(view, METAL, rect(30, 0, 40, 20))?;
    database.insert_shape(view, METAL, wire(&[(0, 0), (50, 0)], 10, PathEnd::Round))?;
    database.insert_shape(view, PIN, label("hi"))?;
    let library = database.create_library("other")?;
    let top = database.create_cell(library, "B")?;
    let top_view = database.add_view(top, ViewKind::Layout)?;
    let transform = Transform { mirror_x: true, rotation: Rotation::R90, offset: Point { x: -1, y: 3 } };
    let array = ArraySpec { columns: 3, rows: 2, column_pitch: Point { x: 10, y: 0 }, row_pitch: Point { x: 0, y: 20 } };
    database.place_array_instance(top_view, options.top_cells[0], "array", transform, array)?;
    options.top_cells = vec![top];

    let parts: [&[u8]; 14] = [
        b"%SEMI-OASIS\r\n",
        // START: 1000 steps in a micrometre, and the offsets of the tables are at the end.
        &[1, 3, b'1', b'.', b'0', 0, 0xe8, 0x07, 1],
        &[3, 1, b'A', 3, 1, b'B'],
        // The cell with the number 0, with relative coordinates.
        &[13, 0, 16],
        &[20, 0b0110_0011, 5, 0, 10, 20],
        &[20, 0b0001_0000, 60],
        // Half the width, both ends flush, and one side of 50 to the right.
        &[22, 0b1111_0000, 5, 0b0101, 0, 1, 100, 61],
        &[27, 0b0010_0000, 5],
        &[27, 0b0001_0000, 100],
        &[19, 0b0111_1011, 0, 5, 7, 2, 4],
        &[13, 1, 16],
        // Cell 0 at (-1, 3), turned by 90 degrees and mirrored, in 3 columns and 2 rows.
        &[17, 0b1111_1011, 0, 3, 6, 1, 1, 0, 10, 20],
        &[5, 2, b'h', b'i'],
        // END: the offsets of the names of cells and of the strings.
        &[2, 1, 22, 1, 74, 0, 0, 0, 0, 0, 0, 0, 0, 0xec, 0x01],
    ];
    let mut expected = parts.concat();
    assert_eq!(expected.len(), 78 + 15);
    expected.extend([0; 236]);
    expected.push(1);
    expected.extend(slow_crc32(&expected[13..]).to_le_bytes());
    let bytes = encode_oasis(&database, &options)?;
    assert_eq!(bytes, expected);
    assert_eq!((&bytes[22..25], &bytes[74..78]), (&[3, 1, b'A'][..], &[5, 2, b'h', b'i'][..]));
    let mut written = Vec::new();
    write_oasis(&database, &options, &mut written)?;
    assert_eq!(written, bytes);
    Ok(())
}

#[test]
fn an_odd_width_halves_the_grid_of_the_file() -> Result<()> {
    let (mut database, options, view) = design("A")?;
    let far = i64::MIN;
    database.insert_shape(view, METAL, rect(far, far, i64::MAX, i64::MAX))?;
    database.insert_shape(view, METAL, wire(&[(far, 0), (5, -7)], 3, PathEnd::Extended { begin: 1, end: far }))?;
    let bytes = check_round_trip(&database, &options).unwrap();
    // 2000 steps in a micrometre.
    assert_eq!(bytes[18..21], [0, 0xd0, 0x0f]);
    let (_, _, report) = import(&bytes, &options.layer_map)?;
    assert_eq!(report.warnings, ["coordinates were converted exactly from a grid of 1/2 nm"]);
    Ok(())
}

#[test]
fn a_name_can_be_longer_than_a_record_of_gdsii() -> Result<()> {
    let (mut database, options, view) = design(&"N".repeat(70_000))?;
    database.insert_shape(view, METAL, rect(0, 0, 10, 20))?;
    check_round_trip(&database, &options).unwrap();
    Ok(())
}

/// The number of `CBLOCK` records, for files that have them only where a cell has its content.
fn is_compressed(bytes: &[u8]) -> bool {
    // After the magic, START, one name of one letter and the CELL record.
    bytes[13 + 9 + 3 + 2] == CBLOCK as u8
}

#[test]
fn a_cell_is_compressed_only_if_that_helps_and_an_import_takes_it() -> Result<()> {
    let row = |count: i64| -> Result<Vec<u8>> {
        let (mut database, options, view) = design("A")?;
        for index in 0..count {
            database.insert_shape(view, METAL, rect(20 * index, 0, 20 * index + 10, 10))?;
        }
        Ok(check_round_trip(&database, &options).unwrap())
    };
    let small = row(2)?;
    assert!(!is_compressed(&small));
    let large = row(20_000)?;
    assert!(is_compressed(&large) && large.len() < 2000, "{}", large.len());
    // An import of so many shapes takes more memory than the few bytes of a compressed file allow.
    let count = i64::try_from(HELD.base / shape_bytes(0)).unwrap() + 10_000;
    let huge = row(count)?;
    assert!(!is_compressed(&huge) && huge.len() as i64 > 3 * count, "{}", huge.len());
    Ok(())
}

#[test]
fn an_import_takes_whatever_very_regular_cells_are_made_of() -> Result<()> {
    // Each needs a few bytes and more memory than those bytes allow, once they are compressed.
    let (mut database, mut options, _) = design("A")?;
    let library = database.create_library("other")?;
    let top = database.create_cell(library, "B")?;
    let top_view = database.add_view(top, ViewKind::Layout)?;
    let count = i64::try_from(HELD.base / PLACEMENT_BYTES).unwrap() + 5000;
    for index in 0..count {
        let transform = Transform { offset: Point { x: 20 * index, y: 0 }, ..Transform::default() };
        database.place_instance(top_view, options.top_cells[0], &index.to_string(), transform)?;
    }
    options.top_cells = vec![top];
    assert!(check_round_trip(&database, &options).unwrap().len() as i64 > 3 * count, "placements");

    let (mut labels, only, only_view) = design("A")?;
    let count = i64::try_from(HELD.base / shape_bytes(0)).unwrap() + 5000;
    for index in 0..count {
        labels.insert_shape(only_view, PIN, Geometry::Label { at: Point { x: 20 * index, y: 0 }, text: "x".into() })?;
    }
    assert!(check_round_trip(&labels, &only).unwrap().len() as i64 > 3 * count, "labels");

    // Three cells that each would be fine on their own. Two of the first kind take too much memory for their shapes. Of the
    // second kind, with fewer shapes and longer numbers, only all three take too much for the bytes of their records.
    for (count, far) in [(40_000, 20), (20_000, 1 << 40)] {
        let mut database = Database::new()?;
        let library = database.create_library("work")?;
        let mut below = None;
        for name in ["A", "B", "C"] {
            let cell = database.create_cell(library, name)?;
            let view = database.add_view(cell, ViewKind::Layout)?;
            for index in 0..count {
                // A size that changes, so that each record has it.
                let (at, size) = (far * index, far / 2 + index % 2 * (far >> 20));
                database.insert_shape(view, METAL, rect(at, -at, at + size, 2 * size - at))?;
            }
            if let Some(below) = below.replace(cell) {
                database.place_instance(view, below, "one", Transform::default())?;
            }
            options.top_cells = vec![cell];
        }
        let bytes = check_round_trip(&database, &options).unwrap().len();
        let one = if far == 20 { 4 * count as usize } else { 26 * count as usize };
        assert!((one..one * 3 / 2).contains(&bytes), "all but one of the cells are compressed: {bytes} and {one}");
    }
    Ok(())
}

#[test]
fn an_import_takes_a_file_with_many_copies_of_a_long_outline() -> Result<()> {
    let sides = 200i64;
    // A staircase, whose points take more memory than the bytes of a record without them allow.
    let stairs = (0..sides).flat_map(|step| [(step, step), (step + 1, step)]).chain([(sides, sides), (-1, sides), (-1, 0)]);
    let outline = points(&stairs.collect::<Vec<_>>());
    let count = i64::try_from(HELD.base / shape_bytes(outline.len())).unwrap() + 100;
    let (mut database, options, view) = design("A")?;
    for index in 0..count {
        let moved = outline.iter().map(|point| Point { x: point.x + 1000 * index, y: point.y }).collect();
        database.insert_shape(view, METAL, Geometry::Polygon(Polygon { points: moved }))?;
        let moved = outline.iter().map(|point| Point { x: point.x, y: point.y + 1000 * index }).collect();
        database.insert_shape(view, PIN, Geometry::Path(Path { points: moved, width: 2, end: PathEnd::Flush }))?;
    }
    let bytes = check_round_trip(&database, &options).unwrap();
    // Most records leave the points out, and the last ones cannot.
    let all = 2 * count as usize * outline.len();
    assert!(!is_compressed(&bytes) && (all / 20..all / 2).contains(&bytes.len()), "{} of {all}", bytes.len());
    Ok(())
}

#[test]
fn what_the_format_cannot_hold_is_refused() -> Result<()> {
    let refused = |database: &Database, options: &OasisOptions, expected: &str| {
        let refusal = encode_oasis(database, options).unwrap_err();
        let (Refusal::Invalid { reason, .. } | Refusal::Unsupported { reason, .. }) = &refusal else {
            panic!("{refusal:?}");
        };
        assert!(reason.contains(expected), "{reason:?} does not have {expected:?}");
    };
    let (mut database, options, view) = design("A")?;
    let twice = OasisOptions { top_cells: options.top_cells.repeat(2), ..options.clone() };
    refused(&database, &twice, "2 top cells, expected exactly one");
    let with = |geometry: Geometry, expected: &str| -> Result<()> {
        let (mut database, options, view) = design("A")?;
        database.insert_shape(view, METAL, geometry)?;
        refused(&database, &options, expected);
        Ok(())
    };
    with(label("a\nb"), "a label that is not printable ASCII text")?;
    with(label("\u{b5}m"), "a label that is not printable ASCII text")?;
    let bow = points(&[(0, 0), (10, 10), (10, 0), (0, 10)]);
    with(Geometry::Polygon(Polygon { points: bow }), "a degenerate or non-simple polygon")?;
    for name in ["two words", "\u{c4}"] {
        let (database, options, _) = design(name)?;
        refused(&database, &options, "must have printable ASCII characters and no spaces");
    }
    database.insert_shape(view, LayerId(99), rect(0, 0, 1, 1))?;
    refused(&database, &options, "uses unmapped layer LayerId(99)");
    let (mut database, mut options, view) = design("A")?;
    options.layer_map.insert(PIN, GdsLayer { layer: 5, datatype: 0 });
    database.insert_shape(view, METAL, rect(0, 0, 1, 1))?;
    database.insert_shape(view, PIN, rect(0, 0, 1, 1))?;
    refused(&database, &options, "both map to");
    let library = database.create_library("other")?;
    let same = database.create_cell(library, "A")?;
    let same_view = database.add_view(same, ViewKind::Layout)?;
    database.place_instance(same_view, options.top_cells[0], "one", Transform::default())?;
    refused(&database, &OasisOptions { top_cells: vec![same], ..options }, "reachable cells share the OASIS cell name \"A\"");
    Ok(())
}

struct Full;

impl Write for Full {
    fn write(&mut self, _: &[u8]) -> io::Result<usize> {
        Err(io::Error::other("the disk is full"))
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

#[test]
fn a_failing_output_is_reported() -> Result<()> {
    let (database, options, _) = design("A")?;
    let refusal = write_oasis(&database, &options, Full).unwrap_err();
    assert!(matches!(&refusal, Refusal::Io { reason, .. } if reason.contains("the disk is full")), "{refusal:?}");
    Ok(())
}
