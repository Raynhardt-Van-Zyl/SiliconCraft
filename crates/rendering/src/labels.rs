//! The texts of a layout and where they fit on the canvas.

use std::collections::HashSet;

use siliconcraft_database::Geometry;
use siliconcraft_layout::{Detail, Group, GroupedShape, LayerSet, Place, Step, Walker, WideBox};

use crate::grid::PixelGrid;
use crate::raster::Budget;
use crate::scene::{SceneIndex, layer_words};
use crate::text::shorten;
use crate::{LayerId, LayerStyle, Refusal, Result};

/// The most texts for a canvas.
const MOST_LABELS: usize = 2_000;
const LABEL_STEPS: u64 = 1 << 18;
/// The most characters of a text on the canvas.
const LONGEST: usize = 64;

/// The text of a label whose anchor is on the canvas.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct SceneLabel {
    pub column: u32,
    pub row: u32,
    pub layer: LayerId,
    /// The first 64 characters, with an ellipsis if there are more.
    pub text: String,
}

/// The texts on a canvas, with those of the open layout itself first.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Labels {
    pub labels: Vec<SceneLabel>,
    /// Whether these are all.
    pub complete: bool,
}

impl SceneIndex {
    /// The labels on visible layers whose anchor is on the canvas, up to 2,000 of them. Equal texts of a layer in
    /// one pixel are listed once.
    pub fn labels(&self, grid: &PixelGrid, styles: &[LayerStyle]) -> Result<Labels> {
        self.labels_within(grid, styles, MOST_LABELS, LABEL_STEPS)
    }

    pub(crate) fn labels_within(&self, grid: &PixelGrid, styles: &[LayerStyle], most: usize, steps: u64) -> Result<Labels> {
        let visible = self.order(styles)?.into_iter().enumerate().filter(|&(_, place)| styles[place].visible).map(|(position, _)| position);
        let shown = layer_words(self.layers().len(), visible);
        let labels = Labels { labels: Vec::new(), complete: true };
        let mut reader =
            Reader { scene: self, grid, shown, opened: HashSet::new(), written: HashSet::new(), labels, most, budget: Budget::new(steps) };
        self.groups.walk(&grid.area(), &mut reader)?;
        Ok(reader.labels)
    }

    pub(crate) fn label_text(&self, shape: &GroupedShape<'_>) -> Result<&str> {
        match self.design.view(shape.view)?.shapes.get(&shape.shape).map(|shape| &shape.geometry) {
            Some(Geometry::Label { text, .. }) => Ok(text),
            _ => Err(Refusal::invalid("rendering::SceneIndex::labels", format!("{:?} is not a label", shape.shape))),
        }
    }
}

struct Reader<'a> {
    scene: &'a SceneIndex,
    grid: &'a PixelGrid,
    shown: Vec<u64>,
    opened: HashSet<Place>,
    written: HashSet<SceneLabel>,
    labels: Labels,
    most: usize,
    budget: Budget,
}

impl Walker for Reader<'_> {
    fn group(&mut self, group: &Group<'_>) -> Result<Step> {
        if self.budget.is_spent() {
            return Ok(Step::Stop);
        }
        self.budget.spend_group(1, self.shown.len());
        let wanted = group.labels && group.layers.intersects(LayerSet::from_words(&self.shown)) && self.grid.touched(&group.bounds).is_some();
        let again = wanted && group.place.is_some_and(|place| !self.opened.insert(place));
        Ok(if wanted && !again { Step::Into } else { Step::Past })
    }

    fn shape(&mut self, shape: &GroupedShape<'_>) -> Result<Step> {
        if self.budget.is_spent() {
            return Ok(Step::Stop);
        }
        self.budget.spend(1);
        if shape.detail != Detail::Anchor || !LayerSet::from_words(&self.shown).contains(shape.layer) {
            return Ok(Step::Past);
        }
        let Some(pixel) = self.grid.touched(&shape.bounds) else {
            return Ok(Step::Past);
        };
        let text = shorten(self.scene.label_text(shape)?, LONGEST);
        let label = SceneLabel { column: pixel.columns[0], row: pixel.rows[0], layer: self.scene.layers()[shape.layer], text };
        if self.written.contains(&label) {
            return Ok(Step::Past);
        }
        if self.labels.labels.len() == self.most {
            return Ok(Step::Stop);
        }
        self.written.insert(label.clone());
        self.labels.labels.push(label);
        Ok(Step::Past)
    }

    fn unvisited(&mut self, _: &WideBox, _: LayerSet<'_>) -> Result<()> {
        self.labels.complete = false;
        Ok(())
    }
}

/// Choose the texts to write, in order: each one whose box is on the canvas and overlaps none that was chosen
/// before. The box starts 4 pixels to the right of the anchor and ends 4 above it. `measure` gives the width and
/// height of a text in pixels. Returns the position of each label with the left and top of its box.
pub fn fit_labels(labels: &[SceneLabel], width: u32, height: u32, mut measure: impl FnMut(&str) -> [f32; 2]) -> Vec<(usize, [f32; 2])> {
    const GAP: f32 = 4.0;
    let mut chosen: Vec<(usize, [f32; 2])> = Vec::new();
    let mut boxes: Vec<[f32; 4]> = Vec::new();
    for (index, label) in labels.iter().enumerate() {
        let (left, bottom) = (label.column as f32 + GAP, label.row as f32 - GAP);
        // Most texts are cut off by a border before anything needs measuring.
        if bottom <= 0.0 || left >= width as f32 {
            continue;
        }
        let [wide, high] = measure(&label.text);
        let (right, top) = (left + wide, bottom - high);
        // Not a number is not inside.
        if !(top >= 0.0 && right <= width as f32 && bottom <= height as f32) {
            continue;
        }
        if boxes.iter().all(|&[l, t, r, b]| right <= l || r <= left || bottom <= t || b <= top) {
            boxes.push([left, top, right, bottom]);
            chosen.push((index, [left, top]));
        }
    }
    chosen
}

#[cfg(test)]
mod tests {
    use siliconcraft_database::{ArraySpec, Database, ViewKind};
    use siliconcraft_geometry::Transform;

    use super::*;
    use crate::project_styles;
    use crate::{Point, Rect};

    fn p(x: i64, y: i64) -> Point {
        Point { x, y }
    }

    fn label(x: i64, y: i64, text: &str) -> Geometry {
        Geometry::Label { at: p(x, y), text: text.into() }
    }

    #[test]
    fn texts_come_from_every_level_and_from_visible_layers_only() -> Result<()> {
        let mut design = Database::new()?;
        let library = design.create_library("lib")?;
        let leaf = design.create_cell(library, "leaf")?;
        let inner = design.add_view(leaf, ViewKind::Layout)?;
        design.insert_shape(inner, LayerId(1), label(2, 0, "inner"))?;
        design.insert_shape(inner, LayerId(2), label(3, 0, "hidden"))?;
        let top = design.create_cell(library, "top")?;
        let view = design.add_view(top, ViewKind::Layout)?;
        let array = |columns, pitch| ArraySpec { columns, rows: 1, column_pitch: p(pitch, 0), row_pitch: p(0, 0) };
        design.place_array_instance(view, leaf, "x", Transform::default(), array(2, 10))?;
        design.place_array_instance(view, leaf, "same", Transform { offset: p(0, -5), ..Transform::default() }, array(1_000_000, 0))?;
        design.insert_shape(view, LayerId(1), label(0, 5, &"\u{e9}".repeat(65)))?;
        design.insert_shape(view, LayerId(1), Geometry::Rect(Rect { min: p(-5, -8), max: p(20, 10) }))?;
        let scene = SceneIndex::build(&design, view)?;
        let mut styles = project_styles(None, &scene.layers().iter().copied().collect())?;
        styles[1].visible = false;
        let grid = PixelGrid::fit(scene.bounds().as_ref(), 60, 60)?;
        let labels = scene.labels(&grid, &styles)?;
        let texts: Vec<&str> = labels.labels.iter().map(|label| label.text.as_str()).collect();
        assert_eq!(texts, [&format!("{}\u{2026}", "\u{e9}".repeat(64)), "inner", "inner", "inner"]);
        assert!(labels.complete);
        for label in &labels.labels {
            assert!(scene.draw(&grid, &styles, u64::MAX)?.is_lit(label.layer, label.column, label.row));
        }
        assert_eq!(scene.labels_within(&grid, &styles, 2, u64::MAX)?, Labels { labels: labels.labels[..2].to_vec(), complete: false });
        assert!(scene.labels_within(&grid, &styles, 4, u64::MAX)?.complete);
        assert_eq!(scene.labels_within(&grid, &styles, 9, 0)?, Labels { labels: Vec::new(), complete: false });
        Ok(())
    }

    #[test]
    fn a_text_is_written_only_where_it_is_free() {
        let at = |column, row, text: &str| SceneLabel { column, row, layer: LayerId(1), text: text.into() };
        let labels = [
            at(10, 50, "first"),
            at(30, 50, "under it"),
            at(10, 40, "above"),
            at(70, 50, "off the right"),
            at(10, 13, "off the top"),
            at(10, 14, "just on"),
            at(46, 50, "beside"),
        ];
        // Every text is 32 x 10 pixels.
        let chosen = fit_labels(&labels, 100, 100, |_| [32.0, 10.0]);
        assert_eq!(chosen, [(0, [14.0, 36.0]), (2, [14.0, 26.0]), (5, [14.0, 0.0]), (6, [50.0, 36.0])]);
        assert_eq!(fit_labels(&labels, 100, 100, |_| [f32::NAN, 10.0]), []);
    }
}
