//! Import and export of cell abstracts as LEF.

use std::collections::BTreeMap;
use std::ffi::OsStr;
use std::fs::File;
use std::path::{Path, PathBuf};

use siliconcraft_engine::{CellId, LayerId, LefExport, LefImport, LefLayer, Origin, Session};

use crate::{CliCommand, Refusal, Result, add_remarks, remark_lines, text_option};

/// How many cells a line of text names.
const LISTED: usize = 20;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LefCommand {
    Import {
        dir: PathBuf,
        file: PathBuf,
        library: String,
        layers: BTreeMap<String, LefLayer>,
        json: bool,
    },
    /// Without cells, writes every cell of the library that has an abstract.
    Export {
        dir: PathBuf,
        file: PathBuf,
        library: String,
        cells: Vec<String>,
        layer_map: BTreeMap<LayerId, String>,
        json: bool,
    },
}

fn invalid(reason: impl Into<String>) -> Refusal {
    Refusal::invalid("cli::parse_args", reason)
}

fn parse_layer(value: &str) -> Result<(LayerId, String)> {
    let refuse = || invalid(format!("layer mapping {value:?} must use <native-id>=<lef-layer>, with a decimal native id"));
    let (native, name) = value.split_once('=').filter(|(_, name)| !name.is_empty()).ok_or_else(refuse)?;
    Ok((LayerId(native.parse().map_err(|_| refuse())?), name.to_owned()))
}

/// Parse the arguments after `import-lef` or `export-lef`.
pub(crate) fn parse<'a>(command: &str, mut args: impl Iterator<Item = &'a OsStr>) -> Result<CliCommand> {
    let imports = command == "import-lef";
    let mut positional = Vec::new();
    let (mut library, mut json, mut positional_only) = (None, false, false);
    let (mut layer_map, mut skipped, mut cells) = (BTreeMap::new(), Vec::new(), Vec::new());
    while let Some(arg) = args.next() {
        match if positional_only { None } else { arg.to_str() } {
            Some("--") => positional_only = true,
            Some("--help" | "-h") => return Ok(CliCommand::Help),
            Some("--version") => return Ok(CliCommand::Version),
            Some("--json") => json = true,
            Some("--library") if library.is_none() => library = Some(text_option(&mut args, "--library")?.to_owned()),
            Some(value) if library.is_none() && value.starts_with("--library=") => library = Some(value["--library=".len()..].to_owned()),
            Some("--layer-map") => {
                let (native, name) = parse_layer(text_option(&mut args, "--layer-map")?)?;
                if layer_map.insert(native, name).is_some() {
                    return Err(invalid(format!("native layer {} is mapped more than once", native.0)));
                }
            }
            Some("--skip-layer") if imports => skipped.push(text_option(&mut args, "--skip-layer")?.to_owned()),
            Some("--cell") if !imports => cells.push(text_option(&mut args, "--cell")?.to_owned()),
            _ if !positional_only && arg.as_encoded_bytes().starts_with(b"-") => {
                return Err(invalid(format!("unexpected option {arg:?}. Use --help for usage.")));
            }
            _ => positional.push(PathBuf::from(arg)),
        }
    }
    let Ok([dir, file]) = <[PathBuf; 2]>::try_from(positional) else {
        return Err(invalid(format!("{command} takes a project folder and a file. Use --help for usage.")));
    };
    let library = library.ok_or_else(|| invalid("--library is required to select the library of the cells"))?;
    if !imports {
        return Ok(CliCommand::Lef(LefCommand::Export { dir, file, library, cells, layer_map, json }));
    }
    let mapped = layer_map.into_iter().map(|(native, name)| (name, LefLayer::Native(native)));
    let mut layers = BTreeMap::new();
    for (name, layer) in mapped.chain(skipped.into_iter().map(|name| (name, LefLayer::LeaveOut))) {
        if layers.contains_key(&name) {
            return Err(invalid(format!("LEF layer {name:?} is mapped or skipped more than once")));
        }
        layers.insert(name, layer);
    }
    Ok(CliCommand::Lef(LefCommand::Import { dir, file, library, layers, json }))
}

/// Run a command and return its report.
pub(crate) fn run(command: &LefCommand) -> Result<String> {
    match command {
        LefCommand::Import { dir, file, library, layers, json } => {
            let mut session = Session::open(dir)?;
            let base = session.database()?.revision()?;
            let source = File::open(file).map_err(|error| Refusal::io("cli::import_lef", format!("{}: {error}", file.display())))?;
            let origin = Origin::Script { name: "siliconcraft-cli".to_owned() };
            let import = session.import_lef(library, source, layers, base, origin)?;
            let revision = session.save()?;
            let new = named(&session, &import.new_cells)?;
            let extended = named(&session, &import.extended_cells)?;
            let render = if *json { import_json } else { import_text };
            Ok(render(library, file, revision.0, [&new, &extended], &import))
        }
        LefCommand::Export { dir, file, library, cells, layer_map, json } => {
            let session = Session::open(dir)?;
            let revision = session.database()?.revision()?;
            let cells: Vec<&str> = cells.iter().map(String::as_str).collect();
            let export = session.export_lef_file(library, &cells, layer_map.clone(), file)?;
            let written = named(&session, &export.cells)?;
            let without = named(&session, &export.without_abstract)?;
            let render = if *json { export_json } else { export_text };
            Ok(render(library, file, revision.0, [&written, &without], &export))
        }
    }
}

/// The id and name of each cell.
type Named = Vec<(u64, String)>;

fn named(session: &Session, cells: &[CellId]) -> Result<Named> {
    let database = session.database()?;
    cells.iter().map(|&id| database.cell(id).map(|cell| (id.0, cell.name.clone()))).collect()
}

fn names_json(cells: &Named) -> serde_json::Value {
    cells.iter().map(|(id, name)| serde_json::json!({ "id": id, "name": name })).collect()
}

/// The number of cells and the names of the first ones, or nothing without cells.
fn names_text(what: &str, cells: &Named) -> Option<String> {
    let listed: Vec<_> = cells.iter().take(LISTED).map(|(_, name)| format!("{name:?}")).collect();
    let more = if cells.len() > LISTED { ", ..." } else { "" };
    (!cells.is_empty()).then(|| format!("{what} {}: {}{more}", cells.len(), listed.join(", ")))
}

fn import_json(library: &str, file: &Path, revision: u64, [new, extended]: [&Named; 2], import: &LefImport) -> String {
    let mut output = serde_json::json!({
        "library": library,
        "file": file.to_str(),
        "revision": revision,
        "new_cells": names_json(new),
        "extended_cells": names_json(extended),
    });
    add_remarks(&mut output, &import.not_kept, &import.warnings);
    output.to_string()
}

fn import_text(library: &str, file: &Path, revision: u64, [new, extended]: [&Named; 2], import: &LefImport) -> String {
    let count = new.len() + extended.len();
    let mut lines = vec![format!("Imported {count} abstract(s) into library {library:?} at revision {revision} from {}", file.display())];
    lines.extend(names_text("New cells", new));
    lines.extend(names_text("Cells that the library had", extended));
    lines.extend(remark_lines("statements", &import.not_kept, &import.warnings));
    lines.join("\n")
}

fn export_json(library: &str, file: &Path, revision: u64, [written, without]: [&Named; 2], export: &LefExport) -> String {
    serde_json::json!({
        "library": library,
        "file": file.to_str(),
        "revision": revision,
        "bytes": export.bytes,
        "cells": names_json(written),
        "without_abstract": names_json(without),
    })
    .to_string()
}

fn export_text(library: &str, file: &Path, revision: u64, [written, without]: [&Named; 2], _: &LefExport) -> String {
    let count = written.len();
    let mut lines = vec![format!("Exported {count} abstract(s) from library {library:?} at revision {revision} to {}", file.display())];
    lines.extend(names_text("Cells without an abstract, which are not in the file", without));
    lines.join("\n")
}
