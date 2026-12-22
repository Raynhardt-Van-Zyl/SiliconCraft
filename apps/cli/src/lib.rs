//! The command line: every workflow headless and scriptable (MVP step 11)
//!
//! - Design: DESIGN_SPEC.md §19
//! - Milestone: M0
//!
//! Create, inspect or edit a native project folder using the shared engine.

use siliconcraft_engine::{Command, DrcReport, DrcStatus, GdsLayer, LayerId, Origin, ProjectSummary, Session, Transaction};
pub use siliconcraft_refusal::{Refusal, Result};
use std::collections::BTreeMap;
use std::ffi::{OsStr, OsString};
use std::fs::File;
use std::io::{self, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::ExitCode;

const HELP: &str = "\
Usage
  siliconcraft-cli new <dir> [--name <name>] [--pdk <dir>] [--json]
  siliconcraft-cli info <dir> [--pdk <dir>] [--json]
  siliconcraft-cli add-library <dir> <name> [--json]
  siliconcraft-cli import-gds <dir> <file> --library <name>
      [--layer-map <native-id>=<layer>/<datatype>]... [--json]
  siliconcraft-cli export-gds <dir> <cell> <file> --library <name>
      [--gds-library <name>] [--layer-map <native-id>=<layer>/<datatype>]... [--json]
  siliconcraft-cli drc <dir> <cell> --library <name> --pdk <dir> [--json]
  siliconcraft-cli --help

The directory name is used as the project name unless --name is supplied.
Use new --pdk to bind an installed package and info --pdk to verify its lock.
GDSII import requires an existing destination library and a mapping for every GDSII pair in use.
GDSII export requires a new output file and a mapping for every native layer in use.
The GDSII library name defaults to the selected native library name.
Use --library=<name> for a native library name that starts with --.
DRC checks width, spacing, enclosure, extension and area rules, and names every declared rule it
could not check, with the reason. A rule of the package can allow its two layers to overlap or to
lie apart. DRC then doesn't judge that, and says so.
DRC exits with 0 when all checked rules pass, 2 when a rule is broken or no rule could be checked,
and 1 when the check could not run.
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
    InfoWithPdk {
        dir: PathBuf,
        pdk: PathBuf,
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
        library: String,
        layer_map: BTreeMap<GdsLayer, LayerId>,
        json: bool,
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
        library: String,
        pdk: PathBuf,
        json: bool,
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
    ImportGds,
    ExportGds,
    Drc,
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
        Some("import-gds") => Subcommand::ImportGds,
        Some("export-gds") => Subcommand::ExportGds,
        Some("drc") => Subcommand::Drc,
        Some("help" | "--help" | "-h") => return Ok(CliCommand::Help),
        Some("lvs" | "simulate" | "tools") => {
            return Err(Refusal::unsupported(WHAT, format!("{command:?} is planned")));
        }
        _ => return Err(Refusal::invalid(WHAT, format!("unknown command {command:?}. Use --help for usage."))),
    };

    let is_gds = matches!(subcommand, Subcommand::ImportGds | Subcommand::ExportGds);
    let takes_library = is_gds || subcommand == Subcommand::Drc;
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
            Some("--pdk") if matches!(subcommand, Subcommand::New | Subcommand::Info | Subcommand::Drc) && pdk.is_none() => {
                pdk = Some(PathBuf::from(option_value(&mut args, "--pdk")?));
            }
            Some("--library") if takes_library && library.is_none() => {
                library = Some(text_option(&mut args, "--library")?.to_owned());
            }
            Some(value) if takes_library && library.is_none() && value.starts_with("--library=") => {
                library = Some(value["--library=".len()..].to_owned());
            }
            Some("--gds-library") if subcommand == Subcommand::ExportGds && gds_library.is_none() => {
                gds_library = Some(text_option(&mut args, "--gds-library")?.to_owned());
            }
            Some("--layer-map") if is_gds => {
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
            _ if matches!(subcommand, Subcommand::ExportGds | Subcommand::Drc) && name.is_none() => {
                name = Some(arg.to_str().ok_or_else(|| Refusal::invalid(WHAT, "the cell name must be valid UTF-8"))?.to_owned());
            }
            _ if is_gds && file.is_none() => file = Some(PathBuf::from(arg)),
            _ => return Err(Refusal::invalid(WHAT, format!("unexpected argument {arg:?}. Use --help for usage."))),
        }
    }

    let dir = dir.ok_or_else(|| Refusal::invalid(WHAT, "a project folder is required. Use --help for usage."))?;
    match subcommand {
        Subcommand::New => Ok(CliCommand::New { dir, name, pdk, json }),
        Subcommand::Info => match pdk {
            Some(pdk) => Ok(CliCommand::InfoWithPdk { dir, pdk, json }),
            None => Ok(CliCommand::Info { dir, json }),
        },
        Subcommand::AddLibrary => {
            let name = name.ok_or_else(|| Refusal::invalid(WHAT, "a library name is required. Use --help for usage."))?;
            Ok(CliCommand::AddLibrary { dir, name, json })
        }
        Subcommand::ImportGds => {
            let file = file.ok_or_else(|| Refusal::invalid(WHAT, "an input file is required. Use --help for usage."))?;
            let library = library.ok_or_else(|| Refusal::invalid(WHAT, "--library is required to select the destination library"))?;
            let mut input_layers = BTreeMap::new();
            for (native, gds) in layer_map {
                if input_layers.insert(gds, native).is_some() {
                    return Err(Refusal::invalid(WHAT, format!("GDSII pair {}/{} is mapped more than once", gds.layer, gds.datatype)));
                }
            }
            Ok(CliCommand::ImportGds { dir, file, library, layer_map: input_layers, json })
        }
        Subcommand::ExportGds => {
            let cell = name.ok_or_else(|| Refusal::invalid(WHAT, "a cell name is required. Use --help for usage."))?;
            let file = file.ok_or_else(|| Refusal::invalid(WHAT, "an output file is required. Use --help for usage."))?;
            let library = library.ok_or_else(|| Refusal::invalid(WHAT, "--library is required to select a cell's library"))?;
            Ok(CliCommand::ExportGds { dir, cell, file, library, gds_library, layer_map, json })
        }
        Subcommand::Drc => {
            let cell = name.ok_or_else(|| Refusal::invalid(WHAT, "a cell name is required. Use --help for usage."))?;
            let library = library.ok_or_else(|| Refusal::invalid(WHAT, "--library is required to select a cell's library"))?;
            let pdk = pdk.ok_or_else(|| Refusal::invalid(WHAT, "--pdk is required to load the project's design rules"))?;
            Ok(CliCommand::Drc { dir, cell, library, pdk, json })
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

fn drc_status(status: DrcStatus) -> &'static str {
    match status {
        DrcStatus::NotVerified => "not_verified",
        DrcStatus::Failed => "failed",
        DrcStatus::PassedCoveredRules => "passed_covered_rules",
    }
}

fn drc_json(library: &str, cell: &str, report: &DrcReport) -> String {
    let violations: Vec<_> = report
        .violations
        .iter()
        .map(|violation| {
            let markers: Vec<Vec<_>> =
                violation.markers.iter().map(|marker| marker.points.iter().map(|point| [point.x, point.y]).collect()).collect();
            serde_json::json!({ "rule": violation.rule_id, "message": violation.message, "markers_nm": markers })
        })
        .collect();
    let unsupported = &report.coverage.unsupported;
    let reasons: BTreeMap<_, _> = unsupported.iter().map(|rule| (&rule.rule_id, &rule.reason)).collect();
    let exemptions: BTreeMap<_, _> = report.coverage.exempt.iter().map(|exemption| (&exemption.rule_id, &exemption.what)).collect();
    serde_json::json!({
        "library": library,
        "cell": cell,
        "status": drc_status(report.status()),
        "checked_rules": report.coverage.checked,
        "exemptions": exemptions,
        "unsupported_rules": unsupported.iter().map(|rule| &rule.rule_id).collect::<Vec<_>>(),
        "unsupported_reasons": reasons,
        "truncated_rules": report.truncated,
        "violations": violations,
        "revision": report.provenance.revision.0,
        "technology": report.provenance.pdk,
        "tool": { "name": report.provenance.tool, "version": report.provenance.tool_version },
    })
    .to_string()
}

fn drc_text(library: &str, cell: &str, report: &DrcReport) -> String {
    let rules = |ids: Vec<&str>| if ids.is_empty() { "none".to_owned() } else { ids.join(", ") };
    let (provenance, coverage) = (&report.provenance, &report.coverage);
    let verdict = match report.status() {
        DrcStatus::NotVerified => "Not verified: no declared rule could be checked".to_owned(),
        DrcStatus::Failed => {
            // Not "at least": markers that are missing from the list may join listed violations into one.
            let more = if report.truncated.is_empty() { "" } else { " listed, and the list is not complete" };
            format!("Failed: {} violation(s) of the checked rules{more}", report.violations.len())
        }
        DrcStatus::PassedCoveredRules => "Passed the checked rules only".to_owned(),
    };
    let mut lines = vec![
        format!("DRC of cell {cell:?} in library {library:?} at revision {}", provenance.revision.0),
        verdict,
        format!("Checked rules {}", rules(coverage.checked.iter().map(String::as_str).collect())),
    ];
    // What the package allows, so a pass says nothing about it.
    lines.extend(coverage.exempt.iter().map(|exemption| format!("  {}: {}", exemption.rule_id, exemption.what)));
    lines.push(format!("Unsupported rules {}", rules(coverage.unsupported.iter().map(|rule| rule.rule_id.as_str()).collect())));
    // A reason can be a description from the package, with line breaks or terminal commands of its own.
    let plain = |text: &str| text.replace(char::is_control, " ");
    let line = |text: &str| plain(text).split_whitespace().collect::<Vec<_>>().join(" ");
    lines.extend(coverage.unsupported.iter().map(|rule| format!("  {}: {}", rule.rule_id, line(&rule.reason))));
    if !report.truncated.is_empty() {
        lines.push(format!("Not all violations are listed for {}", report.truncated.join(", ")));
    }
    lines.extend([
        format!("Technology {} {} (SHA-256 {})", provenance.pdk.name, provenance.pdk.version, provenance.pdk.sha256),
        format!("Tool {} {}", provenance.tool, provenance.tool_version),
    ]);
    for violation in &report.violations {
        lines.push(format!("{}: {}", violation.rule_id, violation.message));
        for marker in &violation.markers {
            let points: Vec<_> = marker.points.iter().map(|point| format!("({}, {})", point.x, point.y)).collect();
            lines.push(format!("  marker {} nm", points.join(" ")));
        }
    }
    lines.join("\n")
}

/// Run a command and write its result to standard output. The exit code is a failure when a check
/// ran to completion without passing. A command that could not run returns its refusal.
pub fn execute(command: &CliCommand) -> Result<ExitCode> {
    let mut exit = ExitCode::SUCCESS;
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
        CliCommand::InfoWithPdk { dir, pdk, json } => {
            let summary = Session::open_with_pdk(dir, pdk)?.summary()?;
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
        CliCommand::ImportGds { dir, file, library, layer_map, json } => {
            let mut session = Session::open(dir)?;
            let base = session.database()?.revision()?;
            let source = File::open(file).map_err(|error| Refusal::io("cli::import_gds", format!("{}: {error}", file.display())))?;
            let origin = Origin::Script { name: "siliconcraft-cli".to_owned() };
            let changes = session.import_gds(library, BufReader::new(source), layer_map, base, origin)?;
            let database = session.database()?;
            let cells = changes.cells.iter().map(|&id| database.cell(id).map(|cell| (cell.id.0, cell.name.clone()))).collect::<Result<Vec<_>>>()?;
            let revision = session.save()?;
            if *json {
                let cells: Vec<_> = cells.iter().map(|(id, name)| serde_json::json!({ "id": id, "name": name })).collect();
                serde_json::json!({ "library": library, "cells": cells, "file": file.to_str(), "revision": revision.0 }).to_string()
            } else {
                let cells = cells.iter().map(|(id, name)| format!("{name:?} (ID {id})")).collect::<Vec<_>>().join(", ");
                format!("Imported {cells} into library {library:?} at revision {} from {}", revision.0, file.display())
            }
        }
        CliCommand::ExportGds { dir, cell, file, library, gds_library, layer_map, json } => {
            let session = Session::open(dir)?;
            let revision = session.database()?.revision()?;
            let gds_library = gds_library.as_deref().unwrap_or(library);
            let bytes = session.export_gds_file(library, cell, gds_library, layer_map.clone(), file)?;
            if *json {
                serde_json::json!({
                    "library": library,
                    "gds_library": gds_library,
                    "cell": cell,
                    "file": file.to_str(),
                    "revision": revision.0,
                    "bytes": bytes,
                })
                .to_string()
            } else {
                format!("Exported cell {cell:?} from library {library:?} at revision {} to {}", revision.0, file.display())
            }
        }
        CliCommand::Drc { dir, cell, library, pdk, json } => {
            let session = Session::open_with_pdk(dir, pdk)?;
            let report = session.run_drc(session.find_layout(library, cell)?)?;
            if report.status() != DrcStatus::PassedCoveredRules {
                exit = ExitCode::from(2);
            }
            if *json { drc_json(library, cell, &report) } else { drc_text(library, cell, &report) }
        }
        CliCommand::Help => HELP.trim_end().to_owned(),
        _ => return Err(Refusal::unsupported("cli::execute", "this workflow is planned")),
    };
    writeln!(io::stdout().lock(), "{output}").map_err(|error| Refusal::io("cli::execute", format!("standard output: {error}")))?;
    Ok(exit)
}

/// Parse and run a command, excluding the executable name.
pub fn run(args: &[String]) -> Result<ExitCode> {
    execute(&parse_args(args)?)
}

/// Parse and run native arguments so a project path can contain non-UTF-8 bytes.
pub fn run_os(args: &[OsString]) -> Result<ExitCode> {
    execute(&parse(args.iter().map(OsString::as_os_str))?)
}
