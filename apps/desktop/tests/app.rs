//! The program as a process. None of these tests gets as far as a window.
#![allow(clippy::unwrap_used)]

use std::collections::BTreeMap;
use std::ffi::OsStr;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::SystemTime;

use eframe::icon_data::from_png_bytes;
use siliconcraft_database::{Database, Geometry, ViewKind};
use siliconcraft_engine::Session;
use siliconcraft_geometry::{Path as WirePath, PathEnd, Point, Rect, Rotation, Transform};
use siliconcraft_pdk::LayerId;

struct Sandbox(PathBuf);

impl Sandbox {
    fn new() -> Self {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let path = std::env::temp_dir().join(format!("siliconcraft-desktop-{}-{}", std::process::id(), NEXT.fetch_add(1, Ordering::Relaxed)));
        fs::create_dir(&path).unwrap();
        Self(path)
    }

    /// Run the app with a picture or an error as the only possible ends. A window would need a font, and the
    /// one that these tests name does not exist.
    fn run(&self, args: &[&str]) -> Output {
        let args = args.iter().map(OsStr::new).chain(["--font", "no-such-font.ttf"].map(OsStr::new));
        Command::new(env!("CARGO_BIN_EXE_siliconcraft")).current_dir(&self.0).args(args).output().unwrap()
    }

    fn project(&self, name: &str, fill: impl FnOnce(&mut Database)) -> PathBuf {
        let folder = self.0.join(name);
        Session::create(&folder, name, None).unwrap();
        let mut design = Database::new().unwrap();
        fill(&mut design);
        siliconcraft_storage::save(&folder, &design).unwrap();
        folder
    }

    fn chip(&self) -> PathBuf {
        self.project("chip", |design| {
            let library = design.create_library("lib").unwrap();
            let pad = design.create_cell(library, "pad").unwrap();
            let view = design.add_view(pad, ViewKind::Layout).unwrap();
            design.insert_shape(view, LayerId(4), rect(0, 0, 100, 100)).unwrap();
            let top = design.create_cell(library, "top").unwrap();
            let view = design.add_view(top, ViewKind::Layout).unwrap();
            design.insert_shape(view, LayerId(4), rect(0, 0, 400, 100)).unwrap();
            design.place_instance(view, pad, "X1", at(300, 200)).unwrap();
        })
    }
}

impl Drop for Sandbox {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn rect(x0: i64, y0: i64, x1: i64, y1: i64) -> Geometry {
    Geometry::Rect(Rect { min: Point { x: x0, y: y0 }, max: Point { x: x1, y: y1 } })
}

fn at(x: i64, y: i64) -> Transform {
    Transform { rotation: Rotation::R0, mirror_x: false, offset: Point { x, y } }
}

fn text(bytes: &[u8]) -> &str {
    std::str::from_utf8(bytes).unwrap()
}

/// The output of a run that ended with this code and wrote no error.
fn answer(output: &Output, code: i32) -> &str {
    assert_eq!((output.status.code(), text(&output.stderr)), (Some(code), ""));
    text(&output.stdout)
}

/// The error of a run that did nothing.
fn error(output: &Output) -> &str {
    assert_eq!((output.status.code(), text(&output.stdout)), (Some(1), ""));
    text(&output.stderr)
}

/// Every file under a folder with its contents and its time.
fn files(folder: &Path) -> BTreeMap<PathBuf, (Vec<u8>, SystemTime)> {
    let mut found = BTreeMap::new();
    for entry in fs::read_dir(folder).unwrap().map(Result::unwrap) {
        let path = entry.path();
        if path.is_dir() {
            found.extend(files(&path));
        } else {
            found.insert(path.clone(), (fs::read(&path).unwrap(), entry.metadata().unwrap().modified().unwrap()));
        }
    }
    found
}

#[test]
fn help_needs_no_project() {
    let sandbox = Sandbox::new();
    let program = || {
        let mut command = Command::new(env!("CARGO_BIN_EXE_siliconcraft"));
        command.current_dir(&sandbox.0);
        command
    };
    for output in [program().output(), program().arg("--help").output()] {
        assert!(answer(&output.unwrap(), 0).contains("Usage: siliconcraft <project>"));
    }
}

#[test]
fn nothing_opens_when_the_request_is_wrong() {
    let sandbox = Sandbox::new();
    sandbox.chip();
    sandbox.project("none", |_| {});
    fs::create_dir(sandbox.0.join("folder")).unwrap();
    for (args, reason) in [
        (&["chip", "--zoom", "2"][..], "unknown option \"--zoom\""),
        (&["nowhere"], "nowhere"),
        (&["folder"], "folder"),
        (&["chip", "--cell", "bottom"], "no layout of a cell \"bottom\""),
        (&["chip", "--library", "other"], "no library \"other\""),
        (&["chip", "--pdk", "folder"], "pdk.toml"),
        (&["chip"], "no-such-font.ttf"),
        (&["none", "--picture", "none.png"], "This project has no layout."),
        (&["chip", "--picture", "nowhere/a.png"], "a.png"),
        (&["chip", "--picture", "a.png", "--size", "9000x10"], "8192"),
    ] {
        let output = sandbox.run(args);
        assert!(error(&output).contains(reason), "{args:?}: {}", error(&output));
        assert!(text(&output.stderr).ends_with('\n') && !text(&output.stderr).contains("panicked"));
    }
    assert!(!sandbox.0.join("a.png").exists() && !sandbox.0.join("none.png").exists());
}

#[test]
fn a_picture_shows_the_layout_and_leaves_the_project_alone() {
    let sandbox = Sandbox::new();
    let project = sandbox.chip();
    let before = files(&project);
    let output = sandbox.run(&["chip", "--picture", "chip.png", "--size", "100x80", "--area", "0,0,400,320"]);
    let said = answer(&output, 0);
    assert!(said.contains("chip.png") && said.contains("library \"lib\", cell \"top\"") && said.contains("100 x 80 pixels"), "{said}");
    assert!(said.contains("no PDK"), "{said}");
    assert_eq!(files(&project), before);

    let bytes = fs::read(sandbox.0.join("chip.png")).unwrap();
    let picture = from_png_bytes(&bytes).unwrap();
    assert_eq!((picture.width, picture.height), (100, 80));
    let pixel = |column: usize, row: usize| &picture.rgba[4 * (100 * row + column)..][..3];
    let ground = pixel(5, 5);
    // The bar at the bottom, the pad at the upper right, and nothing at the upper left.
    assert_ne!(pixel(50, 66), ground);
    assert_ne!(pixel(85, 19), ground);
    assert_eq!(pixel(50, 19), ground);

    let again = sandbox.run(&["chip", "--picture", "chip.png"]);
    assert!(error(&again).contains("exists already"), "{}", error(&again));
    assert_eq!(fs::read(sandbox.0.join("chip.png")).unwrap(), bytes);

    let beside = sandbox.run(&["chip", "--picture", "beside.png", "--area", "5000,5000,6000,6000"]);
    let said = answer(&beside, 0);
    assert!(said.contains("Nothing in this part of the cell.") && !said.contains("Press"), "there are no keys here: {said}");

    let light = sandbox.run(&["chip", "--picture", "light.png", "--cell=pad", "--theme=light"]);
    assert!(answer(&light, 0).contains("1024 x 768 pixels"));
    let light = from_png_bytes(&fs::read(sandbox.0.join("light.png")).unwrap()).unwrap();
    assert_ne!(&light.rgba[..3], ground);
}

#[test]
fn the_exit_code_tells_what_is_missing_from_what_is_approximate() {
    let sandbox = Sandbox::new();
    sandbox.project("sloped", |design| {
        let library = design.create_library("lib").unwrap();
        let cell = design.create_cell(library, "top").unwrap();
        let view = design.add_view(cell, ViewKind::Layout).unwrap();
        let points = vec![Point { x: 0, y: 0 }, Point { x: 3000, y: 1000 }];
        design.insert_shape(view, LayerId(1), Geometry::Path(WirePath { points, width: 200, end: PathEnd::Flush })).unwrap();
        design.insert_shape(view, LayerId(1), Geometry::Label { at: Point { x: 0, y: 0 }, text: "A".into() }).unwrap();
    });
    let output = sandbox.run(&["sloped", "--picture", "sloped.png"]);
    let said = answer(&output, 0);
    assert!(said.contains("1 shape is drawn approximately, with dashed outlines.") && said.contains("Labels are dots"), "{said}");

    sandbox.project("partial", |design| {
        let library = design.create_library("lib").unwrap();
        let device = design.create_cell(library, "device").unwrap();
        let cell = design.create_cell(library, "top").unwrap();
        let view = design.add_view(cell, ViewKind::Layout).unwrap();
        design.insert_shape(view, LayerId(1), rect(0, 0, 100, 100)).unwrap();
        design.place_instance(view, device, "M1", at(0, 0)).unwrap();
    });
    let output = sandbox.run(&["partial", "--picture", "partial.png"]);
    assert!(answer(&output, 2).contains("Placed cells without a layout: device (1)."), "{}", text(&output.stdout));
    assert!(sandbox.0.join("partial.png").exists());
}
