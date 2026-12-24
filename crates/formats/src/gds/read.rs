use std::collections::BTreeMap;
use std::fmt::Display;
use std::io::Read;
use std::ops::RangeInclusive;

use siliconcraft_database::{ArraySpec, CellId, Database, Geometry, LibraryId, ViewId, ViewKind};
use siliconcraft_geometry::{Path, PathEnd, Point, Polygon, Rect, Rotation, Transform, decompose_contour};
use siliconcraft_pdk::{GdsLayer, LayerId};

use super::*;
use crate::{ImportReport, Refusal, Result, outline};

mod findings;
mod record;
mod units;

use findings::{Finding, Findings};
use record::{Record, Stream, record_name};
use units::{Scale, Units, read_units};

const WHAT: &str = "formats::read_gds";

/// A record that may appear at some point, with its payload size when that is fixed.
type Optional = (u16, Option<usize>);

const BEFORE_LIBRARY_NAME: &[Optional] = &[(LIBDIRSIZE, None), (SRFNAME, None), (LIBSECUR, None)];
const BEFORE_UNITS: &[Optional] =
    &[(REFLIBS, None), (FONTS, None), (ATTRTABLE, None), (GENERATIONS, None), (FORMAT, None), (MASK, None), (ENDMASKS, None)];
const BEFORE_FIRST_ELEMENT: &[Optional] = &[(STRCLASS, Some(2))];
const BEFORE_ELEMENT_BODY: &[Optional] = &[(ELFLAGS, Some(2)), (PLEX, Some(4))];
const TEXT_APPEARANCE: &[Optional] =
    &[(PRESENTATION, Some(2)), (PATHTYPE, Some(2)), (WIDTH, Some(4)), (STRANS, Some(2)), (MAG, Some(8)), (ANGLE, Some(8))];

/// Import named GDSII structures as editable layout cells in the destination library.
///
/// The stream follows the Release 6 manual, with the wider limits current tools use: layer and type
/// numbers are the 16 bits read without a sign (0 to 65535), structure names are any printable ASCII
/// without spaces, and an element may have as many coordinates as one `XY` record holds (8191 pairs).
/// After `ENDLIB`, up to 64 MiB of null bytes may follow, as some tools fill the last block of a file with
/// them. Anything else there is refused. Reported cells follow stream order.
///
/// - `BOUNDARY` becomes a counter-clockwise polygon at any angle. Repeated points and zero-width
///   spikes are dropped. A boundary that touches itself, as one with a cut line to a hole does, becomes
///   several shapes: the rectangles it covers if it is axis-parallel, and simple polygons if it has
///   sloped edges ([`decompose_contour`]). The polygons only have corners where the boundary has points,
///   so none is rounded. The area never changes. It is where the boundary winds around once, all the same
///   way. A boundary that winds around some area twice, or around two areas in opposite ways, is refused,
///   because programs fill it differently. So is one with sloped edges that cross, and one that encloses
///   nothing. A cut line or spike that is run along once in each direction bounds nothing, and may cross
///   other edges.
/// - `PATH` becomes a wire with the same points. A missing `WIDTH` is 0 and a missing `PATHTYPE` is 0
///   (flush), as in the manual. A missing `BGNEXTN` or `ENDEXTN` of path type 4 is 0, and either can be
///   negative. An absolute (negative) `WIDTH` is read as its size: it only differs under a magnified
///   reference, and those are refused.
/// - `TEXT` becomes a label with its position and ASCII string. Its `TEXTTYPE` takes the place of the
///   datatype in `layer_map`. Records about its appearance have no native field.
/// - `BOX` becomes a rectangle, with its `BOXTYPE` in the place of the datatype. Its five points say
///   exactly what it covers. The format has it as an element of its own, and an export would write a
///   `BOUNDARY`, so the report warns of it. Any other outline is refused.
/// - `SREF` and `AREF` keep unit magnification, quarter turns, reflection and orthogonal arrays whose
///   pitch is a whole number of nanometres. References must name a structure in this stream and may
///   point forward.
///
/// Coordinates are scaled exactly when the database unit is a whole number of nanometres. It can also be
/// one nanometre divided by a whole number, such as 1/10 nm, when every coordinate is still a whole number
/// of nanometres. Any other unit, such as 0.4 nm or 2.5 nm, is refused.
///
/// [`ImportReport::unsupported`] counts each kind of optional record that was read but not kept, such as
/// properties, `ELFLAGS`, `PLEX` and `PRESENTATION`. The library name and the dates that every stream
/// carries are not kept or reported. An element that could not be kept at all, such as `NODE`, is
/// refused. Any refusal leaves the destination database intact.
pub fn read_gds<R: Read>(input: R, database: &mut Database, library: LibraryId, layer_map: &BTreeMap<GdsLayer, LayerId>) -> Result<ImportReport> {
    let mut stream = Stream::new(input);
    let mut findings = Findings::default();
    let units = read_library_header(&mut stream, &mut findings)?;
    let mut reader = Elements { stream, findings, scale: units.scale, layer_map, used_layers: BTreeMap::new(), structure: String::new() };
    let mut staged = database.clone();
    let mut structures = BTreeMap::new();
    let mut cells = Vec::new();
    let mut references = Vec::new();
    loop {
        let begin = reader.stream.record()?;
        if begin.code == ENDLIB {
            begin.fixed::<0>()?;
            if cells.is_empty() {
                return Err(begin.unsupported("a library without a structure"));
            }
            break;
        }
        begin.expect(BGNSTR)?.fixed::<{ DATES.len() }>()?;
        let source_name = reader.stream.expect(STRNAME)?;
        let cell_name = structure_name(&source_name)?;
        if structures.contains_key(&cell_name) {
            return Err(source_name.invalid(format_args!("duplicate structure name {cell_name:?}")));
        }
        let cell = staged.create_cell(library, &cell_name).map_err(|error| with_offset(source_name.offset, error))?;
        let view = staged.add_view(cell, ViewKind::Layout)?;
        cells.push(cell);
        reader.structure.clone_from(&cell_name);
        structures.insert(cell_name, cell);
        reader.read_structure(&mut staged, view, &mut references)?;
    }
    reader.stream.finish()?;
    place(&mut staged, &structures, references)?;

    *database = staged;
    let (mut warnings, unsupported) = reader.findings.report();
    if !units.scale.is_one() {
        warnings.push(format!("coordinates were converted exactly from a database unit of {}", units.scale));
    }
    if !units.user_unit_is_micrometre {
        warnings.push("the file displays lengths in a user unit other than the micrometre, which was not kept".to_owned());
    }
    Ok(ImportReport { cells, warnings, unsupported })
}

fn with_offset(offset: u64, error: Refusal) -> Refusal {
    match error {
        Refusal::Invalid { reason, .. } => Refusal::invalid(WHAT, format!("at byte {offset}, {reason}")),
        other => other,
    }
}

fn place(database: &mut Database, structures: &BTreeMap<String, CellId>, references: Vec<PendingReference>) -> Result<()> {
    for reference in references {
        let master = structures
            .get(&reference.master)
            .copied()
            .ok_or_else(|| Refusal::invalid(WHAT, format!("at byte {}, unknown referenced structure {:?}", reference.offset, reference.master)))?;
        let name = format!("reference_{}", reference.index);
        let placed = match reference.array {
            Some(array) => database.place_array_instance(reference.parent, master, &name, reference.transform, array),
            None => database.place_instance(reference.parent, master, &name, reference.transform),
        };
        placed.map_err(|error| with_offset(reference.offset, error))?;
    }
    Ok(())
}

fn read_library_header<R: Read>(stream: &mut Stream<R>, findings: &mut Findings) -> Result<Units> {
    let header = stream.expect(HEADER)?;
    let version = i16::from_be_bytes(header.fixed::<2>()?);
    // The number names the release that wrote the file. The records read here are the same in all of
    // them, and each one is checked where it occurs.
    if !matches!(version, 0 | 3..=7 | RELEASE_6) {
        return Err(header.unsupported(format_args!("GDSII version {version}, expected Release 6 (600) or a release from 3 to 7")));
    }
    stream.expect(BGNLIB)?.fixed::<{ DATES.len() }>()?;
    let mut skip_to = |code, optional| -> Result<Record> {
        let record = skip(stream, optional, |record| {
            findings.add(Finding::NotKept { record: record_name(record.code), element: None }, record.offset, None);
        })?;
        record.expect(code)?;
        Ok(record)
    };
    skip_to(LIBNAME, BEFORE_LIBRARY_NAME)?;
    read_units(&skip_to(UNITS, BEFORE_UNITS)?)
}

/// Pass each `optional` record to `note` and return the first record that is not one of them.
fn skip<R: Read>(stream: &mut Stream<R>, optional: &[Optional], mut note: impl FnMut(&Record)) -> Result<Record> {
    loop {
        let record = stream.record()?;
        let Some(&(_, size)) = optional.iter().find(|&&(code, _)| code == record.code) else {
            return Ok(record);
        };
        if let Some(size) = size.filter(|&size| size != record.payload.len()) {
            return Err(record.wrong_size(size));
        }
        note(&record);
    }
}

struct PendingReference {
    parent: ViewId,
    index: usize,
    offset: u64,
    master: String,
    transform: Transform,
    array: Option<ArraySpec>,
}

/// Reads the elements of one structure after another.
struct Elements<'a, R> {
    stream: Stream<R>,
    findings: Findings,
    scale: Scale,
    layer_map: &'a BTreeMap<GdsLayer, LayerId>,
    used_layers: BTreeMap<LayerId, GdsLayer>,
    /// The name of the structure being read, for the report.
    structure: String,
}

impl<R: Read> Elements<'_, R> {
    fn read_structure(&mut self, database: &mut Database, view: ViewId, references: &mut Vec<PendingReference>) -> Result<()> {
        let first_reference = references.len();
        let mut element = self.skip(BEFORE_FIRST_ELEMENT, None)?;
        while element.code != ENDSTR {
            if !matches!(element.code, BOUNDARY | PATH | SREF | AREF | TEXT | BOX) {
                return Err(element.unexpected("an element or ENDSTR"));
            }
            element.fixed::<0>()?;
            if matches!(element.code, SREF | AREF) {
                let index = references.len() - first_reference + 1;
                references.push(self.read_reference(&element, view, index)?);
            } else {
                let (layer, shapes) = self.read_shape(&element)?;
                for shape in shapes {
                    database.insert_shape(view, layer, shape)?;
                }
            }
            element = self.stream.record()?;
        }
        element.fixed::<0>()?;
        Ok(())
    }

    fn read_shape(&mut self, element: &Record) -> Result<(LayerId, Vec<Geometry>)> {
        let kind = match element.code {
            TEXT => TEXTTYPE,
            BOX => BOXTYPE,
            _ => DATATYPE,
        };
        let layer = self.read_layer(element, kind)?;
        let shapes = match element.code {
            PATH => vec![self.read_path(element)?],
            TEXT => vec![self.read_text(element)?],
            BOX => vec![self.read_box(element)?],
            _ => self.read_boundary(element)?,
        };
        self.end_element(element)?;
        Ok((layer, shapes))
    }

    fn read_layer(&mut self, element: &Record, kind: u16) -> Result<LayerId> {
        let layer = self.skip(BEFORE_ELEMENT_BODY, Some(element))?;
        // Writers that use the full 16 bits mean 0 to 65535. The manual has no negative numbers, so
        // the sign bit cannot mean anything else, and an export writes the same bits.
        let layer = u16::from_be_bytes(layer.expect(LAYER)?.fixed::<2>()?);
        let datatype = u16::from_be_bytes(self.stream.expect(kind)?.fixed::<2>()?);
        let pair = GdsLayer { layer, datatype };
        let layer = self
            .layer_map
            .get(&pair)
            .copied()
            .ok_or_else(|| element.invalid(format_args!("unmapped GDSII pair {pair:?} on {}", record_name(element.code))))?;
        if let Some(previous) = self.used_layers.insert(layer, pair)
            && previous != pair
        {
            return Err(element.invalid(format_args!("GDSII pairs {previous:?} and {pair:?} both map to {layer:?}")));
        }
        Ok(layer)
    }

    fn read_boundary(&mut self, element: &Record) -> Result<Vec<Geometry>> {
        let xy = self.stream.expect(XY)?;
        let mut points = self.points(&xy, 4..=MAX_PAIRS, "XY must contain at least four complete coordinate pairs")?;
        if points.first() != points.last() {
            return Err(xy.invalid("BOUNDARY is missing its closing coordinate"));
        }
        points.truncate(points.len() - 1);
        let ring = outline::cleaned(WHAT, &points)?;
        if ring.len() != points.len() {
            self.note(Finding::Cleaned, element.offset);
        }
        let mut polygon = Polygon { points: ring };
        if polygon.is_simple()? {
            // In the range of the format, twice the area is below 2^126.
            if polygon.signed_area2()? < 0 {
                polygon.points[1..].reverse();
            }
            return Ok(vec![Geometry::Polygon(polygon)]);
        }
        let (finding, pieces): (_, Vec<_>) = if outline::is_manhattan(&polygon.points) {
            let rectangles = outline::rectangles(&polygon.points)
                .ok_or_else(|| xy.invalid("BOUNDARY winds more than once around an area or around areas in opposite directions"))?;
            (Finding::Split, rectangles.into_iter().map(Geometry::Rect).collect())
        } else {
            let polygons = decompose_contour(&polygon.points).map_err(|refusal| match refusal {
                Refusal::Invalid { reason, .. } => xy.invalid(format_args!("BOUNDARY with sloped edges: {reason}, in nanometres")),
                other => other,
            })?;
            (Finding::SplitSloped, polygons.into_iter().map(Geometry::Polygon).collect())
        };
        if pieces.is_empty() {
            return Err(xy.invalid("BOUNDARY encloses no area"));
        }
        self.note(finding, element.offset);
        Ok(pieces)
    }

    fn read_path(&mut self, element: &Record) -> Result<Geometry> {
        let (mut path_type, mut width, mut begin, mut end) = (None, None, None, None);
        // The manual lists these in a fixed order. Any order means the same.
        let xy = loop {
            let record = self.stream.record()?;
            let repeated = match record.code {
                PATHTYPE => path_type.replace(i16::from_be_bytes(record.fixed::<2>()?)).is_some(),
                WIDTH => {
                    let value = self.length(&record, "WIDTH", i32::from_be_bytes(record.fixed::<4>()?))?;
                    if value < 0 {
                        self.not_kept("absolute scaling of WIDTH", Some(element), record.offset);
                    }
                    width.replace(value.checked_abs().ok_or(Refusal::overflow(WHAT))?).is_some()
                }
                BGNEXTN => begin.replace(self.length(&record, "BGNEXTN", i32::from_be_bytes(record.fixed::<4>()?))?).is_some(),
                ENDEXTN => end.replace(self.length(&record, "ENDEXTN", i32::from_be_bytes(record.fixed::<4>()?))?).is_some(),
                _ => {
                    record.expect(XY)?;
                    break record;
                }
            };
            if repeated {
                return Err(record.invalid(format_args!("a second {} in one PATH", record_name(record.code))));
            }
        };
        let end = match (path_type.unwrap_or(0), begin, end) {
            (4, begin, end) => PathEnd::Extended { begin: begin.unwrap_or(0), end: end.unwrap_or(0) },
            (0, None, None) => PathEnd::Flush,
            (1, None, None) => PathEnd::Round,
            (2, None, None) => PathEnd::HalfWidth,
            (0..=2, ..) => return Err(element.invalid("BGNEXTN or ENDEXTN on a PATH whose PATHTYPE is not 4")),
            (other, ..) => return Err(element.unsupported(format_args!("PATHTYPE {other}, expected 0, 1, 2 or 4"))),
        };
        let points = self.points(&xy, 2..=MAX_PAIRS, "PATH XY needs at least two complete coordinate pairs")?;
        Ok(Geometry::Path(Path { points, width: width.unwrap_or(0), end }))
    }

    fn read_text(&mut self, element: &Record) -> Result<Geometry> {
        let xy = self.skip(TEXT_APPEARANCE, Some(element))?;
        let at = self.point(&xy, 0, xy.expect(XY)?.fixed::<8>()?)?;
        let string = self.stream.expect(STRING)?;
        let bytes = string.text();
        if bytes.is_empty() {
            return Err(string.unsupported("an empty TEXT string, which has no native label"));
        }
        if !is_label(bytes) {
            return Err(string.unsupported("a TEXT string with a null byte or a character outside ASCII, whose encoding the format does not define"));
        }
        let text = String::from_utf8(bytes.to_vec()).map_err(|error| string.invalid(error))?;
        Ok(Geometry::Label { at, text })
    }

    fn read_box(&mut self, element: &Record) -> Result<Geometry> {
        let xy = self.stream.expect(XY)?;
        let points = self.points(&xy, 5..=5, "BOX XY needs exactly five coordinate pairs")?;
        let rect = match points[..] {
            [a, b, c, d, closing] if a == closing => {
                let (across, up) = (Point { x: c.x, y: a.y }, Point { x: a.x, y: c.y });
                let is_rectangle = a.x != c.x && a.y != c.y && ((b, d) == (across, up) || (b, d) == (up, across));
                is_rectangle.then(|| Rect::from_corners(a, c))
            }
            _ => None,
        };
        let rect = rect.ok_or_else(|| xy.unsupported("a BOX that is not a closed rectangle parallel to the axes"))?;
        self.note(Finding::BoxAsRectangle, element.offset);
        Ok(Geometry::Rect(rect))
    }

    /// Read past the properties of an element to its `ENDEL`.
    fn end_element(&mut self, element: &Record) -> Result<()> {
        loop {
            let record = self.stream.record()?;
            match record.code {
                PROPATTR => {
                    record.fixed::<2>()?;
                    self.stream.expect(PROPVALUE)?;
                    self.not_kept("PROPATTR and PROPVALUE", Some(element), record.offset);
                }
                XY => return Err(record.unsupported("a second XY record in one element")),
                _ => {
                    record.expect(ENDEL)?.fixed::<0>()?;
                    return Ok(());
                }
            }
        }
    }

    fn read_reference(&mut self, element: &Record, parent: ViewId, index: usize) -> Result<PendingReference> {
        let master = self.skip(BEFORE_ELEMENT_BODY, Some(element))?;
        let master = structure_name(master.expect(SNAME)?)?;
        let mut record = self.stream.record()?;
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
            record = self.stream.record()?;
            if record.code == MAG {
                if record.real8()? != UNIT_MAGNIFICATION {
                    return Err(record.unsupported("reference magnification other than 1"));
                }
                record = self.stream.record()?;
            }
            if record.code == ANGLE {
                transform.rotation = rotation(&record)?;
                record = self.stream.record()?;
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
            let xy = self.stream.expect(XY)?;
            let needs = "AREF XY needs exactly three coordinate pairs";
            let [origin, column, row] = self.points(&xy, 3..=3, needs)?[..] else {
                return Err(xy.invalid(needs));
            };
            transform.offset = origin;
            let column_pitch = pitch(&xy, origin, column, columns)?;
            let row_pitch = pitch(&xy, origin, row, rows)?;
            if !orthogonal_pitches(column_pitch, row_pitch) {
                return Err(xy.unsupported("a nonorthogonal AREF lattice"));
            }
            Some(ArraySpec { columns, rows, column_pitch, row_pitch })
        } else {
            transform.offset = self.point(&record, 0, record.expect(XY)?.fixed::<8>()?)?;
            None
        };
        self.end_element(element)?;
        Ok(PendingReference { parent, index, offset: element.offset, master, transform, array })
    }

    /// The points of an `XY` record in nanometres. Refuses a record that holds part of a pair or
    /// another number of pairs, saying what it `needs`.
    fn points(&self, xy: &Record, count: RangeInclusive<usize>, needs: &str) -> Result<Vec<Point>> {
        let (pairs, remainder) = xy.payload.as_chunks::<8>();
        if !remainder.is_empty() || !count.contains(&pairs.len()) {
            return Err(xy.invalid(needs));
        }
        pairs.iter().enumerate().map(|(index, &pair)| self.point(xy, index, pair)).collect()
    }

    fn point(&self, xy: &Record, index: usize, [a, b, c, d, e, f, g, h]: [u8; 8]) -> Result<Point> {
        let coordinate = |axis, bytes| self.length(xy, format_args!("the {axis} coordinate of XY pair {}", index + 1), i32::from_be_bytes(bytes));
        Ok(Point { x: coordinate("x", [a, b, c, d])?, y: coordinate("y", [e, f, g, h])? })
    }

    /// A length in nanometres, refused when it falls between two of them.
    fn length(&self, record: &Record, what: impl Display, value: i32) -> Result<i64> {
        self.scale.nanometres(value).ok_or_else(|| {
            record.unsupported(format_args!("{what} is {value} database units of {}, which is not a whole number of nanometres", self.scale))
        })
    }

    fn skip(&mut self, optional: &[Optional], element: Option<&Record>) -> Result<Record> {
        let Self { stream, findings, structure, .. } = self;
        skip(stream, optional, |record| {
            let element = element.map(|element| record_name(element.code));
            findings.add(Finding::NotKept { record: record_name(record.code), element }, record.offset, Some(structure));
        })
    }

    fn not_kept(&mut self, record: &'static str, element: Option<&Record>, offset: u64) {
        self.note(Finding::NotKept { record, element: element.map(|element| record_name(element.code)) }, offset);
    }

    fn note(&mut self, finding: Finding, offset: u64) {
        self.findings.add(finding, offset, Some(&self.structure));
    }
}

fn structure_name(record: &Record) -> Result<String> {
    let bytes = record.text();
    if !is_wide_name(bytes) {
        return Err(record.invalid("a structure name must have printable ASCII characters and no spaces"));
    }
    String::from_utf8(bytes.to_vec()).map_err(|error| record.invalid(error))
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

#[cfg(test)]
mod tests;
