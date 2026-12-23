//! From lit pixels to colours. The window and `--picture` show the same bytes.

use std::collections::BTreeMap;

use crate::mask::Mask;
use crate::scene::{Frame, Ink};
use crate::{Fill, LayerId, LayerStyle, Refusal, Result};

const WHAT: &str = "rendering::paint";

/// The colours behind and on the drawing.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Theme {
    #[default]
    Dark,
    Light,
}

impl Theme {
    /// The colour of the canvas.
    pub fn canvas(self) -> [u8; 3] {
        match self {
            Self::Dark => [16, 16, 20],
            Self::Light => [255; 3],
        }
    }

    /// A layer's colour, made lighter on the dark canvas and darker on the light one so that it stands out.
    pub fn shade(self, rgb: [u8; 3]) -> [u8; 3] {
        // Both stay at or below 255.
        rgb.map(|channel| match self {
            Self::Dark => channel + ((255 - u16::from(channel)) * 6 / 16) as u8,
            Self::Light => (u16::from(channel) * 8 / 16) as u8,
        })
    }

    /// The outline of the selected shape.
    fn selection(self) -> [u8; 3] {
        match self {
            Self::Dark => [255; 3],
            Self::Light => [0; 3],
        }
    }

    /// The stripes over an unfinished part.
    fn stripes(self) -> [u8; 3] {
        match self {
            Self::Dark => [255, 200, 0],
            Self::Light => [176, 64, 0],
        }
    }
}

/// Pixels with three bytes each, row by row from the top.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Picture {
    pub width: u32,
    pub height: u32,
    pub rgb: Vec<u8>,
}

/// The alpha of the gaps in the dashed edges of approximate shapes.
const GAP_ALPHA: u8 = 128;

/// `colour` over `below`, rounded to the nearest.
fn blend(below: &mut [u8], colour: [u8; 3], alpha: u8) {
    for (below, colour) in below.iter_mut().zip(colour) {
        *below = ((u32::from(colour) * u32::from(alpha) + u32::from(*below) * (255 - u32::from(alpha)) + 127) / 255) as u8;
    }
}

/// The columns that repeat every `period`, a power of two up to 64, starting at `first`.
fn every(period: u32, first: u32) -> u64 {
    // Bit 0, `period`, 2 * `period` and so on.
    let start = u64::MAX / (u64::MAX >> (64 - period));
    start << (first % period)
}

/// The columns of a row that a fill colours, as a word that repeats.
fn fill_columns(fill: Fill, row: u32) -> u64 {
    // The column c where c + row divides the period.
    let falling = |period: u32| every(period, period - row % period);
    match fill {
        Fill::Solid => u64::MAX,
        Fill::Hatched => falling(8),
        Fill::CrossHatched => falling(8) | every(8, row),
        Fill::Dotted if row.is_multiple_of(4) => every(4, 0),
        Fill::Outline if row % 16 == 8 => every(16, 8),
        Fill::Dotted | Fill::Outline => 0,
    }
}

/// Moves a mask row by row and finds its edges.
struct Rows<'a> {
    mask: &'a Mask,
    width: u32,
    height: u32,
    /// What the pixels outside the canvas count as.
    outside: u64,
}

impl<'a> Rows<'a> {
    fn new(mask: &'a Mask, outside_is_lit: bool) -> Self {
        let (width, height) = mask.size();
        Self { mask, width, height, outside: if outside_is_lit { u64::MAX } else { 0 } }
    }

    /// The lit pixels in a word of a row that have a neighbour on one of the four sides that is not.
    fn edges(&self, row: u32, word: usize) -> u64 {
        let line = self.mask.row(row);
        let lit = line[word];
        if lit == 0 {
            return 0;
        }
        let beside = |row: Option<u32>| match row.filter(|&row| row < self.height) {
            Some(row) => self.mask.row(row)[word],
            None => self.outside,
        };
        let (above, below) = (beside(row.checked_sub(1)), beside(row.checked_add(1)));
        let before = word.checked_sub(1).map_or(self.outside, |word| line[word]);
        let after = line.get(word + 1).copied().unwrap_or(self.outside);
        let from_left = lit << 1 | before >> 63;
        let mut from_right = lit >> 1 | after << 63;
        // The last column can end inside the word.
        let last = self.width - 1;
        if word == last as usize / 64 {
            let bit = 1 << (last % 64);
            from_right = from_right & !bit | self.outside & bit;
        }
        lit & !(above & below & from_left & from_right)
    }
}

/// The set bits of a word as columns.
fn columns(word: usize, bits: u64) -> impl Iterator<Item = usize> {
    std::iter::successors(Some(bits), |bits| Some(bits & bits.wrapping_sub(1)))
        .take_while(|&bits| bits != 0)
        .map(move |bits| word * 64 + bits.trailing_zeros() as usize)
}

/// After this many layers of at least [`GAP_ALPHA`] over a pixel, what is below them changes a channel by at most
/// one: each of them halves a difference, 255 at first, and rounds it up.
const HIDING: usize = 8;

/// The pixels of a word that the layers below can still change.
struct Open {
    pixels: u64,
    /// The pixels with more than 0, 1, 2 and so on layers that hide half or more of what is below.
    covered: [u64; HIDING],
}

impl Open {
    fn new(columns: u32) -> Self {
        Self { pixels: u64::MAX >> (64 - columns.clamp(1, 64)), covered: [0; HIDING] }
    }

    fn cover(&mut self, pixels: u64, alpha: u8) {
        if alpha == u8::MAX {
            self.pixels &= !pixels;
        } else if alpha >= GAP_ALPHA {
            let mut more = pixels;
            for covered in &mut self.covered {
                (*covered, more) = (*covered | more, *covered & more);
            }
            self.pixels &= !self.covered[HIDING - 1];
        }
    }
}

/// A layer to paint with its colour for the theme.
type Layer<'a> = (&'a Ink, &'a LayerStyle, [u8; 3]);

/// Columns of a word that get a colour with an alpha.
type Stroke = (u64, [u8; 3], u8);

/// What the layers paint in a word of a row, from the top layer down until nothing below shows.
fn strokes(layers: &[Layer<'_>], row: u32, word: usize, mut open: Open, strokes: &mut Vec<Stroke>) {
    // The two of every four columns where the edge of an approximate shape is faint.
    let gaps = every(4, (6 - row % 4) % 4) | every(4, (7 - row % 4) % 4);
    for &(ink, style, colour) in layers.iter().rev() {
        let lit = ink.ink.row(row)[word] & open.pixels;
        if lit == 0 {
            continue;
        }
        let edges = Rows::new(&ink.ink, true).edges(row, word) & open.pixels;
        let faint = edges & gaps & ink.rough.as_ref().map_or(0, |rough| rough.row(row)[word]);
        for (pixels, alpha) in [(lit & !edges & fill_columns(style.fill, row), style.rgba[3]), (edges & !faint, u8::MAX), (faint, GAP_ALPHA)] {
            if pixels != 0 {
                strokes.push((pixels, colour, alpha));
                open.cover(pixels, alpha);
            }
        }
        if open.pixels == 0 {
            return;
        }
    }
}

/// Colour a frame, with the first layer at the bottom.
///
/// In each layer the edge of what is lit has the layer's full colour, and the inside has the style's fill. The
/// edges of shapes that are drawn approximately are dashed. Edges follow the shapes of a layer together, so two
/// that touch have none between them. `selected` gets an outline of its own on top, and the unfinished part of a
/// frame gets stripes and an edge.
///
/// Layers that are hidden below others are skipped, so the time does not grow with all that is lit. A channel can
/// then differ by one from what all layers together give.
///
/// A lit layer without a style is refused, and so is a mask of another size. Leaving them out would look as if
/// nothing were there.
pub fn paint(frame: &Frame, styles: &[LayerStyle], theme: Theme, selected: Option<&Mask>) -> Result<Picture> {
    let (width, height) = frame.size;
    if let Some((across, down)) = selected.map(Mask::size).filter(|&size| size != frame.size) {
        return Err(Refusal::invalid(WHAT, format!("a selection of {across} x {down} pixels on a frame of {width} x {height}")));
    }
    let styles: BTreeMap<LayerId, &LayerStyle> = styles.iter().map(|style| (style.layer, style)).collect();
    let mut rgb: Vec<u8> = theme.canvas().repeat(width as usize * height as usize);
    let words = width.div_ceil(64) as usize;
    let layers: Vec<Layer<'_>> = frame
        .inks
        .iter()
        .map(|ink| {
            let style = *styles.get(&ink.layer).ok_or_else(|| Refusal::invalid(WHAT, format!("no style for layer {}", ink.layer.0)))?;
            let [red, green, blue, _] = style.rgba;
            Ok((ink, style, theme.shade([red, green, blue])))
        })
        .collect::<Result<_>>()?;
    let bytes = width as usize * 3;
    let mut found: Vec<Stroke> = Vec::new();
    for (row, line) in (0..height).zip(rgb.chunks_exact_mut(bytes)) {
        for (word, first) in (0..words).zip((0..width).step_by(64)) {
            strokes(&layers, row, word, Open::new(width - first), &mut found);
            for (pixels, colour, alpha) in found.drain(..).rev() {
                for column in columns(word, pixels) {
                    blend(&mut line[3 * column..3 * column + 3], colour, alpha);
                }
            }
            if let Some(selected) = selected {
                for column in columns(word, Rows::new(selected, false).edges(row, word)) {
                    line[3 * column..3 * column + 3].copy_from_slice(&theme.selection());
                }
            }
            if let Some(unfinished) = &frame.unfinished {
                let stripes = every(16, 16 - row % 16) | every(16, 17 - row % 16);
                // The edge shows a part that is too small for a stripe.
                for column in columns(word, unfinished.row(row)[word] & stripes | Rows::new(unfinished, false).edges(row, word)) {
                    line[3 * column..3 * column + 3].copy_from_slice(&theme.stripes());
                }
            }
        }
    }
    Ok(Picture { width, height, rgb })
}

#[cfg(test)]
mod tests;
