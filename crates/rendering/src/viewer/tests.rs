use proptest::prelude::*;
use siliconcraft_geometry::PathEnd;
use siliconcraft_pdk::{LayerDef, LayerPurpose, Qualification};

use super::*;
use crate::designs::{Builder, at, build, designs, label, p, polygon, rect, wire};
use crate::scene::Limits;

fn lock() -> PdkLock {
    PdkLock { name: "example".into(), version: "1.0.0".into(), sha256: String::new() }
}

fn technology(layers: &[(u32, &str)]) -> Technology {
    let layer = |&(id, name): &(u32, &str)| LayerDef {
        id: LayerId(id),
        name: name.into(),
        gds: GdsLayer { layer: id as u16, datatype: 0 },
        purpose: LayerPurpose::Drawing,
        conducting: true,
        conductor: None,
    };
    Technology {
        name: "example".into(),
        process: "none".into(),
        lock: lock(),
        qualification: Qualification::Experimental,
        grid: 1,
        layers: layers.iter().map(layer).collect(),
        vias: Vec::new(),
        rules: Vec::new(),
        devices: Vec::new(),
        corners: Vec::new(),
        parasitics: None,
    }
}

/// A viewer with the last layout of the design open.
fn viewer(builder: &Builder, view: ViewId) -> Result<Viewer> {
    let mut viewer = Viewer::new(builder.design.clone(), None, None, 100, 80)?;
    viewer.open(view)?;
    viewer.picture()?;
    Ok(viewer)
}

fn has(viewer: &Viewer, part: &str) -> bool {
    viewer.sentences().iter().any(|sentence| sentence.contains(part))
}

#[test]
fn the_layout_that_opens_is_the_first_one_with_something_in_it() -> Result<()> {
    let mut builder = Builder::new()?;
    let (leaf, leaf_view) = builder.layout("leaf", &[(1, rect(0, 0, 5, 5))])?;
    builder.layout("empty", &[])?;
    let (_, top) = builder.layout("top", &[])?;
    builder.place(top, leaf, at(0, 0))?;
    let second = builder.design.create_library("second")?;
    let twin = builder.design.create_cell(second, "leaf")?;
    let twin_view = builder.design.add_view(twin, ViewKind::Layout)?;
    let schematic = builder.design.create_cell(second, "circuit")?;
    builder.design.add_view(schematic, ViewKind::Schematic)?;
    builder.design.create_library("third")?;
    let viewer = Viewer::new(builder.design.clone(), None, None, 10, 10)?;
    assert_eq!(
        viewer.layouts().iter().map(|entry| (entry.cell.as_str(), entry.top)).collect::<Vec<_>>(),
        [("leaf", false), ("empty", true), ("top", true), ("leaf", true)]
    );
    assert_eq!(viewer.choose(None, None)?, Some(top));
    assert_eq!(viewer.choose(Some("second"), None)?, Some(twin_view), "it has no shapes, but there is no other");
    assert_eq!(viewer.choose(Some("lib"), Some("leaf"))?, Some(leaf_view));
    assert_eq!(viewer.choose(None, Some("empty"))?, Some(viewer.layouts()[1].view));
    for (library, cell, reason) in [
        (None, Some("leaf"), "\"lib\", \"second\" each have"),
        (Some("nowhere"), None, "no library \"nowhere\""),
        (Some("nowhere"), Some("leaf"), "no library \"nowhere\""),
        (Some("third"), None, "\"third\" has no layout"),
        (Some("second"), Some("top"), "\"top\" in library \"second\""),
        (None, Some("circuit"), "no layout of a cell \"circuit\""),
    ] {
        let refusal = viewer.choose(library, cell).err().map(|refusal| refusal.to_string()).unwrap_or_default();
        assert!(refusal.contains(reason), "{library:?} {cell:?}: {refusal}");
    }
    let empty = Viewer::new(Database::new()?, None, None, 10, 10)?;
    assert_eq!((empty.choose(None, None)?, empty.message().is_some_and(|message| message.contains("import-gds"))), (None, true));
    Ok(())
}

#[test]
fn choosing_among_many_empty_cells_takes_linear_time() -> Result<()> {
    // 3,000 cells that nothing places, each over the same 3,000 levels without a shape. Looking below each of
    // them anew takes many seconds, and once takes milliseconds.
    let mut builder = Builder::new()?;
    let (mut below, first) = builder.layout("c0", &[])?;
    for level in 1..3_000 {
        let (cell, view) = builder.layout(&format!("c{level}"), &[])?;
        builder.place(view, below, at(0, 0))?;
        below = cell;
    }
    let mut top = first;
    for number in 0..3_000 {
        (_, top) = builder.layout(&format!("t{number}"), &[])?;
        builder.place(top, below, at(0, 0))?;
    }
    let viewer = Viewer::new(builder.design.clone(), None, None, 10, 10)?;
    let start = std::time::Instant::now();
    assert_eq!(viewer.choose(None, None)?, Some(first), "none has a shape");
    assert!(start.elapsed().as_secs() < 3, "{:?}", start.elapsed());
    // A shape below the last one that is not below the others.
    let (leaf, _) = builder.layout("leaf", &[(1, rect(0, 0, 5, 5))])?;
    builder.place(top, leaf, at(0, 0))?;
    let viewer = Viewer::new(builder.design, None, None, 10, 10)?;
    assert_eq!(viewer.choose(None, None)?, Some(top));
    Ok(())
}

#[test]
fn a_refused_layout_leaves_the_open_one() -> Result<()> {
    let mut builder = Builder::new()?;
    let (_, top) = builder.layout("top", &[(1, rect(0, 0, 50, 50))])?;
    let mut viewer = viewer(&builder, top)?;
    viewer.click(50, 40)?;
    let before = (viewer.view(), *viewer.grid(), viewer.selection().cloned());
    assert!(viewer.open(ViewId(999)).is_err());
    assert_eq!((viewer.view(), *viewer.grid(), viewer.selection().cloned()), before);
    Ok(())
}

#[test]
fn layers_have_their_names_and_keep_their_colours_and_visibility() -> Result<()> {
    let mut builder = Builder::new()?;
    let (_, first) = builder.layout("first", &[(5, rect(0, 0, 9, 9)), (77, rect(0, 0, 9, 9)), (2, rect(0, 0, 9, 9))])?;
    let (_, second) = builder.layout("second", &[(5, rect(0, 0, 9, 9)), (3, rect(0, 0, 9, 9))])?;
    let mut viewer = Viewer::new(builder.design.clone(), Some(lock()), Some(technology(&[(5, "poly"), (2, "metal1")])), 50, 50)?;
    let names = |viewer: &Viewer| viewer.layers().iter().map(|row| (row.name.clone(), row.gds.map(|gds| gds.layer))).collect::<Vec<_>>();
    viewer.open(first)?;
    assert_eq!(names(&viewer), [("Layer 77 (not in the PDK)".into(), None), ("metal1".into(), Some(2)), ("poly".into(), Some(5))]);
    let colour = viewer.layers()[2].style.rgba;
    viewer.set_visible(LayerId(5), false);
    viewer.picture()?;
    assert_eq!(
        viewer.layers().iter().map(|row| (row.style.visible, row.on_screen)).collect::<Vec<_>>(),
        [(true, true), (true, true), (false, false)]
    );
    assert!(has(&viewer, "1 layer is hidden"));
    viewer.open(second)?;
    assert_eq!(names(&viewer), [("Layer 3 (not in the PDK)".into(), None), ("poly".into(), Some(5))]);
    assert_eq!((viewer.layers()[1].style.rgba, viewer.layers()[1].style.visible), (colour, false));
    viewer.set_all_visible(false);
    viewer.picture()?;
    assert_eq!((viewer.message().as_deref(), viewer.is_elsewhere()), (Some("All layers of this cell are hidden."), false));
    viewer.open(first)?;
    assert!(viewer.layers()[0].style.visible, "a layer that the other cell does not use");
    assert_eq!(viewer.pdk_note(), None);

    let mut viewer = Viewer::new(builder.design.clone(), Some(lock()), None, 50, 50)?;
    viewer.open(first)?;
    assert_eq!(viewer.layers()[0].name, "Layer 77");
    assert!(viewer.pdk_note().is_some_and(|note| note.contains("--pdk <folder> of example 1.0.0")));
    assert!(
        Viewer::new(builder.design, None, None, 5, 5)?
            .pdk_note()
            .is_some_and(|note| note.contains("no PDK") && note.contains("siliconcraft-cli add-package"))
    );
    Ok(())
}

#[test]
fn repeated_clicks_go_down_and_start_again() -> Result<()> {
    let mut builder = Builder::new()?;
    let (_, top) = builder.layout("top", &[(1, rect(0, 0, 80, 60)), (2, rect(0, 0, 80, 60)), (3, rect(0, 0, 40, 60))])?;
    let mut viewer = viewer(&builder, top)?;
    let selected = |viewer: &Viewer| viewer.selection().map(|selection| (selection.facts.layer.0, selection.position, selection.total));
    let mut clicks = Vec::new();
    for column in [30, 31, 32, 28, 33] {
        viewer.click(column, 40)?;
        clicks.push(selected(&viewer));
    }
    assert_eq!(clicks, [Some((3, 1, 3)), Some((2, 2, 3)), Some((1, 3, 3)), Some((3, 1, 3)), Some((3, 1, 3))], "the last click is 3 columns away");
    viewer.click(33, 40)?;
    assert_eq!(selected(&viewer), Some((2, 2, 3)));
    // A change of what is drawn starts again.
    viewer.pan(1, 0);
    viewer.click(33, 40)?;
    assert_eq!(selected(&viewer), Some((3, 1, 3)));
    viewer.set_visible(LayerId(3), false);
    assert_eq!(selected(&viewer), None, "it is hidden now");
    viewer.click(33, 40)?;
    assert_eq!(selected(&viewer), Some((2, 1, 2)));
    viewer.click(0, 0)?;
    assert_eq!(selected(&viewer), None);
    viewer.click(5_000, 5_000)?;
    viewer.click(33, 40)?;
    viewer.clear_selection();
    assert_eq!(selected(&viewer), None);
    Ok(())
}

#[test]
fn a_click_that_gives_up_says_so() -> Result<()> {
    // Two million outlines whose boxes hold the clicked point and whose sides are far from it, above a square.
    let mut builder = Builder::new()?;
    let corner = polygon(&[(0, 0), (900, 0), (900, 10), (10, 10), (10, 900), (0, 900)]);
    let (leaf, _) = builder.layout("leaf", &[(2, corner)])?;
    let (_, top) = builder.layout("top", &[(1, rect(400, 400, 600, 600))])?;
    builder.array(top, leaf, at(0, 0), (2_000, 1_000), p(0, 0), p(0, 0))?;
    let mut viewer = viewer(&builder, top)?;
    let gave_up = "The search at the clicked point ended before it found a shape. Zoom in or hide layers, and click again.";
    viewer.click(50, 40)?;
    let version = viewer.version();
    assert!(viewer.selection().is_none() && has(&viewer, gave_up), "{:?}", viewer.sentences());
    viewer.click(50, 40)?;
    assert!(has(&viewer, gave_up) && viewer.version() > version);
    viewer.clear_selection();
    assert!(!has(&viewer, gave_up));
    viewer.click(50, 40)?;
    viewer.set_visible(LayerId(2), false);
    assert!(!has(&viewer, gave_up), "what is drawn changed");
    viewer.click(50, 40)?;
    assert_eq!(viewer.selection().map(|selection| (selection.facts.layer, selection.total, selection.complete)), Some((LayerId(1), 1, true)));
    viewer.click(0, 0)?;
    assert!(viewer.selection().is_none() && !has(&viewer, gave_up), "nothing is there");
    Ok(())
}

#[test]
fn a_drag_follows_the_pointer_and_back() -> Result<()> {
    let mut builder = Builder::new()?;
    let (_, top) = builder.layout("top", &[(1, rect(0, 0, 80, 60))])?;
    let mut viewer = viewer(&builder, top)?;
    let start = *viewer.grid();
    for step in 1..=10 {
        viewer.drag_to(0.3 * f64::from(step), -0.4 * f64::from(step));
    }
    let mut moved = start;
    moved.pan(3, -4);
    assert_eq!(*viewer.grid(), moved, "parts of a pixel are not lost");
    viewer.drag_to(0.0, 0.0);
    assert_eq!(*viewer.grid(), start);
    viewer.drag_to(5.0, 0.0);
    viewer.drag_end();
    viewer.drag_to(1.0, 0.0);
    viewer.drag_end();
    moved = start;
    moved.pan(6, 0);
    assert_eq!(*viewer.grid(), moved, "each drag starts where the last one ended");
    Ok(())
}

#[test]
fn parts_of_a_wheel_notch_add_up() -> Result<()> {
    let mut builder = Builder::new()?;
    let (_, top) = builder.layout("top", &[(1, rect(0, 0, 80, 60))])?;
    let mut viewer = viewer(&builder, top)?;
    let start = *viewer.grid();
    for _ in 0..3 {
        viewer.wheel(10, 10, 0.25);
    }
    assert_eq!(*viewer.grid(), start);
    viewer.wheel(10, 10, 0.25);
    let mut zoomed = start;
    zoomed.zoom_about(10, 10, 1);
    assert_eq!(*viewer.grid(), zoomed);
    viewer.wheel(10, 10, f64::NAN);
    viewer.wheel(10, 10, -1.0);
    assert_eq!(*viewer.grid(), start);
    Ok(())
}

#[test]
fn a_fitted_view_stays_fitted_when_the_canvas_changes() -> Result<()> {
    let mut builder = Builder::new()?;
    let (_, top) = builder.layout("top", &[(1, rect(0, 0, 8_000, 6_000))])?;
    let mut viewer = viewer(&builder, top)?;
    viewer.resize(400, 300)?;
    let mut fresh = Viewer::new(builder.design.clone(), None, None, 400, 300)?;
    fresh.open(top)?;
    assert_eq!(viewer.grid(), fresh.grid());
    // After a move the middle stays instead.
    viewer.pan(10, 10);
    let middle = viewer.grid().point_at(200, 150);
    viewer.resize(200, 100)?;
    assert_eq!(viewer.grid().point_at(100, 50), middle);
    viewer.resize(0, 100)?;
    assert_eq!(viewer.grid().size(), (200, 100), "a canvas without pixels changes nothing");
    assert!(viewer.resize(9_000, 9_000).is_err());
    assert_eq!(viewer.grid().size(), (200, 100));
    viewer.fit()?;
    viewer.show_area(&Rect { min: p(0, 0), max: p(10, 10) })?;
    assert!(viewer.grid().nm_per_pixel() < 1.0);
    Ok(())
}

#[test]
fn nothing_is_drawn_again_without_a_change() -> Result<()> {
    let mut builder = Builder::new()?;
    let (_, top) = builder.layout("top", &[(1, rect(0, 0, 80, 60)), (1, label(5, 5, "a"))])?;
    let mut viewer = viewer(&builder, top)?;
    let bytes = |viewer: &mut Viewer| -> Result<Option<*const u8>> { Ok(viewer.picture()?.map(|(_, picture)| picture.rgb.as_ptr())) };
    let before = bytes(&mut viewer)?;
    viewer.pan(0, 0);
    viewer.wheel(5, 5, 0.1);
    viewer.set_theme(Theme::Dark);
    viewer.set_unit(LengthUnit::Nanometres);
    viewer.set_visible(LayerId(1), true);
    viewer.resize(100, 80)?;
    viewer.clear_selection();
    viewer.labels()?;
    assert!(viewer.frame.is_some() && viewer.picture.is_some());
    assert_eq!(bytes(&mut viewer)?, before);
    viewer.set_theme(Theme::Light);
    assert!(viewer.frame.is_some() && viewer.picture.is_none(), "the pixels stay, the colours do not");
    Ok(())
}

#[test]
fn each_reason_for_an_empty_canvas_is_named() -> Result<()> {
    let mut builder = Builder::new()?;
    let (_, empty) = builder.layout("no/thing", &[])?;
    let (_, full) = builder.layout("full", &[(1, rect(0, 0, 80, 60))])?;
    let (_, broken) = builder.layout("broken", &[(1, wire(&[(i64::MAX, 0), (i64::MAX, 9)], 4, PathEnd::Flush))])?;
    let far = i64::MAX;
    let (end, _) = builder.layout("end", &[(1, rect(far - 5, 0, far, 5))])?;
    let (_, beyond) = builder.layout("beyond", &[])?;
    builder.place(beyond, end, at(100, 0))?;
    let nothing = viewer(&builder, empty)?;
    assert_eq!((nothing.message().as_deref(), nothing.is_elsewhere()), (Some("Cell \"no/thing\" has no shapes."), false));
    let mut full = viewer(&builder, full)?;
    assert_eq!((full.message(), full.is_elsewhere()), (None, false));
    full.pan(1_000, 0);
    full.picture()?;
    assert_eq!(full.message().as_deref(), Some("Nothing in this part of the cell."));
    assert!(full.is_elsewhere() && full.shows_everything(), "nothing is missing in this part");
    // A layer that is hidden can have shapes here.
    let (_, two) = builder.layout("two", &[(1, rect(0, 0, 80, 60)), (2, rect(9_000, 0, 9_080, 60))])?;
    let mut two = viewer(&builder, two)?;
    two.show_area(&Rect { min: p(9_000, 0), max: p(9_080, 60) })?;
    two.set_visible(LayerId(2), false);
    two.picture()?;
    assert_eq!(two.message().as_deref(), Some("Nothing on the visible layers in this part of the cell."));
    two.set_visible(LayerId(2), true);
    two.picture()?;
    assert_eq!(two.message(), None);
    // Where a shape that cannot be drawn lies is not known.
    let odd = wire(&[(i64::MAX, 0), (i64::MAX, 9)], 4, PathEnd::Flush);
    let (_, mixed) = builder.layout("mixed", &[(1, rect(0, 0, 80, 60)), (2, rect(0, 0, 80, 60)), (1, odd)])?;
    let mut mixed = viewer(&builder, mixed)?;
    mixed.pan(1_000, 0);
    mixed.picture()?;
    assert_eq!(mixed.message().as_deref(), Some("Nothing that can be drawn in this part of the cell."));
    mixed.set_visible(LayerId(2), false);
    mixed.picture()?;
    let both = "Nothing that can be drawn on the visible layers in this part of the cell.";
    assert_eq!(mixed.message().as_deref(), Some(both));
    let broken = viewer(&builder, broken)?;
    assert_eq!(broken.message().as_deref(), Some("No shape of cell broken can be drawn."));
    assert!(has(&broken, "1 shape is not drawn. The first is shape") && has(&broken, "of cell broken"));
    assert!(!broken.shows_everything());
    let beyond = viewer(&builder, beyond)?;
    assert_eq!((beyond.message().as_deref(), beyond.is_elsewhere()), (Some("All of this layout lies outside the coordinate range."), false));
    assert!(has(&beyond, "outside the coordinate range") && !beyond.shows_everything());
    Ok(())
}

#[test]
fn layers_that_are_left_out_are_counted_in_a_sentence() -> Result<()> {
    let mut builder = Builder::new()?;
    let (_, top) = builder.layout("top", &[(1, rect(0, 0, 80, 60))])?;
    let mut viewer = viewer(&builder, top)?;
    viewer.picture()?;
    for (count, start) in [(1, "1 layer is not drawn, "), (3, "3 layers are not drawn, ")] {
        if let Some(frame) = &mut viewer.frame {
            frame.layers_left_out = count;
        }
        assert!(has(&viewer, start) && !viewer.shows_everything(), "{:?}", viewer.sentences());
    }
    Ok(())
}

#[test]
fn a_picture_that_is_cut_short_says_so() -> Result<()> {
    let mut builder = Builder::new()?;
    let mut shapes = vec![(1, rect(0, 0, 8_000, 6_000))];
    shapes.extend((0..2_001).map(|index| (1, label(index, 3_000, &format!("n{index}")))));
    let (_, top) = builder.layout("top", &shapes)?;
    let mut viewer = viewer(&builder, top)?;
    let notes = ["Not complete: the striped part", "Not all labels are written.", "The selected shape has too many edges"];
    assert!(!notes.iter().any(|note| has(&viewer, note)) && viewer.shows_everything());
    viewer.labels()?;
    assert_eq!(notes.map(|note| has(&viewer, note)), [false, true, false]);
    // As if the work for a picture were used up at once.
    viewer.frame = viewer.index.as_ref().map(|index| index.draw(&viewer.grid, &viewer.styles, 0)).transpose()?;
    viewer.picture()?;
    assert_eq!(notes.map(|note| has(&viewer, note)), [true, true, false]);
    assert!(!viewer.shows_everything() && !viewer.is_elsewhere() && viewer.message().is_none());
    // Nothing is missing any more after a change that leaves work for all of it.
    viewer.show_area(&Rect { min: p(5_000, 0), max: p(5_100, 100) })?;
    viewer.picture()?;
    viewer.labels()?;
    assert!(!notes.iter().any(|note| has(&viewer, note)), "{:?}", viewer.sentences());
    viewer.click(50, 40)?;
    viewer.picture()?;
    // As if there were no work left for the outline.
    if let Some(selection) = &mut viewer.selection {
        selection.hit.shape = siliconcraft_database::ShapeId(9_999);
    }
    viewer.picture = None;
    viewer.picture()?;
    assert_eq!(notes.map(|note| has(&viewer, note)), [false, false, true]);

    // A blank view does not say that nothing is there while a layer is left out.
    viewer.show_area(&Rect { min: p(20_000, 0), max: p(20_100, 100) })?;
    viewer.picture()?;
    assert!(viewer.is_elsewhere());
    let none = Limits { ink_bytes: 0, places: 0 };
    viewer.frame = viewer.index.as_ref().map(|index| index.draw_within(&viewer.grid, &viewer.styles, FRAME_STEPS, none)).transpose()?;
    assert!(has(&viewer, "1 layer is not drawn") && !viewer.is_elsewhere() && viewer.message().is_none());
    // Neither does one that ended before its first shape.
    viewer.show_area(&Rect { min: p(5_000, 0), max: p(5_100, 100) })?;
    viewer.frame = viewer.index.as_ref().map(|index| index.draw(&viewer.grid, &viewer.styles, 0)).transpose()?;
    assert!(viewer.rows.iter().all(|row| !row.on_screen));
    assert!(!viewer.is_elsewhere() && viewer.message().is_none());
    Ok(())
}

#[test]
fn each_shortcoming_of_a_picture_is_named() -> Result<()> {
    let mut builder = Builder::new()?;
    let (leaf, _) = builder.layout("leaf", &[(1, rect(0, 0, 1, 1))])?;
    let (_, top) = builder.layout("top", &[(1, wire(&[(0, 0), (900, 900)], 40, PathEnd::Flush)), (1, polygon(&[(0, 0), (900, 0), (450, 100)]))])?;
    builder.array(top, leaf, at(0, 500), (100, 20), p(1, 0), p(0, 1))?;
    let library = builder.design.view(top).and_then(|view| builder.design.cell(view.cell))?.library;
    let pad = builder.design.create_cell(library, "PAD")?;
    builder.array(top, pad, at(0, 0), (2, 2), p(9, 0), p(0, 9))?;
    let mut viewer = viewer(&builder, top)?;
    assert_eq!(
        viewer.sentences(),
        [
            "Up to 2,000 shapes are smaller than a pixel and drawn merged, at most one pixel off.",
            "1 shape is drawn approximately, with dashed outlines.",
            "Placed cells without a layout: PAD (4)."
        ]
    );
    assert!(!viewer.shows_everything());
    viewer.set_unit(LengthUnit::Nanometres);
    assert!(viewer.pointer_text(0, 0).ends_with("(1 pixel = 16 nm)"), "{}", viewer.pointer_text(0, 0));
    assert_eq!(viewer.pointer_text(i64::MAX, 0), "outside the coordinate range (1 pixel = 16 nm)");
    viewer.set_unit(LengthUnit::Micrometres);
    assert!(viewer.pointer_text(50, 40).ends_with(" \u{b5}m (1 pixel = 0.016 \u{b5}m)"), "{}", viewer.pointer_text(50, 40));
    Ok(())
}

#[test]
fn large_counts_are_readable() {
    assert_eq!((grouped(0), grouped(999), grouped(1_000), grouped(1_234_567)), ("0".into(), "999".into(), "1,000".into(), "1,234,567".into()));
    assert_eq!(counted(u64::MAX), "more than 18,446,744,073,709,551,614");
}

#[derive(Debug, Clone)]
enum Action {
    Drag(f64, f64),
    Drop,
    Pan(i64, i64),
    Wheel(i64, i64, f64),
    Resize(u32, u32),
    Fit,
    Area(i64, i64),
    Show(u32, bool),
    ShowAll(bool),
    Click(u32, u32),
    Clear,
    Theme(bool),
    Draw,
    Open(usize),
}

fn actions() -> impl Strategy<Value = Vec<Action>> {
    let number = prop_oneof![4 => -50.0..50.0, 1 => prop::sample::select(vec![f64::NAN, f64::INFINITY, f64::NEG_INFINITY, 1e300, -1e300])];
    let far = prop_oneof![4 => -60i64..60, 1 => any::<i64>()];
    let action = prop_oneof![
        1 => (number.clone(), number.clone()).prop_map(|(right, down)| Action::Drag(right, down)),
        1 => Just(Action::Drop),
        1 => (far.clone(), far.clone()).prop_map(|(right, down)| Action::Pan(right, down)),
        1 => (far.clone(), far.clone(), number).prop_map(|(column, row, notches)| Action::Wheel(column, row, notches)),
        1 => (0u32..70, 0u32..70).prop_map(|(width, height)| Action::Resize(width, height)),
        1 => Just(Action::Fit),
        1 => (far.clone(), far).prop_map(|(x, y)| Action::Area(x, y)),
        1 => (0u32..5, any::<bool>()).prop_map(|(layer, visible)| Action::Show(layer, visible)),
        1 => any::<bool>().prop_map(Action::ShowAll),
        3 => (0u32..70, 0u32..70).prop_map(|(column, row)| Action::Click(column, row)),
        1 => Just(Action::Clear),
        1 => any::<bool>().prop_map(Action::Theme),
        2 => Just(Action::Draw),
        1 => (0usize..4).prop_map(Action::Open),
    ];
    prop::collection::vec(action, 0..25)
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(200))]

    #[test]
    fn any_actions_end_in_the_picture_of_their_state(cells in designs(), actions in actions()) {
        let (design, view) = build(&cells)?;
        let mut viewer = Viewer::new(design.clone(), None, None, 40, 30)?;
        viewer.open(view)?;
        for action in actions {
            match action {
                Action::Drag(right, down) => viewer.drag_to(right, down),
                Action::Drop => viewer.drag_end(),
                Action::Pan(right, down) => viewer.pan(right, down),
                Action::Wheel(column, row, notches) => viewer.wheel(column, row, notches),
                Action::Resize(width, height) => viewer.resize(width, height)?,
                Action::Fit => viewer.fit()?,
                Action::Area(x, y) => viewer.show_area(&Rect { min: p(x, y), max: p(x.saturating_add(50), y) })?,
                Action::Show(layer, visible) => viewer.set_visible(LayerId(layer), visible),
                Action::ShowAll(visible) => viewer.set_all_visible(visible),
                Action::Click(column, row) => viewer.click(column, row)?,
                Action::Clear => viewer.clear_selection(),
                Action::Theme(light) => viewer.set_theme(if light { Theme::Light } else { Theme::Dark }),
                Action::Draw => {
                    viewer.picture()?;
                }
                Action::Open(entry) => {
                    if let Some(view) = viewer.layouts().get(entry).map(|entry| entry.view) {
                        viewer.open(view)?;
                    }
                }
            }
            let (column, row) = (viewer.grid().size().0.into(), 0);
            viewer.pointer_text(column, row);
        }
        // A new viewer in the same state.
        let (width, height) = viewer.grid().size();
        let mut fresh = Viewer::new(design, None, None, width, height)?;
        if let Some(view) = viewer.view() {
            fresh.open(view)?;
        }
        fresh.move_to(*viewer.grid());
        for style in viewer.styles.clone() {
            fresh.set_visible(style.layer, style.visible);
        }
        fresh.set_theme(viewer.theme());
        fresh.selection = viewer.selection().cloned();
        let expected = fresh.picture()?.map(|(frame, picture)| (frame.clone(), picture.clone()));
        let shown = viewer.picture()?.map(|(frame, picture)| (frame.clone(), picture.clone()));
        prop_assert!(shown == expected);
        prop_assert_eq!(viewer.layers(), fresh.layers());
        prop_assert_eq!(viewer.sentences(), fresh.sentences());
        prop_assert_eq!(viewer.message(), fresh.message());
        prop_assert!(viewer.selection().is_none_or(|selection| viewer.styles.iter().any(|style| style.layer == selection.facts.layer && style.visible)));
    }
}
