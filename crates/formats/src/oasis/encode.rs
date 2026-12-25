//! The numbers, strings and records of an export.

use std::collections::BTreeMap;

use siliconcraft_database::{ArraySpec, Geometry, Instance, Shape};
use siliconcraft_geometry::{Path, PathEnd, Point, Polygon, Rect, Rotation};
use siliconcraft_pdk::GdsLayer;

use super::*;

#[derive(Default)]
pub(super) struct Encoder {
    pub(super) bytes: Vec<u8>,
}

impl Encoder {
    pub(super) fn unsigned(&mut self, value: impl Into<u128>) {
        let mut value = value.into();
        while value > 0x7f {
            self.bytes.push(value as u8 | 0x80);
            value >>= 7;
        }
        self.bytes.push(value as u8);
    }

    /// A number with its sign in the lowest bit. All numbers here are sums of a few coordinates, far below 2^127.
    fn signed(&mut self, value: i128) {
        self.unsigned(value.unsigned_abs() << 1 | u128::from(value < 0));
    }

    pub(super) fn string(&mut self, bytes: &[u8]) {
        self.unsigned(bytes.len() as u64);
        self.bytes.extend_from_slice(bytes);
    }

    /// A displacement in any direction: a `g-delta`.
    fn displacement(&mut self, by: Vector) {
        if let Some((direction, length)) = by.directed() {
            self.unsigned(length << 4 | direction << 1);
        } else {
            self.unsigned(by.x.unsigned_abs() << 2 | u128::from(by.x < 0) << 1 | 1);
            self.signed(by.y);
        }
    }

    /// The shortest type of point list for these sides. A closed outline leaves out the sides that follow from the others.
    fn point_list(&mut self, sides: &[Vector], is_closed: bool) {
        let alternates = |first_is_vertical: bool| {
            let fits = |(index, side): (usize, &Vector)| {
                let (along, across) = if (index % 2 == 1) != first_is_vertical { (side.y, side.x) } else { (side.x, side.y) };
                along != 0 && across == 0
            };
            (!is_closed || sides.len().is_multiple_of(2)) && sides.iter().enumerate().all(fits)
        };
        let directions = |most: u128| sides.iter().all(|side| side.directed().is_some_and(|(direction, _)| direction <= most));
        let kind = match () {
            () if alternates(false) => 0u64,
            () if alternates(true) => 1,
            () if directions(3) => 2,
            () if directions(7) => 3,
            () => 4,
        };
        let implied = if !is_closed {
            0
        } else if kind < 2 {
            2
        } else {
            1
        };
        let sides = sides.get(..sides.len().saturating_sub(implied)).unwrap_or_default();
        self.unsigned(kind);
        self.unsigned(sides.len() as u64);
        for side in sides {
            match (kind, side.directed()) {
                (0 | 1, _) => self.signed(side.x + side.y),
                (2, Some((direction, length))) => self.unsigned(length << 2 | direction),
                (3, Some((direction, length))) => self.unsigned(length << 3 | direction),
                _ => self.displacement(*side),
            }
        }
    }
}

/// The texts of all labels, each with a number.
#[derive(Default)]
pub(super) struct Texts<'a> {
    numbers: BTreeMap<&'a str, u64>,
    pub(super) in_order: Vec<&'a str>,
}

impl<'a> Texts<'a> {
    fn number(&mut self, text: &'a str) -> u64 {
        let next = self.in_order.len() as u64;
        *self.numbers.entry(text).or_insert_with(|| {
            self.in_order.push(text);
            next
        })
    }
}

/// What the records so far had, so that later ones can leave it out.
#[derive(Default)]
struct Last {
    placed: Vector,
    drawn: Vector,
    labelled: Vector,
    layer: Option<u16>,
    datatype: Option<u16>,
    text_layer: Option<u16>,
    text_type: Option<u16>,
    text: Option<u64>,
    cell: Option<u64>,
    width: Option<i128>,
    height: Option<i128>,
    polygon: Option<Vec<Vector>>,
    path: Option<Vec<Vector>>,
    half_width: Option<i128>,
    end: Option<PathEnd>,
    radius: Option<i128>,
    repetition: Option<ArraySpec>,
}

/// The bit of a record that has a field, if the field is not the last one again.
fn bit<T: PartialEq>(bit: u8, last: &mut Option<T>, value: T) -> u8 {
    let value = Some(value);
    if *last == value {
        return 0;
    }
    *last = value;
    bit
}

/// The displacement from the last position, and the bits for its two numbers.
fn step(last: &mut Vector, to: Vector, x_bit: u8, y_bit: u8) -> (Vector, u8) {
    let by = Vector { x: to.x - last.x, y: to.y - last.y };
    *last = to;
    (by, if by.x == 0 { 0 } else { x_bit } | if by.y == 0 { 0 } else { y_bit })
}

/// What an import holds in memory up to a place in the file.
pub(super) struct Budget {
    /// The bytes of the file before the content of the cell.
    pub(super) before: u64,
    pub(super) held: u64,
}

/// Writes the records of one cell.
pub(super) struct CellWriter<'a, 'b> {
    /// Steps of the grid in a nanometre.
    steps: i128,
    used: &'a mut Used<'b>,
    texts: &'a mut Texts<'b>,
    pub(super) content: Encoder,
    last: Last,
    pub(super) budget: Budget,
}

impl<'a, 'b> CellWriter<'a, 'b> {
    pub(super) fn new(steps: i128, used: &'a mut Used<'b>, texts: &'a mut Texts<'b>, budget: Budget) -> Self {
        let mut content = Encoder::default();
        content.unsigned(XYRELATIVE);
        Self { steps, used, texts, content, last: Last::default(), budget }
    }

    fn hold(&mut self, bytes: u64) {
        self.budget.held = self.budget.held.saturating_add(bytes);
    }

    /// Take the memory for a shape with a point list, and return whether the record must have the list. It can leave out
    /// one that is the same as the last. But a file with many copies of a long list in a few bytes each would need more
    /// memory than an import takes for a file of its size.
    fn hold_list(&mut self, points: usize, is_last: bool) -> bool {
        self.hold(shape_bytes(points));
        let read = self.budget.before.saturating_add(self.content.bytes.len() as u64);
        if is_last && HELD.has(self.budget.held.into(), read) {
            return false;
        }
        self.hold(VECTOR_BYTES * points as u64);
        true
    }

    fn at(&self, point: Point) -> Vector {
        Vector { x: i128::from(point.x) * self.steps, y: i128::from(point.y) * self.steps }
    }

    /// The sides between neighbouring points, and the one that closes an outline.
    fn sides(&self, points: &[Point], is_closed: bool) -> Vec<Vector> {
        let ends = points.iter().skip(1).chain(points.first().filter(|_| is_closed));
        let side = |(&from, &to)| {
            let (from, to) = (self.at(from), self.at(to));
            Vector { x: to.x - from.x, y: to.y - from.y }
        };
        points.iter().zip(ends).map(side).collect()
    }

    pub(super) fn write_shape(&mut self, shape: &'b Shape) -> Result<()> {
        let layer = self.used.mapped(shape)?;
        self.used.layer(shape, layer)?;
        match &shape.geometry {
            Geometry::Rect(rect) => {
                export::check_rectangle(WHAT, shape.id, *rect)?;
                self.hold(shape_bytes(0));
                self.write_rectangle(layer, *rect);
            }
            Geometry::Polygon(polygon) => {
                export::check_vertices(WHAT, shape.id, polygon)?;
                export::check_boundary(WHAT, shape.id, polygon)?;
                self.write_polygon(layer, polygon);
            }
            Geometry::Path(path) => {
                export::check_length(WHAT, shape.id, path)?;
                export::check_width(WHAT, shape.id, path)?;
                self.write_path(layer, path);
            }
            Geometry::Label { at, text } => {
                // The database has no empty labels.
                if !is_printable(text.as_bytes()) {
                    return Err(Refusal::unsupported(WHAT, format!("shape {:?} is a label that is not printable ASCII text", shape.id)));
                }
                self.write_text(layer, *at, text);
            }
        }
        Ok(())
    }

    /// Start a record of a shape. `fields` writes what is between its layer and its position.
    fn write_drawn(&mut self, record: u64, layer: GdsLayer, info: u8, at: Vector, fields: impl FnOnce(&mut Encoder)) {
        let layer_bits = bit(0x01, &mut self.last.layer, layer.layer) | bit(0x02, &mut self.last.datatype, layer.datatype);
        let (by, position_bits) = step(&mut self.last.drawn, at, 0x10, 0x08);
        self.content.unsigned(record);
        self.content.bytes.push(info | layer_bits | position_bits);
        self.write_layer(layer, layer_bits);
        fields(&mut self.content);
        self.write_step(by);
    }

    fn write_layer(&mut self, layer: GdsLayer, bits: u8) {
        for (bit, number) in [(0x01, layer.layer), (0x02, layer.datatype)] {
            if bits & bit != 0 {
                self.content.unsigned(number);
            }
        }
    }

    fn write_step(&mut self, by: Vector) {
        for distance in [by.x, by.y].into_iter().filter(|&distance| distance != 0) {
            self.content.signed(distance);
        }
    }

    fn write_rectangle(&mut self, layer: GdsLayer, rect: Rect) {
        let (min, max) = (self.at(rect.min), self.at(rect.max));
        let (width, height) = (max.x - min.x, max.y - min.y);
        let width_bit = bit(0x40, &mut self.last.width, width);
        let height_bit = bit(0x20, &mut self.last.height, height);
        // A square has only a width.
        let height_bit = if width == height { 0x80 } else { height_bit };
        self.write_drawn(RECTANGLE, layer, width_bit | height_bit, min, |content| {
            for (bit, size) in [(0x40, width), (0x20, height)] {
                if (width_bit | height_bit) & bit != 0 {
                    content.unsigned(size.unsigned_abs());
                }
            }
        });
    }

    fn write_polygon(&mut self, layer: GdsLayer, polygon: &Polygon) {
        let sides = self.sides(&polygon.points, true);
        let is_new = self.hold_list(sides.len(), self.last.polygon.as_ref() == Some(&sides));
        let at = polygon.points.first().map(|&point| self.at(point)).unwrap_or_default();
        self.write_drawn(POLYGON, layer, if is_new { 0x20 } else { 0 }, at, |content| {
            if is_new {
                content.point_list(&sides, true);
            }
        });
        self.last.polygon = Some(sides);
    }

    fn write_path(&mut self, layer: GdsLayer, path: &Path) {
        let steps = self.steps;
        let half_width = i128::from(path.width) * steps / 2;
        let end = if path.end == PathEnd::Round { PathEnd::Flush } else { path.end };
        let sides = self.sides(&path.points, false);
        let width_bit = bit(0x40, &mut self.last.half_width, half_width);
        // An end that depends on the width is said again with a new width.
        let end_bit = bit(0x80, &mut self.last.end, end) | if end == PathEnd::HalfWidth { width_bit << 1 } else { 0 };
        let is_new = self.hold_list(path.points.len(), self.last.path.as_ref() == Some(&sides));
        let (first, last) = (path.points.first(), path.points.last());
        let [first, last] = [first, last].map(|point| point.map(|&point| self.at(point)).unwrap_or_default());
        self.write_drawn(PATH, layer, width_bit | end_bit | if is_new { 0x20 } else { 0 }, first, |content| {
            if width_bit != 0 {
                content.unsigned(half_width.unsigned_abs());
            }
            if end_bit != 0 {
                match end {
                    PathEnd::HalfWidth => content.unsigned(0b1010u8),
                    PathEnd::Extended { begin, end } => {
                        content.unsigned(0b1111u8);
                        content.signed(i128::from(begin) * steps);
                        content.signed(i128::from(end) * steps);
                    }
                    PathEnd::Flush | PathEnd::Round => content.unsigned(0b0101u8),
                }
            }
            if is_new {
                content.point_list(&sides, false);
            }
        });
        self.last.path = Some(sides);
        if path.end == PathEnd::Round {
            for at in [first, last] {
                let radius_bit = bit(0x20, &mut self.last.radius, half_width);
                self.write_drawn(CIRCLE, layer, radius_bit, at, |content| {
                    if radius_bit != 0 {
                        content.unsigned(half_width.unsigned_abs());
                    }
                });
            }
        }
    }

    fn write_text(&mut self, layer: GdsLayer, at: Point, text: &'b str) {
        // The first use of a text also takes a name.
        self.hold(shape_bytes(0) + NAME_BYTES + (1 + LABEL_CHARACTER_BYTES) * text.len() as u64);
        let number = self.texts.number(text);
        let text_bit = bit(0x40, &mut self.last.text, number);
        let layer_bits = bit(0x01, &mut self.last.text_layer, layer.layer) | bit(0x02, &mut self.last.text_type, layer.datatype);
        let at = self.at(at);
        let (by, position_bits) = step(&mut self.last.labelled, at, 0x10, 0x08);
        self.content.unsigned(TEXT);
        // The string has a number.
        self.content.bytes.push(text_bit | 0x20 | layer_bits | position_bits);
        if text_bit != 0 {
            self.content.unsigned(number);
        }
        self.write_layer(layer, layer_bits);
        self.write_step(by);
    }

    pub(super) fn write_instance(&mut self, instance: &Instance, master: u64) -> Result<()> {
        export::check_instance(WHAT, instance)?;
        self.hold(PLACEMENT_BYTES);
        let cell_bit = bit(0x80, &mut self.last.cell, master);
        let at = self.at(instance.transform.offset);
        let (by, position_bits) = step(&mut self.last.placed, at, 0x20, 0x10);
        let quarters = match instance.transform.rotation {
            Rotation::R0 => 0,
            Rotation::R90 => 1,
            Rotation::R180 => 2,
            Rotation::R270 => 3,
        };
        let array = instance.array.filter(|array| (array.columns, array.rows) != (1, 1));
        let array_bit = if array.is_some() { 0x08 } else { 0 };
        self.content.unsigned(PLACEMENT);
        // The cell has a number.
        self.content.bytes.push(cell_bit | 0x40 | position_bits | array_bit | quarters << 1 | u8::from(instance.transform.mirror_x));
        if cell_bit != 0 {
            self.content.unsigned(master);
        }
        self.write_step(by);
        if let Some(array) = array {
            self.write_array(array);
        }
        Ok(())
    }

    /// An array of more than one placement, with the shortest type of repetition for it.
    fn write_array(&mut self, array: ArraySpec) {
        let goes_right = |pitch: Point| pitch.y == 0 && pitch.x >= 0;
        let goes_up = |pitch: Point| pitch.x == 0 && pitch.y >= 0;
        // A single row or column has only one distance.
        let none = Point { x: 0, y: 0 };
        let array = match (array.columns, array.rows) {
            (_, 1) => ArraySpec { row_pitch: none, ..array },
            (1, _) if goes_up(array.row_pitch) => ArraySpec { column_pitch: none, ..array },
            (1, rows) => ArraySpec { columns: rows, rows: 1, column_pitch: array.row_pitch, row_pitch: none },
            _ => array,
        };
        if bit(1, &mut self.last.repetition, array) == 0 {
            self.content.unsigned(0u8);
            return;
        }
        let ArraySpec { columns, rows, column_pitch, row_pitch } = array;
        let (column, row) = (self.at(column_pitch), self.at(row_pitch));
        let is_straight = goes_right(column_pitch) && goes_up(row_pitch);
        let kind = match (columns, rows) {
            (_, 1) if is_straight => 2u8,
            (1, _) => 3,
            (_, 1) => 9,
            _ if is_straight => 1,
            _ => 8,
        };
        self.content.unsigned(kind);
        // The numbers of columns and rows are written less two.
        for count in [columns, rows].into_iter().filter(|&count| count > 1) {
            self.content.unsigned(count - 2);
        }
        if columns > 1 {
            if is_straight { self.content.unsigned(column.x.unsigned_abs()) } else { self.content.displacement(column) }
        }
        if rows > 1 {
            if is_straight { self.content.unsigned(row.y.unsigned_abs()) } else { self.content.displacement(row) }
        }
    }
}
