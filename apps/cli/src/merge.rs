//! Combining the designs of two Git branches, and saying what a person has to know or decide about it.

use std::collections::BTreeMap;
use std::ffi::OsStr;
use std::path::{Path, PathBuf};

use serde_json::{Map, Value, json};
use siliconcraft_engine::{
    CellName, Change, CheckAgain, DroppedLink, FileConflict, IdRun, LinkLoss, MergeProblem, MergeRequest, Merged, Place, ProjectMerge, Side, Version,
    ViewKind, ViewName, merge_projects,
};

use crate::nets::{JSON_LISTS, LISTED, Lists, object, quoted, section};
use crate::schematic::report::bounded_refusal;
use crate::{Refusal, Result, VERSION, option_value};

const WHAT: &str = "cli::merge";

const HELP: &str = "\
Usage
  siliconcraft-cli merge <dir> --base <dir> --ours <dir> --theirs <dir>
      [--take-ours <file>]... [--take-theirs <file>]... [--replace] [--json]
  siliconcraft-cli merge --help

Combines the designs of two Git branches that both changed a project. Run it after every such Git merge, also
when Git reports no conflict and the project opens, because Git joins files and knows nothing of a design.
It reads three versions of the project and puts the merged design into the project folder <dir>:
the base, which is the last commit that both branches have, ours, which is the branch you are on, and theirs,
which is the branch you merge into it. It never runs Git, and in <dir> it changes only the design files.
Before that it copies the project as it is to a new folder in it, before-merge-1 the first time. Git ignores that
folder, and the report says how to go back to it. You remove it when you no longer need it.

These commands are for Git Bash and PowerShell, at the top of the repository, with the path of your project in
place of amplifier. First solve the conflicts in the other files of the project, such as project.toml, because
git add takes them as they are. And remove the three folders if they are still there from an earlier merge: Git
does not replace them, and the designs in them are old.

If Git has stopped with a conflict:
  git worktree add --detach ../merge-base $(git merge-base --all HEAD MERGE_HEAD)
  git worktree add --detach ../merge-ours HEAD
  git worktree add --detach ../merge-theirs MERGE_HEAD

If Git has finished, and the merge is the last commit:
  git worktree add --detach ../merge-base $(git merge-base --all HEAD^1 HEAD^2)
  git worktree add --detach ../merge-ours HEAD^1
  git worktree add --detach ../merge-theirs HEAD^2

Then, in both cases:
  siliconcraft-cli merge ./amplifier --base ../merge-base/amplifier --ours ../merge-ours/amplifier --theirs ../merge-theirs/amplifier

Only when it says that both designs are merged:
  git add ./amplifier
  git commit -m \"Merge the designs of both branches\"
  git worktree remove ../merge-base
  git worktree remove ../merge-ours
  git worktree remove ../merge-theirs

If Git answers the first line with its usage text, the branches have two last common commits. Give it one of
the hashes that the git merge-base command prints, and read the list of changes of this command with care.

Libraries, cells and views are known by their names. A view that one branch changed is taken from it whole. If
both changed one view in different ways, nothing is written. --take-ours or --take-theirs takes one version of
it, named by its file as the list of conflicts has it, and you draw the other change again afterwards.
git diff --no-index with two of the listed files shows what a branch changed.
Nothing is written either if one branch removed what the other one changed or placed, if cells would contain
each other, or if both changed the technology. If a placed cell is the problem, remove it in the copy of ours or
theirs with the usual commands, such as schematic remove, and run this again with --replace.
If only one branch has added a PDK package, add it to the copy of the other one with add-package, which compares
the two. git worktree remove needs --force for a changed copy.
No command removes or brings back a library, a cell or a view. If a branch took one back with Git, undo that on
the branch, as with git revert, and merge the branches again.

If merge sees that <dir> was edited after the Git merge, or that it has something else that is in none of the
three versions, nothing is written. With --replace the result takes its place, and it is only in the copy.
merge cannot see every such edit, but the copy always has it.

Ours keeps all its identifiers. Objects of theirs can get new ones, which are listed.
A cell that place-layout placed keeps the record of its instance only if the two versions show that the merged
schematic has the same instance. Otherwise the cell stays without the record, and is listed. place-layout with
--instance <name> --replace places the right cell at the same position and records it again.
The merge makes sure that the design fits together. It checks no electrical and no design rules, so it lists
the cells that neither branch had like this. Run schematic erc, drc, nets and lvs on them.

A new project has a file .gitattributes, which keeps Git from joining two versions of a design file. To have it in
an older project, make a new one and copy the file.

merge exits with 0 when the design was merged and saved, 2 when there are conflicts and nothing was written,
and 1 when it could not run. Running it again changes nothing and says so. It prints up to 20 entries of each
kind. --json lists them all, up to 64 MiB.
";

/// A command of `merge`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MergeCommand {
    Help,
    Version,
    Run { request: MergeRequest, json: bool },
}

fn invalid(reason: impl Into<String>) -> Refusal {
    Refusal::invalid(WHAT, reason)
}

/// Parse the arguments after `merge`.
pub(crate) fn parse<'a>(mut args: impl Iterator<Item = &'a OsStr>) -> Result<MergeCommand> {
    let mut folders: BTreeMap<&str, PathBuf> = BTreeMap::new();
    let (mut project, mut take) = (None, Vec::new());
    let (mut json, mut replace, mut positional_only) = (false, false, false);
    while let Some(arg) = args.next() {
        match if positional_only { None } else { arg.to_str() } {
            Some("--") => positional_only = true,
            Some("--help" | "-h") => return Ok(MergeCommand::Help),
            Some("help") if project.is_none() => return Ok(MergeCommand::Help),
            Some("--version") => return Ok(MergeCommand::Version),
            Some("--json") => json = true,
            Some("--replace") => replace = true,
            Some(option @ ("--base" | "--ours" | "--theirs")) => {
                if folders.insert(option, option_value(&mut args, option)?.into()).is_some() {
                    return Err(invalid(format!("{option} is given more than once")));
                }
            }
            Some(option @ ("--take-ours" | "--take-theirs")) => {
                let file = option_value(&mut args, option)?.to_str().ok_or_else(|| invalid(format!("{option} must be valid UTF-8")))?;
                take.push((file.to_owned(), if option == "--take-ours" { Side::Ours } else { Side::Theirs }));
            }
            _ if !positional_only && arg.as_encoded_bytes().starts_with(b"-") => {
                return Err(invalid(format!("unexpected option {arg:?} of merge. Use --help for usage.")));
            }
            _ if project.is_none() => project = Some(PathBuf::from(arg)),
            _ => return Err(invalid(format!("unexpected argument {arg:?}. merge takes <dir>. Use --help for usage."))),
        }
    }
    let mut folder = |option: &str, what: &str| {
        let missing = || invalid(format!("{option} is required: the folder of the project {what}. merge --help says how Git makes it."));
        folders.remove(option).ok_or_else(missing)
    };
    let request = MergeRequest {
        project: project.ok_or_else(|| invalid("merge takes the project folder <dir>. Use --help for usage."))?,
        base: folder("--base", "in the last commit that both branches have")?,
        ours: folder("--ours", "on the branch you are on")?,
        theirs: folder("--theirs", "on the branch you merge into it")?,
        take,
        replace,
    };
    Ok(MergeCommand::Run { request, json })
}

/// Run a command. The report, and whether the design was merged and saved.
pub(crate) fn run(command: &MergeCommand) -> Result<(String, bool)> {
    let (request, json) = match command {
        MergeCommand::Help => return Ok((HELP.trim_end().to_owned(), true)),
        MergeCommand::Version => return Ok((VERSION.to_owned(), true)),
        MergeCommand::Run { request, json } => (request, *json),
    };
    let (merged, folder) = match merge_projects(request).map_err(bounded_refusal)? {
        ProjectMerge::Saved { merged, kept, later_work } => (merged, Folder { is_new: true, kept, later_work }),
        ProjectMerge::SavedBefore { merged, kept } => (merged, Folder { is_new: false, kept, later_work: None }),
        ProjectMerge::Stopped(conflicts) => {
            let report = if json { conflicts_json(request, &conflicts, JSON_LISTS)? } else { conflicts_text(request, &conflicts) };
            return Ok((report, false));
        }
    };
    let report = if json { merged_json(request, &merged, &folder, JSON_LISTS)? } else { merged_text(request, &merged, &folder)? };
    Ok((report, true))
}

/// What the merge did in the project folder.
struct Folder {
    /// Whether this run has written the design. Otherwise it was there.
    is_new: bool,
    /// The folder in it with the project as it was, or the last one that a merge has made.
    kept: Option<String>,
    /// What was replaced only because the person asked for it.
    later_work: Option<String>,
}

fn cell_text(CellName { library, cell }: &CellName) -> String {
    format!("cell {} in library {}", quoted(cell), quoted(library))
}

fn view_text(ViewName { cell, kind }: &ViewName) -> String {
    format!("the {kind} of {}", cell_text(cell))
}

fn place_text(place: &Place) -> String {
    match place {
        Place::Library(library) => format!("library {}", quoted(library)),
        Place::Cell(cell) => cell_text(cell),
        Place::View(view) => view_text(view),
    }
}

fn change_name(change: Change) -> &'static str {
    match change {
        Change::Added => "added",
        Change::Changed => "changed",
        Change::Removed => "removed",
    }
}

/// `12 is now 13`, or `12 to 15 are now 16 to 19`.
fn run_text(run: &IdRun) -> String {
    let last = |first: u64| first.saturating_add(run.count.saturating_sub(1));
    match run.count {
        1 => format!("{} is now {}", run.theirs, run.merged),
        _ => format!("{} to {} are now {} to {}", run.theirs, last(run.theirs), run.merged, last(run.merged)),
    }
}

fn dropped_text(DroppedLink { view, placed, from, why }: &DroppedLink) -> String {
    let why = match why {
        LinkLoss::WasGone => format!("its instance was gone in {from} already"),
        LinkLoss::NotThere => "the merged schematic has no such instance".to_owned(),
        LinkLoss::Differs => "the instance of that name in the merged schematic is not shown to be the same one".to_owned(),
    };
    format!("{} in {}, from {from}: {why}", quoted(placed), view_text(view))
}

fn merged_text(request: &MergeRequest, merged: &Merged, folder: &Folder) -> Result<String> {
    let (project, revision) = (request.project.display(), merged.database.revision()?.0);
    let kept = folder.kept.as_ref().map(|kept| path_in(&request.project, kept));
    let mut lines = Vec::new();
    if folder.is_new {
        lines.push(format!("Merged both designs into {project} at revision {revision}"));
        lines.extend(folder.later_work.as_ref().map(|found| {
            format!(
                "Not in the result, because of --replace: {found}. If the three folders are from an earlier merge, the branches are not merged yet"
            )
        }));
        lines.extend(kept.map(|kept| {
            format!(
                "The project as it was is in {kept}, which Git ignores. To go back, remove design.json and the numbered .json files, such as \
                 layouts/V3.json, in libraries, layouts, schematics and views of {project}, and copy those of that folder to their places. Remove \
                 the folder when you no longer need it"
            )
        }));
    } else {
        lines.push(format!(
            "Nothing was written, because {project} already had this merged design at revision {revision}. If Git has merged the branches again \
             since then, the three folders are those of the earlier merge: remove them, make them again and run this again"
        ));
        lines.extend(kept.map(|kept| format!("The last copy that a merge has kept is {kept}")));
    }
    for (side, title) in [(Side::Ours, "Ours, since the base"), (Side::Theirs, "Theirs, since the base")] {
        let changes: Vec<_> = merged.changes.iter().filter(|change| change.0 == side).collect();
        section(&mut lines, title, &changes, |(_, place, change)| Ok(format!("{} {}", change_name(*change), place_text(place))))?;
    }
    section(&mut lines, "Not in the result, because the other version was taken", &merged.left_out, |(side, view)| {
        Ok(format!("{side}: {}", view_text(view)))
    })?;
    section(&mut lines, "Made in both branches, and one in the result because the names are the same", &merged.made_twice, |place| {
        Ok(place_text(place))
    })?;
    let title = "New identifiers of objects of theirs. A script, a testbench or a net name such as _n12_Y from theirs needs the new number";
    section(&mut lines, title, &merged.renumbered, |run| Ok(run_text(run)))?;
    let title = "Placed cells that no longer record which instance they are for. place-layout --instance <name> --replace places the right cell there \
                 and records it again";
    section(&mut lines, title, &merged.dropped_links, |link| Ok(dropped_text(link)))?;

    let checks = &merged.check_again;
    if checks.is_empty() {
        lines.push("Every cell is as in ours or as in theirs, with all that it places. No electrical or design rule was checked.".to_owned());
        return Ok(lines.join("\n"));
    }
    let title = "No electrical or design rule was checked. Neither branch had these cells as they are now, with all that they place. Run \
                 schematic erc, drc, nets and lvs on them";
    section(&mut lines, title, checks, |check| Ok(cell_text(&check.cell)))?;
    let redrawn: Vec<_> = checks.iter().flat_map(|check| check.redrawn.iter().map(move |symbol| (&check.cell, symbol))).collect();
    let title = "Schematics with a symbol from the other version. Look at the wires, because schematic erc does not notice two pins that changed \
                 places";
    section(&mut lines, title, &redrawn, |(cell, symbol)| {
        Ok(format!("every instance of {} in the schematic of {}", quoted(&symbol.cell), cell_text(cell)))
    })?;
    Ok(lines.join("\n"))
}

/// The folder of a version as the person gave it, with a path in it.
fn file_of(request: &MergeRequest, version: Version, file: &str) -> String {
    let folder: &Path = match version {
        Version::Base => &request.base,
        Version::Ours => &request.ours,
        Version::Theirs => &request.theirs,
    };
    path_in(folder, file)
}

fn path_in(folder: &Path, file: &str) -> String {
    format!("{}/{file}", folder.display().to_string().trim_end_matches(['/', '\\']))
}

fn problem_text(problem: &MergeProblem) -> String {
    match problem {
        MergeProblem::View(view) => format!("Both sides changed {} in different ways", view_text(view)),
        MergeProblem::Removed { place, by } => {
            let other = if *by == Side::Ours { Side::Theirs } else { Side::Ours };
            format!("{} was removed in {by} and changed in {other}", capitalised(&place_text(place)))
        }
        MergeProblem::PlacesRemoved { view, instance, master, by } => {
            format!("{} places {} as {}, which was removed in {by}", capitalised(&view_text(view)), cell_text(master), quoted(instance))
        }
        MergeProblem::ReadOnly { library } => format!("Both sides made library {}, and only one of the two is read-only", quoted(library)),
        MergeProblem::Cycle { .. } => "These cells would contain each other".to_owned(),
    }
}

fn capitalised(text: &str) -> String {
    let (first, rest) = text.split_at(text.chars().next().map_or(0, char::len_utf8));
    first.to_uppercase() + rest
}

fn conflicts_text(request: &MergeRequest, conflicts: &[FileConflict]) -> String {
    let count = if conflicts.len() == 1 { "is 1 conflict".to_owned() } else { format!("are {} conflicts", conflicts.len()) };
    let mut lines = vec![format!("Nothing was written to {}, because there {count} between ours and theirs", request.project.display())];
    let more = |left_out: usize| (left_out > 0).then(|| format!("and {left_out} more. Use --json to list them"));
    for FileConflict { problem, files } in conflicts.iter().take(LISTED) {
        lines.push(problem_text(problem));
        if let MergeProblem::Cycle { placements } = problem {
            let shown = placements.iter().take(LISTED);
            lines.extend(shown.map(|(view, instance)| format!("  {} places the next one as {}", view_text(view), quoted(instance))));
            lines.extend(more(placements.len().saturating_sub(LISTED)).map(|more| format!("  {more}")));
        }
        lines.extend(files.iter().take(LISTED).map(|(version, file)| format!("  {version}: {}", file_of(request, *version, file))));
        lines.extend(more(files.len().saturating_sub(LISTED)).map(|more| format!("  {more}")));
        if let Some(file) = file_to_take(problem, files) {
            lines.push("  To take one version of it whole, add one of these and run this again".to_owned());
            lines.extend(["ours", "theirs"].map(|side| format!("    --take-{side} {file}")));
        }
    }
    lines.extend(more(conflicts.len().saturating_sub(LISTED)));
    if conflicts.iter().any(|conflict| !matches!(conflict.problem, MergeProblem::View(_))) {
        lines.push(
            "What was removed, placed or made in two ways has no choice here. merge --help says what to change in ours or theirs before you run this \
             again."
                .to_owned(),
        );
    }
    lines.join("\n")
}

/// The file that `--take-ours` and `--take-theirs` know a view by, if a version of it can be taken.
fn file_to_take<'a>(problem: &MergeProblem, files: &'a [(Version, String)]) -> Option<&'a str> {
    let ours = files.iter().find(|(version, _)| *version == Version::Ours)?;
    matches!(problem, MergeProblem::View(_)).then_some(ours.1.as_str())
}

fn cell_json(CellName { library, cell }: &CellName) -> Value {
    json!({ "library": &**library, "cell": &**cell })
}

/// The names of a library, a cell or a view as members of an object, with others.
fn named(place: &Place, others: Value) -> Value {
    let mut members = Map::new();
    let (library, cell, kind) = match place {
        Place::Library(library) => (library, None, None),
        Place::Cell(CellName { library, cell }) => (library, Some(cell), None),
        Place::View(ViewName { cell: CellName { library, cell }, kind }) => (library, Some(cell), Some(*kind)),
    };
    members.insert("library".into(), json!(&**library));
    members.extend(cell.map(|cell| ("cell".into(), json!(&**cell))));
    members.extend(kind.map(|kind: ViewKind| ("view".into(), json!(kind))));
    if let Value::Object(others) = others {
        members.extend(others);
    }
    Value::Object(members)
}

fn merged_json(request: &MergeRequest, merged: &Merged, folder: &Folder, limit: usize) -> Result<String> {
    let mut lists = Lists { room: limit, left_out: BTreeMap::new() };
    let change = |_: &mut Lists, (side, place, change): &(Side, Place, Change)| {
        Ok(named(place, json!({ "side": side.to_string(), "change": change_name(*change) })).to_string())
    };
    let left_out =
        |_: &mut Lists, (side, view): &(Side, ViewName)| Ok(named(&Place::View(view.clone()), json!({ "side": side.to_string() })).to_string());
    let run = |_: &mut Lists, run: &IdRun| Ok(json!({ "theirs": run.theirs, "count": run.count, "merged": run.merged }).to_string());
    let dropped = |_: &mut Lists, DroppedLink { view, placed, from, why }: &DroppedLink| {
        let why = match why {
            LinkLoss::WasGone => "was_gone",
            LinkLoss::NotThere => "not_there",
            LinkLoss::Differs => "differs",
        };
        Ok(named(&Place::View(view.clone()), json!({ "placed": placed, "from": from.to_string(), "why": why })).to_string())
    };
    let check = |lists: &mut Lists, check: &CheckAgain| {
        let redrawn = lists.array("redrawn_symbols", &check.redrawn, |_, cell| Ok(cell_json(cell).to_string()))?;
        Ok(object(&cell_json(&check.cell), &[("redrawn_symbols", redrawn)]))
    };
    let arrays = [
        ("check_again", lists.array("check_again", &merged.check_again, check)?),
        ("changes", lists.array("changes", &merged.changes, change)?),
        ("not_taken", lists.array("not_taken", &merged.left_out, left_out)?),
        ("made_twice", lists.array("made_twice", &merged.made_twice, |_, place| Ok(named(place, Value::Null).to_string()))?),
        ("renumbered", lists.array("renumbered", &merged.renumbered, run)?),
        ("dropped_records", lists.array("dropped_records", &merged.dropped_links, dropped)?),
    ];
    let members = json!({
        "status": if folder.is_new { "merged" } else { "merged_before" },
        "project": request.project.to_str(),
        "revision": merged.database.revision()?.0,
        "kept": folder.kept.as_ref().map(|kept| path_in(&request.project, kept)),
        "replaced": folder.later_work,
        "left_out": lists.left_out,
    });
    Ok(object(&members, &arrays))
}

fn conflicts_json(request: &MergeRequest, conflicts: &[FileConflict], limit: usize) -> Result<String> {
    let mut lists = Lists { room: limit, left_out: BTreeMap::new() };
    let entry = |lists: &mut Lists, FileConflict { problem, files }: &FileConflict| {
        let members = match problem {
            MergeProblem::View(view) => named(&Place::View(view.clone()), json!({ "problem": "both_changed", "take": file_to_take(problem, files) })),
            MergeProblem::Removed { place, by } => named(place, json!({ "problem": "removed_and_changed", "removed_by": by.to_string() })),
            MergeProblem::PlacesRemoved { view, instance, master, by } => {
                let others = json!({ "problem": "places_removed", "instance": instance, "master": cell_json(master), "removed_by": by.to_string() });
                named(&Place::View(view.clone()), others)
            }
            MergeProblem::ReadOnly { library } => named(&Place::Library(library.clone()), json!({ "problem": "read_only_in_one" })),
            MergeProblem::Cycle { .. } => json!({ "problem": "cycle" }),
        };
        let file = |_: &mut Lists, (version, file): &(Version, String)| {
            Ok(json!({ "version": version.to_string(), "file": file, "path": file_of(request, *version, file) }).to_string())
        };
        let mut arrays = vec![("files", lists.array("files", files, file)?)];
        if let MergeProblem::Cycle { placements } = problem {
            let placement = |_: &mut Lists, (view, instance): &(ViewName, String)| {
                Ok(named(&Place::View(view.clone()), json!({ "instance": instance })).to_string())
            };
            arrays.push(("placements", lists.array("placements", placements, placement)?));
        }
        Ok(object(&members, &arrays))
    };
    let conflicts = lists.array("conflicts", conflicts, entry)?;
    let members = json!({ "status": "conflicts", "project": request.project.to_str(), "left_out": lists.left_out });
    Ok(object(&members, &[("conflicts", conflicts)]))
}

#[cfg(test)]
mod tests;
