//! The command line.

use std::ffi::{OsStr, OsString};
use std::path::PathBuf;

use siliconcraft_geometry::{Point, Rect};
use siliconcraft_rendering::Theme;

use crate::{Refusal, Result};

const WHAT: &str = "desktop::parse_args";

pub(crate) const HELP: &str = "\
SiliconCraft: look at the layouts of a project

Usage: siliconcraft <project> [options]

  --pdk <folder>        The process design kit of the project, for the names and the order of its layers
  --library <name>      Open a layout of this library
  --cell <name>         Open the layout of this cell
  --theme <dark|light>  The colours to start with. Default: dark
  --font <file>         A TrueType or OpenType font for all text, instead of one of the system
  --picture <file.png>  Write a picture and open no window. Needs no display. Never replaces a file
  --size <W>x<H>        The size of the picture in pixels. Default: 1024x768
  --area <x0>,<y0>,<x1>,<y1>
                        The area to show in the picture, in nanometres. Default: the whole layout
  --help                Show this text
  --version             Show the version of the program

In the window: drag to move, turn the wheel to zoom at the pointer, click a shape to select it, and click again
for the one below it. The arrow keys move, + and - zoom, F shows everything and Esc clears the selection.

The window shows the project as it was when it was opened, and changes nothing in it. Opening a project
finishes a save that was interrupted, which can write to the project folder.

Exit codes: 0 when the window was closed or the picture shows everything. 2 when the picture was written and
something is missing in it, which the output names. 1 when nothing was done.
";

/// What the person who starts the program asks for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Request {
    Help,
    Version,
    Show(Box<Options>),
}

/// Which project to show, and how.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Options {
    pub project: PathBuf,
    /// The installed package that the project is bound to.
    pub pdk: Option<PathBuf>,
    pub library: Option<String>,
    pub cell: Option<String>,
    pub theme: Theme,
    pub font: Option<PathBuf>,
    /// Write a picture and open no window.
    pub picture: Option<PictureOptions>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PictureOptions {
    pub file: PathBuf,
    /// Width and height in pixels.
    pub size: (u32, u32),
    /// In nanometres. `None` is the whole layout.
    pub area: Option<Rect>,
}

fn refuse<T>(reason: String) -> Result<T> {
    Err(Refusal::invalid(WHAT, format!("{reason}. Use --help for usage")))
}

/// Cut `--name=value` in two.
fn split(arg: &OsStr) -> (Option<&str>, Option<OsString>) {
    match arg.to_str().map(|text| (text, text.split_once('='))) {
        Some((_, Some((name, value)))) if name.starts_with("--") => (Some(name), Some(value.into())),
        Some((text, _)) => (Some(text), None),
        // A path that is not Unicode has to be an argument of its own.
        None => (None, None),
    }
}

/// Parse the arguments, excluding the executable name. No argument at all is a request for help. The first of
/// `--help` and `--version` ends the reading, so nothing after it is looked at.
pub fn parse_args(args: &[OsString]) -> Result<Request> {
    if args.is_empty() {
        return Ok(Request::Help);
    }
    const NAMES: [&str; 8] = ["--pdk", "--library", "--cell", "--theme", "--font", "--picture", "--size", "--area"];
    let mut values: [Option<OsString>; NAMES.len()] = Default::default();
    let mut project: Option<PathBuf> = None;
    let mut options_ended = false;
    let mut args = args.iter();
    while let Some(arg) = args.next() {
        if options_ended || !arg.as_encoded_bytes().starts_with(b"-") {
            if arg.is_empty() || project.replace(PathBuf::from(arg)).is_some() {
                return refuse(format!("unexpected argument {arg:?}: there is one project"));
            }
            continue;
        }
        let (name, joined) = split(arg);
        match name {
            Some("--") => {
                options_ended = true;
                continue;
            }
            Some("--help" | "-h") if joined.is_none() => return Ok(Request::Help),
            Some("--version") if joined.is_none() => return Ok(Request::Version),
            _ => {}
        }
        let Some(position) = NAMES.iter().position(|&known| Some(known) == name) else {
            return refuse(format!("unknown option {arg:?}"));
        };
        // The coordinates of an area can start with a sign, so only two of them mean an option.
        let value = joined.or_else(|| args.next().filter(|value| !value.as_encoded_bytes().starts_with(b"--")).cloned());
        let Some(value) = value.filter(|value| !value.is_empty()) else {
            return refuse(format!("{} needs a value", NAMES[position]));
        };
        if values[position].replace(value).is_some() {
            return refuse(format!("{} is given more than once", NAMES[position]));
        }
    }
    let [pdk, library, cell, theme, font, picture, size, area] = values;
    let Some(project) = project else {
        return refuse("a project folder is required".into());
    };
    let text = |name: &str, value: Option<OsString>| {
        value.map(|value| value.into_string().or_else(|value| refuse(format!("{name} {value:?} is not Unicode text")))).transpose()
    };
    let theme = match text("--theme", theme)?.as_deref() {
        None | Some("dark") => Theme::Dark,
        Some("light") => Theme::Light,
        Some(other) => return refuse(format!("--theme is dark or light, not {other:?}")),
    };
    let size = text("--size", size)?.map(|size| parse_size(&size)).transpose()?;
    let area = text("--area", area)?.map(|area| parse_area(&area)).transpose()?;
    let picture = match picture {
        Some(file) => Some(PictureOptions { file: file.into(), size: size.unwrap_or((1024, 768)), area }),
        None if size.is_some() || area.is_some() => return refuse("--size and --area need --picture".into()),
        None => None,
    };
    Ok(Request::Show(Box::new(Options {
        project,
        pdk: pdk.map(PathBuf::from),
        library: text("--library", library)?,
        cell: text("--cell", cell)?,
        theme,
        font: font.map(PathBuf::from),
        picture,
    })))
}

fn parse_size(text: &str) -> Result<(u32, u32)> {
    let size = text.split_once('x').and_then(|(width, height)| Some((width.parse().ok()?, height.parse().ok()?)));
    match size {
        Some(size @ (1.., 1..)) => Ok(size),
        _ => refuse(format!("--size is a width and a height in pixels, as 1024x768, and not {text:?}")),
    }
}

fn parse_area(text: &str) -> Result<Rect> {
    let numbers: Vec<Option<i64>> = text.split(',').map(|number| number.trim().parse().ok()).collect();
    match numbers[..] {
        [Some(x0), Some(y0), Some(x1), Some(y1)] => Ok(Rect::from_corners(Point { x: x0, y: y0 }, Point { x: x1, y: y1 })),
        _ => refuse(format!("--area is two corners in whole nanometres, as 0,0,5000,2000, and not {text:?}")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn request(args: &[&str]) -> Result<Request> {
        parse_args(&args.iter().map(OsString::from).collect::<Vec<_>>())
    }

    fn parse(args: &[&str]) -> Result<Options> {
        match request(args)? {
            Request::Show(options) => Ok(*options),
            other => panic!("{args:?}: {other:?}"),
        }
    }

    #[test]
    fn every_option_is_read_in_both_forms() -> Result<()> {
        let expected = Options {
            project: "chip".into(),
            pdk: Some("kit".into()),
            library: Some("a=b".into()),
            cell: Some("top".into()),
            theme: Theme::Light,
            font: Some("f.ttf".into()),
            picture: Some(PictureOptions {
                file: "out.png".into(),
                size: (640, 480),
                area: Some(Rect { min: Point { x: -10, y: -20 }, max: Point { x: 30, y: 40 } }),
            }),
        };
        let apart = ["--pdk", "kit", "chip", "--library", "a=b", "--cell", "top", "--theme", "light", "--font", "f.ttf"];
        let picture = ["--picture", "out.png", "--size", "640x480", "--area", "-10,40,30,-20"];
        assert_eq!(parse(&[&apart[..], &picture].concat())?, expected);
        let joined = [
            "chip",
            "--pdk=kit",
            "--library=a=b",
            "--cell=top",
            "--theme=light",
            "--font=f.ttf",
            "--picture=out.png",
            "--size=640x480",
            "--area=-10,-20,30,40",
        ];
        assert_eq!(parse(&joined)?, expected);
        for odd in ["--odd", "--version"] {
            let plain = parse(&["--", odd])?;
            assert_eq!((plain.project, plain.theme, plain.picture), (odd.into(), Theme::Dark, None));
        }
        let default = parse(&["chip", "--picture", "a.png"])?.picture;
        assert_eq!(default.map(|picture| (picture.size, picture.area)), Some(((1024, 768), None)));
        Ok(())
    }

    #[test]
    fn help_and_the_version_come_before_everything_that_follows_them() -> Result<()> {
        for args in [&[][..], &["--help"], &["-h"], &["chip", "--pdk", "x", "--help"], &["--help", "--version", "--zoom"]] {
            assert_eq!(request(args)?, Request::Help);
        }
        for args in [&["--version"][..], &["chip", "--pdk", "x", "--version"], &["--version", "--help", "--zoom"]] {
            assert_eq!(request(args)?, Request::Version);
        }
        for name in ["--pdk", "--library", "--cell", "--theme", "--font", "--picture", "--size", "--area", "--help", "--version"] {
            assert!(HELP.contains(name), "{name}");
        }
        assert!(HELP.lines().all(|line| line.len() <= 120));
        Ok(())
    }

    #[test]
    fn a_wrong_command_line_says_what_is_wrong() {
        for (args, reason) in [
            (&["--cell", "a"][..], "a project folder is required"),
            (&["a", "b"], "unexpected argument \"b\""),
            (&["a", ""], "unexpected argument"),
            (&["a", "--zoom", "3"], "unknown option \"--zoom\""),
            (&["--zoom", "--version"], "unknown option \"--zoom\""),
            (&["--version=1"], "unknown option \"--version=1\""),
            (&["a", "--cell", "--version"], "--cell needs a value"),
            (&["a", "-x"], "unknown option"),
            (&["a", "--cell"], "--cell needs a value"),
            (&["a", "--cell="], "--cell needs a value"),
            (&["a", "--cell", "--pdk", "b"], "--cell needs a value"),
            (&["a", "--cell", "b", "--cell=c"], "more than once"),
            (&["a", "--theme", "blue"], "dark or light"),
            (&["a", "--size", "5x5"], "need --picture"),
            (&["a", "--picture", "p", "--size", "0x5"], "--size is"),
            (&["a", "--picture", "p", "--size", "5"], "--size is"),
            (&["a", "--picture", "p", "--area", "1,2,3"], "--area is"),
            (&["a", "--picture", "p", "--area", "1,2,3,4.5"], "--area is"),
        ] {
            let refusal = parse(args).err().map(|refusal| refusal.to_string()).unwrap_or_default();
            assert!(refusal.contains(reason), "{args:?}: {refusal}");
        }
    }
}
