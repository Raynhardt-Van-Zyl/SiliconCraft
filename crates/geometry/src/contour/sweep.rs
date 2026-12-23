//! The inside of a contour as triangles between its corners.
//!
//! A line sweeps upwards over the points, in the order of [`super::height`], and keeps the sides that it
//! crosses from left to right. Two of them that cross each other are neighbours on the line before they
//! do, as in [`Polygon::is_simple`](crate::Polygon::is_simple), and are compared when they become
//! neighbours. So up to a crossing the order is right, and a crossing is found before the line is there.
//!
//! Below the line, everything inside is cut into triangles, except for one part of each area between two
//! sides. A chain of points bounds that part from below. No point within the chain is a convex corner of
//! the part: it would have been cut off. A new point at an end of the chain cuts off the corners that it
//! sees. A new point between the two sides sees the latest point of the chain, as nothing has happened
//! in between, and divides the area there.

use std::cmp::Ordering;
use std::collections::BTreeMap;

use super::{NetSide, height, invalid};
use crate::arith::turn;
use crate::line::Line;
use crate::{Point, Refusal, Result};

/// Two points by index, the lower one first.
pub(super) type Cut = (usize, usize);

/// A side of the inside, between two points by index. No point lies on it between its ends.
pub(super) struct Side {
    pub(super) low: usize,
    pub(super) high: usize,
    step: isize,
    /// Whether the inside is on its right. Otherwise it is on its left.
    pub(super) opens: bool,
}

/// A point on a chain, with its neighbours by index.
struct Link {
    point: usize,
    left: Option<usize>,
    right: Option<usize>,
}

/// The chain of an area, by the indices of links.
struct Chain {
    first: usize,
    last: usize,
    /// The link of the point that the line met last. It is the highest one.
    latest: usize,
}

struct Sweep<'a> {
    points: &'a [Point],
    sides: Vec<Side>,
    links: Vec<Link>,
    /// The chain of the area between a side that opens it and the next side on the line.
    chains: BTreeMap<usize, Chain>,
    cuts: Vec<Cut>,
}

/// Check that a contour winds once and the same way around everything it encloses, and cut the inside
/// into triangles. The points are the ends of its net sides in the order of the sweep. Returns the
/// sides, divided where they touch a point, and the cuts.
pub(super) fn triangulate(points: &[Point], net_sides: &[NetSide]) -> Result<(Vec<Side>, Vec<Cut>)> {
    let index = |point: Point| points.partition_point(|&other| height(other) < height(point));
    let mut sides: Vec<Side> =
        net_sides.iter().map(|side| Side { low: index(side.low), high: index(side.high), step: side.step, opens: false }).collect();
    sides.sort_unstable_by_key(|side| (side.low, side.high));
    let mut waiting = (0..sides.len()).peekable();
    let mut line = Line::new(sides.len());
    let mut sweep = Sweep { points, sides, links: Vec::new(), chains: BTreeMap::new(), cuts: Vec::new() };
    // Which way the contour runs around the inside. The area above its lowest point decides.
    let mut direction = 0;
    let (mut below, mut above) = (Vec::new(), Vec::new());
    for point in 0..points.len() {
        below.clear();
        above.clear();
        let place = loop {
            let place = line.find(|side| sweep.turn_to(side, point) == Ordering::Less);
            match line.at(place).filter(|&side| sweep.turn_to(side, point) == Ordering::Equal) {
                Some(side) => below.push(side),
                None => break place,
            }
            line.remove(place);
        };
        while let Some(side) = waiting.next_if(|&side| sweep.sides[side].low == point) {
            above.push(side);
        }
        above.extend(sweep.divide(&below, point)?);
        above.sort_unstable_by(|&a, &b| turn(points[point], points[sweep.sides[a].high], points[sweep.sides[b].high]));

        let (left, right) = (line.before(place), line.at(place));
        line.insert(place, above.iter().copied());
        sweep.expect_no_crossing(left, above.first().copied().or(right))?;
        sweep.expect_no_crossing(above.last().copied().or(left), right)?;
        if point == 0 {
            direction = above.first().map_or(0, |&side| sweep.sides[side].step.signum());
        }
        sweep.wind(left, &above, direction)?;
        sweep.cut(point, left, &below, &above);
    }
    Ok((sweep.sides, sweep.cuts))
}

impl Sweep<'_> {
    fn ends(&self, side: usize) -> (Point, Point) {
        let Side { low, high, .. } = self.sides[side];
        (self.points[low], self.points[high])
    }

    /// `Less` when a side passes left of a point, and `Equal` when it goes through it.
    fn turn_to(&self, side: usize, point: usize) -> Ordering {
        let (low, high) = self.ends(side);
        turn(low, high, self.points[point])
    }

    /// Divide the side that goes on above a point, if there is one, and return its upper part.
    fn divide(&mut self, below: &[usize], point: usize) -> Result<Option<usize>> {
        let mut passing = below.iter().copied().filter(|&side| self.sides[side].high != point);
        let Some(side) = passing.next() else {
            return Ok(None);
        };
        if let Some(other) = passing.next() {
            return Err(self.crossing(side, other));
        }
        let Side { high, step, .. } = self.sides[side];
        self.sides[side].high = point;
        self.sides.push(Side { low: point, high, step, opens: false });
        Ok(Some(self.sides.len() - 1))
    }

    /// Refuse two neighbours on the line if each passes from one side of the other to the other one.
    fn expect_no_crossing(&self, left: Option<usize>, right: Option<usize>) -> Result<()> {
        let (Some(left), Some(right)) = (left, right) else {
            return Ok(());
        };
        let passes = |side: usize, other: usize| {
            let Side { low, high, .. } = self.sides[other];
            let (from, to) = (self.turn_to(side, low), self.turn_to(side, high));
            from != Ordering::Equal && from == to.reverse()
        };
        if passes(left, right) && passes(right, left) { Err(self.crossing(left, right)) } else { Ok(()) }
    }

    fn crossing(&self, a: usize, b: usize) -> Refusal {
        invalid(format!("the contour crosses itself, where its line {} meets its line {}", self.name(a), self.name(b)))
    }

    fn name(&self, side: usize) -> String {
        let (low, high) = self.ends(side);
        format!("from ({}, {}) to ({}, {})", low.x, low.y, high.x, high.y)
    }

    /// Find which of the new sides open an area inside, from how often the contour winds around it.
    fn wind(&mut self, left: Option<usize>, above: &[usize], direction: isize) -> Result<()> {
        let mut winding = isize::from(left.is_some_and(|side| self.sides[side].opens));
        for &side in above {
            winding += direction * self.sides[side].step;
            self.sides[side].opens = match winding {
                0 => false,
                1 => true,
                _ => {
                    let what = if winding > 1 { "more than once" } else { "the other way than around the rest" };
                    return Err(invalid(format!("the contour winds {what} around an area beside its line {}", self.name(side))));
                }
            };
        }
        Ok(())
    }

    /// Bring the chains of the areas around a point from just below it to just above it.
    fn cut(&mut self, point: usize, left: Option<usize>, below: &[usize], above: &[usize]) {
        // An area that ends here is a fan: every point of its chain sees the end.
        for side in below.iter().take(below.len().saturating_sub(1)) {
            if let Some(chain) = self.chains.remove(side) {
                let mut link = self.links[chain.first].right;
                while let Some(inner) = link.filter(|&inner| inner != chain.last) {
                    self.cuts.push((self.links[inner].point, point));
                    link = self.links[inner].right;
                }
            }
        }

        // The chain left of the point, by its first link and the one of the point, and the chain right of
        // it, by the link of the point and the last one.
        let outer = left.and_then(|side| self.chains.remove(&side));
        let (west, east) = match below.last() {
            Some(last) => {
                let inner = self.chains.remove(last);
                (outer.map(|chain| (chain.first, self.end(chain.last, point))), inner.map(|chain| (self.begin(chain.first, point), chain.last)))
            }
            None => outer.map(|chain| self.split(chain, point)).unzip(),
        };

        let Some((&last, others)) = above.split_last() else {
            // The point is the top of what was between the two chains.
            if let (Some(left), Some((first, end)), Some((begin, last))) = (left, west, east) {
                let next = self.links[begin].right;
                self.join(Some(end), next);
                self.chains.insert(left, Chain { first, last, latest: end });
            }
            return;
        };
        if let (Some(left), Some((first, end))) = (left, west) {
            self.chains.insert(left, Chain { first, last: end, latest: end });
        }
        for &side in others {
            if self.sides[side].opens {
                let link = self.link(point);
                self.chains.insert(side, Chain { first: link, last: link, latest: link });
            }
        }
        if let Some((begin, end)) = east {
            self.chains.insert(last, Chain { first: begin, last: end, latest: begin });
        }
    }

    /// Divide a chain at its latest link, which a point above it sees. Returns the part on the left by its
    /// first link and that of the point, and the part on the right by the link of the point and its last.
    fn split(&mut self, chain: Chain, point: usize) -> ((usize, usize), (usize, usize)) {
        let latest = chain.latest;
        self.cuts.push((self.links[latest].point, point));
        let copy = self.link(self.links[latest].point);
        let next = self.links[latest].right.take();
        self.join(Some(copy), next);
        let last = if latest == chain.last { copy } else { chain.last };
        ((chain.first, self.end(latest, point)), (self.begin(copy, point), last))
    }

    /// Put a point at the right end of a chain, in the place of the corners that it cuts off.
    fn end(&mut self, mut last: usize, point: usize) -> usize {
        while let Some(before) = self.links[last].left.filter(|&left| self.is_corner(self.links[left].point, self.links[last].point, point)) {
            self.cuts.push((self.links[before].point, point));
            last = before;
        }
        let link = self.link(point);
        self.join(Some(last), Some(link));
        link
    }

    /// Put a point at the left end of a chain, in the place of the corners that it cuts off.
    fn begin(&mut self, mut first: usize, point: usize) -> usize {
        while let Some(after) = self.links[first].right.filter(|&right| self.is_corner(point, self.links[first].point, self.links[right].point)) {
            self.cuts.push((self.links[after].point, point));
            first = after;
        }
        let link = self.link(point);
        self.join(Some(link), Some(first));
        link
    }

    /// Whether the area above three points from left to right has a convex corner at the middle one.
    fn is_corner(&self, left: usize, middle: usize, right: usize) -> bool {
        turn(self.points[left], self.points[middle], self.points[right]) == Ordering::Greater
    }

    fn link(&mut self, point: usize) -> usize {
        self.links.push(Link { point, left: None, right: None });
        self.links.len() - 1
    }

    fn join(&mut self, left: Option<usize>, right: Option<usize>) {
        if let Some(left) = left {
            self.links[left].right = right;
        }
        if let Some(right) = right {
            self.links[right].left = left;
        }
    }
}
