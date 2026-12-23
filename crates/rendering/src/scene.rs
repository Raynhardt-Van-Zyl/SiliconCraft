//! Drawing a layout with everything placed in it, as exact pixels (DESIGN_SPEC.md §13).
//!
//! B is the set of pixels that a layer lights when every placed shape is drawn by its own rule:
//!
//! - A shape with an area lights the pixels it covers some area of.
//! - A shape without area, a label, and a shape that is drawn approximately light the pixels that hold a point
//!   of it, and those whose middle is inside the outline.
//!
//! In every [`Frame`], for each layer that is drawn: a pixel of B is lit or marked as unfinished, and a pixel that
//! is lit is at most one column and one row from a pixel of B. If the frame is finished and nothing was merged,
//! the lit pixels are exactly B.

use std::collections::{BTreeMap, HashSet};

use siliconcraft_layout::{Detail, Group, GroupedShape, LayerSet, LayoutGroups, LeftOut, Place, Repeat, Step, Walker, WideBox};

use crate::grid::PixelGrid;
use crate::mask::{Boxes, Mask, mask_bytes};
use crate::outline::Outline;
use crate::raster::{Budget, Pen};
use crate::{Coord, Database, LayerId, LayerStyle, Point, Rect, Refusal, Result, ViewId};

const WHAT: &str = "rendering::SceneIndex";
/// The most memory for the ink of all layers of a frame, and as much again for the marks of approximate shapes.
const MAX_INK_BYTES: u64 = 1 << 28;
/// How many opened places a frame remembers. Without a memory it draws the same more slowly.
const MAX_PLACES: usize = 1 << 20;

/// The work that a picture of a layout may take. A step is about the time for one small shape, and there is
/// one for each shape, each group and each 64 words of a mask. What takes longer counts for more, such as a
/// group in a layout of more than 2,000 layers.
pub const FRAME_STEPS: u64 = 1 << 24;
/// For a block of array elements, which has to be measured and cut in two.
const BLOCK_STEPS: u64 = 4;
/// For a placed cell with placements of its own, which is remembered.
const PLACE_STEPS: u64 = 24;

/// A layout with everything placed in it, ready to be drawn from any view.
///
/// It keeps a copy of the design as it was, which shares its memory, so the shapes and the index
/// cannot come from different revisions. Build a new one after an edit.
#[derive(Debug, Clone)]
pub struct SceneIndex {
    pub(crate) design: Database,
    pub(crate) view: ViewId,
    pub(crate) groups: LayoutGroups,
}

/// What a frame has. The first three can stop at `u64::MAX`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Counts {
    /// Shapes that were drawn one by one and light a pixel.
    pub drawn: u64,
    /// Shapes in groups no larger than a pixel, which were drawn as the pixels that the group touches.
    pub merged: u64,
    /// Shapes in groups that were passed, because all of their pixels were lit already.
    pub covered: u64,
    /// Those of `drawn` that have no exact outline.
    pub approximate: u64,
    /// The work it took.
    pub steps: u64,
}

/// A drawn view of a layout: for each layer the pixels it lights.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Frame {
    pub counts: Counts,
    /// Visible layers that are used and not drawn, because their masks would take more than 2^28 bytes.
    pub layers_left_out: usize,
    pub(crate) size: (u32, u32),
    /// The layers with a lit pixel, in drawing order.
    pub(crate) inks: Vec<Ink>,
    pub(crate) unfinished: Option<Mask>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Ink {
    pub(crate) layer: LayerId,
    pub(crate) ink: Mask,
    /// The pixels of shapes that are drawn approximately.
    pub(crate) rough: Option<Mask>,
}

impl Frame {
    fn ink(&self, layer: LayerId) -> Option<&Ink> {
        self.inks.iter().find(|ink| ink.layer == layer)
    }

    /// Whether a layer lights a pixel. Pixels outside the canvas are never lit.
    pub fn is_lit(&self, layer: LayerId, column: u32, row: u32) -> bool {
        self.ink(layer).is_some_and(|ink| ink.ink.get(column, row))
    }

    /// Whether a layer lights a pixel with a shape that is drawn approximately. A finished frame without
    /// merged shapes marks every pixel that only such shapes light.
    pub fn is_approximate(&self, layer: LayerId, column: u32, row: u32) -> bool {
        self.ink(layer).and_then(|ink| ink.rough.as_ref()).is_some_and(|rough| rough.get(column, row))
    }

    /// Whether shapes can be missing in a pixel, because the work for a picture was used up.
    pub fn is_unfinished(&self, column: u32, row: u32) -> bool {
        self.unfinished.as_ref().is_some_and(|mask| mask.get(column, row))
    }

    pub fn is_finished(&self) -> bool {
        self.unfinished.is_none()
    }

    /// The layers with a lit pixel, in drawing order.
    pub fn layers(&self) -> impl Iterator<Item = LayerId> + '_ {
        self.inks.iter().map(|ink| ink.layer)
    }

    /// Whether a layer has a lit pixel.
    pub fn has_ink(&self, layer: LayerId) -> bool {
        self.ink(layer).is_some()
    }
}

/// The parts of a frame's limits that tests make small.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Limits {
    pub(crate) ink_bytes: u64,
    pub(crate) places: usize,
}

impl SceneIndex {
    /// Index a layout view and everything placed in it. Shapes that cannot be drawn and cells without a layout
    /// are left out and listed in [`SceneIndex::left_out`].
    pub fn build(design: &Database, view: ViewId) -> Result<Self> {
        let groups = LayoutGroups::build(design, view, |geometry| Outline::of(geometry)?.cover())?;
        Ok(Self { design: design.clone(), view, groups })
    }

    pub fn view(&self) -> ViewId {
        self.view
    }

    /// The bounds of the layout inside the coordinate range. `None` if nothing is there.
    pub fn bounds(&self) -> Option<Rect> {
        let WideBox { min, max } = self.groups.bounds()?;
        let coord = |value: i128| value.clamp(Coord::MIN.into(), Coord::MAX.into()) as Coord;
        let bounds = Rect { min: Point { x: coord(min[0]), y: coord(min[1]) }, max: Point { x: coord(max[0]), y: coord(max[1]) } };
        WideBox::from(bounds).touches(&WideBox { min, max }).then_some(bounds)
    }

    /// Whether part of the layout is outside the coordinate range. A view cannot be moved there.
    pub fn beyond_range(&self) -> bool {
        let inside = |values: [i128; 2]| values.iter().all(|&value| Coord::try_from(value).is_ok());
        self.groups.bounds().is_some_and(|bounds| !inside(bounds.min) || !inside(bounds.max))
    }

    /// The layers that have shapes, ascending.
    pub fn layers(&self) -> &[LayerId] {
        self.groups.layers()
    }

    /// How many placed shapes there are, stopping at `u64::MAX`.
    pub fn shapes(&self) -> u64 {
        self.groups.shapes()
    }

    pub fn left_out(&self) -> &LeftOut {
        self.groups.left_out()
    }

    /// The place of each layer in the drawing order, by position in [`SceneIndex::layers`]. Every layer that is
    /// used needs one style.
    pub(crate) fn order(&self, styles: &[LayerStyle]) -> Result<Vec<usize>> {
        let mut places = BTreeMap::new();
        for (place, style) in styles.iter().enumerate() {
            if places.insert(style.layer, place).is_some() {
                return Err(Refusal::invalid(WHAT, format!("two styles for layer {}", style.layer.0)));
            }
        }
        let place = |layer: &LayerId| places.get(layer).copied().ok_or_else(|| Refusal::invalid(WHAT, format!("no style for layer {}", layer.0)));
        self.layers().iter().map(place).collect()
    }

    /// Draw a view. `styles` has a style for every layer, in drawing order with the first at the bottom.
    /// Invisible layers are skipped.
    ///
    /// The time and memory follow the canvas and `steps`, and not how much the layout places. A group of
    /// shapes that is no larger than a pixel is drawn as the pixels it touches. After `steps`, usually
    /// [`FRAME_STEPS`], the rest is marked as unfinished. The same arguments always give the same frame.
    pub fn draw(&self, grid: &PixelGrid, styles: &[LayerStyle], steps: u64) -> Result<Frame> {
        self.draw_within(grid, styles, steps, Limits { ink_bytes: MAX_INK_BYTES, places: MAX_PLACES })
    }

    pub(crate) fn draw_within(&self, grid: &PixelGrid, styles: &[LayerStyle], steps: u64, limits: Limits) -> Result<Frame> {
        let mut visible: Vec<(usize, usize)> = self
            .order(styles)?
            .into_iter()
            .enumerate()
            .filter(|&(_, place)| styles[place].visible)
            .map(|(position, place)| (place, position))
            .collect();
        visible.sort_unstable();
        let room = usize::try_from(limits.ink_bytes / mask_bytes(grid)).unwrap_or(usize::MAX);
        let layers_left_out = visible.len().saturating_sub(room);
        visible.truncate(room);

        let mut painter = Painter {
            scene: self,
            grid,
            shown: layer_words(self.layers().len(), visible.iter().map(|&(_, position)| position)),
            inks: vec![(None, None); self.layers().len()],
            opened: HashSet::new(),
            most_places: limits.places,
            counts: Counts::default(),
            budget: Budget::new(steps),
            rest: None,
        };
        self.groups.walk(&grid.area(), &mut painter)?;
        let Painter { mut inks, mut counts, budget, rest, .. } = painter;
        counts.steps = budget.used;
        let inks = visible
            .iter()
            .filter_map(|&(place, position)| {
                let (ink, rough) = std::mem::take(&mut inks[position]);
                let ink = ink.filter(|ink| ink.count() > 0)?;
                Some(Ink { layer: styles[place].layer, ink, rough })
            })
            .collect();
        let unfinished = rest.map(|rest| rest.into_mask(grid));
        Ok(Frame { counts, layers_left_out, size: grid.size(), inks, unfinished })
    }

    pub(crate) fn outline(&self, view: ViewId, shape: siliconcraft_database::ShapeId, detail: Detail) -> Result<Outline<'_>> {
        let missing = || Refusal::invalid(WHAT, format!("{shape:?} is not in {view:?}"));
        Outline::known(&self.design.view(view)?.shapes.get(&shape).ok_or_else(missing)?.geometry, detail)
    }

    /// Draw one shape by its own rule. `false` if the budget was spent first.
    pub(crate) fn draw_shape(&self, shape: &GroupedShape<'_>, pen: &mut Pen<'_>) -> Result<bool> {
        pen.draw(&self.outline(shape.view, shape.shape, shape.detail)?, &shape.placement)
    }
}

/// A set of positions as the words of a [`LayerSet`].
pub(crate) fn layer_words(layers: usize, positions: impl Iterator<Item = usize>) -> Vec<u64> {
    let mut words = vec![0; layers.div_ceil(64)];
    for position in positions {
        words[position / 64] |= 1 << (position % 64);
    }
    words
}

struct Painter<'a> {
    scene: &'a SceneIndex,
    grid: &'a PixelGrid,
    /// The layers that are drawn.
    shown: Vec<u64>,
    /// By position of the layer: the lit pixels, and those of approximate shapes.
    inks: Vec<(Option<Mask>, Option<Mask>)>,
    opened: HashSet<Place>,
    most_places: usize,
    counts: Counts,
    budget: Budget,
    rest: Option<Boxes>,
}

impl Painter<'_> {
    /// Whether a group can be drawn as the pixels it touches. Each of them is then next to one that a shape of
    /// the group lights.
    fn is_fine(&self, bounds: &WideBox, repeat: Option<Repeat>) -> bool {
        let sides = [0, 1].map(|axis| bounds.max[axis].abs_diff(bounds.min[axis]));
        self.grid.is_small(sides) || repeat.is_some_and(|repeat| self.grid.is_small(repeat.element) && self.grid.is_small(repeat.pitch))
    }

    fn ink(&mut self, layer: usize) -> &mut Mask {
        self.inks[layer].0.get_or_insert_with(|| Mask::new(self.grid))
    }
}

impl Walker for Painter<'_> {
    fn group(&mut self, group: &Group<'_>) -> Result<Step> {
        if self.budget.is_spent() {
            return Ok(Step::Stop);
        }
        self.budget.spend_group(if group.repeat.is_some() { BLOCK_STEPS } else { 1 }, self.shown.len());
        if !group.layers.intersects(LayerSet::from_words(&self.shown)) {
            return Ok(Step::Past);
        }
        let Some(pixels) = self.grid.touched(&group.bounds) else {
            return Ok(Step::Past);
        };
        let shown = std::mem::take(&mut self.shown);
        let lit = group.layers.shared(LayerSet::from_words(&shown)).all(|layer| {
            let Some(ink) = &self.inks[layer].0 else { return false };
            let (lit, words) = ink.covers(&pixels);
            self.budget.spend_words(words);
            lit
        });
        let fine = !lit && self.is_fine(&group.bounds, group.repeat);
        if fine {
            for layer in group.layers.shared(LayerSet::from_words(&shown)) {
                let words = self.ink(layer).fill(&pixels);
                self.budget.spend_words(words);
            }
        }
        self.shown = shown;
        if fine {
            self.counts.merged = self.counts.merged.saturating_add(group.shapes);
            return Ok(Step::Past);
        }
        let known = !lit
            && group.place.is_some_and(|place| {
                if self.opened.len() >= self.most_places {
                    return self.opened.contains(&place);
                }
                let known = !self.opened.insert(place);
                self.budget.spend(if known { 0 } else { PLACE_STEPS });
                known
            });
        if lit || known {
            self.counts.covered = self.counts.covered.saturating_add(group.shapes);
            return Ok(Step::Past);
        }
        Ok(Step::Into)
    }

    fn shape(&mut self, shape: &GroupedShape<'_>) -> Result<Step> {
        if self.budget.is_spent() {
            return Ok(Step::Stop);
        }
        self.budget.spend(1);
        if !LayerSet::from_words(&self.shown).contains(shape.layer) {
            return Ok(Step::Past);
        }
        if matches!(shape.detail, Detail::Box | Detail::Anchor) {
            // The placed box is the shape.
            if let Some(pixels) = self.grid.covered(&shape.bounds) {
                let words = self.ink(shape.layer).fill(&pixels);
                self.budget.spend_words(words);
                self.counts.drawn = self.counts.drawn.saturating_add(1);
            }
            return Ok(Step::Past);
        }
        let Some(pixels) = self.grid.touched(&shape.bounds) else {
            return Ok(Step::Past);
        };
        if self.is_fine(&shape.bounds, None) {
            let words = self.ink(shape.layer).fill(&pixels);
            self.budget.spend_words(words);
            self.counts.merged = self.counts.merged.saturating_add(1);
            return Ok(Step::Past);
        }
        let approximate = shape.detail == Detail::Approximate;
        let grid = self.grid;
        let (ink, rough) = &mut self.inks[shape.layer];
        let ink = ink.get_or_insert_with(|| Mask::new(grid));
        let rough = approximate.then(|| rough.get_or_insert_with(|| Mask::new(grid)));
        let mut pen = Pen { grid, ink, rough, budget: &mut self.budget, lit: false };
        let finished = self.scene.draw_shape(shape, &mut pen)?;
        if pen.lit {
            self.counts.drawn = self.counts.drawn.saturating_add(1);
            self.counts.approximate = self.counts.approximate.saturating_add(approximate.into());
        }
        // A shape that was cut off ends the walk, which reports it as not visited.
        Ok(if finished { Step::Past } else { Step::Stop })
    }

    fn unvisited(&mut self, bounds: &WideBox, layers: LayerSet<'_>) -> Result<()> {
        if layers.intersects(LayerSet::from_words(&self.shown))
            && let Some(pixels) = self.grid.touched(bounds)
        {
            self.rest.get_or_insert_with(|| Boxes::new(self.grid)).add(&pixels);
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests;
