//! Everything that a layout viewer remembers and what each action changes, without a window
//! (DESIGN_SPEC.md §13).
//!
//! An interface sends the actions, shows [`Viewer::picture`] and writes the texts. The same model draws the
//! picture that is written to a file.

use std::collections::BTreeSet;

use siliconcraft_database::{CellId, ViewKind};
use siliconcraft_pdk::{GdsLayer, PdkLock, Technology};

use crate::facts::ShapeFacts;
use crate::grid::PixelGrid;
use crate::hits::{Hit, Hits};
use crate::labels::Labels;
use crate::mask::Mask;
use crate::paint::{Picture, Theme, paint};
use crate::scene::{Counts, FRAME_STEPS, Frame, SceneIndex};
use crate::styles::project_styles;
use crate::text::{LengthUnit, length_number, length_text, plain, quoted};
use crate::{Database, LayerId, LayerStyle, Rect, Refusal, Result, ViewId};

/// How far from the first click of a series a click still selects the next shape below.
const SAME_PLACE: u32 = 2;
/// How many cells without a layout are named.
const NAMED_CELLS: usize = 5;

/// A layout of the project.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LayoutEntry {
    pub view: ViewId,
    pub library: String,
    pub cell: String,
    /// Whether no other layout places it.
    pub top: bool,
}

/// A layer that the open layout uses.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LayerRow {
    pub style: LayerStyle,
    pub name: String,
    pub gds: Option<GdsLayer>,
    /// Whether the last picture has a pixel of it.
    pub on_screen: bool,
}

/// The selected shape.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Selection {
    pub hit: Hit,
    pub facts: ShapeFacts,
    /// Which of the shapes near the clicked point it is, from 1.
    pub position: usize,
    pub total: usize,
    /// Whether `total` is all of them.
    pub complete: bool,
}

/// A click and the shapes near it, for the clicks that follow at the same place.
#[derive(Debug, Clone)]
struct Series {
    column: u32,
    row: u32,
    hits: Hits,
}

/// The state of a layout viewer.
#[derive(Debug, Clone)]
pub struct Viewer {
    design: Database,
    technology: Option<Technology>,
    lock: Option<PdkLock>,
    layouts: Vec<LayoutEntry>,
    /// For every layer of the project, in drawing order.
    styles: Vec<LayerStyle>,
    index: Option<SceneIndex>,
    grid: PixelGrid,
    /// Whether the view is where [`Viewer::fit`] left it. A change of size then fits it again.
    fitted: bool,
    /// The layers of the open layout, the top one first.
    rows: Vec<LayerRow>,
    unit: LengthUnit,
    theme: Theme,
    selection: Option<Selection>,
    series: Option<Series>,
    /// Whether the last click found nothing because its search ended early.
    gave_up: bool,
    /// The pixels by which the drag in progress has moved the view.
    dragged: (i64, i64),
    /// The part of a wheel notch that has not zoomed yet.
    turned: f64,
    // What was drawn last, until something changes it.
    frame: Option<Frame>,
    picture: Option<Picture>,
    outlined: bool,
    labels: Option<Labels>,
    version: u64,
    painted: u64,
}

/// A whole number of pixels. Not a number counts as none.
fn whole(pixels: f64) -> i64 {
    // Conversion saturates, and then the difference of two still fits.
    (pixels.round() as i64).clamp(i64::MIN / 4, i64::MAX / 4)
}

/// A number with commas between the thousands.
fn grouped(number: u128) -> String {
    let digits = number.to_string();
    let mut text = String::new();
    for (index, digit) in digits.chars().enumerate() {
        if index > 0 && (digits.len() - index).is_multiple_of(3) {
            text.push(',');
        }
        text.push(digit);
    }
    text
}

/// A count that stops at `u64::MAX`.
fn counted(count: u64) -> String {
    if count == u64::MAX { format!("more than {}", grouped(u128::from(count) - 1)) } else { grouped(count.into()) }
}

fn shapes_are(count: u64) -> String {
    if count == 1 { "1 shape is".into() } else { format!("{} shapes are", counted(count)) }
}

impl Viewer {
    /// A viewer for a design, with nothing open. `lock` is the PDK that the project names, and `technology` a
    /// loaded one. The canvas has at least one pixel.
    pub fn new(design: Database, lock: Option<PdkLock>, technology: Option<Technology>, width: u32, height: u32) -> Result<Self> {
        let mut layouts = Vec::new();
        let mut placed: BTreeSet<CellId> = BTreeSet::new();
        let mut used: BTreeSet<LayerId> = BTreeSet::new();
        for library in design.libraries() {
            for &id in &library.cells {
                let Some(view) = design.find_view(id, ViewKind::Layout)? else { continue };
                let layout = design.view(view)?;
                placed.extend(layout.instances.values().map(|instance| instance.master));
                used.extend(layout.shapes.values().map(|shape| shape.layer));
                layouts.push((id, LayoutEntry { view, library: library.name.clone(), cell: design.cell(id)?.name.clone(), top: true }));
            }
        }
        let layouts = layouts.into_iter().map(|(cell, entry)| LayoutEntry { top: !placed.contains(&cell), ..entry }).collect();
        let styles = project_styles(technology.as_ref(), &used)?;
        Ok(Self {
            design,
            technology,
            lock,
            layouts,
            styles,
            index: None,
            grid: PixelGrid::fit(None, width, height)?,
            fitted: true,
            rows: Vec::new(),
            unit: LengthUnit::default(),
            theme: Theme::default(),
            selection: None,
            series: None,
            gave_up: false,
            dragged: (0, 0),
            turned: 0.0,
            frame: None,
            picture: None,
            outlined: true,
            labels: None,
            version: 0,
            painted: 0,
        })
    }

    /// Every layout of the project, by library and then in the order the cells were made.
    pub fn layouts(&self) -> &[LayoutEntry] {
        &self.layouts
    }

    /// The layout to open for the names that were given. Without any this is the first layout that no other
    /// one places and that has a shape in it or below it, or else the first layout. `None` if the project has no
    /// layout.
    ///
    /// A cell that several libraries have needs its library too. Names that fit no layout are refused.
    pub fn choose(&self, library: Option<&str>, cell: Option<&str>) -> Result<Option<ViewId>> {
        let named = |entry: &&LayoutEntry| library.is_none_or(|name| entry.library == name) && cell.is_none_or(|name| entry.cell == name);
        let found: Vec<&LayoutEntry> = self.layouts.iter().filter(named).collect();
        let refuse = |reason: String| Err(Refusal::invalid("rendering::Viewer::choose", reason));
        if let Some(library) = library
            && !self.design.libraries().any(|known| known.name == library)
        {
            return refuse(format!("there is no library {}", quoted(library)));
        }
        if let Some(cell) = cell {
            return match found[..] {
                [entry] => Ok(Some(entry.view)),
                [] => {
                    let place = library.map(|library| format!(" in library {}", quoted(library))).unwrap_or_default();
                    refuse(format!("there is no layout of a cell {}{place}", quoted(cell)))
                }
                [..] => {
                    let names: Vec<String> = found.iter().take(NAMED_CELLS).map(|entry| quoted(&entry.library)).collect();
                    let more = if found.len() > NAMED_CELLS { format!(" and {} more", found.len() - NAMED_CELLS) } else { String::new() };
                    refuse(format!("the libraries {}{more} each have a cell {}, so name the library too", names.join(", "), quoted(cell)))
                }
            };
        }
        if let (Some(library), true) = (library, found.is_empty()) {
            return refuse(format!("library {} has no layout", quoted(library)));
        }
        let full = self.first_with_shapes(found.iter().filter(|entry| entry.top).map(|entry| entry.view))?;
        Ok(full.or(found.first().map(|entry| entry.view)))
    }

    /// The first of some layouts that has a shape in it or below it. A layout is looked at once, however many of
    /// them place it.
    fn first_with_shapes(&self, views: impl Iterator<Item = ViewId>) -> Result<Option<ViewId>> {
        // None of these has a shape, or the search would have ended.
        let mut seen: BTreeSet<ViewId> = BTreeSet::new();
        for top in views {
            let mut waiting = vec![top];
            while let Some(view) = waiting.pop() {
                if !seen.insert(view) {
                    continue;
                }
                let layout = self.design.view(view)?;
                if !layout.shapes.is_empty() {
                    return Ok(Some(top));
                }
                let masters: BTreeSet<CellId> = layout.instances.values().map(|instance| instance.master).collect();
                for master in masters {
                    waiting.extend(self.design.find_view(master, ViewKind::Layout)?);
                }
            }
        }
        Ok(None)
    }

    /// Open a layout and show all of it. Layers that were hidden stay hidden. If it is refused, the layout that
    /// was open stays open.
    pub fn open(&mut self, view: ViewId) -> Result<()> {
        let index = SceneIndex::build(&self.design, view)?;
        let (width, height) = self.grid.size();
        let grid = PixelGrid::fit(index.bounds().as_ref(), width, height)?;
        let used = index.layers();
        let rows = self.styles.iter().rev().filter(|style| used.binary_search(&style.layer).is_ok());
        self.rows = rows.map(|style| self.row(style)).collect();
        self.index = Some(index);
        self.fitted = true;
        self.clear_selection();
        self.move_to(grid);
        self.redraw();
        Ok(())
    }

    fn row(&self, style: &LayerStyle) -> LayerRow {
        let number = style.layer.0;
        let known = self.technology.as_ref().map(|technology| technology.layers.iter().find(|layer| layer.id == style.layer));
        let (name, gds) = match known {
            Some(Some(layer)) => (layer.name.clone(), Some(layer.gds)),
            Some(None) => (format!("Layer {number} (not in the PDK)"), None),
            None => (format!("Layer {number}"), None),
        };
        LayerRow { style: style.clone(), name, gds, on_screen: false }
    }

    /// The open layout.
    pub fn view(&self) -> Option<ViewId> {
        self.index.as_ref().map(SceneIndex::view)
    }

    /// The library and the cell of the open layout.
    pub fn open_entry(&self) -> Option<&LayoutEntry> {
        let view = self.view()?;
        self.layouts.iter().find(|entry| entry.view == view)
    }

    pub fn grid(&self) -> &PixelGrid {
        &self.grid
    }

    /// Everything that is drawn has to be drawn again.
    fn redraw(&mut self) {
        self.version += 1;
        (self.frame, self.picture, self.labels, self.series) = (None, None, None, None);
        self.gave_up = false;
    }

    fn move_to(&mut self, grid: PixelGrid) {
        if self.grid != grid {
            self.grid = grid;
            self.redraw();
        }
    }

    /// Show an area in the way that [`Viewer::fit`] shows the layout.
    pub fn show_area(&mut self, area: &Rect) -> Result<()> {
        let (width, height) = self.grid.size();
        self.move_to(PixelGrid::fit(Some(area), width, height)?);
        self.fitted = false;
        Ok(())
    }

    /// Show the whole layout, hidden layers included.
    pub fn fit(&mut self) -> Result<()> {
        let (width, height) = self.grid.size();
        self.fit_to(width, height)
    }

    fn fit_to(&mut self, width: u32, height: u32) -> Result<()> {
        let bounds = self.index.as_ref().and_then(SceneIndex::bounds);
        self.move_to(PixelGrid::fit(bounds.as_ref(), width, height)?);
        self.fitted = true;
        Ok(())
    }

    /// Change the size of the canvas in pixels. The middle stays, or the layout is fitted again if it was
    /// fitted before. A canvas without pixels changes nothing, and one that is too large is refused.
    pub fn resize(&mut self, width: u32, height: u32) -> Result<()> {
        if width == 0 || height == 0 || self.grid.size() == (width, height) {
            return Ok(());
        }
        if self.fitted {
            return self.fit_to(width, height);
        }
        let mut grid = self.grid;
        grid.resize(width, height)?;
        self.move_to(grid);
        Ok(())
    }

    /// Move the drawing to the right and down.
    pub fn pan(&mut self, columns: i64, rows: i64) {
        let mut grid = self.grid;
        grid.pan(columns, rows);
        if grid != self.grid {
            self.fitted = false;
            self.move_to(grid);
        }
    }

    /// Move the drawing with a drag, by the pixels since the drag started. So the point under the pointer stays
    /// there, however the movement was cut into events.
    pub fn drag_to(&mut self, right: f64, down: f64) {
        let total = (whole(right), whole(down));
        self.pan(total.0 - self.dragged.0, total.1 - self.dragged.1);
        self.dragged = total;
    }

    pub fn drag_end(&mut self) {
        self.dragged = (0, 0);
    }

    /// Zoom in about a pixel by notches of a wheel, or out with a negative number. Parts of a notch add up.
    pub fn wheel(&mut self, column: i64, row: i64, notches: f64) {
        let turned = self.turned + notches;
        if !turned.is_finite() {
            return;
        }
        let steps = turned.trunc();
        self.turned = turned - steps;
        let mut grid = self.grid;
        grid.zoom_about(column, row, steps as i32);
        if grid != self.grid {
            self.fitted = false;
            self.move_to(grid);
        }
    }

    /// The layers of the open layout, the top one first.
    pub fn layers(&self) -> &[LayerRow] {
        &self.rows
    }

    pub fn set_visible(&mut self, layer: LayerId, visible: bool) {
        self.show_layers(visible, |style| style.layer == layer);
    }

    /// Show or hide every layer of the open layout.
    pub fn set_all_visible(&mut self, visible: bool) {
        let used: BTreeSet<LayerId> = self.rows.iter().map(|row| row.style.layer).collect();
        self.show_layers(visible, |style| used.contains(&style.layer));
    }

    fn show_layers(&mut self, visible: bool, wanted: impl Fn(&LayerStyle) -> bool) {
        let mut changed = false;
        for style in self.styles.iter_mut().chain(self.rows.iter_mut().map(|row| &mut row.style)) {
            if wanted(style) && style.visible != visible {
                style.visible = visible;
                changed = true;
            }
        }
        if changed {
            if self.selection.as_ref().is_some_and(|selection| self.styles.iter().any(|style| style.layer == selection.facts.layer && !style.visible))
            {
                self.clear_selection();
            }
            self.redraw();
        }
    }

    /// Select the topmost shape at a pixel, or at most 3 pixels from it. Another click at the same place
    /// selects the next one below, and after the last the first again. A click on nothing selects nothing.
    pub fn click(&mut self, column: u32, row: u32) -> Result<()> {
        let (width, height) = self.grid.size();
        let Some(index) = self.index.as_ref().filter(|_| column < width && row < height) else {
            return Ok(());
        };
        let near = |series: &Series| column.abs_diff(series.column) <= SAME_PLACE && row.abs_diff(series.row) <= SAME_PLACE;
        let next = self.selection.as_ref().map_or(0, |selection| selection.position);
        let (series, position) = match self.series.take().filter(near) {
            Some(series) => (series, next),
            None => (Series { column, row, hits: index.hits(&self.grid, &self.styles, column, row)? }, 0),
        };
        let total = series.hits.hits.len();
        let position = if position < total { position } else { 0 };
        let selection = match series.hits.hits.get(position) {
            Some(hit) => {
                let facts = index.facts(hit)?;
                Some(Selection { hit: hit.clone(), facts, position: position + 1, total, complete: series.hits.complete })
            }
            None => None,
        };
        self.clear_selection();
        self.gave_up = selection.is_none() && !series.hits.complete;
        self.selection = selection;
        self.version += 1;
        // An empty series would make the next click look again for nothing.
        self.series = (total > 0).then_some(series);
        self.picture = None;
        Ok(())
    }

    pub fn clear_selection(&mut self) {
        if self.selection.take().is_some() {
            self.version += 1;
            self.picture = None;
        }
        if std::mem::take(&mut self.gave_up) {
            self.version += 1;
        }
        self.series = None;
    }

    pub fn selection(&self) -> Option<&Selection> {
        self.selection.as_ref()
    }

    pub fn unit(&self) -> LengthUnit {
        self.unit
    }

    pub fn set_unit(&mut self, unit: LengthUnit) {
        self.version += 1;
        self.unit = unit;
    }

    pub fn theme(&self) -> Theme {
        self.theme
    }

    pub fn set_theme(&mut self, theme: Theme) {
        if self.theme != theme {
            self.version += 1;
            self.theme = theme;
            self.picture = None;
        }
    }

    /// The picture of the open layout, or `None` if nothing is open. It is drawn again only after a change.
    pub fn picture(&mut self) -> Result<Option<(&Frame, &Picture)>> {
        let Some(index) = &self.index else {
            return Ok(None);
        };
        let frame = match self.frame.take() {
            Some(frame) => frame,
            None => {
                let frame = index.draw(&self.grid, &self.styles, FRAME_STEPS)?;
                let inked: BTreeSet<LayerId> = frame.layers().collect();
                for row in &mut self.rows {
                    row.on_screen = inked.contains(&row.style.layer);
                }
                self.picture = None;
                frame
            }
        };
        let picture = match self.picture.take() {
            Some(picture) => picture,
            None => {
                let outline: Option<Result<Mask>> = self.selection.as_ref().map(|selection| index.silhouette(&selection.hit, &self.grid));
                self.outlined = !matches!(outline, Some(Err(_)));
                self.version += 1;
                self.painted += 1;
                paint(&frame, &self.styles, self.theme, outline.and_then(Result::ok).as_ref())?
            }
        };
        Ok(Some((self.frame.insert(frame), self.picture.insert(picture))))
    }

    /// The texts of the labels in view.
    pub fn labels(&mut self) -> Result<&Labels> {
        let labels = match (self.labels.take(), &self.index) {
            (Some(labels), _) => labels,
            (None, Some(index)) => {
                self.version += 1;
                index.labels(&self.grid, &self.styles)?
            }
            (None, None) => Labels { labels: Vec::new(), complete: true },
        };
        Ok(self.labels.insert(labels))
    }

    /// A number that changes whenever a text or the picture can have changed.
    pub fn version(&self) -> u64 {
        self.version
    }

    /// How many times [`Viewer::picture`] had to paint. The same number means the same picture.
    pub fn painted(&self) -> u64 {
        self.painted
    }

    /// The point in the middle of a pixel to the nearest nanometre, and the size of a pixel.
    pub fn pointer_text(&self, column: i64, row: i64) -> String {
        let point = match self.grid.point_at(column, row) {
            Some(point) => {
                let [x, y] = [point.x, point.y].map(|value| length_number(value.into(), self.unit));
                format!("x {x}, y {y} {}", self.unit.symbol())
            }
            None => "outside the coordinate range".into(),
        };
        format!("{point} (1 pixel = {})", self.pixel_text())
    }

    /// The size of a pixel in the chosen unit, rounded to a tenth of a picometre.
    pub fn pixel_text(&self) -> String {
        let nm = self.grid.nm_per_pixel();
        let number = match self.unit {
            LengthUnit::Nanometres => format!("{nm:.4}"),
            LengthUnit::Micrometres => format!("{:.7}", nm / 1000.0),
        };
        format!("{} {}", number.trim_end_matches('0').trim_end_matches('.'), self.unit.symbol())
    }

    /// What the picture does not show, or not exactly. Each sentence is there only when it applies. Names in
    /// them are escaped.
    pub fn sentences(&self) -> Vec<String> {
        let mut sentences = Vec::new();
        let Some(index) = &self.index else {
            return sentences;
        };
        if self.gave_up {
            sentences.push("The search at the clicked point ended before it found a shape. Zoom in or hide layers, and click again.".into());
        }
        if let Some(frame) = &self.frame {
            if !frame.is_finished() {
                sentences.push("Not complete: the striped part holds more than one picture can show. Zoom in or hide layers.".into());
            }
            if frame.layers_left_out > 0 {
                let layers = if frame.layers_left_out == 1 { "1 layer is".into() } else { format!("{} layers are", frame.layers_left_out) };
                sentences.push(format!("{layers} not drawn, because so many are visible. Hide some of them."));
            }
            let Counts { merged, approximate, .. } = frame.counts;
            if merged > 0 {
                // Groups count their shapes on hidden layers too.
                let bound = if merged == u64::MAX { "" } else { "up to " };
                sentences.push(format!("{bound}{} smaller than a pixel and drawn merged, at most one pixel off.", shapes_are(merged)));
            }
            if approximate > 0 {
                sentences.push(format!("{} drawn approximately, with dashed outlines.", shapes_are(approximate)));
            }
        }
        let left_out = index.left_out();
        if let Some((view, shape, reason)) = &left_out.first {
            let cell = self.cell_name(*view);
            sentences.push(format!("{} not drawn. The first is shape {} of cell {cell}: {reason}.", shapes_are(left_out.shapes), shape.0));
        }
        let missing = &left_out.cells_without_layout;
        if !missing.is_empty() {
            let named: Vec<String> = missing
                .iter()
                .take(NAMED_CELLS)
                .map(|(cell, places)| format!("{} ({})", self.design.cell(*cell).map(|cell| plain(&cell.name)).unwrap_or_default(), grouped(*places)))
                .collect();
            let more = if missing.len() > NAMED_CELLS { format!(" and {} more", missing.len() - NAMED_CELLS) } else { String::new() };
            sentences.push(format!("Placed cells without a layout: {}{more}.", named.join(", ")));
        }
        if index.beyond_range() {
            sentences.push("Part of this layout lies outside the coordinate range.".into());
        }
        let hidden = self.rows.iter().filter(|row| !row.style.visible).count();
        if hidden > 0 {
            sentences.push(if hidden == 1 { "1 layer is hidden.".into() } else { format!("{hidden} layers are hidden.") });
        }
        if self.labels.as_ref().is_some_and(|labels| !labels.complete) {
            sentences.push("Not all labels are written.".into());
        }
        if !self.outlined && self.selection.is_some() {
            sentences.push("The selected shape has too many edges to outline it here.".into());
        }
        for sentence in &mut sentences {
            if let Some(first) = sentence.get_mut(..1) {
                first.make_ascii_uppercase();
            }
        }
        sentences
    }

    fn cell_name(&self, view: ViewId) -> String {
        let cell = self.design.view(view).and_then(|view| self.design.cell(view.cell));
        cell.map(|cell| plain(&cell.name)).unwrap_or_default()
    }

    /// Whether the canvas is blank only because of where it is, so that [`Viewer::fit`] shows something else.
    pub fn is_elsewhere(&self) -> bool {
        let inside = self.index.as_ref().is_some_and(|index| index.bounds().is_some());
        let finished = self.frame.as_ref().is_some_and(|frame| frame.is_finished() && frame.layers_left_out == 0);
        inside && finished && self.rows.iter().any(|row| row.style.visible) && self.rows.iter().all(|row| !row.on_screen)
    }

    /// Why the canvas is blank, if it is.
    pub fn message(&self) -> Option<String> {
        if self.layouts.is_empty() {
            return Some("This project has no layout. Import one with siliconcraft-cli import-gds.".into());
        }
        let index = self.index.as_ref()?;
        if index.shapes() == 0 {
            let cell = self.cell_name(index.view());
            let none = index.left_out().shapes == 0;
            return Some(if none { format!("Cell {cell} has no shapes.") } else { format!("No shape of cell {cell} can be drawn.") });
        }
        if index.bounds().is_none() {
            return Some("All of this layout lies outside the coordinate range.".into());
        }
        if self.rows.iter().all(|row| !row.style.visible) {
            return Some("All layers of this cell are hidden.".into());
        }
        self.is_elsewhere().then(|| {
            let left_out = index.left_out();
            let drawable = if left_out.shapes == 0 && left_out.cells_without_layout.is_empty() { "" } else { " that can be drawn" };
            let visible = if self.rows.iter().all(|row| row.style.visible) { "" } else { " on the visible layers" };
            format!("Nothing{drawable}{visible} in this part of the cell.")
        })
    }

    /// Why the layers have no names, if they have none.
    pub fn pdk_note(&self) -> Option<String> {
        match (&self.technology, &self.lock) {
            (Some(_), _) => None,
            (None, Some(lock)) => Some(format!("Layers have no names. Start with --pdk <folder> of {} {}.", plain(&lock.name), plain(&lock.version))),
            (None, None) => Some("This project has no PDK, so layers have numbers only. siliconcraft-cli add-package adds one.".into()),
        }
    }

    /// Whether the last picture has everything of the open layout that is on visible layers in this view, except
    /// for what other sentences call merged or approximate. The writer of a picture reports this.
    pub fn shows_everything(&self) -> bool {
        let Some(index) = &self.index else { return false };
        let left_out = index.left_out();
        let complete = self.frame.as_ref().is_some_and(|frame| frame.is_finished() && frame.layers_left_out == 0);
        complete && left_out.shapes == 0 && left_out.cells_without_layout.is_empty() && !index.beyond_range()
    }

    /// A length in the chosen unit.
    pub fn length(&self, nm: i128) -> String {
        length_text(nm, self.unit)
    }
}

#[cfg(test)]
mod tests;
