//! Rectangles from the spans that a rising horizontal line crosses.

use std::collections::BTreeMap;

use crate::effort::look;
use crate::{Coord, Point, Rect, Refusal, Result};

/// The most rectangles in one result, which take 256 MiB. Crossing shapes make far more rectangles than
/// there are shapes: n horizontal and n vertical wires make about n^2.
pub(crate) const MAX_RECTANGLES: usize = 1 << 23;

/// A position on the line and by how much a count changes there, going from left to right. Coverage
/// steps up by one at the left end of a span and down by one at its right end.
pub(crate) type Step = (Coord, i64);

/// Order steps from left to right, add up those at one position and drop what cancels out.
pub(crate) fn settle(steps: &mut Vec<Step>) {
    steps.sort_unstable_by_key(|&(x, _)| x);
    steps.dedup_by(|step, kept| {
        let same = step.0 == kept.0;
        if same {
            kept.1 += step.1;
        }
        same
    });
    steps.retain(|&(_, change)| change != 0);
}

/// The spans that the line covers, each growing into a rectangle until it changes.
///
/// Only the spans that change are looked at, so k rectangles and s steps take O((k + s) log k),
/// however many spans are side by side.
pub(crate) struct Spans {
    what: &'static str,
    limit: usize,
    rectangles: Vec<Rect>,
    /// The maximal spans at the current height: the left end, with the right end and the index of the
    /// rectangle. Neither overlaps nor touches the next.
    open: BTreeMap<Coord, (Coord, usize)>,
    /// The ends of the spans that change at one height. Kept to reuse its memory.
    ends: Vec<Step>,
}

impl Spans {
    /// Collect at most `limit` rectangles for the operation `what`.
    pub(crate) fn new(what: &'static str, limit: usize) -> Self {
        Self { what, limit, rectangles: Vec::new(), open: BTreeMap::new(), ends: Vec::new() }
    }

    /// Move the line up to `y`, where the coverage above it differs from the coverage below it by the
    /// settled `steps`. Heights have to increase from call to call.
    pub(crate) fn change(&mut self, y: Coord, steps: &[Step]) -> Result<()> {
        self.ends.clear();
        // Every end that a changed span has, before or after, is a step here or belongs to an old span
        // with a step inside it or at one of its ends. Such a span never stays as it was.
        let mut done = None;
        for &(x, change) in steps {
            look();
            if done.is_none_or(|right| right < x)
                && let Some((&left, &(right, index))) = self.open.range(..=x).next_back()
                && x <= right
            {
                self.open.remove(&left);
                self.rectangles[index].max.y = y;
                self.ends.extend([(left, 1), (right, -1)]);
                done = Some(right);
            }
            self.ends.push((x, change));
        }
        settle(&mut self.ends);
        let (pairs, unpaired) = self.ends.as_chunks::<2>();
        if !unpaired.is_empty() || pairs.iter().any(|&[(_, enter), (_, leave)]| (enter, leave) != (1, -1)) {
            return Err(Refusal::invalid(self.what, format!("an unpaired boundary crossing above y={y}")));
        }
        for &[(left, _), (right, _)] in pairs {
            let index = self.rectangles.len();
            if index >= self.limit {
                return Err(Refusal::unsupported(self.what, format!("the result has more than the limit of {} rectangles", self.limit)));
            }
            self.rectangles.push(Rect { min: Point { x: left, y }, max: Point { x: right, y } });
            self.open.insert(left, (right, index));
        }
        Ok(())
    }

    /// The rectangles by increasing bottom, then left. Each is as wide as its span and as tall as the
    /// span lasted. No span may be left open.
    pub(crate) fn into_rectangles(self) -> Vec<Rect> {
        self.rectangles
    }
}
