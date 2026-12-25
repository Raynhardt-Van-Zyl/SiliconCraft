use std::io;

use siliconcraft_database::{ArraySpec, CellView};
use siliconcraft_geometry::{Path, PathEnd, Polygon, Rect, Rotation, Transform};

use super::*;
use crate::UnsupportedRecord;

mod damage;
mod shapes;

const METAL: LayerId = LayerId(14);
const PIN: LayerId = LayerId(31);

/// Layer 5 with the datatypes 0 and 7.
fn mapping() -> BTreeMap<GdsLayer, LayerId> {
    BTreeMap::from([(GdsLayer { layer: 5, datatype: 0 }, METAL), (GdsLayer { layer: 5, datatype: 7 }, PIN)])
}

// The bytes in these tests are written from the draft and not with the encoder of the export.

/// The magic bytes and a START record with a unit. The offsets of the name tables are in it, and there are none.
fn start(unit: &[u8]) -> Vec<u8> {
    [&b"%SEMI-OASIS\r\n\x01\x031.0"[..], unit, &[0], &[0; 12]].concat()
}

/// The whole number 1000: one step is a nanometre.
const NANOMETRE: &[u8] = &[0, 0xe8, 0x07];

/// An END record of 256 bytes without a check: the number, a string with its length in two bytes, and the scheme.
fn end() -> Vec<u8> {
    [&[2, 0xfc, 0x01][..], &[0; 252], &[0]].concat()
}

fn file(records: &[u8]) -> Vec<u8> {
    [&start(NANOMETRE), records, &end()].concat()
}

/// The cell A with these records.
fn cell(records: &[u8]) -> Vec<u8> {
    file(&[&[14, 1, b'A'], records].concat())
}

/// Where the records of a cell from [`cell`] start: after the magic, START and CELL.
const CONTENT: usize = 13 + 5 + 3 + 13 + 3;

fn destination() -> Result<(Database, LibraryId)> {
    let mut database = Database::new()?;
    let library = database.create_library("destination")?;
    database.create_cell(library, "existing")?;
    Ok((database, library))
}

fn import(bytes: &[u8]) -> Result<(Database, ImportReport)> {
    let (mut database, library) = destination()?;
    let report = read_oasis(bytes, &mut database, library, &mapping())?;
    Ok((database, report))
}

fn layout(database: &Database, cell: CellId) -> Result<&CellView> {
    database.view(database.find_view(cell, ViewKind::Layout)?.unwrap())
}

/// The shapes of the first cell, and the report.
fn shapes(bytes: &[u8]) -> Result<(Vec<(LayerId, Geometry)>, ImportReport)> {
    let (database, report) = import(bytes)?;
    let shapes = layout(&database, report.cells[0])?.shapes.values().map(|shape| (shape.layer, shape.geometry.clone())).collect();
    Ok((shapes, report))
}

/// Check that a file is refused with this in the reason, and that the database stays as it was.
fn refused(bytes: &[u8], expected: &str) -> Result<Refusal> {
    let (mut database, library) = destination()?;
    let before = database.clone();
    let refusal = read_oasis(bytes, &mut database, library, &mapping()).unwrap_err();
    assert_eq!(database, before);
    let (Refusal::Invalid { reason, .. } | Refusal::Unsupported { reason, .. } | Refusal::Io { reason, .. }) = &refusal else {
        panic!("{refusal:?}");
    };
    assert!(reason.contains(expected), "{reason:?} does not have {expected:?}");
    assert!(reason.contains("at byte "), "{reason}");
    Ok(refusal)
}

fn rect(x_min: i64, y_min: i64, x_max: i64, y_max: i64) -> Geometry {
    Geometry::Rect(Rect { min: Point { x: x_min, y: y_min }, max: Point { x: x_max, y: y_max } })
}

fn points(points: &[(i64, i64)]) -> Vec<Point> {
    points.iter().map(|&(x, y)| Point { x, y }).collect()
}

fn polygon(corners: &[(i64, i64)]) -> Geometry {
    Geometry::Polygon(Polygon { points: points(corners) })
}

fn wire(corners: &[(i64, i64)], width: i64, end: PathEnd) -> Geometry {
    Geometry::Path(Path { points: points(corners), width, end })
}

fn label(x: i64, y: i64, text: &str) -> Geometry {
    Geometry::Label { at: Point { x, y }, text: text.into() }
}

fn not_kept(record: &str, count: u64, location: &str) -> UnsupportedRecord {
    UnsupportedRecord { format: "OASIS", record: record.into(), count, location: location.into(), preserved: false }
}

/// A CBLOCK whose data is one stored DEFLATE block: a 1, the length and its complement, and the bytes themselves.
fn stored(bytes: &[u8]) -> Vec<u8> {
    let length = u16::try_from(bytes.len()).unwrap();
    let mut block = vec![34, 0];
    for count in [length, length + 5] {
        block.extend([count as u8 | 0x80, (count >> 7) as u8 | 0x80, (count >> 14) as u8]);
    }
    block.push(1);
    block.extend(length.to_le_bytes());
    block.extend((!length).to_le_bytes());
    block.extend(bytes);
    block
}

/// A rectangle on METAL from (0, 0) to (10, 20), with every field.
const RECTANGLE: [u8; 8] = [20, 0b0111_1011, 5, 0, 10, 20, 0, 0];

#[test]
fn reads_a_file_from_bytes_laid_out_as_in_the_draft() -> Result<()> {
    let (found, report) = shapes(&cell(&RECTANGLE))?;
    assert_eq!(found, [(METAL, rect(0, 0, 10, 20))]);
    assert_eq!((report.cells.len(), report.warnings.len(), report.unsupported.len()), (1, 0, 0));
    Ok(())
}

#[test]
fn a_file_has_to_begin_and_end_as_the_draft_says() -> Result<()> {
    let good = cell(&RECTANGLE);
    refused(b"", "at byte 0, the file: it does not begin")?;
    refused(b"%SEMI-OASIS\n\n\x01", "does not begin")?;
    refused(b"%SEMI-OASIS\r\n", "at byte 13, the next record: the file ends")?;
    refused(b"%SEMI-OASIS\r\n\x02", "the first record must be START")?;
    refused(b"%SEMI-OASIS\r\n\x01\x031.1\x00\x01\x01", "version \"1.1\"")?;
    refused(&[&good[..13 + 5 + 3], &[2]].concat(), "the offset flag 2")?;
    refused(&[&start(NANOMETRE)[..], &start(NANOMETRE)[13..]].concat(), "START: a second one")?;
    refused(&[&good[..], &[0]].concat(), "END: the file goes on after it")?;
    refused(&good[..good.len() - 256], "the next record: the file ends")?;
    for cut in 13..good.len() {
        refused(&good[..cut], "the file ends")?;
    }
    refused(&file(&[]), "a file without a cell")?;
    refused(&file(&RECTANGLE), "at byte 34, RECTANGLE: it is not in a cell")?;
    refused(&cell(&[35]), "record number 35 is not defined")?;
    // One byte less or more in the string.
    let short = [&good[..good.len() - 256], &[2, 0xfb, 0x01], &[0; 252]].concat();
    refused(&short, "it has 255 bytes instead of 256")?;
    let long = [&good[..good.len() - 256], &[2, 0xfd, 0x01], &[0; 254]].concat();
    refused(&long, "it has 257 bytes instead of 256")?;
    Ok(())
}

#[test]
fn the_offsets_of_the_name_tables_can_be_at_either_end() -> Result<()> {
    // They say where the tables are, which this does not use, and whether a table has all names.
    let mut bytes = [&b"%SEMI-OASIS\r\n\x01\x031.0"[..], NANOMETRE, &[1, 14, 1, b'A'], &RECTANGLE].concat();
    bytes.extend([2, 1, 99, 0, 98, 0, 0, 1, 0x80, 1, 0, 0, 0, 0]);
    // The number, 13 bytes of offsets, a length of two bytes and the scheme are 17 bytes.
    bytes.extend([239, 1]);
    bytes.extend([0; 239 + 1]);
    assert_eq!(shapes(&bytes)?.0.len(), 1);
    let mut wrong = bytes.clone();
    wrong[bytes.len() - 255] = 2;
    refused(&wrong, "END: the flag 2 of a table offset")?;
    Ok(())
}

/// The file with a check in its END record.
fn checked(records: &[u8], scheme: u8, value: impl Fn(&[u8]) -> u32) -> Vec<u8> {
    let mut bytes = [&start(NANOMETRE), &[14, 1, b'A'][..], records, &[2, 0xf8, 0x01], &[0; 248], &[scheme]].concat();
    let value = value(&bytes[13..]);
    bytes.extend(value.to_le_bytes());
    bytes
}

/// CRC-32 bit by bit, from its definition.
fn slow_crc32(bytes: &[u8]) -> u32 {
    let bits = bytes.iter().flat_map(|byte| (0..8).map(move |bit| u32::from(byte >> bit & 1)));
    !bits.fold(u32::MAX, |crc, bit| if (crc ^ bit) & 1 == 1 { crc >> 1 ^ 0xedb8_8320 } else { crc >> 1 })
}

#[test]
fn the_check_at_the_end_has_to_be_right() -> Result<()> {
    // More than one buffer of the reader.
    let records = [&RECTANGLE[..], &vec![0; 200_000]].concat();
    let sum = |bytes: &[u8]| bytes.iter().map(|&byte| u32::from(byte)).sum::<u32>();
    for (scheme, value, name) in [(1, slow_crc32 as fn(&[u8]) -> u32, "CRC-32"), (2, sum, "checksum")] {
        let good = checked(&records, scheme, value);
        assert_eq!(shapes(&good)?.0.len(), 1, "{name}");
        for place in [good.len() - 1, good.len() - 100, CONTENT + RECTANGLE.len() - 3] {
            let mut bad = good.clone();
            bad[place] ^= 1;
            refused(&bad, &format!("END: the {name} is not that of the file"))?;
        }
    }
    refused(&checked(&RECTANGLE, 3, slow_crc32), "the undefined validation scheme 3")?;
    Ok(())
}

#[test]
fn every_kind_of_number_can_be_the_unit() -> Result<()> {
    // A rectangle of 20 by 40 steps.
    let records = [14, 1, b'A', 20, 0b0111_1011, 5, 0, 20, 40, 0, 0];
    let read = |unit: &[u8]| shapes(&[&start(unit), &records[..], &end()].concat());
    let float = |value: f32| [&[6][..], &value.to_le_bytes()].concat();
    let double = |value: f64| [&[7][..], &value.to_le_bytes()].concat();
    let cases: [(Vec<u8>, (i64, i64), &str); 10] = [
        (vec![0, 200, 1], (100, 200), "5 nm"),
        (vec![0, 0xd0, 0x0f], (10, 20), "1/2 nm"),
        (vec![2, 2], (40_000, 80_000), "2000 nm"),
        (vec![4, 5, 2], (8000, 16_000), "400 nm"),
        (vec![4, 0xd0, 0x0f, 4], (40, 80), "2 nm"),
        (float(1000.0), (20, 40), ""),
        (float(0.5), (40_000, 80_000), "2000 nm"),
        (double(10_000.0), (2, 4), "1/10 nm"),
        (double(1e-6), (20_000_000_000, 40_000_000_000), "1000000000 nm"),
        // Rounded, as every float of this value is.
        (double(1.0 / 3.0), (60_000, 120_000), "3000 nm"),
    ];
    for (unit, (width, height), grid) in cases {
        let (found, report) = read(&unit)?;
        assert_eq!(found, [(METAL, rect(0, 0, width, height))], "{unit:?}");
        let warnings: Vec<String> =
            [grid].iter().filter(|grid| !grid.is_empty()).map(|grid| format!("coordinates were converted exactly from a grid of {grid}")).collect();
        assert_eq!(report.warnings, warnings);
    }
    let refuse = |unit: &[u8], text: &str| refused(&[&start(unit), &records[..], &end()].concat(), text);
    for unit in [vec![0, 0], vec![1, 5], vec![3, 5], vec![5, 1, 2], double(0.0), double(-1.0), double(f64::NAN), float(f32::INFINITY)] {
        refuse(&unit, "at byte 13, START: the unit must be a positive number")?;
    }
    refuse(&[2, 0], "the denominator 0")?;
    refuse(&[4, 1, 0], "the denominator 0")?;
    refuse(&[8, 1], "the undefined type 8")?;
    // Steps of 2.5 nm, 0.4 nm, a third and more than a metre.
    for unit in [vec![0, 0x90, 3], vec![0, 0xc4, 0x13], vec![0, 3], double(1e-7), double(5e-324), double(f64::MAX), double(1000.0 * (1.0 + 1e-9))] {
        refuse(&unit, "START: a unit of ")?;
    }
    // Single precision is too coarse for a number that it has to round.
    refuse(&float(0.001), "START: a unit of ")?;
    Ok(())
}

#[test]
fn a_coordinate_between_two_nanometres_is_refused_where_it_occurs() -> Result<()> {
    let tenth = [&start(&[0, 0x90, 0x4e])[..], &[14, 1, b'A', 20, 0b0111_1011, 5, 0, 10, 20, 20, 11], &end()].concat();
    refused(&tenth, "in cell \"A\", RECTANGLE: a y coordinate of -5 grid steps of 1/10 nm, which is not a whole number of nanometres")?;
    Ok(())
}

#[test]
fn names_can_have_numbers_and_come_after_their_use() -> Result<()> {
    let names = |database: &Database, report: &ImportReport| -> Result<Vec<String>> {
        report.cells.iter().map(|&cell| Ok(database.cell(cell)?.name.clone())).collect()
    };
    let text = [19, 0b0111_1011, 1, 5, 7, 2, 4];
    // Without numbers they count from 0, and with them they can have any order.
    let implicit = [3, 1, b'X', 3, 2, b'Y', b'Y', 5, 1, b'p', 5, 3, b'q', b' ', b'q'];
    let explicit = [4, 2, b'Y', b'Y', 1, 4, 1, b'X', 0, 6, 3, b'q', b' ', b'q', 1, 6, 1, b'p', 0];
    let cells = [&[13, 1][..], &text, &[13, 0, 17, 0b1100_0000, 1]].concat();
    for table in [&implicit[..], &explicit] {
        for records in [[table, &cells].concat(), [&cells, table].concat()] {
            let (database, report) = import(&file(&records))?;
            assert_eq!(names(&database, &report)?, ["YY", "X"]);
            let first = layout(&database, report.cells[0])?;
            assert_eq!(first.shapes.values().map(|shape| (shape.layer, shape.geometry.clone())).collect::<Vec<_>>(), [(PIN, label(1, 2, "q q"))]);
            let instances: Vec<_> =
                layout(&database, report.cells[1])?.instances.values().map(|placed| (placed.master, placed.name.as_str())).collect();
            assert_eq!(instances, [(report.cells[0], "reference_1")]);
            // The string p has no use.
            let place = 34 + records.windows(2).position(|pair| pair == [1, b'p']).unwrap() - 1;
            assert_eq!(report.unsupported, [not_kept("TEXTSTRING without a TEXT", 1, &format!("at byte {place}"))]);
        }
    }
    // A name of a cell that is not here is only reported.
    let (_, report) = import(&file(&[&[3, 1, b'Z', 14, 1, b'A'][..], &RECTANGLE].concat()))?;
    assert_eq!(report.unsupported, [not_kept("CELLNAME without a CELL", 1, "at byte 34 in cell \"Z\"")]);
    Ok(())
}

#[test]
fn names_that_contradict_each_other_are_refused() -> Result<()> {
    refused(&file(&[3, 1, b'A', 4, 1, b'B', 1]), "at byte 37, CELLNAME: some records of this kind have a number and others do not")?;
    refused(&file(&[3, 1, b'A', 3, 1, b'A']), "CELLNAME: \"A\" has the numbers 0 and 1")?;
    refused(&file(&[4, 1, b'A', 5, 4, 1, b'B', 5]), "the number 5 stands for \"A\" and \"B\"")?;
    refused(&file(&[6, 1, b'a', 5, 6, 1, b'b', 5]), "TEXTSTRING: the number 5 stands for")?;
    refused(&file(&[14, 1, b'A', 14, 1, b'A']), "at byte 37, CELL: a cell named \"A\" already exists")?;
    refused(&file(&[3, 1, b'A', 14, 1, b'A', 13, 0]), "CELL: a cell named \"A\" already exists")?;
    refused(&file(&[&[14, 8][..], b"existing"].concat()), "CELL: a cell named \"existing\" already exists")?;
    refused(&file(&[13, 3]), "CELL: no CELLNAME has its number")?;
    refused(&file(&[14, 0]), "a cell name must have printable ASCII characters and no spaces")?;
    refused(&file(&[14, 1, b' ']), "a cell name must have")?;
    refused(&file(&[3, 1, 0xe9]), "a cell name must have")?;
    refused(&file(&[5, 1, b'\n']), "a text string must have printable ASCII characters")?;
    refused(&cell(&[19, 0b0111_1011, 4, 5, 7, 2, 4]), "at byte 37 in cell \"A\", TEXT: no TEXTSTRING has the number of its text")?;
    refused(&file(&[13, 7, 20, 0]), "at byte 36 in the cell with the number 7, RECTANGLE: it leaves out the layer")?;
    // The same record twice says nothing new.
    import(&file(&[4, 1, b'A', 5, 4, 1, b'A', 5, 13, 5]))?;
    Ok(())
}

fn placements(records: &[u8]) -> Result<Vec<(String, Transform, Option<ArraySpec>)>> {
    let (database, report) = import(&file(&[&[14, 1, b'B', 14, 1, b'A'][..], records].concat()))?;
    let view = layout(&database, report.cells[1])?;
    Ok(view.instances.values().map(|placed| (placed.name.clone(), placed.transform, placed.array)).collect())
}

fn moved(x: i64, y: i64) -> Transform {
    Transform { offset: Point { x, y }, ..Transform::default() }
}

#[test]
fn placements_have_their_mirror_turn_and_place() -> Result<()> {
    let turns = [Rotation::R0, Rotation::R90, Rotation::R180, Rotation::R270];
    for (quarter, rotation) in (0u8..).zip(turns) {
        for mirror in [0, 1] {
            let expected = Transform { mirror_x: mirror == 1, rotation, offset: Point { x: 5, y: -6 } };
            let compact = [17, 0b1011_0000 | quarter << 1 | mirror, 1, b'B', 10, 13];
            assert_eq!(placements(&compact)?, [("reference_1".to_owned(), expected, None)]);
            // The other form: a magnification of 1 and an angle in degrees, each as a real of some kind.
            let degrees = 90 * u16::from(quarter);
            let one_as_a_float = [6, 0, 0, 0x80, 0x3f];
            let reals = [
                (&[0, 1][..], vec![0, degrees as u8 | 0x80, (degrees >> 7) as u8]),
                (&[4, 7, 7], [&[7][..], &(f64::from(degrees) - 720.0).to_le_bytes()].concat()),
                (&one_as_a_float, [&[6][..], &(f32::from(degrees) + 360.0).to_le_bytes()].concat()),
            ];
            for (magnification, angle) in reals {
                let full = [&[18, 0b1011_0110 | mirror, 1, b'B'][..], magnification, &angle, &[10, 13]].concat();
                assert_eq!(placements(&full)?, [("reference_1".to_owned(), expected, None)], "{angle:?}");
            }
        }
    }
    // Neither is needed. Negative angles turn the other way: -450 is -90.
    assert_eq!(placements(&[18, 0b1000_0000, 1, b'B'])?[0].1, moved(0, 0));
    assert_eq!(placements(&[18, 0b1000_0010, 1, b'B', 1, 0xc2, 3])?[0].1.rotation, Rotation::R270);
    assert_eq!(placements(&[18, 0b1000_0010, 1, b'B', 5, 0x84, 7, 2])?[0].1.rotation, Rotation::R270);
    let refuse = |fields: &[u8], text: &str| refused(&file(&[&[14, 1, b'B', 14, 1, b'A', 18][..], fields].concat()), text);
    refuse(&[0b1000_0100, 1, b'B', 0, 2], "in cell \"A\", PLACEMENT: a magnification of 2,")?;
    refuse(&[0b1000_0100, 1, b'B', 2, 2], "a magnification of 1/2,")?;
    refuse(&[0b1000_0100, 1, b'B', 0, 0], "a magnification that is not positive")?;
    refuse(&[0b1000_0100, 1, b'B', 1, 1], "a magnification that is not positive")?;
    refuse(&[&[0b1000_0100, 1, b'B', 7][..], &f64::NAN.to_le_bytes()].concat(), "a magnification that is not a positive number")?;
    refuse(&[&[0b1000_0100, 1, b'B', 7][..], &(1.0 + f64::EPSILON).to_le_bytes()].concat(), "a magnification of 1.0000000000000002,")?;
    refuse(&[0b1000_0010, 1, b'B', 0, 45], "an angle of 45 degrees")?;
    refuse(&[0b1000_0010, 1, b'B', 5, 1, 2], "an angle of -1/2 degrees")?;
    refuse(&[&[0b1000_0010, 1, b'B', 7][..], &89.999_999_999_f64.to_le_bytes()].concat(), "an angle of 89.999999999 degrees")?;
    refuse(&[&[0b1000_0010, 1, b'B', 7][..], &f64::INFINITY.to_le_bytes()].concat(), "an angle that is not a number")?;
    Ok(())
}

#[test]
fn placements_leave_out_what_stays_the_same() -> Result<()> {
    let named = [17, 0b1011_0000, 1, b'B', 10, 20];
    let found = |records: &[u8]| -> Result<Vec<Point>> { Ok(placements(records)?.iter().map(|placed| placed.1.offset).collect()) };
    // The cell, x and y each stay. Positions of placements, texts and shapes are apart.
    let absolute = [&named[..], &[17, 0b0010_0000, 2], &RECTANGLE, &[17, 0b0001_0000, 2, 17, 0]].concat();
    assert_eq!(found(&absolute)?, points(&[(5, 10), (1, 10), (1, 1), (1, 1)]));
    let relative = [&[16][..], &named, &[17, 0b0010_0000, 2, 17, 0b0001_0000, 3, 17, 0, 15, 17, 0b0010_0000, 2]].concat();
    assert_eq!(found(&relative)?, points(&[(5, 10), (6, 10), (6, 9), (6, 9), (1, 9)]));
    refused(&cell(&[17, 0b0011_0000, 2, 2]), "PLACEMENT: it leaves out the cell, which no record before it in the cell has")?;
    // Every cell starts afresh, at (0, 0) with absolute coordinates.
    let two = [&[14, 1, b'B', 14, 1, b'C', 16][..], &named, &[14, 1, b'A', 17, 0]].concat();
    refused(&file(&two), "in cell \"A\", PLACEMENT: it leaves out the cell")?;
    let two = [&[14, 1, b'B', 14, 1, b'C', 16][..], &named, &[14, 1, b'A', 17, 0b1010_0000, 1, b'B', 2, 17, 0b0010_0000, 2]].concat();
    let (database, report) = import(&file(&two))?;
    let offsets: Vec<_> = layout(&database, report.cells[2])?.instances.values().map(|placed| placed.transform.offset).collect();
    assert_eq!(offsets, points(&[(1, 0), (1, 0)]));
    Ok(())
}

#[test]
fn even_repetitions_become_arrays_and_others_copies() -> Result<()> {
    let array = |columns, rows, column: (i64, i64), row: (i64, i64)| ArraySpec {
        columns,
        rows,
        column_pitch: Point { x: column.0, y: column.1 },
        row_pitch: Point { x: row.0, y: row.1 },
    };
    let place = |repetition: &[u8]| placements(&[&[17, 0b1011_1000, 1, b'B', 10, 20][..], repetition].concat());
    let cases: [(&[u8], ArraySpec); 6] = [
        (&[1, 1, 0, 10, 20], array(3, 2, (10, 0), (0, 20))),
        (&[2, 1, 10], array(3, 1, (10, 0), (0, 0))),
        (&[3, 1, 20], array(1, 3, (0, 0), (0, 20))),
        (&[8, 0, 1, 17, 2, 7, 6], array(2, 3, (4, 1), (-1, 3))),
        (&[9, 1, 17, 3], array(3, 1, (4, -1), (0, 0))),
        (&[4, 1, 10, 10], array(3, 1, (10, 0), (0, 0))),
    ];
    for (repetition, expected) in cases {
        assert_eq!(place(repetition)?, [("reference_1".to_owned(), moved(5, 10), Some(expected))], "{repetition:?}");
    }
    type Offsets = [(i64, i64); 3];
    let uneven: [(&[u8], Offsets); 6] = [
        (&[4, 1, 10, 15], [(5, 10), (15, 10), (30, 10)]),
        (&[5, 1, 5, 2, 3], [(5, 10), (15, 10), (30, 10)]),
        (&[6, 1, 10, 15], [(5, 10), (5, 20), (5, 35)]),
        (&[7, 1, 5, 2, 3], [(5, 10), (5, 20), (5, 35)]),
        (&[10, 1, 17, 3, 32], [(5, 10), (9, 9), (11, 9)]),
        (&[11, 1, 10, 17, 3, 32], [(5, 10), (45, 0), (65, 0)]),
    ];
    for (repetition, expected) in uneven {
        let found = place(repetition)?;
        assert_eq!(found.iter().map(|placed| placed.1.offset).collect::<Vec<_>>(), points(&expected), "{repetition:?}");
        assert_eq!(found.iter().map(|placed| placed.0.as_str()).collect::<Vec<_>>(), ["reference_1", "reference_2", "reference_3"]);
    }
    // Type 0 is the last repetition again, whatever had it.
    let again = [&[20, 0b0111_1111, 5, 0, 10, 20, 0, 0, 2, 1, 10][..], &[17, 0b1000_1000, 1, b'B', 0]].concat();
    assert_eq!(placements(&again)?[0].2, Some(array(3, 1, (10, 0), (0, 0))));
    refused(&cell(&[17, 0b1000_1000, 1, b'B', 0]), "it leaves out the repetition, which no record before it in the cell has")?;

    let far = [0xfe, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 1];
    let row = [&[17, 0b1010_1000, 1, b'B'][..], &far, &[2, 0, 1]].concat();
    refused(&cell(&row), "a copy that does not fit in the 64-bit range")?;
    // Steps right and left by the largest coordinate. The far corner is where the array begins, but another one is not.
    let right = [0xf0, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0x0f];
    let left = [0xf4, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0x0f];
    for (column, row) in [(right, left), (left, right)] {
        let square = [&[17, 0b1010_1000, 1, b'B', 10, 8, 0, 0][..], &column, &row].concat();
        refused(&cell(&square), "a copy that does not fit in the 64-bit range")?;
    }
    let count = [17, 0b1000_1000, 1, b'B', 2, 0xfe, 0xff, 0xff, 0xff, 0x0f, 0];
    refused(&cell(&count), "an array of 4294967296 by 1 placements")?;
    Ok(())
}

#[test]
fn placements_need_a_cell_in_the_file_and_no_cycle() -> Result<()> {
    refused(&cell(&[17, 0b1000_0000, 1, b'Z']), "at byte 37 in cell \"A\", PLACEMENT: the cell \"Z\", which is not in the file")?;
    refused(&cell(&[17, 0b1100_0000, 9]), "PLACEMENT: no CELLNAME has the number of its cell")?;
    refused(&cell(&[17, 0b1000_0000, 1, b'A']), "at byte 37 in cell \"A\", PLACEMENT: placing")?;
    refused(&cell(&[17, 0b1000_0000, 1, b'B', 14, 1, b'B', 17, 0b1000_0000, 1, b'A']), "cyclic")?;
    Ok(())
}

#[test]
fn what_has_no_place_in_a_design_is_counted() -> Result<()> {
    // A property with every kind of value: the reals, both integers, three strings and three numbers of strings.
    let values = [
        &[0, 1, 1, 1, 2, 3, 3, 3, 4, 1, 2, 5, 1, 2, 6, 0, 0, 0, 0, 7, 0, 0, 0, 0, 0, 0, 0, 0][..],
        &[8, 9, 9, 9, 10, 1, b'a', 11, 2, 0, 255, 12, 1, b'n', 13, 0, 14, 0, 15, 0],
    ]
    .concat();
    let all = [&[28, 0b1111_0100, 1, b'P', 16][..], &values].concat();
    let records = [
        &[28, 0b0001_0110, 0, 8, 1][..],
        &[7, 1, b'P', 9, 1, b's', 11, 2, b'M', b'1', 0, 1, 5, 12, 2, b'M', b'2', 2, 6, 4, 1, 3, 11, 1, b'L', 3, 7, 3, 8],
        &[30, 4, 2, 0, 255, 14, 1, b'A'],
        &all,
        &RECTANGLE,
        &all,
        &[29, 0, 28, 0b0000_1000, 32, 3, 2, 0, 255, 28, 0b0010_0000, 8, 1, 8, 2],
    ]
    .concat();
    let (found, report) = shapes(&file(&records))?;
    assert_eq!(found.len(), 1);
    let place = |bytes: &[u8]| 34 + records.windows(bytes.len()).position(|window| window == bytes).unwrap();
    let expected = [
        not_kept("PROPERTY on START", 1, "at byte 34"),
        not_kept("PROPNAME", 1, "at byte 39"),
        not_kept("PROPSTRING", 1, "at byte 42"),
        not_kept("LAYERNAME", 3, "at byte 45"),
        not_kept("XNAME", 1, &format!("at byte {}", place(&[30, 4]))),
        not_kept("PROPERTY on CELL", 1, &format!("at byte {} in cell \"A\"", place(&all))),
        not_kept("PROPERTY on RECTANGLE", 3, &format!("at byte {} in cell \"A\"", place(&RECTANGLE) + 8)),
        not_kept("XELEMENT", 1, &format!("at byte {} in cell \"A\"", place(&[32, 3]))),
        not_kept("PROPERTY on XELEMENT", 1, &format!("at byte {} in cell \"A\"", place(&[28, 0b0010_0000]))),
    ];
    assert_eq!(report.unsupported, expected);
    // The forms of the names with a number.
    let numbered = [&[8, 1, b'P', 3, 10, 1, b's', 4, 31, 0, 1, b'x', 9, 14, 1, b'A'][..], &RECTANGLE].concat();
    assert_eq!(shapes(&file(&numbered))?.1.unsupported.len(), 3);
    Ok(())
}

#[test]
fn records_with_a_wrong_form_are_refused_even_if_they_are_not_kept() -> Result<()> {
    refused(&cell(&[28, 0b0001_0100, 1, b'P', 16, 0]), "PROPERTY: a value of the undefined type 16")?;
    refused(&cell(&[28, 0b0001_1100, 1, b'P']), "and also a number of its own")?;
    refused(&cell(&[28, 0b0000_0000]), "it leaves out a name or values")?;
    refused(&cell(&[28, 0b0000_1100, 1, b'P']), "it leaves out a name or values")?;
    refused(&cell(&[29]), "it leaves out a name or values")?;
    // A name between two properties makes the second one start afresh.
    let property = [28, 0b0001_0100, 1, b'P', 8, 1];
    assert_eq!(shapes(&cell(&[&property[..], &[29]].concat()))?.1.unsupported.len(), 1);
    refused(&cell(&[&property[..], &[7, 1, b'Q', 29]].concat()), "PROPERTY: it leaves out a name or values")?;
    refused(&file(&[11, 1, b'M', 5]), "LAYERNAME: an interval of the undefined type 5")?;
    refused(&cell(&[33, 0, 1, 0]), "XGEOMETRY: a shape whose meaning only the program knows")?;
    // The claim of a string is not believed.
    refused(&cell(&[32, 0, 0xff, 0xff, 0xff, 0xff, 0xff, 0x7f, 1]), "XELEMENT: the file ends")?;
    Ok(())
}

#[test]
fn compressed_records_are_read_like_others() -> Result<()> {
    let second = [20, 0b0001_0000, 60];
    let plain = [&RECTANGLE[..], &second].concat();
    let expected = shapes(&cell(&plain))?.0;
    assert_eq!(expected.len(), 2);
    let deflated = |bytes: &[u8]| {
        let data = miniz_oxide::deflate::compress_to_vec(bytes, 9);
        [&[34, 0, bytes.len() as u8, data.len() as u8][..], &data].concat()
    };
    for records in [
        stored(&plain),
        deflated(&plain),
        [stored(&RECTANGLE), stored(&[]), deflated(&second)].concat(),
        [&RECTANGLE[..], &deflated(&second)].concat(),
    ] {
        assert_eq!(shapes(&cell(&records))?.0, expected);
    }
    // Names can be in one, and a place in it is told from one in the file.
    let names = [&stored(&[3, 1, b'A'])[..], &[13, 0], &stored(&[0, 0, 20, 0b1000_0000])].concat();
    let block = 34 + stored(&[3, 1, b'A']).len() + 2;
    refused(&file(&names), &format!("at byte 2 of the data in the CBLOCK at byte {block} in cell \"A\", RECTANGLE: it leaves out the layer"))?;
    Ok(())
}

#[test]
fn compressed_records_that_break_a_rule_are_refused() -> Result<()> {
    refused(&cell(&stored(&[14, 1, b'B'])), "CELL: it must not be in a CBLOCK")?;
    refused(&cell(&stored(&stored(&[0]))), "CBLOCK: it must not be in a CBLOCK")?;
    refused(&cell(&stored(&end())), "END: it must not be in a CBLOCK")?;
    refused(&cell(&[&stored(&RECTANGLE[..4]), &RECTANGLE[4..]].concat()), "RECTANGLE: the CBLOCK ends inside the record")?;
    refused(&cell(&[34, 1, 0, 0]), "compression type 1")?;
    let good = stored(&[0, 0, 0]);
    let claim = |bytes: u8| [&[34, 0, bytes][..], &good[5..]].concat();
    shapes(&cell(&claim(3)))?;
    for bytes in [0, 2, 4] {
        refused(&cell(&claim(bytes)), &format!("CBLOCK: its 8 bytes are not DEFLATE data that expands to exactly {bytes} bytes"))?;
    }
    // A byte after the end of the data, a wrong complement of the length, and a copy from before the start.
    refused(&cell(&[34, 0, 0, 6, 1, 0, 0, 0xff, 0xff, 9]), "are not DEFLATE data")?;
    refused(&cell(&[34, 0, 0, 5, 1, 0, 0, 0xff, 0xfe]), "are not DEFLATE data")?;
    refused(&cell(&[34, 0, 3, 3, 0b0000_0011, 0b0000_0010, 0]), "are not DEFLATE data")?;
    refused(&cell(&[34, 0, 0, 0]), "are not DEFLATE data")?;
    Ok(())
}

struct Failing;

impl Read for Failing {
    fn read(&mut self, _: &mut [u8]) -> io::Result<usize> {
        Err(io::Error::other("the disk is gone"))
    }
}

/// Gives one byte at a time, and an interruption before each.
struct Slow<'a>(&'a [u8], bool);

impl Read for Slow<'_> {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        self.1 = !self.1;
        if self.1 { Err(io::ErrorKind::Interrupted.into()) } else { self.0.read(&mut buffer[..1]) }
    }
}

#[test]
fn the_source_can_be_slow_or_fail() -> Result<()> {
    let bytes = checked(&RECTANGLE, 1, slow_crc32);
    let (mut database, library) = destination()?;
    let before = database.clone();
    let failing = bytes[..CONTENT + 2].chain(Failing);
    let refusal = read_oasis(failing, &mut database, library, &mapping()).unwrap_err();
    assert!(matches!(&refusal, Refusal::Io { reason, .. } if reason.contains("at byte 39: the disk is gone")), "{refusal:?}");
    assert_eq!(database, before);
    let report = read_oasis(Slow(&bytes, false), &mut database, library, &mapping())?;
    assert_eq!(layout(&database, report.cells[0])?.shapes.len(), 1);
    Ok(())
}
