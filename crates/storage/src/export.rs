//! Publish generated files without claiming authored project paths.

use std::ffi::OsStr;
use std::fs;
use std::io::{self, ErrorKind};
use std::path::{Components, Path, PathBuf};

use crate::retry::{Look, Patience, Step};
use crate::{AUTHORED_DIRS, CREATE_FILE, PROJECT_FILE, ProjectManifest, Refusal, Result, TECHNOLOGY_LOCK, folder};

const WHAT: &str = "storage::publish_export";
const STAGE_PREFIX: &str = ".siliconcraft-export-";

/// Publish the completed export to a new file. The destination must have an existing parent
/// directory that supports hard links. Managed paths of the source and of projects encountered
/// through the addressed or resolved destination are reserved.
pub fn publish_export(project: &Path, destination: &Path, bytes: &[u8]) -> Result<()> {
    publish_export_with(project, destination, bytes, &mut Patience::new())
}

pub(crate) fn publish_export_with(project: &Path, destination: &Path, bytes: &[u8], patience: &mut Patience) -> Result<()> {
    let (parent, name) = export_location(project, destination, patience)?;
    // Even a destination named like a staging directory must never be reserved as one.
    let prefix = if fold_name(name).starts_with(STAGE_PREFIX) { ".siliconcraft-publish-" } else { STAGE_PREFIX };
    let destination = parent.join(name);
    let stage = folder::reserve_dir(WHAT, &parent, prefix, patience)?;
    let staged = stage.join("output");
    let result = folder::write_synced(WHAT, &staged, bytes, patience).and_then(|()| {
        // Only this call knows the staged file. A second link to it is the export, published by a
        // denied try, even if another program has already moved it on.
        let look = || Ok(if link_count(&staged)? > 1 { Look::Done(()) } else { Look::Ready });
        let since = patience.waits();
        patience.repeat(
            Step::Link,
            &destination,
            since,
            || fs::hard_link(&staged, &destination),
            look,
            |error| {
                if error.kind() == ErrorKind::AlreadyExists {
                    Refusal::invalid(WHAT, format!("{} already exists. Choose a new output file.", destination.display()))
                } else {
                    folder::io_error(WHAT, &destination, error)
                }
            },
        )
    });
    patience.discard(&staged, || fs::remove_file(&staged));
    patience.discard(&stage, || fs::remove_dir(&stage));
    result
}

/// How many directory entries name the file.
fn link_count(path: &Path) -> io::Result<u64> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        Ok(fs::metadata(path)?.nlink())
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        // Asking for no access rights works even while another program has the file to itself.
        let file = fs::OpenOptions::new().access_mode(0).open(path)?;
        Ok(winapi_util::file::information(&file)?.number_of_links())
    }
    #[cfg(not(any(unix, windows)))]
    {
        Err(ErrorKind::Unsupported.into())
    }
}

fn canonicalize(path: &Path, patience: &mut Patience) -> io::Result<PathBuf> {
    patience.retry(Step::Read, path, || fs::canonicalize(path))
}

fn export_location<'a>(project: &Path, destination: &'a Path, patience: &mut Patience) -> Result<(PathBuf, &'a OsStr)> {
    let name = destination
        .file_name()
        .filter(|name| Path::new(name).file_name() == Some(*name))
        .filter(|name| destination.as_os_str().as_encoded_bytes().ends_with(name.as_encoded_bytes()))
        .ok_or_else(|| Refusal::invalid(WHAT, format!("{} must name an output file", destination.display())))?;
    let addressed = destination.parent().filter(|parent| !parent.as_os_str().is_empty()).unwrap_or(Path::new("."));
    let parent = canonicalize(addressed, patience).map_err(|error| folder::io_error(WHAT, addressed, error))?;
    let project = canonicalize(project, patience).map_err(|error| folder::io_error(WHAT, project, error))?;
    let folded_name = fold_name(name);
    let managed_name = folded_name.as_str();
    #[cfg(windows)]
    let managed_name = managed_name.split(':').next().unwrap_or_default().trim_end_matches([' ', '.']);
    if is_managed_source_path(&project, &parent, managed_name, patience)?
        || is_managed_by_destination_project(addressed, &parent, managed_name, patience)?
    {
        return Err(Refusal::invalid(WHAT, format!("{} is a managed project path", destination.display())));
    }
    Ok((parent, name))
}

fn is_managed_source_path(project: &Path, parent: &Path, name: &str, patience: &mut Patience) -> Result<bool> {
    if below(parent, project).is_some_and(|relative| is_managed_relative_path(relative, name)) {
        return Ok(true);
    }
    is_managed_document_alias(project, parent, name, patience)
}

/// Storage reads numbered documents through symlinked document directories.
fn is_managed_document_alias(project: &Path, parent: &Path, name: &str, patience: &mut Patience) -> Result<bool> {
    for dir in folder::DOCUMENT_DIRS {
        if !is_numbered_document(dir, name) && !name.ends_with(folder::TEMP_SUFFIX) {
            continue;
        }
        let managed = project.join(dir);
        match canonicalize(&managed, patience) {
            Ok(managed) if below(parent, &managed).is_some_and(|mut relative| relative.next().is_none()) => return Ok(true),
            Err(error) if error.kind() != ErrorKind::NotFound => return Err(folder::io_error(WHAT, &managed, error)),
            _ => {}
        }
    }
    Ok(false)
}

fn is_managed_by_destination_project(addressed: &Path, parent: &Path, name: &str, patience: &mut Patience) -> Result<bool> {
    let check_alias = name.ends_with(folder::TEMP_SUFFIX) || folder::DOCUMENT_DIRS.iter().any(|dir| is_numbered_document(dir, name));
    // A project may contain the output's effective path or appear only in the addressed
    // path through an outbound symlink. Compare both chains against the effective location.
    let addressed_ancestors = addressed.ancestors().filter(|_| check_alias && addressed != parent);
    for ancestor in parent.ancestors().chain(addressed_ancestors) {
        let direct = parent.strip_prefix(ancestor).is_ok_and(|relative| is_managed_relative_path(relative.components(), name));
        if (direct || check_alias)
            && has_project_manifest(ancestor, patience)?
            && (direct || is_managed_document_alias(ancestor, parent, name, patience)?)
        {
            return Ok(true);
        }
    }
    Ok(false)
}

/// Detect a project without opening its design or replaying its save journal.
fn has_project_manifest(dir: &Path, patience: &mut Patience) -> Result<bool> {
    let path = dir.join(PROJECT_FILE);
    let read = || match fs::metadata(&path) {
        // On Windows this read is denied while another session holds the project's lock to save.
        Ok(metadata) if metadata.is_file() => fs::read_to_string(&path).map(Some),
        Ok(_) => Ok(None),
        Err(error) => Err(error),
    };
    match patience.retry(Step::Read, &path, read) {
        Ok(text) => Ok(text.is_some_and(|text| toml::from_str::<ProjectManifest>(&text).is_ok())),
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
