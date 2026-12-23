use eframe::egui::{FontData, FontDefinitions, FontFamily, Modifiers};
use egui_kittest::Harness;
use egui_kittest::kittest::{NodeT, Queryable};
use proptest::prelude::*;
use siliconcraft_database::{ArraySpec, CellId, Database, Geometry, ShapeId, ViewId, ViewKind};
use siliconcraft_geometry::{Point, Rect, Rotation, Transform};
use siliconcraft_pdk::{LayerId, PdkLock};

use super::*;
use crate::test_font;

type Window<'a> = Harness<'a, App>;

fn fonts() -> FontDefinitions {
    let mut fonts = FontDefinitions::empty();
    fonts.font_data.insert("boxes".into(), FontData::from_owned(test_font::complete()).into());
    for family in [FontFamily::Proportional, FontFamily::Monospace] {
        fonts.families.insert(family, vec!["boxes".into()]);
    }
    fonts
}

fn rect(x0: i64, y0: i64, x1: i64, y1: i64) -> Geometry {
    Geometry::Rect(Rect { min: Point { x: x0, y: y0 }, max: Point { x: x1, y: y1 } })
}

fn cell(design: &mut Database, library: siliconcraft_database::LibraryId, name: &str, shapes: &[(u32, Geometry)]) -> Result<(CellId, ViewId)> {
    let cell = design.create_cell(library, name)?;
    let view = design.add_view(cell, ViewKind::Layout)?;
    for (layer, geometry) in shapes {
        design.insert_shape(view, LayerId(*layer), geometry.clone())?;
    }
    Ok((cell, view))
}

fn at(x: i64, y: i64) -> Transform {
    Transform { rotation: Rotation::R0, mirror_x: false, offset: Point { x, y } }
}

/// Two copies of a cell with one shape, over a shape of the top cell on another layer.
fn design() -> Result<Database> {
    let mut design = Database::new()?;
    let library = design.create_library("lib")?;
    let (pad, _) = cell(&mut design, library, "pad", &[(2, rect(0, 0, 200, 100))])?;
    let (_, top) = cell(&mut design, library, "top", &[(1, rect(0, 0, 1000, 500))])?;
    design.place_array_instance(
        top,
        pad,
        "X1",
        at(100, 100),
        ArraySpec { columns: 2, rows: 1, column_pitch: Point { x: 400, y: 0 }, row_pitch: Point { x: 0, y: 0 } },
    )?;
    cell(&mut design, library, "blank", &[])?;
    Ok(design)
}

fn window(design: Database, scale: f32) -> Result<Window<'static>> {
    let lock = PdkLock { name: "kit".into(), version: "1.2".into(), sha256: String::new() };
    let mut viewer = Viewer::new(design, Some(lock), None, 1024, 768)?;
    if let Some(view) = viewer.choose(None, None)? {
        viewer.open(view)?;
    }
    let mut window = Harness::builder()
        .with_size([1000.0, 640.0])
        .with_pixels_per_point(scale)
        .with_context_setup(|context| context.set_fonts(fonts()))
        .build_ui_state(show, App::new(viewer, "Chip".into()));
    window.run();
    Ok(window)
}

fn canvas_of(window: &Window<'_>) -> CanvasPixels {
    CanvasPixels::new(window.get_by_role(Role::Canvas).rect(), window.ctx.pixels_per_point())
}

/// The position in the window of the middle of a pixel of the canvas.
fn middle(canvas: CanvasPixels, (column, row): (u32, u32)) -> Pos2 {
    canvas.corner(column as f32 + 0.5, row as f32 + 0.5)
}

/// A pixel that shows a point of the layout.
fn pixel_of(window: &Window<'_>, x: i64, y: i64) -> (u32, u32) {
    let grid = window.state().viewer.grid();
    let (width, height) = grid.size();
    let near = |at: i64, wanted: i64| at.abs_diff(wanted);
    let column = (0..width).min_by_key(|&column| grid.point_at(column.into(), 0).map_or(u64::MAX, |point| near(point.x, x)));
    let row = (0..height).min_by_key(|&row| grid.point_at(0, row.into()).map_or(u64::MAX, |point| near(point.y, y)));
    (column.unwrap_or_default(), row.unwrap_or_default())
}

fn press(window: &Window<'_>, at: Pos2) {
    window.hover_at(at);
    window.drag_at(at);
    window.event(egui::Event::PointerButton { pos: at, button: PointerButton::Primary, pressed: false, modifiers: Modifiers::NONE });
}

fn click(window: &mut Window<'_>, x: i64, y: i64) {
    let at = middle(canvas_of(window), pixel_of(window, x, y));
    press(window, at);
    window.run();
}

fn selected_shape(window: &Window<'_>) -> Option<(ShapeId, String)> {
    window.state().viewer.selection().map(|selection| (selection.hit.shape, selection.facts.path.clone()))
}

fn canvas_text(window: &Window<'_>) -> String {
    window.get_by_role(Role::Canvas).accesskit_node().label().unwrap_or_default()
}

#[test]
fn layers_are_hidden_and_shown_by_name() -> Result<()> {
    let mut window = window(design()?, 1.0)?;
    let names: Vec<String> = window.state().viewer.layers().iter().map(|row| row.name.clone()).collect();
    assert_eq!(names.len(), 2);
    let visible = |window: &Window<'_>| window.state().viewer.layers().iter().map(|row| row.style.visible).collect::<Vec<_>>();
    window.get_by_role_and_label(Role::CheckBox, &names[0]).click();
    window.run();
    assert_eq!(visible(&window), [false, true]);
    assert!(canvas_text(&window).contains("1 layer is hidden."), "{}", canvas_text(&window));
    window.get_by_label("1 layer is hidden.");
    window.get_by_label("None").click();
    window.run();
    assert_eq!(visible(&window), [false, false]);
    assert!(canvas_text(&window).contains("All layers of this cell are hidden."));
    window.get_by_label("All").click();
    window.run();
    assert_eq!(visible(&window), [true, true]);
    assert!(!canvas_text(&window).contains("hidden"));
    Ok(())
}

#[test]
fn another_layout_opens_from_the_list() -> Result<()> {
    let mut window = window(design()?, 1.0)?;
    assert!(canvas_text(&window).starts_with("Layout lib / top."), "{}", canvas_text(&window));
    window.get_by_role_and_label(Role::Button, "lib / pad").click();
    window.run();
    assert_eq!(window.state().viewer.open_entry().map(|entry| entry.cell.as_str()), Some("pad"));
    assert!(canvas_text(&window).starts_with("Layout lib / pad."));
    window.get_by_role_and_label(Role::Button, "lib / blank").click();
    window.run();
    assert!(canvas_text(&window).contains("Cell blank has no shapes."));
    window.get_by_label("Layers have no names. Start with --pdk <folder> of kit 1.2.");
    Ok(())
}

#[test]
fn a_project_without_a_layout_says_so() -> Result<()> {
    let mut window = window(Database::new()?, 1.0)?;
    assert!(canvas_text(&window).contains("This project has no layout."));
    click(&mut window, 0, 0);
    window.key_press(Key::F);
    window.key_press(Key::ArrowLeft);
    window.run();
    assert_eq!(window.state().refusal, None);
    Ok(())
}

#[test]
fn keys_move_zoom_fit_and_clear() -> Result<()> {
    let mut window = window(design()?, 1.0)?;
    let fitted = *window.state().viewer.grid();
    let (width, height) = fitted.size();
    let moved = |columns: i64, rows: i64| {
        let mut grid = fitted;
        grid.pan(columns, rows);
        grid
    };
    let (across, down) = (i64::from(width.div_ceil(8)), i64::from(height.div_ceil(8)));
    for (key, expected) in
        [(Key::ArrowLeft, moved(across, 0)), (Key::ArrowRight, moved(-across, 0)), (Key::ArrowUp, moved(0, down)), (Key::ArrowDown, moved(0, -down))]
    {
        window.key_press(key);
        window.run();
        assert_eq!(*window.state().viewer.grid(), expected, "{key:?}");
        window.key_press(Key::F);
        window.run();
        assert_eq!(*window.state().viewer.grid(), fitted);
    }
    let size = fitted.nm_per_pixel();
    window.key_press(Key::Plus);
    window.run();
    assert!(window.state().viewer.grid().nm_per_pixel() < size);
    window.key_press(Key::Minus);
    window.key_press(Key::Minus);
    window.run();
    assert!(window.state().viewer.grid().nm_per_pixel() > size);
    window.get_by_label("Fit").click();
    window.run();
    assert_eq!(*window.state().viewer.grid(), fitted);
    window.key_press(Key::ArrowUp);
    window.key_press_modifiers(Modifiers::COMMAND, Key::F);
    window.run();
    assert_eq!(*window.state().viewer.grid(), moved(0, down), "a shortcut with Ctrl is not one of the canvas");
    window.key_press(Key::F);
    window.run();

    click(&mut window, 50, 50);
    assert!(window.state().viewer.selection().is_some());
    // The canvas has the focus now, and keeps the arrow keys and Esc for itself.
    window.key_press(Key::ArrowLeft);
    window.run();
    assert_eq!(*window.state().viewer.grid(), moved(across, 0));
    window.key_press(Key::Escape);
    window.run();
    assert!(window.state().viewer.selection().is_none());
    Ok(())
}

#[test]
fn a_view_beside_the_layout_names_the_key_that_helps() -> Result<()> {
    let mut window = window(design()?, 1.0)?;
    let note = "Nothing in this part of the cell. Press F to see all of it.";
    assert!(!canvas_text(&window).contains("Press F"));
    for _ in 0..10 {
        window.key_press(Key::ArrowRight);
    }
    window.run();
    assert!(canvas_text(&window).contains(note), "{}", canvas_text(&window));
    window.key_press(Key::F);
    window.run();
    assert!(!canvas_text(&window).contains("Press F"));

    let mut empty = Database::new()?;
    let library = empty.create_library("lib")?;
    cell(&mut empty, library, "bare", &[])?;
    let text = canvas_text(&self::window(empty, 1.0)?);
    assert!(text.contains("Cell bare has no shapes.") && !text.contains("Press F"), "{text}");
    Ok(())
}

#[test]
fn a_drag_moves_the_drawing_with_the_pointer_and_selects_nothing() -> Result<()> {
    for scale in [1.0, 1.25, 2.0] {
        let mut window = window(design()?, scale)?;
        let canvas = canvas_of(&window);
        let before = *window.state().viewer.grid();
        let from = middle(canvas, (100, 100));
        window.hover_at(from);
        window.drag_at(from);
        for pixels in [3.0, 20.0, 57.0] {
            window.hover_at(from + vec2(pixels, -pixels / 3.0) / scale);
        }
        window.event(egui::Event::PointerButton {
            pos: from + vec2(57.0, -19.0) / scale,
            button: PointerButton::Primary,
            pressed: false,
            modifiers: Modifiers::NONE,
        });
        window.run();
        let mut expected = before;
        expected.pan(57, -19);
        assert_eq!(*window.state().viewer.grid(), expected, "{scale}");
        assert!(window.state().viewer.selection().is_none());
        // The next drag starts from where it is.
        window.drag_at(from);
        window.hover_at(from + vec2(-30.0, 0.0) / scale);
        window.drop_at(from + vec2(-30.0, 0.0) / scale);
        window.run();
        expected.pan(-30, 0);
        assert_eq!(*window.state().viewer.grid(), expected, "{scale}");
    }
    Ok(())
}

#[test]
fn the_wheel_zooms_about_the_pointer() -> Result<()> {
    let mut window = window(design()?, 1.25)?;
    let canvas = canvas_of(&window);
    let before = *window.state().viewer.grid();
    window.hover_at(middle(canvas, (321, 123)));
    let wheel = |unit, y| egui::Event::MouseWheel {
        unit,
        delta: vec2(0.0, y),
        phase: egui::TouchPhase::Move,
        source: egui::MouseWheelSource::Unknown,
        modifiers: Modifiers::NONE,
    };
    window.event(wheel(MouseWheelUnit::Line, 3.0));
    window.run();
    let mut expected = before;
    expected.zoom_about(321, 123, 3);
    assert_eq!(*window.state().viewer.grid(), expected);
    // A touchpad sends points. Parts of a notch add up.
    for _ in 0..4 {
        window.event(wheel(MouseWheelUnit::Point, -POINTS_PER_NOTCH / 2.0));
    }
    window.run();
    expected.zoom_about(321, 123, -2);
    assert_eq!(*window.state().viewer.grid(), expected);
    // Two octaves of a pinch are eight notches.
    window.event(egui::Event::Zoom(4.0));
    window.run();
    expected.zoom_about(321, 123, 8);
    assert_eq!(*window.state().viewer.grid(), expected);
    // Over a list the wheel is not for the canvas.
    window.hover_at(pos2(20.0, 200.0));
    window.event(wheel(MouseWheelUnit::Line, 3.0));
    window.run();
    assert_eq!(*window.state().viewer.grid(), expected);
    Ok(())
}

#[test]
fn a_click_selects_the_top_shape_and_the_next_click_the_one_below() -> Result<()> {
    let mut window = window(design()?, 1.0)?;
    window.get_by_label("Click a shape to select it.");
    click(&mut window, 600, 150);
    assert_eq!(selected_shape(&window).map(|(_, path)| path), Some("X1[1,0]".into()));
    let line = |window: &Window<'_>, start: &str| {
        let found = window.get_by(|node| node.role() == Role::Label && node.value().is_some_and(|text| text.starts_with(start)));
        found.value().unwrap_or_default()
    };
    assert!(line(&window, "Shape: ").contains(", 1 of 2 here."), "{}", line(&window, "Shape: "));
    assert_eq!(line(&window, "Path: "), "Path: X1[1,0]");
    assert_eq!(line(&window, "Cell: "), "Cell: lib / pad");
    assert_eq!(line(&window, "From: "), "From: 0.500, 0.100");
    assert_eq!(line(&window, "To: "), "To: 0.700, 0.200");
    assert_eq!(line(&window, "Size: "), "Size: 0.200, 0.100");
    assert_eq!(line(&window, "Stored net: "), "Stored net: none stored");
    assert_eq!(line(&window, "Labels of its layer on it: "), "Labels of its layer on it: none");
    assert_eq!(line(&window, "(0.500, 0.100)"), "(0.500, 0.100)   (0.000, 0.000)");
    window.get_by_label("nm").click();
    window.run();
    assert_eq!(line(&window, "From: "), "From: 500, 100");

    click(&mut window, 600, 150);
    assert_eq!(line(&window, "Path: "), "Path: in the open layout itself");
    assert!(line(&window, "Shape: ").contains(", 2 of 2 here."));
    click(&mut window, 600, 150);
    assert_eq!(line(&window, "Path: "), "Path: X1[1,0]");
    window.key_press(Key::Escape);
    window.run();
    window.get_by_label("Click a shape to select it.");
    Ok(())
}

#[test]
fn the_box_of_an_approximate_wire_is_named_as_that_of_its_centreline() -> Result<()> {
    let mut design = Database::new()?;
    let library = design.create_library("lib")?;
    let points = vec![Point { x: 0, y: 0 }, Point { x: 1000, y: 0 }];
    let wire = Geometry::Path(siliconcraft_geometry::Path { points, width: 201, end: PathEnd::Flush });
    let text = Geometry::Label { at: Point { x: 500, y: 0 }, text: "A".into() };
    cell(&mut design, library, "odd", &[(1, wire), (2, text)])?;
    let mut window = window(design, 1.0)?;
    window.get_by_label("nm").click();
    window.run();
    click(&mut window, 250, 0);
    // Its own box is 201 high.
    window.get_by_label("Centreline from: 0, 0");
    window.get_by_label("Centreline to: 1000, 0");
    assert!(window.query_by(|node| node.value().is_some_and(|text| text.starts_with("Size: "))).is_none());
    window.get_by_label("Labels of its layer on it: not determined, because the outline is approximate");
    Ok(())
}

#[test]
fn a_window_larger_than_a_picture_says_where_the_drawing_ends() -> Result<()> {
    let note = "The window is larger than the largest picture. The drawing ends before the edge of the window.";
    let mut window = window(design()?, 1.0)?;
    assert!(window.query_by_label(note).is_none());
    window.set_size(vec2(9_000.0, 300.0));
    window.run();
    assert_eq!(window.state().viewer.grid().size().0, MAX_CANVAS_SIDE);
    window.get_by_label(note);
    window.set_size(vec2(1_000.0, 640.0));
    window.run();
    assert!(window.query_by_label(note).is_none());
    Ok(())
}

#[test]
fn a_click_hits_the_shape_that_is_painted_there_at_every_scale() -> Result<()> {
    for scale in [1.0, 1.25, 1.5, 2.0] {
        let mut design = Database::new()?;
        let library = design.create_library("lib")?;
        cell(&mut design, library, "far", &[(1, rect(0, 0, 7, 5)), (1, rect(993, 694, 1000, 700))])?;
        let mut window = window(design, scale)?;
        let canvas = canvas_of(&window);
        assert_eq!(window.state().viewer.grid().size(), (canvas.width, canvas.height));
        let ground = Theme::Dark.canvas();
        let Some((_, picture)) = window.state_mut().viewer.picture()? else { return Err(crate::Refusal::overflow("no picture")) };
        // The painted pixels of the first shape are in the lower left quarter.
        let (width, height) = (picture.width, picture.height);
        let painted: Vec<(u32, u32)> = (height / 2..height)
            .flat_map(|row| (0..width / 2).map(move |column| (column, row)))
            .filter(|&(column, row)| {
                let start = 3 * (row as usize * width as usize + column as usize);
                picture.rgb[start..start + 3] != ground
            })
            .collect();
        let (Some(&first), Some(&last)) = (painted.iter().min(), painted.iter().max()) else { return Err(crate::Refusal::overflow("no pixels")) };
        // A click takes the nearest shape up to three pixels away.
        for (pixel, distance) in [
            (first, Some(0)),
            (last, Some(0)),
            ((first.0 - 1, first.1), Some(1)),
            ((first.0, first.1 - 2), Some(2)),
            ((last.0 + 3, last.1), Some(3)),
            ((last.0, last.1 + 1), Some(1)),
            ((last.0 + 4, last.1), None),
            ((first.0, first.1 - 4), None),
        ] {
            window.key_press(Key::Escape);
            press(&window, middle(canvas, pixel));
            window.run();
            let selected = window.state().viewer.selection().map(|selection| selection.hit.distance);
            assert_eq!(selected, distance, "{scale}: {pixel:?} of {first:?} to {last:?}");
        }
    }
    Ok(())
}

#[test]
fn the_theme_changes_the_canvas_and_the_panels() -> Result<()> {
    let mut window = window(design()?, 1.0)?;
    assert_eq!(window.ctx.theme(), egui::Theme::Dark);
    let dark = window.state().viewer.painted();
    window.get_by_label("Light").click();
    window.run();
    assert_eq!((window.state().viewer.theme(), window.ctx.theme()), (Theme::Light, egui::Theme::Light));
    assert!(window.state().viewer.painted() > dark);
    Ok(())
}

#[test]
fn a_large_canvas_is_cut_into_tiles_without_gaps() -> Result<()> {
    let mut window = window(design()?, 2.0)?;
    window.set_size(vec2(1900.0, 1400.0));
    window.run();
    let canvas = canvas_of(&window);
    assert!(canvas.width > 2048 && canvas.height > 2048, "{canvas:?}");
    let mut covered = 0;
    for (texture, [column, row]) in &window.state().tiles {
        let [width, height] = texture.resolution();
        assert!(width <= TILE && height <= TILE && column % TILE == 0 && row % TILE == 0);
        assert!(column + width <= canvas.width as usize && row + height <= canvas.height as usize);
        covered += width * height;
    }
    assert_eq!(window.state().tiles.len(), 4);
    assert_eq!(covered, canvas.width as usize * canvas.height as usize);
    Ok(())
}

#[test]
fn nothing_is_painted_again_without_a_change() -> Result<()> {
    let mut window = window(design()?, 1.0)?;
    let (version, painted) = (window.state().viewer.version(), window.state().viewer.painted());
    for column in 0..20 {
        window.hover_at(middle(canvas_of(&window), (100 + column, 50)));
    }
    window.run();
    assert_eq!((window.state().viewer.version(), window.state().viewer.painted()), (version, painted));
    assert!(window.state().pointer.is_some());
    let pointer =
        |node: &egui_kittest::Node<'_>| node.accesskit_node().value().is_some_and(|text| text.starts_with("x ") && text.contains("1 pixel = "));
    assert!(window.query_all_by_role(Role::Label).any(|node| pointer(&node)));
    Ok(())
}

#[test]
fn a_window_too_small_for_a_canvas_keeps_the_last_picture() -> Result<()> {
    let mut window = window(design()?, 1.0)?;
    for size in [[300.0, 60.0], [30.0, 30.0], [1.0, 1.0]] {
        window.set_size(size.into());
        window.run_steps(3);
        assert_eq!(window.state().refusal, None);
    }
    window.set_size(vec2(1000.0, 640.0));
    window.run();
    let canvas = canvas_of(&window);
    assert!(canvas.width > 400);
    assert_eq!(window.state().viewer.grid().size(), (canvas.width, canvas.height));
    Ok(())
}

#[test]
fn only_the_layouts_in_sight_become_widgets() -> Result<()> {
    let mut design = Database::new()?;
    let library = design.create_library("lib")?;
    for number in 0..20_000 {
        cell(&mut design, library, &format!("cell{number}"), &[])?;
    }
    let window = window(design, 1.0)?;
    let rows = window.query_all_by(|node| node.role() == Role::Button && node.label().is_some_and(|label| label.starts_with("lib / cell"))).count();
    assert!((3..60).contains(&rows), "{rows}");
    Ok(())
}

#[test]
fn labels_are_written_where_they_fit() -> Result<()> {
    let mut design = Database::new()?;
    let library = design.create_library("lib")?;
    let text = |x, y, text: &str| (1, Geometry::Label { at: Point { x, y }, text: text.into() });
    let (_, view) =
        cell(&mut design, library, "names", &[(1, rect(0, 0, 1000, 1000)), text(100, 500, "VDD"), text(100, 501, "VSS"), text(500, 500, "a\nb")])?;
    let mut window = window(design, 1.0)?;
    assert_eq!(window.state().viewer.view(), Some(view));
    let written: Vec<usize> = window.state().texts.iter().map(|(index, _)| *index).collect();
    // Two of them are at almost the same place, and one of those is left as a dot.
    assert_eq!(written.len(), 2, "{written:?}");
    // They move with the drawing.
    let across = window.state().viewer.grid().size().0.div_ceil(8) as f32;
    let expected: Vec<_> = window.state().texts.iter().map(|&(index, [left, top])| (index, [left + across, top])).collect();
    window.key_press(Key::ArrowLeft);
    window.run();
    assert_eq!(window.state().texts, expected);
    Ok(())
}

#[test]
fn the_tiles_on_the_graphics_card_are_the_picture() -> Result<()> {
    // The harness keeps the textures for itself, so this window has none.
    let mut viewer = Viewer::new(design()?, None, None, 1024, 768)?;
    if let Some(view) = viewer.choose(None, None)? {
        viewer.open(view)?;
    }
    let mut app = App::new(viewer, "Chip".into());
    let context = egui::Context::default();
    context.set_fonts(fonts());
    let screen_rect = Some(egui::Rect::from_min_size(Pos2::ZERO, vec2(3600.0, 2500.0)));
    let mut images = std::collections::BTreeMap::new();
    for _ in 0..3 {
        let mut output = context.run_ui(egui::RawInput { screen_rect, ..Default::default() }, |ui| show(ui, &mut app));
        for (id, changes) in std::mem::take(&mut output.textures_delta.set) {
            for change in changes.into_iter().filter(|change| change.pos.is_none()) {
                let egui::ImageData::Color(image) = change.image;
                images.insert(id, image);
            }
        }
        output.textures_delta.clear();
    }
    let tiles: Vec<_> = app.tiles.iter().map(|(texture, corner)| (texture.id(), *corner)).collect();
    assert_eq!(tiles.len(), 4);
    let Some((_, picture)) = app.viewer.picture()? else { return Err(crate::Refusal::overflow("no picture")) };
    let mut shown = vec![0; picture.rgb.len()];
    for (id, [column, row]) in tiles {
        let image = &images[&id];
        for (index, pixel) in image.pixels().iter().enumerate() {
            let start = 3 * ((row + index / image.width()) * picture.width as usize + column + index % image.width());
            shown[start..start + 3].copy_from_slice(&pixel.to_array()[..3]);
        }
    }
    assert!(shown == picture.rgb);
    Ok(())
}

#[test]
fn long_names_are_cut() -> Result<()> {
    // Nothing limits a name. With one of a million letters every frame of the window took 0.13 s.
    let long = "n".repeat(5_000);
    let mut design = Database::new()?;
    let library = design.create_library(&format!("l{long}"))?;
    cell(&mut design, library, &long, &[(1, rect(0, 0, 10, 10))])?;
    let mut viewer = Viewer::new(design, None, None, 1024, 768)?;
    if let Some(view) = viewer.choose(None, Some(&long))? {
        viewer.open(view)?;
    }
    let mut window = Harness::builder()
        .with_size([1000.0, 640.0])
        .with_context_setup(|context| context.set_fonts(fonts()))
        .build_ui_state(show, App::new(viewer, format!("p{long}")));
    window.run();
    let texts = |window: &Window<'_>| -> Vec<String> {
        window.query_all_by(|_| true).flat_map(|node| [node.accesskit_node().label(), node.accesskit_node().value()]).flatten().collect()
    };
    let shown = texts(&window);
    assert!(shown.iter().all(|text| text.len() < 1_000), "{:?}", shown.iter().map(String::len).max());
    for start in ["pnnn", "lnnn", "Layout lnnn"] {
        // The font of the tests has the ellipsis.
        let found: Vec<&String> = shown.iter().filter(|text| text.starts_with(start)).collect();
        assert!(found.iter().any(|text| text.contains("n\u{2026}")), "{start}: {found:?}");
    }
    Ok(())
}

#[test]
fn counts_that_ended_early_are_not_given_as_exact() -> Result<()> {
    // 1,200 rectangles on top of each other, with more labels than the panel lists.
    let mut design = Database::new()?;
    let library = design.create_library("lib")?;
    let mut shapes = vec![(1, rect(0, 0, 900, 900))];
    shapes.extend((0..20).map(|index| (1, Geometry::Label { at: Point { x: 10 + 40 * index, y: 500 }, text: format!("t{index}") })));
    let (leaf, _) = cell(&mut design, library, "leaf", &shapes)?;
    let (_, top) = cell(&mut design, library, "top", &[])?;
    let array = ArraySpec { columns: 30, rows: 40, column_pitch: Point::default(), row_pitch: Point::default() };
    design.place_array_instance(top, leaf, "X", at(0, 0), array)?;
    let mut window = window(design, 1.0)?;
    click(&mut window, 450, 100);
    let line = |start: &str| {
        let found = window.get_by(|node| node.role() == Role::Label && node.value().is_some_and(|text| text.starts_with(start)));
        found.value().unwrap_or_default()
    };
    assert!(line("Shape: ").ends_with(", 1 of at least 1000 here. Zoom in to choose"), "{}", line("Shape: "));
    let labels = line("Labels of its layer on it: ");
    assert!(labels.ends_with(", and perhaps more") && labels.matches('t').count() > 16, "{labels}");
    Ok(())
}

#[test]
fn a_search_for_labels_that_ends_early_does_not_say_none() -> Result<()> {
    // More labels in the box of the shape, and beside it, than a search looks at.
    let mut design = Database::new()?;
    let library = design.create_library("lib")?;
    let points = [(0, 0), (900, 0), (900, 100), (100, 100), (100, 900), (0, 900)].map(|(x, y)| Point { x, y }).to_vec();
    let corner = Geometry::Polygon(siliconcraft_geometry::Polygon { points });
    let (mark, _) = cell(&mut design, library, "mark", &[(1, Geometry::Label { at: Point { x: 500, y: 500 }, text: "beside".into() })])?;
    let (_, top) = cell(&mut design, library, "top", &[(1, corner)])?;
    let array = ArraySpec { columns: 1 << 11, rows: 1 << 11, column_pitch: Point::default(), row_pitch: Point::default() };
    design.place_array_instance(top, mark, "X", at(0, 0), array)?;
    let mut window = window(design, 1.0)?;
    click(&mut window, 50, 300);
    let line = window.get_by(|node| node.role() == Role::Label && node.value().is_some_and(|text| text.starts_with("Labels of its layer")));
    let labels = line.value().unwrap_or_default();
    assert_eq!(labels, "Labels of its layer on it: not determined, because too many are near it");
    Ok(())
}

proptest! {
    #[test]
    fn a_position_is_in_the_pixel_that_is_drawn_there(
        corner in (0.0f32..2000.0, 0.0f32..2000.0), size in (0.0f32..4000.0, 0.0f32..4000.0),
        scale in prop_oneof![Just(1.0f32), Just(1.25), Just(1.5), Just(1.75), Just(2.0), 0.5f32..4.0], at in (0.0f32..1.0, 0.0f32..1.0),
    ) {
        let canvas = CanvasPixels::new(egui::Rect::from_min_size(pos2(corner.0, corner.1), vec2(size.0, size.1)), scale);
        prop_assert!(canvas.width <= MAX_CANVAS_SIDE && canvas.height <= MAX_CANVAS_SIDE);
        prop_assert!(u64::from(canvas.width) * u64::from(canvas.height) <= u64::from(MAX_CANVAS_PIXELS));
        let (column, row) = ((at.0 * canvas.width as f32) as u32, (at.1 * canvas.height as f32) as u32);
        prop_assert_eq!(canvas.pixel_at(canvas.corner(column as f32 + 0.5, row as f32 + 0.5)), (i64::from(column), i64::from(row)));
        // The canvas starts on a pixel of the screen, so no pixel of the picture is spread over two.
        let start = canvas.corner(0.0, 0.0) * scale;
        prop_assert!((start.x - start.x.round()).abs() < 0.01 && (start.y - start.y.round()).abs() < 0.01);
    }
}
