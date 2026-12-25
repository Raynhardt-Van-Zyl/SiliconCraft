//! Import and export of layouts as OASIS.

use std::collections::BTreeMap;
use std::ffi::OsStr;
use std::path::PathBuf;

use siliconcraft_engine::{GdsLayer, LayerId};

use crate::{CliCommand, LayoutFile, Refusal, Result, import_layouts, open_with_layers, option_value, parse_layer_map, text_option};

/// The arguments mean the same as those of `import-gds` and `export-gds`. The format has no name for a library and no
/// limits to choose from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum OasisCommand {
    Import { dir: PathBuf, file: PathBuf, library: String, pdk: Option<PathBuf>, layer_map: BTreeMap<GdsLayer, LayerId>, json: bool },
    Export { dir: PathBuf, cell: String, file: PathBuf, library: String, pdk: Option<PathBuf>, layer_map: BTreeMap<LayerId, GdsLayer>, json: bool },
}

fn invalid(reason: impl Into<String>) -> Refusal {
    Refusal::invalid("cli::parse_args", reason)
}

/// Parse the arguments after `import-oasis` or `export-oasis`.
pub(crate) fn parse<'a>(command: &str, mut args: impl Iterator<Item = &'a OsStr>) -> Result<CliCommand> {
    let mut positional = Vec::new();
    let (mut library, mut json, mut positional_only) = (None, false, false);
    let (mut pdk, mut layer_map) = (None, BTreeMap::new());
    while let Some(arg) = args.next() {
        match if positional_only { None } else { arg.to_str() } {
            Some("--") => positional_only = true,
            Some("--help" | "-h") => return Ok(CliCommand::Help),
            Some("--version") => return Ok(CliCommand::Version),
            Some("--json") => json = true,
            Some("--library") if library.is_none() => library = Some(text_option(&mut args, "--library")?.to_owned()),
            Some(value) if library.is_none() && value.starts_with("--library=") => library = Some(value["--library=".len()..].to_owned()),
            Some("--pdk") if pdk.is_none() => pdk = Some(PathBuf::from(option_value(&mut args, "--pdk")?)),
            Some("--layer-map") => {
                let (native, layer) = parse_layer_map(text_option(&mut args, "--layer-map")?)?;
                if layer_map.insert(native, layer).is_some() {
                    return Err(invalid(format!("native layer {} is mapped more than once", native.0)));
                }
            }
            _ if !positional_only && arg.as_encoded_bytes().starts_with(b"-") => {
                return Err(invalid(format!("unexpected option {arg:?}. Use --help for usage.")));
            }
            _ => positional.push(arg),
        }
    }
    let library = library.ok_or_else(|| invalid("--library is required to select the library of the cells"));
    if pdk.is_some() && !layer_map.is_empty() {
        return Err(invalid("--pdk already maps the layers that its package declares, so it cannot be given with --layer-map"));
    }
    if command == "import-oasis" {
        let [dir, file] = positional[..] else {
            return Err(invalid("import-oasis takes a project folder and a file. Use --help for usage."));
        };
        let mut incoming = BTreeMap::new();
        for (native, layer) in layer_map {
            if incoming.insert(layer, native).is_some() {
                return Err(invalid(format!("OASIS pair {}/{} is mapped more than once", layer.layer, layer.datatype)));
            }
        }
        return Ok(CliCommand::Oasis(OasisCommand::Import { dir: dir.into(), file: file.into(), library: library?, pdk, layer_map: incoming, json }));
    }
    let [dir, cell, file] = positional[..] else {
        return Err(invalid("export-oasis takes a project folder, a cell and a file. Use --help for usage."));
    };
    let cell = cell.to_str().ok_or_else(|| invalid("the cell name must be valid UTF-8"))?.to_owned();
    Ok(CliCommand::Oasis(OasisCommand::Export { dir: dir.into(), cell, file: file.into(), library: library?, pdk, layer_map, json }))
}

/// Run a command and return its report.
pub(crate) fn run(command: &OasisCommand) -> Result<String> {
    match command {
        OasisCommand::Import { dir, file, library, pdk, layer_map, json } => {
            let file = LayoutFile { dir, library, file, pdk: pdk.as_deref(), layer_map };
            import_layouts("cli::import_oasis", file, *json, |session, source, layer_map, origin| {
                let base = session.database()?.revision()?;
                session.import_oasis(library, source, layer_map, base, origin)
            })
        }
        OasisCommand::Export { dir, cell, file, library, pdk, layer_map, json } => {
            let (session, declared) = open_with_layers(dir, pdk.as_deref())?;
            let layer_map = declared.unwrap_or_else(|| layer_map.clone());
            let revision = session.database()?.revision()?.0;
            let bytes = session.export_oasis_file(library, cell, layer_map, file)?;
            if *json {
                let file = file.to_str();
                let report = serde_json::json!({ "library": library, "cell": cell, "file": file, "revision": revision, "bytes": bytes });
                return Ok(report.to_string());
            }
            Ok(format!("Exported cell {cell:?} from library {library:?} at revision {revision} to {}", file.display()))
        }
    }
}
