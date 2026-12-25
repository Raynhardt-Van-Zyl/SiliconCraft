//! Whether the shapes on pin and label layers lie on the conductors that these layers belong to.

use std::collections::{BTreeMap, BTreeSet};
use std::ops::Range;

use siliconcraft_geometry::{Coord, Point, Rect, Slab};
use siliconcraft_pdk::LayerId;

use crate::expand::{Placed, PlacedPin};
use crate::slopes::{Budget, Gaps, Query, SlabTree};
use crate::tree::{Tree, around, covers_beside};
use crate::{PlacedShape, Refusal, Result, UncoveredPin};

/// The pins that the shapes placed on their conductors do not cover whole, in the order of `pins`.
///
/// Every shape on a conductor counts, before a separation cuts it: the pin of a gate that runs across diffusion does
/// not depend on who asks. All pins together may take up to `limit` lookups of a conductor. Each rectangle of a pin
/// takes at most one for each rectangle of the conductor under it, and one for its gap. [`PASSED`] columns passed over
/// count as another. Where a sloped edge is on one of the two, [`Gaps::search`] says what counts.
pub(crate) fn uncovered(what: &'static str, pins: Vec<PlacedPin>, placed: &Placed, limit: u64, budget: &Budget) -> Result<Vec<UncoveredPin>> {
    let mut on: BTreeMap<LayerId, Vec<(Rect, usize)>> = BTreeMap::new();
    let conductors: BTreeSet<LayerId> = pins.iter().map(|pin| pin.conductor).collect();
    if conductors.is_empty() {
        return Ok(Vec::new());
    }
    for (node, shape) in placed.shapes.iter().enumerate() {
        if conductors.contains(&shape.layer) {
            let pieces = placed.starts[node]..placed.starts[node + 1];
            on.entry(shape.layer).or_default().extend(pieces.map(|piece| (placed.pieces[piece], piece)));
        }
    }
    let sheets: BTreeMap<LayerId, Tree> = on.into_iter().map(|(layer, items)| (layer, Tree::new(items))).collect();
    let mut on: BTreeMap<LayerId, Vec<(usize, usize)>> = BTreeMap::new();
    for node in placed.slopes.nodes() {
        let layer = placed.shapes[node].layer;
        if conductors.contains(&layer) {
            on.entry(layer).or_default().extend(placed.slopes.numbered(node));
        }
    }
    let sloped: BTreeMap<LayerId, SlabTree> = on.into_iter().map(|(layer, items)| (layer, SlabTree::new(layer, &placed.slopes, items))).collect();

    let mut lookups = 0;
    let find = |layer: LayerId, corner: Point| {
        let piece = sheets.get(&layer).and_then(|sheet| sheet.find(|rect| covers_beside(rect, corner, true, true)));
        piece.map(|piece| placed.pieces[piece])
    };
    let mut found = Vec::new();
    for PlacedPin { placed: pin, conductor, pieces, slabs } in pins {
        let mut spend = |count: u64| {
            lookups += count;
            if lookups > limit {
                let PlacedShape { shape, layer, .. } = &pin;
                let reason = format!(
                    "checking that every pin lies on its conductor takes more than the limit of {limit} lookups, reached at shape {} on layer {}",
                    shape.0, layer.0
                );
                return Err(Refusal::unsupported(what, reason));
            }
            Ok(())
        };
        let Some(bounds) = around(pieces.iter().copied().chain(slabs.iter().map(Slab::bounds))) else {
            continue;
        };
        let mut gaps = Gaps::new(bounds.min);
        let rectangles = pieces.iter().filter_map(|rect| Some((Slab::from_rect(rect)?, Some(rect))));
        for (piece, rect) in rectangles.chain(slabs.iter().map(|&slab| (slab, None))) {
            let gap = match rect {
                Some(rect) => first_gap(rect, |corner| find(conductor, corner), &mut spend)?,
                None => None,
            };
            if rect.is_some() && gap.is_none() {
                continue; // Rectangles cover it.
            }
            let mut near = Vec::new();
            if let Some(sloped) = sloped.get(&conductor) {
                sloped.list(&placed.slopes, budget, &Query::slab(&piece), |other| piece.overlaps(other), usize::MAX, &mut near)?;
            }
            if let Some(gap) = gap.filter(|_| near.is_empty()) {
                gaps.note(gap);
                continue;
            }
            // The piece or something over it has a sloped side. Compare it with everything that shares area with it.
            let mut covers: Vec<Slab> = near.drain(..).map(|slab| *placed.slopes.slab(slab)).collect();
            if let Some(sheet) = sheets.get(&conductor) {
                let overlaps = |rect: &Rect| Slab::from_rect(rect).is_some_and(|other| piece.overlaps(&other));
                budget.watch(conductor, overlaps, |condition| sheet.list(condition, usize::MAX, &mut near))?;
                covers.extend(near.into_iter().filter_map(|number| Slab::from_rect(&placed.pieces[number])));
            }
            spend(covers.len() as u64)?;
            gaps.search(what, &pin, &piece, covers, &mut spend)?;
        }
        if let Some(gap) = gaps.first() {
            found.push(UncoveredPin { pin, conductor, bounds, gap });
        }
    }
    Ok(found)
}

/// How many columns of [`Heights`] can be passed over for the price of one lookup, which visits a whole index.
const PASSED: u64 = 16;

/// The lower left corner of the lowest, then leftmost unit square of the rectangle that nothing covers. `find` gives
/// a rectangle that covers the square with this corner, and `spend` counts the lookups.
///
/// The square above the lowest, then leftmost column is looked up until it is the gap or no column is left. What
/// covers it raises every column it reaches, so it is never found again, and the answer does not depend on which of
/// several rectangles `find` gives.
fn first_gap(rect: &Rect, find: impl Fn(Point) -> Option<Rect>, mut spend: impl FnMut(u64) -> Result<()>) -> Result<Option<Point>> {
    let mut heights = Heights::new(rect.min);
    while let Some(corner) = heights.lowest().filter(|corner| corner.y < rect.max.y) {
        spend(1)?;
        let Some(cover) = find(corner) else {
            return Ok(Some(corner));
        };
        if cover.max.x < rect.max.x {
            heights.split(cover.max.x);
        }
        let left = cover.min.x.max(rect.min.x);
        heights.split(left);
        spend(heights.raise(left..cover.max.x, cover.max.y) / PASSED)?;
    }
    Ok(None)
}

/// How far up a rectangle is known to be covered, for columns side by side. Each one ends where the next one starts.
struct Heights {
    /// The height of each column, by its left side.
    columns: BTreeMap<Coord, Coord>,
    /// The height and left side of each column, so the lowest, then leftmost is the first.
    lowest: BTreeSet<(Coord, Coord)>,
}

impl Heights {
    /// One column without height, from the lower left corner of the rectangle.
    fn new(corner: Point) -> Self {
        Self { columns: BTreeMap::from([(corner.x, corner.y)]), lowest: BTreeSet::from([(corner.y, corner.x)]) }
    }

    /// The upper left corner of the lowest, then leftmost column.
    fn lowest(&self) -> Option<Point> {
        self.lowest.first().map(|&(y, x)| Point { x, y })
    }

    /// Divide the column that `x` is in, unless it starts there.
    fn split(&mut self, x: Coord) {
        if let Some((&start, &height)) = self.columns.range(..=x).next_back()
            && start != x
        {
            self.columns.insert(x, height);
            self.lowest.insert((height, x));
        }
    }

    /// Raise the columns that start in `across` to `top`, unless they are higher, and count all of them. One that is
    /// then as high as the column before it becomes a part of that.
    fn raise(&mut self, across: Range<Coord>, top: Coord) -> u64 {
        let mut after_top = self.columns.range(..across.start).next_back().is_some_and(|(_, &height)| height == top);
        let columns: Vec<(Coord, Coord)> = self.columns.range(across).map(|(&x, &height)| (x, height)).collect();
        for &(x, height) in &columns {
            if height <= top {
                self.lowest.remove(&(height, x));
                if after_top {
                    self.columns.remove(&x);
                } else {
                    self.columns.insert(x, top);
                    self.lowest.insert((top, x));
                }
            }
            after_top = height <= top;
        }
        columns.len() as u64
    }
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;

    use proptest::prelude::*;

    use super::*;

    fn rect(left: Coord, bottom: Coord, right: Coord, top: Coord) -> Rect {
        Rect { min: Point { x: left, y: bottom }, max: Point { x: right, y: top } }
    }

    /// The gap, which of the covers were given, and what it cost. `choice` picks among several covers of a square.
    fn search(pin: &Rect, covers: &[Rect], choice: impl Fn(usize) -> usize) -> (Option<Point>, Vec<usize>, u64) {
        let (given, spent) = (RefCell::new(Vec::new()), RefCell::new(0));
        let find = |corner: Point| {
            let here: Vec<_> = (0..covers.len()).filter(|&cover| covers_beside(&covers[cover], corner, true, true)).collect();
            let cover = *here.get(choice(given.borrow().len()) % here.len().max(1))?;
            given.borrow_mut().push(cover);
            Some(covers[cover])
        };
        let gap = first_gap(pin, find, |count| {
            *spent.borrow_mut() += count;
            Ok(())
        });
        (gap.unwrap(), given.into_inner(), spent.into_inner())
    }

    proptest! {
        #![proptest_config(ProptestConfig::with_cases(2000))]

        /// Whichever cover each lookup gives, the gap is that of the unit squares, and no cover is given twice.
        #[test]
        fn the_gap_is_the_first_uncovered_square_and_no_cover_is_found_twice(
            covers in prop::collection::vec((-1i64..8, -1i64..8, 1i64..7, 1i64..7), 0..24),
            size in (1i64..8, 1i64..8),
            choices in prop::collection::vec(any::<prop::sample::Index>(), 25),
        ) {
            let covers: Vec<_> = covers.into_iter().map(|(x, y, width, height)| rect(x, y, x + width, y + height)).collect();
            let pin = rect(0, 0, size.0, size.1);
            let squares = (0..size.1).flat_map(|y| (0..size.0).map(move |x| Point { x, y }));
            let mut gaps = squares.filter(|&square| !covers.iter().any(|cover| covers_beside(cover, square, true, true)));
            let (gap, mut given, spent) = search(&pin, &covers, |lookup| choices[lookup].index(24));
            prop_assert_eq!(gap, gaps.next());
            let lookups = given.len() + usize::from(gap.is_some());
            given.sort_unstable();
            given.dedup();
            prop_assert_eq!(given.len() + usize::from(gap.is_some()), lookups);
            prop_assert!(spent >= lookups as u64);
        }
    }

    /// Tall and short plates by turns, under bars from side to side. Every bar passes over all of them.
    #[test]
    fn columns_passed_over_are_counted_as_well() {
        const WIDTH: Coord = 40;
        let plates = (0..WIDTH).map(|x| rect(x, 0, x + 1, if x % 2 == 0 { 9 } else { 1 }));
        let covers: Vec<_> = plates.chain((1..9).map(|y| rect(0, y, WIDTH, y + 1))).collect();
        let (gap, given, spent) = search(&rect(0, 0, WIDTH, 9), &covers, |_| 0);
        assert_eq!((gap, given.len()), (None, 48));
        assert_eq!(spent, 48 + 8 * (WIDTH as u64 / PASSED));
    }
}
