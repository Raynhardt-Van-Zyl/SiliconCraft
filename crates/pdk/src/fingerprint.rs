//! Content fingerprints for installed PDK packages.
//!
//! The SHA-256 input starts with a versioned domain and then takes each regular file in
//! lexical UTF-8 relative path order. Each entry contains a big-endian u64 path byte count,
//! the slash-separated path, a big-endian u64 content byte count, and the content. Directory
//! entries and filesystem metadata are outside the fingerprint.

use std::fs::{self, File, FileType};
use std::io::{self, Read};
use std::path::{Path, PathBuf};

use sha2::{Digest, Sha256};

use crate::{Refusal, Result};

const WHAT: &str = "pdk::read_package";
const DOMAIN: &[u8] = b"SiliconCraft PDK package v1\0";
const MANIFEST: &str = "pdk.toml";
const LAYERS: &str = "layers.toml";

pub(super) struct HashedPackage {
    pub(super) manifest: Vec<u8>,
    pub(super) layer_map: Option<Vec<u8>>,
    pub(super) sha256: String,
}

struct PackageFile {
    relative: String,
    path: PathBuf,
}

/// Hash a package and capture the root metadata files from the bytes fed into the digest.
pub(super) fn read_package(dir: &Path) -> Result<HashedPackage> {
    let files = package_files(dir)?;
    if !files.iter().any(|file| file.relative == MANIFEST) {
        return Err(Refusal::invalid(WHAT, format!("{} has no {MANIFEST}", dir.display())));
    }

    let mut digest = Sha256::new();
    digest.update(DOMAIN);
    let mut manifest = Vec::new();
    let mut layer_map = None;
    let mut buffer = [0; 32 * 1024];
    for file in files {
        let capture = match file.relative.as_str() {
            MANIFEST => Some(&mut manifest),
            LAYERS => Some(layer_map.insert(Vec::new())),
            _ => None,
        };
        hash_file(&file, &mut digest, &mut buffer, capture)?;
    }
    let sha256 = format!("{:x}", digest.finalize());
    Ok(HashedPackage { manifest, layer_map, sha256 })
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
            let kind = entry.file_type().map_err(|error| io_error(&path, error))?;
            check_entry(&path, kind)?;
            if kind.is_dir() {
                if matches!(relative.as_str(), MANIFEST | LAYERS) {
                    return Err(Refusal::invalid(WHAT, format!("{} must be a regular file", path.display())));
                }
                directories.push((path, relative));
            } else {
                files.push(PackageFile { relative, path });
            }
        }
    }
    files.sort_unstable_by(|left, right| left.relative.cmp(&right.relative));
    Ok(files)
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

fn hash_file(file: &PackageFile, digest: &mut Sha256, buffer: &mut [u8], capture: Option<&mut Vec<u8>>) -> Result<()> {
    let path = &file.path;
    let listed = fs::symlink_metadata(path).map_err(|error| io_error(path, error))?;
    check_entry(path, listed.file_type())?;
    if !listed.is_file() {
        return Err(Refusal::conflict(WHAT, format!("{} is no longer a regular file", path.display())));
    }
    let mut input = File::open(path).map_err(|error| io_error(path, error))?;
    let opened = input.metadata().map_err(|error| io_error(path, error))?;
    if !opened.is_file() {
        return Err(Refusal::conflict(WHAT, format!("{} is no longer a regular file", path.display())));
    }
    let size = listed.len();
    check_length(path, size, opened.len())?;
    let path_length = u64::try_from(file.relative.len()).map_err(|_| Refusal::overflow(WHAT))?;
    digest.update(path_length.to_be_bytes());
    digest.update(file.relative.as_bytes());
    digest.update(size.to_be_bytes());
    hash_contents(&mut input, path, size, digest, buffer, capture)?;
    let finished = input.metadata().map_err(|error| io_error(path, error))?;
    check_length(path, size, finished.len())?;
    let current = fs::symlink_metadata(path).map_err(|error| io_error(path, error))?;
    check_entry(path, current.file_type())?;
    if !current.is_file() {
        return Err(Refusal::conflict(WHAT, format!("{} is no longer a regular file", path.display())));
    }
    check_length(path, size, current.len())
}

fn hash_contents(
    input: &mut impl Read,
    path: &Path,
    size: u64,
    digest: &mut Sha256,
    buffer: &mut [u8],
    mut capture: Option<&mut Vec<u8>>,
) -> Result<()> {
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
        if let Some(contents) = capture.as_mut() {
            contents.try_reserve(bytes.len()).map_err(|error| io_error(path, error))?;
            contents.extend_from_slice(bytes);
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
        hash_contents(&mut bytes.as_slice(), file, 9, &mut digest, &mut buffer, Some(&mut capture))?;
        assert_eq!(capture, bytes);
        assert_eq!(digest.finalize(), Sha256::digest(bytes));

        for length in [7, 10] {
            let result = hash_contents(&mut bytes.as_slice(), file, length, &mut Sha256::new(), &mut buffer, None);
            assert!(matches!(result, Err(Refusal::Conflict { reason, .. }) if reason.contains("changed length")));
        }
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
