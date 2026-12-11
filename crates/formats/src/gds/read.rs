use std::collections::BTreeMap;
use std::fmt::Display;
use std::io::{ErrorKind, Read};

use siliconcraft_database::{ArraySpec, Database, Geometry, LibraryId, ViewId, ViewKind};
use siliconcraft_geometry::{AngleClass, Point, Polygon, Rotation, Transform};
use siliconcraft_pdk::{GdsLayer, LayerId};

use super::{
    ABSOLUTE_TRANSFORM, ANGLE, AREF, BGNLIB, BGNSTR, BOUNDARY, COLROW, DATATYPE, DATES, ENDEL, ENDLIB, ENDSTR, HEADER, LAYER, LIBNAME, MAG,
    MAX_LAYER_VALUE, MAX_NAME_BYTES, MAX_VERTICES, ONE_NM_UNITS, REFLECT_X, RELEASE_6, SNAME, SREF, STRANS, STRNAME, STRUCTURE_PUNCTUATION,
    UNIT_MAGNIFICATION, UNITS, XY, orthogonal_pitches, valid_name,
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
    (SREF, "SREF"),
    (AREF, "AREF"),
    (LAYER, "LAYER"),
    (DATATYPE, "DATATYPE"),
    (XY, "XY"),
    (ENDEL, "ENDEL"),
    (SNAME, "SNAME"),
    (COLROW, "COLROW"),
    (STRANS, "STRANS"),
    (MAG, "MAG"),
    (ANGLE, "ANGLE"),
];

/// Import named Release 6 GDSII structures as editable layout cells in the destination library.
///
/// Supports simple Manhattan boundaries and `SREF`/`AREF` elements with unit magnification,
/// quarter-turn rotations, reflection and integer, orthogonal array pitches. References must name
/// a structure in this stream and may point forward. Requires the conventional 1 nm database grid
/// with micrometre user units and distinct native layers for every used GDSII pair. The stream must
/// end immediately after `ENDLIB`. Reported cells follow stream order.
///
/// Any refusal leaves the destination database intact.
pub fn read_gds<R: Read>(input: R, database: &mut Database, library: LibraryId, layer_map: &BTreeMap<GdsLayer, LayerId>) -> Result<ImportReport> {
    let mut stream = Stream { input, offset: 0 };
    read_library_header(&mut stream)?;
    let mut staged = database.clone();
    let mut structures = BTreeMap::new();
    let mut cells = Vec::new();
    let mut references = Vec::new();
    let mut used_layers = BTreeMap::new();
    loop {
        let begin = stream.record()?;
        if begin.code == ENDLIB {
            begin.fixed::<0>()?;
            if cells.is_empty() {
                return Err(begin.unsupported("a library without a structure"));
            }
            break;
        }
        begin.expect(BGNSTR)?.fixed::<{ DATES.len() }>()?;
        let source_name = stream.expect(STRNAME)?;
        let cell_name = name(&source_name, "structure", STRUCTURE_PUNCTUATION)?;
        if structures.contains_key(&cell_name) {
            return Err(source_name.invalid(format_args!("duplicate structure name {cell_name:?}")));
        }
        let cell = staged.create_cell(library, &cell_name).map_err(|error| with_offset(source_name.offset, error))?;
        let view = staged.add_view(cell, ViewKind::Layout)?;
        cells.push(cell);
        structures.insert(cell_name, cell);

        let first_reference = references.len();
        loop {
            let element = stream.record()?;
            match element.code {
                ENDSTR => {
                    element.fixed::<0>()?;
                    break;
                }
                SREF | AREF => references.push(read_reference(&mut stream, &element, view, references.len() - first_reference + 1)?),
                _ => {
                    let (layer, polygon) = read_boundary(&mut stream, &element, layer_map, &mut used_layers)?;
                    staged.insert_shape(view, layer, Geometry::Polygon(polygon))?;
                }
            }
        }
    }
    stream.finish()?;

    for reference in references {
        let master = structures
            .get(&reference.master)
            .copied()
            .ok_or_else(|| Refusal::invalid(WHAT, format!("at byte {}, unknown referenced structure {:?}", reference.offset, reference.master)))?;
        let name = format!("reference_{}", reference.index);
        let placed = match reference.array {
            Some(array) => staged.place_array_instance(reference.parent, master, &name, reference.transform, array),
            None => staged.place_instance(reference.parent, master, &name, reference.transform),
        };
        placed.map_err(|error| with_offset(reference.offset, error))?;
    }

    *database = staged;
    Ok(ImportReport { cells, ..ImportReport::default() })
}

fn with_offset(offset: u64, error: Refusal) -> Refusal {
    match error {
        Refusal::Invalid { reason, .. } => Refusal::invalid(WHAT, format!("at byte {offset}, {reason}")),
        other => other,
    }
}

fn read_library_header<R: Read>(stream: &mut Stream<R>) -> Result<()> {
    let header = stream.expect(HEADER)?;
    let version = i16::from_be_bytes(header.fixed::<2>()?);
    if version != RELEASE_6 {
        return Err(header.unsupported(format_args!("GDSII version {version}, expected Release 6")));
    }
    stream.expect(BGNLIB)?.fixed::<{ DATES.len() }>()?;
    // Release 6 source library names may include a file extension such as `.DB`.
    name(&stream.expect(LIBNAME)?, "library", b"_.")?;
    check_units(&stream.expect(UNITS)?)
}

fn read_boundary<R: Read>(
    stream: &mut Stream<R>,
    element: &Record,
    layer_map: &BTreeMap<GdsLayer, LayerId>,
    used_layers: &mut BTreeMap<LayerId, GdsLayer>,
) -> Result<(LayerId, Polygon)> {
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
    Ok((layer, polygon))
}

struct PendingReference {
    parent: ViewId,
    index: usize,
    offset: u64,
    master: String,
    transform: Transform,
    array: Option<ArraySpec>,
}

fn read_reference<R: Read>(stream: &mut Stream<R>, element: &Record, parent: ViewId, index: usize) -> Result<PendingReference> {
    element.fixed::<0>()?;
    let master = name(&stream.expect(SNAME)?, "structure reference", STRUCTURE_PUNCTUATION)?;
    let mut record = stream.record()?;
    let mut transform = Transform::default();
    if record.code == STRANS {
        let flags = u16::from_be_bytes(record.fixed::<2>()?);
        if flags & !(REFLECT_X | ABSOLUTE_TRANSFORM) != 0 {
            return Err(record.invalid("STRANS contains reserved bits"));
        }
        if flags & ABSOLUTE_TRANSFORM != 0 {
            return Err(record.unsupported("absolute STRANS magnification or rotation"));
        }
        transform.mirror_x = flags & REFLECT_X != 0;
        record = stream.record()?;
        if record.code == MAG {
            if record.real8()? != UNIT_MAGNIFICATION {
                return Err(record.unsupported("reference magnification other than 1"));
            }
            record = stream.record()?;
        }
        if record.code == ANGLE {
            transform.rotation = rotation(&record)?;
            record = stream.record()?;
        }
    }
    let array = if element.code == AREF {
        let [a, b, c, d] = record.expect(COLROW)?.fixed::<4>()?;
        let count = |bytes, axis| {
            let value = i16::from_be_bytes(bytes);
            u32::try_from(value)
                .ok()
                .filter(|&count| count > 0)
                .ok_or_else(|| record.invalid(format_args!("AREF {axis} count {value} must be positive")))
        };
        let (columns, rows) = (count([a, b], "column")?, count([c, d], "row")?);
        let xy = stream.expect(XY)?;
        let (points, remainder) = xy.payload.as_chunks::<8>();
        let [origin, column, row] = points else {
            return Err(xy.invalid("AREF XY needs exactly three coordinate pairs"));
        };
        if !remainder.is_empty() {
            return Err(xy.invalid("AREF XY needs exactly three coordinate pairs"));
        }
        transform.offset = point(*origin);
        let column_pitch = pitch(&xy, transform.offset, point(*column), columns)?;
        let row_pitch = pitch(&xy, transform.offset, point(*row), rows)?;
        if !orthogonal_pitches(column_pitch, row_pitch) {
            return Err(xy.unsupported("a nonorthogonal AREF lattice"));
        }
        Some(ArraySpec { columns, rows, column_pitch, row_pitch })
    } else {
        transform.offset = point(record.expect(XY)?.fixed::<8>()?);
        None
    };
    stream.expect(ENDEL)?.fixed::<0>()?;
    Ok(PendingReference { parent, index, offset: element.offset, master, transform, array })
}

fn pitch(record: &Record, origin: Point, endpoint: Point, count: u32) -> Result<Point> {
    // XY encodes a full count of pitches in the parent coordinate system.
    let count = i64::from(count);
    let (x, y) = (endpoint.x - origin.x, endpoint.y - origin.y);
    if x % count != 0 || y % count != 0 {
        return Err(record.unsupported("an AREF pitch that is not an integer number of nanometres"));
    }
    Ok(Point { x: x / count, y: y / count })
}

fn rotation(record: &Record) -> Result<Rotation> {
    let bytes = record.real8()?;
    if bytes == [0; 8] {
        return Ok(Rotation::R0);
    }
    // Real8 = signed mantissa * 2^(4 * (exponent - 64) - 56). Reduce exact integer degrees
    // modulo 360 without overflowing or rounding a fractional value to a quarter turn.
    let mantissa = u64::from_be_bytes(bytes) & 0x00ff_ffff_ffff_ffff;
    let shift = 4 * (i16::from(bytes[0] & 0x7f) - 64) - 56;
    let unsupported = || record.unsupported("a reference ANGLE that is not an exact quarter turn");
    let degrees = if shift < 0 {
        let bits = u32::from(shift.unsigned_abs());
        let whole = mantissa.checked_shr(bits).filter(|&whole| whole << bits == mantissa).ok_or_else(unsupported)?;
        whole % 360
    } else {
        (0..shift).fold(mantissa % 360, |degrees, _| (2 * degrees) % 360)
    };
    let degrees = if bytes[0] & 0x80 == 0 { degrees } else { (360 - degrees) % 360 };
    match degrees {
        0 => Ok(Rotation::R0),
        90 => Ok(Rotation::R90),
        180 => Ok(Rotation::R180),
        270 => Ok(Rotation::R270),
        _ => Err(unsupported()),
    }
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

fn point([a, b, c, d, e, f, g, h]: [u8; 8]) -> Point {
    Point { x: i32::from_be_bytes([a, b, c, d]).into(), y: i32::from_be_bytes([e, f, g, h]).into() }
}

fn polygon(record: &Record) -> Result<Polygon> {
    let (pairs, remainder) = record.payload.as_chunks::<8>();
    if !remainder.is_empty() || pairs.len() < 4 {
        return Err(record.invalid("XY must contain at least four complete coordinate pairs"));
    }
    if pairs.len() > MAX_VERTICES + 1 {
        return Err(record.unsupported(format_args!("a BOUNDARY supports at most {MAX_VERTICES} vertices")));
    }
    let mut points: Vec<_> = pairs.iter().copied().map(point).collect();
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

    fn real8(&self) -> Result<[u8; 8]> {
        let bytes = self.fixed::<8>()?;
        if bytes != [0; 8] && bytes[1] & 0xf0 == 0 {
            return Err(self.invalid("Real8 must use a normalized mantissa"));
        }
        Ok(bytes)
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
