//! Checks and what they covered: the design rules here, and the electrical rules, the nets of a layout and its
//! comparison with a schematic in their own files. No tool sets a verification state: it only ever comes
//! from a check that this server ran, and it is stale as soon as the design changes.

use std::collections::BTreeMap;

use serde_json::{Map, Value, json};
use siliconcraft_database::{Revision, ViewId, ViewKind};
use siliconcraft_engine::{DrcReport, DrcStatus, Refusal, Result, RuleCoverage, SchematicErc, SchematicNetlist, Violation};
use siliconcraft_geometry::Polygon;

use super::args::{Args, choice, id, paged_by_position, text};
use super::queries::list_by_position;
use super::reply::{Reply, points, put_text, rect};
use super::{Project, Run, Tool};
use crate::protocol::Effect;

mod erc;
mod lvs;
mod nets;

pub(super) use lvs::MAX_NETLIST;

pub(super) static TOOLS: [Tool; 6] = [
    Tool {
        name: "verification.run_drc",
        description: "Check a layout, with everything placed in it, against the design rules of the PDK. The answer names the checked rules, with \
                      what a rule leaves out by its own meaning in `not_judged`, and the unsupported ones with the reason, as far as they fit. If \
                      `violations_complete` is false, the rules in `truncated_rules` are broken in more places than are listed. `status` is failed, \
                      passed_covered_rules, or not_verified when no rule could be checked. Violations come in pages with marker polygons. Needs a \
                      project that was opened with its PDK.",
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
    Tool {
        name: "verification.run_erc",
        description: "Check the electrical rules in a schematic and every schematic under it: open pins, inputs and supplies that nothing drives, \
                      outputs and supplies that are shorted, unclear names and loose ends. `status` is failed, passed_checked_rules, or not_verified \
                      when a schematic is empty or missing. Violations come in pages, each with its cell and place. Needs a project that was opened \
                      with its PDK.",
        effect: Effect::ReadOnly,
        arguments: || paged_by_position(json!({"view_id": id("A schematic view")})),
        required: &["view_id"],
        run: Run::Query(erc::run),
    },
    Tool {
        name: "verification.extract_nets",
        description: "Find the nets of a layout, with everything placed in it, from its conductors and cuts, and the shorts, opens and loose ends \
                      among them. Only names that labels of the layout itself give can show a short or an open: `status` is found, nothing_found, or \
                      not_checked when there are too few names. Names that differ only in the case of the letters A to Z are one \
                      name, and so are gnd and 0, the ground. `names_from_other_layers` has the names that only labels on a pin or label layer \
                      give. A pin that is not wholly on the conductor that the PDK gives its layer is a loose end. Without one it is not \
                      checked. The tool does not look at transistors: see verification.run_lvs. Needs a project that was opened with its PDK.",
        effect: Effect::ReadOnly,
        arguments: || {
            let show = choice(&nets::LISTS, "problems (default): shorts, opens and loose ends. nets: every net, those with a name first");
            paged_by_position(json!({"view_id": id("A layout view"), "show": show}))
        },
        required: &["view_id"],
        run: Run::Query(nets::run),
    },
    Tool {
        name: "verification.run_lvs",
        description: "Compare the transistors and connections of a layout, with everything placed in it, with a schematic of the project or with the \
                      text of a netlist. Give `schematic_view_id`, or `netlist` and `top`. `matched` is true only for a proven match. `status` is \
                      matched, mismatched, undecided when no answer was found, or incomplete when part of the layout was not understood: the last \
                      two are no match. `problems` has each difference with its names on both sides and its place in the layout, and what was not \
                      understood. `names_from_other_layers` has the net names that only labels on a pin or label layer give. Only MOS transistors are \
                      recognised. Needs a project that was opened with its PDK.",
        effect: Effect::ReadOnly,
        arguments: || {
            paged_by_position(json!({
                "view_id": id("A layout view"),
                "schematic_view_id": id("A schematic view to compare with"),
                "netlist": text(1, MAX_NETLIST, "The text of an ngspice netlist. Its first line is the title. A file it includes is refused, not read"),
                "top": text(1, 255, "The subcircuit of `netlist` to compare with"),
                "merge_parallel": choice(&["multipliers", "widths"], "Merge parallel transistors on both sides first. Default: merge nothing"),
            }))
        },
        required: &["view_id"],
        run: Run::Query(lvs::run),
    },
    Tool {
        name: "verification.get_status",
        description: "What the last checks of a view showed: design rules, nets and comparison of a layout, or the electrical rules of a schematic. \
                      Runs nothing. A result is stale once anything in the design has changed.",
        effect: Effect::ReadOnly,
        arguments: || json!({"view_id": id("")}),
        required: &["view_id"],
        run: Run::Query(get_status),
    },
];

/// Which tool made a result.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Check {
    Drc,
    Nets,
    Lvs,
    Erc,
}

/// The checks run since the server started.
#[derive(Default)]
pub(super) struct Checks {
    /// How the last run of each check of a view ended.
    outcomes: BTreeMap<(ViewId, Check), Outcome>,
    // The last result of each kind, for the pages after the first.
    /// Its coverage is that of every run, because the rules of an open project do not change.
    drc: Option<(ViewId, DrcReport)>,
    erc: Option<(ViewId, SchematicErc)>,
    nets: Option<nets::Found>,
    lvs: Option<lvs::Compared>,
    pub(super) netlist: Option<(ViewId, SchematicNetlist)>,
}

struct Outcome {
    revision: Revision,
    status: &'static str,
    /// The counts of the result, and what it depends on.
    results: Vec<(&'static str, Value)>,
}

impl Checks {
    fn finished(&mut self, view: ViewId, check: Check, revision: Revision, status: &'static str, results: Vec<(&'static str, Value)>) {
        self.outcomes.insert((view, check), Outcome { revision, status, results });
    }
}

impl Outcome {
    /// The members that say how the check ended, and whether that still holds.
    fn members(&self, now: Revision) -> Vec<(&'static str, Value)> {
        let mut members = vec![("status", json!(if self.revision == now { self.status } else { "stale" }))];
        if self.revision != now {
            members.push(("status_when_checked", json!(self.status)));
        }
        members.push(("checked_revision", json!(self.revision.0)));
        members.extend(self.results.iter().cloned());
        members
    }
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
    if !matches!(&project.checks.drc, Some((last, report)) if *last == view && report.provenance.revision == revision) {
        let report = project.session.run_drc(view)?;
        let (violations, complete) = (report.violations.len(), report.truncated.is_empty());
        let results = vec![("violation_count", json!(violations)), ("violations_complete", json!(complete))];
        project.checks.finished(view, Check::Drc, revision, status_name(report.status()), results);
        project.checks.drc = Some((view, report));
    }
    let Some((_, report)) = &project.checks.drc else {
        return Err(Refusal::invalid("mcp::run_drc", "the check left no report"));
    };

    let mut reply = project.answer()?;
    reply.set("view_id", json!(view.0));
    reply.set("status", json!(status_name(report.status())));
    reply.provenance(&report.provenance);
    let mut rules = |key: &str, entries: Vec<Value>| {
        reply.set(&format!("{key}_rule_count"), json!(entries.len()));
        reply.list(&format!("{key}_rules"), usize::MAX, RULE_NAME_BYTES, entries, Value::clone);
    };
    rules("checked", checked_rules(&report.coverage).collect());
    rules("unsupported", unsupported_rules(&report.coverage).collect());
    rules("truncated", report.truncated.iter().map(|rule| show_rule(rule, None)).collect());
    reply.set("violation_count", json!(report.violations.len()));
    reply.set("violations_complete", json!(report.truncated.is_empty()));
    list_by_position(&mut reply, args, "violations", report.violations.iter(), |violation| show_violation(violation))?;
    Ok(reply)
}

fn checked_rules(coverage: &RuleCoverage) -> impl Iterator<Item = Value> {
    let exempt: BTreeMap<&str, &str> = coverage.exempt.iter().map(|exemption| (exemption.rule_id.as_str(), exemption.what.as_str())).collect();
    coverage.checked.iter().map(move |rule| show_rule(rule, exempt.get(rule.as_str()).map(|&what| ("not_judged", what))))
}

fn unsupported_rules(coverage: &RuleCoverage) -> impl Iterator<Item = Value> {
    coverage.unsupported.iter().map(|rule| show_rule(&rule.rule_id, Some(("reason", &rule.reason))))
}

fn show_rule(rule: &str, remark: Option<(&str, &str)>) -> Value {
    let mut entry = Map::new();
    put_text(&mut entry, "rule_id", rule);
    if let Some((key, text)) = remark {
        put_text(&mut entry, key, text);
    }
    Value::Object(entry)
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
    let (Some(outcome), Some((_, report))) = (project.checks.outcomes.get(&(view, Check::Drc)), &project.checks.drc) else {
        reply.set("status", json!("not_verified"));
        reply.set("reason", json!("no check of this view has finished since the server started"));
        return Ok(reply);
    };
    for (key, value) in outcome.members(database.revision()?) {
        reply.set(key, value);
    }
    let coverage = &report.coverage;
    reply.set("checked_rule_count", json!(coverage.checked.len()));
    reply.set("unsupported_rule_count", json!(coverage.unsupported.len()));
    let checked = checked_rules(coverage).map(|rule| (rule, true));
    let rules = checked.chain(unsupported_rules(coverage).map(|rule| (rule, false))).map(|(mut rule, checked)| {
        rule["checked"] = json!(checked);
        rule
    });
    list_by_position(&mut reply, args, "rules", rules, Value::clone)?;
    Ok(reply)
}

fn get_status(project: &mut Project, args: Args) -> Result<Reply> {
    let mut reply = project.answer()?;
    let database = project.session.database()?;
    let (view, now) = (database.view(ViewId(args.id("view_id")?))?, database.revision()?);
    reply.set("view_id", json!(view.id.0));
    let checks: &[(Check, &str)] = match view.kind {
        ViewKind::Layout => &[(Check::Drc, "verification.run_drc"), (Check::Nets, "verification.extract_nets"), (Check::Lvs, "verification.run_lvs")],
        ViewKind::Schematic => &[(Check::Erc, "verification.run_erc")],
        _ => &[],
    };
    let shown = checks.iter().map(|&(check, tool)| {
        let mut entry = Map::new();
        entry.insert("tool".into(), json!(tool));
        match project.checks.outcomes.get(&(view.id, check)) {
            Some(outcome) => entry.extend(outcome.members(now).into_iter().map(|(key, value)| (key.to_owned(), value))),
            None => drop(entry.insert("status".into(), json!("not_run"))),
        }
        Value::Object(entry)
    });
    reply.set("checks", shown.collect());
    Ok(reply)
}
