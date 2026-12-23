//! GDSII export to a new file in the folder that the person who runs the server named.

use std::collections::BTreeMap;

use serde_json::json;
use siliconcraft_database::CellId;
use siliconcraft_engine::{GdsLayer, GdsLimits, Refusal, Result};

use super::args::{Args, choice, id, layer, number_16_bit, text};
use super::reply::Reply;
use super::{Project, Run, Tool};
use crate::protocol::{Effect, GDS_FILE_PATTERN, object};

/// Windows keeps these names for devices, with any extension and in any case.
const DEVICES: [&str; 4] = ["con", "prn", "aux", "nul"];

pub(super) static TOOLS: [Tool; 1] = [Tool {
    name: "export.write_gds",
    description: "Write a layout cell and everything placed in it to a new GDSII file in the export folder. Existing files are never replaced. \
                  The file has the current design, with edits that are not saved. Give `layers` to map native layers to GDSII numbers, or leave it \
                  out to use the mapping of the PDK. Layouts with nets, ports or instance parameters are refused.",
    effect: Effect::Adds,
    arguments: || {
        let mapping = json!({"layer_id": layer(""), "gds_layer": number_16_bit(), "gds_datatype": number_16_bit()});
        json!({
            "cell_id": id("The top cell"),
            "file_name": {"type": "string", "pattern": GDS_FILE_PATTERN, "description": "A plain file name that ends in .gds"},
            "layers": {"type": "array", "items": object(mapping, &["layer_id", "gds_layer", "gds_datatype"]), "minItems": 1, "maxItems": 1000},
            "gds_library_name": text(1, 255, "The library name in the file. Default: the name of the cell's library"),
            "gds_limits": choice(
                &["release_6", "current", "long_records"],
                "release_6: layers to 63, short names, 200 points. current (default): layers to 65535. long_records: also 8191 points"
            ),
        })
    },
    required: &["cell_id", "file_name"],
    run: Run::Export(write_gds),
}];

fn write_gds(project: &mut Project, args: Args) -> Result<Reply> {
    const WHAT: &str = "mcp::write_gds";
    let file_name = args.text("file_name")?;
    if is_device(file_name) {
        return Err(Refusal::invalid(WHAT, format!("{file_name:?} is a device name on Windows. Choose another file name")));
    }
    let folder = project.export_dir.as_ref().ok_or_else(|| Refusal::unsupported(WHAT, "the server has no export folder"))?;
    let mut layers = BTreeMap::new();
    if args.find("layers").is_some() {
        for mapping in args.list("layers")? {
            let mapping = mapping.as_object().map(Args).ok_or_else(|| Refusal::invalid(super::args::READER, "a layer mapping is not an object"))?;
            let native = mapping.layer("layer_id")?;
            let gds = GdsLayer { layer: mapping.small("gds_layer")?, datatype: mapping.small("gds_datatype")? };
            if layers.insert(native, gds).is_some() {
                return Err(Refusal::invalid(WHAT, format!("layer {} is mapped more than once", native.0)));
            }
        }
    } else {
        let technology = project.session.technology();
        let technology = technology.map_err(|refusal| Refusal::invalid(WHAT, format!("`layers` is needed without the project's PDK: {refusal}")))?;
        layers.extend(technology.layers.iter().map(|layer| (layer.id, layer.gds)));
    }
    let limits = match args.text_if_given("gds_limits")? {
        Some("release_6") => GdsLimits::Release6,
        Some("long_records") => GdsLimits::LongRecords,
        _ => GdsLimits::Current,
    };
    let database = project.session.database()?;
    let cell = database.cell(CellId(args.id("cell_id")?))?;
    let library = database.library(cell.library)?;
    let gds_library = args.text_if_given("gds_library_name")?.unwrap_or(&library.name);
    let bytes = project.session.export_gds_file(&library.name, &cell.name, gds_library, layers, limits, &folder.join(file_name))?;
    let mut reply = project.answer()?;
    reply.set("file_name", json!(file_name));
    reply.set("bytes", json!(bytes));
    reply.set("unsaved_changes", json!(project.has_unsaved_changes()?));
    Ok(reply)
}

fn is_device(file_name: &str) -> bool {
    let stem = file_name.split('.').next().unwrap_or_default().to_ascii_lowercase();
    let numbered = |prefix: &str| stem.strip_prefix(prefix).is_some_and(|rest| rest.len() == 1 && rest.bytes().all(|byte| byte.is_ascii_digit()));
    DEVICES.contains(&stem.as_str()) || numbered("com") || numbered("lpt")
}
