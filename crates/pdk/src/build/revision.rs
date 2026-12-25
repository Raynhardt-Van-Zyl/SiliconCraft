//! Which commit of a PDK a folder holds, from its `.git` folder or from the caller.

use std::fs::{self, File};
use std::io::{ErrorKind, Read};
use std::path::Path;

use super::{RevisionSource, WHAT};
use crate::{Refusal, Result};

/// Longest file of `.git` that is read, in bytes. The list of packed references is the only long one.
const MAX_BYTES: u64 = 4 * 1024 * 1024;

/// The commit that `.git` in the source says, or else the stated one. They may not differ.
///
/// `.git` says what was checked out. Files that were changed since do not show there.
pub(super) fn find(source: &Path, stated: Option<&str>) -> Result<(String, RevisionSource)> {
    if let Some(stated) = stated
        && !is_commit(stated)
    {
        return Err(Refusal::invalid(WHAT, format!("the revision {stated:?} is not a commit of 40 hexadecimal digits in lower case")));
    }
    match (checked_out(source), stated) {
        (Ok(found), Some(stated)) if found != stated => {
            Err(Refusal::conflict(WHAT, format!("{} is at revision {found}, not at {stated}", source.display())))
        }
        (Ok(found), _) => Ok((found, RevisionSource::Git)),
        (Err(_), Some(stated)) => Ok((stated.to_owned(), RevisionSource::Stated)),
        (Err(reason), None) => Err(Refusal::invalid(
            WHAT,
            format!("{} does not say its revision: {reason}. State the commit that you downloaded with --revision <commit>", source.display()),
        )),
    }
}

fn is_commit(text: &str) -> bool {
    text.len() == 40 && text.bytes().all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f'))
}

/// The commit in `.git/HEAD`, or the reason why it is not known.
fn checked_out(source: &Path) -> std::result::Result<String, String> {
    let git = source.join(".git");
    match fs::symlink_metadata(&git) {
        Ok(metadata) if metadata.is_dir() => {}
        Ok(_) => return Err("its .git is a file, as in a linked worktree or a submodule".to_owned()),
        Err(error) if error.kind() == ErrorKind::NotFound => return Err("it has no .git folder".to_owned()),
        Err(error) => return Err(format!(".git: {error}")),
    }
    let head = read(&git, "HEAD")?.ok_or(".git has no HEAD")?;
    let head = head.trim_end();
    if is_commit(head) {
        return Ok(head.to_owned());
    }
    let name = head.strip_prefix("ref: ").filter(|name| is_reference(name)).ok_or(".git/HEAD names neither a commit nor a branch")?;
    if let Some(commit) = read(&git, name)? {
        let commit = commit.trim_end();
        return if is_commit(commit) { Ok(commit.to_owned()) } else { Err(format!(".git/{name} holds no commit")) };
    }
    let packed = read(&git, "packed-refs")?.unwrap_or_default();
    let commit = packed.lines().filter_map(|line| line.split_once(' ')).find(|(commit, reference)| *reference == name && is_commit(commit));
    commit.map(|(commit, _)| commit.to_owned()).ok_or_else(|| format!(".git has no commit for {name}"))
}

/// Whether a reference is a path below `.git/refs` on every system.
fn is_reference(name: &str) -> bool {
    let plain = |part: &str| !part.is_empty() && !part.starts_with('.') && !part.ends_with(['.', ' ']);
    name.starts_with("refs/") && name.split('/').all(plain) && !name.contains(['\\', ':']) && !name.contains(char::is_control)
}

/// A text file of `.git`, or `None` if it does not exist.
fn read(git: &Path, name: &str) -> std::result::Result<Option<String>, String> {
    let explain = |error: std::io::Error| format!(".git/{name}: {error}");
    let file = match File::open(git.join(name)) {
        Ok(file) => file,
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(explain(error)),
    };
    let mut text = String::new();
    file.take(MAX_BYTES + 1).read_to_string(&mut text).map_err(explain)?;
    if text.len() as u64 > MAX_BYTES { Err(format!(".git/{name} is too long")) } else { Ok(Some(text)) }
}
