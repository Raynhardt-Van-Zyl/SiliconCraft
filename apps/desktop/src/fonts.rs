//! A font for the window, from the fonts of the system. SiliconCraft brings none of its own.

use std::fs::File;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use eframe::egui::epaint::text::{FallbackRequest, FontInsert, Fonts, TextOptions};
use eframe::egui::{FontData, FontDefinitions, FontFamily, FontId};

use crate::{Refusal, Result};

const WHAT: &str = "desktop::fonts";
const NAME: &str = "interface";
/// The largest font file that is read.
const MAX_FONT_BYTES: u64 = 64 << 20;

/// Fonts that come with the systems the app runs on, in order of preference.
pub(crate) fn system_fonts() -> Vec<PathBuf> {
    let windows = std::env::var_os("SystemRoot").map_or_else(|| PathBuf::from("C:/Windows"), PathBuf::from).join("Fonts");
    let mut files: Vec<PathBuf> = Vec::new();
    if cfg!(windows) {
        files.extend(["segoeui.ttf", "arial.ttf", "tahoma.ttf"].map(|name| windows.join(name)));
    } else if cfg!(target_os = "macos") {
        files.extend(["SFNS.ttf", "Helvetica.ttc", "Supplemental/Arial.ttf"].map(|name| Path::new("/System/Library/Fonts").join(name)));
    } else {
        // The folders of Debian, Fedora and Arch.
        for folders in [
            ["truetype/dejavu/DejaVuSans.ttf", "dejavu-sans-fonts/DejaVuSans.ttf", "TTF/DejaVuSans.ttf"],
            [
                "truetype/liberation/LiberationSans-Regular.ttf",
                "liberation-sans-fonts/LiberationSans-Regular.ttf",
                "liberation/LiberationSans-Regular.ttf",
            ],
            ["truetype/noto/NotoSans-Regular.ttf", "google-noto/NotoSans-Regular.ttf", "noto/NotoSans-Regular.ttf"],
        ] {
            files.extend(folders.map(|name| Path::new("/usr/share/fonts").join(name)));
        }
    }
    files
}

/// Read a font file, and check that the interface can use it.
fn load(file: &Path) -> std::result::Result<FontData, String> {
    let mut bytes = Vec::new();
    let opened = File::open(file).map_err(|error| error.to_string())?;
    opened.take(MAX_FONT_BYTES + 1).read_to_end(&mut bytes).map_err(|error| error.to_string())?;
    if bytes.len() as u64 > MAX_FONT_BYTES {
        return Err(format!("larger than {MAX_FONT_BYTES} bytes"));
    }
    let data = FontData::from_owned(bytes);
    // A font of the definitions stops the program if it is damaged. One that a provider offers is refused, so
    // each file is offered to fonts that nothing else uses first.
    let offered = data.clone();
    let provider = move |_: &FallbackRequest<'_>| Some(FontInsert::new(NAME, offered.clone(), Vec::new()));
    let mut fonts = Fonts::new(TextOptions::default(), FontDefinitions::empty()).with_font_providers(vec![Arc::new(provider)]);
    let font = FontId::proportional(14.0);
    match (' '..='~').chain(['\u{b5}']).find(|&character| !fonts.has_glyph(&font, character)) {
        Some(character) => Err(format!("not a font with the letter {character:?}")),
        None => Ok(data),
    }
}

/// The first of some files that can be used for all text. The file that the user chose comes first and is not
/// replaced by another one.
pub(crate) fn choose(chosen: Option<&Path>, system: &[PathBuf]) -> Result<FontDefinitions> {
    let mut tried = Vec::new();
    let candidates: Vec<&Path> = match chosen {
        Some(file) => vec![file],
        None => system.iter().map(PathBuf::as_path).collect(),
    };
    for file in candidates {
        match load(file) {
            Ok(data) => {
                let mut fonts = FontDefinitions::empty();
                fonts.font_data.insert(NAME.into(), data.into());
                for family in [FontFamily::Proportional, FontFamily::Monospace] {
                    fonts.families.insert(family, vec![NAME.into()]);
                }
                return Ok(fonts);
            }
            Err(reason) => tried.push(format!("{} ({reason})", file.display())),
        }
    }
    let reason = format!("no font for the window was found. Tried: {}. Name a TrueType or OpenType file with --font", tried.join(", "));
    Err(Refusal::unsupported(WHAT, reason))
}

#[cfg(test)]
mod tests;
