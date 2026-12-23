//! Which shapes are at a pixel, through the whole hierarchy.

use std::cmp::Reverse;

use siliconcraft_database::{PathStep, ShapeId};
use siliconcraft_layout::{Detail, Group, GroupedShape, LayerSet, Placement, Step, Walker, WideBox};

use crate::facts::placed;
use crate::grid::PixelGrid;
use crate::mask::Mask;
use crate::raster::{Budget, Pen};
use crate::scene::{FRAME_STEPS, SceneIndex, layer_words};
use crate::{LayerId, LayerStyle, Refusal, Result, ViewId};

const WHAT: &str = "rendering::SceneIndex::hits";
/// How many columns and rows from the clicked pixel a shape can be.
const REACH: u32 = 3;

/// A placed shape near a pixel.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Hit {
    /// The layout that has the shape.
    pub view: ViewId,
    pub shape: ShapeId,
    pub layer: LayerId,
    /// The instances from the open layout down to that layout.
    pub path: Vec<PathStep>,
    /// How far the nearest lit pixel of the shape is from the clicked one, in columns or rows, whichever is more.
    pub distance: u8,
    pub(crate) detail: Detail,
}

/// The shapes near a pixel, the topmost of the nearest first.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Hits {
    pub hits: Vec<Hit>,
    /// Whether these are all. If not, shapes near the pixel are missing.
    pub complete: bool,
}

/// How much a search may take.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Search {
    pub(crate) hits: usize,
    /// Of all paths together.
    pub(crate) path_steps: usize,
    pub(crate) steps: u64,
}

const SEARCH: Search = Search { hits: 1_000, path_steps: 1 << 20, steps: 1 << 21 };

impl SceneIndex {
    /// The placed shapes on visible, selectable layers that light a pixel at most 3 columns and 3 rows from a
    /// pixel, whether or not a frame merges them. `styles` is the drawing order.
    ///
    /// Shapes at the pixel itself come first, and then by distance. At one distance the later layer in the
    /// drawing order comes first, then the smaller path and the smaller shape ID. A search stops after 1,000
    /// shapes or 2^21 steps and is then not complete. If it stopped at the pixel itself, the first shape is on the
    /// topmost layer there all the same.
    pub fn hits(&self, grid: &PixelGrid, styles: &[LayerStyle], column: u32, row: u32) -> Result<Hits> {
        self.hits_within(grid, styles, column, row, SEARCH)
    }

    pub(crate) fn hits_within(&self, grid: &PixelGrid, styles: &[LayerStyle], column: u32, row: u32, most: Search) -> Result<Hits> {
        let (width, height) = grid.size();
        if column >= width || row >= height {
            return Err(Refusal::invalid(WHAT, format!("column {column} and row {row} on a canvas of {width} x {height} pixels")));
        }
        let order = self.order(styles)?;
        let mut searched: Vec<(usize, usize)> = order
            .iter()
            .enumerate()
            .filter(|&(_, &place)| styles[place].visible && styles[place].selectable)
            .map(|(position, &place)| (place, position))
            .collect();
        searched.sort_unstable();
        let mut finder = Finder {
            scene: self,
            window: grid.window(column, row, 0),
            layers: Vec::new(),
            found: Vec::new(),
            path_steps: 0,
            budget: Budget::new(most.steps),
            most,
            complete: true,
        };
        // Layer by layer from the top, so that stopping early cannot miss the topmost one.
        for &(_, position) in searched.iter().rev() {
            if finder.complete {
                finder.layers = layer_words(self.layers().len(), std::iter::once(position));
                self.groups.walk(&finder.window.area(), &mut finder)?;
            }
        }
        if finder.complete {
            finder.window = grid.window(column, row, REACH);
            finder.layers = layer_words(self.layers().len(), searched.iter().map(|&(_, position)| position));
            self.groups.walk(&finder.window.area(), &mut finder)?;
        }
        let Finder { mut found, complete, .. } = finder;
        let place = |hit: &Hit| self.layers().binary_search(&hit.layer).map_or(0, |position| order[position]);
        found.sort_by(|a, b| (a.distance, Reverse(place(a)), &a.path, a.shape).cmp(&(b.distance, Reverse(place(b)), &b.path, b.shape)));
        Ok(Hits { hits: found, complete })
    }

    /// The pixels that a found shape lights. Refused if the shape takes more work than a whole picture may.
    pub fn silhouette(&self, hit: &Hit, grid: &PixelGrid) -> Result<Mask> {
        let placement = Placement::along(&self.design, self.view, &hit.path)?;
        let mut mask = Mask::new(grid);
        let outline = self.outline(hit.view, hit.shape, hit.detail)?;
        if grid.touched(&placed(&outline.cover()?.bounds, &placement)?).is_none() {
            return Ok(mask);
        }
        let mut budget = Budget::new(FRAME_STEPS);
        let mut pen = Pen { grid, ink: &mut mask, rough: None, budget: &mut budget, lit: false };
        if !pen.draw(&outline, &placement)? {
            return Err(Refusal::unsupported("rendering::SceneIndex::silhouette", format!("an outline that takes more than {FRAME_STEPS} steps")));
        }
        Ok(mask)
    }
}

struct Finder<'a> {
    scene: &'a SceneIndex,
    /// The pixels to look at. The one in the middle is the clicked one.
    window: PixelGrid,
    layers: Vec<u64>,
    found: Vec<Hit>,
    path_steps: usize,
    budget: Budget,
    most: Search,
    complete: bool,
}

impl Finder<'_> {
    fn stop(&mut self) -> Result<Step> {
        self.complete = false;
        Ok(Step::Stop)
    }

    /// The distance from the middle of the window to the nearest lit pixel.
    fn distance(&self, mask: &Mask) -> Option<u8> {
        let (size, _) = self.window.size();
        let middle = size / 2;
        let pixels = (0..size).flat_map(|row| (0..size).map(move |column| (column, row)));
        pixels.filter(|&(column, row)| mask.get(column, row)).map(|(column, row)| column.abs_diff(middle).max(row.abs_diff(middle)) as u8).min()
    }
}

impl Walker for Finder<'_> {
    fn group(&mut self, group: &Group<'_>) -> Result<Step> {
        if self.budget.is_spent() {
            return self.stop();
        }
        self.budget.spend_group(1, self.layers.len());
        let near = group.layers.intersects(LayerSet::from_words(&self.layers)) && self.window.touched(&group.bounds).is_some();
        Ok(if near { Step::Into } else { Step::Past })
    }

    fn shape(&mut self, shape: &GroupedShape<'_>) -> Result<Step> {
        if self.budget.is_spent() {
            return self.stop();
        }
        self.budget.spend(1);
        if !LayerSet::from_words(&self.layers).contains(shape.layer) || self.window.touched(&shape.bounds).is_none() {
            return Ok(Step::Past);
        }
        let mut mask = Mask::new(&self.window);
        let mut pen = Pen { grid: &self.window, ink: &mut mask, rough: None, budget: &mut self.budget, lit: false };
        if !self.scene.draw_shape(shape, &mut pen)? {
            return self.stop();
        }
        // The large window sees again what was found at the pixel itself.
        let Some(distance) = self.distance(&mask).filter(|&distance| distance > 0 || self.window.size().0 == 1) else {
            return Ok(Step::Past);
        };
        if self.found.len() == self.most.hits || self.path_steps + shape.path.len() > self.most.path_steps {
            return self.stop();
        }
        self.path_steps += shape.path.len();
        self.found.push(Hit {
            view: shape.view,
            shape: shape.shape,
            layer: self.scene.layers()[shape.layer],
            path: shape.path.to_vec(),
            distance,
            detail: shape.detail,
        });
        Ok(Step::Past)
    }

    fn unvisited(&mut self, _: &WideBox, _: LayerSet<'_>) -> Result<()> {
        // Also when the walk itself had too much waiting.
        self.complete = false;
        Ok(())
    }
}

#[cfg(test)]
mod tests;
