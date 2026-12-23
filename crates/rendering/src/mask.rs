//! One bit for each pixel of a canvas.

use crate::grid::{PixelBox, PixelGrid};

/// The pixels of a canvas that something lights.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Mask {
    width: u32,
    height: u32,
    /// Words for a row. Bit `c % 64` of word `c / 64` is column `c`. Bits beyond the width are never set.
    stride: usize,
    words: Vec<u64>,
    count: u64,
}

/// The memory of a mask in bytes.
pub(crate) fn mask_bytes(grid: &PixelGrid) -> u64 {
    let (width, height) = grid.size();
    u64::from(width.div_ceil(64)) * u64::from(height) * 8
}

/// Going to the next row takes as long as this many words of one row, because it is elsewhere in memory.
const ROW_WORDS: u64 = 3;

/// The bits of a word from `first` to `last`.
fn bits(first: u32, last: u32) -> u64 {
    (u64::MAX << first) & (u64::MAX >> (63 - last))
}

impl Mask {
    pub(crate) fn new(grid: &PixelGrid) -> Self {
        let (width, height) = grid.size();
        let stride = width.div_ceil(64) as usize;
        Self { width, height, stride, words: vec![0; stride * height as usize], count: 0 }
    }

    pub(crate) fn size(&self) -> (u32, u32) {
        (self.width, self.height)
    }

    /// Whether a pixel is lit. Pixels outside the canvas are not.
    pub fn get(&self, column: u32, row: u32) -> bool {
        column < self.width && row < self.height && self.row(row)[column as usize / 64] >> (column % 64) & 1 == 1
    }

    /// How many pixels are lit.
    pub fn count(&self) -> u64 {
        self.count
    }

    pub(crate) fn is_full(&self) -> bool {
        self.count == u64::from(self.width) * u64::from(self.height)
    }

    pub(crate) fn row(&self, row: u32) -> &[u64] {
        let start = row as usize * self.stride;
        &self.words[start..start + self.stride]
    }

    /// The words of one row that a box has bits in, each with those bits.
    fn spans(pixels: &PixelBox) -> impl Iterator<Item = (usize, u64)> + use<> {
        let [first, last] = pixels.columns;
        (first / 64..=last / 64).map(move |word| {
            let from = if word == first / 64 { first % 64 } else { 0 };
            let to = if word == last / 64 { last % 64 } else { 63 };
            (word as usize, bits(from, to))
        })
    }

    /// Light a box. Returns how many words it took, with [`ROW_WORDS`] for each row.
    pub(crate) fn fill(&mut self, pixels: &PixelBox) -> u64 {
        if self.is_full() {
            return 0;
        }
        let mut words = 0;
        for row in pixels.rows[0]..=pixels.rows[1] {
            let start = row as usize * self.stride;
            words += ROW_WORDS;
            for (word, bits) in Self::spans(pixels) {
                let old = &mut self.words[start + word];
                self.count += u64::from((bits & !*old).count_ones());
                *old |= bits;
                words += 1;
            }
        }
        words
    }

    /// Whether all of a box is lit, and how many words it took to see.
    pub(crate) fn covers(&self, pixels: &PixelBox) -> (bool, u64) {
        if self.is_full() {
            return (true, 0);
        }
        let mut words = 0;
        for row in pixels.rows[0]..=pixels.rows[1] {
            let line = self.row(row);
            words += ROW_WORDS;
            for (word, bits) in Self::spans(pixels) {
                words += 1;
                if line[word] & bits != bits {
                    return (false, words);
                }
            }
        }
        (true, words)
    }
}

/// Boxes of pixels that are added up at the end, so that many large ones cost no more than small ones.
pub(crate) struct Boxes {
    width: usize,
    /// How much the number of boxes over a pixel differs from the pixel to the left and the row above, with
    /// one column and one row more than the canvas.
    changes: Vec<i32>,
}

impl Boxes {
    pub(crate) fn new(grid: &PixelGrid) -> Self {
        let (width, height) = grid.size();
        let width = width as usize + 1;
        Self { width, changes: vec![0; width * (height as usize + 1)] }
    }

    pub(crate) fn add(&mut self, pixels: &PixelBox) {
        let [left, right] = [pixels.columns[0] as usize, pixels.columns[1] as usize + 1];
        let [top, bottom] = [pixels.rows[0] as usize, pixels.rows[1] as usize + 1];
        for (row, column, change) in [(top, left, 1), (top, right, -1), (bottom, left, -1), (bottom, right, 1)] {
            let entry = &mut self.changes[row * self.width + column];
            // A walk has far fewer than 2^31 parts waiting.
            *entry = entry.saturating_add(change);
        }
    }

    /// The pixels in at least one of the boxes.
    pub(crate) fn into_mask(self, grid: &PixelGrid) -> Mask {
        let mut mask = Mask::new(grid);
        let mut above = vec![0i64; self.width];
        for (row, changes) in (0..mask.height).zip(self.changes.chunks(self.width)) {
            let mut across = 0i64;
            for (column, (change, above)) in (0..mask.width).zip(changes.iter().zip(&mut above)) {
                across += i64::from(*change);
                *above += across;
                if *above > 0 {
                    mask.fill(&PixelBox { columns: [column; 2], rows: [row; 2] });
                }
            }
        }
        mask
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;

    use proptest::prelude::*;

    use super::*;
    use crate::Result;

    fn lit(mask: &Mask) -> BTreeSet<(u32, u32)> {
        let (width, height) = mask.size();
        (0..height).flat_map(|row| (0..width).map(move |column| (column, row))).filter(|&(column, row)| mask.get(column, row)).collect()
    }

    fn pixels_of(pixels: &PixelBox) -> impl Iterator<Item = (u32, u32)> + use<> {
        let PixelBox { columns, rows } = *pixels;
        (rows[0]..=rows[1]).flat_map(move |row| (columns[0]..=columns[1]).map(move |column| (column, row)))
    }

    proptest! {
        #[test]
        fn boxes_light_exactly_their_pixels(
            (width, height) in (1u32..200, 1u32..6),
            boxes in prop::collection::vec((0u32..200, 0u32..200, 0u32..6, 0u32..6), 1..12),
        ) {
            let grid = PixelGrid::fit(None, width, height)?;
            let (mut mask, mut sum) = (Mask::new(&grid), Boxes::new(&grid));
            let mut expected = BTreeSet::new();
            for (a, b, c, d) in boxes {
                let ends = |a: u32, b: u32, size: u32| [(a % size).min(b % size), (a % size).max(b % size)];
                let pixels = PixelBox { columns: ends(a, b, width), rows: ends(c, d, height) };
                prop_assert_eq!(mask.covers(&pixels).0, pixels_of(&pixels).all(|pixel| expected.contains(&pixel)));
                mask.fill(&pixels);
                sum.add(&pixels);
                expected.extend(pixels_of(&pixels));
                prop_assert_eq!(mask.count(), expected.len() as u64);
                prop_assert!(mask.covers(&pixels).0);
            }
            prop_assert_eq!(&lit(&mask), &expected);
            prop_assert_eq!(mask.is_full(), expected.len() as u32 == width * height);
            prop_assert_eq!(sum.into_mask(&grid), mask);
        }
    }

    #[test]
    fn a_full_mask_answers_without_reading() -> Result<()> {
        let grid = PixelGrid::fit(None, 130, 4)?;
        let mut mask = Mask::new(&grid);
        let all = PixelBox { columns: [0, 129], rows: [0, 3] };
        assert_eq!(mask.fill(&all), 4 * (3 + ROW_WORDS));
        assert_eq!((mask.fill(&all), mask.covers(&all)), (0, (true, 0)));
        assert!(!mask.get(130, 0) && !mask.get(0, 4) && mask.get(129, 3));
        Ok(())
    }

    #[test]
    fn a_column_takes_more_than_as_many_words_of_a_row() -> Result<()> {
        // Lines of one pixel over the height of the canvas took three times as long as was counted.
        let grid = PixelGrid::fit(None, 6_400, 100)?;
        let mut mask = Mask::new(&grid);
        let (row, column) = (PixelBox { columns: [0, 6_399], rows: [0, 0] }, PixelBox { columns: [7, 7], rows: [0, 99] });
        assert!(mask.fill(&column) >= 3 * mask.fill(&row));
        assert!(mask.covers(&column).1 >= 3 * mask.covers(&row).1);
        Ok(())
    }
}
