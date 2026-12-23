//! The window: panels around a canvas. Everything it shows and changes is in [`Viewer`], so this file only
//! passes events on and writes the answers.

use eframe::egui::{
    self, Align2, CentralPanel, Color32, ColorImage, Event, EventFilter, FontId, Key, MouseWheelUnit, Panel, PointerButton, Pos2, RichText, Role,
    ScrollArea, Sense, TextureHandle, TextureOptions, Ui, Vec2, WidgetInfo, pos2, vec2,
};
use siliconcraft_geometry::PathEnd;
use siliconcraft_rendering::{
    LengthUnit, MAX_CANVAS_PIXELS, MAX_CANVAS_SIDE, Picture, Selection, ShapeKind, Theme, Viewer, fit_labels, length_number, shown_text, with_glyphs,
};

use crate::Result;

/// The largest side of a texture. Drivers that report more can still be slow with one.
const TILE: usize = 2048;
/// Points of scrolling that count as one notch of a wheel.
const POINTS_PER_NOTCH: f32 = 40.0;
const LABEL_SIZE: f32 = 12.0;

/// What a window shows.
pub struct App {
    viewer: Viewer,
    project: String,
    /// The picture on the graphics card, with where each part starts in pixels.
    tiles: Vec<(TextureHandle, [usize; 2])>,
    uploaded: Option<u64>,
    /// The labels that fit, by position in the list, for the picture and the scale they were chosen for.
    texts: Vec<(usize, [f32; 2])>,
    texts_for: Option<(u64, u32)>,
    pointer: Option<(i64, i64)>,
    drag_from: Option<Pos2>,
    /// Whether the canvas has more pixels than a picture can have.
    cut: bool,
    refusal: Option<String>,
}

/// Where the pixels of a canvas are in the window. They lie on the pixels of the screen at any scale.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct CanvasPixels {
    left: f32,
    top: f32,
    pub(crate) width: u32,
    pub(crate) height: u32,
    /// Whether the area has more pixels than a picture can have.
    pub(crate) cut: bool,
    /// Pixels in a point.
    scale: f32,
}

impl CanvasPixels {
    pub(crate) fn new(area: egui::Rect, scale: f32) -> Self {
        let round = |points: f32| (points * scale).round();
        let (left, top) = (round(area.min.x), round(area.min.y));
        // An 8K screen, 7680 x 4320, has more pixels than a picture may have.
        let across = (round(area.max.x) - left).max(0.0);
        let down = (round(area.max.y) - top).max(0.0);
        let width = across.min(MAX_CANVAS_SIDE as f32) as u32;
        let height = (down.min(MAX_CANVAS_SIDE as f32) as u32).min(MAX_CANVAS_PIXELS / width.max(1));
        Self { left, top, width, height, cut: across > width as f32 || down > height as f32, scale }
    }

    /// The pixel under a position in the window. It can be outside the canvas.
    pub(crate) fn pixel_at(&self, at: Pos2) -> (i64, i64) {
        ((at.x * self.scale - self.left).floor() as i64, (at.y * self.scale - self.top).floor() as i64)
    }

    /// The position in the window of the upper left corner of a pixel.
    pub(crate) fn corner(&self, column: f32, row: f32) -> Pos2 {
        pos2((self.left + column) / self.scale, (self.top + row) / self.scale)
    }
}

impl App {
    pub fn new(viewer: Viewer, project: String) -> Self {
        Self {
            viewer,
            project,
            tiles: Vec::new(),
            uploaded: None,
            texts: Vec::new(),
            texts_for: None,
            pointer: None,
            drag_from: None,
            cut: false,
            refusal: None,
        }
    }

    pub fn viewer(&self) -> &Viewer {
        &self.viewer
    }

    /// Do something that can be refused, and show the reason until the next time.
    fn attempt(&mut self, action: impl FnOnce(&mut Viewer) -> Result<()>) {
        self.refusal = action(&mut self.viewer).err().map(|refusal| refusal.to_string());
    }
}

impl eframe::App for App {
    fn ui(&mut self, ui: &mut Ui, _: &mut eframe::Frame) {
        show(ui, self);
    }
}

/// A sentence whose names are escaped already, for the font that is loaded.
fn sentence(ui: &Ui, text: &str) -> String {
    let font = egui::TextStyle::Body.resolve(ui.style());
    ui.ctx().fonts_mut(|fonts| with_glyphs(text, |character| fonts.has_glyph(&font, character)))
}

/// A name from the design, for the font that is loaded.
fn name(ui: &Ui, text: &str) -> String {
    let font = egui::TextStyle::Body.resolve(ui.style());
    ui.ctx().fonts_mut(|fonts| shown_text(text, |character| fonts.has_glyph(&font, character)))
}

/// Show the whole window. The app and its tests call the same function.
pub fn show(ui: &mut Ui, app: &mut App) {
    let theme = match app.viewer.theme() {
        Theme::Dark => egui::Theme::Dark,
        Theme::Light => egui::Theme::Light,
    };
    if ui.ctx().theme() != theme {
        ui.ctx().set_theme(theme);
        ui.set_style(ui.ctx().style_of(theme));
    }
    keys(ui, app);
    let before = (app.viewer.version(), app.pointer, app.cut, app.refusal.clone());
    Panel::top("title").show(ui, |ui| title(ui, app));
    // Its height is fixed, because what it says depends on the size of the canvas.
    let line = ui.text_style_height(&egui::TextStyle::Body) + ui.spacing().item_spacing.y;
    Panel::bottom("status").exact_size(4.0 * line + 8.0).show(ui, |ui| status(ui, app));
    Panel::left("lists").default_size(230.0).show(ui, |ui| lists(ui, app));
    Panel::right("selection").default_size(290.0).show(ui, |ui| selected(ui, app));
    CentralPanel::no_frame().show(ui, |ui| canvas(ui, app));
    // The panels were filled before the canvas changed what they say.
    if (app.viewer.version(), app.pointer, app.cut, app.refusal.clone()) != before {
        ui.ctx().request_repaint();
    }
}

fn keys(ui: &Ui, app: &mut App) {
    let focused = ui.ctx().memory(|memory| memory.focused());
    let canvas_has_arrows = focused.is_none_or(|id| id == canvas_id());
    let (width, height) = app.viewer.grid().size();
    let (across, down) = (i64::from(width.div_ceil(8)), i64::from(height.div_ceil(8)));
    let middle = (i64::from(width / 2), i64::from(height / 2));
    let (pressed, modified) = ui.input(|input| {
        let pressed = input.events.iter().filter_map(|event| match event {
            Event::Key { key, pressed: true, .. } => Some(*key),
            _ => None,
        });
        (pressed.collect::<Vec<Key>>(), input.modifiers.command || input.modifiers.alt)
    });
    for key in pressed.into_iter().filter(|_| !modified) {
        match key {
            Key::F => app.attempt(Viewer::fit),
            Key::Plus | Key::Equals => app.viewer.wheel(middle.0, middle.1, 1.0),
            Key::Minus => app.viewer.wheel(middle.0, middle.1, -1.0),
            Key::Escape => app.viewer.clear_selection(),
            // The view moves in the direction of the arrow, and the drawing the other way.
            Key::ArrowLeft if canvas_has_arrows => app.viewer.pan(across, 0),
            Key::ArrowRight if canvas_has_arrows => app.viewer.pan(-across, 0),
            Key::ArrowUp if canvas_has_arrows => app.viewer.pan(0, down),
            Key::ArrowDown if canvas_has_arrows => app.viewer.pan(0, -down),
            _ => {}
        }
    }
}

fn title(ui: &mut Ui, app: &mut App) {
    ui.horizontal(|ui| {
        let place = app.viewer.open_entry().map(|entry| format!("{} / {}", name(ui, &entry.library), name(ui, &entry.cell)));
        ui.strong(name(ui, &app.project));
        ui.add(egui::Label::new(place.unwrap_or_default()).truncate());
        ui.separator();
        if ui.button("Fit").on_hover_text("Show the whole layout (F)").clicked() {
            app.attempt(Viewer::fit);
        }
        ui.separator();
        for unit in [LengthUnit::Micrometres, LengthUnit::Nanometres] {
            if ui.selectable_label(app.viewer.unit() == unit, unit.symbol()).clicked() {
                app.viewer.set_unit(unit);
            }
        }
        ui.separator();
        for (theme, label) in [(Theme::Dark, "Dark"), (Theme::Light, "Light")] {
            if ui.selectable_label(app.viewer.theme() == theme, label).clicked() {
                app.viewer.set_theme(theme);
            }
        }
    });
}

fn status(ui: &mut Ui, app: &App) {
    let pointer = app.pointer.map_or_else(String::new, |(column, row)| app.viewer.pointer_text(column, row));
    ui.label(sentence(ui, &pointer));
    ScrollArea::vertical().auto_shrink(false).show(ui, |ui| {
        if let Some(refusal) = &app.refusal {
            ui.colored_label(ui.visuals().error_fg_color, sentence(ui, refusal));
        }
        if app.cut {
            ui.label("The window is larger than the largest picture. The drawing ends before the edge of the window.");
        }
        for text in app.viewer.sentences() {
            ui.label(sentence(ui, &text));
        }
    });
}

fn lists(ui: &mut Ui, app: &mut App) {
    ui.heading("Layouts");
    let half = ui.available_height() / 2.0;
    let row = ui.spacing().interact_size.y;
    let mut open = None;
    ScrollArea::vertical().id_salt("layouts").max_height(half).auto_shrink([false, true]).show_rows(
        ui,
        row,
        app.viewer.layouts().len(),
        |ui, rows| {
            for entry in &app.viewer.layouts()[rows] {
                let text = RichText::new(format!("{} / {}", name(ui, &entry.library), name(ui, &entry.cell)));
                let text = if entry.top { text.strong() } else { text };
                let button =
                    egui::Button::selectable(app.viewer.view() == Some(entry.view), text).truncate().min_size(vec2(ui.available_width(), row));
                if ui.add(button).on_hover_text(if entry.top { "No other layout places it" } else { "Placed in another layout" }).clicked() {
                    open = Some(entry.view);
                }
            }
        },
    );
    if let Some(view) = open {
        app.attempt(|viewer| viewer.open(view));
    }
    ui.separator();
    ui.horizontal(|ui| {
        ui.heading("Layers");
        for (visible, label) in [(true, "All"), (false, "None")] {
            if ui.small_button(label).clicked() {
                app.viewer.set_all_visible(visible);
            }
        }
    });
    if let Some(note) = app.viewer.pdk_note() {
        ui.weak(sentence(ui, &note));
    }
    let mut change = None;
    ScrollArea::vertical().id_salt("layers").auto_shrink([false, true]).show_rows(ui, row, app.viewer.layers().len(), |ui, rows| {
        for layer in &app.viewer.layers()[rows] {
            ui.horizontal(|ui| {
                let [red, green, blue, _] = layer.style.rgba;
                let [red, green, blue] = app.viewer.theme().shade([red, green, blue]);
                let (swatch, _) = ui.allocate_exact_size(Vec2::splat(row * 0.6), Sense::hover());
                ui.painter().rect_filled(swatch, 2.0, Color32::from_rgb(red, green, blue));
                let mut visible = layer.style.visible;
                let text = RichText::new(name(ui, &layer.name));
                let text = if layer.on_screen { text } else { text.weak() };
                let numbers = layer.gds.map(|gds| format!("GDSII layer {}, datatype {}. ", gds.layer, gds.datatype)).unwrap_or_default();
                let place = if layer.on_screen { "In this view" } else { "Not in this view" };
                if ui.checkbox(&mut visible, text).on_hover_text(numbers + place).changed() {
                    change = Some((layer.style.layer, visible));
                }
            });
        }
    });
    if let Some((layer, visible)) = change {
        app.viewer.set_visible(layer, visible);
    }
}

/// The lines of the panel for a selected shape, each with its title. Names are escaped for the font.
fn describe(ui: &Ui, viewer: &Viewer, selection: &Selection) -> Vec<(&'static str, String)> {
    let facts = &selection.facts;
    let unit = viewer.unit();
    let point = |[x, y]: [i128; 2]| format!("{}, {}", length_number(x, unit), length_number(y, unit));
    let layer = viewer.layers().iter().find(|row| row.style.layer == facts.layer).map(|row| row.name.as_str());
    let kind = match facts.kind {
        ShapeKind::Rectangle => "Rectangle",
        ShapeKind::Polygon => "Polygon",
        ShapeKind::Wire => "Wire",
        ShapeKind::Label => "Label",
    };
    let which = match (selection.total, selection.complete) {
        (1, true) => "the only one here".into(),
        (total, true) => format!("{} of {total} here. Click again for the next", selection.position),
        (total, false) => format!("{} of at least {total} here. Zoom in to choose", selection.position),
    };
    let mut lines = vec![("Shape", format!("{kind} {}, {which}", selection.hit.shape.0))];
    if let Some(text) = &facts.text {
        lines.push(("Text", name(ui, text)));
    }
    lines.push(("Layer", name(ui, layer.unwrap_or_default())));
    lines.push(("Cell", format!("{} / {}", name(ui, &facts.library), name(ui, &facts.cell))));
    lines.push(("Path", if facts.path.is_empty() { "in the open layout itself".into() } else { sentence(ui, &facts.path) }));
    let [min, max] = facts.bounds;
    if facts.kind == ShapeKind::Wire && facts.approximate.is_some() {
        // The box of the wire itself is not known exactly.
        lines.push(("Centreline from", point(min)));
        lines.push(("Centreline to", point(max)));
    } else {
        lines.push(("From", point(min)));
        lines.push(("To", point(max)));
        lines.push(("Size", point([max[0] - min[0], max[1] - min[1]])));
    }
    if let Some(width) = facts.width {
        lines.push(("Width", viewer.length(width.into())));
    }
    if let Some(end) = facts.end {
        let text = match end {
            PathEnd::Flush => "flush".into(),
            PathEnd::HalfWidth => "longer by half the width".into(),
            PathEnd::Round => "round".into(),
            PathEnd::Extended { begin, end } => format!("longer by {} and {}", viewer.length(begin.into()), viewer.length(end.into())),
        };
        lines.push(("Ends", text));
    }
    if let Some(reason) = facts.approximate {
        lines.push(("Outline", format!("approximate: {reason}")));
    }
    lines.push(("Stored net", facts.stored_net.as_ref().map_or_else(|| "none stored".into(), |net| name(ui, net))));
    let labels = match (&facts.labels_on_it, facts.labels_complete) {
        (None, _) => "not determined, because the outline is approximate".into(),
        (Some(labels), true) if labels.is_empty() => "none".into(),
        (Some(labels), false) if labels.is_empty() => "not determined, because too many are near it".into(),
        (Some(labels), complete) => {
            let more = if complete { "" } else { ", and perhaps more" };
            labels.iter().map(|label| name(ui, label)).collect::<Vec<_>>().join(", ") + more
        }
    };
    lines.push(("Labels of its layer on it", labels));
    lines
}

fn selected(ui: &mut Ui, app: &App) {
    ui.heading("Selected shape");
    let Some(selection) = app.viewer.selection() else {
        ui.weak("Click a shape to select it.");
        return;
    };
    ScrollArea::vertical().auto_shrink(false).show(ui, |ui| {
        for (title, text) in describe(ui, &app.viewer, selection) {
            ui.add(egui::Label::new(format!("{title}: {text}")).wrap());
        }
        ui.weak("Neither the stored net nor the labels come from extracting what is connected.");
        ui.separator();
        let facts = &selection.facts;
        ui.label(format!("Points in {}, and in the cell itself:", app.viewer.unit().symbol()));
        for (point, own) in facts.points.iter().zip(&facts.own_points) {
            let text = |x: i128, y: i128| format!("({}, {})", length_number(x, app.viewer.unit()), length_number(y, app.viewer.unit()));
            ui.add(egui::Label::new(format!("{}   {}", text(point[0], point[1]), text(own.x.into(), own.y.into()))).wrap());
        }
        if facts.points_left_out > 0 {
            ui.label(format!("and {} more", facts.points_left_out));
        }
    });
}

/// Why the canvas is blank, if it is, and the key that helps.
fn blank(viewer: &Viewer) -> Option<String> {
    let help = if viewer.is_elsewhere() { " Press F to see all of it." } else { "" };
    viewer.message().map(|message| message + help)
}

fn canvas_id() -> egui::Id {
    egui::Id::unique("canvas")
}

fn canvas(ui: &mut Ui, app: &mut App) {
    let pixels = CanvasPixels::new(ui.available_rect_before_wrap(), ui.ctx().pixels_per_point());
    app.cut = pixels.cut;
    app.attempt_quietly(|viewer| viewer.resize(pixels.width, pixels.height));
    let response = ui.interact(ui.available_rect_before_wrap(), canvas_id(), Sense::click_and_drag());
    events(ui, app, &response, pixels);
    draw(ui, app, pixels);
    let label = {
        let place = app.viewer.open_entry().map(|entry| format!("Layout {} / {}.", name(ui, &entry.library), name(ui, &entry.cell)));
        let sentences = app.viewer.sentences().into_iter().map(|text| sentence(ui, &text));
        place.into_iter().chain(blank(&app.viewer).map(|text| sentence(ui, &text))).chain(sentences).collect::<Vec<_>>().join(" ")
    };
    response.widget_info(|| WidgetInfo::labeled(Role::Canvas, true, &label));
}

impl App {
    /// Do something that is only refused for a reason worth showing, and leave an earlier reason in place.
    fn attempt_quietly(&mut self, action: impl FnOnce(&mut Viewer) -> Result<()>) {
        if let Err(refusal) = action(&mut self.viewer) {
            self.refusal = Some(refusal.to_string());
        }
    }
}

fn events(ui: &Ui, app: &mut App, response: &egui::Response, pixels: CanvasPixels) {
    let arrows = EventFilter { horizontal_arrows: true, vertical_arrows: true, escape: true, tab: false };
    if response.has_focus() {
        ui.ctx().memory_mut(|memory| memory.set_focus_lock_filter(canvas_id(), arrows));
    }
    if response.drag_started_by(PointerButton::Primary) {
        app.drag_from = ui.input(|input| input.pointer.press_origin());
    }
    let latest = ui.input(|input| input.pointer.interact_pos());
    if let (Some(from), Some(to)) = (app.drag_from, latest)
        && (response.dragged() || response.drag_stopped())
    {
        let moved = (to - from) * pixels.scale;
        app.viewer.drag_to(moved.x.into(), moved.y.into());
    }
    if app.drag_from.is_some() && !response.dragged() {
        app.viewer.drag_end();
        app.drag_from = None;
    }
    let inside = |(column, row): (i64, i64)| Some((u32::try_from(column).ok()?, u32::try_from(row).ok()?));
    if response.clicked()
        && let Some((column, row)) = response.interact_pointer_pos().and_then(|at| inside(pixels.pixel_at(at)))
    {
        response.request_focus();
        app.attempt(|viewer| viewer.click(column, row));
    }
    let hover = response.hover_pos();
    if let Some(at) = hover {
        let notches: f32 = ui.input(|input| {
            input
                .events
                .iter()
                .map(|event| match event {
                    Event::MouseWheel { unit: MouseWheelUnit::Point, delta, .. } => delta.y / POINTS_PER_NOTCH,
                    Event::MouseWheel { delta, .. } => delta.y,
                    // Two fingers that move apart. A notch zooms by the fourth root of two.
                    Event::Zoom(factor) => 4.0 * factor.log2(),
                    _ => 0.0,
                })
                .sum()
        });
        if notches != 0.0 {
            let (column, row) = pixels.pixel_at(at);
            app.viewer.wheel(column, row, notches.into());
        }
    }
    app.pointer = hover.map(|at| pixels.pixel_at(at));
}

fn draw(ui: &Ui, app: &mut App, pixels: CanvasPixels) {
    let painter = ui.painter_at(ui.max_rect());
    let [red, green, blue] = app.viewer.theme().canvas();
    painter.rect_filled(ui.max_rect(), 0.0, Color32::from_rgb(red, green, blue));
    let strong = match app.viewer.theme() {
        Theme::Dark => Color32::WHITE,
        Theme::Light => Color32::BLACK,
    };
    if let Err(refusal) = app.viewer.picture() {
        app.refusal = Some(refusal.to_string());
    }
    let painted = app.viewer.painted();
    if app.uploaded != Some(painted)
        && let Ok(Some((_, picture))) = app.viewer.picture()
    {
        upload(ui, &mut app.tiles, picture);
        app.uploaded = Some(painted);
    }
    let whole = egui::Rect::from_min_max(Pos2::ZERO, pos2(1.0, 1.0));
    for (texture, [column, row]) in &app.tiles {
        let [width, height] = texture.resolution();
        let from = pixels.corner(*column as f32, *row as f32);
        let to = pixels.corner((column + width) as f32, (row + height) as f32);
        painter.image(texture.id(), egui::Rect::from_min_max(from, to), whole, Color32::WHITE);
    }
    if let Some(message) = blank(&app.viewer) {
        let font = FontId::proportional(16.0);
        painter.text(ui.max_rect().center(), Align2::CENTER_CENTER, sentence(ui, &message), font, strong);
    }
    labels(ui, app, pixels, &painter, strong);
}

fn labels(ui: &Ui, app: &mut App, pixels: CanvasPixels, painter: &egui::Painter, colour: Color32) {
    let key = (app.viewer.painted(), pixels.scale.to_bits());
    let (width, height) = app.viewer.grid().size();
    let labels = match app.viewer.labels() {
        Ok(labels) => labels,
        Err(refusal) => {
            app.refusal = Some(refusal.to_string());
            return;
        }
    };
    let font = FontId::proportional(LABEL_SIZE);
    if app.texts_for != Some(key) {
        app.texts = fit_labels(&labels.labels, width, height, |text| {
            let size = painter.layout_no_wrap(name(ui, text), font.clone(), colour).size() * pixels.scale;
            [size.x, size.y]
        });
        app.texts_for = Some(key);
    }
    for &(index, [left, top]) in &app.texts {
        if let Some(label) = labels.labels.get(index) {
            painter.text(pixels.corner(left, top), Align2::LEFT_TOP, name(ui, &label.text), font.clone(), colour);
        }
    }
}

/// Put a picture on the graphics card, in tiles that every driver takes.
fn upload(ui: &Ui, tiles: &mut Vec<(TextureHandle, [usize; 2])>, picture: &Picture) {
    let side = ui.input(|input| input.max_texture_side).clamp(1, TILE);
    let (width, height) = (picture.width as usize, picture.height as usize);
    let options = TextureOptions::NEAREST;
    let corners = (0..height).step_by(side).flat_map(|row| (0..width).step_by(side).map(move |column| [column, row]));
    let mut old = std::mem::take(tiles).into_iter();
    for [column, row] in corners {
        let (tile_width, tile_height) = (side.min(width - column), side.min(height - row));
        let mut rgb = Vec::with_capacity(3 * tile_width * tile_height);
        for line in row..row + tile_height {
            let start = 3 * (line * width + column);
            rgb.extend_from_slice(&picture.rgb[start..start + 3 * tile_width]);
        }
        let image = ColorImage::from_rgb([tile_width, tile_height], &rgb);
        let texture = match old.next() {
            Some((mut texture, _)) => {
                texture.set(image, options);
                texture
            }
            None => ui.ctx().load_texture("layout", image, options),
        };
        tiles.push((texture, [column, row]));
    }
}

#[cfg(test)]
mod tests;
