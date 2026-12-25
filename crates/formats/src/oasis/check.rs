//! The check values that an `END` record can carry.

/// The remainders of all single bytes for the CRC-32 of ISO 3309, which takes the lowest bit of a byte first.
const CRC: [u32; 256] = remainders(true);
/// The same for the highest bit first, which is what the sample code of the draft fills its table with.
const SAMPLE: [u32; 256] = remainders(false);

const fn remainders(lowest_first: bool) -> [u32; 256] {
    let mut table = [0; 256];
    let mut index = 0;
    while index < 256 {
        let mut value = if lowest_first { index as u32 } else { (index as u32) << 24 };
        let mut bit = 0;
        while bit < 8 {
            value = match lowest_first {
                true if value & 1 == 1 => (value >> 1) ^ 0xedb8_8320,
                true => value >> 1,
                false if value >> 31 == 1 => (value << 1) ^ 0x04c1_1db7,
                false => value << 1,
            };
            bit += 1;
        }
        table[index] = value;
        index += 1;
    }
    table
}

/// The check values over the bytes that were added.
#[derive(Debug, Clone, Copy)]
pub(super) struct Check {
    crc: u32,
    sample: u32,
    sum: u32,
}

impl Check {
    pub(super) fn new() -> Self {
        Self { crc: u32::MAX, sample: 0, sum: 0 }
    }

    pub(super) fn add(&mut self, bytes: &[u8]) {
        for &byte in bytes {
            self.crc = (self.crc >> 8) ^ CRC[usize::from(self.crc as u8 ^ byte)];
            self.sample = (self.sample >> 8) ^ SAMPLE[usize::from(self.sample as u8 ^ byte)];
            self.sum = self.sum.wrapping_add(byte.into());
        }
    }

    /// The CRC-32 of ISO 3309 with the usual preset and complement, as in Ethernet and zlib. This is what an
    /// export writes.
    pub(super) fn crc32(self) -> u32 {
        !self.crc
    }

    /// Whether the value is the CRC-32 of the bytes. The draft names ISO 3309 and prints sample code that gives
    /// another value, so a careful writer can have used either.
    pub(super) fn is_crc32(self, value: u32) -> bool {
        value == self.crc32() || value == !self.sample
    }

    /// The sum of all bytes, modulo 2^32.
    pub(super) fn checksum32(self) -> u32 {
        self.sum
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn check_values_of_known_bytes() {
        let mut check = Check::new();
        check.add(b"1234");
        check.add(b"56789");
        // The published check value of CRC-32 in ISO 3309, Ethernet and zlib.
        assert_eq!(check.crc32(), 0xcbf4_3926);
        assert_eq!(check.checksum32(), (b'1'..=b'9').map(u32::from).sum::<u32>());
        assert!(check.is_crc32(0xcbf4_3926) && !check.is_crc32(0xcbf4_3927));
    }

    #[test]
    fn the_sample_code_of_the_draft_gives_a_value_that_is_accepted_too() {
        let mut check = Check::new();
        check.add(b"any bytes");
        let value = !check.sample;
        assert!(check.is_crc32(value) && value != check.crc32());
        // The draft names this constant for the value over the bytes and their own value, lowest byte first.
        check.add(&value.to_le_bytes());
        assert_eq!(!check.sample, 0x4b90_b035);
    }
}
