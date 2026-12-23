//! Widened placement bounds and exact array block pruning.

use siliconcraft_database::ArraySpec;
use siliconcraft_geometry::{Coord, Point, Rect, Rotation, Transform};

use super::{Refusal, Result, WHAT};

mod lattice;
use lattice::{CollinearWindow, ceil_div};

pub(super) type WidePoint = [i128; 2];

fn overflow() -> Refusal {
    Refusal::overflow(WHAT)
}

fn widen(point: Point) -> WidePoint {
    [point.x.into(), point.y.into()]
}

fn add(a: WidePoint, b: WidePoint) -> Result<WidePoint> {
    Ok([a[0].checked_add(b[0]).ok_or_else(overflow)?, a[1].checked_add(b[1]).ok_or_else(overflow)?])
}

fn subtract(a: WidePoint, b: WidePoint) -> Result<WidePoint> {
    Ok([a[0].checked_sub(b[0]).ok_or_else(overflow)?, a[1].checked_sub(b[1]).ok_or_else(overflow)?])
}

#[derive(Debug, Clone, Copy)]
pub(super) struct WideRect {
    pub(super) min: WidePoint,
    pub(super) max: WidePoint,
}

impl From<Rect> for WideRect {
    fn from(rect: Rect) -> Self {
        Self { min: widen(rect.min), max: widen(rect.max) }
    }
}

impl WideRect {
    fn from_corners(a: WidePoint, b: WidePoint) -> Self {
        Self { min: [a[0].min(b[0]), a[1].min(b[1])], max: [a[0].max(b[0]), a[1].max(b[1])] }
    }

    pub(super) fn union(self, other: Self) -> Self {
        Self {
            min: [self.min[0].min(other.min[0]), self.min[1].min(other.min[1])],
            max: [self.max[0].max(other.max[0]), self.max[1].max(other.max[1])],
        }
    }

    pub(super) fn intersection(self, other: Self) -> Option<Self> {
        let min = [self.min[0].max(other.min[0]), self.min[1].max(other.min[1])];
        let max = [self.max[0].min(other.max[0]), self.max[1].min(other.max[1])];
        (min[0] <= max[0] && min[1] <= max[1]).then_some(Self { min, max })
    }

    /// Positions at which `object` overlaps this box, under translation only.
    pub(super) fn offset_window(self, object: Self) -> Result<Self> {
        Ok(Self { min: subtract(self.min, object.max)?, max: subtract(self.max, object.min)? })
    }

    /// The bounding box of this box displaced by any offset in `offsets`.
    pub(super) fn displaced(self, offsets: Self) -> Result<Self> {
        Ok(Self { min: add(self.min, offsets.min)?, max: add(self.max, offsets.max)? })
    }

    pub(super) fn narrow(self) -> Result<Rect> {
        let narrow = |[x, y]: WidePoint| -> Result<Point> {
            Ok(Point { x: Coord::try_from(x).map_err(|_| overflow())?, y: Coord::try_from(y).map_err(|_| overflow())? })
        };
        Ok(Rect { min: narrow(self.min)?, max: narrow(self.max)? })
    }

    pub(super) fn clipped_native(self) -> Result<Option<Rect>> {
        let limits = Self { min: [Coord::MIN.into(); 2], max: [Coord::MAX.into(); 2] };
        self.intersection(limits).map(Self::narrow).transpose()
    }

    /// Range of one projection, if all products and sums fit. An oversized projection only
    /// prevents this pruning test; coordinate-box comparisons can still decide the query.
    fn project(self, [x, y]: WidePoint) -> Option<[i128; 2]> {
        let (a, b) = (x.checked_mul(self.min[0])?, x.checked_mul(self.max[0])?);
        let (c, d) = (y.checked_mul(self.min[1])?, y.checked_mul(self.max[1])?);
        Some([a.min(b).checked_add(c.min(d))?, a.max(b).checked_add(c.max(d))?])
    }
}

/// A native Manhattan orientation with a widened translation. The `Transform` stores zero
/// translation here, so its existing composition and inverse rules apply to the orientation alone.
#[derive(Debug, Clone, Copy, Default)]
pub(super) struct WideTransform {
    orientation: Transform,
    offset: WidePoint,
}

impl From<Transform> for WideTransform {
    fn from(transform: Transform) -> Self {
        Self { orientation: Transform { offset: Point::default(), ..transform }, offset: widen(transform.offset) }
    }
}

impl WideTransform {
    pub(super) fn place(self, point: WidePoint) -> Result<WidePoint> {
        add(orient(self.orientation, point)?, self.offset)
    }

    /// Where a placed point is in the placed cell's own coordinates.
    pub(super) fn local(self, point: WidePoint) -> Result<WidePoint> {
        orient(self.orientation.inverse()?, subtract(point, self.offset)?)
    }

    /// The placement as numbers that are equal only for equal placements: the orientation from 0 to 7, and
    /// the translation.
    pub(super) fn key(self) -> (u8, WidePoint) {
        (self.orientation.rotation.quarter_turns() + 4 * u8::from(self.orientation.mirror_x), self.offset)
    }

    /// Whether the placed cell's x axis runs along the y axis.
    pub(super) fn swaps_axes(self) -> bool {
        self.orientation.rotation.quarter_turns() % 2 == 1
    }

    pub(super) fn translated(self, shift: WidePoint) -> Result<Self> {
        Ok(Self { offset: add(self.offset, shift)?, ..self })
    }

    /// Apply this placement and then its parent placement.
    pub(super) fn compose(self, parent: Self) -> Result<Self> {
        Ok(Self { orientation: self.orientation.compose(&parent.orientation)?, offset: parent.place(self.offset)? })
    }

    pub(super) fn place_rect(self, rect: WideRect) -> Result<WideRect> {
        Ok(WideRect::from_corners(self.place(rect.min)?, self.place(rect.max)?))
    }

    pub(super) fn local_rect(self, rect: WideRect) -> Result<WideRect> {
        let inverse_orientation = self.orientation.inverse()?;
        let local = |point| orient(inverse_orientation, subtract(point, self.offset)?);
        Ok(WideRect::from_corners(local(rect.min)?, local(rect.max)?))
    }
}

fn orient(orientation: Transform, [x, y]: WidePoint) -> Result<WidePoint> {
    let neg = |value: i128| value.checked_neg().ok_or_else(overflow);
    // Combine reflection and rotation before negation, so two reflections of the same axis
    // cannot overflow an intermediate coordinate that survives unchanged.
    match (orientation.rotation, orientation.mirror_x) {
        (Rotation::R0, false) => Ok([x, y]),
        (Rotation::R0, true) => Ok([x, neg(y)?]),
        (Rotation::R90, false) => Ok([neg(y)?, x]),
        (Rotation::R90, true) => Ok([y, x]),
        (Rotation::R180, false) => Ok([neg(x)?, neg(y)?]),
        (Rotation::R180, true) => Ok([neg(x)?, y]),
        (Rotation::R270, false) => Ok([y, neg(x)?]),
        (Rotation::R270, true) => Ok([neg(y)?, neg(x)?]),
    }
}

#[derive(Debug, Clone, Copy)]
struct IndexRange {
    first: u32,
    last: u32,
}

impl IndexRange {
    fn split(self) -> Option<[Self; 2]> {
        if self.first == self.last {
            return None;
        }
        let middle = self.first + (self.last - self.first) / 2;
        Some([Self { last: middle, ..self }, Self { first: middle + 1, ..self }])
    }

    /// Split off the first `count` indices in the chosen direction, leaving a nonempty tail.
    fn split_prefix(self, count: u32, reversed: bool) -> [Self; 2] {
        if reversed {
            let cut = self.last - count;
            [Self { first: cut + 1, ..self }, Self { last: cut, ..self }]
        } else {
            let cut = self.first + count;
            [Self { last: cut - 1, ..self }, Self { first: cut, ..self }]
        }
    }

    fn displacement(self, pitch: Point) -> u128 {
        u128::from(self.last - self.first) * u128::from(pitch.x.unsigned_abs().max(pitch.y.unsigned_abs()))
    }

    fn restrict(self, [min, max]: [i128; 2], denominator: i128) -> Option<Self> {
        let lower = ceil_div(min, denominator);
        let upper = max.div_euclid(denominator);
        let first = lower.max(i128::from(self.first));
        let last = upper.min(i128::from(self.last));
        if first > last {
            return None;
        }
        Some(Self { first: u32::try_from(first).ok()?, last: u32::try_from(last).ok()? })
    }

    fn offsets(self, pitch: Point) -> WideRect {
        WideRect::from_corners(scaled_pitch(pitch, self.first), scaled_pitch(pitch, self.last))
    }
}

fn scaled_pitch(pitch: Point, index: u32) -> WidePoint {
    // Each product of a signed i64 pitch and an unsigned u32 index fits in i128.
    [i128::from(pitch.x) * i128::from(index), i128::from(pitch.y) * i128::from(index)]
}

#[derive(Debug, Clone, Copy)]
pub(super) struct IndexBlock {
    columns: IndexRange,
    rows: IndexRange,
}

#[derive(Debug, Clone, Copy)]
pub(super) struct EquivalentIndices {
    block: IndexBlock,
    column_step: i64,
    row_step: i64,
}

impl EquivalentIndices {
    pub(super) fn next(self, (column, row): (u32, u32)) -> Option<(u32, u32)> {
        let column = u32::try_from(i64::from(column) + self.column_step).ok()?;
        let row = u32::try_from(i64::from(row) + self.row_step).ok()?;
        let within = |index, range: IndexRange| (range.first..=range.last).contains(&index);
        (within(column, self.block.columns) && within(row, self.block.rows)).then_some((column, row))
    }
}

#[derive(Debug, Clone, Copy)]
pub(super) enum ArrayWindow {
    Bounds(WideRect),
    Collinear(CollinearWindow),
}

impl ArrayWindow {
    pub(super) fn intersects(self, block: IndexBlock, array: ArraySpec) -> bool {
        match self {
            Self::Bounds(bounds) => block.envelope(array).intersection(bounds).is_some(),
            Self::Collinear(collinear) => collinear.intersects(block),
        }
    }

    pub(super) fn representatives(self, block: IndexBlock) -> Option<([IndexBlock; 2], EquivalentIndices)> {
        match self {
            Self::Bounds(_) => None,
            Self::Collinear(collinear) => collinear.representatives(block),
        }
    }
}

impl IndexBlock {
    pub(super) fn all(array: ArraySpec) -> Option<Self> {
        Some(Self {
            columns: IndexRange { first: 0, last: array.columns.checked_sub(1)? },
            rows: IndexRange { first: 0, last: array.rows.checked_sub(1)? },
        })
    }

    /// How many columns and rows, which is at least one of each.
    pub(super) fn counts(self) -> [u32; 2] {
        // The last index is below the u32 count of the array.
        [self.columns, self.rows].map(|range| range.last - range.first + 1)
    }

    /// The distance between neighbours along x and y, if the columns and the rows run along different axes.
    /// A direction with one element has no distance and runs along any axis.
    pub(super) fn axis_pitches(self, array: ArraySpec) -> Option<[u128; 2]> {
        let pitch = |pitch: Point, count: u32| if count > 1 { [pitch.x, pitch.y].map(|step| u128::from(step.unsigned_abs())) } else { [0; 2] };
        let [columns, rows] = self.counts();
        let (columns, rows) = (pitch(array.column_pitch, columns), pitch(array.row_pitch, rows));
        // One of the two in each sum is zero.
        ((columns[1] == 0 && rows[0] == 0) || (columns[0] == 0 && rows[1] == 0)).then(|| [columns[0] + rows[0], columns[1] + rows[1]])
    }

    pub(super) fn first(self) -> (u32, u32) {
        (self.columns.first, self.rows.first)
    }

    pub(super) fn offset(self, array: ArraySpec) -> Result<WidePoint> {
        add(scaled_pitch(array.column_pitch, self.columns.first), scaled_pitch(array.row_pitch, self.rows.first))
    }

    pub(super) fn envelope(self, array: ArraySpec) -> WideRect {
        let columns = self.columns.offsets(array.column_pitch);
        let rows = self.rows.offsets(array.row_pitch);
        // Each pitch displacement uses at most 95 bits in magnitude, so their sum fits.
        WideRect {
            min: [columns.min[0] + rows.min[0], columns.min[1] + rows.min[1]],
            max: [columns.max[0] + rows.max[0], columns.max[1] + rows.max[1]],
        }
    }

    pub(super) fn coincident(self, array: ArraySpec) -> bool {
        self.columns.displacement(array.column_pitch) == 0 && self.rows.displacement(array.row_pitch) == 0
    }

    pub(super) fn split(self, array: ArraySpec) -> Option<[Self; 2]> {
        let columns = self.columns.split();
        let rows = self.rows.split();
        match (columns, rows) {
            (Some(columns), Some(rows)) => {
                let column_displacement = self.columns.displacement(array.column_pitch);
                let row_displacement = self.rows.displacement(array.row_pitch);
                if (column_displacement, self.columns.last - self.columns.first) >= (row_displacement, self.rows.last - self.rows.first) {
                    Some(columns.map(|columns| Self { columns, ..self }))
                } else {
                    Some(rows.map(|rows| Self { rows, ..self }))
                }
            }
            (Some(columns), None) => Some(columns.map(|columns| Self { columns, ..self })),
            (None, Some(rows)) => Some(rows.map(|rows| Self { rows, ..self })),
            (None, None) => None,
        }
    }

    /// For independent pitches, bound each index by projecting the offset box onto the normal
    /// to the other pitch. An oversized projection falls back to coordinate-box pruning.
    /// Parallel pitches reduce the offset box to an exact interval along their common line.
    pub(super) fn restrict(mut self, array: ArraySpec, bounds: WideRect) -> Option<(Self, ArrayWindow)> {
        let p = widen(array.column_pitch);
        let q = widen(array.row_pitch);
        let mut column_axis = [q[1], -q[0]];
        let mut row_axis = [-p[1], p[0]];
        // The difference of two i64 products fits i128, including pitches of i64::MIN.
        let determinant = p[0] * q[1] - p[1] * q[0];
        if determinant == 0 {
            // Clipping to attainable endpoint bounds also keeps subsequent signed division
            // away from i128 limits, even when the original window spans the full range.
            let bounds = bounds.intersection(self.envelope(array))?;
            let window =
                if p == [0; 2] && q == [0; 2] { ArrayWindow::Bounds(bounds) } else { ArrayWindow::Collinear(CollinearWindow::new(p, q, bounds)?) };
            return Some((self, window));
        }
        if determinant < 0 {
            column_axis = column_axis.map(|value| -value);
            row_axis = row_axis.map(|value| -value);
        }
        let denominator = determinant.abs();
        if let Some(projection) = bounds.project(column_axis) {
            self.columns = self.columns.restrict(projection, denominator)?;
        }
        if let Some(projection) = bounds.project(row_axis) {
            self.rows = self.rows.restrict(projection, denominator)?;
        }
        Some((self, ArrayWindow::Bounds(bounds)))
    }
}
