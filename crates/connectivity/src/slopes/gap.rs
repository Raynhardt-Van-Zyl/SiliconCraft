//! Where a pin has area without conductor, if one of the two has a sloped edge there.
//!
//! What is left of a pin can have corners between whole nanometres, and corners of corners after that. So no corner is
//! ever stored. A part is a list of lines, each through two drawn corners, and its corners are where neighbours meet:
//! fractions of whole numbers that do not grow, however often a part is divided.

use std::cmp::Ordering;

use siliconcraft_geometry::{Point, Rect, Slab};

use crate::{PlacedShape, Refusal, Result};

/// The most edges that the parts of one pin may have together while they wait. They take about 64 MB.
const MAX_WAITING: usize = 1 << 20;
/// How many corners of a part, or conductors beside it, can be passed over for the price of one lookup.
const PASSED: usize = 16;

/// `a * x + b * y + c`, which is positive on the left of the line. Points are relative to the corner of the pin.
#[derive(Debug, Clone, Copy)]
struct Line {
    a: i128,
    b: i128,
    c: i128,
}

/// The point `(x / w, y / w)`, with `w` above zero, relative to the same corner.
struct Corner {
    x: i128,
    y: i128,
    w: i128,
}

// Everything here is `None` if a number does not fit. That cannot happen if all drawn corners are within 2^30 nm of the
// corner of the pin: `a` and `b` are then at most 2^31 and `c` 2^62, a corner is at most 2^94 over 2^63, and both sums in
// `side` stay below 2^127.
impl Line {
    /// The line through two different points.
    fn through(from: (i128, i128), to: (i128, i128)) -> Option<Self> {
        let (across, up) = (to.0.checked_sub(from.0)?, to.1.checked_sub(from.1)?);
        // Smaller numbers for the same line. With them 45 degrees are exact over the full coordinate range.
        let (mut divisor, mut rest) = (across.abs(), up.abs());
        while rest != 0 {
            (divisor, rest) = (rest, divisor % rest);
        }
        let (a, b) = (-(up.checked_div(divisor)?), across.checked_div(divisor)?);
        let c = a.checked_mul(from.0)?.checked_add(b.checked_mul(from.1)?)?.checked_neg()?;
        Some(Self { a, b, c })
    }

    fn reversed(self) -> Self {
        Self { a: -self.a, b: -self.b, c: -self.c }
    }

    /// Where it meets a line that is not parallel.
    fn meet(&self, other: &Self) -> Option<Corner> {
        let minus = |a: i128, b: i128, c: i128, d: i128| a.checked_mul(b)?.checked_sub(c.checked_mul(d)?);
        let x = minus(self.b, other.c, other.b, self.c)?;
        let y = minus(other.a, self.c, self.a, other.c)?;
        let w = minus(self.a, other.b, other.a, self.b)?;
        match w.cmp(&0) {
            Ordering::Less => Some(Corner { x: x.checked_neg()?, y: y.checked_neg()?, w: w.checked_neg()? }),
            Ordering::Equal => None,
            Ordering::Greater => Some(Corner { x, y, w }),
        }
    }

    /// Whether a corner is on the left, on the line or on the right.
    fn side(&self, corner: &Corner) -> Option<Ordering> {
        let sum = self.a.checked_mul(corner.x)?.checked_add(self.b.checked_mul(corner.y)?)?.checked_add(self.c.checked_mul(corner.w)?)?;
        Some(sum.cmp(&0))
    }
}

/// A convex part with positive area: the lines around it, counter-clockwise, with the part on their left. Each has an
/// edge of positive length on it, and its corners are where neighbours meet.
#[derive(Debug, Clone)]
struct Part(Vec<Line>);

/// A box with whole corners, relative to the same corner.
struct Extent {
    left: i128,
    bottom: i128,
    right: i128,
    top: i128,
}

impl Extent {
    fn of(slab: &Slab, corner: Point) -> Self {
        let Rect { min, max } = slab.bounds();
        let [x, y] = [corner.x, corner.y].map(i128::from);
        Self { left: i128::from(min.x) - x, bottom: i128::from(min.y) - y, right: i128::from(max.x) - x, top: i128::from(max.y) - y }
    }

    /// Whether the insides have a point in common.
    fn overlaps(&self, other: &Self) -> bool {
        self.left < other.right && other.left < self.right && self.bottom < other.top && other.bottom < self.top
    }
}

/// What a line leaves of a part on its left.
enum Left {
    Nothing,
    Some(Part),
}

impl Part {
    fn of(slab: &Slab, corner: Point) -> Option<Self> {
        let ([bottom, top], [left, right]) = (slab.heights(), slab.sides().map(|side| side.ends()));
        let relative = |point: Point| Some((i128::from(point.x) - i128::from(corner.x), i128::from(point.y) - i128::from(corner.y)));
        let through = |from: Point, to: Point| Line::through(relative(from)?, relative(to)?);
        let level = |y: i64| i128::from(y) - i128::from(corner.y);
        // The sides only meet in a corner that both have, and then there is no edge between them.
        let (ends_below, ends_above) = (left[0] == right[0] && left[0].y == bottom, left[1] == right[1] && left[1].y == top);
        let mut lines = Vec::with_capacity(5);
        if !ends_below {
            lines.push(Line { a: 0, b: 1, c: -level(bottom) });
        }
        lines.push(through(right[0], right[1])?);
        if !ends_above {
            lines.push(Line { a: 0, b: -1, c: level(top) });
        }
        lines.push(through(left[1], left[0])?);
        Some(Self(lines))
    }

    /// The corners, each at the end of the line with its number.
    fn corners(&self) -> Option<Vec<Corner>> {
        let next = self.0.iter().cycle().skip(1);
        self.0.iter().zip(next).map(|(line, next)| line.meet(next)).collect()
    }

    fn left_of(&self, line: Line) -> Option<Left> {
        let sides: Vec<_> = self.corners()?.iter().map(|corner| line.side(corner)).collect::<Option<_>>()?;
        if !sides.contains(&Ordering::Greater) {
            return Some(Left::Nothing);
        }
        if !sides.contains(&Ordering::Less) {
            return Some(Left::Some(self.clone()));
        }
        let mut lines = Vec::with_capacity(self.0.len() + 1);
        let before = sides.iter().cycle().skip(sides.len() - 1);
        for ((&own, start), end) in self.0.iter().zip(before).zip(&sides) {
            let is_left = [start, end].map(|side| *side == Ordering::Greater);
            if is_left.contains(&true) {
                lines.push(own);
            }
            if is_left == [true, false] {
                lines.push(line);
            }
        }
        Some(Left::Some(Self(lines)))
    }

    /// The smallest box with whole corners around it.
    fn extent(&self) -> Option<Extent> {
        let floor = |over: i128, corner: &Corner| over.div_euclid(corner.w);
        let around = |corner: Corner| {
            let [right, top] = [corner.x, corner.y].map(|over| -floor(-over, &corner));
            Extent { left: floor(corner.x, &corner), bottom: floor(corner.y, &corner), right, top }
        };
        self.corners()?.into_iter().map(around).reduce(|a, b| Extent {
            left: a.left.min(b.left),
            bottom: a.bottom.min(b.bottom),
            right: a.right.max(b.right),
            top: a.top.max(b.top),
        })
    }

    /// What it has in the row of unit squares above this height, which is that of its lowest corner rounded down.
    fn in_row(&self, row: i128) -> Option<Part> {
        match self.left_of(Line { a: 0, b: -1, c: row.checked_add(1)? })? {
            Left::Some(part) => Some(part),
            Left::Nothing => None,
        }
    }

    /// The parts outside another convex part, or `None` if all of this one is outside. What is above that comes first and
    /// what is below it last. So the parts beside it do not reach above it.
    fn outside(&self, cover: &Part) -> Option<Option<Vec<Part>>> {
        let (mut inside, mut parts) = (self.clone(), Vec::new());
        let mut lines = cover.0.clone();
        lines.sort_by_key(|line| if line.a == 0 { line.b.signum() } else { 0 });
        for line in lines {
            if let Left::Some(part) = inside.left_of(line.reversed())? {
                parts.push(part);
            }
            match inside.left_of(line)? {
                Left::Nothing => return Some(None),
                Left::Some(part) => inside = part,
            }
        }
        Some(Some(parts))
    }
}

/// The lowest, then leftmost unit square in which the pieces of one pin have area that nothing covers.
pub(crate) struct Gaps {
    /// The lower left corner of the box around the pin.
    corner: Point,
    /// The row and the column of the square, counted from the corner.
    first: Option<(i128, i128)>,
    /// The most edges of waiting parts.
    most: usize,
}

impl Gaps {
    pub(crate) fn new(corner: Point) -> Self {
        Self { corner, first: None, most: MAX_WAITING }
    }

    /// Note a square by its lower left corner.
    pub(crate) fn note(&mut self, square: Point) {
        let position = (i128::from(square.y) - i128::from(self.corner.y), i128::from(square.x) - i128::from(self.corner.x));
        self.first = Some(self.first.map_or(position, |first| first.min(position)));
    }

    /// The lower left corner of the first square that was noted or found.
    pub(crate) fn first(&self) -> Option<Point> {
        let (row, column) = self.first?;
        // The square is in the box around the pin, so both are coordinates.
        let within = |from: i64, by: i128| i64::try_from(i128::from(from) + by).ok();
        Some(Point { x: within(self.corner.x, column)?, y: within(self.corner.y, row)? })
    }

    /// Look for area of one piece of the pin outside `covers`. `spend` counts one lookup for each part and cover that are
    /// compared, and one for every 16 corners of the part and covers passed over because they lie beside it.
    pub(crate) fn search(
        &mut self,
        what: &'static str,
        pin: &PlacedShape,
        piece: &Slab,
        mut covers: Vec<Slab>,
        mut spend: impl FnMut(u64) -> Result<()>,
    ) -> Result<()> {
        let refuse = |reason: &str| Refusal::unsupported(what, format!("shape {} on layer {}: {reason}", pin.shape.0, pin.layer.0));
        let too_far = || refuse("the pin is too far from a sloped edge over or under it for exact numbers of 128 bits");
        // From the bottom up. So once a part comes to a cover that starts above its lowest row, nothing covers that row.
        covers.sort_unstable_by_key(Slab::heights);
        // Depth first and the lowest part first, so that only parts beside and above the current one wait. Each has the first
        // cover to look at.
        let whole = Part::of(piece, self.corner).ok_or_else(too_far)?;
        let mut edges = whole.0.len();
        let mut waiting = vec![(whole, 0)];
        while let Some((part, first)) = waiting.pop() {
            edges -= part.0.len();
            let extent = part.extent().ok_or_else(too_far)?;
            if self.first.is_some_and(|(row, _)| row < extent.bottom) {
                continue;
            }
            let (mut next, mut cover) = (first, None);
            while let (Some(slab), None) = (covers.get(next), cover) {
                let beside = Extent::of(slab, self.corner);
                if beside.bottom > extent.bottom {
                    break;
                }
                next += 1;
                cover = beside.overlaps(&extent).then_some(slab);
            }
            spend(u64::from(cover.is_some()) + ((next - first + part.0.len()) / PASSED) as u64)?;
            let Some(cover) = cover else {
                let row = extent.bottom;
                let column = part.in_row(row).and_then(|part| part.extent()).ok_or_else(too_far)?.left;
                self.first = Some(self.first.map_or((row, column), |first| first.min((row, column))));
                continue;
            };
            let cover = Part::of(cover, self.corner).ok_or_else(too_far)?;
            // Splinters around a cover that takes nothing from the part would only be more to look at.
            let parts = part.outside(&cover).ok_or_else(too_far)?.unwrap_or_else(|| vec![part]);
            edges += parts.iter().map(|part| part.0.len()).sum::<usize>();
            if edges > self.most {
                return Err(refuse(&format!("what is left of the pin beside its conductors has more than the limit of {} edges at once", self.most)));
            }
            waiting.extend(parts.into_iter().map(|part| (part, next)));
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use siliconcraft_database::ShapeId;
    use siliconcraft_geometry::{Coord, Polygon, Slabs};
    use siliconcraft_pdk::LayerId;

    use super::*;

    fn slabs(points: &[(Coord, Coord)]) -> Vec<Slab> {
        Slabs::new(&Polygon { points: points.iter().map(|&(x, y)| Point { x, y }).collect() }).unwrap().upright().to_vec()
    }

    /// The first gap of `[0, 0, 100, 100]` under these covers, and what it cost.
    fn search(covers: Vec<Slab>, most: usize) -> (Result<Option<Point>>, u64) {
        let pin = PlacedShape { path: Vec::new(), shape: ShapeId(7), layer: LayerId(8) };
        let piece = Slab::from_rect(&Rect { min: Point { x: 0, y: 0 }, max: Point { x: 100, y: 100 } }).unwrap();
        let mut gaps = Gaps { most, ..Gaps::new(Point { x: 0, y: 0 }) };
        let mut spent = 0;
        let found = gaps.search("test", &pin, &piece, covers, |count| {
            spent += count;
            Ok(())
        });
        (found.map(|()| gaps.first()), spent)
    }

    /// Many sloped strips on top of each other leave parts beside them. Each part looks at the covers beside it only.
    #[test]
    fn covers_on_top_of_each_other_take_a_few_lookups_each() {
        let strip =
            |y: Coord| slabs(&[(-1, y), (50, y), (51, y + 1), (-1, y + 1)]).into_iter().chain(slabs(&[(50, y), (101, y), (101, y + 1), (51, y + 1)]));
        let covers: Vec<_> = (0..100).flat_map(strip).collect();
        assert_eq!(covers.len(), 200);
        let (found, spent) = search(covers.clone(), MAX_WAITING);
        assert_eq!(found, Ok(None));
        assert!(spent < 5 * 200, "{spent}");
        // Without one of them there is a gap in its place.
        let (found, _) = search([&covers[..141], &covers[142..]].concat(), MAX_WAITING);
        assert_eq!(found, Ok(Some(Point { x: 50, y: 70 })));
    }

    #[test]
    fn the_edges_of_waiting_parts_are_limited() {
        // An octagon in the middle leaves a part above it and one on each side, and what is below it first.
        let octagon = || slabs(&[(40, 0), (60, 0), (70, 10), (70, 20), (60, 30), (40, 30), (30, 20), (30, 10)]);
        let (found, _) = search(octagon(), MAX_WAITING);
        assert_eq!(found, Ok(Some(Point { x: 0, y: 0 })));
        let least = (0..100).find(|&most| search(octagon(), most).0.is_ok()).unwrap();
        // The lowest slab of the octagon leaves the rest above it and a part on either side, with four edges each.
        assert_eq!(least, 12);
        let text = search(octagon(), least - 1).0.unwrap_err().to_string();
        assert!(
            text.contains("shape 7 on layer 8: what is left of the pin beside its conductors has more than the limit of 11 edges at once"),
            "{text}"
        );
    }

    /// Two fans that each cover the pin but for one of their triangles. What both leave has all its corners between whole
    /// nanometres, but for the lowest at (50, 20) and the highest.
    #[test]
    fn the_gap_between_two_fans_is_where_both_leave_one() {
        let mirrored = |points: [(Coord, Coord); 3]| points.map(|(x, y)| (100 - x, y));
        let rim: Vec<_> = (0..=10).map(|step| (100, 10 * step)).chain((0..10).rev().map(|step| (10 * step, 100))).collect();
        let fan: Vec<_> = rim.windows(2).map(|ends| [(0, 0), ends[0], ends[1]]).collect();
        let left_out = |fan: &[[(Coord, Coord); 3]], out: &[usize]| {
            let kept = fan.iter().enumerate().filter(|(at, _)| !out.contains(at));
            kept.flat_map(|(_, points)| [slabs(points), slabs(&mirrored(*points))].concat()).collect::<Vec<_>>()
        };
        assert_eq!(search(left_out(&fan, &[]), MAX_WAITING).0, Ok(None));
        // Between 40 and 60 percent from both corners: at y = 21 the gap goes from x = 47.5 to 52.5.
        assert_eq!(search(left_out(&fan, &[4, 5]), MAX_WAITING).0, Ok(Some(Point { x: 47, y: 20 })));
        assert_eq!(search(left_out(&fan, &[5]), MAX_WAITING).0, Ok(Some(Point { x: 48, y: 25 })));
        let whole = search([left_out(&fan, &[4, 5]), left_out(&fan, &[5, 6])].concat(), MAX_WAITING).0;
        assert_eq!(whole, Ok(Some(Point { x: 48, y: 25 })));
    }
}
