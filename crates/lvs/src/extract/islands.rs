//! The connected pieces of a region, what covers each of them, and what lies next to a region.

use std::collections::BTreeMap;

use siliconcraft_geometry::{Coord, Point, Rect, Region, difference, intersection};
use siliconcraft_pdk::LayerId;
use siliconcraft_spatial::{Entry, RTree};

use super::Room;
use crate::Result;

/// The four ways to step to a neighbouring unit square.
pub(super) const STEPS: [Point; 4] = [Point { x: 1, y: 0 }, Point { x: -1, y: 0 }, Point { x: 0, y: 1 }, Point { x: 0, y: -1 }];

/// A region divided into its islands, which are numbered in the order of their first rectangles. It can be several
/// regions that share no area. Then the islands of each come after those of the one before, and islands of different
/// regions stay apart where they touch.
pub(super) struct Islands {
    regions: Vec<Region>,
    /// The rectangles of each island in turn.
    rectangles: Vec<Rect>,
    /// Where each island starts in `rectangles`, and the end of the last.
    starts: Vec<usize>,
    index: RTree<usize>,
}

impl Islands {
    pub(super) fn new(regions: Vec<Region>) -> Result<Self> {
        let mut rectangles = Vec::with_capacity(regions.iter().map(|region| region.rectangles().len()).sum());
        let mut starts = vec![0];
        for island in regions.iter().flat_map(Region::islands) {
            rectangles.extend_from_slice(island.rectangles());
            starts.push(rectangles.len());
        }
        let index = RTree::bulk_load(rectangles.iter().zip(0..).map(|(&bbox, key)| Entry { bbox, key }).collect())?;
        Ok(Self { regions, rectangles, starts, index })
    }

    pub(super) fn len(&self) -> usize {
        self.starts.len() - 1
    }

    pub(super) fn regions(&self) -> &[Region] {
        &self.regions
    }

    pub(super) fn rectangles_of(&self, island: usize) -> &[Rect] {
        &self.rectangles[self.starts[island]..self.starts[island + 1]]
    }

    /// The box around an island.
    pub(super) fn bounds(&self, island: usize) -> Rect {
        let rectangles = self.rectangles_of(island);
        let around = |a: Rect, b: &Rect| Rect {
            min: Point { x: a.min.x.min(b.min.x), y: a.min.y.min(b.min.y) },
            max: Point { x: a.max.x.max(b.max.x), y: a.max.y.max(b.max.y) },
        };
        let origin = Rect { min: Point::default(), max: Point::default() };
        rectangles.iter().skip(1).fold(rectangles.first().copied().unwrap_or(origin), around)
    }

    /// The island that covers the unit square with this lower left corner.
    pub(super) fn at(&self, corner: Point) -> Result<Option<usize>> {
        let covers = |rect: &Rect| rect.min.x <= corner.x && corner.x < rect.max.x && rect.min.y <= corner.y && corner.y < rect.max.y;
        let near = self.index.query(&Rect { min: corner, max: corner })?;
        Ok(near.into_iter().find(|&at| covers(&self.rectangles[at])).map(|at| self.island_of(at)))
    }

    /// Every rectangle whose closed box meets `area`, with its island.
    pub(super) fn meeting(&self, area: &Rect) -> Result<impl Iterator<Item = (usize, &Rect)>> {
        Ok(self.index.query(area)?.into_iter().map(|at| (self.island_of(at), &self.rectangles[at])))
    }

    fn island_of(&self, rectangle: usize) -> usize {
        self.starts.partition_point(|&start| start <= rectangle) - 1
    }
}

/// The layers over one island.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub(super) struct Cover {
    /// Those that cover all of it.
    pub(super) whole: Vec<LayerId>,
    /// Those that cover a part of it and leave a part.
    pub(super) part: Vec<LayerId>,
}

/// The layers over every island. Islands under the same layers share an entry, and only combinations that some
/// island has are kept.
pub(super) struct Covers {
    known: Vec<Cover>,
    of: Vec<usize>,
}

impl Covers {
    pub(super) fn new(islands: &Islands) -> Self {
        Self { known: vec![Cover::default()], of: vec![0; islands.len()] }
    }

    pub(super) fn of(&self, island: usize) -> &Cover {
        &self.known[self.of[island]]
    }

    /// Record a layer with this geometry. Layers have to come in ID order for the lists to be in it.
    ///
    /// What is inside and what is outside are regions of their own, and each of their rectangles lies in
    /// one island. Their areas are not needed, which could be too large to count.
    ///
    /// A few layers of stripes can give every island a combination of its own, and then each further layer is in
    /// the list of every island. So this layer takes its room before the lists are made.
    pub(super) fn add(&mut self, layer: LayerId, geometry: &Region, islands: &Islands, room: &mut Room) -> Result<()> {
        let [mut is_inside, mut is_outside] = [vec![false; islands.len()], vec![false; islands.len()]];
        for region in islands.regions() {
            let inside = intersection(region, geometry)?;
            // What is wholly outside has no use for the layer.
            if inside.is_empty() {
                continue;
            }
            let outside = difference(region, geometry)?;
            for (region, found) in [(&inside, &mut is_inside), (&outside, &mut is_outside)] {
                for rect in region.rectangles() {
                    if let Some(island) = islands.at(rect.min)? {
                        found[island] = true;
                    }
                }
            }
        }
        if !is_inside.contains(&true) {
            return Ok(());
        }
        // The new combinations by the old one and how this layer adds to it, numbered as they come.
        let mut numbers = BTreeMap::new();
        for (island, of) in self.of.iter_mut().enumerate() {
            let is_whole = is_inside[island].then(|| !is_outside[island]);
            let next = numbers.len();
            *of = *numbers.entry((*of, is_whole)).or_insert(next);
        }
        let layers = |known: &Cover| known.whole.len() + known.part.len() + 1;
        let before: usize = self.known.iter().map(layers).sum();
        let after: usize = numbers.keys().map(|&(old, is_whole)| layers(&self.known[old]) + usize::from(is_whole.is_some())).sum();
        // Every combination is still there or was divided, so there are no fewer entries than before.
        room.take(after.saturating_sub(before), 0, || "the combinations of this layer with others".to_owned())?;
        let mut known = vec![Cover::default(); numbers.len()];
        for ((old, is_whole), number) in numbers {
            let mut cover = self.known[old].clone();
            match is_whole {
                Some(true) => cover.whole.push(layer),
                Some(false) => cover.part.push(layer),
                None => {}
            }
            known[number] = cover;
        }
        self.known = known;
        Ok(())
    }
}

/// The region moved by one of [`STEPS`]. What would leave the coordinate range is cut off.
pub(super) fn moved(region: &Region, step: Point) -> Result<Region> {
    let along = |min: Coord, max: Coord, by: Coord| (min.saturating_add(by), max.saturating_add(by));
    let moved = region.rectangles().iter().filter_map(|rect| {
        let ((left, right), (bottom, top)) = (along(rect.min.x, rect.max.x, step.x), along(rect.min.y, rect.max.y, step.y));
        (left < right && bottom < top).then_some(Rect { min: Point { x: left, y: bottom }, max: Point { x: right, y: top } })
    });
    Region::from_rectangles(moved.collect())
}

/// Which islands overlap the region or share an edge of positive length with it.
pub(super) fn met_by(region: &Region, islands: &Islands) -> Result<Vec<bool>> {
    let mut met = vec![false; islands.len()];
    if region.is_empty() {
        return Ok(met);
    }
    for step in [Point::default()].into_iter().chain(STEPS) {
        let moved = moved(region, step)?;
        for own in islands.regions() {
            for rect in intersection(own, &moved)?.rectangles() {
                if let Some(island) = islands.at(rect.min)? {
                    met[island] = true;
                }
            }
        }
    }
    Ok(met)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Stripes that halve again and again divide the islands. A layer over all of them divides nothing.
    #[test]
    fn only_combinations_that_an_island_has_are_kept() -> Result<()> {
        let square = |at: i64| Rect { min: Point { x: 100 * at, y: 0 }, max: Point { x: 100 * at + 50, y: 50 } };
        let on = |test: &dyn Fn(i64) -> bool| Region::from_rectangles((0..8).filter(|&at| test(at)).map(square).collect());
        let islands = Islands::new(vec![on(&|_| true)?])?;
        let mut covers = Covers::new(&islands);
        let mut room = Room::new(1 << 20);
        let mut kept = Vec::new();
        for layer in 0..20 {
            covers.add(LayerId(layer), &on(&|at| layer > 2 || at >> layer & 1 == 1)?, &islands, &mut room)?;
            kept.push(covers.known.len());
        }
        assert_eq!((&kept[..3], &kept[3..]), (&[2, 4, 8][..], &[8; 17][..]));
        assert_eq!(covers.of(5), &Cover { whole: [0, 2].into_iter().chain(3..20).map(LayerId).collect(), part: vec![] });
        Ok(())
    }
}
