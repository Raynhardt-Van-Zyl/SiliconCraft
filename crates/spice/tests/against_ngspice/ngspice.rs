//! Finding and running ngspice: directly on Linux, and in the Windows Subsystem for Linux on Windows.
//!
//! `siliconcraft-adapters` is not used. It runs one analysis in each process, refuses the control
//! language on purpose, and cannot start a program that is inside WSL. Here one process runs hundreds of
//! circuits. The results are read by `siliconcraft-waveform`.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use siliconcraft_waveform::{WaveformSet, read_ngspice_raw};

/// Seconds that one ngspice process may take. The longest needs less than one minute by itself, but passed five where
/// other programs kept all processors busy.
const TIME_LIMIT: u32 = 900;
/// Bytes of address space that it may take.
const MEMORY_LIMIT: u64 = 2 << 30;

/// Input files for one ngspice process, in a directory of its own, and the commands that run them.
pub struct Batch {
    directory: PathBuf,
    commands: String,
    decks: usize,
}

/// What a process wrote.
pub struct Results {
    pub directory: PathBuf,
    pub log: String,
}

impl Batch {
    pub fn new(name: &str) -> Self {
        let directory = Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("against-ngspice-{name}-{}", std::process::id()));
        // A failed run keeps its files, and a later process can get the same number.
        if directory.exists() {
            fs::remove_dir_all(&directory).expect("the files of an older run are removed");
        }
        fs::create_dir_all(&directory).expect("a directory for the files of ngspice");
        Self { directory, commands: String::new(), decks: 0 }
    }

    /// Load a circuit, run each analysis, and append the results to a raw file.
    pub fn add(&mut self, deck: &str, analyses: impl IntoIterator<Item = String>, raw: &str) {
        let file = format!("{}.cir", self.decks);
        self.decks += 1;
        fs::write(self.directory.join(&file), deck).expect("an input file for ngspice");
        self.commands.push_str(&format!("source {file}\n"));
        self.commands.extend(analyses.into_iter().map(|analysis| format!("{analysis}\nwrite {raw} all\n")));
        self.commands.push_str("destroy all\nremcirc\n");
    }

    pub fn run(self) -> Results {
        let Self { directory, commands, .. } = self;
        let text = format!("run\n.control\nset filetype=binary\nset appendwrite\n{commands}quit 0\n.endc\n.end\n");
        fs::write(directory.join("run.cir"), text).expect("an input file for ngspice");
        let program = std::env::var("SILICONCRAFT_NGSPICE").unwrap_or_else(|_| "ngspice".into());
        let mut command = linux(&directory);
        command.args(["-k", "5", &TIME_LIMIT.to_string(), "prlimit", &format!("--as={MEMORY_LIMIT}"), &program, "-n", "-b", "run.cir"]);
        let output = command.output().unwrap_or_else(|error| panic!("could not start {command:?}: {error}. {ADVICE}"));
        // What WSL itself says is in UTF-16, and what ngspice says is in ASCII.
        let log = format!("{}{}", String::from_utf8_lossy(&output.stdout), String::from_utf8_lossy(&output.stderr)).replace('\0', "");
        fs::write(directory.join("log.txt"), &log).expect("the log is kept");
        let place = directory.display();
        match output.status.code() {
            Some(0) if log.contains("ngspice-") => Results { directory, log },
            Some(124 | 137) => panic!("ngspice took more than {TIME_LIMIT} s and was stopped. Its files are in {place}"),
            code => {
                let end = log.lines().rev().take(5).collect::<Vec<_>>().into_iter().rev().collect::<Vec<_>>().join("\n");
                panic!(
                    "ngspice did not run to its end (exit code {code:?}).\nCommand: {command:?}\nIts files are in {place}, and its last lines are:\n{end}\n{ADVICE}"
                )
            }
        }
    }
}

impl Results {
    pub fn read(&self, raw: &str) -> Vec<WaveformSet> {
        let path = self.directory.join(raw);
        let bytes = fs::read(&path).unwrap_or_else(|error| panic!("ngspice wrote no {}: {error}", path.display()));
        read_ngspice_raw(&bytes).unwrap_or_else(|refusal| panic!("{}: {refusal}", path.display()))
    }

    /// The lines that say that something went wrong. ngspice ends with exit code 0 all the same.
    pub fn complaints(&self) -> Vec<&str> {
        const WORDS: [&str; 9] = ["abort", "can't", "cannot", "error", "fail", "singular", "too small", "unknown", "warning"];
        self.log.lines().filter(|line| WORDS.iter().any(|word| line.to_ascii_lowercase().contains(word))).collect()
    }

    /// Such as `ngspice-42`.
    pub fn version(&self) -> &str {
        self.log.split_whitespace().find(|word| word.starts_with("ngspice-")).unwrap_or("ngspice")
    }

    /// Remove the files. A test that fails keeps them.
    ///
    /// Windows can refuse this for a moment after WSL has used the directory.
    pub fn remove(self) {
        for _ in 0..50 {
            if fs::remove_dir_all(&self.directory).is_ok() {
                return;
            }
            std::thread::sleep(std::time::Duration::from_millis(100));
        }
        panic!("the files of ngspice in {} could not be removed", self.directory.display());
    }
}

/// ngspice adds its results to a file that is there already.
#[test]
fn a_batch_starts_without_the_results_of_an_older_one() {
    let older = Batch::new("older").directory;
    fs::write(older.join("0.raw"), "results of a run that failed").expect("a file");
    let directory = Batch::new("older").directory;
    assert_eq!(directory, older);
    let left = fs::read_dir(&directory).expect("a directory").count();
    fs::remove_dir_all(directory).expect("the directory is removed");
    assert_eq!(left, 0);
}

const ADVICE: &str = "This comparison needs an installed ngspice, such as the package `ngspice` of Ubuntu: on Linux \
    directly, on Windows inside WSL. SILICONCRAFT_NGSPICE can name another program there than `ngspice`. The normal \
    tests do not need it: leave out `--ignored`.";

/// The command `timeout` of Linux in a directory.
#[cfg(not(windows))]
fn linux(directory: &Path) -> Command {
    let mut command = Command::new("timeout");
    command.current_dir(directory);
    command
}

#[cfg(windows)]
fn linux(directory: &Path) -> Command {
    let mut command = Command::new("wsl.exe");
    command.args(["-d", &distribution(), "--cd"]).arg(directory).args(["--exec", "timeout"]);
    command
}

/// The distribution to use. It is always named, because WSL would start its default one, which can belong
/// to a program such as Docker.
#[cfg(windows)]
fn distribution() -> String {
    const VARIABLE: &str = "SILICONCRAFT_WSL_DISTRIBUTION";
    const NOT_FOR_PEOPLE: [&str; 3] = ["docker-desktop", "podman-machine", "rancher-desktop"];
    if let Ok(name) = std::env::var(VARIABLE) {
        return name;
    }
    let output =
        Command::new("wsl.exe").args(["--list", "--quiet"]).output().unwrap_or_else(|error| panic!("could not start wsl.exe: {error}. {ADVICE}"));
    // The list is in UTF-16.
    let text: String = output.stdout.iter().filter(|byte| **byte != 0).map(|byte| char::from(*byte)).collect();
    let names = text.lines().map(str::trim).filter(|name| !name.is_empty() && !NOT_FOR_PEOPLE.iter().any(|other| name.starts_with(other)));
    match names.collect::<Vec<_>>()[..] {
        [name] => name.into(),
        ref names => panic!("the WSL distributions are {names:?}: set {VARIABLE} to one that has ngspice. {ADVICE}"),
    }
}
