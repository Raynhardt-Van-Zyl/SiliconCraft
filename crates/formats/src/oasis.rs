//! OASIS 1.0, the Open Artwork System Interchange Standard (SEMI P39), from the public draft of the standard: SEMI Draft
//! Document 3626 of 2003-04-23, archived at
//! <https://web.archive.org/web/2016/http://www.wrcad.com/oasis/oasis-3626-042303-draft.pdf>.

use std::collections::BTreeMap;
use std::io::Write;

use miniz_oxide::deflate::compress_to_vec;
use siliconcraft_database::{CellId, Database, Geometry, Shape};
use siliconcraft_pdk::{GdsLayer, LayerId};

use crate::export::{self, Used};
use crate::{Refusal, Result};

mod check;
mod encode;
mod read;
mod vector;

use check::Check;
use encode::{Budget, CellWriter, Encoder, Texts};
pub use read::read_oasis;
use vector::Vector;

const WHAT: &str = "formats::write_oasis";
const MAGIC: &[u8] = b"%SEMI-OASIS\r\n";
const VERSION: &[u8] = b"1.0";
const NANOMETRES_PER_MICROMETRE: u128 = 1000;
/// The tables of cell names, text strings, property names, property strings, layer names and other names.
const NAME_TABLES: usize = 6;
const END_BYTES: usize = 256;
const CRC32: u64 = 1;
/// The usual balance of speed and size.
const COMPRESSION_LEVEL: u8 = 6;

const PAD: u64 = 0;
const START: u64 = 1;
const END: u64 = 2;
const CELLNAME: u64 = 3;
const CELLNAME_WITH_NUMBER: u64 = 4;
const TEXTSTRING: u64 = 5;
const TEXTSTRING_WITH_NUMBER: u64 = 6;
const PROPNAME: u64 = 7;
const PROPNAME_WITH_NUMBER: u64 = 8;
const PROPSTRING: u64 = 9;
const PROPSTRING_WITH_NUMBER: u64 = 10;
const LAYERNAME: u64 = 11;
const TEXT_LAYERNAME: u64 = 12;
const CELL_BY_NUMBER: u64 = 13;
const CELL_BY_NAME: u64 = 14;
const XYABSOLUTE: u64 = 15;
const XYRELATIVE: u64 = 16;
const PLACEMENT: u64 = 17;
const PLACEMENT_WITH_REALS: u64 = 18;
const TEXT: u64 = 19;
const RECTANGLE: u64 = 20;
const POLYGON: u64 = 21;
const PATH: u64 = 22;
const TRAPEZOID: u64 = 23;
/// These have only one of the two slopes.
const TRAPEZOID_A: u64 = 24;
const TRAPEZOID_B: u64 = 25;
const CTRAPEZOID: u64 = 26;
const CIRCLE: u64 = 27;
const PROPERTY: u64 = 28;
const PROPERTY_AGAIN: u64 = 29;
const XNAME: u64 = 30;
const XNAME_WITH_NUMBER: u64 = 31;
const XELEMENT: u64 = 32;
const XGEOMETRY: u64 = 33;
const CBLOCK: u64 = 34;

/// What the draft calls a record.
fn record_name(record: u64) -> Option<&'static str> {
    Some(match record {
        PAD => "PAD",
        START => "START",
        END => "END",
        CELLNAME | CELLNAME_WITH_NUMBER => "CELLNAME",
        TEXTSTRING | TEXTSTRING_WITH_NUMBER => "TEXTSTRING",
        PROPNAME | PROPNAME_WITH_NUMBER => "PROPNAME",
        PROPSTRING | PROPSTRING_WITH_NUMBER => "PROPSTRING",
        LAYERNAME | TEXT_LAYERNAME => "LAYERNAME",
        CELL_BY_NUMBER | CELL_BY_NAME => "CELL",
        XYABSOLUTE => "XYABSOLUTE",
        XYRELATIVE => "XYRELATIVE",
        PLACEMENT | PLACEMENT_WITH_REALS => "PLACEMENT",
        TEXT => "TEXT",
        RECTANGLE => "RECTANGLE",
        POLYGON => "POLYGON",
        PATH => "PATH",
        TRAPEZOID | TRAPEZOID_A | TRAPEZOID_B => "TRAPEZOID",
        CTRAPEZOID => "CTRAPEZOID",
        CIRCLE => "CIRCLE",
        PROPERTY | PROPERTY_AGAIN => "PROPERTY",
        XNAME | XNAME_WITH_NUMBER => "XNAME",
        XELEMENT => "XELEMENT",
        XGEOMETRY => "XGEOMETRY",
        CBLOCK => "CBLOCK",
        _ => return None,
    })
}

/// Whether these bytes can be the name of a cell. It has no greatest length.
fn is_name(bytes: &[u8]) -> bool {
    !bytes.is_empty() && bytes.iter().all(u8::is_ascii_graphic)
}

/// The characters that a text can have, which are those of a cell name and the space.
fn is_printable(bytes: &[u8]) -> bool {
    bytes.iter().all(|byte| matches!(byte, b' '..=b'~'))
}

/// Explicit identity and layer mapping for an OASIS export.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OasisOptions {
    /// Exactly one root cell, whose reachable layout hierarchy is exported.
    pub top_cells: Vec<CellId>,
    /// Complete mapping for every native layer used by the exported shapes. For labels, `datatype` is the OASIS text
    /// type.
    pub layer_map: BTreeMap<LayerId, GdsLayer>,
}

/// Write a layout and every cell under it as OASIS 1.0. See [`encode_oasis`].
pub fn write_oasis<W: Write>(database: &Database, options: &OasisOptions, mut output: W) -> Result<()> {
    let bytes = encode_oasis(database, options)?;
    output.write_all(&bytes).map_err(|error| Refusal::io(WHAT, error.to_string()))
}

/// The bytes of an OASIS file with a layout and every cell under it.
///
/// The rules are those of [`crate::encode_gds`]: one top cell, an explicit layer for every shape, and a refusal for nets,
/// ports and instance parameters, which the format has no place for. Cell names need printable ASCII characters without
/// spaces, and labels can also have spaces. There is no limit on the length of a name or on the number of points, and
/// coordinates can have the full 64 bits. Only a polygon is refused if it is so large that twice its area does not fit in
/// 128 bits. [`read_oasis`] has a limit on its memory, and refuses the file of a design in which labels repeat long texts
/// to more than about 500 million characters.
///
/// The grid is 1 nm. If a wire has an odd width, it is half a nanometre for the whole file, because the format
/// has half the width of a path. Round ends, which the format does not have, are written as a
/// circle at each end of the path. An array of one row or one column keeps only the distance that it uses. The
/// format has a single column only straight up, so any other one is written as a single row with the same placements. An
/// array of one placement is written as a plain placement.
///
/// Coordinates are relative, repeated values are left out, arrays are repetitions, and the content of each cell is
/// compressed if that makes it smaller. The file ends with a CRC-32. The same design always gives the same bytes.
pub fn encode_oasis(database: &Database, options: &OasisOptions) -> Result<Vec<u8>> {
    let [cell_id] = options.top_cells.as_slice() else {
        return Err(Refusal::unsupported(WHAT, format!("{} top cells, expected exactly one", options.top_cells.len())));
    };
    let top = export::layout(WHAT, database, *cell_id)?;
    let cells = export::reachable(WHAT, database, top)?;
    let has_odd_width = |shape: &Shape| matches!(&shape.geometry, Geometry::Path(path) if path.width % 2 != 0);
    let is_halved = cells.iter().any(|(_, view)| view.shapes.values().any(has_odd_width));
    let numbers: BTreeMap<CellId, u64> = cells.iter().zip(0..).map(|((_, view), number)| (view.cell, number)).collect();

    let mut file = Encoder::default();
    file.bytes.extend_from_slice(MAGIC);
    file.unsigned(START);
    file.string(VERSION);
    // The real number of steps in a micrometre, as a whole number (type 0).
    file.unsigned(0u8);
    file.unsigned(if is_halved { 2 * NANOMETRES_PER_MICROMETRE } else { NANOMETRES_PER_MICROMETRE });
    // The offsets of the name tables are in END.
    file.unsigned(1u8);

    let mut used = Used::new(WHAT, &options.layer_map);
    let cell_names = file.bytes.len();
    for (name, view) in &cells {
        used.cell("OASIS cell", name, view)?;
        if !is_name(name.as_bytes()) {
            return Err(Refusal::unsupported(WHAT, format!("cell name {name:?} must have printable ASCII characters and no spaces")));
        }
        file.unsigned(CELLNAME);
        file.string(name.as_bytes());
    }
    let mut texts = Texts::default();
    // An import takes no more memory than the size of a file justifies, so this counts in the same way.
    let (mut held, mut expanded) = (0u64, 0u64);
    for ((name, view), number) in cells.iter().zip(0u64..) {
        held = held.saturating_add(CELL_BYTES + NAME_BYTES + name.len() as u64);
        let steps = if is_halved { 2 } else { 1 };
        let mut cell = CellWriter::new(steps, &mut used, &mut texts, Budget { before: file.bytes.len() as u64, held });
        for shape in view.shapes.values() {
            cell.write_shape(shape)?;
        }
        for instance in view.instances.values() {
            let &master = numbers
                .get(&instance.master)
                .ok_or_else(|| Refusal::invalid(WHAT, format!("instance {:?} places a cell without a layout", instance.id)))?;
            cell.write_instance(instance, master)?;
        }
        file.unsigned(CELL_BY_NUMBER);
        file.unsigned(number);
        held = cell.budget.held;
        let content = cell.content.bytes;
        let block = compressed(&content);
        let sum = expanded.saturating_add(content.len() as u64);
        let read = (file.bytes.len() + block.len()) as u64;
        // The few compressed bytes of a large and very regular cell may not justify what its shapes take.
        if block.len() < content.len() && HELD.has(held.into(), read) && EXPANDED.has(sum.into(), read) {
            expanded = sum;
            file.bytes.extend(block);
        } else {
            file.bytes.extend(content);
        }
    }
    let strings = file.bytes.len();
    for text in &texts.in_order {
        file.unsigned(TEXTSTRING);
        file.string(text.as_bytes());
    }
    write_end(&mut file, cell_names, if texts.in_order.is_empty() { 0 } else { strings });
    Ok(file.bytes)
}

/// A `CBLOCK` record that expands to these bytes.
fn compressed(content: &[u8]) -> Vec<u8> {
    let bytes = compress_to_vec(content, COMPRESSION_LEVEL);
    let mut block = Encoder::default();
    block.unsigned(CBLOCK);
    // DEFLATE.
    block.unsigned(0u8);
    block.unsigned(content.len() as u64);
    block.unsigned(bytes.len() as u64);
    block.bytes.extend(bytes);
    block.bytes
}

/// Write the last record, with the places of the tables of cell names and text strings. A place of 0 stands for no table.
fn write_end(file: &mut Encoder, cell_names: usize, strings: usize) {
    let start = file.bytes.len();
    file.unsigned(END);
    for offset in [cell_names, strings, 0, 0, 0, 0] {
        // All names of a kind are in their table, and all other records use their numbers.
        file.unsigned(u64::from(offset != 0));
        file.unsigned(offset as u64);
    }
    // The string fills the record up to its size. What follows it is the number of the scheme and the check value. The
    // offsets have at most 24 bytes, so the string has more than 127 and its length takes two bytes.
    let length = END_BYTES - (file.bytes.len() - start) - 2 - 1 - 4;
    file.string(&vec![0; length]);
    file.unsigned(CRC32);
    let mut check = Check::new();
    check.add(file.bytes.get(MAGIC.len()..).unwrap_or_default());
    file.bytes.extend(check.crc32().to_le_bytes());
}

/// A sum that may not pass a limit, which grows with the number of bytes read from the file.
struct Allowance {
    base: u64,
    per_byte: u64,
}

/// What an import may hold in memory. A record has at least two bytes. So only a file that repeats its content or is
/// compressed can need more than the second number allows. Tests have a smaller first number, to stay small.
const HELD: Allowance = Allowance { base: if cfg!(test) { 1 << 24 } else { 1 << 30 }, per_byte: 256 };
/// What the `CBLOCK` records of a file may expand to.
const EXPANDED: Allowance = Allowance { base: if cfg!(test) { 1 << 20 } else { 1 << 28 }, per_byte: 64 };

impl Allowance {
    fn has(&self, sum: u128, read: u64) -> bool {
        sum <= u128::from(self.base) + u128::from(self.per_byte) * u128::from(read)
    }
}

/// About what a shape with some points takes in memory until an import has made it a part of a design. In a session, a
/// rectangle took 220 bytes at the peak, a wire of two points 320, and a placement 410.
fn shape_bytes(points: usize) -> u64 {
    256 + POINT_BYTES * points as u64
}
/// The same for a point, with the check that an outline does not cross itself. The points of an outline that loses some
/// are counted once more. A list can be used again in two bytes, and what is removed each time takes time but no memory.
const POINT_BYTES: u64 = 96;
/// The same for a character of a label. A session has an imported layout twice for a while.
const LABEL_CHARACTER_BYTES: u64 = 2;
/// The same for a placement, a cell and a name, the last two without their characters.
const PLACEMENT_BYTES: u64 = 512;
const CELL_BYTES: u64 = 1024;
const NAME_BYTES: u64 = 128;
/// What a point takes while an outline that touches itself is divided. Such an outline takes up to ten seconds for a
/// million points, so this is held to the end of the import to limit the time as well.
const DIVIDED_BYTES: u64 = 512;
/// What an entry of a point list or of a repetition takes.
const VECTOR_BYTES: u64 = size_of::<Vector>() as u64;

#[cfg(test)]
mod tests;
