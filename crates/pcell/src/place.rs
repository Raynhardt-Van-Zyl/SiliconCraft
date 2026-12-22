//! Placement arithmetic: spans, folded blocks of equal rectangles, rows of cuts, and the least
//! distance between groups. A block stays folded until the cell has been counted, so counting and
//! placing never expand it.

use std::collections::BTreeMap;

use siliconcraft_geometry::{Coord, Point, Rect};
use siliconcraft_pdk::{LayerId, ViaDef};

use crate::rules::Rules;
use crate::{Refusal, Result};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Axis {
    X,
    Y,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) struct Span {
    pub lo: i128,
    pub hi: i128,
}

impl Span {
    pub const fn new(lo: i128, hi: i128) -> Self {
        Self { lo, hi }
    }

    pub const fn length(self) -> i128 {
        self.hi - self.lo
    }

    pub const fn moved(self, by: i128) -> Self {
        Self::new(self.lo + by, self.hi + by)
    }

    pub const fn grown(self, by: i128) -> Self {
        Self::new(self.lo - by, self.hi + by)
    }

    pub fn union(self, other: Self) -> Self {
        Self::new(self.lo.min(other.lo), self.hi.max(other.hi))
    }

    /// Widen evenly to at least `least`. A spare grid step goes to the high side.
    pub fn widened(self, least: i128, rules: &Rules) -> Self {
        if self.length() >= least {
            return self;
        }
        let lo = self.lo - rules.down((least - self.length()) / 2);
        Self::new(lo, lo + least)
    }
}

/// A rectangle in `i128`, so sums on the way to a result can pass the coordinate range.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Area {
    pub x: Span,
    pub y: Span,
}

impl Area {
    pub const fn new(x: Span, y: Span) -> Self {
        Self { x, y }
    }

    pub fn of(rect: &Rect) -> Self {
        let span = |lo: Coord, hi: Coord| Span::new(i128::from(lo), i128::from(hi));
        Self::new(span(rect.min.x, rect.max.x), span(rect.min.y, rect.max.y))
    }

    pub fn along(&self, axis: Axis) -> Span {
        match axis {
            Axis::X => self.x,
            Axis::Y => self.y,
        }
    }

    pub const fn moved(self, x: i128, y: i128) -> Self {
        Self::new(self.x.moved(x), self.y.moved(y))
    }

    pub const fn grown(self, by: i128) -> Self {
        Self::new(self.x.grown(by), self.y.grown(by))
    }

    pub fn union(self, other: Self) -> Self {
        Self::new(self.x.union(other.x), self.y.union(other.y))
    }

    pub fn to_rect(self, what: &'static str) -> Result<Rect> {
        let coord = |value: i128| Coord::try_from(value).map_err(|_| Refusal::overflow(what));
        Ok(Rect { min: Point { x: coord(self.x.lo)?, y: coord(self.y.lo)? }, max: Point { x: coord(self.x.hi)?, y: coord(self.y.hi)? } })
    }
}

/// The largest number of equal cuts that fits in a span, centred. A spare grid step goes to the high
/// side.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct CutRow {
    pub first: i128,
    pub count: i128,
    pub size: i128,
    pub pitch: i128,
}

impl CutRow {
    /// `None` if not even one cut keeps the margin at both ends. The low end of the span, `margin`,
    /// `size` and `gap` must be on the grid, and `size` and `gap` positive.
    pub fn fit(band: Span, margin: i128, size: i128, gap: i128, rules: &Rules) -> Option<Self> {
        let pitch = size + gap;
        let spare = band.length() - 2 * margin - size;
        if spare < 0 {
            return None;
        }
        let count = spare / pitch + 1;
        let free = band.length() - (count * pitch - gap);
        Some(Self { first: band.lo + rules.down(free / 2), count, size, pitch })
    }

    pub const fn span(&self) -> Span {
        Span::new(self.first, self.first + (self.count - 1) * self.pitch + self.size)
    }
}

/// Equal rectangles on one layer in rows and columns.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Block<'a> {
    pub layer: LayerId,
    /// The via whose cuts these are.
    pub via: Option<&'a ViaDef>,
    /// The rectangle of the lowest row and leftmost column.
    pub first: Area,
    pub columns: i128,
    pub rows: i128,
    pub column_pitch: i128,
    pub row_pitch: i128,
}

impl<'a> Block<'a> {
    pub const fn one(layer: LayerId, area: Area) -> Self {
        Self::columns(layer, area, 1, 0)
    }

    pub const fn columns(layer: LayerId, first: Area, columns: i128, column_pitch: i128) -> Self {
        Self { layer, via: None, first, columns, rows: 1, column_pitch, row_pitch: 0 }
    }

    /// The cuts where the columns of `x` meet the rows of `y`.
    pub const fn cuts(via: &'a ViaDef, x: CutRow, y: CutRow) -> Self {
        let first = Area::new(Span::new(x.first, x.first + x.size), Span::new(y.first, y.first + y.size));
        Self { layer: via.cut, via: Some(via), first, columns: x.count, rows: y.count, column_pitch: x.pitch, row_pitch: y.pitch }
    }

    pub const fn moved(self, x: i128, y: i128) -> Self {
        Self { first: self.first.moved(x, y), ..self }
    }

    pub fn bounds(&self) -> Area {
        self.first.union(self.first.moved((self.columns - 1) * self.column_pitch, (self.rows - 1) * self.row_pitch))
    }

    pub fn areas(self) -> impl Iterator<Item = Area> {
        (0..self.rows).flat_map(move |row| (0..self.columns).map(move |column| self.first.moved(column * self.column_pitch, row * self.row_pitch)))
    }
}

/// How many rectangles the blocks hold. A product beyond `i128` counts as `i128::MAX`.
pub(crate) fn count(blocks: &[Block]) -> i128 {
    blocks.iter().fold(0, |total: i128, block| total.saturating_add(block.columns.saturating_mul(block.rows)))
}

/// Shapes that move together, as one bounding box per layer.
#[derive(Debug, Clone, Default)]
pub(crate) struct Group(BTreeMap<LayerId, Area>);

impl Group {
    pub fn of(blocks: &[Block]) -> Self {
        let mut group = Self::default();
        for block in blocks {
            group.add(block.layer, block.bounds());
        }
        group
    }

    pub fn add(&mut self, layer: LayerId, area: Area) {
        self.0.entry(layer).and_modify(|bounds| *bounds = bounds.union(area)).or_insert(area);
    }

    pub fn get(&self, layer: LayerId) -> Option<Area> {
        self.0.get(&layer).copied()
    }

    pub fn moved(&self, x: i128, y: i128) -> Self {
        Self(self.0.iter().map(|(&layer, area)| (layer, area.moved(x, y))).collect())
    }

    pub fn union(&self, other: &Self) -> Self {
        let mut group = self.clone();
        for (&layer, &area) in &other.0 {
            group.add(layer, area);
        }
        group
    }
}

/// The least move of `upper` along the axis for which every layer pair with a declared spacing has at
/// least that gap, and no layer of one group reaches past any layer of the other. The second part
/// matters for pairs without a rule: nothing else keeps a tap implant off the end of a gate.
pub(crate) fn shift(rules: &Rules, lower: &Group, upper: &Group, axis: Axis) -> i128 {
    let pairs = lower.0.iter().flat_map(|below| upper.0.iter().map(move |above| (below, above)));
    pairs.map(|((&a, below), (&b, above))| below.along(axis).hi + rules.spacing(a, b).unwrap_or(0) - above.along(axis).lo).max().unwrap_or(0)
}

/// One rectangle of `outer` over the group: around every layer with a declared enclosure in `outer`,
/// and around the layers in `whole` even without one. It is widened evenly to the minimum width, and
/// in height to the minimum area.
pub(crate) fn cover(rules: &Rules, outer: LayerId, group: &Group, whole: &[LayerId]) -> Result<Area> {
    let margins = group.0.iter().filter_map(|(&layer, &area)| {
        let margin = rules.enclosure(layer, outer).or(whole.contains(&layer).then_some(0))?;
        Some(area.grown(margin))
    });
    let bounds = margins
        .reduce(Area::union)
        .ok_or_else(|| Refusal::unsupported(rules.what, format!("no layer of the cell has an enclosure in {}", rules.name(outer))))?;
    let least = rules.width(outer).unwrap_or(0);
    let x = bounds.x.widened(least, rules);
    let y = bounds.y.widened(least.max(rules.height_for_area(outer, x.length())?), rules);
    Ok(Area::new(x, y))
}
