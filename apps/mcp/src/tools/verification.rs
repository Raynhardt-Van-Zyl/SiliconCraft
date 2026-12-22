//! Design rule checks and what they covered. No tool sets a verification state: it only ever comes
//! from a check that this server ran, and it is stale as soon as the design changes.

use std::collections::BTreeMap;

use serde_json::{Map, Value, json};
use siliconcraft_database::{Revision, ViewId};
use siliconcraft_engine::{DrcReport, DrcStatus, Refusal, Result, Violation};
use siliconcraft_geometry::Polygon;

use super::args::{Args, id, paged_by_position};
use super::queries::list_by_position;
use super::reply::{Reply, points, put_text, rect};
use super::{Project, Run, Tool};
use crate::protocol::Effect;

pub(super) static TOOLS: [Tool; 2] = [
    Tool {
        name: "verification.run_drc",
        description: "Check a layout, with everything placed in it, against the design rules of the PDK. Only minimum-area rules are checked today: \
                      the answer names the checked and the unsupported rules, as far as they fit. `status` is failed, passed_covered_rules, or not_verified when no rule \
                      could be checked. Violations come in pages with marker polygons. Needs a project that was opened with its PDK.",
        effect: Effect::ReadOnly,
        arguments: || paged_by_position(json!({"view_id": id("A layout view")})),
        required: &["view_id"],
        run: Run::Query(run_drc),
    },
    Tool {
        name: "verification.get_coverage",
        description: "What the last check of a layout showed and which rules it covered. Runs nothing. `status` is not_verified before the first \
                      check since the server started, and stale once anything in the design has changed.",
        effect: Effect::ReadOnly,
        arguments: || paged_by_position(json!({"view_id": id("A layout view")})),
        required: &["view_id"],
        run: Run::Query(get_coverage),
    },
];

/// The checks run since the server started.
#[derive(Default)]
pub(super) struct Checks {
    runs: BTreeMap<ViewId, Outcome>,
    /// The last report, for the pages after the first. Its coverage is that of every run, because the
    /// rules of an open project do not change.
    last: Option<(ViewId, DrcReport)>,
}

#[derive(Clone, Copy)]
struct Outcome {
    revision: Revision,
    status: DrcStatus,
    violations: usize,
}

fn status_name(status: DrcStatus) -> &'static str {
    match status {
        DrcStatus::NotVerified => "not_verified",
        DrcStatus::Failed => "failed",
        DrcStatus::PassedCoveredRules => "passed_covered_rules",
    }
}

fn run_drc(project: &mut Project, args: Args) -> Result<Reply> {
    /// Room for the names of the rules in each list. verification.get_coverage has them all.
    const RULE_NAME_BYTES: usize = 4 * 1024;
    let view = ViewId(args.id("view_id")?);
    let revision = project.session.database()?.revision()?;
    if !matches!(&project.checks.last, Some((last, report)) if *last == view && report.provenance.revision == revision) {
        let report = project.session.run_drc(view)?;
        let outcome = Outcome { revision, status: report.status(), violations: report.violations.len() };
        project.checks.runs.insert(view, outcome);
        project.checks.last = Some((view, report));
    }
    let Some((_, report)) = &project.checks.last else {
        return Err(Refusal::invalid("mcp::run_drc", "the check left no report"));
    };

    let mut reply = project.answer()?;
    reply.set("view_id", json!(view.0));
    reply.set("status", json!(status_name(report.status())));
    reply.set_text("tool", &report.provenance.tool);
    reply.set_text("tool_version", &report.provenance.tool_version);
    reply.set_text("pdk_name", &report.provenance.pdk.name);
    reply.set_text("pdk_version", &report.provenance.pdk.version);
    reply.set_text("pdk_sha256", &report.provenance.pdk.sha256);
    let mut rules = |key: &str, names: &[String]| {
        reply.set(&format!("{key}_rule_count"), json!(names.len()));
        reply.list(&format!("{key}_rules"), usize::MAX, RULE_NAME_BYTES, names, |name| {
            let mut entry = Map::new();
            put_text(&mut entry, "rule_id", name);
            Value::Object(entry)
        });
    };
    rules("checked", &report.coverage.native);
    rules("unsupported", &report.coverage.unsupported);
    reply.set("violation_count", json!(report.violations.len()));
    list_by_position(&mut reply, args, "violations", report.violations.iter(), |violation| show_violation(violation))?;
    Ok(reply)
}

fn show_violation(violation: &Violation) -> Value {
    /// The bounds cover the markers that are not listed.
    const MARKERS: usize = 32;
    let mut entry = Map::new();
    put_text(&mut entry, "rule_id", &violation.rule_id);
    put_text(&mut entry, "message", &violation.message);
    let boxes = violation.markers.iter().map(Polygon::bounding_box);
    let bounds = boxes.reduce(|all, next| all.and_then(|all| all.union(&next?)));
    if let Some(Ok(bounds)) = bounds {
        entry.insert("bounds".into(), rect(&bounds));
    }
    entry.insert("marker_count".into(), json!(violation.markers.len()));
    entry.insert("markers_nm".into(), violation.markers.iter().take(MARKERS).map(|marker| points(&marker.points)).collect());
    Value::Object(entry)
}

fn get_coverage(project: &mut Project, args: Args) -> Result<Reply> {
    let mut reply = project.answer()?;
    let database = project.session.database()?;
    let view = database.view(ViewId(args.id("view_id")?))?.id;
    reply.set("view_id", json!(view.0));
    let (Some(outcome), Some((_, report))) = (project.checks.runs.get(&view), &project.checks.last) else {
        reply.set("status", json!("not_verified"));
        reply.set("reason", json!("no check of this view has finished since the server started"));
        return Ok(reply);
    };
    let last = status_name(outcome.status);
    if outcome.revision == database.revision()? {
        reply.set("status", json!(last));
    } else {
        reply.set("status", json!("stale"));
        reply.set("status_when_checked", json!(last));
    }
    reply.set("checked_revision", json!(outcome.revision.0));
    reply.set("violation_count", json!(outcome.violations));
    let coverage = &report.coverage;
    reply.set("checked_rule_count", json!(coverage.native.len()));
    reply.set("unsupported_rule_count", json!(coverage.unsupported.len()));
    let rules = coverage.native.iter().map(|rule| (rule, true)).chain(coverage.unsupported.iter().map(|rule| (rule, false)));
    list_by_position(&mut reply, args, "rules", rules, |(rule, checked)| {
        let mut entry = Map::new();
        put_text(&mut entry, "rule_id", rule);
        entry.insert("checked".into(), json!(checked));
        Value::Object(entry)
    })?;
    Ok(reply)
}
