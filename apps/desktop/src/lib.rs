//! The desktop app: a window that shows the layouts of a project
//!
//! - Design: DESIGN_SPEC.md §13
//! - Milestone: M1
//! - Reuse: Plain egui for now. DESIGN_SPEC.md §5.4 plans SolidCraft's shared interface crates, and docs/adr/0004-desktop-interface.md says what a switch would touch.
//! - Reuse: Do not use `solidcraft-look`: its icon artwork is under the SolidCraft Brand Licence. SiliconCraft installs its own icon set into the UI kit.
//!
//! **Status: partly implemented.** `siliconcraft <project>` shows a layout with everything placed in it, and
//! `--picture` writes the same drawing to a PNG file. It is read only. The schematic, simulation, waveform and
//! verification workspaces are not there yet.
//!
//! What a layout looks like, and everything that the window remembers, is in `siliconcraft-rendering`. This
//! crate has the command line, the font and the widgets.

use std::any::Any;
use std::ffi::OsString;
use std::fs::{self, OpenOptions};
use std::io::{self, Write};
use std::panic::{self, AssertUnwindSafe};
use std::path::Path;
use std::process::ExitCode;
use std::sync::atomic::{AtomicBool, Ordering};

use eframe::egui;
use siliconcraft_engine::Session;
pub use siliconcraft_refusal::{Refusal, Result};
use siliconcraft_rendering::{Viewer, shown_text};

mod args;
mod fonts;
#[cfg(test)]
mod test_font;
mod ui;

pub use args::{Options, PictureOptions, Request, parse_args};
pub use ui::{App, show};

/// The name of the program, which is not that of its package, and its version.
const VERSION: &str = concat!("siliconcraft ", env!("CARGO_PKG_VERSION"));

/// The exit code for a picture in which something is missing.
const INCOMPLETE: u8 = 2;

/// Run the app with its arguments, excluding the executable name.
pub fn run_os(args: &[OsString]) -> Result<ExitCode> {
    let options = match parse_args(args)? {
        Request::Show(options) => options,
        Request::Help => {
            print(args::HELP.trim_end());
            return Ok(ExitCode::SUCCESS);
        }
        Request::Version => {
            print(VERSION);
            return Ok(ExitCode::SUCCESS);
        }
    };
    if let Some(picture) = &options.picture {
        // Before any work, and once more when the file is made.
        if fs::symlink_metadata(&picture.file).is_ok() {
            return Err(taken(&picture.file));
        }
    }
    let session = match &options.pdk {
        Some(pdk) => Session::open_with_pdk(&options.project, pdk)?,
        None => Session::open(&options.project)?,
    };
    let summary = session.summary()?;
    let technology = if options.pdk.is_some() { Some(session.technology()?.clone()) } else { None };
    let (width, height) = options.picture.as_ref().map_or((1024, 768), |picture| picture.size);
    let mut viewer = Viewer::new(session.database()?.clone(), summary.technology, technology, width, height)?;
    drop(session);
    viewer.set_theme(options.theme);
    let layout = viewer.choose(options.library.as_deref(), options.cell.as_deref())?;
    if let Some(layout) = layout {
        viewer.open(layout)?;
    }
    match &options.picture {
        Some(picture) => write_picture(&mut viewer, picture),
        None => {
            let fonts = fonts::choose(options.font.as_deref(), &fonts::system_fonts())?;
            open_window(viewer, summary.name, fonts)
        }
    }
}

/// Write a line. Nothing useful can be done if nobody reads it.
fn print(text: &str) {
    let _ = writeln!(io::stdout().lock(), "{text}");
}

fn taken(file: &Path) -> Refusal {
    Refusal::conflict("desktop::picture", format!("{} exists already, and a picture never replaces a file", file.display()))
}

fn write_picture(viewer: &mut Viewer, options: &PictureOptions) -> Result<ExitCode> {
    const WHAT: &str = "desktop::picture";
    if let Some(area) = &options.area {
        viewer.show_area(area)?;
    }
    let bytes = match viewer.picture()? {
        Some((_, picture)) => picture.to_png()?,
        None => return Err(Refusal::invalid(WHAT, viewer.message().unwrap_or_else(|| "no layout is open".into()))),
    };
    let mut file = OpenOptions::new().write(true).create_new(true).open(&options.file).map_err(|error| match error.kind() {
        io::ErrorKind::AlreadyExists => taken(&options.file),
        _ => Refusal::io(WHAT, format!("{}: {error}", options.file.display())),
    })?;
    if let Err(error) = file.write_all(&bytes).and_then(|()| file.sync_all()) {
        // Half a picture is of no use, and this file is a new one.
        drop(file);
        let _ = fs::remove_file(&options.file);
        return Err(Refusal::io(WHAT, format!("{}: {error}", options.file.display())));
    }
    let (width, height) = options.size;
    let place = viewer.open_entry().map(|entry| format!("library {:?}, cell {:?}", entry.library, entry.cell)).unwrap_or_default();
    print(&format!("Wrote {}: {place}, {width} x {height} pixels of {}", options.file.display(), viewer.pixel_text()));
    let has_labels = !viewer.labels()?.labels.is_empty();
    // Not a larger mark: that would keep its size in pixels at every zoom, and in a picture of a large cell the
    // marks would cover the layout.
    let texts =
        "A label is one pixel in a picture, in the colour of its layer, and cannot be seen inside a shape of that layer. The window shows the texts.";
    let texts = has_labels.then(|| texts.to_owned());
    for text in viewer.message().into_iter().chain(viewer.sentences()).chain(texts).chain(viewer.pdk_note()) {
        print(&text);
    }
    Ok(if viewer.shows_everything() { ExitCode::SUCCESS } else { ExitCode::from(INCOMPLETE) })
}

fn open_window(viewer: Viewer, project: String, fonts: egui::FontDefinitions) -> Result<ExitCode> {
    let options = eframe::NativeOptions {
        // Without an icon of its own eframe shows the one of egui.
        viewport: egui::ViewportBuilder::default().with_inner_size([1280.0, 800.0]).with_icon(egui::IconData::default()),
        ..Default::default()
    };
    let started = AtomicBool::new(false);
    let title = window_title(&project);
    let create = |context: &eframe::CreationContext<'_>| -> std::result::Result<Box<dyn eframe::App>, Box<dyn std::error::Error + Send + Sync>> {
        context.egui_ctx.set_fonts(fonts);
        started.store(true, Ordering::Relaxed);
        Ok(Box::new(App::new(viewer, project)))
    };
    // Without a usable display eframe returns an error, or it panics when there is no OpenGL configuration.
    // Both are the same to the reader, who gets one sentence and no backtrace.
    let hook = panic::take_hook();
    panic::set_hook(Box::new(|_| {}));
    let outcome = panic::catch_unwind(AssertUnwindSafe(|| eframe::run_native(&title, options, Box::new(create))));
    panic::set_hook(hook);
    let reason = match outcome {
        Ok(Ok(())) => return Ok(ExitCode::SUCCESS),
        Ok(Err(error)) => error.to_string(),
        Err(panic) => panic_text(panic.as_ref()),
    };
    Err(window_refusal(started.load(Ordering::Relaxed), &reason))
}

/// The name is escaped, because X11 ends the program for a title with a zero character.
fn window_title(project: &str) -> String {
    format!("{} - SiliconCraft", shown_text(project, |_| true))
}

fn panic_text(panic: &(dyn Any + Send)) -> String {
    let text = panic.downcast_ref::<&str>().map(|text| (*text).to_owned()).or_else(|| panic.downcast_ref::<String>().cloned());
    text.unwrap_or_else(|| "an unknown error".into())
}

fn window_refusal(started: bool, reason: &str) -> Refusal {
    const WHAT: &str = "desktop::window";
    if started {
        return Refusal::tool(WHAT, format!("the window stopped: {reason}. The project is unchanged"));
    }
    let needs = "It needs a display and OpenGL 2.0 or later. --picture writes a picture without them";
    Refusal::unsupported(WHAT, format!("no window could be opened: {reason}. {needs}"))
}

#[cfg(test)]
mod tests;
