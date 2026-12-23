//! Writing a picture as PNG (W3C Portable Network Graphics, RFC 1950 and RFC 1951). The rows are stored
//! without compression, which needs no more than two checksums.

use crate::{Picture, Refusal, Result};

const WHAT: &str = "rendering::Picture::to_png";
/// The most bytes in a stored deflate block.
const BLOCK: usize = 65_535;

/// CRC-32 with the polynomial of the PNG standard, over what came before and more bytes.
fn crc(before: u32, bytes: &[u8]) -> u32 {
    let mut crc = !before;
    for &byte in bytes {
        crc ^= u32::from(byte);
        for _ in 0..8 {
            crc = (crc >> 1) ^ (0xEDB8_8320 & (crc & 1).wrapping_neg());
        }
    }
    !crc
}

fn crc_table() -> [u32; 256] {
    std::array::from_fn(|byte| !crc(!0, &[byte as u8]))
}

fn adler(bytes: &[u8]) -> u32 {
    let (mut a, mut b) = (1u32, 0u32);
    // The sums of 5552 bytes fit before the remainder is taken.
    for chunk in bytes.chunks(5552) {
        for &byte in chunk {
            a += u32::from(byte);
            b += a;
        }
        (a, b) = (a % 65_521, b % 65_521);
    }
    b << 16 | a
}

/// Add a chunk: its length, its name, the data and a checksum of the last two.
fn chunk(png: &mut Vec<u8>, table: &[u32; 256], name: &[u8; 4], data: &[u8]) -> Result<()> {
    let length = u32::try_from(data.len()).ok().filter(|&length| length < 1 << 31).ok_or(Refusal::overflow(WHAT))?;
    png.extend(length.to_be_bytes());
    let start = png.len();
    png.extend(name);
    png.extend(data);
    let crc = png[start..].iter().fold(!0u32, |crc, &byte| (crc >> 8) ^ table[((crc ^ u32::from(byte)) & 0xFF) as usize]);
    png.extend((!crc).to_be_bytes());
    Ok(())
}

impl Picture {
    /// The picture as a PNG file with 8 bits for each colour.
    pub fn to_png(&self) -> Result<Vec<u8>> {
        let bytes = self.width as usize * 3;
        if self.width == 0 || self.height == 0 || self.width >= 1 << 31 || self.height >= 1 << 31 || self.rgb.len() != bytes * self.height as usize {
            return Err(Refusal::invalid(WHAT, format!("{} x {} pixels in {} bytes", self.width, self.height, self.rgb.len())));
        }
        // Each row starts with its filter, which is none.
        let mut rows = Vec::with_capacity((bytes + 1) * self.height as usize);
        for row in self.rgb.chunks_exact(bytes) {
            rows.push(0);
            rows.extend(row);
        }
        // A window of 32 KiB and the fastest level.
        let mut data = vec![0x78, 0x01];
        let blocks = rows.len().div_ceil(BLOCK);
        data.reserve(rows.len() + 5 * blocks + 4);
        for (index, block) in rows.chunks(BLOCK).enumerate() {
            data.push(u8::from(index + 1 == blocks));
            let length = block.len() as u16;
            data.extend(length.to_le_bytes());
            data.extend((!length).to_le_bytes());
            data.extend(block);
        }
        data.extend(adler(&rows).to_be_bytes());

        let table = crc_table();
        let mut png = vec![0x89, b'P', b'N', b'G', b'\r', b'\n', 0x1A, b'\n'];
        // Eight bits, red, green and blue, and the only compression, filters and order without interlace.
        let header = [self.width.to_be_bytes(), self.height.to_be_bytes()].concat();
        chunk(&mut png, &table, b"IHDR", &[&header[..], &[8, 2, 0, 0, 0]].concat())?;
        chunk(&mut png, &table, b"IDAT", &data)?;
        chunk(&mut png, &table, b"IEND", &[])?;
        Ok(png)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn checksums_have_their_published_values() {
        assert_eq!(crc(0, b"123456789"), 0xCBF4_3926);
        assert_eq!(adler(b"Wikipedia"), 0x11E6_0398);
        assert_eq!(adler(&vec![255; 20_000]), {
            let (a, b) = (0..20_000u64).fold((1, 0), |(a, b), _| ((a + 255) % 65_521, (b + a + 255) % 65_521));
            (b << 16 | a) as u32
        });
        assert_eq!(crc_table()[1], 0x7707_3096);
    }

    fn u32_at(bytes: &[u8], at: usize) -> u32 {
        bytes[at..at + 4].iter().fold(0, |value, &byte| value << 8 | u32::from(byte))
    }

    #[test]
    fn a_picture_can_be_read_back() -> Result<()> {
        // Rows of 301 bytes do not divide the block length.
        let (width, height) = (100u32, 500u32);
        let picture = Picture { width, height, rgb: (0..width * height * 3).map(|index| (index * 7 % 251) as u8).collect() };
        let png = picture.to_png()?;
        assert_eq!(png[..8], [137, 80, 78, 71, 13, 10, 26, 10]);
        let mut chunks = Vec::new();
        let mut at = 8;
        while at < png.len() {
            let length = u32_at(&png, at) as usize;
            let data = &png[at + 4..at + 8 + length];
            assert_eq!(crc(0, data), u32_at(&png, at + 8 + length));
            chunks.push((&data[..4], &data[4..]));
            at += 12 + length;
        }
        assert_eq!(chunks.iter().map(|chunk| chunk.0).collect::<Vec<_>>(), [b"IHDR", b"IDAT", b"IEND"]);
        assert_eq!(chunks[0].1, [0, 0, 0, 100, 0, 0, 1, 244, 8, 2, 0, 0, 0]);
        let data = chunks[1].1;
        assert_eq!(u32::from(data[0]) << 8 | u32::from(data[1]), 0x7801);
        assert_eq!(0x7801 % 31, 0, "the check in the first two bytes");
        let (mut rows, mut at) = (Vec::new(), 2);
        loop {
            let length = usize::from(data[at + 1]) | usize::from(data[at + 2]) << 8;
            assert_eq!([!data[at + 1], !data[at + 2]], [data[at + 3], data[at + 4]]);
            rows.extend(&data[at + 5..at + 5 + length]);
            at += 5 + length;
            if data[at - 5 - length] == 1 {
                break;
            }
        }
        assert_eq!((rows.len(), at + 4), (301 * 500, data.len()));
        assert_eq!(adler(&rows), u32_at(data, at));
        let read: Vec<u8> = rows.chunks(301).flat_map(|row| row[1..].to_vec()).collect();
        assert!(rows.chunks(301).all(|row| row[0] == 0));
        assert_eq!(read, picture.rgb);
        Ok(())
    }

    #[test]
    fn a_picture_with_missing_bytes_is_refused() {
        for (width, height, bytes) in [(2, 2, 11), (0, 0, 0), (0, 5, 0)] {
            assert!(matches!(Picture { width, height, rgb: vec![0; bytes] }.to_png(), Err(Refusal::Invalid { .. })));
        }
    }
}
