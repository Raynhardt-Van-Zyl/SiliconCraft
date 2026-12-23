//! How long it takes to draw and to pick in large layouts, in a window of 1920 x 1200 pixels.
//!
//! The ignored tests print times. Run them in one thread and by hand:
//!
//! ```sh
//! SCALE=1000000 cargo test --release -p siliconcraft-rendering --test scale -- --ignored --nocapture --test-threads 1
//! ```

use std::time::Instant;

use siliconcraft_database::{ArraySpec, CellId, Database, Geometry, LibraryId, ViewId, ViewKind};
use siliconcraft_geometry::{Point, Rect, Rotation, Transform};
use siliconcraft_pdk::LayerId;
use siliconcraft_rendering::{FRAME_STEPS, PixelGrid, Result, SceneIndex, Theme, paint, project_styles};

const SIZE: (u32, u32) = (1920, 1200);

fn scale() -> i64 {
    std::env::var("SCALE").ok().and_then(|text| text.parse().ok()).unwrap_or(1_000_000)
}

fn p(x: i64, y: i64) -> Point {
    Point { x, y }
}

fn square(x: i64, y: i64, side: i64) -> Geometry {
    Geometry::Rect(Rect { min: p(x, y), max: p(x + side, y + side) })
}

fn at(x: i64, y: i64, quarter: u8) -> Transform {
    Transform { rotation: Rotation::from_quarter_turns(quarter), mirror_x: false, offset: p(x, y) }
}

fn library() -> Result<(Database, LibraryId)> {
    let mut design = Database::new()?;
    let library = design.create_library("lib")?;
    Ok((design, library))
}

fn layout(design: &mut Database, library: LibraryId, name: &str) -> Result<(CellId, ViewId)> {
    let cell = design.create_cell(library, name)?;
    Ok((cell, design.add_view(cell, ViewKind::Layout)?))
}

/// The result of a step and the shortest time that it took in five runs, in milliseconds. Other programs on
/// the machine only make a run longer.
fn fastest<T>(mut step: impl FnMut() -> Result<T>) -> Result<(T, f64)> {
    let mut run = || {
        let start = Instant::now();
        Ok((step()?, start.elapsed().as_secs_f64() * 1e3))
    };
    let mut best = run()?;
    for _ in 1..5 {
        let next = run()?;
        if next.1 < best.1 {
            best = next;
        }
    }
    Ok(best)
}

/// Show a layout fitted, with a few pixels for each cell, and close by, and pick in each view.
fn measure(what: &str, design: &Database, view: ViewId, pitch: i64) -> Result<()> {
    measure_layers(what, design, view, pitch, |_| true)
}

/// The same with some of the layers.
fn measure_layers(what: &str, design: &Database, view: ViewId, pitch: i64, visible: impl Fn(LayerId) -> bool) -> Result<()> {
    let start = Instant::now();
    let index = SceneIndex::build(design, view)?;
    println!("{what}: {} shapes, index {:.1} ms", index.shapes(), start.elapsed().as_secs_f64() * 1e3);
    let mut styles = project_styles(None, &index.layers().iter().copied().collect())?;
    for style in &mut styles {
        style.visible = visible(style.layer);
    }
    let Some(bounds) = index.bounds() else { return Ok(()) };
    let middle = p(bounds.min.x / 2 + bounds.max.x / 2, bounds.min.y / 2 + bounds.max.y / 2);
    let around = |width: i64| Rect { min: p(middle.x - width / 2, middle.y - width / 4), max: p(middle.x + width / 2, middle.y + width / 4) };
    // The width of the view in cells, for one and a half and for a hundred pixels each.
    let views = [("fitted", bounds), ("1.5 px", around(pitch * i64::from(SIZE.0) * 2 / 3)), ("100 px", around(pitch * i64::from(SIZE.0) / 100))];
    for (name, area) in views {
        let grid = PixelGrid::fit(Some(&area), SIZE.0, SIZE.1)?;
        let (frame, drawn) = fastest(|| index.draw(&grid, &styles, FRAME_STEPS))?;
        let (picture, painted) = fastest(|| paint(&frame, &styles, Theme::Dark, None))?;
        let (hits, picked) = fastest(|| index.hits(&grid, &styles, SIZE.0 / 2, SIZE.1 / 2))?;
        let (labels, written) = fastest(|| index.labels(&grid, &styles))?;
        println!(
            "  {name}: draw {:7.1} ms, paint {:5.1} ms, pick {:6.2} ms ({} hits), labels {:5.1} ms ({}), {:8} steps, finished: {}, {} merged",
            drawn,
            painted,
            picked,
            hits.hits.len(),
            written,
            labels.labels.len(),
            frame.counts.steps,
            frame.is_finished(),
            frame.counts.merged,
        );
        assert_eq!(picture.rgb.len(), 3 * SIZE.0 as usize * SIZE.1 as usize);
        // A frame stops after the row or the group in which its budget ran out.
        assert!(frame.counts.steps <= FRAME_STEPS + FRAME_STEPS / 16);
    }
    Ok(())
}

fn side() -> i64 {
    (scale() as f64).sqrt().ceil() as i64
}

#[test]
#[ignore = "prints times"]
fn flat_rectangles_on_ten_layers() -> Result<()> {
    let (mut design, library) = library()?;
    let (_, top) = layout(&mut design, library, "top")?;
    for number in 0..scale() {
        design.insert_shape(top, LayerId((number % 10) as u32), square(number % side() * 1000, number / side() * 1000, 700))?;
    }
    measure("flat", &design, top, 1000)
}

#[test]
#[ignore = "prints times"]
fn placed_cells_of_twelve_shapes() -> Result<()> {
    let (mut design, library) = library()?;
    let (leaf, view) = layout(&mut design, library, "leaf")?;
    for number in 0..12 {
        design.insert_shape(view, LayerId(number as u32 % 6), square(number % 4 * 250, number / 4 * 330, 180))?;
    }
    let (_, top) = layout(&mut design, library, "top")?;
    for number in 0..scale() {
        // Every other one is turned about its middle, so that the cells do not line up as an array would.
        let turned = number % 2;
        let (x, y) = (number % side() * 1000 + turned * 930, number / side() * 1000 + turned * 840);
        design.place_instance(top, leaf, &format!("X{number}"), at(x, y, 2 * turned as u8))?;
    }
    measure("placed", &design, top, 1000)
}

#[test]
#[ignore = "prints times"]
fn an_array_of_a_million_million() -> Result<()> {
    let (mut design, library) = library()?;
    let (leaf, view) = layout(&mut design, library, "leaf")?;
    design.insert_shape(view, LayerId(1), square(0, 0, 600))?;
    design.insert_shape(view, LayerId(2), square(200, 200, 600))?;
    let (_, top) = layout(&mut design, library, "top")?;
    let array = ArraySpec { columns: 1_000_000, rows: 1_000_000, column_pitch: p(1000, 0), row_pitch: p(0, 1000) };
    design.place_array_instance(top, leaf, "X", at(0, 0, 0), array)?;
    measure("array", &design, top, 1000)
}

#[test]
#[ignore = "prints times"]
fn a_thousand_levels() -> Result<()> {
    let (mut design, library) = library()?;
    let (mut below, view) = layout(&mut design, library, "c0")?;
    let mut top = view;
    design.insert_shape(view, LayerId(0), square(0, 0, 700))?;
    for level in 1..1000 {
        let (cell, view) = layout(&mut design, library, &format!("c{level}"))?;
        design.insert_shape(view, LayerId(level % 10), square(i64::from(level) * 1000, 0, 700))?;
        // Two of the cell below, so the shapes double at every level.
        design.place_instance(view, below, "a", at(0, 0, 0))?;
        design.place_instance(view, below, "b", at(0, 1000, 0))?;
        (below, top) = (cell, view);
    }
    measure("levels", &design, top, 1000)
}

#[test]
#[ignore = "prints times"]
fn nine_hundred_layers_over_each_other() -> Result<()> {
    let (mut design, library) = library()?;
    let (leaf, view) = layout(&mut design, library, "leaf")?;
    for number in 0..900 {
        design.insert_shape(view, LayerId(number as u32), square(number % 30 * 100, number / 30 * 100, 50))?;
    }
    let (_, top) = layout(&mut design, library, "top")?;
    let array = ArraySpec { columns: 3000, rows: 3000, column_pitch: p(3000, 0), row_pitch: p(0, 3000) };
    design.place_array_instance(top, leaf, "X", at(0, 0, 0), array)?;
    measure("layers", &design, top, 3000)
}

#[test]
#[ignore = "prints times"]
fn one_visible_layer_of_thirty_thousand() -> Result<()> {
    let (mut design, library) = library()?;
    let (leaf, view) = layout(&mut design, library, "leaf")?;
    for number in 0..30_000 {
        design.insert_shape(view, LayerId(number as u32), square(number % 175 * 100, number / 175 * 100, 50))?;
    }
    let (_, top) = layout(&mut design, library, "top")?;
    let array = ArraySpec { columns: 3000, rows: 3000, column_pitch: p(17_500, 0), row_pitch: p(0, 17_500) };
    design.place_array_instance(top, leaf, "X", at(0, 0, 0), array)?;
    // At two and a half pixels for each cell no group is small.
    measure_layers("hidden layers", &design, top, 10_000, |layer| layer.0 == 29_999)
}

#[test]
#[ignore = "prints times"]
fn wires_around_the_view() -> Result<()> {
    // The view is inside the box of every wire, and none of their pieces comes near it.
    let (mut design, library) = library()?;
    let (leaf, view) = layout(&mut design, library, "leaf")?;
    let far = 1_000_000_000;
    let points = vec![p(-far, far), p(-far, -far), p(far, -far), p(far, far), p(-far / 2, far)];
    design.insert_shape(
        view,
        LayerId(1),
        Geometry::Path(siliconcraft_geometry::Path { points, width: 100, end: siliconcraft_geometry::PathEnd::Flush }),
    )?;
    let (_, top) = layout(&mut design, library, "top")?;
    let array = ArraySpec { columns: 3000, rows: 3000, column_pitch: p(1, 0), row_pitch: p(0, 1) };
    design.place_array_instance(top, leaf, "X", at(0, 0, 0), array)?;
    measure("wires", &design, top, 1000)
}

#[test]
#[ignore = "prints times"]
fn shapes_that_all_need_every_edge() -> Result<()> {
    // Wide shapes on top of each other on many layers use up the budget of a frame.
    let (mut design, library) = library()?;
    let (_, top) = layout(&mut design, library, "top")?;
    for number in 0..scale() / 10 {
        let step = number % 1000;
        let points = vec![p(0, step), p(1_000_000 + step, 3 * step), p(900_000, 600_000 - step), p(400_000 + 2 * step, 300_000)];
        design.insert_shape(top, LayerId((number % 10) as u32), Geometry::Polygon(siliconcraft_geometry::Polygon { points }))?;
    }
    measure("sloped", &design, top, 1000)
}
