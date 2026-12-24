//! How long a project takes to save and to open.
//!
//! The ignored tests print times. Run them in one thread and by hand; together they take about a minute:
//!
//! ```sh
//! cargo test --profile ci -p siliconcraft-storage --test scale -- --ignored --nocapture --test-threads 1
//! ```
//!
//! `CELLS=100000` measures one project of that many cells in place of the usual sizes, and `SHAPES` sets
//! the number of shapes in the project with one large view.

use std::path::PathBuf;
use std::time::Instant;

use siliconcraft_database::{Database, Geometry, SCHEMA_VERSION, ViewId, ViewKind};
use siliconcraft_geometry::{Point, Rect};
use siliconcraft_pdk::LayerId;
use siliconcraft_storage::{ProjectManifest, Result, SavedDesign, create, load_with_technology, save_checked};

fn from_environment(name: &str) -> Option<usize> {
    std::env::var(name).ok().and_then(|text| text.parse().ok())
}

/// Run a step and print how long it took.
fn timed<T>(what: &str, step: impl FnOnce() -> Result<T>) -> Result<T> {
    let start = Instant::now();
    let result = step()?;
    println!("{:>9.1} ms  {what}", start.elapsed().as_secs_f64() * 1e3);
    Ok(result)
}

/// A temporary folder that is removed afterwards.
struct Scratch(PathBuf);

impl Scratch {
    fn new(name: &str) -> Self {
        Self(std::env::temp_dir().join(format!("siliconcraft-storage-scale-{}-{name}", std::process::id())))
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn square(size: i64) -> Geometry {
    Geometry::Rect(Rect { min: Point { x: 0, y: 0 }, max: Point { x: size, y: size } })
}

/// Cells with a layout of `shapes` rectangles each, and the last of the layouts.
fn design(cells: usize, shapes: usize) -> Result<(Database, ViewId)> {
    let mut database = Database::new()?;
    let library = database.create_library("lib")?;
    let mut last = ViewId(0);
    for index in 0..cells {
        let cell = database.create_cell(library, &format!("cell_{index}"))?;
        last = database.add_view(cell, ViewKind::Layout)?;
        for size in 1..=shapes {
            database.insert_shape(last, LayerId(1), square(size as i64))?;
        }
    }
    Ok((database, last))
}

/// Save a design for the first time, after a change to one view and without a change, and open it again.
fn work_on(cells: usize, shapes: usize) -> Result<()> {
    println!("{cells} cells with {shapes} shapes each");
    let (first, view) = design(cells, shapes)?;
    let mut second = first.clone();
    second.insert_shape(view, LayerId(2), square(7))?;
    let mut third = second.clone();
    third.insert_shape(view, LayerId(2), square(8))?;

    let dir = Scratch::new(&format!("{cells}-{shapes}"));
    let manifest = ProjectManifest { name: "scale".into(), schema_version: SCHEMA_VERSION, created_with: "siliconcraft test".into() };
    create(&dir.0, &manifest)?;
    let (project, empty, _) = load_with_technology(&dir.0)?;
    let mut saved = SavedDesign::new(empty);
    timed("first save", || save_checked(&dir.0, &project, &mut saved, &first))?;
    // A virus scanner reads new files when they are first opened again, so this save waits for it.
    timed("save right after it, with a change to one cell", || save_checked(&dir.0, &project, &mut saved, &second))?;
    timed("save after another change to one cell", || save_checked(&dir.0, &project, &mut saved, &third))?;
    timed("save without a change", || save_checked(&dir.0, &project, &mut saved, &third))?;
    let (_, opened, _) = timed("open", || load_with_technology(&dir.0))?;
    assert_eq!(opened, third);
    Ok(())
}

#[test]
#[ignore = "prints times"]
fn many_cells_with_a_few_shapes() -> Result<()> {
    match from_environment("CELLS") {
        Some(cells) => work_on(cells, 4),
        None => [100, 1_000, 10_000].into_iter().try_for_each(|cells| work_on(cells, 4)),
    }
}

#[test]
#[ignore = "prints times"]
fn one_view_with_many_shapes() -> Result<()> {
    work_on(1, from_environment("SHAPES").unwrap_or(1_000_000))
}
