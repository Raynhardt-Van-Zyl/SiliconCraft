//! Content fingerprints for installed PDK packages.
//!
//! The SHA-256 input starts with a versioned domain and then takes each regular file in
//! lexical UTF-8 relative path order. Each entry contains a big-endian u64 path byte count,
//! the slash-separated path, a big-endian u64 content byte count, and the content. Directory
//! entries and filesystem metadata are outside the fingerprint.
//! File metadata and membership are checked again after reading to catch concurrent edits.

use std::collections::BTreeMap;
use std::fs::{self, File, FileType, Metadata};
use std::io::{self, Read};
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use sha2::{Digest, Sha256};

use crate::{Refusal, Result};

const WHAT: &str = "pdk::read_package";
const DOMAIN: &[u8] = b"SiliconCraft PDK package v1\0";
const MANIFEST: &str = "pdk.toml";
const LAYERS: &str = "layers.toml";
pub(super) const CORNERS: &str = "corners.toml";
pub(super) const DEVICES: &str = "devices.toml";
pub(super) const PARASITICS: &str = "parasitics.toml";
pub(super) const RULES: &str = "rules.toml";
pub(super) const VIAS: &str = "vias.toml";

/// Longest device, corner or parasitics file that is parsed, in bytes. Parsed TOML can take several hundred
/// times the memory of its text. The older declaration files have no limit, because packages that
/// load today must keep loading.
const MAX_PARSED_BYTES: u64 = 1024 * 1024;

pub(super) struct HashedPackage {
    pub(super) manifest: Vec<u8>,
    pub(super) layer_map: Option<Vec<u8>>,
    /// Contents of the selected declaration files that exist, by file name.
    pub(super) declarations: BTreeMap<&'static str, Vec<u8>>,
    /// Relative path of every hashed file, in ascending order.
    pub(super) members: Vec<String>,
    pub(super) sha256: String,
}

/// What to keep of a file's bytes besides their part of the package digest.
enum Keep<'a> {
    Contents(&'a mut Vec<u8>),
    /// A digest of the content alone.
    Digest(&'a mut Sha256),
}

struct PackageFile {
    relative: String,
    path: PathBuf,
    stamp: FileStamp,
}

impl PackageFile {
    fn check_metadata(&self, metadata: &Metadata) -> Result<()> {
        check_entry(&self.path, metadata.file_type())?;
        if !metadata.is_file() {
            return Err(Refusal::conflict(WHAT, format!("{} is no longer a regular file", self.path.display())));
        }
        self.stamp.check(&self.path, &FileStamp::new(metadata))
    }

    fn check_path(&self) -> Result<()> {
        let metadata = fs::symlink_metadata(&self.path).map_err(|error| io_error(&self.path, error))?;
        self.check_metadata(&metadata)
    }
}

#[derive(PartialEq, Eq)]
struct FileStamp {
    size: u64,
    modified: Option<SystemTime>,
    created: Option<SystemTime>,
    #[cfg(unix)]
    unix_identity_and_change_time: (u64, u64, i64, i64),
}

impl FileStamp {
    fn new(metadata: &Metadata) -> Self {
        #[cfg(unix)]
        use std::os::unix::fs::MetadataExt;

        Self {
            size: metadata.len(),
            modified: metadata.modified().ok(),
            created: metadata.created().ok(),
            #[cfg(unix)]
            unix_identity_and_change_time: (metadata.dev(), metadata.ino(), metadata.ctime(), metadata.ctime_nsec()),
        }
    }

    fn check(&self, path: &Path, current: &Self) -> Result<()> {
        check_length(path, self.size, current.size)?;
        if self != current {
            return Err(Refusal::conflict(WHAT, format!("{} changed identity or timestamps while reading", path.display())));
        }
        Ok(())
    }
}

/// Hash a package and capture the manifest and layer map for the package metadata.
pub(super) fn read_package(dir: &Path) -> Result<HashedPackage> {
    read_package_with_declarations(dir, |_| Ok(Vec::new()))
}

/// Capture the declaration files that `select` names, given the manifest, from the same bytes fed
/// into the digest. Every other file is hashed without buffering it.
pub(super) fn read_package_with_declarations(dir: &Path, select: impl FnOnce(&[u8]) -> Result<Vec<&'static str>>) -> Result<HashedPackage> {
    read(dir, select, None).map(|(package, _)| package)
}

/// Hash a package, and from the same bytes the one of its files with this relative path. The second value is
/// that file's own path and SHA-256, or `None` if the package has no such file.
pub(super) fn read_package_and_file(dir: &Path, relative: &str) -> Result<(HashedPackage, Option<(PathBuf, String)>)> {
    read(dir, |_| Ok(Vec::new()), Some(relative))
}

fn read(
    dir: &Path,
    select: impl FnOnce(&[u8]) -> Result<Vec<&'static str>>,
    single: Option<&str>,
) -> Result<(HashedPackage, Option<(PathBuf, String)>)> {
    let files = package_files(dir)?;
    let Some(manifest_file) = files.iter().find(|file| file.relative == MANIFEST) else {
        return Err(Refusal::invalid(WHAT, format!("{} has no {MANIFEST}", dir.display())));
    };
    // Some declaration files sort before the manifest, so the selection needs a first read of it.
    // The digest covers a second read, which must give the same bytes.
    let selecting = read_file(manifest_file)?;
    let selected = select(&selecting)?;
    for file in &files {
        let limited = [DEVICES, CORNERS, PARASITICS].iter().any(|name| file.relative == **name && selected.contains(name));
        if limited && file.stamp.size > MAX_PARSED_BYTES {
            let reason = format!("{} has {} bytes, and at most {MAX_PARSED_BYTES} are supported", file.path.display(), file.stamp.size);
            return Err(Refusal::unsupported(WHAT, reason));
        }
    }

    let mut digest = Sha256::new();
    digest.update(DOMAIN);
    let mut manifest = Vec::new();
    let mut layer_map = None;
    let mut declarations = BTreeMap::new();
    let mut found = None;
    let mut buffer = [0; 32 * 1024];
    for file in &files {
        let capture = match file.relative.as_str() {
            MANIFEST => Some(&mut manifest),
            LAYERS => Some(layer_map.insert(Vec::new())),
            other => selected.iter().find(|name| **name == other).map(|name| declarations.entry(*name).or_default()),
        };
        if single == Some(file.relative.as_str()) && capture.is_none() {
            let mut own = Sha256::new();
            hash_file(file, &mut digest, &mut buffer, Some(Keep::Digest(&mut own)))?;
            found = Some((file.path.clone(), lower_hex(own.finalize())));
        } else {
            hash_file(file, &mut digest, &mut buffer, capture.map(Keep::Contents))?;
        }
    }
    if manifest != selecting {
        return Err(Refusal::conflict(WHAT, format!("{} changed while reading", manifest_file.path.display())));
    }
    check_package_snapshot(dir, &files)?;
    let sha256 = lower_hex(digest.finalize());
    let members = files.into_iter().map(|file| file.relative).collect();
    Ok((HashedPackage { manifest, layer_map, declarations, members, sha256 }, found))
}

/// Two lowercase hexadecimal digits for each byte.
pub(super) fn lower_hex(bytes: impl IntoIterator<Item = u8>) -> String {
    bytes.into_iter().map(|byte| format!("{byte:02x}")).collect()
}

/// Contents of a listed file, with the same checks for a concurrent change as when it is hashed.
fn read_file(file: &PackageFile) -> Result<Vec<u8>> {
    let mut contents = Vec::new();
    hash_file(file, &mut Sha256::new(), &mut [0; 8 * 1024], Some(Keep::Contents(&mut contents)))?;
    Ok(contents)
}

fn package_files(dir: &Path) -> Result<Vec<PackageFile>> {
    let mut files = Vec::new();
    let mut directories = vec![(dir.to_path_buf(), String::new())];
    while let Some((directory, prefix)) = directories.pop() {
        // Follow aliases only on the path the caller supplied as the package root.
        if !prefix.is_empty() {
            let kind = fs::symlink_metadata(&directory).map_err(|error| io_error(&directory, error))?.file_type();
            check_entry(&directory, kind)?;
            if !kind.is_dir() {
                return Err(Refusal::conflict(WHAT, format!("{} is no longer a directory", directory.display())));
            }
        }
        for entry in fs::read_dir(&directory).map_err(|error| io_error(&directory, error))? {
            let entry = entry.map_err(|error| io_error(&directory, error))?;
            let path = entry.path();
            let filename = entry.file_name();
            let name = filename.to_str().ok_or_else(|| Refusal::unsupported(WHAT, format!("package entry {path:?} does not have a UTF-8 name")))?;
            let relative = if prefix.is_empty() { name.to_owned() } else { format!("{prefix}/{name}") };
            let metadata = fs::symlink_metadata(&path).map_err(|error| io_error(&path, error))?;
            let kind = metadata.file_type();
            check_entry(&path, kind)?;
            if kind.is_dir() {
                if matches!(relative.as_str(), MANIFEST | LAYERS) {
                    return Err(Refusal::invalid(WHAT, format!("{} must be a regular file", path.display())));
                }
                directories.push((path, relative));
            } else {
                files.push(PackageFile { relative, path, stamp: FileStamp::new(&metadata) });
            }
        }
    }
    files.sort_unstable_by(|left, right| left.relative.cmp(&right.relative));
    Ok(files)
}

fn check_package_snapshot(dir: &Path, expected: &[PackageFile]) -> Result<()> {
    let current = package_files(dir)?;
    if !expected.iter().map(|file| &file.relative).eq(current.iter().map(|file| &file.relative)) {
        return Err(Refusal::conflict(WHAT, format!("package members in {} changed while reading", dir.display())));
    }
    for (before, after) in expected.iter().zip(current) {
        before.stamp.check(&before.path, &after.stamp)?;
    }
    Ok(())
}

fn check_entry(path: &Path, kind: FileType) -> Result<()> {
    if kind.is_symlink() {
        return Err(Refusal::unsupported(WHAT, format!("package entry {} is a symbolic link", path.display())));
    }
    if !kind.is_file() && !kind.is_dir() {
        return Err(Refusal::unsupported(WHAT, format!("package entry {} is not a regular file or directory", path.display())));
    }
    Ok(())
}

fn hash_file(file: &PackageFile, digest: &mut Sha256, buffer: &mut [u8], keep: Option<Keep>) -> Result<()> {
    let path = &file.path;
    file.check_path()?;
    let mut input = File::open(path).map_err(|error| io_error(path, error))?;
    let opened = input.metadata().map_err(|error| io_error(path, error))?;
    file.check_metadata(&opened)?;
    let size = file.stamp.size;
    let path_length = u64::try_from(file.relative.len()).map_err(|_| Refusal::overflow(WHAT))?;
    digest.update(path_length.to_be_bytes());
    digest.update(file.relative.as_bytes());
    digest.update(size.to_be_bytes());
    hash_contents(&mut input, path, size, digest, buffer, keep)?;
    let finished = input.metadata().map_err(|error| io_error(path, error))?;
    file.check_metadata(&finished)?;
    file.check_path()
}

fn hash_contents(input: &mut impl Read, path: &Path, size: u64, digest: &mut Sha256, buffer: &mut [u8], mut keep: Option<Keep>) -> Result<()> {
    let mut received = 0_u64;
    loop {
        let count = match input.read(buffer) {
            Ok(0) => break,
            Ok(count) => count,
            Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
            Err(error) => return Err(io_error(path, error)),
        };
        let length = u64::try_from(count).map_err(|_| Refusal::overflow(WHAT))?;
        received = received.checked_add(length).ok_or(Refusal::overflow(WHAT))?;
        if received > size {
            return check_length(path, size, received);
        }
        let bytes = &buffer[..count];
        digest.update(bytes);
        match &mut keep {
            Some(Keep::Contents(contents)) => {
                contents.try_reserve(bytes.len()).map_err(|error| io_error(path, error))?;
                contents.extend_from_slice(bytes);
            }
            Some(Keep::Digest(own)) => own.update(bytes),
            None => {}
        }
    }
    check_length(path, size, received)
}

fn check_length(path: &Path, expected: u64, actual: u64) -> Result<()> {
    if actual != expected {
        return Err(Refusal::conflict(WHAT, format!("{} changed length while reading (expected {expected} bytes, found {actual})", path.display())));
    }
    Ok(())
}

fn io_error(path: &Path, error: impl std::fmt::Display) -> Refusal {
    Refusal::io(WHAT, format!("{}: {error}", path.display()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::time::Duration;

    type TestResult = std::result::Result<(), Box<dyn std::error::Error>>;

    struct Scratch(PathBuf);

    impl Scratch {
        fn new() -> io::Result<Self> {
            static NEXT: AtomicUsize = AtomicUsize::new(0);
            loop {
                let n = NEXT.fetch_add(1, Ordering::Relaxed);
                let path = std::env::temp_dir().join(format!("sc-pdk-fp-{}-{n}", std::process::id()));
                match fs::create_dir(&path) {
                    Ok(()) => return Ok(Self(path)),
                    Err(error) if error.kind() == io::ErrorKind::AlreadyExists => continue,
                    Err(error) => return Err(error),
                }
            }
        }
    }

    impl Drop for Scratch {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn set_modified(path: &Path, seconds: u64) -> io::Result<()> {
        let modified = SystemTime::UNIX_EPOCH + Duration::from_secs(seconds);
        File::options().write(true).open(path)?.set_times(fs::FileTimes::new().set_modified(modified))
    }

    #[test]
    fn digests_are_written_as_two_lowercase_digits_per_byte() {
        // The SHA-256 example for the message "abc" in FIPS 180-2, appendix B.1. It has bytes below 16.
        assert_eq!(lower_hex(Sha256::digest(b"abc")), "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad");
        assert_eq!(lower_hex([0x00, 0x0f, 0xa0, 0xff]), "000fa0ff");
    }

    #[test]
    fn frames_sorted_paths_and_file_bytes() -> TestResult {
        let first = Scratch::new()?;
        let second = Scratch::new()?;
        let files: [(&str, &[u8]); 4] =
            [(MANIFEST, b"name = \"demo\"\n"), (LAYERS, b"layers = []\n"), ("models/a.spice", b"Rtest a b 1k\n"), ("README", b"metadata\n")];
        for root in [&first.0, &second.0] {
            fs::create_dir(root.join("models"))?;
        }
        fs::create_dir(second.0.join("empty"))?;
        for (name, data) in files {
            fs::write(first.0.join(name), data)?;
        }
        for (name, data) in files.into_iter().rev() {
            fs::write(second.0.join(name), data)?;
        }

        let a = read_package(&first.0)?;
        let b = read_package(&second.0)?;
        assert_eq!(a.manifest, files[0].1);
        assert_eq!(a.layer_map.as_deref(), Some(files[1].1));
        assert_eq!(a.sha256, "4b0d3e40ce49ead113cb32fa2cd78daabdb5d055c977e21ccd4870bf2057549c");
        assert_eq!(a.sha256, b.sha256);
        fs::write(second.0.join("models/a.spice"), b"Rtest a b 2k\n")?;
        assert_ne!(a.sha256, read_package(&second.0)?.sha256);
        Ok(())
    }

    #[test]
    fn captures_only_selected_declarations_without_changing_the_digest() -> TestResult {
        let root = Scratch::new()?;
        let manifest = b"declarations\n";
        let layers = b"layers = []\n";
        let rules = b"opaque rules\n";
        let vias = b"opaque vias\n";
        let files: [(&'static str, &[u8]); 4] = [(MANIFEST, manifest), (LAYERS, layers), (RULES, rules), (VIAS, vias)];
        for (name, contents) in files.into_iter().rev() {
            fs::write(root.0.join(name), contents)?;
        }
        let checked = read_package(&root.0)?;
        assert!(checked.declarations.is_empty());
        assert_eq!(checked.layer_map.as_deref(), Some(layers.as_slice()));
        assert_eq!(checked.sha256, "b337804734a5568f113dd983c47b25ceb1416496bc59ebcffdff5a069454c735");

        for selected in [vec![RULES], vec![VIAS], vec![VIAS, RULES]] {
            let loaded = read_package_with_declarations(&root.0, |bytes| {
                assert_eq!(bytes, manifest);
                Ok(selected.clone())
            })?;
            assert_eq!(
                loaded.declarations,
                files.into_iter().filter(|(name, _)| selected.contains(name)).map(|(name, bytes)| (name, bytes.to_vec())).collect()
            );
            assert_eq!(loaded.layer_map, checked.layer_map);
            assert_eq!(loaded.sha256, checked.sha256);
        }
        Ok(())
    }

    #[test]
    fn captures_declarations_that_sort_before_the_manifest() -> TestResult {
        let root = Scratch::new()?;
        fs::create_dir(root.0.join("nested"))?;
        for (name, contents) in [(MANIFEST, "manifest"), (CORNERS, "corners"), (DEVICES, "devices"), ("nested/devices.toml", "other")] {
            fs::write(root.0.join(name), contents)?;
        }
        let checked = read_package(&root.0)?;
        assert_eq!(checked.members, [CORNERS, DEVICES, "nested/devices.toml", MANIFEST]);
        let loaded = read_package_with_declarations(&root.0, |_| Ok(vec![CORNERS, DEVICES, RULES]))?;
        assert_eq!(loaded.declarations, BTreeMap::from([(CORNERS, b"corners".to_vec()), (DEVICES, b"devices".to_vec())]));
        assert_eq!(loaded.sha256, checked.sha256);
        Ok(())
    }

    #[test]
    fn refuses_a_manifest_rewritten_after_it_chose_the_declarations() -> TestResult {
        let root = Scratch::new()?;
        let manifest = root.0.join(MANIFEST);
        fs::write(&manifest, b"old\n")?;
        set_modified(&manifest, 1_000_000_000)?;
        let result = read_package_with_declarations(&root.0, |bytes| {
            assert_eq!(bytes, b"old\n");
            // The same length and modification time, which is all that Windows reports.
            fs::write(&manifest, b"new\n").and_then(|()| set_modified(&manifest, 1_000_000_000)).map_err(|error| io_error(&manifest, error))?;
            Ok(Vec::new())
        });
        assert!(matches!(result, Err(Refusal::Conflict { reason, .. }) if reason.contains(MANIFEST)));
        Ok(())
    }

    #[test]
    fn a_manifest_edited_after_the_listing_is_a_conflict() -> TestResult {
        let root = Scratch::new()?;
        let manifest = root.0.join(MANIFEST);
        fs::write(&manifest, b"schema = 1\n")?;
        let listed = package_files(&root.0)?;
        assert_eq!(read_file(&listed[0])?, b"schema = 1\n");
        // An editor that is still saving leaves part of the text, which would read as a broken manifest.
        fs::write(&manifest, b"sch")?;
        assert!(matches!(read_file(&listed[0]), Err(Refusal::Conflict { reason, .. }) if reason.contains(MANIFEST)));
        Ok(())
    }

    #[test]
    fn long_files_that_are_new_in_the_format_are_refused_unless_they_are_only_hashed() -> TestResult {
        const LIMIT: u64 = 1024 * 1024;
        for name in [DEVICES, CORNERS, PARASITICS, RULES] {
            let root = Scratch::new()?;
            fs::write(root.0.join(MANIFEST), b"manifest")?;
            let file = File::create(root.0.join(name))?;
            file.set_len(LIMIT)?;
            assert_eq!(read_package_with_declarations(&root.0, |_| Ok(vec![name]))?.declarations[name].len(), 1024 * 1024);
            file.set_len(LIMIT + 1)?;
            drop(file);
            let loaded = read_package_with_declarations(&root.0, |_| Ok(vec![name]));
            if name == RULES {
                // Packages could have long rule files before this limit.
                assert!(loaded.is_ok());
            } else {
                let refused = matches!(&loaded, Err(Refusal::Unsupported { reason, .. }) if [name, "1048577", "1048576"].iter().all(|part| reason.contains(part)));
                assert!(refused, "{name}: {:?}", loaded.err());
            }
            assert!(read_package(&root.0)?.declarations.is_empty());
        }
        Ok(())
    }

    #[test]
    fn manifest_is_required_and_the_layer_map_is_optional() -> TestResult {
        let root = Scratch::new()?;
        assert!(matches!(read_package(&root.0), Err(Refusal::Invalid { reason, .. }) if reason.contains(MANIFEST)));
        fs::write(root.0.join(MANIFEST), b"a manifest")?;
        assert!(read_package(&root.0)?.layer_map.is_none());
        fs::create_dir(root.0.join(LAYERS))?;
        assert!(matches!(read_package(&root.0), Err(Refusal::Invalid { reason, .. }) if reason.contains(LAYERS)));
        Ok(())
    }

    #[test]
    fn chunks_are_captured_and_length_changes_are_refused() -> TestResult {
        let bytes = b"abcdefghi";
        let file = Path::new(MANIFEST);
        let mut buffer = [0; 3];
        let mut digest = Sha256::new();
        let mut capture = Vec::new();
        hash_contents(&mut bytes.as_slice(), file, 9, &mut digest, &mut buffer, Some(Keep::Contents(&mut capture)))?;
        assert_eq!(capture, bytes);
        assert_eq!(digest.finalize(), Sha256::digest(bytes));

        for length in [7, 10] {
            let result = hash_contents(&mut bytes.as_slice(), file, length, &mut Sha256::new(), &mut buffer, None);
            assert!(matches!(result, Err(Refusal::Conflict { reason, .. }) if reason.contains("changed length")));
        }
        Ok(())
    }

    #[test]
    fn snapshot_rechecks_same_length_rewrites_after_a_file_was_hashed() -> TestResult {
        let root = Scratch::new()?;
        let earlier = root.0.join("a-model");
        let later = root.0.join("z-model");
        fs::write(root.0.join(MANIFEST), b"manifest")?;
        for path in [&earlier, &later] {
            fs::write(path, b"old\n")?;
            set_modified(path, 1_000_000_000)?;
        }
        let listed = package_files(&root.0)?;
        let mut digest = Sha256::new();
        let mut buffer = [0; 8];
        hash_file(&listed[0], &mut digest, &mut buffer, None)?;

        // This update order never puts the old first file beside the new last file.
        for path in [&earlier, &later] {
            fs::write(path, b"new\n")?;
            set_modified(path, 1_000_000_060)?;
        }
        let last = listed.last().ok_or("missing last package member")?;
        assert!(matches!(hash_file(last, &mut digest, &mut buffer, None), Err(Refusal::Conflict { reason, .. })
            if reason.contains("z-model") && reason.contains("timestamps")));
        assert!(matches!(check_package_snapshot(&root.0, &listed), Err(Refusal::Conflict { reason, .. })
            if reason.contains("a-model") && reason.contains("timestamps")));
        Ok(())
    }

    #[cfg(unix)]
    #[test]
    fn snapshot_refuses_a_remapped_path_with_the_same_size_and_mtime() -> TestResult {
        use std::os::unix::fs::MetadataExt;

        let root = Scratch::new()?;
        let other = Scratch::new()?;
        let member = root.0.join(MANIFEST);
        let replacement = other.0.join("replacement");
        fs::write(&member, b"old\n")?;
        fs::write(&replacement, b"new\n")?;
        set_modified(&member, 1_000_000_000)?;
        set_modified(&replacement, 1_000_000_000)?;
        let original = File::open(&member)?.metadata()?;
        let listed = package_files(&root.0)?;

        fs::rename(&member, other.0.join("retired"))?;
        fs::rename(&replacement, &member)?;
        let current = File::open(&member)?.metadata()?;
        assert_eq!(original.len(), current.len());
        assert_eq!(original.modified()?, current.modified()?);
        assert_ne!(original.ino(), current.ino());
        assert!(matches!(listed[0].check_metadata(&current), Err(Refusal::Conflict { reason, .. }) if reason.contains("identity")));
        assert!(matches!(check_package_snapshot(&root.0, &listed), Err(Refusal::Conflict { reason, .. }) if reason.contains("identity")));
        Ok(())
    }

    #[test]
    fn snapshot_refuses_added_and_removed_files() -> TestResult {
        let root = Scratch::new()?;
        let member = root.0.join("old-model");
        let extra = root.0.join("new-model");
        fs::write(root.0.join(MANIFEST), b"manifest")?;
        fs::write(&member, b"model")?;
        let listed = package_files(&root.0)?;

        fs::create_dir(root.0.join("empty"))?;
        check_package_snapshot(&root.0, &listed)?;
        fs::write(&extra, b"model")?;
        assert!(matches!(check_package_snapshot(&root.0, &listed), Err(Refusal::Conflict { reason, .. }) if reason.contains("package members")));
        fs::remove_file(&extra)?;
        fs::remove_file(&member)?;
        assert!(matches!(check_package_snapshot(&root.0, &listed), Err(Refusal::Conflict { reason, .. }) if reason.contains("package members")));
        Ok(())
    }

    #[cfg(unix)]
    #[test]
    fn allows_root_aliases_and_refuses_interior_links() -> TestResult {
        use std::os::unix::fs::symlink;

        let scratch = Scratch::new()?;
        let root = scratch.0.join("package");
        let alias = scratch.0.join("alias");
        fs::create_dir(&root)?;
        fs::write(root.join(MANIFEST), b"manifest")?;
        fs::create_dir(root.join("models"))?;
        symlink("package", &alias)?;
        assert_eq!(read_package(&root)?.sha256, read_package(&alias)?.sha256);

        let interior = root.join("interior");
        for destination in [MANIFEST, "models"] {
            symlink(destination, &interior)?;
            assert!(matches!(read_package(&root), Err(Refusal::Unsupported { reason, .. }) if reason.contains("symbolic link")));
            fs::remove_file(&interior)?;
        }
        Ok(())
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn refuses_socket_members() -> TestResult {
        use std::os::unix::net::UnixListener;

        let root = Scratch::new()?;
        fs::write(root.0.join(MANIFEST), b"manifest")?;
        let _socket = UnixListener::bind(root.0.join("socket"))?;
        assert!(matches!(read_package(&root.0), Err(Refusal::Unsupported { reason, .. }) if reason.contains("not a regular file or directory")));
        Ok(())
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn refuses_non_utf8_member_names() -> TestResult {
        use std::ffi::OsStr;
        use std::os::unix::ffi::OsStrExt;

        let root = Scratch::new()?;
        fs::write(root.0.join(MANIFEST), b"manifest")?;
        fs::write(root.0.join(OsStr::from_bytes(b"source-\xff")), [])?;
        assert!(matches!(read_package(&root.0), Err(Refusal::Unsupported { reason, .. }) if reason.contains("UTF-8")));
        Ok(())
    }
}
