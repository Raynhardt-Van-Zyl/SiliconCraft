//! Adding a PDK package to a project that has none.

use std::path::Path;

use serde_json::json;
use siliconcraft_engine::{CellName, PackageFit, Result, Session, ViewKind};

/// The most entries of a kind that the text report lists. The JSON report has them all.
const LISTED: usize = 20;

/// Add the package to the project, or with `dry_run` only compare the two.
pub(crate) fn add(dir: &Path, pdk: &Path, dry_run: bool, json: bool) -> Result<String> {
    let mut session = Session::open(dir)?;
    let had_one = session.summary()?.technology;
    let fit = if dry_run { session.compare_package(pdk)? } else { session.add_package(pdk)? };
    let summary = session.summary()?;
    let layouts = session.database()?.views().filter(|view| view.kind == ViewKind::Layout);
    let placed: usize = layouts.map(|view| view.instances.len()).sum();
    // Without a comparison the project had this very package.
    let lock = fit.as_ref().map(|fit| &fit.lock).or(had_one.as_ref()).or(summary.technology.as_ref());
    let status = match fit {
        None => "already_added",
        Some(_) if dry_run => "fits",
        Some(_) => "added",
    };
    if json {
        let mut output = json!({ "name": summary.name, "revision": summary.revision.0, "status": status, "package": lock });
        if let Some(fit) = &fit {
            let layers = fit.layers.iter().map(|used| {
                let layer = &used.layer;
                json!({
                    "layer_id": layer.id.0,
                    "name": layer.name,
                    "purpose": layer.purpose.name(),
                    "gds_layer": layer.gds.layer,
                    "gds_datatype": layer.gds.datatype,
                    "shapes": used.shapes,
                })
            });
            let cell = |name: &CellName| json!({ "library": &*name.library, "cell": &*name.cell });
            let off_grid =
                fit.off_grid.iter().map(|layout| json!({ "library": &*layout.name.library, "cell": &*layout.name.cell, "shapes": layout.shapes }));
            let not_compared = fit
                .grid_unknown
                .iter()
                .map(|layout| json!({ "library": &*layout.name.library, "cell": &*layout.name.cell, "reason": layout.reason }));
            output["layers"] = layers.collect();
            output["off_grid"] = off_grid.collect();
            output["grid_not_compared"] = not_compared.collect();
            output["placed_instances"] = json!(placed);
            output["device_cells"] = fit.device_cells.iter().map(cell).collect();
        }
        return Ok(output.to_string());
    }
    let project = format!("project {:?} at revision {}", summary.name, summary.revision.0);
    let package = lock.map(|lock| format!("PDK package {} {} (SHA-256 {})", lock.name, lock.version, lock.sha256)).unwrap_or_default();
    let mut lines = vec![match status {
        "added" => format!("Added {package} to {project}"),
        "fits" => format!("{package} fits {project}. This was a dry run, and nothing was added"),
        _ => format!("Nothing to do: {project} has {package} already"),
    }];
    if let Some(fit) = fit {
        lines.extend(fit_lines(&fit, placed));
    }
    Ok(lines.join("\n"))
}

/// The comparison in words. The layouts have this many placed instances, which the grid check leaves out.
fn fit_lines(fit: &PackageFit, placed: usize) -> Vec<String> {
    let mut lines = Vec::new();
    if fit.layers.is_empty() {
        lines.push("The design uses no layers yet".to_owned());
    } else {
        lines.push(
            "The design uses these layers. Only their numbers could be compared, so check that the names are what it was drawn with:".to_owned(),
        );
        // All of them, because this is what a person has to check.
        lines.extend(fit.layers.iter().map(|used| {
            let layer = &used.layer;
            let (purpose, gds) = (layer.purpose.name(), layer.gds);
            format!("  {} is {:?}, {purpose}, GDSII {}/{}: {} shape(s)", layer.id.0, layer.name, gds.layer, gds.datatype, used.shapes)
        }));
    }
    let mut list = |title: &str, entries: Vec<String>| {
        if entries.is_empty() {
            return;
        }
        lines.push(title.to_owned());
        let more = entries.len().saturating_sub(LISTED);
        lines.extend(entries.into_iter().take(LISTED).map(|entry| format!("  {entry}")));
        if more > 0 {
            lines.push(format!("  and {more} more, which --json lists"));
        }
    };
    let off_grid = fit.off_grid.iter().map(|layout| format!("{}: {} shape(s)", layout.name, layout.shapes));
    list("Off the manufacturing grid of the package. snap moves them to it, or says which one it can't move:", off_grid.collect());
    let unknown = fit.grid_unknown.iter().map(|layout| format!("{}: {}", layout.name, layout.reason));
    list("Not compared with the manufacturing grid:", unknown.collect());
    list("Stand for the PDK device of the same name in schematics:", fit.device_cells.iter().map(CellName::to_string).collect());
    if placed > 0 {
        lines.push(format!("The positions of the {placed} placed instance(s) in layouts are not compared with the grid"));
    }
    lines
}
