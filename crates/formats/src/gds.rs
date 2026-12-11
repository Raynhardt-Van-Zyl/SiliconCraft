//! GDSII Stream Format Release 6, from the public Calma manual translation:
//! <https://github.com/nescirem/GDSII_Stream_Format/blob/9b181ad6b57037acca16f6f69e23407fa06d74e4/README.md>

use std::collections::BTreeMap;
use std::io::Write;

use siliconcraft_database::{Database, Geometry, Shape, ShapeId, ViewKind};
use siliconcraft_geometry::{AngleClass, Point, Polygon};

use crate::{GdsOptions, Refusal, Result};

mod read;

pub use read::read_gds;

const WHAT: &str = "formats::write_gds";
const MAX_VERTICES: usize = 199; // XY allows 200 pairs, including the closing point.
const MAX_LAYER_VALUE: u16 = 63;
const MAX_NAME_BYTES: usize = 32;
const RELEASE_6: i16 = 600;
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
const LAYER: u16 = 0x0d02;
const DATATYPE: u16 = 0x0e02;
const XY: u16 = 0x1003;
const ENDEL: u16 = 0x1100;

// Both timestamps are 2000-01-01 00:00:00, with the year relative to 1900.
const DATES: [u8; 24] = [0, 100, 0, 1, 0, 1, 0, 0, 0, 0, 0, 0, 0, 100, 0, 1, 0, 1, 0, 0, 0, 0, 0, 0];
// Nearest GDSII base-16 Real8 encodings of 0.001 micrometres and 1e-9 metres per DBU.
const ONE_NM_UNITS: [u8; 16] = [0x3e, 0x41, 0x89, 0x37, 0x4b, 0xc6, 0xa7, 0xf0, 0x39, 0x44, 0xb8, 0x2f, 0xa0, 0x9b, 0x5a, 0x53];

/// Write a single flat layout cell as a Release 6 GDSII library.
///
/// [`encode_gds`] validates the entire stream before the first write. An I/O error can leave a
/// partial stream in `output`.
pub fn write_gds<W: Write>(database: &Database, options: &GdsOptions, mut output: W) -> Result<()> {
    let bytes = encode_gds(database, options)?;
    output.write_all(&bytes).map_err(|error| Refusal::io(WHAT, error.to_string()))
}

/// Encode a single flat layout cell as a Release 6 GDSII library.
///
/// Rectangles and simple Manhattan polygons are written as `BOUNDARY` elements, in shape ID order.
/// The layout must be free of instances, nets and ports. Library names use ASCII letters, digits
/// and underscores. Structure names also permit `$` and `?`. Both are limited to 32 bytes.
/// Identical input produces identical bytes (DB-009).
pub fn encode_gds(database: &Database, options: &GdsOptions) -> Result<Vec<u8>> {
    let [cell_id] = options.top_cells.as_slice() else {
        return Err(Refusal::unsupported(WHAT, "select exactly one layout cell for flat GDSII export"));
    };
    if options.db_units_per_user_unit != 1000 {
        return Err(Refusal::unsupported(WHAT, "GDSII export requires 1000 database units per micrometre user unit"));
    }
    let library_name = encode_name(&options.library_name, "library", LIBRARY_PUNCTUATION)?;
    let cell = database.cell(*cell_id)?;
    let structure_name = encode_name(&cell.name, "structure", STRUCTURE_PUNCTUATION)?;
    let view_id =
        database.find_view(*cell_id, ViewKind::Layout)?.ok_or_else(|| Refusal::invalid(WHAT, format!("cell {:?} has no layout view", cell.name)))?;
    let view = database.view(view_id)?;
    if !view.instances.is_empty() {
        return Err(Refusal::unsupported(WHAT, format!("layout {:?} contains instances", cell.name)));
    }
    if !view.nets.is_empty() || !view.ports.is_empty() {
        return Err(Refusal::unsupported(WHAT, format!("layout {:?} contains nets or ports", cell.name)));
    }

    let mut bytes = Vec::new();
    record(&mut bytes, HEADER, &RELEASE_6.to_be_bytes())?;
    record(&mut bytes, BGNLIB, &DATES)?;
    record(&mut bytes, LIBNAME, &library_name)?;
    record(&mut bytes, UNITS, &ONE_NM_UNITS)?;
    record(&mut bytes, BGNSTR, &DATES)?;
    record(&mut bytes, STRNAME, &structure_name)?;

    let mut used_layers = BTreeMap::new();
    for shape in view.shapes.values() {
        let &layer = options
            .layer_map
            .get(&shape.layer)
            .ok_or_else(|| Refusal::invalid(WHAT, format!("shape {:?} uses unmapped layer {:?}", shape.id, shape.layer)))?;
        if layer.layer > MAX_LAYER_VALUE || layer.datatype > MAX_LAYER_VALUE {
            return Err(Refusal::invalid(
                WHAT,
                format!("native layer {:?} maps to {layer:?}; GDSII layers and datatypes must be in 0..={MAX_LAYER_VALUE}", shape.layer),
            ));
        }
        if let Some(previous) = used_layers.insert(layer, shape.layer)
            && previous != shape.layer
        {
            return Err(Refusal::invalid(WHAT, format!("native layers {previous:?} and {:?} both map to {layer:?}", shape.layer)));
        }

        let xy = boundary_xy(shape)?;
        record(&mut bytes, BOUNDARY, &[])?;
        record(&mut bytes, LAYER, &layer.layer.to_be_bytes())?;
        record(&mut bytes, DATATYPE, &layer.datatype.to_be_bytes())?;
        record(&mut bytes, XY, &xy)?;
        record(&mut bytes, ENDEL, &[])?;
    }
    record(&mut bytes, ENDSTR, &[])?;
    record(&mut bytes, ENDLIB, &[])?;

    Ok(bytes)
}

fn encode_name(name: &str, kind: &str, punctuation: &[u8]) -> Result<Vec<u8>> {
    if !valid_name(name.as_bytes(), punctuation) {
        return Err(Refusal::invalid(
            WHAT,
            format!("{kind} name {name:?} must have 1 to {MAX_NAME_BYTES} ASCII letters, digits, or {}", punctuation.escape_ascii()),
        ));
    }
    let mut payload = name.as_bytes().to_vec();
    if !payload.len().is_multiple_of(2) {
        payload.push(0);
    }
    Ok(payload)
}

fn valid_name(name: &[u8], punctuation: &[u8]) -> bool {
    (1..=MAX_NAME_BYTES).contains(&name.len()) && name.iter().all(|byte| byte.is_ascii_alphanumeric() || punctuation.contains(byte))
}

fn boundary_xy(shape: &Shape) -> Result<Vec<u8>> {
    match &shape.geometry {
        Geometry::Rect(rect) => {
            let (min, max) = (rect.min, rect.max);
            if min.x >= max.x || min.y >= max.y {
                return Err(Refusal::invalid(WHAT, format!("shape {:?} has a rectangle without positive area", shape.id)));
            }
            closed_xy(shape.id, &[min, Point { x: max.x, y: min.y }, max, Point { x: min.x, y: max.y }])
        }
        Geometry::Polygon(polygon) => polygon_xy(shape.id, polygon),
        Geometry::Path(_) => Err(Refusal::unsupported(WHAT, format!("shape {:?} is a path", shape.id))),
        Geometry::Label { .. } => Err(Refusal::unsupported(WHAT, format!("shape {:?} is a label", shape.id))),
    }
}

fn polygon_xy(id: ShapeId, polygon: &Polygon) -> Result<Vec<u8>> {
    let points = &polygon.points;
    if points.len() > MAX_VERTICES {
        return Err(Refusal::unsupported(
            WHAT,
            format!("shape {id:?} has {} vertices; a GDSII boundary supports at most {MAX_VERTICES}", points.len()),
        ));
    }
    if points.len() < 3 || points.first() == points.last() || points.windows(2).any(|edge| edge[0] == edge[1]) {
        return Err(Refusal::invalid(WHAT, format!("shape {id:?} must have at least three vertices and no zero-length polygon edges")));
    }
    // Check coordinate bounds before calling the polygon predicates. Their i128 intermediates
    // fit for the full GDSII i32 range and this vertex limit.
    let xy = closed_xy(id, points)?;
    if !polygon.is_simple()? || polygon.signed_area2()? == 0 {
        return Err(Refusal::invalid(WHAT, format!("shape {id:?} is a degenerate or non-simple polygon")));
    }
    if polygon.angle_class()? != AngleClass::Manhattan {
        return Err(Refusal::unsupported(WHAT, format!("shape {id:?} is a non-Manhattan polygon")));
    }
    Ok(xy)
}

fn closed_xy(id: ShapeId, points: &[Point]) -> Result<Vec<u8>> {
    let mut xy = Vec::with_capacity((points.len() + 1) * 8);
    for point in points.iter().chain(points.first()) {
        for (axis, coord) in [("x", point.x), ("y", point.y)] {
            let value = i32::try_from(coord)
                .map_err(|_| Refusal::invalid(WHAT, format!("shape {id:?} has {axis} coordinate {coord} outside the signed 32-bit GDSII range")))?;
            xy.extend_from_slice(&value.to_be_bytes());
        }
    }
    Ok(xy)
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
