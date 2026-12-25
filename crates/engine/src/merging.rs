//! Combining the designs of two Git branches in the project folder that Git has merged (`docs/adr/0008-merging-branches.md`)
//!
//! The person checks out three versions of the project: the last common one, and the last one of each branch. This reads
//! them, merges the designs and saves the result in the project folder. It never runs Git and changes no other file.
//!
//! What the project folder had before is kept in a folder of the project ([`storage::replace_design`]). So nothing is lost
//! if this takes somebody's later work for what Git has left. If it can tell that there is such work, it stops.
//!
//! It is not part of a [`Session`](crate::Session), because the design in the folder may not open, and because Git and not
//! undo takes back a merge.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

pub use siliconcraft_database::merge::{
    CellName, Change, CheckAgain, DroppedLink, IdRun, LinkLoss, MergeProblem, Merged, Place, Side, Version, ViewName,
};
use siliconcraft_database::merge::{DocumentId, MergeOutcome, Other, Versions, merge};
use siliconcraft_database::{Database, DatabaseParts, Refusal, Result};
use siliconcraft_pdk::PdkLock;
use siliconcraft_storage::{self as storage, SavedDesign};

use crate::{package_name, quoted};

const WHAT: &str = "engine::merge_projects";
/// The most things in the project folder that a message names because no version has them.
const LISTED: usize = 20;
/// The most bytes that these take together, but two are always named. A name with characters that are not printed as they
/// are gets much longer, and the CLI shows only the start of a long message, without what to do.
const MOST_LISTED: usize = 3000;

/// The folders of a merge, and what to take where both sides changed one view.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MergeRequest {
    /// The project in the repository, as Git has left it. It gets the result.
    pub project: PathBuf,
    /// The project as it was in the last commit that both branches have.
    pub base: PathBuf,
    /// The project of the branch that the person is on. The result keeps its identifiers.
    pub ours: PathBuf,
    /// The project of the branch that is merged into it.
    pub theirs: PathBuf,
    /// Views that both sides changed, each by its file in ours, and whose version of it to take whole.
    pub take: Vec<(String, Side)>,
    /// Save the result also if the project folder has something that is in none of the versions.
    pub replace: bool,
}

/// Two changes that do not fit together, with the files that show them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileConflict {
    pub problem: MergeProblem,
    /// Paths such as `layouts/V3.json` in the folder of the version.
    pub files: Vec<(Version, String)>,
}

/// What came of [`merge_projects`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ProjectMerge {
    /// The project folder has the merged design.
    Saved {
        merged: Box<Merged>,
        /// The folder in the project that has the project as it was before.
        kept: Option<String>,
        /// What the project folder had that is in none of the versions, or what else showed that it was saved again. Only
        /// [`MergeRequest::replace`] lets it be replaced.
        later_work: Option<String>,
    },
    /// The project folder had this design already, from an earlier run. Nothing was written. If Git has merged since and
    /// left the files as they were, the three versions are those of the earlier merge, and nothing here shows it.
    SavedBefore {
        merged: Box<Merged>,
        /// The last folder in the project that a merge has made, if one is still there.
        kept: Option<String>,
    },
    /// Nothing was written. There is at least one conflict.
    Stopped(Vec<FileConflict>),
}

/// One of the three versions, read from its folder.
struct Read {
    design: Database,
    lock: Option<PdkLock>,
}

/// Merge the designs of two branches and save the result in the project folder.
///
/// Nothing is written unless the whole merge succeeds. Then the design files of the project folder are replaced, and all
/// others stay as they are, also the technology lock. The project as it was is copied to a folder in it first.
///
/// If the project folder shows that it is not as Git has left these versions, this stops too, unless
/// [`MergeRequest::replace`] is set: something in it is in none of the versions, or somebody has saved since. Not every
/// such project shows it, and the copy is there for the others. Running this again changes nothing.
///
/// A side that was made without a PDK package, while the other one has added one, is refused if it has changed the design,
/// because nothing has compared the two. [`Session::add_package`](crate::Session::add_package) does that in the folder of
/// that side.
pub fn merge_projects(request: &MergeRequest) -> Result<ProjectMerge> {
    let name = |version: Version| match version {
        Version::Base => format!("the base in {}", request.base.display()),
        Version::Ours => format!("ours in {}", request.ours.display()),
        Version::Theirs => format!("theirs in {}", request.theirs.display()),
    };
    let project = format!("the project in {}", request.project.display());
    let folders = [
        (project.clone(), request.project.as_path()),
        (name(Version::Base), &request.base),
        (name(Version::Ours), &request.ours),
        (name(Version::Theirs), &request.theirs),
    ];
    check_folders(&folders)?;
    let read = |version: Version, folder: &Path| {
        let (_, design, lock) = storage::load_with_technology(folder).map_err(|refusal| about(&name(version), refusal))?;
        Ok(Read { design, lock })
    };
    let base = read(Version::Base, &request.base)?;
    let ours = read(Version::Ours, &request.ours)?;
    let theirs = read(Version::Theirs, &request.theirs)?;
    let versions = Versions { base: &base.design, ours: &ours.design, theirs: &theirs.design };
    // Before the check of the designs: a side that has only added a package has the design of base.
    check_packages(&base, [(&ours, name(Version::Ours), &request.ours), (&theirs, name(Version::Theirs), &request.theirs)])?;
    versions.check(name)?;
    let lock = merged_lock(&base.lock, &ours.lock, &theirs.lock)?;

    let take = views_to_take(&request.take, &ours.design, &name(Version::Ours))?;
    let same_technology = [same_lock(&ours.lock, lock), same_lock(&theirs.lock, lock)];
    let merged = match merge(versions, &take, same_technology)? {
        MergeOutcome::Merged(merged) => merged,
        MergeOutcome::Conflicts(conflicts) => {
            let with_paths = |files: Vec<_>| files.into_iter().map(|(version, file)| (version, storage::document_path(file))).collect();
            let conflicts = conflicts.into_iter().map(|conflict| FileConflict { problem: conflict.problem, files: with_paths(conflict.files) });
            return Ok(ProjectMerge::Stopped(conflicts.collect()));
        }
    };

    let found = storage::read_optional_lock(&request.project).map_err(|refusal| about(&project, refusal))?;
    if !same_lock(&found, lock) {
        let has_it = [(&ours, &request.ours), (&theirs, &request.theirs)].into_iter().find(|(side, _)| same_lock(&side.lock, lock));
        let to_do = match (lock, has_it) {
            (Some(_), Some((_, folder))) => format!("Copy {} from {} into it", storage::TECHNOLOGY_LOCK, folder.display()),
            _ => format!("Remove {} from it", storage::TECHNOLOGY_LOCK),
        };
        let (found, expected) = (lock_name(&found), lock_name(&lock.cloned()));
        return Err(Refusal::invalid(WHAT, format!("{project} {found}, but the merged one {expected}. {to_do} and run this again")));
    }
    let opened = match storage::load_with_technology(&request.project) {
        Ok((identity, design, _)) => Some((identity, design)),
        // The manifest and the lock could be read above, so it is the design that Git has left like this.
        Err(Refusal::Invalid { .. }) => None,
        Err(refusal) => return Err(about(&project, refusal)),
    };
    if opened.as_ref().is_some_and(|(_, design)| *design == merged.database) {
        return Ok(ProjectMerge::SavedBefore { merged, kept: storage::last_kept(&request.project)? });
    }
    // Nobody can have worked on in a design that does not open, but it shows whether these are the versions that Git has merged.
    let files = match &opened {
        Some((_, design)) => design.to_parts(),
        None => storage::read_parts(&request.project).map_err(|refusal| about(&project, refusal))?,
    };
    let later_work = later_work(&project, &files, versions)?;
    if let (Some(found), false) = (&later_work, request.replace) {
        return Err(Refusal::invalid(WHAT, format!("{found}. {REMAKE_OR_REPLACE}")));
    }
    let kept = match opened {
        Some((identity, design)) => storage::replace_design(&request.project, Some((&identity, &mut SavedDesign::new(design))), &merged.database)?,
        None => storage::replace_design(&request.project, None, &merged.database)?,
    };
    Ok(ProjectMerge::Saved { merged, kept, later_work })
}

/// What shows for certain that a project folder is not as Git has left it when it merged these versions.
///
/// It can't show everything. Somebody can save until the revision of a side is reached and put each view back to how some
/// version has it. No more rules are needed for that, because what is replaced is kept.
fn later_work(project: &str, files: &DatabaseParts, versions: Versions<'_>) -> Result<Option<String>> {
    let (others, count) = versions.find_others(files, LISTED)?;
    let describe = |other: &Other| match other {
        Other::Place(place) => describe(place),
        Other::View(kind, view) => storage::document_path(DocumentId::View(*kind, *view)),
    };
    let mut others: Vec<_> = others.iter().map(describe).collect();
    let mut length = 0;
    let fitting = others.iter().take_while(|other| {
        length += other.len();
        length <= MOST_LISTED
    });
    let fitting = fitting.count().max(2);
    others.truncate(fitting);
    if let Some((first, rest)) = others.split_first() {
        // The first can be a mixture that Git made, and the next one somebody's work.
        let more = if count > others.len() { format!(" and {} more", count - others.len()) } else { String::new() };
        let rest = if rest.is_empty() { String::new() } else { format!(". The same holds for {}{more}", rest.join(", ")) };
        return Ok(Some(format!(
            "{project} has {first} as in none of the three versions. It was edited after the Git merge, or Git joined two changes of it{rest}"
        )));
    }
    // Git leaves the revision of one side, and every save makes it higher. It is not above that of base if there is no design
    // here, or if this branch went back with Git and the person has raised the revision in its copy.
    let (here, of_ours, of_theirs) = (files.revision, versions.ours.revision()?, versions.theirs.revision()?);
    if here <= versions.base.revision()? || here == of_ours || here == of_theirs {
        return Ok(None);
    }
    Ok(Some(format!(
        "{project} is at revision {}, and Git leaves it at that of ours, {}, or of theirs, {}. So it was saved again after the merge, or Git has \
         merged other versions",
        here.0, of_ours.0, of_theirs.0
    )))
}

const REMAKE_OR_REPLACE: &str = "If the folder of a version is not what Git has merged, such as one left from an earlier merge, make it again. To \
     replace the design in the project folder all the same, add --replace. The merge then keeps it in another folder and says where";

/// The refusal with the folder that it is about in front.
fn about(folder: &str, refusal: Refusal) -> Refusal {
    match refusal {
        Refusal::Invalid { what, reason } => Refusal::invalid(what, format!("{folder}: {reason}")),
        Refusal::Unsupported { what, reason } => Refusal::unsupported(what, format!("{folder}: {reason}")),
        Refusal::Conflict { what, reason } => Refusal::conflict(what, format!("{folder}: {reason}")),
        Refusal::Io { what, reason } => Refusal::io(what, format!("{folder}: {reason}")),
        other => other,
    }
}

/// Refuse a folder that is given twice, and one that is not a version of the same project.
fn check_folders(folders: &[(String, &Path); 4]) -> Result<()> {
    let mut known: BTreeMap<PathBuf, &str> = BTreeMap::new();
    for (name, folder) in folders {
        let path = folder.canonicalize().map_err(|error| Refusal::io(WHAT, format!("{name}: {error}")))?;
        if let Some(other) = known.insert(path, name) {
            return Err(Refusal::invalid(WHAT, format!("{other} and {name} are the same folder. Each version needs its own copy of the project")));
        }
    }
    let mut first: Option<(&str, String)> = None;
    for (name, folder) in folders {
        let project = storage::read_manifest(folder).map_err(|refusal| about(name, refusal))?.name;
        match &first {
            None => first = Some((name, project)),
            Some((_, expected)) if *expected == project => {}
            Some((other, expected)) => {
                let reason = format!(
                    "{other} is named {expected:?}, and {name} is named {project:?}. So they are not versions of one project, or a branch has \
                     renamed it. If it has, give all four the same name in {}",
                    storage::PROJECT_FILE
                );
                return Err(Refusal::invalid(WHAT, reason));
            }
        }
    }
    Ok(())
}

/// The views of ours that these paths name.
fn views_to_take(paths: &[(String, Side)], ours: &Database, name: &str) -> Result<BTreeMap<ViewName, Side>> {
    let mut wanted = BTreeMap::new();
    for (path, side) in paths {
        let path = path.replace('\\', "/");
        if wanted.contains_key(&path) {
            return Err(Refusal::invalid(WHAT, format!("{path} is given twice. Take the version of one side")));
        }
        wanted.insert(path, *side);
    }
    let mut take = BTreeMap::new();
    for view in ours.views() {
        let path = storage::document_path(DocumentId::View(view.kind, view.id));
        if let Some(side) = wanted.remove(&path) {
            let cell = ours.cell(view.cell)?;
            let cell = CellName { library: ours.library(cell.library)?.name.as_str().into(), cell: cell.name.as_str().into() };
            take.insert(ViewName { cell, kind: view.kind }, side);
        }
    }
    match wanted.into_keys().next() {
        None => Ok(take),
        Some(path) => {
            let reason = format!("{path:?} is no view of {name}. Name a file as the list of conflicts does, such as layouts/V3.json");
            Err(Refusal::invalid(WHAT, reason))
        }
    }
}

/// Refuse a side that has changed the design without a PDK package, if the other one has added one since base. The design that
/// was drawn without it can use layers that the package does not have, or names of its devices, and then no command makes it
/// fit. Adding a package compares the two, so the person does that where the design is.
fn check_packages(base: &Read, sides: [(&Read, String, &Path); 2]) -> Result<()> {
    let [ours, theirs] = &sides;
    for ((with, name_with, _), (without, name_without, folder)) in [(ours, theirs), (theirs, ours)] {
        if let (None, Some(lock), None) = (&base.lock, &with.lock, &without.lock)
            && without.design != base.design
        {
            let reason = format!(
                "{name_with} has the PDK package {}, and {name_without} was drawn without one, so nothing has compared the two. Add the package to \
                 that folder, which does it, and run this again: siliconcraft-cli add-package {} --pdk <package folder>",
                package_name(lock),
                folder.display()
            );
            return Err(Refusal::invalid(WHAT, reason));
        }
    }
    Ok(())
}

/// Whether two locks name the same package, or both name none.
fn same_lock(a: &Option<PdkLock>, b: Option<&PdkLock>) -> bool {
    match (a, b) {
        (Some(a), Some(b)) => (&a.name, &a.version) == (&b.name, &b.version) && a.sha256.eq_ignore_ascii_case(&b.sha256),
        (None, None) => true,
        _ => false,
    }
}

/// The lock of the side that changed it. No lock is a value like another.
fn merged_lock<'a>(base: &'a Option<PdkLock>, ours: &'a Option<PdkLock>, theirs: &'a Option<PdkLock>) -> Result<Option<&'a PdkLock>> {
    if same_lock(ours, base.as_ref()) {
        Ok(theirs.as_ref())
    } else if same_lock(theirs, base.as_ref()) || same_lock(ours, theirs.as_ref()) {
        Ok(ours.as_ref())
    } else {
        let (ours, theirs) = (lock_name(ours), lock_name(theirs));
        let reason = format!(
            "both sides changed the technology of the project: ours {ours}, and theirs {theirs}. A design is drawn for one package, so the two cannot \
             be merged"
        );
        Err(Refusal::invalid(WHAT, reason))
    }
}

/// What a version has, with the hash, because two packages can have one name and one version.
fn lock_name(lock: &Option<PdkLock>) -> String {
    let named = |lock: &PdkLock| format!("has {} with SHA-256 {}", package_name(lock), lock.sha256.escape_debug());
    lock.as_ref().map_or_else(|| "has no PDK package".to_owned(), named)
}

fn describe(place: &Place) -> String {
    let cell = |CellName { library, cell }: &CellName| format!("cell {} in library {}", quoted(cell), quoted(library));
    match place {
        Place::Library(library) => format!("library {}", quoted(library)),
        Place::Cell(name) => cell(name),
        Place::View(name) => format!("the {} of {}", name.kind, cell(&name.cell)),
    }
}
