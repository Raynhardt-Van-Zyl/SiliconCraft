//! The command line: which project to serve and what the agent may do with it.

use std::ffi::OsString;
use std::fs;
use std::path::PathBuf;

use crate::{Refusal, Result};

/// What the person who starts the program asks for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Request {
    Help,
    Version,
    Serve(Options),
}

/// What the person who starts the server allows.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Options {
    pub project: PathBuf,
    /// The installed package that the project is bound to.
    pub pdk: Option<PathBuf>,
    /// Whether the agent may change and save the design.
    pub edit: bool,
    /// Where the agent may write new files.
    pub exports: Option<PathBuf>,
}

/// Parse the arguments, excluding the executable name. The first of `--help` and `--version` ends the reading, so
/// nothing after it is looked at.
pub fn parse_args(args: &[OsString]) -> Result<Request> {
    const WHAT: &str = "mcp::parse_args";
    let (mut project, mut pdk, mut exports) = (None, None, None);
    let mut edit = false;
    let mut options_ended = false;
    let mut args = args.iter();
    while let Some(arg) = args.next() {
        let option = if options_ended { None } else { arg.to_str() };
        let folder = match option {
            Some("--") => {
                options_ended = true;
                continue;
            }
            Some("--help" | "-h") => return Ok(Request::Help),
            Some("--version") => return Ok(Request::Version),
            Some("--edit") => {
                edit = true;
                continue;
            }
            Some("--pdk") => &mut pdk,
            Some("--export-dir") => &mut exports,
            _ if !options_ended && arg.as_encoded_bytes().starts_with(b"-") => {
                return Err(Refusal::invalid(WHAT, format!("unknown option {arg:?}. Use --help for usage.")));
            }
            _ => {
                if project.replace(PathBuf::from(arg)).is_some() {
                    return Err(Refusal::invalid(WHAT, format!("unexpected argument {arg:?}: a server has one project. Use --help for usage.")));
                }
                continue;
            }
        };
        let value = args.next().filter(|value| !value.as_encoded_bytes().starts_with(b"--") && !value.is_empty());
        let value = value.ok_or_else(|| Refusal::invalid(WHAT, format!("{arg:?} needs a folder")))?;
        if folder.replace(PathBuf::from(value)).is_some() {
            return Err(Refusal::invalid(WHAT, format!("{arg:?} is given more than once")));
        }
    }
    let project = project.ok_or_else(|| Refusal::invalid(WHAT, "a project folder is required. Use --help for usage."))?;
    Ok(Request::Serve(Options { project, pdk, edit, exports }))
}

impl Options {
    /// The export folder, which has to exist, as an absolute path without links.
    pub(crate) fn export_dir(&self) -> Result<Option<PathBuf>> {
        const WHAT: &str = "mcp::export_dir";
        let Some(dir) = &self.exports else {
            return Ok(None);
        };
        let resolved = fs::canonicalize(dir).map_err(|error| Refusal::io(WHAT, format!("{}: {error}", dir.display())))?;
        if !resolved.is_dir() {
            return Err(Refusal::invalid(WHAT, format!("{} is not a folder", dir.display())));
        }
        Ok(Some(resolved))
    }
}
