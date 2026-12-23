//! A font made of boxes, so that tests need no font of the system.

/// The characters it has, apart from printable ASCII and the micro sign.
const EXTRA: [char; 2] = ['\u{2026}', '\u{25fb}'];

fn numbers(values: &[i16]) -> Vec<u8> {
    values.iter().flat_map(|value| value.to_be_bytes()).collect()
}

fn words(values: &[u32]) -> Vec<u8> {
    values.iter().flat_map(|value| value.to_be_bytes()).collect()
}

/// A TrueType font in which every character of `ascii`, and a few more, is the same box.
pub(crate) fn boxes(ascii: impl Iterator<Item = char>) -> Vec<u8> {
    let characters: Vec<u32> = ascii.chain(['\u{b5}']).chain(EXTRA).map(u32::from).collect();
    // One contour of four corners, all on the curve, in steps from the one before.
    let mut outline = numbers(&[1, 50, 0, 450, 700, 3, 0]);
    outline.extend([1; 4]);
    outline.extend(numbers(&[50, 400, 0, -400, 0, 0, 700, 0]));
    outline.resize(outline.len().next_multiple_of(4), 0);
    let half = (outline.len() / 2) as i16;

    let mut head = words(&[0x0001_0000, 0x0001_0000, 0, 0x5f0f_3cf5]);
    head.extend(numbers(&[0, 1000]));
    head.extend([0; 16]);
    head.extend(numbers(&[50, 0, 450, 700, 0, 8, 2, 0, 0]));
    head.extend([0; 2]);
    let mut hhea = words(&[0x0001_0000]);
    hhea.extend(numbers(&[800, -200, 0, 500, 50, 50, 450, 1, 0, 0, 0, 0, 0, 0, 0, 1]));
    let mut maxp = words(&[0x0001_0000]);
    maxp.extend(numbers(&[2, 4, 1, 0, 0, 1, 0, 0, 0, 0, 0, 0, 0, 0]));
    let mut cmap = numbers(&[0, 1, 3, 10]);
    cmap.extend(words(&[12]));
    cmap.extend(numbers(&[12, 0]));
    cmap.extend(words(&[16 + 12 * characters.len() as u32, 0, characters.len() as u32]));
    cmap.extend(characters.iter().flat_map(|&character| words(&[character, character, 1])));
    let tables = [
        (b"cmap", cmap),
        (b"glyf", [&outline[..], &outline].concat()),
        (b"head", head),
        (b"hhea", hhea),
        (b"hmtx", numbers(&[500, 50, 50, 0])),
        (b"loca", numbers(&[0, half, 2 * half, 0])),
        (b"maxp", maxp),
    ];
    let mut font = words(&[0x0001_0000]);
    font.extend(numbers(&[7, 64, 2, 48]));
    let mut offset = font.len() + 16 * tables.len();
    let mut data = Vec::new();
    for (tag, table) in tables {
        font.extend(tag);
        font.extend(words(&[0, offset as u32, table.len() as u32]));
        offset += table.len();
        assert_eq!(table.len() % 4, 0, "tables start at a multiple of four bytes");
        data.extend(table);
    }
    [font, data].concat()
}

pub(crate) fn complete() -> Vec<u8> {
    boxes(' '..='~')
}
