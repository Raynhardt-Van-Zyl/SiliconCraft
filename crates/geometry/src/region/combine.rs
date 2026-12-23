//! The booleans on two regions.

use std::collections::BTreeMap;
use std::iter::Peekable;
use std::ops::Bound;
use std::{slice, vec};

use crate::effort::look;
use crate::spans::{Spans, Step, settle};
use crate::{Coord, Rect, Result};

/// One region under a rising horizontal line.
struct Operand<'a> {
    /// The rectangles that the line has not reached, by bottom.
    starting: Peekable<slice::Iter<'a, Rect>>,
    /// The rectangles that it has not left, by top.
    ending: Peekable<vec::IntoIter<&'a Rect>>,
    /// The spans that the line covers just above the current height, by left end.
    covered: BTreeMap<Coord, Coord>,
    /// How the coverage above the current height differs from the coverage below it.
    steps: Vec<Step>,
}

impl<'a> Operand<'a> {
    /// `rectangles` are those of a region: ordered by bottom, and each as wide as its span.
    fn new(rectangles: &'a [Rect]) -> Self {
        let mut ending: Vec<_> = rectangles.iter().collect();
        ending.sort_unstable_by_key(|rect| rect.max.y);
        Self { starting: rectangles.iter().peekable(), ending: ending.into_iter().peekable(), covered: BTreeMap::new(), steps: Vec::new() }
    }

    /// The next height at which a rectangle starts or ends.
    fn next_height(&mut self) -> Option<Coord> {
        let (starting, ending) = (self.starting.peek().map(|rect| rect.min.y), self.ending.peek().map(|rect| rect.max.y));
        starting.into_iter().chain(ending).min()
    }

    fn move_to(&mut self, y: Coord) {
        self.steps.clear();
        while let Some(rect) = self.ending.next_if(|rect| rect.max.y == y) {
            self.covered.remove(&rect.min.x);
            self.steps.extend([(rect.min.x, -1), (rect.max.x, 1)]);
        }
        while let Some(rect) = self.starting.next_if(|rect| rect.min.y == y) {
            self.covered.insert(rect.min.x, rect.max.x);
            self.steps.extend([(rect.min.x, 1), (rect.max.x, -1)]);
        }
        settle(&mut self.steps);
    }

    /// Call `visit` on the parts of `from..to` in turn, with whether the region covers each.
    fn parts(&self, from: Coord, to: Coord, mut visit: impl FnMut(Coord, Coord, bool)) {
        let first = self.covered.range(..=from).next_back().filter(|&(_, &right)| right > from);
        let mut at = from;
        for (&left, &right) in first.into_iter().chain(self.covered.range((Bound::Excluded(from), Bound::Excluded(to)))) {
            look();
            if at < left {
                visit(at, left, false);
            }
            let end = right.min(to);
            visit(left.max(from), end, true);
            at = end;
        }
        if at < to {
            visit(at, to, false);
        }
    }
}

/// The part of the plane that `select` picks from the coverage of two regions. It has to leave out
/// what neither covers.
///
/// Only the parts of the line where one of the regions changes are looked at. In a union, intersection,
/// difference or xor, every end of a span of the other region in such a part starts or ends a rectangle
/// of the result. So these take O((n + k) log(n + k)) for n rectangles in both and k in the result.
pub(super) fn combine(what: &'static str, limit: usize, a: &[Rect], b: &[Rect], select: impl Fn(bool, bool) -> bool) -> Result<Vec<Rect>> {
    let (mut a, mut b) = (Operand::new(a), Operand::new(b));
    let mut spans = Spans::new(what, limit);
    let mut steps: Vec<Step> = Vec::new();
    while let Some(y) = a.next_height().into_iter().chain(b.next_height()).min() {
        a.move_to(y);
        b.move_to(y);
        steps.clear();
        let mut add = |from: Coord, to: Coord, below: (bool, bool), above: (bool, bool)| {
            let change = i64::from(select(above.0, above.1)) - i64::from(select(below.0, below.1));
            if change != 0 {
                steps.extend([(from, change), (to, -change)]);
            }
        };
        // How each region changes between the last position and the next: 1 for a part that is covered
        // from here on, and -1 for one that is not any more.
        let (mut change_a, mut change_b) = (0, 0);
        let mut from = Coord::MIN;
        let (mut steps_a, mut steps_b) = (a.steps.iter().peekable(), b.steps.iter().peekable());
        while let Some(x) = steps_a.peek().into_iter().chain(steps_b.peek()).map(|&&(x, _)| x).min() {
            match (change_a, change_b) {
                (0, 0) => {}
                (_, 0) => b.parts(from, x, |from, to, other| add(from, to, (change_a < 0, other), (change_a > 0, other))),
                (0, _) => a.parts(from, x, |from, to, other| add(from, to, (other, change_b < 0), (other, change_b > 0))),
                _ => add(from, x, (change_a < 0, change_b < 0), (change_a > 0, change_b > 0)),
            }
            change_a += steps_a.next_if(|step| step.0 == x).map_or(0, |step| step.1);
            change_b += steps_b.next_if(|step| step.0 == x).map_or(0, |step| step.1);
            from = x;
        }
        settle(&mut steps);
        spans.change(y, &steps)?;
    }
    Ok(spans.into_rectangles())
}
