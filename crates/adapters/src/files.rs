//! The files of a run: hashes, size limits and the working directory.

use std::fs::{self, File};
use std::io::{self, ErrorKind, Read, Write};
use std::path::{self, Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use sha2::{Digest, Sha256};

use crate::{Refusal, Result};

/// The file in the working directory that holds the tool's output.
pub(crate) const LOG: &str = "tool.log";

/// A file and what it held when the run used it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileRecord {
    /// An absolute path.
    pub path: PathBuf,
    /// The SHA-256 of the content, in lower-case hexadecimal.
    pub sha256: String,
}

fn io_error(what: &'static str, path: &Path, error: io::Error) -> Refusal {
    Refusal::io(what, format!("{}: {error}", path.display()))
}

pub(crate) fn sha256(bytes: &[u8]) -> String {
    lower_hex(Sha256::digest(bytes))
}

/// Two lowercase hexadecimal digits for each byte.
fn lower_hex(bytes: impl IntoIterator<Item = u8>) -> String {
    bytes.into_iter().map(|byte| format!("{byte:02x}")).collect()
}

/// The absolute form of a path. It must be Unicode text, because the record of a run is, and because
/// a tool would otherwise be given another name than the one on the disk.
pub(crate) fn absolute(what: &'static str, path: &Path) -> Result<(PathBuf, String)> {
    let path = path::absolute(path).map_err(|error| io_error(what, path, error))?;
    match path.to_str() {
        Some(text) => {
            let text = text.to_owned();
            Ok((path, text))
        }
        None => Err(Refusal::unsupported(what, format!("the path {path:?} is not Unicode text"))),
    }
}

fn open(what: &'static str, path: &Path) -> Result<File> {
    // Opening a named pipe would wait for its other end.
    let metadata = path.metadata().map_err(|error| io_error(what, path, error))?;
    if !metadata.is_file() {
        return Err(Refusal::invalid(what, format!("{} is not a regular file", path.display())));
    }
    File::open(path).map_err(|error| io_error(what, path, error))
}

/// Hash a file of any size.
pub(crate) fn hash(what: &'static str, path: &Path) -> Result<FileRecord> {
    let (path, _) = absolute(what, path)?;
    let mut file = open(what, &path)?;
    let mut digest = Sha256::new();
    let mut buffer = vec![0; 64 * 1024];
    loop {
        match file.read(&mut buffer) {
            Ok(0) => break,
            Ok(count) => digest.update(&buffer[..count]),
            Err(error) if error.kind() == ErrorKind::Interrupted => {}
            Err(error) => return Err(io_error(what, &path, error)),
        }
    }
    Ok(FileRecord { path, sha256: lower_hex(digest.finalize()) })
}

/// Read an input of a run that is at most `limit` bytes long, and record what was read.
pub fn read_input(path: &Path, limit: u64) -> Result<(Vec<u8>, FileRecord)> {
    const WHAT: &str = "adapters::read_input";
    let (path, _) = absolute(WHAT, path)?;
    let bytes = read(WHAT, &path, limit)?;
    let sha256 = sha256(&bytes);
    Ok((bytes, FileRecord { path, sha256 }))
}

/// Read a file of at most `limit` bytes.
pub(crate) fn read(what: &'static str, path: &Path, limit: u64) -> Result<Vec<u8>> {
    let file = open(what, path)?;
    let too_large = || Refusal::unsupported(what, format!("{} has more than the {limit} bytes that are read", path.display()));
    let size = file.metadata().map_err(|error| io_error(what, path, error))?.len();
    if size > limit {
        return Err(too_large());
    }
    let mut bytes = Vec::new();
    // One byte more than allowed tells a full file from one that has grown too large since.
    let room = usize::try_from(size.saturating_add(1)).unwrap_or(usize::MAX);
    let reserved = bytes.try_reserve_exact(room).map_err(io::Error::from);
    let read = reserved.and_then(|()| file.take(limit.saturating_add(1)).read_to_end(&mut bytes));
    read.map_err(|error| io_error(what, path, error))?;
    if bytes.len() as u64 > limit {
        return Err(too_large());
    }
    Ok(bytes)
}

/// A directory that holds the files of one run and nothing else, so that a file found in it after
/// the run came from the run.
pub(crate) struct Workdir {
    pub(crate) path: PathBuf,
    pub(crate) text: String,
    log: File,
}

impl Workdir {
    /// Create the directory, or take over an empty one. Creating the log claims it: of two runs that
    /// are given the same empty directory, one is refused.
    pub(crate) fn claim(what: &'static str, path: &Path) -> Result<Self> {
        let (path, text) = absolute(what, path)?;
        let occupied = || {
            Refusal::invalid(
                what,
                format!("{} is not empty; a run needs a new or empty directory, so that nothing old is overwritten or read", path.display()),
            )
        };
        match fs::create_dir(&path) {
            Ok(()) => {}
            Err(error) if error.kind() == ErrorKind::AlreadyExists => {
                if fs::read_dir(&path).map_err(|error| io_error(what, &path, error))?.next().is_some() {
                    return Err(occupied());
                }
            }
            Err(error) => return Err(io_error(what, &path, error)),
        }
        let log = match File::options().write(true).create_new(true).open(path.join(LOG)) {
            Ok(log) => log,
            Err(error) if error.kind() == ErrorKind::AlreadyExists => return Err(occupied()),
            Err(error) => return Err(io_error(what, &path.join(LOG), error)),
        };
        Ok(Self { path, text, log })
    }

    /// Write an input of the run.
    pub(crate) fn write(&self, what: &'static str, name: &str, bytes: &[u8]) -> Result<FileRecord> {
        let path = self.path.join(name);
        let written = File::options().write(true).create_new(true).open(&path).and_then(|mut file| file.write_all(bytes));
        written.map_err(|error| io_error(what, &path, error))?;
        Ok(FileRecord { path, sha256: sha256(bytes) })
    }

    /// Keep the tool's output for a person to read, and return where.
    pub(crate) fn write_log(&mut self, what: &'static str, text: &str) -> Result<PathBuf> {
        let path = self.path.join(LOG);
        self.log.write_all(text.as_bytes()).map_err(|error| io_error(what, &path, error))?;
        Ok(path)
    }
}

/// An empty directory for a program that needs none of its own. It is removed at the end.
pub(crate) struct Scratch(pub(crate) PathBuf);

impl Scratch {
    pub(crate) fn new(what: &'static str) -> Result<Self> {
        // No number is used twice, so the path of a removed directory never turns into that of another.
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let parent = std::env::temp_dir();
        for _ in 0..10_000 {
            let number = NEXT.fetch_add(1, Ordering::Relaxed);
            let path = parent.join(format!("siliconcraft-{}-{number}", std::process::id()));
            match create_private(&path) {
                Ok(()) => return Ok(Self(path)),
                Err(error) if error.kind() == ErrorKind::AlreadyExists => {}
                Err(error) => return Err(io_error(what, &path, error)),
            }
        }
        Err(Refusal::io(what, format!("{} has too many siliconcraft directories", parent.display())))
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        remove_dir(&self.0);
    }
}

/// Create a directory that only its owner can read, where the system can say so. The temporary directory of
/// a Unix system is shared by all of its users. That of Windows belongs to one.
fn create_private(path: &Path) -> io::Result<()> {
    #[allow(unused_mut)] // Only changed on Unix.
    let mut builder = fs::DirBuilder::new();
    #[cfg(unix)]
    std::os::unix::fs::DirBuilderExt::mode(&mut builder, 0o700);
    builder.create(path)
}

/// A new, empty directory in the temporary directory of the system, for a run whose files are of no use once
/// its result is there. It is removed with all it holds when this value is dropped, unless
/// [`keep`](Self::keep) is called. On Unix only its owner can read it.
pub struct TemporaryFolder(Scratch);

impl TemporaryFolder {
    pub fn new() -> Result<Self> {
        Scratch::new("adapters::TemporaryFolder::new").map(Self)
    }

    pub fn path(&self) -> &Path {
        &self.0.0
    }

    /// Leave the directory where it is, such as after a failed run whose log is in it, and return its path.
    pub fn keep(self) -> PathBuf {
        let path = self.0.0.clone();
        std::mem::forget(self);
        path
    }
}

/// Remove a directory of ours with all it holds. Windows refuses that while another program, such as a
/// virus scanner, has one of the files open, which mostly lasts for some milliseconds. So there it is tried
/// again for up to about a second. What cannot be removed is left behind.
fn remove_dir(path: &Path) {
    let mut wait = Duration::from_millis(2);
    while let Err(error) = fs::remove_dir_all(path) {
        // Access denied, sharing violation, lock violation and directory not empty.
        let may_pass = cfg!(windows) && matches!(error.raw_os_error(), Some(5 | 32 | 33 | 145));
        if !may_pass || wait > Duration::from_millis(512) {
            return;
        }
        std::thread::sleep(wait);
        wait *= 2;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const WHAT: &str = "adapters::test";

    #[test]
    fn hashes_and_reads_within_the_limit() -> Result<()> {
        let scratch = Scratch::new(WHAT)?;
        let path = scratch.0.join("ä b.txt");
        fs::write(&path, b"abc").expect("a file");
        // The SHA-256 of "abc" from FIPS 180-4.
        let expected = "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad";
        assert_eq!(hash(WHAT, &path)?, FileRecord { path: path.clone(), sha256: expected.to_owned() });
        assert_eq!(sha256(b"abc"), expected);
        assert_eq!(read(WHAT, &path, 3)?, b"abc");
        assert_eq!(read_input(&path, 3)?, (b"abc".to_vec(), hash(WHAT, &path)?));
        assert!(read_input(&path, 2).is_err());
        assert!(matches!(read(WHAT, &path, 2), Err(Refusal::Unsupported { reason, .. }) if reason.contains("more than the 2 bytes")));
        // The buffer for a large file does not double as it is read.
        assert!(read(WHAT, &path, u64::MAX)?.capacity() <= 8);
        for refused in [hash(WHAT, &scratch.0).err(), read(WHAT, &scratch.0, 9).err()] {
            assert!(matches!(refused, Some(Refusal::Invalid { reason, .. }) if reason.contains("not a regular file")));
        }
        assert!(matches!(hash(WHAT, &scratch.0.join("none")), Err(Refusal::Io { .. })));
        Ok(())
    }

    #[test]
    fn a_working_directory_is_new_or_empty_and_claimed_once() -> Result<()> {
        let scratch = Scratch::new(WHAT)?;
        let path = scratch.0.join("run 1");
        let mut workdir = Workdir::claim(WHAT, &path)?;
        workdir.write(WHAT, "a.txt", b"mine")?;
        assert!(matches!(workdir.write(WHAT, "a.txt", b"other"), Err(Refusal::Io { .. })), "no file is overwritten");
        assert_eq!(fs::read(workdir.write_log(WHAT, "said")?).expect("the log"), b"said");
        assert!(matches!(Workdir::claim(WHAT, &path), Err(Refusal::Invalid { reason, .. }) if reason.contains("not empty")));
        assert_eq!(fs::read(path.join("a.txt")).expect("the file"), b"mine");

        let empty = scratch.0.join("run 2");
        fs::create_dir(&empty).expect("a directory");
        Workdir::claim(WHAT, &empty)?;
        assert!(matches!(Workdir::claim(WHAT, &scratch.0.join("no/parent")), Err(Refusal::Io { .. })));
        assert!(matches!(Workdir::claim(WHAT, &path.join("a.txt")), Err(Refusal::Io { .. })), "a file is not a directory");
        Ok(())
    }

    #[test]
    fn a_scratch_directory_is_removed() -> Result<()> {
        let scratch = Scratch::new(WHAT)?;
        let path = scratch.0.clone();
        fs::write(path.join("left"), b"").expect("a file");
        drop(scratch);
        assert!(!path.exists());
        assert_ne!(Scratch::new(WHAT)?.0, path, "another directory could be taken for the removed one");
        Ok(())
    }

    #[test]
    fn a_temporary_folder_is_removed_unless_it_is_kept() -> Result<()> {
        let folder = TemporaryFolder::new()?;
        let path = folder.path().to_path_buf();
        let mut run = Workdir::claim(WHAT, &path)?;
        run.write_log(WHAT, "said")?;
        #[cfg(unix)]
        assert_eq!(std::os::unix::fs::PermissionsExt::mode(&fs::metadata(&path).expect("the folder").permissions()) & 0o777, 0o700);
        drop(run);
        assert_eq!(folder.keep(), path);
        assert_eq!(fs::read(path.join(LOG)).expect("the log"), b"said");
        drop(TemporaryFolder(Scratch(path.clone())));
        assert!(!path.exists());
        Ok(())
    }

    #[cfg(windows)]
    #[test]
    fn a_scratch_directory_is_removed_once_another_program_lets_go() -> Result<()> {
        use std::os::windows::fs::OpenOptionsExt;

        let scratch = Scratch::new(WHAT)?;
        let path = scratch.0.clone();
        // Open without sharing, as some scanners do: the file can be neither read nor removed meanwhile.
        let held = fs::OpenOptions::new().write(true).create_new(true).share_mode(0).open(path.join("held")).expect("a file");
        assert!(fs::remove_dir_all(&path).is_err(), "the open file is in the way");
        let holder = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(60));
            drop(held);
        });
        drop(scratch);
        assert!(!path.exists());
        holder.join().expect("the thread");
        Ok(())
    }
}
