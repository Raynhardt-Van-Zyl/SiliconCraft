//! The connected pieces of a region, what covers each of them, and what lies next to a region.

use std::collections::BTreeMap;

use siliconcraft_geometry::{Coord, Point, Rect, Region, difference, intersection};
use siliconcraft_pdk::LayerId;
use siliconcraft_spatial::{Entry, RTree};

use crate::Result;

/// The four ways to step to a neighbouring unit square.
pub(super) const STEPS: [Point; 4] = [Point { x: 1, y: 0 }, Point { x: -1, y: 0 }, Point { x: 0, y: 1 }, Point { x: 0, y: -1 }];

/// A region divided into its islands, which are numbered in the order of their first rectangles.
pub(super) struct Islands {
    region: Region,
    /// The rectangles of each island in turn.
    rectangles: Vec<Rect>,
    /// Where each island starts in `rectangles`, and the end of the last.
    starts: Vec<usize>,
    index: RTree<usize>,
}

impl Islands {
    pub(super) fn new(region: Region) -> Result<Self> {
        let mut rectangles = Vec::with_capacity(region.rectangles().len());
        let mut starts = vec![0];
        for island in region.islands() {
            rectangles.extend_from_slice(island.rectangles());
            starts.push(rectangles.len());
        }
        let index = RTree::bulk_load(rectangles.iter().zip(0..).map(|(&bbox, key)| Entry { bbox, key }).collect())?;
        Ok(Self { region, rectangles, starts, index })
    }

    pub(super) fn len(&self) -> usize {
        self.starts.len() - 1
    }

    pub(super) fn region(&self) -> &Region {
        &self.region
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

/// The layers over every island. Islands under the same layers share an entry, so that many layers over
/// many islands take no more memory than there are combinations.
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
    pub(super) fn add(&mut self, layer: LayerId, geometry: &Region, islands: &Islands) -> Result<()> {
        let inside = intersection(islands.region(), geometry)?;
        if inside.is_empty() {
            return Ok(());
        }
        let outside = difference(islands.region(), geometry)?;
        let [mut is_inside, mut is_outside] = [vec![false; islands.len()], vec![false; islands.len()]];
        for (region, found) in [(&inside, &mut is_inside), (&outside, &mut is_outside)] {
            for rect in region.rectangles() {
                if let Some(island) = islands.at(rect.min)? {
                    found[island] = true;
                }
            }
        }
        let mut entries = BTreeMap::new();
        for (island, of) in self.of.iter_mut().enumerate().filter(|(island, _)| is_inside[*island]) {
            let is_whole = !is_outside[island];
            *of = *entries.entry((*of, is_whole)).or_insert_with(|| {
                let mut cover = self.known[*of].clone();
                if is_whole {
                    cover.whole.push(layer)
                } else {
                    cover.part.push(layer)
                }
                self.known.push(cover);
                self.known.len() - 1
            });
        }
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
        for rect in intersection(islands.region(), &moved(region, step)?)?.rectangles() {
            if let Some(island) = islands.at(rect.min)? {
                met[island] = true;
            }
        }
    }
    Ok(met)
}
