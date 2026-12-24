//! Displacements, and the repetitions and point lists made of them.
//!
//! For repetitions of the types 5, 7 and 11 the draft gives two orders of the first two numbers. The table and the
//! text of section 7.6 have the dimension before the grid, and the grammar in section 36 the other way around. The
//! table is what this reads.

use std::io::Read;

use super::source::Source;
use super::{Result, VECTOR_BYTES, Vector};

/// How the copies of an element lie relative to the first one.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Repetition {
    /// Even steps in one or two directions.
    Grid { columns: u64, rows: u64, column: Vector, row: Vector },
    /// Any other places. The first one is the element itself, at (0, 0).
    Places(Vec<Vector>),
}

impl Repetition {
    pub(super) fn count(&self) -> Option<u64> {
        match self {
            Self::Grid { columns, rows, .. } => columns.checked_mul(*rows),
            Self::Places(places) => u64::try_from(places.len()).ok(),
        }
    }

    /// Where the copies are, without the first one.
    pub(super) fn copies(&self) -> impl Iterator<Item = Result<Vector>> {
        let (grid, places) = match self {
            &Self::Grid { columns, rows, column, row } => (Some((columns, rows, column, row)), &[][..]),
            Self::Places(places) => (None, &places[..]),
        };
        let grid = grid.into_iter().flat_map(|(columns, rows, column, row)| {
            (0..rows).flat_map(move |down| (0..columns).map(move |along| column.times(along.into())?.plus(row.times(down.into())?)))
        });
        grid.chain(places.iter().copied().map(Ok)).skip(1)
    }
}

/// The two uses of a point list, which leave out different points.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Outline {
    /// The list goes on to the starting point, which it does not repeat.
    Closed,
    Open,
}

impl<R: Read> Source<R> {
    /// A displacement parallel to an axis, or also between the axes if `bits` is 3.
    fn directed(&mut self, bits: u32) -> Result<Vector> {
        let value = self.unsigned()?;
        // The largest integer read is far below the largest i128, here and below.
        Ok(Vector::towards(value & ((1 << bits) - 1), (value >> bits) as i128))
    }

    /// A displacement in any direction: a `g-delta`.
    fn displacement(&mut self) -> Result<Vector> {
        let value = self.unsigned()?;
        if value & 1 == 0 {
            return Ok(Vector::towards(value >> 1 & 7, (value >> 4) as i128));
        }
        let x = (value >> 2) as i128;
        Ok(Vector { x: if value & 2 == 0 { x } else { -x }, y: self.signed()? })
    }

    /// The number of columns, rows or copies. The file has two less.
    fn dimension(&mut self) -> Result<u64> {
        let count = self.count()?;
        count.checked_add(2).ok_or_else(|| self.unsupported(format_args!("a repetition with {count} + 2 copies")))
    }

    /// Read a repetition. `None` stands for the previous one.
    pub(super) fn repetition(&mut self) -> Result<Option<Repetition>> {
        let right = |x| Vector { x, y: 0 };
        let up = |y| Vector { x: 0, y };
        let row = |columns, column| Repetition::Grid { columns, rows: 1, column, row: Vector::default() };
        let kind = self.count()?;
        let repetition = match kind {
            0 => return Ok(None),
            1 => {
                let (columns, rows) = (self.dimension()?, self.dimension()?);
                Repetition::Grid { columns, rows, column: right(self.length()?), row: up(self.length()?) }
            }
            2 => row(self.dimension()?, right(self.length()?)),
            3 => Repetition::Grid { columns: 1, rows: self.dimension()?, column: Vector::default(), row: up(self.length()?) },
            4..=7 | 10 | 11 => {
                let count = self.dimension()?;
                let grid = if matches!(kind, 5 | 7 | 11) { self.length()? } else { 1 };
                let mut places = vec![Vector::default()];
                let mut place = Vector::default();
                let mut even = None;
                for _ in 1..count {
                    let step = match kind {
                        4 | 5 => right(self.length()?),
                        6 | 7 => up(self.length()?),
                        _ => self.displacement()?,
                    };
                    let step = step.times(grid)?;
                    even = Some(even.unwrap_or(Some(step)).filter(|&first| first == step));
                    place = place.plus(step)?;
                    self.hold(1, VECTOR_BYTES, "copies in a repetition")?;
                    places.push(place);
                }
                match even.flatten() {
                    Some(step) => row(count, step),
                    None => Repetition::Places(places),
                }
            }
            8 => {
                let (columns, rows) = (self.dimension()?, self.dimension()?);
                Repetition::Grid { columns, rows, column: self.displacement()?, row: self.displacement()? }
            }
            9 => row(self.dimension()?, self.displacement()?),
            _ => return Err(self.invalid(format_args!("a repetition of the undefined type {kind}"))),
        };
        Ok(Some(repetition))
    }

    /// Read a point list into the points relative to the first one, which is included.
    pub(super) fn point_list(&mut self, outline: Outline) -> Result<Vec<Vector>> {
        let kind = self.count()?;
        let count = self.count()?;
        if kind > 5 {
            return Err(self.invalid(format_args!("a point list of the undefined type {kind}")));
        }
        let least = if outline == Outline::Closed { 2 } else { 1 };
        if count < least || (outline == Outline::Closed && kind < 2 && count % 2 == 1) {
            return Err(self.invalid(format_args!("a point list of type {kind} with {count} displacements, which are too few or an odd number")));
        }
        let mut points = vec![Vector::default()];
        let (mut point, mut step) = (Vector::default(), Vector::default());
        for index in 0..count {
            step = match kind {
                0 | 1 => {
                    let length = self.signed()?;
                    if length == 0 {
                        return Err(self.invalid(format_args!("a displacement of 0 in a point list of type {kind}")));
                    }
                    if index % 2 == kind { Vector { x: length, y: 0 } } else { Vector { x: 0, y: length } }
                }
                2 => self.directed(2)?,
                3 => self.directed(3)?,
                4 => self.displacement()?,
                _ => step.plus(self.displacement()?)?,
            };
            point = point.plus(step)?;
            self.hold(1, VECTOR_BYTES, "points in a list")?;
            points.push(point);
        }
        if outline == Outline::Open {
            return Ok(points);
        }
        // The last displacements are left out: two of them if the directions alternate, and one otherwise.
        let closes = match kind {
            0 => {
                points.push(Vector { x: 0, y: point.y });
                true
            }
            1 => {
                points.push(Vector { x: point.x, y: 0 });
                true
            }
            2 => point.x == 0 || point.y == 0,
            3 => point.directed().is_some(),
            _ => true,
        };
        if !closes {
            return Err(self.invalid(format_args!("a point list of type {kind} whose last side has another direction than its type allows")));
        }
        Ok(points)
    }
}

#[cfg(test)]
mod tests;
