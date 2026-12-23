//! LEF cell abstracts, from the rules of the public LEF/DEF Language Reference for versions 5.3 to 5.8.
//!
//! The table of what is kept, counted and refused is in `docs/lef-abstracts.md`. How an abstract is stored
//! is in `docs/adr/0005-abstract-views.md`.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::{self, Display, Write as _};
use std::io::Write;

use siliconcraft_database::{
    AbstractDefinition, CellClass, CellId, Database, Geometry, PinDefinition, PinDirection, PinShape, PinUse, Symmetry, ViewKind,
};
use siliconcraft_geometry::{AngleClass, Path, PathEnd, Point, Polygon};
use siliconcraft_pdk::LayerId;

use crate::{Refusal, Result, outline};

mod findings;
mod limits;
mod number;
mod read;
mod scan;

use limits::{Budget, LIMITS, Limits};
use number::Micrometres;
pub use read::read_lef;
use scan::MAX_WORD;

const WHAT: &str = "formats::write_lef";
/// The most points of one polygon or path, as many as a GDSII record holds. It bounds the work on one shape.
const MAX_POINTS: usize = 8191;
/// How much of a long name a report or refusal shows.
const SHOWN_NAME: usize = 200;

/// What a LEF layer name stands for in an import.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LefLayer {
    Native(LayerId),
    /// Its geometry is checked, dropped and counted.
    LeaveOut,
}

/// The cells of a LEF file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LefLibrary {
    /// In the order of the file.
    pub macros: Vec<AbstractDefinition>,
    /// What the definitions say in another way than the file did, or had to assume.
    pub warnings: Vec<String>,
    /// What the file has and the definitions do not. The format is `LEF`.
    pub unsupported: Vec<crate::UnsupportedRecord>,
}

/// LEF export options.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LefOptions {
    /// Cells with an abstract view. They are written in the order of their ids, whatever their order here.
    pub cells: Vec<CellId>,
    /// The LEF name of every native layer in use. Two layers in use need two names.
    pub layer_map: BTreeMap<LayerId, String>,
}

/// The wordings of `CLASS`.
const CLASSES: &[(CellClass, &str)] = &[
    (CellClass::Cover, "COVER"),
    (CellClass::CoverBump, "COVER BUMP"),
    (CellClass::Ring, "RING"),
    (CellClass::Block, "BLOCK"),
    (CellClass::BlockBlackbox, "BLOCK BLACKBOX"),
    (CellClass::BlockSoft, "BLOCK SOFT"),
    (CellClass::Pad, "PAD"),
    (CellClass::PadInput, "PAD INPUT"),
    (CellClass::PadOutput, "PAD OUTPUT"),
    (CellClass::PadInout, "PAD INOUT"),
    (CellClass::PadPower, "PAD POWER"),
    (CellClass::PadSpacer, "PAD SPACER"),
    (CellClass::PadAreaio, "PAD AREAIO"),
    (CellClass::Core, "CORE"),
    (CellClass::CoreFeedthru, "CORE FEEDTHRU"),
    (CellClass::CoreTiehigh, "CORE TIEHIGH"),
    (CellClass::CoreTielow, "CORE TIELOW"),
    (CellClass::CoreSpacer, "CORE SPACER"),
    (CellClass::CoreAntennacell, "CORE ANTENNACELL"),
    (CellClass::CoreWelltap, "CORE WELLTAP"),
    (CellClass::EndcapPre, "ENDCAP PRE"),
    (CellClass::EndcapPost, "ENDCAP POST"),
    (CellClass::EndcapTopleft, "ENDCAP TOPLEFT"),
    (CellClass::EndcapTopright, "ENDCAP TOPRIGHT"),
    (CellClass::EndcapBottomleft, "ENDCAP BOTTOMLEFT"),
    (CellClass::EndcapBottomright, "ENDCAP BOTTOMRIGHT"),
];

const DIRECTIONS: &[(PinDirection, &str)] = &[
    (PinDirection::Input, "INPUT"),
    (PinDirection::Output, "OUTPUT"),
    (PinDirection::OutputTristate, "OUTPUT TRISTATE"),
    (PinDirection::InOut, "INOUT"),
    (PinDirection::Feedthru, "FEEDTHRU"),
];

const USES: &[(PinUse, &str)] =
    &[(PinUse::Signal, "SIGNAL"), (PinUse::Analog, "ANALOG"), (PinUse::Power, "POWER"), (PinUse::Ground, "GROUND"), (PinUse::Clock, "CLOCK")];

const SHAPES: &[(PinShape, &str)] = &[(PinShape::Abutment, "ABUTMENT"), (PinShape::Ring, "RING"), (PinShape::Feedthru, "FEEDTHRU")];

/// The words for a value. Every value is in its table, which the tests check.
fn words_of<T: Copy + PartialEq>(table: &[(T, &'static str)], value: T) -> &'static str {
    table.iter().find(|(other, _)| *other == value).map_or("", |&(_, words)| words)
}

/// A name in quotes, and only the start of a long one.
fn shown(name: &str) -> String {
    match name.char_indices().nth(SHOWN_NAME) {
        Some((end, _)) => format!("{:?}...", name.get(..end).unwrap_or_default()),
        None => format!("{name:?}"),
    }
}

/// Whether LEF can hold a name, for reading and writing alike. A backslash at the end would escape what
/// follows the name, and `END` would close the block around it.
fn is_name(name: &str) -> bool {
    let fits = |byte: u8| byte.is_ascii_graphic() && !matches!(byte, b';' | b'#' | b'"');
    (1..=MAX_WORD).contains(&name.len()) && name.bytes().all(fits) && !name.ends_with('\\') && name != "END"
}

/// The shapes that a `POLYGON` covers, and how they differ from its points.
struct Covered {
    pieces: Vec<Geometry>,
    cleaned: bool,
    split: bool,
}

/// What a `POLYGON` with these points covers, or why it cannot be kept.
///
/// Repeated points and zero-width spikes are dropped. What is left has to have edges at 0, 45 or 90 degrees.
/// A simple polygon stays one, counter-clockwise from the same first point. An axis-parallel one that touches
/// itself becomes the rectangles that it covers. One with 45 degree edges that touches itself is refused,
/// because a division of it can have edges at other angles, which LEF does not allow.
fn covered(points: &[Point]) -> std::result::Result<Covered, String> {
    let too_large = |_| "its points are too far apart to be checked exactly".to_owned();
    let ring = outline::cleaned(WHAT, points).map_err(too_large)?;
    let cleaned = ring.len() != points.len();
    let mut polygon = Polygon { points: ring };
    if polygon.points.len() < 3 {
        return Err("it encloses no area".into());
    }
    let angles = polygon.angle_class().map_err(too_large)?;
    if angles == AngleClass::Any {
        return Err("it has an edge at another angle than 0, 45 or 90 degrees".into());
    }
    if polygon.is_simple().map_err(too_large)? {
        if polygon.signed_area2().map_err(too_large)? < 0 {
            polygon.points[1..].reverse();
        }
        return Ok(Covered { pieces: vec![Geometry::Polygon(polygon)], cleaned, split: false });
    }
    if angles == AngleClass::Diagonal45 {
        return Err("it touches itself and has edges at 45 degrees, so it cannot be divided into shapes that LEF allows".into());
    }
    let rectangles = outline::rectangles(&polygon.points)
        .ok_or("it winds around some area twice, or around two areas in opposite ways, and programs fill that differently")?;
    if rectangles.is_empty() {
        return Err("it encloses no area".into());
    }
    Ok(Covered { pieces: rectangles.into_iter().map(Geometry::Rect).collect(), cleaned, split: true })
}

/// Whether two points of a `PATH` can follow each other.
fn is_segment(a: Point, b: Point) -> bool {
    (a.x == b.x) != (a.y == b.y)
}

/// Write abstracts of cells as LEF.
///
/// [`encode_lef`] checks everything before the first write. An I/O error can leave a part of the file in
/// `output`.
pub fn write_lef<W: Write>(database: &Database, options: &LefOptions, mut output: W) -> Result<()> {
    let bytes = encode_lef(database, options)?;
    output.write_all(&bytes).map_err(|error| Refusal::io(WHAT, error.to_string()))
}

/// Encode the abstract views of cells as a LEF 5.8 file without a technology part.
///
/// The views are written as they are stored, with an `ORIGIN` of minus the lower left corner of the outline.
/// A view that names the structure whose coordinates it has gets a `FOREIGN` statement with that corner as its
/// point. Every pin gets its `DIRECTION`, and one `PORT` for each of its blocks. Shapes stay in the order of
/// their ids. No `ITERATE` and no `UNITS` are written.
///
/// [`read_lef`] returns exactly the definitions of the views from this file. A view for which that would not
/// hold is refused: one with other wires than those with half-width ends and axis-parallel segments, with
/// polygons that are clockwise, touch themselves or have edges at other angles than 0, 45 and 90 degrees,
/// or with names that LEF cannot hold. Identical input gives identical bytes (DB-009).
pub fn encode_lef(database: &Database, options: &LefOptions) -> Result<Vec<u8>> {
    encode_within(database, options, LIMITS)
}

fn encode_within(database: &Database, options: &LefOptions, limits: Limits) -> Result<Vec<u8>> {
    let cells: BTreeSet<CellId> = options.cells.iter().copied().collect();
    if cells.is_empty() {
        return Err(Refusal::invalid(WHAT, "select at least one cell with an abstract view"));
    }
    if cells.len() < options.cells.len() {
        return Err(Refusal::invalid(WHAT, "a cell is selected more than once"));
    }
    let mut writer = Writer {
        text: "VERSION 5.8 ;\nBUSBITCHARS \"[]\" ;\nDIVIDERCHAR \"/\" ;\n\n".to_owned(),
        layer_map: &options.layer_map,
        used: BTreeMap::new(),
        budget: Budget::new(limits),
        place: String::new(),
    };
    let mut names = BTreeSet::new();
    for cell in cells {
        let name = &database.cell(cell)?.name;
        writer.place = format!("cell {}", shown(name));
        let view = database.find_view(cell, ViewKind::Abstract)?.ok_or_else(|| writer.invalid("it has no abstract view"))?;
        if !names.insert(name) {
            return Err(writer.invalid("another selected cell has the same name"));
        }
        writer.write_macro(&database.abstract_definition(view)?)?;
        writer.check_size(limits)?;
    }
    writer.text.push_str("END LIBRARY\n");
    writer.check_size(limits)?;
    Ok(writer.text.into_bytes())
}

struct Writer<'a> {
    text: String,
    layer_map: &'a BTreeMap<LayerId, String>,
    /// The native layer that each LEF name stands for in this file.
    used: BTreeMap<&'a str, LayerId>,
    budget: Budget,
    /// The cell and pin, for refusals.
    place: String,
}

impl Writer<'_> {
    fn invalid(&self, reason: impl Display) -> Refusal {
        Refusal::invalid(WHAT, format!("{}: {reason}", self.place))
    }

    fn unsupported(&self, reason: impl Display) -> Refusal {
        Refusal::unsupported(WHAT, format!("{}: {reason}", self.place))
    }

    fn check_size(&self, limits: Limits) -> Result<()> {
        if self.text.len() as u64 > limits.text {
            return Err(Refusal::unsupported(WHAT, format!("the file has more than {} bytes, which is the limit", limits.text)));
        }
        Ok(())
    }

    fn line(&mut self, depth: usize, content: fmt::Arguments<'_>) {
        for _ in 0..depth {
            self.text.push_str("  ");
        }
        // Writing to a string cannot fail.
        let _ = self.text.write_fmt(content);
        self.text.push('\n');
    }

    /// Check the name of a macro, pin or site and count it.
    fn name(&mut self, what: &str, name: &str) -> Result<()> {
        self.check_name(what, name)?;
        self.budget.name(name).map_err(|reason| self.unsupported(reason))
    }

    fn check_name(&self, what: &str, name: &str) -> Result<()> {
        if !is_name(name) {
            let rule = format!("1 to {MAX_WORD} printable ASCII characters without ; # and quotes, not END, and no backslash at the end");
            return Err(self.invalid(format_args!("LEF cannot hold the {what} name {}: a name has {rule}", shown(name))));
        }
        Ok(())
    }

    fn write_macro(&mut self, definition: &AbstractDefinition) -> Result<()> {
        let AbstractDefinition { name, outline, foreign, class, symmetry, sites, pins, obstructions } = definition;
        self.name("macro", name)?;
        let length = |value: i128| i64::try_from(value).ok().map(|value| Micrometres(value.into()));
        let (min, max) = (outline.min, outline.max);
        let origin = length(-i128::from(min.x)).zip(length(-i128::from(min.y)));
        let size = length(i128::from(max.x) - i128::from(min.x)).zip(length(i128::from(max.y) - i128::from(min.y)));
        let (Some((left, bottom)), Some((width, height))) = (origin, size) else {
            return Err(self.unsupported("its ORIGIN or SIZE does not fit the coordinate range"));
        };

        self.line(0, format_args!("MACRO {name}"));
        if let Some(class) = *class {
            self.line(1, format_args!("CLASS {} ;", words_of(CLASSES, class)));
        }
        if let Some(foreign) = foreign {
            self.check_name("FOREIGN", foreign)?;
            self.budget.name_bytes(foreign).map_err(|reason| self.unsupported(reason))?;
            self.line(1, format_args!("FOREIGN {foreign} {} {} ;", Micrometres(min.x.into()), Micrometres(min.y.into())));
        }
        self.line(1, format_args!("ORIGIN {left} {bottom} ;"));
        self.line(1, format_args!("SIZE {width} BY {height} ;"));
        let Symmetry { x, y, r90 } = *symmetry;
        let axes: Vec<_> = [(x, "X"), (y, "Y"), (r90, "R90")].into_iter().filter(|(has, _)| *has).map(|(_, axis)| axis).collect();
        if !axes.is_empty() {
            self.line(1, format_args!("SYMMETRY {} ;", axes.join(" ")));
        }
        for site in sites {
            self.name("site", site)?;
            self.line(1, format_args!("SITE {site} ;"));
        }
        let cell = self.place.clone();
        for pin in pins {
            self.place = format!("{cell}, pin {}", shown(&pin.name));
            self.write_pin(pin)?;
        }
        self.place = cell;
        if !obstructions.is_empty() {
            self.line(1, format_args!("OBS"));
            self.write_shapes(2, obstructions)?;
            self.line(1, format_args!("END"));
        }
        self.line(0, format_args!("END {name}\n"));
        Ok(())
    }

    fn write_pin(&mut self, pin: &PinDefinition) -> Result<()> {
        let PinDefinition { name, attributes, ports } = pin;
        self.name("pin", name)?;
        self.line(1, format_args!("PIN {name}"));
        self.line(2, format_args!("DIRECTION {} ;", words_of(DIRECTIONS, attributes.direction)));
        if attributes.usage != PinUse::Signal {
            self.line(2, format_args!("USE {} ;", words_of(USES, attributes.usage)));
        }
        if let Some(shape) = attributes.shape {
            self.line(2, format_args!("SHAPE {} ;", words_of(SHAPES, shape)));
        }
        for port in ports {
            self.line(2, format_args!("PORT"));
            self.write_shapes(3, port)?;
            self.line(2, format_args!("END"));
        }
        self.line(1, format_args!("END {name}"));
        Ok(())
    }

    fn write_shapes(&mut self, depth: usize, shapes: &[(LayerId, Geometry)]) -> Result<()> {
        let (mut layer, mut width) = (None, None);
        for (native, geometry) in shapes {
            if layer != Some(*native) {
                let name = self.layer(*native)?;
                self.line(depth, format_args!("LAYER {name} ;"));
                // A reader forgets the width at every LAYER.
                (layer, width) = (Some(*native), None);
            }
            self.budget.shapes(std::slice::from_ref(geometry), None).map_err(|reason| self.unsupported(reason))?;
            self.check_shape(geometry)?;
            match geometry {
                Geometry::Rect(rect) => self.points(depth, "RECT", &[rect.min, rect.max]),
                Geometry::Polygon(polygon) => self.points(depth, "POLYGON", &polygon.points),
                Geometry::Path(path) => {
                    if width != Some(path.width) {
                        self.line(depth, format_args!("WIDTH {} ;", Micrometres(path.width.into())));
                        width = Some(path.width);
                    }
                    self.points(depth, "PATH", &path.points);
                }
                Geometry::Label { .. } => {}
            }
        }
        Ok(())
    }

    /// Refuse a shape that would not read back as it is.
    fn check_shape(&self, geometry: &Geometry) -> Result<()> {
        let at = |points: &[Point]| points.first().map_or_else(String::new, |point| format!(" that starts at ({}, {}) nm", point.x, point.y));
        let too_many = |count: usize| count > MAX_POINTS;
        match geometry {
            Geometry::Rect(rect) if rect.min.x >= rect.max.x || rect.min.y >= rect.max.y => {
                Err(self.invalid(format_args!("the rectangle{} has no area", at(&[rect.min]))))
            }
            Geometry::Rect(_) => Ok(()),
            Geometry::Polygon(Polygon { points }) | Geometry::Path(Path { points, .. }) if too_many(points.len()) => {
                Err(self.unsupported(format_args!("the shape{} has {} points, and the limit is {MAX_POINTS}", at(points), points.len())))
            }
            Geometry::Polygon(polygon) => {
                let refuse = |reason: &str| self.unsupported(format_args!("the polygon{} cannot be written: {reason}", at(&polygon.points)));
                let covered = covered(&polygon.points).map_err(|reason| refuse(&reason))?;
                if covered.pieces != [geometry.clone()] {
                    return Err(refuse("it runs clockwise, touches itself, repeats a point or has a spike, so it would read back as another shape"));
                }
                Ok(())
            }
            Geometry::Path(path) => {
                let refuse = |reason: &str| Err(self.unsupported(format_args!("the wire{} {reason}", at(&path.points))));
                match () {
                    () if path.end != PathEnd::HalfWidth => refuse("does not end half its width after its last points, as every LEF PATH does"),
                    () if path.width <= 0 => refuse("has no width"),
                    () if path.points.len() < 2 => refuse("has fewer than two points"),
                    () if !path.points.windows(2).all(|pair| is_segment(pair[0], pair[1])) => {
                        refuse("has a sloped segment, or one without length, which LEF does not allow")
                    }
                    () => Ok(()),
                }
            }
            Geometry::Label { text, .. } => Err(self.unsupported(format_args!("LEF has no labels, such as {}", shown(text)))),
        }
    }

    fn points(&mut self, depth: usize, statement: &str, points: &[Point]) {
        for _ in 0..depth {
            self.text.push_str("  ");
        }
        self.text.push_str(statement);
        for (index, point) in points.iter().enumerate() {
            // Some readers have a limit on the length of a line.
            if index > 0 && index.is_multiple_of(8) {
                self.text.push_str("\n       ");
            }
            // Writing to a string cannot fail.
            let _ = write!(self.text, " {} {}", Micrometres(point.x.into()), Micrometres(point.y.into()));
        }
        self.text.push_str(" ;\n");
    }
}

impl<'a> Writer<'a> {
    /// The LEF name of a layer.
    fn layer(&mut self, native: LayerId) -> Result<&'a str> {
        let Some(name) = self.layer_map.get(&native) else {
            return Err(self.invalid(format_args!("native layer {} has no LEF name in the layer map", native.0)));
        };
        if !is_name(name) {
            return Err(self.invalid(format_args!("LEF cannot hold the layer name {}", shown(name))));
        }
        let other = *self.used.entry(name).or_insert(native);
        if other != native {
            return Err(self.invalid(format_args!("native layers {} and {} both map to {}", other.0, native.0, shown(name))));
        }
        Ok(name)
    }
}

#[cfg(test)]
mod tests;
