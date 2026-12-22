//! GDSII Stream Format Release 6, from the public Calma manual translation:
//! <https://github.com/nescirem/GDSII_Stream_Format/blob/9b181ad6b57037acca16f6f69e23407fa06d74e4/README.md>

use std::cmp::Reverse;
use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Debug;
use std::io::Write;

use siliconcraft_database::{CellId, CellView, Database, Geometry, Instance, Shape, ShapeId, ViewKind};
use siliconcraft_geometry::{Path, PathEnd, Point, Polygon, Rotation};
use siliconcraft_pdk::{GdsLayer, LayerId};

use crate::{GdsLimits, GdsOptions, Refusal, Result};

mod outline;
mod read;

pub use read::read_gds;

const WHAT: &str = "formats::write_gds";
const RELEASE_6: i16 = 600;
/// A record length is an even 16-bit number that includes the four header bytes.
const MAX_PAYLOAD: usize = 65_530;
/// The most coordinate pairs one `XY` record holds.
const MAX_PAIRS: usize = MAX_PAYLOAD / 8;
const RELEASE_6_PAIRS: usize = 200;
const RELEASE_6_LABEL_BYTES: usize = 512;
const RELEASE_6_NAME_BYTES: usize = 32;
const RELEASE_6_LAYER: u16 = 63;
const LIBRARY_PUNCTUATION: &[u8] = b"_";
const STRUCTURE_PUNCTUATION: &[u8] = b"_$?";

// Each record code is the record type followed by its payload type.
const HEADER: u16 = 0x0002;
const BGNLIB: u16 = 0x0102;
const LIBNAME: u16 = 0x0206;
const UNITS: u16 = 0x0305;
const ENDLIB: u16 = 0x0400;
const BGNSTR: u16 = 0x0502;
const STRNAME: u16 = 0x0606;
const ENDSTR: u16 = 0x0700;
const BOUNDARY: u16 = 0x0800;
const PATH: u16 = 0x0900;
const SREF: u16 = 0x0a00;
const AREF: u16 = 0x0b00;
const TEXT: u16 = 0x0c00;
const LAYER: u16 = 0x0d02;
const DATATYPE: u16 = 0x0e02;
const WIDTH: u16 = 0x0f03;
const XY: u16 = 0x1003;
const ENDEL: u16 = 0x1100;
const SNAME: u16 = 0x1206;
const COLROW: u16 = 0x1302;
const TEXTTYPE: u16 = 0x1602;
const PRESENTATION: u16 = 0x1701;
const STRING: u16 = 0x1906;
const STRANS: u16 = 0x1a01;
const MAG: u16 = 0x1b05;
const ANGLE: u16 = 0x1c05;
const REFLIBS: u16 = 0x1f06;
const FONTS: u16 = 0x2006;
const PATHTYPE: u16 = 0x2102;
const GENERATIONS: u16 = 0x2202;
const ATTRTABLE: u16 = 0x2306;
const ELFLAGS: u16 = 0x2601;
const PROPATTR: u16 = 0x2b02;
const PROPVALUE: u16 = 0x2c06;
const BOX: u16 = 0x2d00;
const BOXTYPE: u16 = 0x2e02;
const PLEX: u16 = 0x2f03;
const BGNEXTN: u16 = 0x3003;
const ENDEXTN: u16 = 0x3103;
const STRCLASS: u16 = 0x3401;
const FORMAT: u16 = 0x3602;
const MASK: u16 = 0x3706;
const ENDMASKS: u16 = 0x3800;
const LIBDIRSIZE: u16 = 0x3902;
const SRFNAME: u16 = 0x3a06;
const LIBSECUR: u16 = 0x3b02;

const REFLECT_X: u16 = 0x8000;
const ABSOLUTE_TRANSFORM: u16 = 0x0006;
const UNIT_MAGNIFICATION: [u8; 8] = [0x41, 0x10, 0, 0, 0, 0, 0, 0];
const QUARTER_TURN_ANGLES: [[u8; 8]; 4] = [[0; 8], [0x42, 0x5a, 0, 0, 0, 0, 0, 0], [0x42, 0xb4, 0, 0, 0, 0, 0, 0], [0x43, 0x10, 0xe0, 0, 0, 0, 0, 0]];

// Both timestamps are 2000-01-01 00:00:00, with the year relative to 1900.
const DATES: [u8; 24] = [0, 100, 0, 1, 0, 1, 0, 0, 0, 0, 0, 0, 0, 100, 0, 1, 0, 1, 0, 0, 0, 0, 0, 0];
// Nearest GDSII base-16 Real8 encodings of 0.001 micrometres and 1e-9 metres per DBU.
const ONE_NM_UNITS: [u8; 16] = [0x3e, 0x41, 0x89, 0x37, 0x4b, 0xc6, 0xa7, 0xf0, 0x39, 0x44, 0xb8, 0x2f, 0xa0, 0x9b, 0x5a, 0x53];

/// Write a layout cell and its reachable masters as a Release 6 GDSII library.
///
/// [`encode_gds`] validates the entire stream before the first write. An I/O error can leave a
/// partial stream in `output`.
pub fn write_gds<W: Write>(database: &Database, options: &GdsOptions, mut output: W) -> Result<()> {
    let bytes = encode_gds(database, options)?;
    output.write_all(&bytes).map_err(|error| Refusal::io(WHAT, error.to_string()))
}

/// Encode a layout cell and its reachable masters as a Release 6 GDSII library.
///
/// Each structure contains its shapes in creation order, followed by its placements:
///
/// - Rectangles and simple polygons at any angle become `BOUNDARY` elements.
/// - Wires become `PATH` elements with their own points, `PATHTYPE` and `WIDTH`. Explicit end
///   extensions, which may be negative, become path type 4 with `BGNEXTN` and `ENDEXTN`.
/// - Labels become `TEXT` elements. The mapped datatype is written as the `TEXTTYPE`.
/// - Placements become `SREF` and `AREF` elements. Arrays require orthogonal integer pitches and
///   positive dimensions through 32767.
///
/// [`GdsOptions::limits`] selects how large a record may be, and which layer numbers and names are
/// allowed. Layouts must be free of nets, ports and instance parameters. Native instance names have no
/// GDSII field. Identical input produces identical bytes (DB-009).
pub fn encode_gds(database: &Database, options: &GdsOptions) -> Result<Vec<u8>> {
    let [cell_id] = options.top_cells.as_slice() else {
        return Err(Refusal::unsupported(WHAT, "select exactly one top layout cell for GDSII export"));
    };
    if options.db_units_per_user_unit != 1000 {
        return Err(Refusal::unsupported(WHAT, "GDSII export requires 1000 database units per micrometre user unit"));
    }
    let limits = options.limits;
    let library_name = encode_name(&options.library_name, "library", limits, LIBRARY_PUNCTUATION)?;
    let top = layout(database, *cell_id)?;
    let mut structures = database
        .hierarchy(top.id)?
        .into_iter()
        .map(|(cell, depth)| Ok((depth, database.cell(cell)?.name.as_str(), layout(database, cell)?)))
        .collect::<Result<Vec<_>>>()?;
    // Emit masters before placements and choose a stable order for otherwise unrelated cells.
    structures.sort_unstable_by_key(|&(depth, name, _)| (Reverse(depth), name));

    let mut bytes = Vec::new();
    record(&mut bytes, HEADER, &RELEASE_6.to_be_bytes())?;
    record(&mut bytes, BGNLIB, &DATES)?;
    record(&mut bytes, LIBNAME, &library_name)?;
    record(&mut bytes, UNITS, &ONE_NM_UNITS)?;

    let mut names = BTreeSet::new();
    let mut used_layers = BTreeMap::new();
    for (_, name, view) in structures {
        if !names.insert(name) {
            return Err(Refusal::invalid(WHAT, format!("reachable cells share the GDSII structure name {name:?}")));
        }
        if !view.nets.is_empty() || !view.ports.is_empty() {
            return Err(Refusal::unsupported(WHAT, format!("layout {name:?} contains nets or ports")));
        }
        let structure_name = encode_name(name, "structure", limits, STRUCTURE_PUNCTUATION)?;
        record(&mut bytes, BGNSTR, &DATES)?;
        record(&mut bytes, STRNAME, &structure_name)?;
        for shape in view.shapes.values() {
            write_shape(&mut bytes, shape, options, &mut used_layers)?;
        }
        for instance in view.instances.values() {
            write_reference(&mut bytes, instance, &database.cell(instance.master)?.name, limits)?;
        }
        record(&mut bytes, ENDSTR, &[])?;
    }
    record(&mut bytes, ENDLIB, &[])?;

    Ok(bytes)
}

fn layout(database: &Database, cell: CellId) -> Result<&CellView> {
    let view = database.find_view(cell, ViewKind::Layout)?.ok_or_else(|| {
        let name = database.cell(cell).map(|cell| cell.name.as_str()).unwrap_or_default();
        Refusal::invalid(WHAT, format!("cell {name:?} has no layout view"))
    })?;
    database.view(view)
}

fn write_shape(bytes: &mut Vec<u8>, shape: &Shape, options: &GdsOptions, used: &mut BTreeMap<GdsLayer, LayerId>) -> Result<()> {
    let &layer = options
        .layer_map
        .get(&shape.layer)
        .ok_or_else(|| Refusal::invalid(WHAT, format!("shape {:?} uses unmapped layer {:?}", shape.id, shape.layer)))?;
    if options.limits == GdsLimits::Release6 && (layer.layer > RELEASE_6_LAYER || layer.datatype > RELEASE_6_LAYER) {
        return Err(Refusal::invalid(
            WHAT,
            format!("native layer {:?} maps to {layer:?}; Release 6 layers and datatypes must be in 0..={RELEASE_6_LAYER}", shape.layer),
        ));
    }
    if let Some(previous) = used.insert(layer, shape.layer)
        && previous != shape.layer
    {
        return Err(Refusal::invalid(WHAT, format!("native layers {previous:?} and {:?} both map to {layer:?}", shape.layer)));
    }
    let (element, kind) = match &shape.geometry {
        Geometry::Rect(_) | Geometry::Polygon(_) => (BOUNDARY, DATATYPE),
        Geometry::Path(_) => (PATH, DATATYPE),
        Geometry::Label { .. } => (TEXT, TEXTTYPE),
    };
    record(bytes, element, &[])?;
    // Numbers above 32767 use the sign bit, as current tools do.
    record(bytes, LAYER, &layer.layer.to_be_bytes())?;
    record(bytes, kind, &layer.datatype.to_be_bytes())?;
    match &shape.geometry {
        Geometry::Rect(rect) => {
            let (min, max) = (rect.min, rect.max);
            if min.x >= max.x || min.y >= max.y {
                return Err(Refusal::invalid(WHAT, format!("shape {:?} has a rectangle without positive area", shape.id)));
            }
            let corners = [min, Point { x: max.x, y: min.y }, max, Point { x: min.x, y: max.y }];
            record(bytes, XY, &closed_xy(shape.id, &corners)?)?;
        }
        Geometry::Polygon(polygon) => record(bytes, XY, &polygon_xy(shape.id, polygon, options.limits)?)?,
        Geometry::Path(path) => write_path_body(bytes, shape.id, path, options.limits)?,
        Geometry::Label { at, text } => {
            record(bytes, XY, &open_xy(shape.id, &[*at])?)?;
            record(bytes, STRING, &encode_label(shape.id, text, options.limits)?)?;
        }
    }
    record(bytes, ENDEL, &[])
}

fn write_path_body(bytes: &mut Vec<u8>, id: ShapeId, path: &Path, limits: GdsLimits) -> Result<()> {
    if path.points.len() < 2 {
        return Err(Refusal::unsupported(WHAT, format!("shape {id:?} is a path with fewer than two points")));
    }
    let max = max_pairs(limits);
    if path.points.len() > max {
        return Err(too_long(id, "points", path.points.len(), max, MAX_PAIRS));
    }
    if path.width < 0 {
        return Err(Refusal::invalid(WHAT, format!("shape {id:?} is a path of negative width {}", path.width)));
    }
    let (path_type, extensions) = match path.end {
        PathEnd::Flush => (0i16, None),
        PathEnd::Round => (1, None),
        PathEnd::HalfWidth => (2, None),
        PathEnd::Extended { begin, end } => (4, Some((begin, end))),
    };
    let length = |what: &str, value: i64| {
        i32::try_from(value)
            .map(i32::to_be_bytes)
            .map_err(|_| Refusal::invalid(WHAT, format!("shape {id:?} has a path {what} of {value} outside the signed 32-bit GDSII range")))
    };
    record(bytes, PATHTYPE, &path_type.to_be_bytes())?;
    record(bytes, WIDTH, &length("width", path.width)?)?;
    if let Some((begin, end)) = extensions {
        record(bytes, BGNEXTN, &length("begin extension", begin)?)?;
        record(bytes, ENDEXTN, &length("end extension", end)?)?;
    }
    record(bytes, XY, &open_xy(id, &path.points)?)
}

fn write_reference(bytes: &mut Vec<u8>, instance: &Instance, master: &str, limits: GdsLimits) -> Result<()> {
    if !instance.parameters.is_empty() {
        return Err(Refusal::unsupported(WHAT, format!("instance {:?} has parameters", instance.id)));
    }
    let transform = instance.transform;
    let kind = if instance.array.is_some() { AREF } else { SREF };
    record(bytes, kind, &[])?;
    record(bytes, SNAME, &encode_name(master, "structure reference", limits, STRUCTURE_PUNCTUATION)?)?;
    if transform.mirror_x || transform.rotation != Rotation::R0 {
        let flags = if transform.mirror_x { REFLECT_X } else { 0 };
        record(bytes, STRANS, &flags.to_be_bytes())?;
        if transform.rotation != Rotation::R0 {
            record(bytes, ANGLE, &QUARTER_TURN_ANGLES[usize::from(transform.rotation.quarter_turns())])?;
        }
    }

    let origin = [i128::from(transform.offset.x), i128::from(transform.offset.y)];
    let mut xy = Vec::with_capacity(24);
    append_xy(&mut xy, origin, "instance", instance.id)?;
    if let Some(array) = instance.array {
        let count = |value, axis| {
            i16::try_from(value).ok().filter(|&count| count > 0).ok_or_else(|| {
                Refusal::invalid(WHAT, format!("instance {:?} {axis} count {value} is outside the GDSII range 1..=32767", instance.id))
            })
        };
        let columns = count(array.columns, "column")?;
        let rows = count(array.rows, "row")?;
        if !orthogonal_pitches(array.column_pitch, array.row_pitch) {
            return Err(Refusal::unsupported(WHAT, format!("instance {:?} has a nonorthogonal array lattice", instance.id)));
        }
        let [a, b] = columns.to_be_bytes();
        let [c, d] = rows.to_be_bytes();
        record(bytes, COLROW, &[a, b, c, d])?;
        for (count, pitch) in [(columns, array.column_pitch), (rows, array.row_pitch)] {
            // AREF XY gives a full count of pitches. Both vectors already use parent coordinates.
            let count = i128::from(count);
            let endpoint = [origin[0] + count * i128::from(pitch.x), origin[1] + count * i128::from(pitch.y)];
            append_xy(&mut xy, endpoint, "array endpoint of instance", instance.id)?;
        }
    }
    record(bytes, XY, &xy)?;
    record(bytes, ENDEL, &[])
}

fn orthogonal_pitches(column: Point, row: Point) -> bool {
    i128::from(column.x) * i128::from(row.x) == -(i128::from(column.y) * i128::from(row.y))
}

/// Encode a name. Release 6 allows the given `punctuation` in it, besides letters and digits.
fn encode_name(name: &str, kind: &str, limits: GdsLimits, punctuation: &[u8]) -> Result<Vec<u8>> {
    let bytes = name.as_bytes();
    if limits == GdsLimits::Release6 {
        let allowed = |byte: &u8| byte.is_ascii_alphanumeric() || punctuation.contains(byte);
        if !(1..=RELEASE_6_NAME_BYTES).contains(&bytes.len()) || !bytes.iter().all(allowed) {
            return Err(Refusal::invalid(
                WHAT,
                format!(
                    "{kind} name {name:?} must have 1 to {RELEASE_6_NAME_BYTES} ASCII letters, digits, or {} in Release 6",
                    punctuation.escape_ascii()
                ),
            ));
        }
    } else if !is_wide_name(bytes) {
        return Err(Refusal::invalid(WHAT, format!("{kind} name {name:?} must have 1 to {MAX_PAYLOAD} printable ASCII characters and no spaces")));
    }
    Ok(padded(bytes))
}

/// The names current tools write: printable ASCII without spaces, as long as one record holds.
fn is_wide_name(name: &[u8]) -> bool {
    (1..=MAX_PAYLOAD).contains(&name.len()) && name.iter().all(u8::is_ascii_graphic)
}

/// Text that reads back as itself. A null byte pads an odd length, so it cannot be part of the text.
fn is_label(text: &[u8]) -> bool {
    !text.is_empty() && text.iter().all(|byte| byte.is_ascii() && *byte != 0)
}

fn encode_label(id: ShapeId, text: &str, limits: GdsLimits) -> Result<Vec<u8>> {
    if !is_label(text.as_bytes()) {
        return Err(Refusal::unsupported(WHAT, format!("shape {id:?} is a label with a null byte or a character outside ASCII, or without text")));
    }
    let max = if limits == GdsLimits::LongRecords { MAX_PAYLOAD } else { RELEASE_6_LABEL_BYTES };
    if text.len() > max {
        return Err(too_long(id, "label characters", text.len(), max, MAX_PAYLOAD));
    }
    Ok(padded(text.as_bytes()))
}

/// Record lengths are even, so a null byte follows text of odd length.
fn padded(text: &[u8]) -> Vec<u8> {
    let mut payload = text.to_vec();
    if !payload.len().is_multiple_of(2) {
        payload.push(0);
    }
    payload
}

fn max_pairs(limits: GdsLimits) -> usize {
    if limits == GdsLimits::LongRecords { MAX_PAIRS } else { RELEASE_6_PAIRS }
}

fn too_long(id: ShapeId, items: &str, count: usize, max: usize, longest: usize) -> Refusal {
    let mut reason = format!("shape {id:?} has {count} {items}; its GDSII element supports at most {max}");
    if max < longest {
        reason.push_str(&format!(". The long-records limits (GdsLimits::LongRecords) allow {longest}"));
    }
    Refusal::unsupported(WHAT, reason)
}

fn polygon_xy(id: ShapeId, polygon: &Polygon, limits: GdsLimits) -> Result<Vec<u8>> {
    let points = &polygon.points;
    // The closing point takes one of the pairs.
    let max = max_pairs(limits) - 1;
    if points.len() > max {
        return Err(too_long(id, "vertices", points.len(), max, MAX_PAIRS - 1));
    }
    if points.len() < 3 || points.first() == points.last() || points.windows(2).any(|edge| edge[0] == edge[1]) {
        return Err(Refusal::invalid(WHAT, format!("shape {id:?} must have at least three vertices and no zero-length polygon edges")));
    }
    // Check coordinate bounds before calling the polygon predicates. Their i128 intermediates
    // fit for the full GDSII i32 range and this vertex limit.
    let xy = closed_xy(id, points)?;
    if polygon.signed_area2()? == 0 || !outline::is_simple(points)? {
        return Err(Refusal::invalid(WHAT, format!("shape {id:?} is a degenerate or non-simple polygon")));
    }
    Ok(xy)
}

fn open_xy(id: ShapeId, points: &[Point]) -> Result<Vec<u8>> {
    let mut xy = Vec::with_capacity((points.len() + 1) * 8);
    for point in points {
        append_xy(&mut xy, [point.x.into(), point.y.into()], "shape", id)?;
    }
    Ok(xy)
}

fn closed_xy(id: ShapeId, points: &[Point]) -> Result<Vec<u8>> {
    let mut xy = open_xy(id, points)?;
    xy.extend_from_within(..8.min(xy.len()));
    Ok(xy)
}

fn append_xy(bytes: &mut Vec<u8>, point: [i128; 2], kind: &str, id: impl Debug) -> Result<()> {
    for (axis, coord) in ["x", "y"].into_iter().zip(point) {
        let value = i32::try_from(coord)
            .map_err(|_| Refusal::invalid(WHAT, format!("{kind} {id:?} has {axis} coordinate {coord} outside the signed 32-bit GDSII range")))?;
        bytes.extend_from_slice(&value.to_be_bytes());
    }
    Ok(())
}

fn record(bytes: &mut Vec<u8>, code: u16, payload: &[u8]) -> Result<()> {
    let length = u16::try_from(payload.len()).ok().and_then(|size| size.checked_add(4)).ok_or(Refusal::overflow(WHAT))?;
    if !length.is_multiple_of(2) {
        return Err(Refusal::invalid(WHAT, format!("GDSII record {code:04x} has an odd length")));
    }
    bytes.extend_from_slice(&length.to_be_bytes());
    bytes.extend_from_slice(&code.to_be_bytes());
    bytes.extend_from_slice(payload);
    Ok(())
}

#[cfg(test)]
mod tests;
