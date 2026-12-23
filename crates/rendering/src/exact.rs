//! Slow models of the pixel rules for tests. They cut a shape to each pixel with exact fractions and share no
//! code with the raster.

use std::cmp::Ordering;
use std::collections::BTreeSet;

use proptest::prelude::*;

use crate::grid::{PixelGrid, TICKS_PER_NM};
use crate::outline::Outline;

/// A fraction with a positive denominator. The tests keep coordinates small enough for `i128`.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Fraction(i128, i128);

impl Fraction {
    pub(crate) fn new(over: i128, under: i128) -> Self {
        let sign = under.signum();
        let (mut a, mut b) = (over.abs(), under.abs());
        while b != 0 {
            (a, b) = (b, a % b);
        }
        let shared = a.max(1);
        Self(over * sign / shared, under * sign / shared)
    }

    fn whole(value: i128) -> Self {
        Self(value, 1)
    }

    fn sub(self, other: Self) -> Self {
        Self::new(self.0 * other.1 - other.0 * self.1, self.1 * other.1)
    }

    fn add(self, other: Self) -> Self {
        Self::new(self.0 * other.1 + other.0 * self.1, self.1 * other.1)
    }

    fn times(self, other: Self) -> Self {
        Self::new(self.0 * other.0, self.1 * other.1)
    }

    fn over(self, other: Self) -> Self {
        Self::new(self.0 * other.1, self.1 * other.0)
    }

    fn sign(self) -> i128 {
        self.0.signum()
    }
}

impl PartialEq for Fraction {
    fn eq(&self, other: &Self) -> bool {
        self.sub(*other).sign() == 0
    }
}

impl PartialOrd for Fraction {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.sub(*other).sign().cmp(&0))
    }
}

type At = [Fraction; 2];

/// The pixels of a grid in units of a tick, with x to the right and y up.
struct Pixel {
    left: i128,
    right: i128,
    bottom: i128,
    top: i128,
}

fn pixel(grid: &PixelGrid, column: u32, row: u32) -> Pixel {
    let (left, top) = (grid.left + i128::from(column) * grid.step(), grid.top - i128::from(row) * grid.step());
    Pixel { left, right: left + grid.step(), bottom: top - grid.step(), top }
}

/// Twice the area of a polygon inside a pixel, whatever its direction. Only for polygons without crossings.
fn area_inside(points: &[[i128; 2]], pixel: &Pixel) -> Fraction {
    let mut points: Vec<At> = points.iter().map(|point| point.map(Fraction::whole)).collect();
    for (axis, limit, side) in [(0, pixel.left, 1), (0, pixel.right, -1), (1, pixel.bottom, 1), (1, pixel.top, -1)] {
        let limit = Fraction::whole(limit);
        let inside = |point: &At| point[axis].sub(limit).sign() * side >= 0;
        let mut kept = Vec::new();
        for (index, b) in points.iter().enumerate() {
            let a = &points[index.checked_sub(1).unwrap_or(points.len() - 1)];
            if inside(a) != inside(b) {
                let part = limit.sub(a[axis]).over(b[axis].sub(a[axis]));
                kept.push([0, 1].map(|axis| a[axis].add(part.times(b[axis].sub(a[axis])))));
            }
            if inside(b) {
                kept.push(*b);
            }
        }
        points = kept;
        if points.is_empty() {
            return Fraction::whole(0);
        }
    }
    let twice = points.iter().enumerate().fold(Fraction::whole(0), |sum, (index, b)| {
        let a = &points[index.checked_sub(1).unwrap_or(points.len() - 1)];
        sum.add(a[0].times(b[1])).sub(a[1].times(b[0]))
    });
    twice.times(Fraction::whole(twice.sign()))
}

/// Whether a pixel holds a point of a segment. A pixel has its left and top edges and not the other two.
fn holds_segment(a: [i128; 2], b: [i128; 2], pixel: &Pixel) -> bool {
    let mut from = (Fraction::whole(0), true);
    let mut to = (Fraction::whole(1), true);
    for (axis, low, high, low_closed, high_closed) in [(0, pixel.left, pixel.right, true, false), (1, pixel.bottom, pixel.top, false, true)] {
        let length = b[axis] - a[axis];
        if length == 0 {
            let above = a[axis] > low || (low_closed && a[axis] == low);
            let below = a[axis] < high || (high_closed && a[axis] == high);
            if !above || !below {
                return false;
            }
            continue;
        }
        let mut enter = (Fraction::new(low - a[axis], length), low_closed);
        let mut leave = (Fraction::new(high - a[axis], length), high_closed);
        if length < 0 {
            (enter, leave) = (leave, enter);
        }
        if enter.0 > from.0 || (enter.0 == from.0 && !enter.1) {
            from = enter;
        }
        if leave.0 < to.0 || (leave.0 == to.0 && !leave.1) {
            to = leave;
        }
    }
    from.0 < to.0 || (from.0 == to.0 && from.1 && to.1)
}

/// How often a closed outline goes around the middle of a pixel, or `None` if the middle is on it.
fn winding(points: &[[i128; 2]], pixel: &Pixel) -> Option<i32> {
    // Twice everything, so that the middle is whole.
    let middle = [pixel.left + pixel.right, pixel.bottom + pixel.top];
    let mut winding = 0;
    for (index, b) in points.iter().enumerate() {
        let a = points[index.checked_sub(1).unwrap_or(points.len() - 1)].map(|value| 2 * value);
        let b = b.map(|value| 2 * value);
        let cross = (b[0] - a[0]) * (middle[1] - a[1]) - (b[1] - a[1]) * (middle[0] - a[0]);
        let between = (0..2).all(|axis| a[axis].min(b[axis]) <= middle[axis] && middle[axis] <= a[axis].max(b[axis]));
        if cross == 0 && between {
            return None;
        }
        if a[1] <= middle[1] && b[1] > middle[1] && cross > 0 {
            winding += 1;
        }
        if b[1] <= middle[1] && a[1] > middle[1] && cross < 0 {
            winding -= 1;
        }
    }
    Some(winding)
}

/// The pixels on the canvas that a shape lights, with the shape given in ticks.
pub(crate) fn lit(grid: &PixelGrid, outline: &Outline<'_>, place: impl Fn(crate::Point) -> [i128; 2]) -> BTreeSet<(u32, u32)> {
    let ticks = |point: &crate::Point| place(*point).map(|value| value * TICKS_PER_NM);
    let corners = |rect: &crate::Rect| -> Vec<[i128; 2]> {
        let (min, max) = (rect.min, rect.max);
        [min, crate::Point { x: max.x, y: min.y }, max, crate::Point { x: min.x, y: max.y }].iter().map(ticks).collect()
    };
    let (pieces, touching): (Vec<Vec<[i128; 2]>>, bool) = match outline {
        Outline::Box(rect) => (vec![corners(rect)], rect.min.x == rect.max.x || rect.min.y == rect.max.y),
        Outline::Anchor(at) => (vec![vec![ticks(at)]], true),
        Outline::Strips(strips) => (strips.iter().map(corners).collect(), false),
        Outline::Polygon(polygon) => (vec![polygon.points.iter().map(ticks).collect()], false),
        Outline::RoughPolygon(polygon) => (vec![polygon.points.iter().map(ticks).collect()], true),
        Outline::RoughWire(pieces) => (pieces.iter().map(|piece| piece.iter().map(ticks).collect()).collect(), true),
    };
    let (width, height) = grid.size();
    let mut lit = BTreeSet::new();
    for (row, column) in (0..height).flat_map(|row| (0..width).map(move |column| (row, column))) {
        let pixel = pixel(grid, column, row);
        let hit = pieces.iter().any(|points| {
            if touching {
                let previous = |index: usize| points[index.checked_sub(1).unwrap_or(points.len() - 1)];
                points.iter().enumerate().any(|(index, &b)| holds_segment(previous(index), b, &pixel))
                    || winding(points, &pixel).is_some_and(|winding| winding != 0)
            } else {
                area_inside(points, &pixel).sign() > 0
            }
        });
        if hit {
            lit.insert((column, row));
        }
    }
    lit
}

/// Grids of small canvases near (0, 0) with a few nanometres for a pixel. Half have pixels that start at
/// whole multiples of their size, where a shape often ends on the border of one.
pub(crate) fn grids() -> impl Strategy<Value = PixelGrid> {
    let zoom = prop_oneof![3 => 40u32..64, 1 => prop::sample::select(vec![40u32, 44, 48, 52])];
    (any::<bool>(), zoom, 1u32..25, 1u32..25, -30i64..5, -5i64..30, 0i128..1 << 26, 0i128..1 << 26).prop_map(
        |(aligned, zoom, width, height, x, y, right, up)| {
            let zoom = if aligned { zoom / 4 * 4 } else { zoom };
            let mut grid = PixelGrid::at_zoom(zoom, width, height);
            let shift = |ticks: i128| if aligned { 0 } else { ticks };
            grid.left = i128::from(x) * grid.step() + shift(right);
            grid.top = i128::from(y) * grid.step() + shift(up);
            grid
        },
    )
}
