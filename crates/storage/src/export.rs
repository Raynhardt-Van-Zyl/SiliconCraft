//! Publish generated files without claiming authored project paths.

use std::ffi::OsStr;
use std::fs;
use std::io::ErrorKind;
use std::path::{Components, Path, PathBuf};

use crate::{AUTHORED_DIRS, CREATE_FILE, PROJECT_FILE, Refusal, Result, TECHNOLOGY_LOCK, folder};

const WHAT: &str = "storage::publish_export";
const STAGE_PREFIX: &str = ".siliconcraft-export-";

/// Publish the completed export to a new file. The destination must have an existing parent
/// directory that supports hard links, and must be outside the project's managed paths.
pub fn publish_export(project: &Path, destination: &Path, bytes: &[u8]) -> Result<()> {
    let (parent, name) = export_location(project, destination)?;
    // Even a destination named like a staging directory must never be reserved as one.
    let prefix = if name.to_string_lossy().to_ascii_lowercase().starts_with(STAGE_PREFIX) { ".siliconcraft-publish-" } else { STAGE_PREFIX };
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
    let parent = destination.parent().filter(|parent| !parent.as_os_str().is_empty()).unwrap_or(Path::new("."));
    let parent = fs::canonicalize(parent).map_err(|error| folder::io_error(WHAT, parent, error))?;
    let project = fs::canonicalize(project).map_err(|error| folder::io_error(WHAT, project, error))?;
    if is_managed_path(&project, &parent, name)? {
        return Err(Refusal::invalid(WHAT, format!("{} is a managed project path", destination.display())));
    }
    Ok((parent, name))
}

fn is_managed_path(project: &Path, parent: &Path, name: &OsStr) -> Result<bool> {
    let folded_name = name.to_string_lossy().to_ascii_lowercase();
    let name = folded_name.as_str();
    #[cfg(windows)]
    let name = name.split(':').next().unwrap_or_default().trim_end_matches([' ', '.']);
    if let Some(mut below_project) = below(parent, project) {
        if name.ends_with(folder::TEMP_SUFFIX) {
            return Ok(true);
        }
        match below_project.next() {
            None => {
                if [PROJECT_FILE, TECHNOLOGY_LOCK, CREATE_FILE].contains(&name)
                    || AUTHORED_DIRS.contains(&name)
                    || folder::DOCUMENT_DIRS.contains(&name)
                    || folder::is_document_path(name)
                    || is_journal_name(name)
                {
                    return Ok(true);
                }
            }
            Some(first) if is_journal_name(&first.as_os_str().to_string_lossy().to_ascii_lowercase()) => return Ok(true),
            _ => {}
        }
    }

    // Storage reads the numbered documents even when a project document directory is a symlink.
    // Resolve those directories too, so exports cannot add documents through an outside alias.
    let mut document_name = name.to_string();
    if let Some(prefix) = document_name.get_mut(..1) {
        prefix.make_ascii_uppercase();
    }
    for dir in folder::DOCUMENT_DIRS {
        if !folder::is_document_path(&format!("{dir}/{document_name}")) && !name.ends_with(folder::TEMP_SUFFIX) {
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

fn is_journal_name(name: &str) -> bool {
    name == folder::JOURNAL_DIR || name.starts_with(folder::STAGE_PREFIX) || name.starts_with(folder::RETIRED_PREFIX)
}

/// Compare canonical path components conservatively on filesystems with ASCII case aliases.
fn below<'a>(path: &'a Path, root: &Path) -> Option<Components<'a>> {
    let mut components = path.components();
    for ancestor in root.components() {
        let component = components.next()?;
        if !component.as_os_str().as_encoded_bytes().eq_ignore_ascii_case(ancestor.as_os_str().as_encoded_bytes()) {
            return None;
        }
    }
    Some(components)
}
