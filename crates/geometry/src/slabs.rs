//! Sloped polygons in level slabs, and what two of them share (DESIGN_SPEC.md §7.2).
//!
//! A slab is the area between two outline edges from one whole height to another. It holds the ends of the two edges and
//! no corner of its own, because those can lie between whole nanometres. So every simple polygon divides without a
//! refusal and without rounding, and everything below is decided at whole heights:
//!
//! - The x of an edge at a whole height is a whole number and a proper fraction with a divisor below 2^64. Two of them
//!   compare by their whole parts, then by two products below 2^128.
//! - The gap between two edges changes evenly with the height. So it keeps its sign between two heights if it has it at
//!   both, and it is zero all the way if it is zero at both.

use std::cmp::Ordering;

use crate::arith::turn;
use crate::polygon::simple_corners;
use crate::trapezoids::{Piece, Rising, sweep};
use crate::{Coord, Point, Polygon, Rect, Result, Transform};

#[cfg(test)]
mod tests;

/// An outline edge that is not horizontal, from its lower to its upper end. Both ends are corners of the polygon.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Side {
    bottom: Point,
    top: Point,
}

/// The x of a side at a whole height: `floor` and `part / of` more, with `part < of < 2^64`.
struct Crossing {
    floor: Coord,
    part: u128,
    of: u128,
}

impl Side {
    /// Its lower and its upper end.
    pub fn ends(&self) -> [Point; 2] {
        [self.bottom, self.top]
    }

    fn is_upright(&self) -> bool {
        self.bottom.x == self.top.x
    }

    /// How its x at the height of a point compares with that of the point. The height is within its extent.
    fn against(&self, point: Point) -> Ordering {
        if self.is_upright() { self.bottom.x.cmp(&point.x) } else { turn(self.bottom, self.top, point) }
    }

    /// Where it is at `y`, a height within its extent.
    fn at(&self, y: Coord) -> Crossing {
        let of = u128::from(self.bottom.y.abs_diff(self.top.y));
        // Both factors fit u64, so the product is exact, and the quotient is at most the run of the side.
        let scaled = u128::from(self.bottom.x.abs_diff(self.top.x)) * u128::from(self.bottom.y.abs_diff(y));
        let (whole, part) = ((scaled / of) as u64, scaled % of);
        // The result lies between the ends, so nothing saturates.
        if self.bottom.x <= self.top.x {
            Crossing { floor: self.bottom.x.saturating_add_unsigned(whole), part, of }
        } else if part == 0 {
            Crossing { floor: self.bottom.x.saturating_sub_unsigned(whole), part, of }
        } else {
            Crossing { floor: self.bottom.x.saturating_sub_unsigned(whole).saturating_sub(1), part: of - part, of }
        }
    }

    /// How its x compares with that of another side at `y`, a height within the extent of both.
    fn compare(&self, other: &Side, y: Coord) -> Ordering {
        if other.is_upright() {
            return self.against(Point { x: other.bottom.x, y });
        }
        if self.is_upright() {
            return other.against(Point { x: self.bottom.x, y }).reverse();
        }
        let (a, b) = (self.at(y), other.at(y));
        a.floor.cmp(&b.floor).then_with(|| (a.part * b.of).cmp(&(b.part * a.of)))
    }
}

/// The area between two sides from one whole height to another. The sides can meet at one of the two heights, and are
/// apart between them. Its corners can lie between whole nanometres.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Slab {
    bottom: Coord,
    top: Coord,
    left: Side,
    right: Side,
}

/// What a rectangle has of a slab.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PartIn {
    /// No positive area.
    Nothing,
    Rect(Rect),
    /// This sloped side runs through the inside of the rectangle, so the part is no rectangle.
    Crossed(Side),
}

impl Slab {
    /// A rectangle as a slab. `None` if it has no width or no height.
    pub fn from_rect(rect: &Rect) -> Option<Slab> {
        let Rect { min, max } = *rect;
        let upright = |x: Coord| Side { bottom: Point { x, y: min.y }, top: Point { x, y: max.y } };
        (min.x < max.x && min.y < max.y).then(|| Slab { bottom: min.y, top: max.y, left: upright(min.x), right: upright(max.x) })
    }

    /// The slab as a rectangle, if both sides are upright.
    pub fn as_rect(&self) -> Option<Rect> {
        let Slab { bottom, top, left, right } = self;
        (left.is_upright() && right.is_upright())
            .then_some(Rect { min: Point { x: left.bottom.x, y: *bottom }, max: Point { x: right.bottom.x, y: *top } })
    }

    /// Its lower and its upper height.
    pub fn heights(&self) -> [Coord; 2] {
        [self.bottom, self.top]
    }

    /// Its left and its right side. Each reaches at least from the lower to the upper height, and often further. If they
    /// meet at one of the two, they have that end in common.
    pub fn sides(&self) -> [Side; 2] {
        [self.left, self.right]
    }

    /// The smallest rectangle with whole corners around it.
    pub fn bounds(&self) -> Rect {
        let [bottom, top] = self.reach();
        Rect { min: Point { x: bottom[0].min(top[0]), y: self.bottom }, max: Point { x: bottom[1].max(top[1]), y: self.top } }
    }

    /// The least and the greatest `x + y`, then those of `x - y`, rounded outwards to whole numbers.
    pub fn diagonals(&self) -> [[i128; 2]; 2] {
        let ends = [self.bottom, self.top].map(i128::from);
        let reach = self.reach().map(|ends| ends.map(i128::from));
        [1, -1].map(|sign| {
            let [low, high] = [0, 1].map(|end| reach[end].map(|x| x + sign * ends[end]));
            [low[0].min(high[0]), low[1].max(high[1])]
        })
    }

    /// The whole numbers around its left and right end, at the bottom and at the top.
    fn reach(&self) -> [[Coord; 2]; 2] {
        [self.bottom, self.top].map(|y| {
            let right = self.right.at(y);
            // A fraction lies below a whole number between the ends of the side, so nothing saturates.
            [self.left.at(y).floor, right.floor.saturating_add(Coord::from(right.part != 0))]
        })
    }

    /// Whether a point is inside or on the boundary.
    pub fn contains(&self, at: Point) -> bool {
        self.bottom <= at.y && at.y <= self.top && self.left.against(at) != Ordering::Greater && self.right.against(at) != Ordering::Less
    }

    /// Whether it covers everything close to `at` in the quadrant on the chosen side in each direction.
    pub fn covers_beside(&self, at: Point, right: bool, above: bool) -> bool {
        if !self.contains(at) || at.y == if above { self.top } else { self.bottom } {
            return false;
        }
        // Where a side goes from its x at this height, on the way into the quadrant.
        let leans = |side: &Side| if above { side.top.x.cmp(&side.bottom.x) } else { side.bottom.x.cmp(&side.top.x) };
        let (is_left, is_right) = (self.left.against(at) == Ordering::Less, self.right.against(at) == Ordering::Greater);
        if right {
            is_right && (is_left || leans(&self.left) != Ordering::Greater)
        } else {
            is_left && (is_right || leans(&self.right) != Ordering::Less)
        }
    }

    /// The heights that it shares with an area from one height to another, if there are any.
    fn common_heights(&self, bottom: Coord, top: Coord) -> Option<[Coord; 2]> {
        let (bottom, top) = (self.bottom.max(bottom), self.top.min(top));
        (bottom <= top).then_some([bottom, top])
    }

    /// Whether it shares at least a point with a closed rectangle, which may be a point or a line.
    pub fn meets(&self, area: &Rect) -> bool {
        let Some(heights) = self.common_heights(area.min.y, area.max.y) else {
            return false;
        };
        // At no height is it beyond both ends of the rectangle. So if it is not beyond the right end somewhere, and not
        // beyond the left end somewhere, it is beyond neither at some height between the two.
        heights.iter().any(|&y| self.left.against(Point { x: area.max.x, y }) != Ordering::Greater)
            && heights.iter().any(|&y| self.right.against(Point { x: area.min.x, y }) != Ordering::Less)
    }

    /// How its right side lies against the left side of another at two heights: `Greater` where it reaches over it.
    fn reaches(&self, other: &Slab, heights: [Coord; 2]) -> [Ordering; 2] {
        heights.map(|y| self.right.compare(&other.left, y))
    }

    /// Whether two slabs share positive area, however little.
    ///
    /// At every height at least one of the two reaches over the other's near side, because both have a width. So if each
    /// does somewhere, both do at some height, and there they overlap.
    pub fn overlaps(&self, other: &Slab) -> bool {
        self.common_heights(other.bottom, other.top).is_some_and(|heights| {
            heights[0] < heights[1]
                && self.reaches(other, heights).contains(&Ordering::Greater)
                && other.reaches(self, heights).contains(&Ordering::Greater)
        })
    }

    /// Whether two slabs share positive area or an edge of positive length. A common point alone does not count.
    pub fn connects(&self, other: &Slab) -> bool {
        let Some(heights) = self.common_heights(other.bottom, other.top) else {
            return false;
        };
        if heights[0] == heights[1] {
            // One is on top of the other. Their spans at this height can be single points.
            let y = heights[0];
            let is_less = |a: &Side, b: &Side| a.compare(b, y) == Ordering::Less;
            return [&self.left, &other.left].into_iter().all(|left| [&self.right, &other.right].into_iter().all(|right| is_less(left, right)));
        }
        // They overlap, or the right side of one is the left side of the other all the way.
        let touches = |ways: [Ordering; 2]| ways.contains(&Ordering::Greater) || ways == [Ordering::Equal; 2];
        touches(self.reaches(other, heights)) && touches(other.reaches(self, heights))
    }

    /// The part that lies in a rectangle, or the side that keeps it from being a rectangle.
    ///
    /// The sides are outline edges of the polygon. So all slabs of a polygon together give the part of the polygon, or a
    /// sloped edge that runs through the inside of the rectangle, and that does not depend on how the polygon is turned.
    pub fn part_in(&self, area: &Rect) -> PartIn {
        let Some([bottom, top]) = self.common_heights(area.min.y, area.max.y).filter(|[bottom, top]| bottom < top && area.min.x < area.max.x) else {
            return PartIn::Nothing;
        };
        // Where the side bounds the part: at an end of the rectangle if it is at or beyond that all the way.
        let limit = |side: &Side| {
            let never = |way: Ordering, x: Coord| [bottom, top].iter().all(|&y| side.against(Point { x, y }) != way);
            if never(Ordering::Greater, area.min.x) {
                Some(area.min.x)
            } else if never(Ordering::Less, area.max.x) {
                Some(area.max.x)
            } else {
                side.is_upright().then_some(side.bottom.x)
            }
        };
        match (limit(&self.left), limit(&self.right)) {
            (None, _) => PartIn::Crossed(self.left),
            (_, None) => PartIn::Crossed(self.right),
            (Some(left), Some(right)) if left < right => PartIn::Rect(Rect { min: Point { x: left, y: bottom }, max: Point { x: right, y: top } }),
            _ => PartIn::Nothing,
        }
    }
}

/// A sloped polygon in slabs, divided twice: as it is drawn, and with x and y exchanged for quarter turns. The cuts
/// between slabs are level, and a quarter turn would make them upright.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Slabs {
    corners: Polygon,
    upright: Vec<Slab>,
    turned: Vec<Slab>,
}

fn exchanged(point: Point) -> Point {
    Point { x: point.y, y: point.x }
}

fn exchanged_if<T>(condition: bool, first: T, second: T) -> (T, T) {
    if condition { (second, first) } else { (first, second) }
}

impl Slabs {
    /// Divide a simple polygon. Any angle is accepted, over the full coordinate range. A boundary that is not simple is
    /// invalid. Winding, repeated points and points on straight edges change nothing.
    ///
    /// The slabs have disjoint interiors and cover the polygon exactly. For n corners there are O(n) of them, and this
    /// takes O(n log n) comparisons.
    pub fn new(polygon: &Polygon) -> Result<Self> {
        const WHAT: &str = "geometry::Slabs::new";
        let corners = simple_corners(WHAT, polygon)?;
        let divide = |corners: &Polygon| {
            let (edges, pieces) = sweep(WHAT, corners)?;
            let side = |edge: usize| {
                let Rising { bottom, top, .. } = edges[edge];
                Side { bottom, top }
            };
            Ok(pieces.into_iter().map(|Piece { left, right, bottom, top }| Slab { bottom, top, left: side(left), right: side(right) }).collect())
        };
        // Exchanging the axes turns the boundary around, and so does reading it from the end.
        let turned = Polygon { points: corners.points.iter().rev().copied().map(exchanged).collect() };
        Ok(Self { upright: divide(&corners)?, turned: divide(&turned)?, corners })
    }

    /// The corners of the polygon: counter-clockwise from the lowest, then leftmost, without repeated points and points on
    /// straight edges.
    pub fn corners(&self) -> &Polygon {
        &self.corners
    }

    /// The slabs of the polygon as it is drawn, by increasing bottom.
    pub fn upright(&self) -> &[Slab] {
        &self.upright
    }

    /// How much one placement takes at most: one for each slab that is a rectangle and two for every other slab.
    pub fn weight(&self) -> usize {
        let weight = |slabs: &[Slab]| slabs.iter().map(|slab| if slab.as_rect().is_some() { 1 } else { 2 }).sum();
        usize::max(weight(&self.upright), weight(&self.turned))
    }

    /// The slabs of the polygon under a placement transform, in no particular order. Refused as an overflow exactly if a
    /// corner of the polygon is placed outside the coordinate range.
    pub fn placed(&self, to_top: &Transform) -> Result<Vec<Slab>> {
        let is_turned = to_top.rotation.quarter_turns() % 2 == 1;
        let (slabs, drawn): (_, fn(Point) -> Point) = if is_turned { (&self.turned, exchanged) } else { (&self.upright, |point| point) };
        // After that exchange a placement only moves and mirrors, so the cuts stay level.
        let Point { x, y } = Transform { offset: Point::default(), ..*to_top }.apply(drawn(Point { x: 1, y: 1 }))?;
        let (flips_x, flips_y) = (x < 0, y < 0);
        let place = |point: Point| to_top.apply(drawn(point));
        let side = |side: &Side| {
            let (bottom, top) = exchanged_if(flips_y, place(side.bottom)?, place(side.top)?);
            Ok(Side { bottom, top })
        };
        slabs
            .iter()
            .map(|slab| {
                // The height of a slab is between those of two corners, so it stays in range where they do.
                let height = |y: Coord| place(Point { x: slab.left.bottom.x, y }).map(|point| point.y);
                let (bottom, top) = exchanged_if(flips_y, height(slab.bottom)?, height(slab.top)?);
                let (left, right) = exchanged_if(flips_x, side(&slab.left)?, side(&slab.right)?);
                Ok(Slab { bottom, top, left, right })
            })
            .collect()
    }
}
