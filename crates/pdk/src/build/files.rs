//! Reading the files of a PDK and writing a package.

use std::collections::BTreeMap;
use std::fs::{self, File};
use std::io::{ErrorKind, Read, Write};
use std::path::{Component, Path, PathBuf};

use sha2::{Digest, Sha256};

use super::{Mapping, WHAT};
use crate::fingerprint::lower_hex;
use crate::{PdkLock, Refusal, Result};

/// Longest text file of a PDK that is read, in bytes.
const MAX_TEXT_BYTES: u64 = 4 * 1024 * 1024;

/// The files of a PDK that a package is made from.
pub(super) struct Inputs {
    /// Each text with LF at the end of its lines, by its path in the PDK.
    texts: BTreeMap<&'static str, String>,
    /// The SHA-256 of every file. That of a text is without the CR at the end of its lines, because Git may add it.
    pub(super) hashes: BTreeMap<&'static str, String>,
    /// Whether the document of design rules is the one that the mapping was written from.
    pub(super) document_read: bool,
}

impl Inputs {
    pub(super) fn read(source: &Path, mapping: &Mapping) -> Result<Self> {
        let files = &mapping.files;
        let names = [files.licence, files.authors, files.layers, files.values].into_iter().chain(files.rules.iter().copied());
        let names = names.chain(mapping.devices.iter().flat_map(|device| [device.header, device.ranges]));
        let (mut texts, mut hashes) = (BTreeMap::new(), BTreeMap::new());
        for name in names {
            if !texts.contains_key(name) {
                let text = read_text(&source.join(name))?;
                hashes.insert(name, lower_hex(Sha256::digest(text.as_bytes())));
                texts.insert(name, text);
            }
        }
        let document = hash_document(&source.join(files.document))?;
        let document_read = document.as_deref() == Some(mapping.document_sha256);
        hashes.extend(document.map(|hash| (files.document, hash)));
        Ok(Self { texts, hashes, document_read })
    }

    pub(super) fn text(&self, name: &str) -> &str {
        self.texts.get(name).map_or("", String::as_str)
    }
}

fn read_text(path: &Path) -> Result<String> {
    let mut bytes = Vec::new();
    File::open(path).and_then(|file| file.take(MAX_TEXT_BYTES + 1).read_to_end(&mut bytes)).map_err(|error| io_error(path, &error))?;
    if bytes.len() as u64 > MAX_TEXT_BYTES {
        return Err(Refusal::unsupported(WHAT, format!("{} is longer than {MAX_TEXT_BYTES} bytes", path.display())));
    }
    let text = String::from_utf8(bytes).map_err(|error| Refusal::invalid(WHAT, format!("{}: {error}", path.display())))?;
    Ok(text.replace("\r\n", "\n"))
}

/// The hash of a file of any length, or `None` if there is none.
fn hash_document(path: &Path) -> Result<Option<String>> {
    let mut file = match File::open(path) {
        Ok(file) => file,
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(io_error(path, &error)),
    };
    let mut hasher = Sha256::new();
    let mut buffer = vec![0; 64 * 1024];
    loop {
        match file.read(&mut buffer) {
            Ok(0) => return Ok(Some(lower_hex(hasher.finalize()))),
            Ok(count) => hasher.update(buffer.get(..count).unwrap_or_default()),
            Err(error) if error.kind() == ErrorKind::Interrupted => {}
            Err(error) => return Err(io_error(path, &error)),
        }
    }
}

/// Refuse to write into the PDK, which is only read.
pub(super) fn check_folders(source: &Path, packages: &Path) -> Result<()> {
    let real_source = fs::canonicalize(source).map_err(|error| io_error(source, &error))?;
    // The folder for packages may not exist yet. Its nearest parent that exists says where it will be.
    let mut existing = packages;
    loop {
        let found = if existing.as_os_str().is_empty() { Path::new(".") } else { existing };
        match fs::canonicalize(found) {
            Ok(found) => {
                let new = packages.strip_prefix(existing).unwrap_or(packages);
                if !new.components().all(|part| matches!(part, Component::Normal(_) | Component::CurDir)) {
                    return Err(Refusal::invalid(WHAT, format!("{} goes through a folder that does not exist", packages.display())));
                }
                if found.starts_with(&real_source) {
                    return Err(Refusal::invalid(WHAT, format!("{} is inside the PDK {}, which is only read", packages.display(), source.display())));
                }
                return Ok(());
            }
            Err(error) if error.kind() == ErrorKind::NotFound => {}
            Err(error) => return Err(io_error(found, &error)),
        }
        existing = existing.parent().ok_or_else(|| Refusal::invalid(WHAT, format!("{} does not exist", packages.display())))?;
    }
}

/// A new folder that is removed again, with the files that were written into it, unless the package is complete.
struct Unfinished {
    directory: PathBuf,
    written: Vec<PathBuf>,
    complete: bool,
}

impl Drop for Unfinished {
    fn drop(&mut self) {
        if self.complete {
            return;
        }
        // The manifest is last, and goes first: a folder without it is no package.
        for path in self.written.iter().rev() {
            let _ = fs::remove_file(path);
        }
        // This fails, as it should, if somebody else put a file there.
        let _ = fs::remove_dir(&self.directory);
    }
}

/// Write the files into a new folder `<packages>/<name>/<version>`, in order, and check the result. The last file is the
/// manifest, without which the folder is no package.
pub(super) fn write_package(
    packages: &Path,
    name: &str,
    version: &str,
    files: &[(&str, String)],
    check: impl FnOnce(&Path) -> Result<PdkLock>,
) -> Result<(PathBuf, PdkLock)> {
    let parent = packages.join(name);
    fs::create_dir_all(&parent).map_err(|error| io_error(&parent, &error))?;
    let directory = parent.join(version);
    fs::create_dir(&directory).map_err(|error| {
        let manifest = files.last().map_or("", |(name, _)| name);
        if error.kind() != ErrorKind::AlreadyExists {
            io_error(&directory, &error)
        } else if directory.join(manifest).exists() {
            Refusal::conflict(WHAT, format!("{} exists, and nothing replaces an installed package", directory.display()))
        } else {
            let reason = "so it is no package. A build that was stopped leaves such a folder. Delete it if no build is running";
            Refusal::conflict(WHAT, format!("{} has no {manifest}, {reason}", directory.display()))
        }
    })?;
    let mut unfinished = Unfinished { directory: directory.clone(), written: Vec::new(), complete: false };
    for (file, text) in files {
        let path = directory.join(file);
        let mut writer = File::create_new(&path).map_err(|error| io_error(&path, &error))?;
        unfinished.written.push(path.clone());
        writer.write_all(text.as_bytes()).and_then(|()| writer.sync_all()).map_err(|error| io_error(&path, &error))?;
    }
    let lock = check(&directory)?;
    unfinished.complete = true;
    Ok((directory, lock))
}

fn io_error(path: &Path, error: &std::io::Error) -> Refusal {
    Refusal::io(WHAT, format!("{}: {error}", path.display()))
}
