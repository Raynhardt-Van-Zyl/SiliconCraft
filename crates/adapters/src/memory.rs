//! How much memory a tool takes while it runs.

use std::io;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, RecvTimeoutError, Sender};
use std::thread;
use std::time::Duration;

/// How long to wait between two looks. Only Linux tells at once. Elsewhere it takes a system command,
/// which should not take much of the computer.
const INTERVAL: Duration = Duration::from_millis(if cfg!(target_os = "linux") { 100 } else { 1000 });

/// Looks at the memory of a process again and again, on a thread of its own, so that a system command
/// that takes long does not hold up the caller.
pub(crate) struct Watch {
    exceeded: Arc<AtomicBool>,
    /// Nothing is sent. The thread ends when this is dropped.
    _running: Sender<()>,
}

impl Watch {
    pub(crate) fn start(id: u32, limit: u64) -> io::Result<Self> {
        let exceeded = Arc::new(AtomicBool::new(false));
        let (running, ended) = mpsc::channel();
        let shared = Arc::clone(&exceeded);
        thread::Builder::new().name("tool memory".to_owned()).spawn(move || {
            while ended.recv_timeout(INTERVAL) == Err(RecvTimeoutError::Timeout) {
                if memory(id).is_some_and(|bytes| bytes > limit) {
                    shared.store(true, Ordering::Relaxed);
                    break;
                }
            }
        })?;
        Ok(Self { exceeded, _running: running })
    }

    /// Whether the process has had more memory than the limit.
    pub(crate) fn exceeded(&self) -> bool {
        self.exceeded.load(Ordering::Relaxed)
    }
}

/// The memory that a process has, in bytes, if the system tells.
#[cfg(target_os = "linux")]
fn memory(id: u32) -> Option<u64> {
    // The name of the program is in there too, and may be cut off in the middle of a character.
    let status = std::fs::read(format!("/proc/{id}/status")).ok()?;
    let status = String::from_utf8_lossy(&status);
    let field = |name: &str| status.lines().find_map(|line| line.strip_prefix(name)).and_then(kibibytes);
    Some(field("VmRSS:")?.saturating_add(field("VmSwap:").unwrap_or(0)))
}

#[cfg(all(unix, not(target_os = "linux")))]
fn memory(id: u32) -> Option<u64> {
    let mut command = std::process::Command::new("/bin/ps");
    command.args(["-o", "rss=", "-p", &id.to_string()]).env_clear();
    kibibytes(&crate::process::answer(command)?)
}

/// The answer is a line such as `"ngspice_con.exe","1234","Console","1","12,345 K"`.
#[cfg(windows)]
fn memory(id: u32) -> Option<u64> {
    let mut command = crate::process::system_command("tasklist.exe");
    command.args(["/FI", &format!("PID eq {id}"), "/FO", "CSV", "/NH"]);
    kibibytes(crate::process::answer(command)?.trim_end().strip_suffix('"')?.rsplit('"').next()?)
}

#[cfg(not(any(unix, windows)))]
fn memory(_: u32) -> Option<u64> {
    None
}

/// Read a number of KiB. What stands between its digits depends on the language of the system.
#[cfg(any(unix, windows))]
fn kibibytes(text: &str) -> Option<u64> {
    text.chars().filter(char::is_ascii_digit).collect::<String>().parse::<u64>().ok()?.checked_mul(1024)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_the_memory_of_a_process() {
        const SIZE: usize = 64 << 20;
        let block = std::hint::black_box(vec![1_u8; SIZE]);
        let bytes = memory(std::process::id()).expect("the memory of this test");
        assert!((SIZE as u64..64 << 30).contains(&bytes), "{bytes}");
        drop(block);
        // Neither Linux nor Windows gives a process this number.
        assert_eq!(memory(u32::MAX), None);
    }

    #[test]
    fn numbers_may_have_separators() {
        for text in ["12345", " 12345\n", "\t   12345 kB", "12,345 K", "12.345 Ko", "12\u{a0}345 K"] {
            assert_eq!(kibibytes(text), Some(12345 * 1024), "{text:?}");
        }
        for text in ["", "N/A", "99999999999999999999", "18446744073709551615"] {
            assert_eq!(kibibytes(text), None, "{text:?}");
        }
    }
}
