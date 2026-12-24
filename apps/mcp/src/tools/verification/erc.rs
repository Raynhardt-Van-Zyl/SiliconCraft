//! The electrical rule check of a schematic and every schematic under it.

use std::collections::BTreeSet;

use serde_json::{Value, json};
use siliconcraft_database::{CellId, Database, ViewId};
use siliconcraft_engine::{Refusal, Result};

use super::super::args::Args;
use super::super::queries::list_by_position;
use super::super::reply::{Reply, text};
use super::super::schematics::{erc_status_name, schematic_view, show_violation};
use super::{Check, Project};

const NOT_CHECKED: &str = "Not checked: parameter values, voltages, which supply a bulk is on, and whether a bidirectional pin really drives its \
                           net.";

pub(super) fn run(project: &mut Project, args: Args) -> Result<Reply> {
    /// Room for each list of cells.
    const CELLS: usize = 2 * 1024;
    let view = ViewId(args.id("view_id")?);
    let revision = schematic_view(project.session.database()?, view).and_then(|_| project.session.database()?.revision())?;
    if !matches!(&project.checks.erc, Some((last, erc)) if *last == view && erc.provenance.revision == revision) {
        let erc = project.session.run_erc(view)?;
        let violations: usize = erc.found.reports.iter().map(|report| report.violations.len()).sum();
        let results = vec![("violation_count", json!(violations))];
        project.checks.finished(view, Check::Erc, revision, erc_status_name(erc.found.status()), results);
        project.checks.erc = Some((view, erc));
    }
    let Some((_, erc)) = &project.checks.erc else {
        return Err(Refusal::invalid("mcp::run_erc", "the check left no result"));
    };

    let database = project.session.database()?;
    let found = &erc.found;
    let mut reply = project.answer()?;
    reply.set("view_id", json!(view.0));
    reply.set("status", json!(erc_status_name(found.status())));
    reply.provenance(&erc.provenance);
    let rules: BTreeSet<&str> = found.reports.iter().flat_map(|report| &report.checked).map(|rule| rule.id()).collect();
    reply.set("checked_rules", json!(rules));
    reply.set("not_checked", json!(NOT_CHECKED));
    reply.set("schematic_count", json!(found.reports.len()));
    let cell = |&&cell: &&CellId| json!({"cell_id": cell.0, "cell": cell_name(database, cell)});
    reply.list_cut("without_instances", CELLS, found.empty.iter(), cell);
    reply.list_cut("without_schematic", CELLS, found.undrawn.iter(), cell);
    let violations = found.reports.iter().flat_map(|report| report.violations.iter().map(|violation| (report.view, violation)));
    reply.set("violation_count", json!(violations.clone().count()));
    list_by_position(&mut reply, args, "violations", violations, |&(view, violation)| {
        let Ok(view) = database.view(view) else { return Value::Null };
        let mut entry = show_violation(view, violation);
        entry["view_id"] = json!(view.id.0);
        entry["cell"] = cell_name(database, view.cell);
        entry
    })?;
    Ok(reply)
}

fn cell_name(database: &Database, cell: CellId) -> Value {
    database.cell(cell).map(|cell| text(&cell.name)).unwrap_or_default()
}
