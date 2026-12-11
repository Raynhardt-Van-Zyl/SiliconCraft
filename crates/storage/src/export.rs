//! Publish generated files without claiming authored project paths.

use std::ffi::OsStr;
use std::fs;
use std::io::ErrorKind;
use std::path::{Components, Path, PathBuf};

use crate::{AUTHORED_DIRS, CREATE_FILE, PROJECT_FILE, ProjectManifest, Refusal, Result, TECHNOLOGY_LOCK, folder};

const WHAT: &str = "storage::publish_export";
const STAGE_PREFIX: &str = ".siliconcraft-export-";

/// Publish the completed export to a new file. The destination must have an existing parent
/// directory that supports hard links. Managed paths of the source and of projects encountered
/// through the addressed or resolved destination are reserved.
pub fn publish_export(project: &Path, destination: &Path, bytes: &[u8]) -> Result<()> {
    let (parent, name) = export_location(project, destination)?;
    // Even a destination named like a staging directory must never be reserved as one.
    let prefix = if fold_name(name).starts_with(STAGE_PREFIX) { ".siliconcraft-publish-" } else { STAGE_PREFIX };
    let destination = parent.join(name);
    let stage = folder::reserve_dir(WHAT, &parent, prefix)?;
    let staged = stage.join("output");
    let result = folder::write_synced(WHAT, &staged, bytes).and_then(|()| {
        fs::hard_link(&staged, &destination).map_err(|error| {
            if error.kind() == ErrorKind::AlreadyExists {
                Refusal::invalid(WHAT, format!("{} already exists. Choose a new output file.", destination.display()))
            } else {
                folder::io_error(WHAT, &destination, error)
            }
        })
    });
    let _ = fs::remove_file(staged);
    let _ = fs::remove_dir(stage);
    result
}

fn export_location<'a>(project: &Path, destination: &'a Path) -> Result<(PathBuf, &'a OsStr)> {
    let name = destination
        .file_name()
        .filter(|name| Path::new(name).file_name() == Some(*name))
        .filter(|name| destination.as_os_str().as_encoded_bytes().ends_with(name.as_encoded_bytes()))
        .ok_or_else(|| Refusal::invalid(WHAT, format!("{} must name an output file", destination.display())))?;
    let addressed = destination.parent().filter(|parent| !parent.as_os_str().is_empty()).unwrap_or(Path::new("."));
    let parent = fs::canonicalize(addressed).map_err(|error| folder::io_error(WHAT, addressed, error))?;
    let project = fs::canonicalize(project).map_err(|error| folder::io_error(WHAT, project, error))?;
    let folded_name = fold_name(name);
    let managed_name = folded_name.as_str();
    #[cfg(windows)]
    let managed_name = managed_name.split(':').next().unwrap_or_default().trim_end_matches([' ', '.']);
    if is_managed_source_path(&project, &parent, managed_name)?
        || is_managed_by_ancestor(&parent, managed_name)?
        || is_managed_by_addressed_project(addressed, &parent, managed_name)?
    {
        return Err(Refusal::invalid(WHAT, format!("{} is a managed project path", destination.display())));
    }
    Ok((parent, name))
}

fn is_managed_source_path(project: &Path, parent: &Path, name: &str) -> Result<bool> {
    if below(parent, project).is_some_and(|relative| is_managed_relative_path(relative, name)) {
        return Ok(true);
    }
    is_managed_document_alias(project, parent, name)
}

/// Storage reads numbered documents through symlinked document directories.
fn is_managed_document_alias(project: &Path, parent: &Path, name: &str) -> Result<bool> {
    for dir in folder::DOCUMENT_DIRS {
        if !is_numbered_document(dir, name) && !name.ends_with(folder::TEMP_SUFFIX) {
            continue;
        }
        let managed = project.join(dir);
        match fs::canonicalize(&managed) {
            Ok(managed) if below(parent, &managed).is_some_and(|mut relative| relative.next().is_none()) => return Ok(true),
            Err(error) if error.kind() != ErrorKind::NotFound => return Err(folder::io_error(WHAT, &managed, error)),
            _ => {}
        }
    }
    Ok(false)
}

fn is_managed_by_addressed_project(addressed: &Path, parent: &Path, name: &str) -> Result<bool> {
    if addressed == parent || !(name.ends_with(folder::TEMP_SUFFIX) || folder::DOCUMENT_DIRS.iter().any(|dir| is_numbered_document(dir, name))) {
        return Ok(false);
    }
    // Resolving a document-directory symlink can drop a project from the parent chain. Find
    // those projects by spelling, then compare the effective parent to their actual document
    // directories so a path that backs out of a directory is free to address another location.
    for ancestor in addressed.ancestors() {
        if has_project_manifest(ancestor)? && is_managed_document_alias(ancestor, parent, name)? {
            return Ok(true);
        }
    }
    Ok(false)
}

fn is_managed_by_ancestor(parent: &Path, name: &str) -> Result<bool> {
    for ancestor in parent.ancestors() {
        if let Ok(relative) = parent.strip_prefix(ancestor)
            && is_managed_relative_path(relative.components(), name)
            && has_project_manifest(ancestor)?
        {
            return Ok(true);
        }
    }
    Ok(false)
}

/// Detect a project without opening its design or replaying its save journal.
fn has_project_manifest(dir: &Path) -> Result<bool> {
    let path = dir.join(PROJECT_FILE);
    match fs::metadata(&path) {
        Ok(metadata) if metadata.is_file() => {}
        Ok(_) => return Ok(false),
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(false),
        Err(error) => return Err(folder::io_error(WHAT, &path, error)),
    }
    match fs::read_to_string(&path) {
        Ok(text) => Ok(toml::from_str::<ProjectManifest>(&text).is_ok()),
        Err(error) if matches!(error.kind(), ErrorKind::NotFound | ErrorKind::InvalidData) => Ok(false),
        Err(error) => Err(folder::io_error(WHAT, &path, error)),
    }
}

fn is_managed_relative_path(mut parent: Components<'_>, name: &str) -> bool {
    if name.ends_with(folder::TEMP_SUFFIX) {
        return true;
    }
    match parent.next() {
        None => {
            [PROJECT_FILE, TECHNOLOGY_LOCK, CREATE_FILE].contains(&name)
                || AUTHORED_DIRS.contains(&name)
                || folder::DOCUMENT_DIRS.contains(&name)
                || folder::is_document_path(name)
                || is_journal_name(name)
        }
        Some(first) => {
            let first = fold_name(first.as_os_str());
            is_journal_name(&first) || (parent.next().is_none() && is_numbered_document(&first, name))
        }
    }
}

fn is_numbered_document(dir: &str, name: &str) -> bool {
    let mut name = name.to_owned();
    if let Some(prefix) = name.get_mut(..1) {
        prefix.make_ascii_uppercase();
    }
    folder::is_document_path(&format!("{dir}/{name}"))
}

fn is_journal_name(name: &str) -> bool {
    name == folder::JOURNAL_DIR || name.starts_with(folder::STAGE_PREFIX) || name.starts_with(folder::RETIRED_PREFIX)
}

/// Reserved names are ASCII, but filesystems can fold Unicode letters to ASCII aliases.
fn fold_name(name: &OsStr) -> String {
    match name.to_str() {
        Some(text) if !text.is_ascii() => text.to_uppercase().to_lowercase(),
        _ => name.to_string_lossy().to_ascii_lowercase(),
    }
}

fn same_component(left: &OsStr, right: &OsStr) -> bool {
    left.as_encoded_bytes().eq_ignore_ascii_case(right.as_encoded_bytes())
        || matches!((left.to_str(), right.to_str()), (Some(a), Some(b)) if (!a.is_ascii() || !b.is_ascii()) && fold_name(left) == fold_name(right))
}

/// Compare canonical path components conservatively on case-insensitive filesystems.
fn below<'a>(path: &'a Path, root: &Path) -> Option<Components<'a>> {
    let mut components = path.components();
    for ancestor in root.components() {
        let component = components.next()?;
        if !same_component(component.as_os_str(), ancestor.as_os_str()) {
            return None;
        }
    }
    Some(components)
}
