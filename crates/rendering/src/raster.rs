//! Which pixels a placed shape lights, in integers.
//!
//! A shape with an area lights the pixels it covers some area of. A shape without one, and one that is drawn
//! approximately, lights the pixels that hold a point of its outline, and those whose middle is inside.

use siliconcraft_layout::{Placement, WideBox};

use crate::facts::placed;
use crate::grid::{PixelBox, PixelGrid, TICKS_PER_NM};
use crate::mask::Mask;
use crate::outline::Outline;
use crate::{Point, Refusal, Result};

/// How much work a picture may take, and how much it took.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Budget {
    pub(crate) used: u64,
    limit: u64,
}

impl Budget {
    pub(crate) fn new(limit: u64) -> Self {
        Self { used: 0, limit }
    }

    pub(crate) fn spend(&mut self, steps: u64) {
        self.used = self.used.saturating_add(steps);
    }

    pub(crate) fn is_spent(&self) -> bool {
        self.used >= self.limit
    }

    /// Go to a group of shapes, whose layers are compared with a set of so many words.
    pub(crate) fn spend_group(&mut self, steps: u64, set_words: usize) {
        self.spend(steps + set_words as u64 / 32);
    }

    /// Whether so many steps are left.
    fn allows(&self, steps: u64) -> bool {
        self.used.saturating_add(steps) < self.limit
    }

    /// The masks are read and written 64 words at a step.
    pub(crate) fn spend_words(&mut self, words: u64) {
        self.spend(words.div_ceil(64));
    }
}

/// Where a shape is drawn.
pub(crate) struct Pen<'a> {
    pub(crate) grid: &'a PixelGrid,
    pub(crate) ink: &'a mut Mask,
    /// A second mask for the same pixels.
    pub(crate) rough: Option<&'a mut Mask>,
    pub(crate) budget: &'a mut Budget,
    /// Whether a pixel on the canvas belongs to the shape.
    pub(crate) lit: bool,
}

impl Pen<'_> {
    fn light(&mut self, pixels: Option<PixelBox>) {
        let Some(pixels) = pixels else { return };
        self.lit = true;
        let words = self.ink.fill(&pixels) + self.rough.as_mut().map_or(0, |rough| rough.fill(&pixels));
        self.budget.spend_words(words);
    }

    /// Draw a placed shape by its own rule. `false` if the budget was spent before the end, and then every
    /// pixel that is lit is still right.
    pub(crate) fn draw(&mut self, outline: &Outline<'_>, placement: &Placement) -> Result<bool> {
        let steps = outline.steps();
        if steps > 0 && !self.budget.allows(steps) {
            return Ok(false);
        }
        self.budget.spend(steps);
        match outline {
            Outline::Box(rect) => self.light(self.grid.covered(&placed(rect, placement)?)),
            Outline::Anchor(at) => {
                let at = placement.place(*at)?;
                self.light(self.grid.touched(&WideBox { min: at, max: at }));
            }
            Outline::Strips(strips) => {
                for strip in strips {
                    if self.budget.is_spent() {
                        return Ok(false);
                    }
                    self.light(self.grid.covered(&placed(strip, placement)?));
                }
            }
            Outline::Polygon(polygon) => return self.outline(&polygon.points, placement, false),
            Outline::RoughPolygon(polygon) => return self.outline(&polygon.points, placement, true),
            Outline::RoughWire(pieces) => {
                for piece in pieces {
                    if self.budget.is_spent() || !self.outline(piece, placement, true)? {
                        return Ok(false);
                    }
                }
            }
        }
        Ok(true)
    }

    /// Draw a closed outline row by row. In each row its edges light the columns they pass, and what is inside
    /// at the middle of the row fills the rest. `touching` lights every pixel that holds a point of an edge.
    /// Otherwise a point on the border of a pixel is not enough.
    ///
    /// The outline has to be near the canvas. Farther away its position in ticks would not fit.
    fn outline(&mut self, points: &[Point], placement: &Placement, touching: bool) -> Result<bool> {
        const WHAT: &str = "rendering::SceneIndex::draw";
        let grid = *self.grid;
        let step = grid.step();
        let last_row = i128::from(grid.size().1) - 1;
        let ticks = |point: Point| -> Result<[i128; 2]> {
            let [x, y] = placement.place(point)?;
            // Down from the top of the canvas.
            Ok([x * TICKS_PER_NM - grid.left, grid.top - y * TICKS_PER_NM])
        };
        // An edge can also touch its last row with no more than its lower end.
        let rows = |edge: &Edge| [edge.top.div_euclid(step), edge.bottom().div_euclid(step)];
        // The first row of each edge that reaches the canvas, and the point where the edge ends.
        let mut edges: Vec<(u32, u32)> = Vec::new();
        let Some(&last) = points.last() else { return Ok(true) };
        let mut from = ticks(last)?;
        for (index, &point) in points.iter().enumerate() {
            let to = ticks(point)?;
            let [first, last] = rows(&Edge::new(from, to));
            from = to;
            if first <= last_row && last >= 0 {
                edges.push((first.max(0) as u32, u32::try_from(index).map_err(|_| Refusal::overflow(WHAT))?));
            }
        }
        edges.sort_unstable();
        let Some(&(first, _)) = edges.first() else { return Ok(true) };

        let mut coming = edges.iter().peekable();
        // The edges that go on from the row above, each with its last row.
        let mut active: Vec<(i128, Edge)> = Vec::new();
        let mut crossings: Vec<(i128, i32)> = Vec::new();
        for row in first..=last_row as u32 {
            let line = Row { top: i128::from(row) * step, step, touching };
            crossings.clear();
            active.retain(|(last, _)| *last >= row.into());
            for (_, edge) in &active {
                self.pass(&line, edge, row, &mut crossings);
            }
            while let Some(&(_, index)) = coming.next_if(|(first, _)| *first <= row) {
                let index = index as usize;
                let edge = Edge::new(ticks(points[index.checked_sub(1).unwrap_or(points.len() - 1)])?, ticks(points[index])?);
                self.pass(&line, &edge, row, &mut crossings);
                let [_, last] = rows(&edge);
                if last > row.into() {
                    active.push((last, edge));
                }
            }
            crossings.sort_unstable();
            let mut winding = 0;
            for pair in crossings.windows(2) {
                winding += pair[0].1;
                if winding != 0 {
                    self.light(grid.clip([pair[0].0, pair[1].0 - 1], [row.into(); 2]));
                }
            }
            // A closed outline has no gap between its rows.
            if active.is_empty() && coming.peek().is_none() {
                return Ok(true);
            }
            if self.budget.is_spent() {
                return Ok(false);
            }
        }
        Ok(true)
    }

    /// Light what one edge passes in a row, and note where it crosses the middle.
    fn pass(&mut self, line: &Row, edge: &Edge, row: u32, crossings: &mut Vec<(i128, i32)>) {
        self.budget.spend(2);
        if let Some(columns) = line.passed(edge) {
            self.light(self.grid.clip(columns, [row.into(); 2]));
        }
        crossings.extend(line.crossing(edge));
    }
}

/// A straight edge going down, in ticks to the right of and below the corner of the canvas.
#[derive(Debug, Clone, Copy)]
struct Edge {
    /// The x of the upper end.
    x: i128,
    top: i128,
    /// How far it goes to the right, in nanometres.
    across: i128,
    /// How far it goes down, in nanometres.
    down: u64,
    /// 1 if the outline goes down along it, or -1.
    winding: i32,
}

/// A position along x: the tick at or left of it, and whether it is that tick.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
struct Position {
    tick: i128,
    beyond: bool,
}

impl Edge {
    fn new(from: [i128; 2], to: [i128; 2]) -> Self {
        let (upper, lower, winding) = if from[1] <= to[1] { (from, to, 1) } else { (to, from, -1) };
        // The ends are whole nanometres apart, and less than 2^64 of them.
        let nanometres = |ticks: i128| ticks / TICKS_PER_NM;
        Self { x: upper[0], top: upper[1], across: nanometres(lower[0] - upper[0]), down: nanometres(lower[1] - upper[1]) as u64, winding }
    }

    fn bottom(&self) -> i128 {
        self.top + i128::from(self.down) * TICKS_PER_NM
    }

    /// Where the edge is at a height that it reaches. Not for level edges.
    fn at(&self, height: i128) -> Position {
        const TICKS: u128 = TICKS_PER_NM as u128;
        if self.across == 0 {
            return Position { tick: self.x, beyond: false };
        }
        let (across, down) = (self.across.unsigned_abs(), u128::from(self.down));
        let below = (height - self.top) as u128;
        let (nm, ticks) = (below / TICKS, below % TICKS);
        let divide = |value: u128| match (u64::try_from(value), u64::try_from(down)) {
            // Much faster, and nearly always the case.
            (Ok(value), Ok(down)) => (u128::from(value / down), u128::from(value % down)),
            _ => (value / down, value % down),
        };
        // Both factors of the first product are below 2^64. The remainder is below 2^64 and has room for the ticks.
        let (whole, left) = divide(across * nm);
        let (part, left) = divide(left * TICKS + across * ticks);
        let distance = (whole * TICKS + part) as i128;
        let beyond = left != 0;
        match (self.across > 0, beyond) {
            (true, _) => Position { tick: self.x + distance, beyond },
            (false, false) => Position { tick: self.x - distance, beyond },
            (false, true) => Position { tick: self.x - distance - 1, beyond },
        }
    }
}

/// A row of pixels, which owns its upper border and not its lower one.
struct Row {
    top: i128,
    step: i128,
    touching: bool,
}

impl Row {
    /// The columns that an edge passes inside the row.
    fn passed(&self, edge: &Edge) -> Option<[i128; 2]> {
        let (top, bottom) = (self.top, self.top + self.step);
        let column = |tick: i128| tick.div_euclid(self.step);
        if edge.down == 0 {
            let inside = edge.top < bottom && (edge.top > top || (self.touching && edge.top == top));
            let (from, to) = (edge.x, edge.x + edge.across * TICKS_PER_NM);
            let (left, right) = (from.min(to), from.max(to));
            return inside.then(|| [column(left), if self.touching { column(right) } else { column(right - 1) }]);
        }
        let (from, to) = (edge.top.max(top), edge.bottom().min(bottom));
        // Only the lower end can be on the upper border.
        let corner = self.touching && from == to && to == top;
        if from > to || (from == to && !corner) {
            return None;
        }
        let (start, end) = (edge.at(from), edge.at(to));
        // The end on the lower border belongs to the next row.
        let open_right = end > start && to == bottom;
        let (left, right) = (start.min(end), start.max(end));
        let last = if self.touching && !open_right { column(right.tick) } else { column(right.tick - i128::from(!right.beyond)) };
        Some([column(left.tick), last])
    }

    /// The first column whose middle is to the right of an edge at the middle of the row, with the edge's
    /// direction.
    fn crossing(&self, edge: &Edge) -> Option<(i128, i32)> {
        let middle = self.top + self.step / 2;
        (edge.top <= middle && middle < edge.bottom()).then(|| ((edge.at(middle).tick - self.step / 2).div_euclid(self.step) + 1, edge.winding))
    }
}

#[cfg(test)]
mod tests;
