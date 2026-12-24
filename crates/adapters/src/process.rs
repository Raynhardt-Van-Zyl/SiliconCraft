//! Starting a program, waiting for it, and ending it with everything it started.

use std::io;
use std::path::Path;
use std::process::{Child, Command, ExitStatus, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::thread;
use std::time::{Duration, Instant};

use crate::log::{Classify, Log, Reader};
use crate::memory::Watch;
use crate::{Refusal, Result};

/// How long to wait for what should take no time: the end of a program that was killed, or its last output.
const GRACE: Duration = Duration::from_secs(3);
/// How often to look for the end of the output of a program that has exited, with [`LONGEST_PAUSE`] between two
/// looks. That is about ten seconds. These are turns and not a time, because on a very busy computer the thread
/// that reads the output can go without a turn for seconds. This one then gets few turns too, and waits longer.
const LAST_LOOKS: u32 = 400;
/// How long the system command that ends a process tree may take.
#[cfg(any(unix, windows))]
const KILL_LIMIT: Duration = Duration::from_secs(10);
const LONGEST_PAUSE: Duration = Duration::from_millis(25);

/// Held while a pipe and the program that writes to it are made. macOS marks a pipe as private in a
/// second step, and a program started between the two would hold the pipe open for its whole life.
static STARTING: Mutex<()> = Mutex::new(());

/// Stops the runs that were given a clone of it.
#[derive(Debug, Clone, Default)]
pub struct Cancel(Arc<AtomicBool>);

impl Cancel {
    /// Stop the runs. They end with a refusal that says so.
    pub fn cancel(&self) {
        self.0.store(true, Ordering::Relaxed);
    }

    pub fn is_cancelled(&self) -> bool {
        self.0.load(Ordering::Relaxed)
    }
}

/// Limits and settings for one run.
#[derive(Debug, Clone)]
pub struct RunOptions {
    /// How long the tool may take. The default is 10 minutes.
    pub timeout: Duration,
    /// How much of the log is kept, in bytes: the start and the end, with a marker between them.
    /// The default is 16 MiB.
    pub max_log_bytes: usize,
    /// How large the result file may grow, in bytes. The tool is stopped beyond that. The default is
    /// 512 MiB. Other files a tool writes have no limit.
    pub max_output_bytes: u64,
    /// How much memory the tool may take, in bytes. The tool is stopped beyond that. The default is
    /// 4 GiB. A rule check of a large layout can need more. A few lines of SPICE can ask for more than
    /// any computer has, because subcircuits and functions multiply at every level.
    ///
    /// The tool can pass this limit for a moment, since its memory is looked at about once a second
    /// (on Linux, ten times). Processes that it starts are not counted. If the system does not tell how
    /// much memory a process has, there is no limit.
    pub max_memory_bytes: u64,
    /// Environment variables for the tool, besides the few it always gets (see the crate
    /// documentation). They can change which code the tool loads, so never take them from a design.
    /// The record of the run lists them.
    pub environment: Vec<(String, String)>,
    pub cancel: Cancel,
}

impl Default for RunOptions {
    fn default() -> Self {
        Self {
            timeout: Duration::from_secs(600),
            max_log_bytes: 16 << 20,
            max_output_bytes: 512 << 20,
            max_memory_bytes: 4 << 30,
            environment: Vec::new(),
            cancel: Cancel::default(),
        }
    }
}

/// How a process ended by itself.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Exit {
    Code(i32),
    /// The number of the Unix signal that ended it.
    Signal(i32),
}

impl From<ExitStatus> for Exit {
    fn from(status: ExitStatus) -> Self {
        #[cfg(unix)]
        let signal = std::os::unix::process::ExitStatusExt::signal(&status).unwrap_or(0);
        #[cfg(not(unix))]
        let signal = 0;
        status.code().map_or(Self::Signal(signal), Self::Code)
    }
}

/// A program and everything it is given.
pub(crate) struct Program<'a> {
    pub(crate) what: &'static str,
    /// An absolute path.
    pub(crate) executable: &'a Path,
    pub(crate) arguments: &'a [String],
    pub(crate) directory: &'a Path,
    /// The whole environment.
    pub(crate) environment: &'a [(String, String)],
    /// The file that [`RunOptions::max_output_bytes`] applies to.
    pub(crate) output: Option<&'a Path>,
    pub(crate) classify: Classify,
}

/// How a run ended.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum End {
    Exited(Exit),
    /// It did not end as it should, for the reason given. There is no result, whatever it wrote.
    Stopped(String),
}

/// When a run that starts at `start` has to be over.
pub(crate) fn deadline(what: &'static str, start: Instant, options: &RunOptions) -> Result<Instant> {
    start.checked_add(options.timeout).ok_or_else(|| Refusal::invalid(what, "the timeout is out of range"))
}

/// Run a program to its end, or end it.
///
/// This returns soon after the program exits, the timeout passes or the run is cancelled, whatever
/// the program and the processes it started do with their output.
pub(crate) fn run(program: &Program, options: &RunOptions) -> Result<(End, Log)> {
    let (executable, directory) = (program.executable.display(), program.directory.display());
    let failed = |action: &str, error: io::Error| Refusal::io(program.what, format!("could not {action} {executable} in {directory}: {error}"));
    if options.cancel.is_cancelled() {
        return Ok((End::Stopped("was cancelled before it started".to_owned()), Log::default()));
    }
    let started = Instant::now();
    let deadline = deadline(program.what, started, options)?;

    let mut command = Command::new(program.executable);
    command.args(program.arguments).current_dir(program.directory);
    command.env_clear().envs(program.environment.iter().map(|(name, value)| (name, value)));
    command.stdin(Stdio::null());
    #[cfg(unix)]
    std::os::unix::process::CommandExt::process_group(&mut command, 0);
    #[cfg(windows)]
    hide_window(&mut command);
    let (mut child, reader) = {
        let _guard = STARTING.lock().unwrap_or_else(PoisonError::into_inner);
        let pipe = io::pipe().and_then(|(source, sink)| Ok((source, sink.try_clone()?, sink)));
        let (source, stdout, stderr) = pipe.map_err(|error| failed("read the output of", error))?;
        command.stdout(stdout).stderr(stderr);
        let reader = Reader::start(source, options.max_log_bytes, program.classify).map_err(|error| failed("read the output of", error))?;
        (command.spawn().map_err(|error| failed("start", error))?, reader)
    };
    // It holds this process's copies of the pipe, which would keep the reader waiting.
    drop(command);
    let watch = Watch::start(child.id(), options.max_memory_bytes);

    let mut pause = Duration::from_millis(1);
    let ended = loop {
        match child.try_wait() {
            Ok(Some(status)) => break Ok(status),
            Ok(None) => {}
            Err(error) => break Err(format!("was stopped, because its state could not be read: {error}")),
        }
        if options.cancel.is_cancelled() {
            break Err("was cancelled".to_owned());
        }
        if Instant::now() >= deadline {
            break Err(format!("timed out: it did not finish within {:?} and was stopped", options.timeout));
        }
        if let Some(path) = program.output
            && path.metadata().is_ok_and(|file| file.len() > options.max_output_bytes)
        {
            break Err(format!("was stopped, because {} grew beyond {} bytes", path.display(), options.max_output_bytes));
        }
        match &watch {
            Ok(watch) if watch.exceeded() => {
                break Err(format!("was stopped, because it took more than {} bytes of memory", options.max_memory_bytes));
            }
            Ok(_) => {}
            Err(error) => break Err(format!("was stopped, because its memory could not be watched: {error}")),
        }
        thread::sleep(pause);
        pause = (pause * 2).min(LONGEST_PAUSE);
    };
    let end = match ended {
        Ok(status) if output_ends(&reader, &options.cancel) => End::Exited(status.into()),
        ended => {
            let mut reason = ended.err().unwrap_or_else(|| {
                // It may have ended by itself just when it was cancelled.
                let left = "exited, but left a process running that still had its output open";
                if options.cancel.is_cancelled() { "was cancelled" } else { left }.to_owned()
            });
            let dead = kill_tree(&mut child);
            if !reader.wait(GRACE) || !dead {
                reason.push_str("; a process it started may still be running");
            }
            End::Stopped(reason)
        }
    };
    Ok((end, reader.log()))
}

/// Whether the output of a program that has exited comes to its end. It does not while a process that the program
/// started has it open. A cancelled run is not waited for, and its output does not count.
fn output_ends(reader: &Reader, cancel: &Cancel) -> bool {
    (0..LAST_LOOKS).any(|_| cancel.is_cancelled() || reader.wait(LONGEST_PAUSE)) && !cancel.is_cancelled()
}

/// End a process and what it started, and return whether the process itself is gone. If it has
/// exited already, its number still means the same: Windows keeps it for as long as `child` exists,
/// and Unix for as long as its group has a process.
fn kill_tree(child: &mut Child) -> bool {
    kill_descendants(child.id());
    // It fails when the process is gone already.
    let _ = child.kill();
    exits_within(child, GRACE)
}

/// The program leads a process group of its own, which every process it starts joins unless it asks
/// not to. The standard library can start a group but not signal one, so the shell does that.
#[cfg(unix)]
fn kill_descendants(id: u32) {
    let mut command = Command::new("/bin/sh");
    command.args(["-c", r#"kill -s KILL -- "-$1""#, "sh", &id.to_string()]).env_clear().env("PATH", "/usr/bin:/bin");
    run_briefly(command);
}

/// `taskkill` follows the parent of each process up to the one named. It misses a process whose
/// parent has exited. A job object would not, but it takes unsafe code, which this project forbids.
#[cfg(windows)]
fn kill_descendants(id: u32) {
    let mut command = system_command("taskkill.exe");
    command.args(["/F", "/T", "/PID", &id.to_string()]);
    run_briefly(command);
}

/// Other platforms cannot start a program in the first place.
#[cfg(not(any(unix, windows)))]
fn kill_descendants(_: u32) {}

/// A program that comes with Windows.
#[cfg(windows)]
pub(crate) fn system_command(name: &str) -> Command {
    let root = std::env::var_os("SystemRoot").unwrap_or_else(|| r"C:\Windows".into());
    let mut command = Command::new(Path::new(&root).join("System32").join(name));
    hide_window(&mut command);
    command
}

/// What a system command prints. This waits until it ends.
#[cfg(any(windows, all(unix, not(target_os = "linux"))))]
pub(crate) fn answer(mut command: Command) -> Option<String> {
    command.stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::null());
    let child = {
        let _guard = STARTING.lock().unwrap_or_else(PoisonError::into_inner);
        command.spawn().ok()?
    };
    Some(String::from_utf8_lossy(&child.wait_with_output().ok()?.stdout).into_owned())
}

#[cfg(windows)]
fn hide_window(command: &mut Command) {
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    std::os::windows::process::CommandExt::creation_flags(command, CREATE_NO_WINDOW);
}

/// Run a system command whose only effect is what counts.
#[cfg(any(unix, windows))]
fn run_briefly(mut command: Command) {
    command.stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null());
    if let Ok(mut child) = command.spawn()
        && !exits_within(&mut child, KILL_LIMIT)
    {
        let _ = child.kill();
        exits_within(&mut child, GRACE);
    }
}

fn exits_within(child: &mut Child, limit: Duration) -> bool {
    let start = Instant::now();
    loop {
        match child.try_wait() {
            Ok(Some(_)) => return true,
            Ok(None) if start.elapsed() < limit => thread::sleep(Duration::from_millis(5)),
            _ => return false,
        }
    }
}

#[cfg(test)]
mod tests {
    use crate::log::Notice;

    use super::*;

    /// Output that ends after a while, as it does when the thread that reads it gets no turn for so long.
    struct EndsAfter(Duration);

    impl io::Read for EndsAfter {
        fn read(&mut self, _: &mut [u8]) -> io::Result<usize> {
            thread::sleep(self.0);
            Ok(0)
        }
    }

    fn reader(end: Duration) -> io::Result<Reader> {
        Reader::start(EndsAfter(end), 100, |_| Notice::Nothing)
    }

    #[test]
    fn output_that_is_read_late_is_still_output() -> io::Result<()> {
        assert!(output_ends(&reader(GRACE + Duration::from_secs(1))?, &Cancel::default()));
        Ok(())
    }

    #[test]
    fn a_cancelled_run_does_not_wait_for_its_last_output() -> io::Result<()> {
        let (cancel, start) = (Cancel::default(), Instant::now());
        cancel.cancel();
        assert!(!output_ends(&reader(Duration::from_secs(600))?, &cancel));
        assert!(start.elapsed() < Duration::from_secs(300));
        Ok(())
    }
}
