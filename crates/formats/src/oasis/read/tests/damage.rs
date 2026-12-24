//! Files that ask for too much, and random bytes.

use proptest::prelude::*;

use super::*;

/// A number as 7 bits in each byte, lowest first.
fn number(mut value: u64) -> Vec<u8> {
    let mut bytes = Vec::new();
    while value > 0x7f {
        bytes.push(value as u8 | 0x80);
        value >>= 7;
    }
    bytes.push(value as u8);
    bytes
}

fn deflated(bytes: &[u8]) -> Vec<u8> {
    let data = miniz_oxide::deflate::compress_to_vec(bytes, 6);
    [&[34, 0][..], &number(bytes.len() as u64), &number(data.len() as u64), &data].concat()
}

// The limits are lower in tests, so that none of these files is large even if a limit does not work.

#[test]
fn small_files_cannot_take_much_memory() -> Result<()> {
    let grid = |columns: u64, rows: u64| cell(&[&[20, 0b0110_0111, 5, 0, 1, 1, 1][..], &number(columns - 2), &number(rows - 2), &[1, 1]].concat());
    refused(
        &grid(300, 300),
        "90000 more shapes: the import would need more than 16 MiB of memory plus 256 bytes for each byte of the file read so far",
    )?;
    refused(&grid(u64::MAX, u64::MAX), "more shapes: the import would need")?;
    // Lists and strings that are not there take no memory.
    let most = number(1 << 40);
    refused(&cell(&[&[20, 0b0110_0111, 5, 0, 1, 1, 10][..], &most].concat()), "RECTANGLE: the file ends")?;
    refused(&cell(&[&[21, 0b0010_0011, 5, 0, 4][..], &most].concat()), "POLYGON: the file ends")?;
    refused(&cell(&[&[19, 0b0100_0011][..], &most].concat()), "TEXT: the file ends")?;
    refused(&file(&[&[14][..], &most].concat()), "CELL: the file ends")?;
    refused(&cell(&[&[34, 0, 0][..], &most].concat()), "CBLOCK: the file ends")?;
    // Long ones that are there, but compressed to almost nothing.
    let zeros = [&number(600_000)[..], &[0; 600_001]].concat();
    refused(&cell(&deflated(&[&[20, 0b0110_0111, 5, 0, 1, 1, 10][..], &zeros].concat())), "1 more copies in a repetition: the import would")?;
    refused(&cell(&deflated(&[&[21, 0b0010_0011, 5, 0, 4][..], &zeros].concat())), "1 more points in a list: the import would")?;

    // A list of 3000 places, used again and again. Each use takes three bytes.
    let places = [&[17, 0b1000_1000, 1, b'B', 4][..], &number(2998), &[1; 2998], &[2]].concat();
    let again = [17, 0b0000_1000, 0].repeat(20);
    refused(&file(&[&[14, 1, b'B', 14, 1, b'A'][..], &places, &again].concat()), "3000 more placements")?;
    // The same with a path of many points.
    let path = [&[22, 0b1110_0011, 5, 0, 1, 0b0101, 0][..], &number(1 << 16), &[2; 1 << 16]].concat();
    refused(&cell(&[&path[..], &[22, 0].repeat(12)].concat()), "65537 more points: the import would")?;
    // Two triangles that touch, drawn many times. The shapes that they become would not be too many.
    let triangles = [&[21, 0b0010_0011, 5, 0, 4, 5, 64, 42, 40, 68, 46][..], &[21, 0].repeat(6000)].concat();
    refused(&cell(&triangles), "the import would need more than 16 MiB")?;
    // A square with 200 spikes that are removed again at each use, so that the design keeps only four points of it.
    let spikes = [&[21, 0b0010_0011, 5, 0, 2][..], &number(403), &[4, 6].repeat(200), &[16, 17, 18], &[21, 0].repeat(1000)].concat();
    refused(&cell(&spikes), "404 more points: the import would")?;
    Ok(())
}

#[test]
fn every_kind_of_thing_counts_against_the_memory_of_an_import() -> Result<()> {
    // Compressed, so that the size of the file allows next to nothing.
    let many = |record: &[u8], count: usize| deflated(&record.repeat(count));
    let two = |records: &[u8]| file(&[&[14, 1, b'B', 14, 1, b'A'][..], records].concat());
    refused(
        &two(&[&[17, 0b1000_0000, 1, b'B'][..], &many(&[17, 0], 40_000)].concat()),
        "in cell \"A\", PLACEMENT: 1 more placements: the import would",
    )?;
    let row = [&[17, 0b1000_1000, 1, b'B', 2, 0, 1][..], &many(&[17, 0b0000_1000, 0], 40_000)].concat();
    refused(&two(&row), "in cell \"A\", PLACEMENT: 1 more placements: the import would")?;
    // The same name again and again says nothing new, but each record takes time.
    refused(&file(&many(&[4, 1, b'A', 0], 150_000)), "CELLNAME: 1 more names: the import would")?;
    // The characters of names have their bytes, so they only add to what else is there: 65,400 rectangles.
    let row = [&[20, 0b0110_0111, 5, 0, 1, 1, 2][..], &number(65_398), &[1]].concat();
    let long = [&[6][..], &number(10_000), &[b'x'; 10_000], &[0]].concat();
    refused(&cell(&[row, many(&long, 100)].concat()), "TEXTSTRING: 10000 more characters: the import would")?;
    // A cell cannot be in a CBLOCK. Two bytes for each allow half of what it takes.
    refused(&file(&[13, 0].repeat(40_000)), "CELL: 1 more cells: the import would")?;
    Ok(())
}

#[test]
fn copies_of_a_long_text_count_as_often_as_an_import_holds_them() -> Result<()> {
    let texts = |count: u64| [&[19, 0b0110_0111, 0, 5, 7, 2][..], &number(count - 2), &[1]].concat();
    let copies = |count| file(&[&[5][..], &number(1000), &[b'x'; 1000], &[14, 1, b'B'], &texts(2), &[14, 1, b'A'], &texts(count)].concat());
    assert_eq!(import(&copies(4000))?.1.cells.len(), 2);
    // A session has every label twice for a while. The cell with the labels is the one to look at.
    let place = 34 + 3 + 1000 + 3 + texts(2).len();
    refused(&copies(8000), &format!("at byte {place} in cell \"A\", CELL: 8000000 more characters in labels: the import would"))?;
    refused(&copies(20_000), "in cell \"A\", CELL: 20000000 more characters in labels")?;
    Ok(())
}

#[test]
fn a_refusal_shows_only_the_start_of_a_long_name() -> Result<()> {
    let name = |first: u8| [&number(10_000)[..], &[first; 10_000]].concat();
    let short = |bytes: &[u8], expected: &str| -> Result<()> {
        let Refusal::Invalid { reason, .. } = refused(bytes, expected)? else { panic!("another kind of refusal") };
        assert!(reason.len() < 1000, "{} bytes", reason.len());
        Ok(())
    };
    let start = |first: char| format!("\"{}\"...", first.to_string().repeat(200));
    short(
        &file(&[&[4][..], &name(b'M'), &[7, 4], &name(b'N'), &[7]].concat()),
        &format!("the number 7 stands for {} and {}", start('M'), start('N')),
    )?;
    short(&file(&[&[4][..], &name(b'N'), &[7, 4], &name(b'N'), &[8]].concat()), &format!("{} has the numbers 7 and 8", start('N')))?;
    let twice = [&[14][..], &name(b'N')].concat().repeat(2);
    short(&file(&twice), &format!("CELL: a cell named {} already exists in this library", start('N')))?;
    Ok(())
}

#[test]
fn compressed_data_cannot_take_much_memory() -> Result<()> {
    // The claim is checked against the best that DEFLATE can do and against the size of the file.
    refused(&cell(&[&[34, 0][..], &number(6 * 1032 + 1), &[5, 1, 0, 0, 0xff, 0xff]].concat()), "CBLOCK: 5 compressed bytes cannot expand to 6193")?;
    let claim = |bytes: u64| cell(&[&[34, 0][..], &number(bytes), &number(1 << 15), &[0xff; 1 << 15]].concat());
    refused(&claim(4 << 20), "4194304 more bytes from a CBLOCK; together they may have 1 MiB plus 64 bytes for each byte of the file read so far")?;
    refused(&claim(2 << 20), "are not DEFLATE data")?;
    // Many small ones count together. Each expands to an XELEMENT with 1 MiB.
    let block = deflated(&[&[32, 0][..], &number(1 << 20), &vec![0; 1 << 20]].concat());
    assert!(block.len() < 2000);
    assert!(shapes(&cell(&block)).is_ok());
    refused(&cell(&block.repeat(2)), "more bytes from a CBLOCK")?;
    Ok(())
}

#[test]
fn a_file_that_is_as_large_as_its_content_is_not_too_large() -> Result<()> {
    // Three bytes for each rectangle, and more of them than a small file may have.
    let count = 100_000;
    let records = [&[16][..], &RECTANGLE, &[20, 0b0001_0000, 2].repeat(count)].concat();
    assert!(!HELD.has(u128::from(shape_bytes(0)) * count as u128, 0));
    assert_eq!(shapes(&cell(&records))?.0.len(), count + 1);
    let bytes = |shapes: u64| u128::from(shapes) * u128::from(shape_bytes(0));
    assert!(HELD.has(bytes(1 << 40), 2 << 40));
    assert!(!HELD.has(bytes(1 << 23), 1 << 20));
    Ok(())
}

/// A file with most records, names before and after their use, and compressed parts.
fn sample() -> Vec<Vec<u8>> {
    vec![
        vec![3, 1, b'A', 3, 1, b'B', 5, 1, b't', 13, 0],
        RECTANGLE.to_vec(),
        vec![20, 0b1100_0100, 7, 1, 0, 0, 30, 40],
        vec![21, 0b0011_1011, 5, 7, 3, 2, 32, 33, 2, 4],
        vec![22, 0b1110_0000, 5, 0b1111, 6, 9, 5, 2, 17, 2, 34],
        vec![22, 0b1000_0000, 0b0101, 27, 0b0010_0000, 5, 27, 0b0001_1000, 18, 12],
        vec![23, 0b0110_0000, 10, 4, 6, 5, 24, 0, 2, 25, 0b1000_0000, 2],
        vec![26, 0b1100_0000, 16, 5, 28, 0b0001_0100, 1, b'P', 8, 1, 29],
        vec![13, 1, 16, 17, 0b1111_1010, 0, 10, 13, 8, 0, 1, 17, 2, 7, 6],
        vec![18, 0b0000_1110, 0, 1, 0, 90, 10, 1, 17, 3, 32, 18, 0, 0],
        vec![19, 0b0111_1111, 0, 5, 7, 2, 4, 6, 1, 5, 6, 19, 0b0100_0000, 1, b'u'],
        vec![5, 1, b'v', 7, 1, b'P', 9, 0, 11, 1, b'M', 1, 5, 4, 0, 3, 30, 0, 1, b'x'],
    ]
}

#[test]
fn the_sample_for_damage_is_a_good_file() -> Result<()> {
    let (_, report) = import(&file(&sample().concat()))?;
    assert_eq!(report.cells.len(), 2);
    assert_eq!(import(&packed(&sample(), |bytes| bytes))?.1.cells.len(), 2);
    Ok(())
}

/// The sample with all records that can be compressed in blocks, after a change to their content.
fn packed(parts: &[Vec<u8>], mut change: impl FnMut(Vec<u8>) -> Vec<u8>) -> Vec<u8> {
    let mut records = Vec::new();
    for part in parts {
        match part[..] {
            // The names, and the CELL record after them.
            [3, ..] => records.extend([deflated(&change(part[..9].to_vec())), part[9..].to_vec()].concat()),
            [13, ..] => records.extend([part[..2].to_vec(), deflated(&change(part[2..].to_vec()))].concat()),
            _ => records.extend(deflated(&change(part.clone()))),
        }
    }
    file(&records)
}

/// Read or refuse, but never change the database halfway or panic.
fn survives(bytes: &[u8]) -> std::result::Result<(), TestCaseError> {
    let (mut database, library) = destination()?;
    let before = database.clone();
    match read_oasis(bytes, &mut database, library, &mapping()) {
        Ok(report) => {
            for cell in report.cells {
                prop_assert!(database.cell(cell).is_ok());
            }
        }
        Err(refusal) => {
            prop_assert!(!matches!(refusal, Refusal::NotImplemented { .. }), "{:?}", refusal);
            prop_assert_eq!(database, before);
        }
    }
    Ok(())
}

/// Replace, remove or insert a byte at each place.
fn damage(bytes: &mut Vec<u8>, changes: &[(prop::sample::Index, u8, u8)]) {
    for (place, kind, value) in changes {
        let place = place.index(bytes.len().max(1));
        match kind {
            0 if place < bytes.len() => bytes[place] = *value,
            1 if place < bytes.len() => {
                bytes.remove(place);
            }
            2 if place < bytes.len() => bytes[place] ^= 1 << (value % 8),
            _ => bytes.insert(place.min(bytes.len()), *value),
        }
    }
}

fn changes() -> impl Strategy<Value = Vec<(prop::sample::Index, u8, u8)>> {
    prop::collection::vec((any::<prop::sample::Index>(), 0u8..4, any::<u8>()), 1..5)
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(2000))]

    #[test]
    fn random_records_are_read_or_refused(records in prop::collection::vec(any::<u8>(), 0..200), small in prop::collection::vec(0u8..36, 0..200)) {
        survives(&cell(&records))?;
        survives(&file(&small))?;
        survives(&cell(&[&RECTANGLE[..], &small].concat()))?;
        survives(&records)?;
    }

    #[test]
    fn a_damaged_file_is_read_or_refused(changes in changes()) {
        let mut bytes = file(&sample().concat());
        damage(&mut bytes, &changes);
        survives(&bytes)?;
        // The end stays whole here, so that more of the damaged files are read.
        let mut records = sample().concat();
        damage(&mut records, &changes);
        survives(&file(&records))?;
    }

    #[test]
    fn a_file_damaged_inside_its_compressed_parts_is_read_or_refused(part in 0usize..12, changes in changes()) {
        let mut index = 0;
        let bytes = packed(&sample(), |mut content| {
            if index == part {
                damage(&mut content, &changes);
            }
            index += 1;
            content
        });
        survives(&bytes)?;
    }
}
