//! The file operations that the crash safety of a save rests on.
//!
//! What a power loss leaves behind depends on which of them were flushed: the contents of a file last from
//! [`flush`] on, and a new, renamed or removed name lasts from [`sync_folder`] on. Tests record the
//! operations and lose power between any two of them (`tests/power.rs`).

use std::fs::{self, File, OpenOptions};
use std::io;
use std::path::Path;

/// Create a file that must not exist yet, to write it.
pub(crate) fn create_file(path: &Path) -> io::Result<File> {
    let file = OpenOptions::new().write(true).create_new(true).open(path)?;
    #[cfg(test)]
    record::note(|| record::Operation::CreateFile(path.into()));
    Ok(file)
}

/// Make the contents of a file durable.
pub(crate) fn flush(file: &File, path: &Path) -> io::Result<()> {
    file.sync_all()?;
    #[cfg(test)]
    record::note(|| record::Operation::Flush(path.into(), fs::read(path).unwrap_or_default()));
    #[cfg(not(test))]
    let _ = path;
    Ok(())
}

pub(crate) fn create_folder(path: &Path) -> io::Result<()> {
    fs::create_dir(path)?;
    #[cfg(test)]
    record::note(|| record::Operation::CreateFolder(path.into()));
    Ok(())
}

/// Give a file or folder another name, replacing a file that has it.
pub(crate) fn rename(from: &Path, to: &Path) -> io::Result<()> {
    fs::rename(from, to)?;
    #[cfg(test)]
    record::note(|| record::Operation::Rename(from.into(), to.into()));
    Ok(())
}

pub(crate) fn remove_file(path: &Path) -> io::Result<()> {
    fs::remove_file(path)?;
    #[cfg(test)]
    record::note(|| record::Operation::Remove(path.into()));
    Ok(())
}

/// Remove a folder with everything in it.
pub(crate) fn remove_folder(path: &Path) -> io::Result<()> {
    #[cfg(test)]
    record::note_contents(path);
    fs::remove_dir_all(path)?;
    #[cfg(test)]
    record::note(|| record::Operation::Remove(path.into()));
    Ok(())
}

/// Make the names in a folder durable, where the platform allows it: Windows has no such call.
pub(crate) fn sync_folder(path: &Path) -> io::Result<()> {
    #[cfg(unix)]
    File::open(path)?.sync_all()?;
    #[cfg(test)]
    record::note(|| record::Operation::SyncFolder(path.into()));
    #[cfg(not(any(unix, test)))]
    let _ = path;
    Ok(())
}

/// Records the operations of the calling thread for tests.
#[cfg(test)]
pub(crate) mod record {
    use std::cell::RefCell;
    use std::fs;
    use std::path::{Path, PathBuf};

    #[derive(Debug, Clone, PartialEq, Eq)]
    pub(crate) enum Operation {
        CreateFile(PathBuf),
        Flush(PathBuf, Vec<u8>),
        CreateFolder(PathBuf),
        Rename(PathBuf, PathBuf),
        Remove(PathBuf),
        SyncFolder(PathBuf),
    }

    thread_local! {
        static OPERATIONS: RefCell<Option<Vec<Operation>>> = const { RefCell::new(None) };
    }

    pub(super) fn note(operation: impl FnOnce() -> Operation) {
        OPERATIONS.with_borrow_mut(|operations| {
            if let Some(operations) = operations {
                operations.push(operation());
            }
        });
    }

    /// A folder is removed one name after another.
    pub(super) fn note_contents(folder: &Path) {
        for entry in fs::read_dir(folder).into_iter().flatten().flatten() {
            if entry.path().is_dir() {
                note_contents(&entry.path());
            }
            note(|| Operation::Remove(entry.path()));
        }
    }

    /// Run `work` and return what it did, in order.
    pub(crate) fn operations(work: impl FnOnce()) -> Vec<Operation> {
        OPERATIONS.set(Some(Vec::new()));
        work();
        OPERATIONS.take().unwrap_or_default()
    }
}
