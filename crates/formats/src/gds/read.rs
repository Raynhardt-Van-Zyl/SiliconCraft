use std::collections::BTreeMap;
use std::fmt::Display;
use std::io::{ErrorKind, Read};

use siliconcraft_database::{Database, Geometry, LibraryId, ViewKind};
use siliconcraft_geometry::{AngleClass, Point, Polygon};
use siliconcraft_pdk::{GdsLayer, LayerId};

use super::{
    BGNLIB, BGNSTR, BOUNDARY, DATATYPE, DATES, ENDEL, ENDLIB, ENDSTR, HEADER, LAYER, LIBNAME, MAX_LAYER_VALUE, MAX_NAME_BYTES, MAX_VERTICES,
    ONE_NM_UNITS, RELEASE_6, STRNAME, STRUCTURE_PUNCTUATION, UNITS, XY, valid_name,
};
use crate::{ImportReport, Refusal, Result};

const WHAT: &str = "formats::read_gds";
const RECORD_NAMES: &[(u16, &str)] = &[
    (HEADER, "HEADER"),
    (BGNLIB, "BGNLIB"),
    (LIBNAME, "LIBNAME"),
    (UNITS, "UNITS"),
    (ENDLIB, "ENDLIB"),
    (BGNSTR, "BGNSTR"),
    (STRNAME, "STRNAME"),
    (ENDSTR, "ENDSTR"),
    (BOUNDARY, "BOUNDARY"),
    (LAYER, "LAYER"),
    (DATATYPE, "DATATYPE"),
    (XY, "XY"),
    (ENDEL, "ENDEL"),
];

/// Import one flat Release 6 GDSII structure into the destination library as a new layout cell.
///
/// Supports simple Manhattan boundaries with up to 199 vertices and signed 32-bit coordinates.
/// Requires the conventional 1 nm database grid and micrometre user units. The supplied layer
/// map must map every used GDSII pair to a distinct native layer. Source library names and dates
/// are stream metadata. The stream must end immediately after `ENDLIB`.
///
/// Any refusal leaves the destination database intact.
pub fn read_gds<R: Read>(input: R, database: &mut Database, library: LibraryId, layer_map: &BTreeMap<GdsLayer, LayerId>) -> Result<ImportReport> {
    let mut stream = Stream { input, offset: 0 };
    let name = read_structure_start(&mut stream)?;
    let mut staged = database.clone();
    let cell = staged.create_cell(library, &name)?;
    let view = staged.add_view(cell, ViewKind::Layout)?;
    let mut used_layers = BTreeMap::new();
    loop {
        let element = stream.record()?;
        if element.code == ENDSTR {
            element.fixed::<0>()?;
            break;
        }
        element.expect(BOUNDARY)?.fixed::<0>()?;
        let pair = GdsLayer { layer: layer_value(&stream.expect(LAYER)?)?, datatype: layer_value(&stream.expect(DATATYPE)?)? };
        let layer = layer_map.get(&pair).copied().ok_or_else(|| element.invalid(format_args!("unmapped GDSII pair {pair:?}")))?;
        if let Some(previous) = used_layers.insert(layer, pair)
            && previous != pair
        {
            return Err(element.invalid(format_args!("GDSII pairs {previous:?} and {pair:?} both map to {layer:?}")));
        }
        let polygon = polygon(&stream.expect(XY)?)?;
        stream.expect(ENDEL)?.fixed::<0>()?;
        staged.insert_shape(view, layer, Geometry::Polygon(polygon))?;
    }
    let end = stream.record()?;
    if end.code == BGNSTR {
        end.fixed::<{ DATES.len() }>()?;
        return Err(end.unsupported("multiple structures"));
    }
    end.expect(ENDLIB)?.fixed::<0>()?;
    stream.finish()?;

    *database = staged;
    Ok(ImportReport { cells: vec![cell], ..ImportReport::default() })
}

fn read_structure_start<R: Read>(stream: &mut Stream<R>) -> Result<String> {
    let header = stream.expect(HEADER)?;
    let version = i16::from_be_bytes(header.fixed::<2>()?);
    if version != RELEASE_6 {
        return Err(header.unsupported(format_args!("GDSII version {version}, expected Release 6")));
    }
    stream.expect(BGNLIB)?.fixed::<{ DATES.len() }>()?;
    // Release 6 source library names may include a file extension such as `.DB`.
    name(&stream.expect(LIBNAME)?, "library", b"_.")?;
    check_units(&stream.expect(UNITS)?)?;
    let structure = stream.record()?;
    if structure.code == ENDLIB {
        structure.fixed::<0>()?;
        return Err(structure.unsupported("a library without a structure"));
    }
    structure.expect(BGNSTR)?.fixed::<{ DATES.len() }>()?;
    name(&stream.expect(STRNAME)?, "structure", STRUCTURE_PUNCTUATION)
}

fn name(record: &Record, kind: &str, punctuation: &[u8]) -> Result<String> {
    let bytes = record.payload.strip_suffix(&[0]).unwrap_or(&record.payload);
    if !valid_name(bytes, punctuation) {
        return Err(
            record.invalid(format_args!("{kind} name must have 1 to {MAX_NAME_BYTES} ASCII letters, digits, or {}", punctuation.escape_ascii()))
        );
    }
    String::from_utf8(bytes.to_vec()).map_err(|error| record.invalid(error))
}

fn check_units(record: &Record) -> Result<()> {
    let payload = record.fixed::<16>()?;
    for (actual, expected) in payload.as_chunks::<8>().0.iter().zip(ONE_NM_UNITS.as_chunks::<8>().0) {
        if actual[0] & 0x80 != 0 || actual[1] & 0xf0 == 0 {
            return Err(record.invalid("UNITS must contain positive, normalized Real8 values"));
        }
        // Powers of 16 cannot represent these decimal units exactly. Both nominal codes
        // lie inside their exponent range, so an adjacent code changes only the mantissa.
        // Accept that one step in either direction for rounding through other number
        // representations. Never apply fractional scaling to the integer coordinates.
        if u64::from_be_bytes(*actual).abs_diff(u64::from_be_bytes(*expected)) > 1 {
            return Err(record.unsupported("UNITS other than a 1 nm database grid with micrometre user units"));
        }
    }
    Ok(())
}

fn layer_value(record: &Record) -> Result<u16> {
    let value = i16::from_be_bytes(record.fixed::<2>()?);
    u16::try_from(value)
        .ok()
        .filter(|&value| value <= MAX_LAYER_VALUE)
        .ok_or_else(|| record.invalid(format_args!("layer and datatype numbers must be in 0..={MAX_LAYER_VALUE}, found {value}")))
}

fn polygon(record: &Record) -> Result<Polygon> {
    let (pairs, remainder) = record.payload.as_chunks::<8>();
    if !remainder.is_empty() || pairs.len() < 4 {
        return Err(record.invalid("XY must contain at least four complete coordinate pairs"));
    }
    if pairs.len() > MAX_VERTICES + 1 {
        return Err(record.unsupported(format_args!("a BOUNDARY supports at most {MAX_VERTICES} vertices")));
    }
    let mut points: Vec<_> = pairs
        .iter()
        .map(|&[a, b, c, d, e, f, g, h]| Point { x: i32::from_be_bytes([a, b, c, d]).into(), y: i32::from_be_bytes([e, f, g, h]).into() })
        .collect();
    if points.first() != points.last() {
        return Err(record.invalid("BOUNDARY is missing its closing coordinate"));
    }
    if points.windows(2).any(|edge| edge[0] == edge[1]) {
        return Err(record.invalid("BOUNDARY contains a zero-length edge"));
    }
    points.truncate(points.len() - 1);
    let mut polygon = Polygon { points };
    let area = polygon.signed_area2()?;
    if area == 0 || !polygon.is_simple()? {
        return Err(record.invalid("BOUNDARY is a degenerate or non-simple polygon"));
    }
    if polygon.angle_class()? != AngleClass::Manhattan {
        return Err(record.unsupported("a non-Manhattan BOUNDARY"));
    }
    if area < 0 {
        polygon.points[1..].reverse();
    }
    Ok(polygon)
}

struct Stream<R> {
    input: R,
    offset: u64,
}

impl<R: Read> Stream<R> {
    fn record(&mut self) -> Result<Record> {
        let offset = self.offset;
        let mut header = [0; 4];
        self.read_complete(&mut header, "record header")?;
        let [a, b, c, d] = header;
        let length = u16::from_be_bytes([a, b]);
        let code = u16::from_be_bytes([c, d]);
        if length < 4 || !length.is_multiple_of(2) {
            return Err(Refusal::invalid(WHAT, format!("at byte {offset}, record {code:#06x} has invalid length {length}")));
        }
        let mut payload = vec![0; usize::from(length) - 4];
        self.read_complete(&mut payload, "record payload")?;
        self.offset = offset.checked_add(u64::from(length)).ok_or(Refusal::overflow(WHAT))?;
        Ok(Record { offset, code, payload })
    }

    fn expect(&mut self, code: u16) -> Result<Record> {
        let record = self.record()?;
        record.expect(code)?;
        Ok(record)
    }

    fn read_complete(&mut self, bytes: &mut [u8], description: &str) -> Result<()> {
        self.input.read_exact(bytes).map_err(|error| {
            if error.kind() == ErrorKind::UnexpectedEof {
                Refusal::invalid(WHAT, format!("at byte {}, truncated {description}", self.offset))
            } else {
                Refusal::io(WHAT, format!("at byte {}, reading {description} failed ({error})", self.offset))
            }
        })
    }

    fn finish(&mut self) -> Result<()> {
        loop {
            match self.input.read(&mut [0]) {
                Ok(0) => return Ok(()),
                Ok(_) => return Err(Refusal::invalid(WHAT, format!("at byte {}, trailing data after ENDLIB", self.offset))),
                Err(error) if error.kind() == ErrorKind::Interrupted => {}
                Err(error) => return Err(Refusal::io(WHAT, format!("at byte {}, checking the end of the stream failed ({error})", self.offset))),
            }
        }
    }
}

struct Record {
    offset: u64,
    code: u16,
    payload: Vec<u8>,
}

impl Record {
    fn expect(&self, expected: u16) -> Result<&Self> {
        if self.code == expected {
            return Ok(self);
        }
        let expected_name = RECORD_NAMES.iter().find(|&&(code, _)| code == expected).map_or("record", |&(_, name)| name);
        let found_type = self.code >> 8;
        match RECORD_NAMES.iter().find(|&&(code, _)| code >> 8 == found_type) {
            Some(&(code, name)) if self.code != code => {
                Err(self.invalid(format_args!("{name} has the wrong payload type in record {:#06x}", self.code)))
            }
            Some(&(_, name)) => Err(self.invalid(format_args!("expected {expected_name}, found {name}"))),
            None => {
                let name = match found_type {
                    0x09 => "PATH",
                    0x0a => "SREF",
                    0x0b => "AREF",
                    0x0c => "TEXT",
                    0x15 => "NODE",
                    0x26 => "ELFLAGS",
                    0x2b => "PROPATTR",
                    0x2c => "PROPVALUE",
                    0x2d => "BOX",
                    0x2f => "PLEX",
                    _ => "record",
                };
                Err(self.unsupported(format_args!("{name} {:#06x} where {expected_name} was required", self.code)))
            }
        }
    }

    fn fixed<const SIZE: usize>(&self) -> Result<[u8; SIZE]> {
        self.payload
            .as_slice()
            .try_into()
            .map_err(|_| self.invalid(format_args!("record {:#06x} needs a {SIZE}-byte payload, found {}", self.code, self.payload.len())))
    }

    fn invalid(&self, message: impl Display) -> Refusal {
        Refusal::invalid(WHAT, format!("at byte {}, {message}", self.offset))
    }

    fn unsupported(&self, message: impl Display) -> Refusal {
        Refusal::unsupported(WHAT, format!("at byte {}, {message}", self.offset))
    }
}

#[cfg(test)]
mod tests;
