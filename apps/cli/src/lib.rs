//! The command line: every workflow headless and scriptable (MVP step 11)
//!
//! - Design: DESIGN_SPEC.md §19
//! - Milestone: M0
//!
//! Create, inspect or edit a native project folder using the shared engine.

use siliconcraft_engine::{Command, GdsLayer, LayerId, Origin, ProjectSummary, Session, Transaction};
pub use siliconcraft_refusal::{Refusal, Result};
use std::collections::BTreeMap;
use std::ffi::{OsStr, OsString};
use std::fs::{self, File};
use std::io::{self, Write};
use std::path::{Path, PathBuf};

const HELP: &str = "\
Usage
  siliconcraft-cli new <dir> [--name <name>] [--pdk <dir>] [--json]
  siliconcraft-cli info <dir> [--json]
  siliconcraft-cli add-library <dir> <name> [--json]
  siliconcraft-cli export-gds <dir> <cell> <file> --library <name>
      [--gds-library <name>] [--layer-map <native-id>=<layer>/<datatype>]... [--json]
  siliconcraft-cli --help

The directory name is used as the project name unless --name is supplied.
Loading an installed PDK is planned.
GDSII export requires a new output file and a mapping for every native layer in use.
The GDSII library name defaults to the selected native library name.
";

/// A CLI command.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CliCommand {
    New {
        dir: PathBuf,
        name: Option<String>,
        pdk: Option<PathBuf>,
        json: bool,
    },
    Info {
        dir: PathBuf,
        json: bool,
    },
    AddLibrary {
        dir: PathBuf,
        name: String,
        json: bool,
    },
    Help,
    ImportGds {
        dir: PathBuf,
        file: PathBuf,
    },
    ExportGds {
        dir: PathBuf,
        cell: String,
        file: PathBuf,
        library: String,
        gds_library: Option<String>,
        layer_map: BTreeMap<LayerId, GdsLayer>,
        json: bool,
    },
    Drc {
        dir: PathBuf,
        cell: String,
    },
    Lvs {
        dir: PathBuf,
        cell: String,
    },
    Simulate {
        dir: PathBuf,
        testbench: String,
    },
    Tools,
}

#[derive(PartialEq, Eq)]
enum Subcommand {
    New,
    Info,
    AddLibrary,
    ExportGds,
}

/// Parse arguments, excluding the executable name.
pub fn parse_args(args: &[String]) -> Result<CliCommand> {
    parse(args.iter().map(OsStr::new))
}

fn parse<'a>(mut args: impl Iterator<Item = &'a OsStr>) -> Result<CliCommand> {
    const WHAT: &str = "cli::parse_args";

    let Some(command) = args.next() else {
        return Ok(CliCommand::Help);
    };
    let subcommand = match command.to_str() {
        Some("new") => Subcommand::New,
        Some("info") => Subcommand::Info,
        Some("add-library") => Subcommand::AddLibrary,
        Some("export-gds") => Subcommand::ExportGds,
        Some("help" | "--help" | "-h") => return Ok(CliCommand::Help),
        Some("import-gds" | "drc" | "lvs" | "simulate" | "tools") => {
            return Err(Refusal::unsupported(WHAT, format!("{command:?} is planned")));
        }
        _ => return Err(Refusal::invalid(WHAT, format!("unknown command {command:?}. Use --help for usage."))),
    };

    let mut dir = None;
    let mut name = None;
    let mut pdk = None;
    let mut file = None;
    let mut library = None;
    let mut gds_library = None;
    let mut layer_map = BTreeMap::new();
    let mut json = false;
    let mut positional_only = false;

    while let Some(arg) = args.next() {
        let option = if positional_only { None } else { arg.to_str() };
        match option {
            Some("--") => positional_only = true,
            Some("--help" | "-h") => return Ok(CliCommand::Help),
            Some("--json") => json = true,
            Some("--name") if subcommand == Subcommand::New && name.is_none() => name = Some(text_option(&mut args, "--name")?.to_owned()),
            Some("--pdk") if subcommand == Subcommand::New && pdk.is_none() => pdk = Some(PathBuf::from(option_value(&mut args, "--pdk")?)),
            Some("--library") if subcommand == Subcommand::ExportGds && library.is_none() => {
                library = Some(text_option(&mut args, "--library")?.to_owned());
            }
            Some("--gds-library") if subcommand == Subcommand::ExportGds && gds_library.is_none() => {
                gds_library = Some(text_option(&mut args, "--gds-library")?.to_owned());
            }
            Some("--layer-map") if subcommand == Subcommand::ExportGds => {
                let (native, target) = parse_layer_map(text_option(&mut args, "--layer-map")?)?;
                if layer_map.insert(native, target).is_some() {
                    return Err(Refusal::invalid(WHAT, format!("native layer {} is mapped more than once", native.0)));
                }
            }
            _ if !positional_only && arg.as_encoded_bytes().starts_with(b"-") => {
                return Err(Refusal::invalid(WHAT, format!("unexpected option {arg:?}. Use --help for usage.")));
            }
            _ if dir.is_none() => dir = Some(PathBuf::from(arg)),
            _ if subcommand == Subcommand::AddLibrary && name.is_none() => {
                name = Some(arg.to_str().ok_or_else(|| Refusal::invalid(WHAT, "the library name must be valid UTF-8"))?.to_owned());
            }
            _ if subcommand == Subcommand::ExportGds && name.is_none() => {
                name = Some(arg.to_str().ok_or_else(|| Refusal::invalid(WHAT, "the cell name must be valid UTF-8"))?.to_owned());
            }
            _ if subcommand == Subcommand::ExportGds && file.is_none() => file = Some(PathBuf::from(arg)),
            _ => return Err(Refusal::invalid(WHAT, format!("unexpected argument {arg:?}. Use --help for usage."))),
        }
    }

    let dir = dir.ok_or_else(|| Refusal::invalid(WHAT, "a project folder is required. Use --help for usage."))?;
    match subcommand {
        Subcommand::New => Ok(CliCommand::New { dir, name, pdk, json }),
        Subcommand::Info => Ok(CliCommand::Info { dir, json }),
        Subcommand::AddLibrary => {
            let name = name.ok_or_else(|| Refusal::invalid(WHAT, "a library name is required. Use --help for usage."))?;
            Ok(CliCommand::AddLibrary { dir, name, json })
        }
        Subcommand::ExportGds => {
            let cell = name.ok_or_else(|| Refusal::invalid(WHAT, "a cell name is required. Use --help for usage."))?;
            let file = file.ok_or_else(|| Refusal::invalid(WHAT, "an output file is required. Use --help for usage."))?;
            let library = library.ok_or_else(|| Refusal::invalid(WHAT, "--library is required to select a cell's library"))?;
            Ok(CliCommand::ExportGds { dir, cell, file, library, gds_library, layer_map, json })
        }
    }
}

fn option_value<'a>(args: &mut impl Iterator<Item = &'a OsStr>, option: &str) -> Result<&'a OsStr> {
    args.next()
        .filter(|value| !value.as_encoded_bytes().starts_with(b"--"))
        .ok_or_else(|| Refusal::invalid("cli::parse_args", format!("{option} requires a value")))
}

fn text_option<'a>(args: &mut impl Iterator<Item = &'a OsStr>, option: &str) -> Result<&'a str> {
    option_value(args, option)?.to_str().ok_or_else(|| Refusal::invalid("cli::parse_args", format!("{option} must be valid UTF-8")))
}

fn parse_layer_map(value: &str) -> Result<(LayerId, GdsLayer)> {
    let invalid = || Refusal::invalid("cli::parse_args", format!("layer mapping {value:?} must use decimal <native-id>=<layer>/<datatype>"));
    let (native, pair) = value.split_once('=').ok_or_else(invalid)?;
    let (layer, datatype) = pair.split_once('/').ok_or_else(invalid)?;
    Ok((
        LayerId(native.parse().map_err(|_| invalid())?),
        GdsLayer { layer: layer.parse().map_err(|_| invalid())?, datatype: datatype.parse().map_err(|_| invalid())? },
    ))
}

fn write_new_export(file: &Path, bytes: &[u8]) -> Result<()> {
    const WHAT: &str = "cli::export_gds";
    let mut output = File::create_new(file).map_err(|error| {
        if error.kind() == io::ErrorKind::AlreadyExists {
            Refusal::invalid(WHAT, format!("{} already exists. Choose a new output file.", file.display()))
        } else {
            Refusal::io(WHAT, format!("{}: {error}", file.display()))
        }
    })?;
    if let Err(error) = output.write_all(bytes).and_then(|()| output.sync_all()) {
        drop(output);
        let reason = match fs::remove_file(file) {
            Ok(()) => error.to_string(),
            Err(cleanup) if cleanup.kind() == io::ErrorKind::NotFound => error.to_string(),
            Err(cleanup) => format!("{error}. Could not remove the incomplete output ({cleanup})"),
        };
        return Err(Refusal::io(WHAT, format!("{}: {reason}", file.display())));
    }
    Ok(())
}

fn project_name(dir: &Path) -> Result<String> {
    const WHAT: &str = "cli::project_name";
    let path = std::path::absolute(dir).map_err(|error| Refusal::io(WHAT, format!("{}: {error}", dir.display())))?;
    path.file_name()
        .and_then(OsStr::to_str)
        .map(str::to_owned)
        .ok_or_else(|| Refusal::invalid(WHAT, "this folder has no UTF-8 name. Supply --name to name the project."))
}

fn summary_json(summary: &ProjectSummary) -> String {
    serde_json::json!({
        "name": summary.name,
        "revision": summary.revision.0,
        "technology": summary.technology,
        "libraries": summary.libraries,
    })
    .to_string()
}

fn summary_text(summary: &ProjectSummary) -> String {
    let technology = match &summary.technology {
        Some(lock) => format!("{} {} (SHA-256 {})", lock.name, lock.version, lock.sha256),
        None => "none".to_owned(),
    };
    let libraries = if summary.libraries.is_empty() { "none".to_owned() } else { summary.libraries.join(", ") };
    format!("Project {}\nRevision {}\nTechnology {technology}\nLibraries {libraries}", summary.name, summary.revision.0)
}

/// Run a command and write its result to standard output.
pub fn execute(command: &CliCommand) -> Result<()> {
    let output = match command {
        CliCommand::New { dir, name, pdk, json } => {
            let name = match name {
                Some(name) => name.clone(),
                None => project_name(dir)?,
            };
            let session = Session::create(dir, &name, pdk.as_deref())?;
            if *json { summary_json(&session.summary()?) } else { format!("Created project {name:?} in {}", dir.display()) }
        }
        CliCommand::Info { dir, json } => {
            let summary = Session::open(dir)?.summary()?;
            if *json { summary_json(&summary) } else { summary_text(&summary) }
        }
        CliCommand::AddLibrary { dir, name, json } => {
            let mut session = Session::open(dir)?;
            let base = session.database()?.revision()?;
            session.execute(Transaction {
                label: format!("Add library {name:?}"),
                origin: Origin::Script { name: "siliconcraft-cli".to_owned() },
                base,
                commands: vec![Command::CreateLibrary { name: name.clone() }],
            })?;
            let revision = session.save()?;
            if *json { summary_json(&session.summary()?) } else { format!("Added library {name:?} at revision {}", revision.0) }
        }
        CliCommand::ExportGds { dir, cell, file, library, gds_library, layer_map, json } => {
            let session = Session::open(dir)?;
            let revision = session.database()?.revision()?;
            let gds_library = gds_library.as_deref().unwrap_or(library);
            let bytes = session.export_gds(library, cell, gds_library, layer_map.clone())?;
            write_new_export(file, &bytes)?;
            if *json {
                serde_json::json!({
                    "library": library,
                    "gds_library": gds_library,
                    "cell": cell,
                    "file": file.to_str(),
                    "revision": revision.0,
                    "bytes": bytes.len(),
                })
                .to_string()
            } else {
                format!("Exported cell {cell:?} from library {library:?} at revision {} to {}", revision.0, file.display())
            }
        }
        CliCommand::Help => HELP.trim_end().to_owned(),
        _ => return Err(Refusal::unsupported("cli::execute", "this workflow is planned")),
    };
    writeln!(io::stdout().lock(), "{output}").map_err(|error| Refusal::io("cli::execute", format!("standard output: {error}")))
}

/// Parse and run a command, excluding the executable name.
pub fn run(args: &[String]) -> Result<()> {
    execute(&parse_args(args)?)
}

/// Parse and run native arguments so a project path can contain non-UTF-8 bytes.
pub fn run_os(args: &[OsString]) -> Result<()> {
    execute(&parse(args.iter().map(OsString::as_os_str))?)
}
