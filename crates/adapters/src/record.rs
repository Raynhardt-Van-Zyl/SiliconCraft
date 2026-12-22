//! One run of a tool, from the files it is given to the record that is kept with its result.

use std::path::{Path, PathBuf};
use std::time::Instant;

use crate::files::{self, FileRecord, Workdir};
use crate::log::{Classify, Log, shown};
use crate::process::{self, End, Exit, Program, RunOptions};
use crate::{Refusal, Result, Tool};

/// The most lines of a log that a refusal quotes.
const QUOTED: usize = 10;

/// A program that [`detect`](fn@crate::detect) recognised.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ToolVersion {
    pub tool: Tool,
    /// The version as the program prints it, such as `42` for ngspice or `0.29.7` for KLayout.
    pub version: String,
    /// An absolute path.
    pub executable: PathBuf,
    /// The SHA-256 of the executable. A run is refused if the file has changed since, because the
    /// version may no longer be true. Libraries that the program loads are not covered.
    pub sha256: String,
}

/// A record of one run, kept with the result it produced.
///
/// Two runs of the same job have the same `tool`, `arguments` and hashes of `inputs`. The rest can
/// differ: `environment` names the working directory, and ngspice writes the date into its raw file
/// and the time and memory that it took into its log. To compare results, compare the waveforms.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ToolRun {
    pub tool: ToolVersion,
    pub arguments: Vec<String>,
    /// The directory the tool ran in, which holds its files and `tool.log`.
    pub workdir: PathBuf,
    /// The whole environment, including what the caller added.
    pub environment: Vec<(String, String)>,
    /// The files that the tool was given, and those that they were copied from. A file that the tool
    /// finds by itself is not listed.
    pub inputs: Vec<FileRecord>,
    /// The files that the result comes from.
    pub outputs: Vec<FileRecord>,
    pub exit: Exit,
    /// What the tool printed, standard output and standard error in the order they arrived. A marker
    /// line stands where the middle of a long log was left out. Bytes that are not UTF-8 are replaced.
    pub log: String,
    /// How many bytes were left out of `log`.
    pub log_bytes_omitted: u64,
    /// The lines of the whole output that a person should read before using the result.
    pub warnings: Vec<String>,
}

/// Check that a file can be started as a program, without a shell in between.
pub(crate) fn check_executable(what: &'static str, path: &Path) -> Result<()> {
    let invalid = |reason: &str| Err(Refusal::invalid(what, format!("the program {} {reason}", path.display())));
    if !path.is_absolute() {
        return invalid("is not given by its absolute path");
    }
    let metadata = path.metadata().map_err(|error| Refusal::io(what, format!("{}: {error}", path.display())))?;
    if !metadata.is_file() {
        return invalid("is not a file");
    }
    #[cfg(unix)]
    if std::os::unix::fs::PermissionsExt::mode(&metadata.permissions()) & 0o111 == 0 {
        return invalid("is not executable");
    }
    // Windows runs a batch file through cmd.exe, which reads the arguments in its own way.
    if cfg!(windows) && !path.extension().is_some_and(|extension| extension.eq_ignore_ascii_case("exe")) {
        return invalid("is not an .exe file");
    }
    Ok(())
}

impl ToolVersion {
    /// Check that this is the tool the caller needs, and still the file that `detect` looked at.
    pub(crate) fn check(&self, what: &'static str, tool: Tool) -> Result<()> {
        if self.tool != tool {
            return Err(Refusal::invalid(what, format!("it needs {}, not {}", tool.name(), self.tool.name())));
        }
        check_executable(what, &self.executable)?;
        if files::hash(what, &self.executable)?.sha256 != self.sha256 {
            let path = self.executable.display();
            return Err(Refusal::conflict(what, format!("{path} has changed since its version was read; detect it again")));
        }
        Ok(())
    }
}

/// Check the options of a run before its directory is made.
pub(crate) fn check_options(what: &'static str, options: &RunOptions) -> Result<()> {
    process::deadline(what, Instant::now(), options)?;
    for (index, (name, value)) in options.environment.iter().enumerate() {
        if name.is_empty() || name.contains(['=', '\0']) || value.contains('\0') {
            return Err(Refusal::invalid(what, format!("the environment variable {name:?} cannot be set")));
        }
        if options.environment[..index].iter().any(|(other, _)| same_variable(other, name)) {
            return Err(Refusal::invalid(what, format!("the environment variable {name:?} is given twice")));
        }
    }
    Ok(())
}

fn same_variable(left: &str, right: &str) -> bool {
    if cfg!(windows) { left.eq_ignore_ascii_case(right) } else { left == right }
}

/// The environment of a tool that runs in `directory`: nothing of the user's own, except where
/// Windows is installed.
pub(crate) fn environment(directory: &str, options: &RunOptions) -> Vec<(String, String)> {
    let mut variables: Vec<(String, String)> = Vec::new();
    let mut set = |name: &str, value: &str| variables.push((name.to_owned(), value.to_owned()));
    if cfg!(windows) {
        let root = std::env::var("SystemRoot").unwrap_or_else(|_| r"C:\Windows".to_owned());
        set("PATH", &format!(r"{root}\System32;{root}"));
        set("SystemRoot", &root);
        set("SystemDrive", root.get(..2).unwrap_or("C:"));
        set("windir", &root);
        for name in ["USERPROFILE", "APPDATA", "LOCALAPPDATA", "TEMP", "TMP"] {
            set(name, directory);
        }
    } else {
        set("PATH", "/usr/bin:/bin");
        set("HOME", directory);
        set("TMPDIR", directory);
        // File names are UTF-8. Numbers and messages stay as in the C locale.
        set("LC_CTYPE", if cfg!(target_vendor = "apple") { "UTF-8" } else { "C.UTF-8" });
    }
    variables.retain(|(name, _)| !options.environment.iter().any(|(other, _)| same_variable(other, name)));
    variables.extend(options.environment.iter().cloned());
    variables
}

/// A run that is ready to start.
pub(crate) struct Job<'a> {
    pub(crate) what: &'static str,
    pub(crate) tool: &'a ToolVersion,
    pub(crate) arguments: Vec<String>,
    pub(crate) inputs: Vec<FileRecord>,
    /// The name of the file in the working directory that the tool is to write.
    pub(crate) output: &'static str,
    pub(crate) classify: Classify,
}

impl Job<'_> {
    /// Run the tool. A record comes back only if the tool exited with code 0, reported no problem,
    /// wrote its output, and if its inputs are still what they were.
    pub(crate) fn run(self, mut workdir: Workdir, options: &RunOptions) -> Result<(ToolRun, PathBuf)> {
        let Self { what, tool, arguments, inputs, output, classify } = self;
        let environment = environment(&workdir.text, options);
        let path = workdir.path.join(output);
        let program = Program {
            what,
            executable: &tool.executable,
            arguments: &arguments,
            directory: &workdir.path,
            environment: &environment,
            output: Some(&path),
            classify,
        };
        let (end, log) = process::run(&program, options)?;
        let log_path = workdir.write_log(what, &log.text)?;
        let refuse = |happened: &str| Refusal::tool(what, explain(tool.tool, happened, &log, &log_path));

        let exit = match end {
            End::Exited(exit @ Exit::Code(0)) => exit,
            End::Exited(Exit::Code(code)) => return Err(refuse(&format!("exited with code {code}"))),
            End::Exited(Exit::Signal(signal)) => return Err(refuse(&format!("was ended by signal {signal}"))),
            End::Stopped(reason) => return Err(refuse(&reason)),
        };
        if !log.problems.is_empty() {
            return Err(refuse("exited normally but reported errors"));
        }
        match path.symlink_metadata() {
            Ok(file) if file.is_file() && file.len() > options.max_output_bytes => {
                return Err(refuse(&format!("wrote more than {} bytes to {output}", options.max_output_bytes)));
            }
            Ok(file) if file.is_file() && file.len() > 0 => {}
            _ => return Err(refuse(&format!("exited normally but did not write {output}"))),
        }
        for input in &inputs {
            if files::hash(what, &input.path)?.sha256 != input.sha256 {
                return Err(Refusal::conflict(what, format!("{} changed while {} ran", input.path.display(), tool.tool.name())));
            }
        }
        let run = ToolRun {
            tool: tool.clone(),
            arguments,
            workdir: workdir.path,
            environment,
            inputs,
            outputs: Vec::new(),
            exit,
            log: log.text,
            log_bytes_omitted: log.omitted,
            warnings: log.warnings,
        };
        Ok((run, path))
    }
}

impl ToolRun {
    /// Refuse the result of a run that went well by what the tool itself says.
    pub(crate) fn refuse(&self, what: &'static str, happened: &str) -> Refusal {
        let log = Log { text: self.log.clone(), warnings: self.warnings.clone(), ..Log::default() };
        Refusal::tool(what, explain(self.tool.tool, happened, &log, &self.workdir.join(files::LOG)))
    }
}

/// What happened to a tool, with the lines of its log that tell why: the problems it reports, or else
/// its warnings and the end of the log.
pub(crate) fn explain(tool: Tool, happened: &str, log: &Log, log_path: &Path) -> String {
    let mut lines: Vec<String> = log.problems.iter().take(QUOTED).cloned().collect();
    if lines.is_empty() {
        lines.extend(log.warnings.iter().take(QUOTED / 2).cloned());
        // A progress line is written over and over. A terminal shows what was written last.
        let last = |line: &str| line.rsplit('\r').map(shown).find(|text| !text.is_empty());
        let end = log.text.lines().rev().filter_map(last).filter(|line| !lines.contains(line)).take(QUOTED - lines.len());
        let end: Vec<String> = end.collect();
        lines.extend(end.into_iter().rev());
    }
    let lines: String = lines.iter().map(|line| format!("\n  {line}")).collect();
    format!("{} {happened}; its output is in {}{lines}", tool.name(), log_path.display())
}

#[cfg(test)]
mod tests {
    use super::*;

    const WHAT: &str = "adapters::test";

    fn with(environment: &[(&str, &str)]) -> RunOptions {
        let environment = environment.iter().map(|(name, value)| ((*name).to_owned(), (*value).to_owned())).collect();
        RunOptions { environment, ..RunOptions::default() }
    }

    #[test]
    fn added_variables_replace_the_usual_ones() {
        let variables = environment("/work", &with(&[("TOOL_HOME", "/opt"), ("PATH", "/opt/bin")]));
        let paths: Vec<_> = variables.iter().filter(|(name, _)| name == "PATH").collect();
        assert_eq!(paths, [&("PATH".to_owned(), "/opt/bin".to_owned())]);
        assert!(variables.contains(&("TOOL_HOME".to_owned(), "/opt".to_owned())));
        assert!(variables.iter().any(|(_, value)| value == "/work"));
        let other_case = environment("/work", &with(&[("Path", "/opt/bin")]));
        assert_eq!(other_case.iter().filter(|(name, _)| name.eq_ignore_ascii_case("path")).count(), if cfg!(windows) { 1 } else { 2 });
    }

    #[test]
    fn variables_that_cannot_be_set_are_refused() {
        assert_eq!(check_options(WHAT, &with(&[("A", "=1"), ("B", "")])), Ok(()));
        for wrong in [&[("", "1")][..], &[("A=B", "1")], &[("A\0", "1")], &[("A", "1\0")], &[("A", "1"), ("A", "2")]] {
            assert!(matches!(check_options(WHAT, &with(wrong)), Err(Refusal::Invalid { .. })), "{wrong:?}");
        }
    }

    #[test]
    fn a_refusal_quotes_the_problems_or_else_the_last_lines() {
        let text = (1..=20).map(|n| format!("line {n}\n\n")).collect();
        let mut log = Log { text, ..Log::default() };
        let quoted = explain(Tool::Ngspice, "exited with code 1", &log, Path::new("tool.log"));
        assert!(quoted.starts_with("ngspice exited with code 1; its output is in tool.log\n  line 11\n"), "{quoted}");
        assert!(quoted.ends_with("\n  line 20"), "{quoted}");
        // A terminal shows only the last of the lines that end with a carriage return.
        log.text = "start\r\n time 1\r time 2\r time 3\r".to_owned();
        log.warnings = vec!["Warning: odd".to_owned()];
        let quoted = explain(Tool::Ngspice, "timed out", &log, Path::new("tool.log"));
        assert_eq!(quoted, "ngspice timed out; its output is in tool.log\n  Warning: odd\n  start\n  time 3");
        log.problems = vec!["Error: no such model".to_owned()];
        let quoted = explain(Tool::Ngspice, "stopped", &log, Path::new("tool.log"));
        assert_eq!(quoted, "ngspice stopped; its output is in tool.log\n  Error: no such model");
    }
}
