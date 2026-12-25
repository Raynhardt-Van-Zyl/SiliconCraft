//! The shapes, texts and placements in a cell.

use std::io::Read;
use std::rc::Rc;

use siliconcraft_database::{ArraySpec, Geometry};
use siliconcraft_geometry::{Path, PathEnd, Point, Rect, Rotation, Transform};
use siliconcraft_pdk::{GdsLayer, LayerId};

use super::figures::{self, Sizes};
use super::lists::{Outline, Repetition};
use super::names::Name;
use super::source::{Real, Source};
use super::*;
use crate::outline::{self, Change};
use crate::scale::Unfit;

const CLEANED: Finding = Finding::Changed("POLYGON records that lost repeated points or zero-width spikes, with the same area");
const SPLIT: Finding = Finding::Changed("POLYGON records that touch themselves and became rectangles, with the same area");
const SPLIT_SLOPED: Finding =
    Finding::Changed("POLYGON records with sloped sides that touch themselves and became simple polygons, with the same area");
const TRAPEZOIDS: Finding = Finding::Changed("TRAPEZOID and CTRAPEZOID records that became polygons or rectangles");
const ROUND_ENDS: Finding = Finding::Changed("PATH records with a CIRCLE at both ends that became wires with round ends");
const COPIES: Finding =
    Finding::Changed("records with a repetition that became copies, because the design has arrays only for evenly spaced placements");

/// How far a path goes beyond one of its ends.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Extension {
    Flush,
    /// Half the width, which was this.
    Half(i128),
    By(i128),
}

/// What records leave for later ones, which can leave out what stays the same.
#[derive(Default)]
pub(super) struct Modal {
    /// Whether coordinates are relative to the position of the last element of the same kind.
    pub(super) relative: bool,
    placed: Vector,
    drawn: Vector,
    labelled: Vector,
    cell: Option<Name>,
    layer: Option<u64>,
    datatype: Option<u64>,
    text_layer: Option<u64>,
    text_type: Option<u64>,
    text: Option<Name>,
    width: Option<i128>,
    height: Option<i128>,
    polygon: Option<Rc<Vec<Vector>>>,
    path: Option<Rc<Vec<Vector>>>,
    half_width: Option<i128>,
    start: Option<Extension>,
    end: Option<Extension>,
    trapezoid: Option<u64>,
    radius: Option<i128>,
    repetition: Option<Rc<Repetition>>,
    pub(super) has_property_name: bool,
    pub(super) has_property_values: bool,
}

/// A shape of a cell. The string of a label can come later in the file.
pub(super) enum Drawn {
    Shape(Geometry),
    Label { at: Point, text: Name },
}

impl Drawn {
    /// About how much memory it takes.
    fn bytes(&self) -> u64 {
        let points = match self {
            Self::Shape(Geometry::Polygon(polygon)) => polygon.points.len(),
            Self::Shape(Geometry::Path(path)) => path.points.len(),
            _ => 0,
        };
        shape_bytes(points)
    }

    /// The same shape somewhere else, if it stays in the range of coordinates.
    fn moved(&self, by: (i128, i128)) -> Option<Self> {
        let point = |point: &Point| Some(Point { x: shifted(point.x, by.0)?, y: shifted(point.y, by.1)? });
        let points = |points: &[Point]| points.iter().map(point).collect::<Option<Vec<_>>>();
        Some(match self {
            Self::Label { at, text } => Self::Label { at: point(at)?, text: text.clone() },
            Self::Shape(geometry) => Self::Shape(match geometry {
                Geometry::Rect(rect) => Geometry::Rect(Rect { min: point(&rect.min)?, max: point(&rect.max)? }),
                Geometry::Polygon(polygon) => Geometry::Polygon(siliconcraft_geometry::Polygon { points: points(&polygon.points)? }),
                Geometry::Path(path) => Geometry::Path(Path { points: points(&path.points)?, ..*path }),
                Geometry::Label { at, text } => Geometry::Label { at: point(at)?, text: text.clone() },
            }),
        })
    }
}

fn shifted(value: i64, by: i128) -> Option<i64> {
    i64::try_from(i128::from(value).checked_add(by)?).ok()
}

pub(super) struct Placement {
    pub(super) place: Place,
    pub(super) master: Name,
    pub(super) transform: Transform,
    pub(super) array: Option<ArraySpec>,
}

/// A path that can still get round ends from the circles after it.
pub(super) struct RoundEnds {
    /// The position of the path among the shapes of the cell.
    shape: usize,
    layer: LayerId,
    radius: i128,
    start: Vector,
    end: Vector,
    /// Where the circle at the start is, once it was read.
    first: Option<Place>,
}

/// The field of a record. If the record leaves it out, it is that of the last record that had one.
fn field<R: Read, T: Clone>(
    source: &mut Source<R>,
    is_present: bool,
    last: &mut Option<T>,
    name: &str,
    read: impl FnOnce(&mut Source<R>) -> Result<T>,
) -> Result<T> {
    if is_present {
        *last = Some(read(source)?);
    }
    last.clone().ok_or_else(|| left_out(source, name))
}

fn left_out<R: Read>(source: &Source<R>, name: &str) -> Refusal {
    source.invalid(format_args!("it leaves out the {name}, which no record before it in the cell has"))
}

fn position<R: Read>(source: &mut Source<R>, relative: bool, last: &mut Vector, has_x: bool, has_y: bool) -> Result<Vector> {
    let kept = if relative { Vector::default() } else { *last };
    let x = if has_x { source.signed()? } else { kept.x };
    let y = if has_y { source.signed()? } else { kept.y };
    *last = if relative { last.plus(Vector { x, y })? } else { Vector { x, y } };
    Ok(*last)
}

impl<R: Read> Reader<'_, R> {
    pub(super) fn read_rectangle(&mut self) -> Result<()> {
        let info = self.source.byte()?;
        let (is_square, has_height) = (info & 0x80 != 0, info & 0x20 != 0);
        if is_square && has_height {
            return Err(self.source.invalid("a square with a height"));
        }
        let layer = self.layer(info)?;
        let width = field(&mut self.source, info & 0x40 != 0, &mut self.modal.width, "width", Source::length)?;
        if is_square {
            self.modal.height = Some(width);
        }
        let height = field(&mut self.source, has_height, &mut self.modal.height, "height", Source::length)?;
        let at = self.position(info)?;
        let repetition = self.repetition(info & 0x04 != 0)?;
        let rect = self.rectangle(at, Vector { x: width, y: height })?;
        self.draw(layer, vec![rect], repetition.as_deref())
    }

    pub(super) fn read_polygon(&mut self) -> Result<()> {
        let info = self.info(0xc0)?;
        let layer = self.layer(info)?;
        let points = field(&mut self.source, info & 0x20 != 0, &mut self.modal.polygon, "point list", |source| {
            source.point_list(Outline::Closed).map(Rc::new)
        })?;
        let at = self.position(info)?;
        let repetition = self.repetition(info & 0x04 != 0)?;
        let shapes = self.polygon(at, &points)?;
        self.draw(layer, shapes, repetition.as_deref())
    }

    pub(super) fn read_trapezoid(&mut self, record: u64) -> Result<()> {
        let info = self.source.byte()?;
        let layer = self.layer(info)?;
        let width = field(&mut self.source, info & 0x40 != 0, &mut self.modal.width, "width", Source::length)?;
        let height = field(&mut self.source, info & 0x20 != 0, &mut self.modal.height, "height", Source::length)?;
        let delta_a = if record == TRAPEZOID_B { 0 } else { self.source.signed()? };
        let delta_b = if record == TRAPEZOID_A { 0 } else { self.source.signed()? };
        let at = self.position(info)?;
        let repetition = self.repetition(info & 0x04 != 0)?;
        let corners = figures::trapezoid(info & 0x80 != 0, width, height, delta_a, delta_b).map_err(|reason| self.source.invalid(reason))?;
        self.draw_trapezoid(layer, at, corners, repetition.as_deref())
    }

    pub(super) fn read_compact_trapezoid(&mut self) -> Result<()> {
        let info = self.source.byte()?;
        let (has_width, has_height) = (info & 0x40 != 0, info & 0x20 != 0);
        let layer = self.layer(info)?;
        let kind = field(&mut self.source, info & 0x80 != 0, &mut self.modal.trapezoid, "type", Source::count)?;
        let sizes = figures::sizes(kind).ok_or_else(|| self.source.invalid(format_args!("the undefined type {kind}")))?;
        if (sizes == Sizes::Width && has_height) || (sizes == Sizes::Height && has_width) {
            return Err(self.source.invalid(format_args!("a width and a height for type {kind}, which has only one of them")));
        }
        if sizes != Sizes::Height {
            let width = field(&mut self.source, has_width, &mut self.modal.width, "width", Source::length)?;
            if sizes == Sizes::Width {
                self.modal.height = Some(width);
            }
        }
        let height = field(&mut self.source, has_height, &mut self.modal.height, "height", Source::length)?;
        if sizes == Sizes::Height {
            self.modal.width = Some(height);
        }
        let width = self.modal.width.unwrap_or(height);
        let at = self.position(info)?;
        let repetition = self.repetition(info & 0x04 != 0)?;
        let corners = figures::compact_trapezoid(kind, width, height).map_err(|reason| self.source.invalid(reason))?;
        self.draw_trapezoid(layer, at, corners, repetition.as_deref())
    }

    fn draw_trapezoid(&mut self, layer: LayerId, at: Vector, mut corners: Vec<Vector>, repetition: Option<&Repetition>) -> Result<()> {
        corners.dedup();
        if corners.first() == corners.last() {
            corners.pop();
        }
        if corners.len() < 3 {
            return Err(self.source.unsupported("a trapezoid without area"));
        }
        let shapes = match corners[..] {
            // Every figure is listed counter-clockwise, so this is a rectangle from its lower left corner.
            [min, b, max, d] if (b, d) == (Vector { x: max.x, y: min.y }, Vector { x: min.x, y: max.y }) => {
                vec![self.rectangle(at.plus(min)?, Vector { x: max.x - min.x, y: max.y - min.y })?]
            }
            _ => self.polygon(at, &corners)?,
        };
        self.note(TRAPEZOIDS);
        self.draw(layer, shapes, repetition)
    }

    pub(super) fn read_path(&mut self) -> Result<()> {
        let info = self.source.byte()?;
        let layer = self.layer(info)?;
        let half_width = field(&mut self.source, info & 0x40 != 0, &mut self.modal.half_width, "half-width", Source::length)?;
        if info & 0x80 != 0 {
            let scheme = self.source.count()?;
            if scheme > 0x0f {
                return Err(self.source.invalid(format_args!("the undefined extension scheme {scheme}")));
            }
            for (bits, last) in [(scheme >> 2, &mut self.modal.start), (scheme & 3, &mut self.modal.end)] {
                match bits {
                    0 => {}
                    1 => *last = Some(Extension::Flush),
                    2 => *last = Some(Extension::Half(half_width)),
                    _ => *last = Some(Extension::By(self.source.signed()?)),
                }
            }
        }
        let points =
            field(&mut self.source, info & 0x20 != 0, &mut self.modal.path, "point list", |source| source.point_list(Outline::Open).map(Rc::new))?;
        let at = self.position(info)?;
        let repetition = self.repetition(info & 0x04 != 0)?;

        let end = match (self.extension(self.modal.start, half_width)?, self.extension(self.modal.end, half_width)?) {
            (Extension::Flush, Extension::Flush) => PathEnd::Flush,
            (Extension::Half(_), Extension::Half(_)) => PathEnd::HalfWidth,
            (begin, end) => {
                let length = |extension| match extension {
                    Extension::Flush => Ok(0),
                    Extension::Half(length) | Extension::By(length) => self.nanometres("an extension", length),
                };
                PathEnd::Extended { begin: length(begin)?, end: length(end)? }
            }
        };
        let width = self.nanometres("a width", half_width.checked_mul(2).ok_or(Refusal::overflow(WHAT))?)?;
        let path = Path { points: self.points(at, &points)?, width, end };
        if path.end == PathEnd::Flush && repetition.is_none() {
            let shape = self.cells.last().map_or(0, |cell| cell.shapes.len());
            let last = points.last().copied().unwrap_or_default();
            self.ends = Some(RoundEnds { shape, layer, radius: half_width, start: at, end: at.plus(last)?, first: None });
        }
        self.draw(layer, vec![Drawn::Shape(Geometry::Path(path))], repetition.as_deref())
    }

    /// The extension of a path that can have it from an earlier one.
    fn extension(&self, last: Option<Extension>, half_width: i128) -> Result<Extension> {
        match last {
            None => Err(left_out(&self.source, "extension")),
            Some(Extension::Half(earlier)) if earlier != half_width => Err(self.source.unsupported(
                "it leaves out an extension, and the path before it was extended by half of another width; the format does not say which of the two \
                 widths counts",
            )),
            Some(extension) => Ok(extension),
        }
    }

    pub(super) fn read_circle(&mut self) -> Result<()> {
        let info = self.info(0xc0)?;
        let layer = self.layer(info)?;
        let radius = field(&mut self.source, info & 0x20 != 0, &mut self.modal.radius, "radius", Source::length)?;
        let at = self.position(info)?;
        let is_repeated = self.repetition(info & 0x04 != 0)?.is_some();
        let ends = self.ends.take().filter(|ends| {
            let expected = if ends.first.is_none() { ends.start } else { ends.end };
            !is_repeated && (ends.layer, ends.radius, expected) == (layer, radius, at)
        });
        let Some(ends) = ends else {
            return Err(self.stray_circle());
        };
        if ends.first.is_none() {
            self.ends = Some(RoundEnds { first: Some(self.source.place), ..ends });
            return Ok(());
        }
        let shape = self.cells.last_mut().and_then(|cell| cell.shapes.get_mut(ends.shape));
        if let Some((_, Drawn::Shape(Geometry::Path(path)))) = shape {
            path.end = PathEnd::Round;
        }
        self.note(ROUND_ENDS);
        Ok(())
    }

    /// Check that a circle at the start of a path was followed by the one at its end.
    pub(super) fn finish_ends(&mut self) -> Result<()> {
        let Some(RoundEnds { first: Some(first), .. }) = self.ends.take() else {
            return Ok(());
        };
        self.source.move_to(first, "CIRCLE", self.source.cell.clone());
        Err(self.stray_circle())
    }

    fn stray_circle(&self) -> Refusal {
        self.source.unsupported(
            "a circle, which the design cannot hold exactly; only two circles right after a flush PATH are read, as its round ends: the first at its \
             start and the second at its end, on its layer and with half its width as the radius",
        )
    }

    pub(super) fn read_text(&mut self) -> Result<()> {
        let info = self.info(0x80)?;
        let text = field(&mut self.source, info & 0x40 != 0, &mut self.modal.text, "text", |source| {
            if info & 0x20 != 0 {
                return source.count().map(Name::Number);
            }
            let text = source.text("a text", is_printable, "printable ASCII characters")?;
            if text.is_empty() { Err(source.unsupported(EMPTY_TEXT)) } else { Ok(Name::Text(text.into())) }
        })?;
        let layer = field(&mut self.source, info & 0x01 != 0, &mut self.modal.text_layer, "text layer", Source::count)?;
        let kind = field(&mut self.source, info & 0x02 != 0, &mut self.modal.text_type, "text type", Source::count)?;
        let layer = self.native_layer(layer, kind)?;
        let at = position(&mut self.source, self.modal.relative, &mut self.modal.labelled, info & 0x10 != 0, info & 0x08 != 0)?;
        let repetition = self.repetition(info & 0x04 != 0)?;
        if let Name::Number(number) = text {
            self.labels.entry(number).or_insert(self.source.place);
        }
        let label = Drawn::Label { at: self.point(at)?, text };
        self.draw(layer, vec![label], repetition.as_deref())
    }

    pub(super) fn read_placement(&mut self, has_reals: bool) -> Result<()> {
        let info = self.source.byte()?;
        let master = field(&mut self.source, info & 0x80 != 0, &mut self.modal.cell, "cell", |source| {
            if info & 0x40 != 0 {
                return source.count().map(Name::Number);
            }
            read_cell_name(source).map(|name| Name::Text(name.into()))
        })?;
        let quarters = if has_reals {
            if info & 0x04 != 0 {
                let magnification = self.source.real()?;
                self.check_magnification(magnification)?;
            }
            if info & 0x02 != 0 {
                let angle = self.source.real()?;
                quarter_turns(angle).ok_or_else(|| match angle {
                    Real::Float(value) if !value.is_finite() => self.source.invalid("an angle that is not a number"),
                    _ => self.source.unsupported(format_args!("an angle of {angle} degrees, which is not a multiple of 90")),
                })?
            } else {
                0
            }
        } else {
            info >> 1 & 3
        };
        let rotation = match quarters {
            0 => Rotation::R0,
            1 => Rotation::R90,
            2 => Rotation::R180,
            _ => Rotation::R270,
        };
        let at = position(&mut self.source, self.modal.relative, &mut self.modal.placed, info & 0x20 != 0, info & 0x10 != 0)?;
        let repetition = self.repetition(info & 0x08 != 0)?;
        let transform = Transform { mirror_x: info & 0x01 != 0, rotation, offset: self.point(at)? };

        let placement = |place, offset, array| Placement { place, master: master.clone(), transform: Transform { offset, ..transform }, array };
        let place = self.source.place;
        let mut placements = Vec::new();
        match repetition.as_deref() {
            None => {
                self.source.hold(1, PLACEMENT_BYTES, "placements")?;
                placements.push(placement(place, transform.offset, None));
            }
            Some(&Repetition::Grid { columns, rows, column, row }) => {
                self.source.hold(1, PLACEMENT_BYTES, "placements")?;
                let array = self.array(transform.offset, columns, rows, column, row)?;
                placements.push(placement(place, transform.offset, Some(array)));
            }
            Some(places @ Repetition::Places(all)) => {
                self.source.hold(all.len() as u64, PLACEMENT_BYTES, "placements")?;
                placements.push(placement(place, transform.offset, None));
                for by in places.copies() {
                    let (x, y) = self.distance(by?)?;
                    let moved = shifted(transform.offset.x, x).zip(shifted(transform.offset.y, y));
                    let (x, y) = moved.ok_or_else(|| self.too_far())?;
                    placements.push(placement(place, Point { x, y }, None));
                }
                self.note(COPIES);
            }
        }
        if let Some(cell) = self.cells.last_mut() {
            cell.placements.append(&mut placements);
        }
        Ok(())
    }

    fn check_magnification(&self, magnification: Real) -> Result<()> {
        match magnification {
            Real::Fraction { negative: false, above, below } if above == below => Ok(()),
            Real::Float(1.0) => Ok(()),
            Real::Fraction { negative: true, .. } | Real::Fraction { above: 0, .. } => {
                Err(self.source.invalid("a magnification that is not positive"))
            }
            Real::Float(value) if value.is_nan() || value <= 0.0 || value.is_infinite() => {
                Err(self.source.invalid("a magnification that is not a positive number"))
            }
            other => Err(self.source.unsupported(format_args!("a magnification of {other}, and the design has only instances in their own size"))),
        }
    }

    /// The evenly spaced placements of a cell. All of them must be in the range of coordinates.
    fn array(&self, first: Point, columns: u64, rows: u64, column: Vector, row: Vector) -> Result<ArraySpec> {
        let pitch =
            |step: Vector| -> Result<Point> { Ok(Point { x: self.nanometres("a distance", step.x)?, y: self.nanometres("a distance", step.y)? }) };
        let (column_pitch, row_pitch) = (pitch(column)?, pitch(row)?);
        let (Ok(columns), Ok(rows)) = (u32::try_from(columns), u32::try_from(rows)) else {
            return Err(self
                .source
                .unsupported(format_args!("an array of {columns} by {rows} placements, and the design has at most {} each way", u32::MAX)));
        };
        for (along, down) in [(columns - 1, 0), (0, rows - 1), (columns - 1, rows - 1)] {
            let far = |start, across: i64, up: i64| {
                shifted(start, i128::from(along) * i128::from(across) + i128::from(down) * i128::from(up)).ok_or_else(|| self.too_far())
            };
            far(first.x, column_pitch.x, row_pitch.x)?;
            far(first.y, column_pitch.y, row_pitch.y)?;
        }
        Ok(ArraySpec { columns, rows, column_pitch, row_pitch })
    }

    /// The first byte of a record, which says what follows.
    fn info(&mut self, undefined: u8) -> Result<u8> {
        let info = self.source.byte()?;
        if info & undefined != 0 { Err(self.source.invalid(format_args!("undefined bits in its first byte {info:#04x}"))) } else { Ok(info) }
    }

    fn layer(&mut self, info: u8) -> Result<LayerId> {
        let layer = field(&mut self.source, info & 0x01 != 0, &mut self.modal.layer, "layer", Source::count)?;
        let datatype = field(&mut self.source, info & 0x02 != 0, &mut self.modal.datatype, "datatype", Source::count)?;
        self.native_layer(layer, datatype)
    }

    fn native_layer(&mut self, layer: u64, datatype: u64) -> Result<LayerId> {
        match (u16::try_from(layer), u16::try_from(datatype)) {
            (Ok(layer), Ok(datatype)) => {
                self.layers.native(GdsLayer { layer, datatype }, self.source.record).map_err(|reason| self.source.invalid(reason))
            }
            _ => Err(self.source.unsupported(format_args!("layer {layer} and datatype {datatype}: a layer map has numbers up to {}", u16::MAX))),
        }
    }

    fn position(&mut self, info: u8) -> Result<Vector> {
        position(&mut self.source, self.modal.relative, &mut self.modal.drawn, info & 0x10 != 0, info & 0x08 != 0)
    }

    fn repetition(&mut self, is_present: bool) -> Result<Option<Rc<Repetition>>> {
        if !is_present {
            return Ok(None);
        }
        if let Some(repetition) = self.source.repetition()? {
            self.modal.repetition = Some(Rc::new(repetition));
        }
        self.modal.repetition.clone().map(Some).ok_or_else(|| left_out(&self.source, "repetition"))
    }

    fn rectangle(&self, at: Vector, size: Vector) -> Result<Drawn> {
        if size.x <= 0 || size.y <= 0 {
            return Err(self.source.unsupported("a rectangle without area"));
        }
        Ok(Drawn::Shape(Geometry::Rect(Rect { min: self.point(at)?, max: self.point(at.plus(size)?)? })))
    }

    /// The shapes for what points relative to `at` enclose.
    fn polygon(&mut self, at: Vector, points: &[Vector]) -> Result<Vec<Drawn>> {
        let points = self.points(at, points)?;
        let shapes = outline::shapes(WHAT, "the outline", &points, |change| self.note_change(change, points.len()));
        Ok(shapes.map_err(|refusal| self.source.locate(refusal))?.into_iter().map(Drawn::Shape).collect())
    }

    fn note_change(&mut self, change: Change, points: usize) -> Result<()> {
        const DIVIDED: &str = "points in an outline that touches itself";
        let (finding, bytes, what) = match change {
            Change::Cleaned => (CLEANED, POINT_BYTES, "points"),
            Change::Split => (SPLIT, DIVIDED_BYTES, DIVIDED),
            Change::SplitSloped => (SPLIT_SLOPED, DIVIDED_BYTES, DIVIDED),
        };
        self.source.hold(points as u64, bytes, what)?;
        self.note(finding);
        Ok(())
    }

    /// The points of a list in nanometres. A record can use the list of an earlier one, so they take memory again. The
    /// shapes that they become count for it.
    fn points(&self, at: Vector, points: &[Vector]) -> Result<Vec<Point>> {
        self.source.check_room(points.len() as u64, POINT_BYTES, "points")?;
        points.iter().map(|&point| self.point(at.plus(point)?)).collect()
    }

    fn point(&self, at: Vector) -> Result<Point> {
        Ok(Point { x: self.nanometres("an x coordinate", at.x)?, y: self.nanometres("a y coordinate", at.y)? })
    }

    fn nanometres(&self, what: &str, steps: i128) -> Result<i64> {
        self.scale.nanometres(steps).map_err(|unfit| self.unfit(what, steps, unfit))
    }

    /// The distance of a copy, which can be larger than any coordinate.
    fn distance(&self, by: Vector) -> Result<(i128, i128)> {
        let distance = |steps| self.scale.exact(steps).map_err(|unfit| self.unfit("a distance", steps, unfit));
        Ok((distance(by.x)?, distance(by.y)?))
    }

    fn unfit(&self, what: &str, steps: i128, unfit: Unfit) -> Refusal {
        let reason = match unfit {
            Unfit::Fraction => "is not a whole number of nanometres",
            Unfit::TooLarge => "does not fit in 64 bits as nanometres",
        };
        self.source.unsupported(format_args!("{what} of {steps} grid steps of {}, which {reason}", self.scale))
    }

    fn too_far(&self) -> Refusal {
        self.source.unsupported("a copy that does not fit in the 64-bit range of coordinates")
    }

    /// Add shapes to the cell, and their copies.
    fn draw(&mut self, layer: LayerId, shapes: Vec<Drawn>, repetition: Option<&Repetition>) -> Result<()> {
        let bytes = shapes.iter().map(Drawn::bytes).fold(0, u64::saturating_add);
        let count = repetition.map_or(Some(1), Repetition::count).unwrap_or(u64::MAX);
        self.source.hold(count, bytes, "shapes")?;
        let mut copies = Vec::new();
        if let Some(repetition) = repetition {
            for by in repetition.copies() {
                let by = self.distance(by?)?;
                for shape in &shapes {
                    copies.push((layer, shape.moved(by).ok_or_else(|| self.too_far())?));
                }
            }
            self.note(COPIES);
        }
        if let Some(cell) = self.cells.last_mut() {
            cell.shapes.extend(shapes.into_iter().map(|shape| (layer, shape)));
            cell.shapes.append(&mut copies);
        }
        Ok(())
    }
}

/// The quarter turns in an angle, from 0 to 3, if it is an exact multiple of 90 degrees.
fn quarter_turns(angle: Real) -> Option<u8> {
    match angle {
        Real::Fraction { negative, above, below } => {
            let quarter = below.checked_mul(90)?;
            let turns = (above.is_multiple_of(quarter)).then_some(above / quarter % 4)?;
            u8::try_from(if negative { (4 - turns) % 4 } else { turns }).ok()
        }
        // The remainder of floating-point numbers is exact.
        Real::Float(value) => match value % 360.0 {
            0.0 => Some(0),
            90.0 | -270.0 => Some(1),
            180.0 | -180.0 => Some(2),
            270.0 | -90.0 => Some(3),
            _ => None,
        },
    }
}
