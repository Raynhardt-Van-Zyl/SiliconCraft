use std::collections::BTreeMap;
use std::io::Read;

use siliconcraft_database::{CellId, Database, Geometry, LibraryId, ViewKind};
use siliconcraft_geometry::Point;
use siliconcraft_pdk::{GdsLayer, LayerId};

use super::*;
use crate::findings::{Finding, Findings, Place, shown};
use crate::layers::Layers;
use crate::scale::{Scale, is_near};
use crate::{ImportReport, references};

mod elements;
mod figures;
mod lists;
mod names;
mod source;

use elements::{Drawn, Modal, Placement, RoundEnds};
use names::{Masters, Name, Table};
use source::{Real, Source};

const WHAT: &str = "formats::read_oasis";
const EMPTY_TEXT: &str = "an empty text, which has no native label";

/// How far a unit in floating point may be from the fraction it stands for, as a power of two of its value. A division
/// or two in double precision add at most 2^-53 each.
const TOLERANCE_BITS: u32 = 50;
/// The longest part of an unknown version that a refusal shows.
const VERSION_BYTES: u64 = 40;

/// Import the cells of an OASIS file as editable layout cells in the destination library.
///
/// The names and layers follow the rules of [`crate::read_gds`]: names are printable ASCII characters without spaces, and
/// `layer_map` gives each used pair of a layer and a datatype, or of a text layer and a text type, a native layer.
/// No two of them may share one. The cells can be compressed, and names can come after their use.
///
/// - `RECTANGLE` becomes a rectangle, and `POLYGON` a counter-clockwise polygon that starts at the same point. One that
///   touches itself becomes rectangles or simple polygons, as in a GDSII import.
/// - `PATH` becomes a wire. Both ends flush, both with half the width, and any other pair of ends keep their meaning. The
///   format has no round ends. An export writes them as two circles after the path, one at each end with the
///   radius of the path, and exactly this is read back as a wire with round ends. It covers the same area.
/// - `TRAPEZOID` and all types of `CTRAPEZOID` become polygons, or rectangles where they are one.
/// - `TEXT` becomes a label.
/// - `PLACEMENT` becomes an instance, mirrored before it is turned, as in GDSII. A repetition with even steps becomes an
///   array.
/// - A repetition of anything else, or with uneven steps, becomes copies.
///
/// These are refused, because the design cannot hold them exactly: any other `CIRCLE`, `XGEOMETRY`, a magnification other
/// than 1, an angle other than a quarter turn, a shape without area, an empty label, a coordinate
/// that is not a whole number of nanometres, a layer or datatype above 65535, and the placement of a cell that the file
/// does not have, which the format allows.
///
/// [`ImportReport::unsupported`] counts what was read and not kept: properties and their names, `LAYERNAME`,
/// `XNAME`, `XELEMENT`, and names without use. Of these, only the form is checked. [`ImportReport::warnings`] has what
/// the design holds in another way.
///
/// The `END` record must have its 256 bytes and be the last. The CRC-32 or the checksum is checked if there is one.
/// The offsets of the name tables are not used, because the file is read from start to end.
///
/// A small file can describe a huge layout, so an import may hold about 1 GiB plus 256 bytes for each byte of
/// the file, and `CBLOCK` records may expand to 256 MiB plus 64 times the size of the file. So a small file can repeat a
/// rectangle about 4 million times. Beyond that it is refused before the memory is taken. Any refusal leaves the
/// destination database intact.
pub fn read_oasis<R: Read>(input: R, database: &mut Database, library: LibraryId, layer_map: &BTreeMap<GdsLayer, LayerId>) -> Result<ImportReport> {
    let mut source = Source::new(input);
    let start = read_start(&mut source)?;
    let mut reader = Reader {
        source,
        findings: Findings::new("OASIS"),
        layers: Layers::new("OASIS", layer_map),
        scale: start.scale,
        modal: Modal::default(),
        owner: "START",
        cell_names: Table::default(),
        strings: Table::default(),
        labels: BTreeMap::new(),
        cells: Vec::new(),
        ends: None,
    };
    while reader.read_record().map_err(|refusal| reader.source.locate_overflow(refusal))? {}
    reader.read_end(start.offsets_in_end)?;

    let mut staged = database.clone();
    let cells = reader.build(&mut staged, library)?;
    *database = staged;
    let (mut warnings, unsupported) = reader.findings.report();
    if !start.scale.is_one() {
        warnings.push(format!("coordinates were converted exactly from a grid of {}", start.scale));
    }
    Ok(ImportReport { cells, warnings, unsupported })
}

struct Start {
    scale: Scale,
    offsets_in_end: bool,
}

fn read_start<R: Read>(source: &mut Source<R>) -> Result<Start> {
    if source.bytes(MAGIC.len() as u64).ok().as_deref() != Some(MAGIC) {
        return Err(source.invalid("it does not begin with the bytes that every OASIS file begins with"));
    }
    source.start_check();
    if source.next_record()? != START {
        return Err(source.invalid("the first record must be START"));
    }
    let length = source.count()?;
    let version = source.bytes(length.min(VERSION_BYTES))?;
    if version != VERSION {
        return Err(source.unsupported(format_args!("version {}, expected 1.0", shown(&String::from_utf8_lossy(&version)))));
    }
    let scale = read_unit(source)?;
    let offsets_in_end = match source.count()? {
        0 => false,
        1 => true,
        other => return Err(source.invalid(format_args!("the offset flag {other}, expected 0 or 1"))),
    };
    if !offsets_in_end {
        read_table_offsets(source)?;
    }
    Ok(Start { scale, offsets_in_end })
}

/// Read how many steps of the grid a micrometre has. A fraction is taken exactly, and a floating-point number as the
/// one that it was rounded from.
fn read_unit<R: Read>(source: &mut Source<R>) -> Result<Scale> {
    let (scale, shown) = match source.real()? {
        Real::Fraction { negative: false, above, below } if above > 0 => {
            // The step is 1000 * below / above nanometres. In lowest terms, only equal fractions have equal parts.
            let step = below.checked_mul(NANOMETRES_PER_MICROMETRE).map(|below| {
                let divisor = common_divisor(below, above);
                (below / divisor, above / divisor)
            });
            (step.and_then(|(steps, parts)| Scale::of(steps, parts, |a, b| a == b)), format!("{above}/{below}"))
        }
        Real::Float(value) if value > 0.0 && value.is_finite() => (step_of_float(value), value.to_string()),
        _ => return Err(source.invalid("the unit must be a positive number")),
    };
    scale.ok_or_else(|| {
        source.unsupported(format_args!(
            "a unit of {shown} grid steps for a micrometre; a step must be a whole number of nanometres (1 to 1000000000) or a whole \
             fraction of one (1/2 to 1/1000000)"
        ))
    })
}

fn common_divisor(mut a: u128, mut b: u128) -> u128 {
    while b != 0 {
        (a, b) = (b, a % b);
    }
    a.max(1)
}

fn step_of_float(steps_per_micrometre: f64) -> Option<Scale> {
    // A normal number is 1.fraction * 2^exponent. All units that can be read are normal.
    let bits = steps_per_micrometre.to_bits();
    let exponent = i32::try_from(bits >> 52).ok().filter(|&exponent| exponent != 0)? - 1023 - 52;
    let mantissa = u128::from(bits & ((1 << 52) - 1) | 1 << 52);
    let shift = exponent.unsigned_abs();
    // Both sides stay below 2^128.
    let (above, below) = match exponent {
        ..0 if shift <= 117 => (NANOMETRES_PER_MICROMETRE << shift, mantissa),
        0.. if shift <= 74 => (NANOMETRES_PER_MICROMETRE, mantissa << shift),
        _ => return None,
    };
    Scale::of(above, below, is_near::<TOLERANCE_BITS>)
}

/// The places of the six name tables. They help a program that looks for one cell, and not one that reads them all.
fn read_table_offsets<R: Read>(source: &mut Source<R>) -> Result<()> {
    for _ in 0..NAME_TABLES {
        let (strict, _) = (source.count()?, source.count()?);
        if strict > 1 {
            return Err(source.invalid(format_args!("the flag {strict} of a table offset, expected 0 or 1")));
        }
    }
    Ok(())
}

/// What the file has for a cell. It becomes one when all names are known.
struct Draft {
    place: Place,
    name: Name,
    shapes: Vec<(LayerId, Drawn)>,
    placements: Vec<Placement>,
}

struct Reader<'a, R> {
    source: Source<R>,
    findings: Findings,
    layers: Layers<'a>,
    scale: Scale,
    modal: Modal,
    /// The record that a `PROPERTY` belongs to.
    owner: &'static str,
    cell_names: Table,
    strings: Table,
    /// The numbers of text strings in use, with the first record that has them.
    labels: BTreeMap<u64, Place>,
    /// The cells so far. The last one is being read if [`Source::cell`] is set.
    cells: Vec<Draft>,
    ends: Option<RoundEnds>,
}

impl<R: Read> Reader<'_, R> {
    /// Read one record, and return whether there are more.
    fn read_record(&mut self) -> Result<bool> {
        let record = self.source.next_record()?;
        if self.source.place.inside.is_some() && matches!(record, START | END | CELL_BY_NUMBER | CELL_BY_NAME | CBLOCK) {
            return Err(self.source.invalid("it must not be in a CBLOCK"));
        }
        match record {
            // These are not a part of what is around them.
            PAD => return Ok(true),
            CBLOCK => return self.source.open_block().map(|()| true),
            PROPERTY => return self.read_property().map(|()| true),
            PROPERTY_AGAIN => return self.repeat_property().map(|()| true),
            CIRCLE => {}
            _ => self.finish_ends()?,
        }
        self.owner = self.source.record;
        match record {
            START => return Err(self.source.invalid("a second one")),
            END => {
                self.source.cell = None;
                return Ok(false);
            }
            CELLNAME..=TEXT_LAYERNAME | XNAME | XNAME_WITH_NUMBER => self.read_name(record)?,
            CELL_BY_NUMBER | CELL_BY_NAME => self.start_cell(record)?,
            _ if self.source.cell.is_none() => return Err(self.source.invalid("it is not in a cell")),
            XYABSOLUTE => self.modal.relative = false,
            XYRELATIVE => self.modal.relative = true,
            PLACEMENT | PLACEMENT_WITH_REALS => self.read_placement(record == PLACEMENT_WITH_REALS)?,
            TEXT => self.read_text()?,
            RECTANGLE => self.read_rectangle()?,
            POLYGON => self.read_polygon()?,
            PATH => self.read_path()?,
            TRAPEZOID..=TRAPEZOID_B => self.read_trapezoid(record)?,
            CTRAPEZOID => self.read_compact_trapezoid()?,
            CIRCLE => self.read_circle()?,
            XELEMENT => {
                self.source.count()?;
                self.source.skip_string()?;
                self.not_kept(self.source.record, None);
            }
            _ => return Err(self.source.unsupported("a shape whose meaning only the program knows that wrote it")),
        }
        Ok(true)
    }

    /// Forget what the records so far left for later ones, as the start of each cell and each name do.
    fn leave_cell(&mut self) {
        self.source.cell = None;
        self.modal = Modal::default();
    }

    fn start_cell(&mut self, record: u64) -> Result<()> {
        self.leave_cell();
        self.source.hold(1, CELL_BYTES, "cells")?;
        let name = if record == CELL_BY_NUMBER { Name::Number(self.source.count()?) } else { Name::Text(read_cell_name(&mut self.source)?.into()) };
        self.source.cell = Some(match (&name, self.cell_names.get(&name)) {
            (_, Some(text)) => described(&text),
            // The table can come after the cells.
            (Name::Number(number), None) => format!("the cell with the number {number}"),
            (Name::Text(text), None) => described(text),
        });
        self.cells.push(Draft { place: self.source.place, name, shapes: Vec::new(), placements: Vec::new() });
        Ok(())
    }

    fn read_name(&mut self, record: u64) -> Result<()> {
        self.leave_cell();
        let has_number =
            matches!(record, CELLNAME_WITH_NUMBER | TEXTSTRING_WITH_NUMBER | PROPNAME_WITH_NUMBER | PROPSTRING_WITH_NUMBER | XNAME_WITH_NUMBER);
        match record {
            CELLNAME..=TEXTSTRING_WITH_NUMBER => {
                self.source.hold(1, NAME_BYTES, "names")?;
                let is_cell = record <= CELLNAME_WITH_NUMBER;
                let name = if is_cell {
                    read_cell_name(&mut self.source)?
                } else {
                    self.source.text("a text string", is_printable, "printable ASCII characters")?
                };
                let number = if has_number { Some(self.source.count()?) } else { None };
                let table = if is_cell { &mut self.cell_names } else { &mut self.strings };
                return table.add(&name, number, self.source.place).map_err(|reason| self.source.invalid(reason));
            }
            LAYERNAME | TEXT_LAYERNAME => {
                self.source.skip_string()?;
                for _ in 0..2 {
                    let bounds = match self.source.count()? {
                        0 => 0,
                        1..=3 => 1,
                        4 => 2,
                        other => return Err(self.source.invalid(format_args!("an interval of the undefined type {other}"))),
                    };
                    for _ in 0..bounds {
                        self.source.unsigned()?;
                    }
                }
            }
            _ => {
                if matches!(record, XNAME | XNAME_WITH_NUMBER) {
                    self.source.unsigned()?;
                }
                self.source.skip_string()?;
                if has_number {
                    self.source.unsigned()?;
                }
            }
        }
        self.not_kept(self.source.record, None);
        Ok(())
    }

    fn read_property(&mut self) -> Result<()> {
        let info = self.source.byte()?;
        let count = u64::from(info >> 4);
        if info & 0x04 != 0 {
            if info & 0x02 != 0 {
                self.source.unsigned().map(|_| ())?
            } else {
                self.source.skip_string()?
            }
            self.modal.has_property_name = true;
        }
        if info & 0x08 == 0 {
            let count = if count == 15 { self.source.count()? } else { count };
            for _ in 0..count {
                match self.source.count()? {
                    kind @ 0..=7 => self.source.real_of(kind).map(|_| ())?,
                    8 | 9 | 13..=15 => self.source.unsigned().map(|_| ())?,
                    10..=12 => self.source.skip_string()?,
                    other => return Err(self.source.invalid(format_args!("a value of the undefined type {other}"))),
                }
            }
            self.modal.has_property_values = true;
        } else if count != 0 {
            return Err(self.source.invalid("it has the values of the property before it and also a number of its own"));
        }
        self.repeat_property()
    }

    /// Count a property. The name and the values can be those of an earlier one.
    fn repeat_property(&mut self) -> Result<()> {
        if !self.modal.has_property_name || !self.modal.has_property_values {
            return Err(self.source.invalid("it leaves out a name or values that no property before it in the cell has"));
        }
        self.not_kept("PROPERTY", Some(self.owner));
        Ok(())
    }

    fn not_kept(&mut self, record: &'static str, element: Option<&'static str>) {
        self.note(Finding::NotKept { record, element });
    }

    fn note(&mut self, finding: Finding) {
        self.findings.add(finding, self.source.place, self.source.cell.as_deref());
    }

    fn read_end(&mut self, has_offsets: bool) -> Result<()> {
        if has_offsets {
            read_table_offsets(&mut self.source)?;
        }
        self.source.skip_string()?;
        let scheme = self.source.count()?;
        let check = self.source.check();
        let (name, is_right) = match scheme {
            0 => ("check", true),
            1 => ("CRC-32", check.is_crc32(u32::from_le_bytes(self.source.array()?))),
            2 => ("checksum", check.checksum32() == u32::from_le_bytes(self.source.array()?)),
            other => return Err(self.source.unsupported(format_args!("the undefined validation scheme {other}"))),
        };
        if !is_right {
            return Err(self.source.invalid(format_args!("the {name} is not that of the file, so the file is damaged")));
        }
        let length = self.source.offset() - self.source.place.byte;
        if length != END_BYTES as u64 {
            return Err(self.source.invalid(format_args!("it has {length} bytes instead of {END_BYTES}")));
        }
        self.source.expect_end_of_file()
    }

    /// Make the cells, now that every name and number is known.
    fn build(&mut self, database: &mut Database, library: LibraryId) -> Result<Vec<CellId>> {
        if self.cells.is_empty() {
            return Err(self.source.unsupported("a file without a cell"));
        }
        let mut cells = Vec::new();
        let mut by_name = BTreeMap::new();
        let mut views = Vec::new();
        for draft in std::mem::take(&mut self.cells) {
            self.source.move_to(draft.place, "CELL", None);
            let name = self.cell_names.get(&draft.name).ok_or_else(|| self.source.invalid("no CELLNAME has its number"))?;
            let cell = database.create_cell(library, &name).map_err(|refusal| match database.find_cell(library, &name) {
                // The database would show the whole name.
                Ok(_) => self.source.invalid(format_args!("a cell named {} already exists in this library", shown(&name))),
                Err(_) => self.source.locate(refusal),
            })?;
            let view = database.add_view(cell, ViewKind::Layout)?;
            self.source.move_to(draft.place, "CELL", Some(described(&name)));
            // Copies of a label share one string so far, and each gets its own now.
            let length = |drawn: &Drawn| if let Drawn::Label { text, .. } = drawn { self.strings.get(text).map_or(0, |text| text.len()) } else { 0 };
            let characters = draft.shapes.iter().fold(0u64, |sum, (_, drawn)| sum.saturating_add(length(drawn) as u64));
            self.source.hold(characters, LABEL_CHARACTER_BYTES, "characters in labels")?;
            for (layer, drawn) in draft.shapes {
                let geometry = match drawn {
                    Drawn::Shape(geometry) => geometry,
                    Drawn::Label { at, text } => self.label(at, &text)?,
                };
                database.insert_shape(view, layer, geometry).map_err(|refusal| self.source.locate(refusal))?;
            }
            cells.push(cell);
            by_name.insert(name.clone(), cell);
            views.push((view, name, draft.placements));
        }
        let mut masters = Masters::default();
        for (parent, name, placements) in views {
            self.source.cell = Some(described(&name));
            for (index, placement) in placements.into_iter().enumerate() {
                (self.source.place, self.source.record) = (placement.place, "PLACEMENT");
                let master = masters.find(&placement.master, || {
                    let name = self.cell_names.get(&placement.master).ok_or_else(|| self.source.invalid("no CELLNAME has the number of its cell"))?;
                    let missing = || self.source.unsupported(format_args!("the cell {}, which is not in the file", shown(&name)));
                    by_name.get(&name).copied().ok_or_else(missing)
                })?;
                references::place(database, parent, index + 1, master, placement.transform, placement.array)
                    .map_err(|refusal| self.source.locate(refusal))?;
            }
        }
        self.source.cell = None;
        for (_, name, place) in self.cell_names.records().filter(|(_, name, _)| !by_name.contains_key(*name)) {
            self.findings.add(Finding::NotKept { record: "CELLNAME without a CELL", element: None }, place, Some(&described(name)));
        }
        for (_, _, place) in self.strings.records().filter(|(number, ..)| !self.labels.contains_key(number)) {
            self.findings.add(Finding::NotKept { record: "TEXTSTRING without a TEXT", element: None }, place, None);
        }
        Ok(cells)
    }

    fn label(&mut self, at: Point, text: &Name) -> Result<Geometry> {
        let reason = match self.strings.get(text) {
            Some(text) if !text.is_empty() => return Ok(Geometry::Label { at, text: text.to_string() }),
            Some(_) => EMPTY_TEXT,
            None => "no TEXTSTRING has the number of its text",
        };
        if let Name::Number(number) = text
            && let Some(&place) = self.labels.get(number)
        {
            self.source.move_to(place, "TEXT", self.source.cell.clone());
        }
        Err(self.source.unsupported(reason))
    }
}

fn read_cell_name<R: Read>(source: &mut Source<R>) -> Result<String> {
    source.text("a cell name", is_name, "printable ASCII characters and no spaces")
}

fn described(cell: &str) -> String {
    format!("cell {}", shown(cell))
}

#[cfg(test)]
mod tests;
