//! Design rule checks with KLayout in batch mode.

use std::path::{Path, PathBuf};

use crate::files::{self, Workdir};
use crate::log::Notice;
use crate::ngspice::is_version;
use crate::record::{self, Job};
use crate::{Refusal, Result, RunOptions, Tool, ToolRun, ToolVersion};

const WHAT: &str = "adapters::run_klayout_drc";
const REPORT: &str = "report.lyrdb";

/// A rule deck, the layout it checks and the names that the deck has for its inputs.
///
/// Decks read their inputs from global variables, and each deck names them as it likes. For a deck
/// with `source($input)` and `report("DRC", $report)`, the names are `input` and `report`.
#[derive(Debug, Clone, Copy)]
pub struct DrcJob<'a> {
    pub gds: &'a Path,
    /// A `.drc` or `.lydrc` file.
    ///
    /// **The deck is a program.** It is a Ruby script with the same access to this computer as the
    /// person who runs it. Pass only a deck that this person has chosen, never one that merely came
    /// with a design.
    pub deck: &'a Path,
    /// The variable that the deck reads the layout from.
    pub gds_variable: &'a str,
    /// The variable that the deck takes the path of its report database from.
    pub report_variable: &'a str,
    /// Other variables of the deck, with their values.
    pub variables: &'a [(String, String)],
    /// Other files that the deck reads, such as decks it includes. They are only hashed for the
    /// record. The adapter cannot tell whether the list is complete.
    pub deck_files: &'a [PathBuf],
}

/// Run a KLayout DRC deck on a GDS file and return the path of the report database, `report.lyrdb`
/// in `workdir`, with the record of the run.
///
/// **A report is not a pass.** It says that the deck ran to its end. The violations are inside, and
/// this function does not read them. Nor does it know which rules the deck covers.
///
/// `workdir` is created, or must be empty, so the report is always from this run. The command is
/// `klayout -b -r <deck> -rd <gds_variable>=<gds> -rd <report_variable>=<report>`, with one more
/// `-rd` for each entry of `variables`. The deck runs from where it is, so the files next to it are
/// found.
///
/// The run is refused, with the lines of the log that say why, if KLayout does not exit with code 0,
/// prints a line that starts with the word `ERROR`, or writes no report. It is also refused if the layout, the
/// deck or one of the `deck_files` changes while it runs.
pub fn run_klayout_drc(tool: &ToolVersion, job: &DrcJob, workdir: &Path, options: &RunOptions) -> Result<(PathBuf, ToolRun)> {
    tool.check(WHAT, Tool::KLayout)?;
    record::check_options(WHAT, options)?;
    // KLayout picks the language of a script by its extension.
    if !job.deck.extension().is_some_and(|extension| extension.eq_ignore_ascii_case("drc") || extension.eq_ignore_ascii_case("lydrc")) {
        return Err(Refusal::unsupported(WHAT, format!("{} is not a .drc or .lydrc file", job.deck.display())));
    }
    let names: Vec<&str> = [job.gds_variable, job.report_variable].into_iter().chain(job.variables.iter().map(|(name, _)| name.as_str())).collect();
    for (index, name) in names.iter().enumerate() {
        let letters = name.bytes().all(|byte| byte.is_ascii_alphanumeric() || byte == b'_');
        if !letters || !name.starts_with(|c: char| c.is_ascii_alphabetic() || c == '_') {
            return Err(Refusal::invalid(WHAT, format!("{name:?} is not the name of a variable, which is written without its $")));
        }
        if names[..index].contains(name) {
            return Err(Refusal::invalid(WHAT, format!("the variable {name:?} is given twice")));
        }
    }

    if let Some((name, _)) = job.variables.iter().find(|(_, value)| value.contains('\0')) {
        return Err(Refusal::invalid(WHAT, format!("the value of the variable {name:?} has a NUL character, which no program can be given")));
    }

    let (_, gds) = files::absolute(WHAT, job.gds)?;
    let (_, deck) = files::absolute(WHAT, job.deck)?;
    let mut inputs = Vec::new();
    for path in [job.gds, job.deck].into_iter().chain(job.deck_files.iter().map(PathBuf::as_path)) {
        inputs.push(files::hash(WHAT, path)?);
    }

    let workdir = Workdir::claim(WHAT, workdir)?;
    let (_, report) = files::absolute(WHAT, &workdir.path.join(REPORT))?;
    let mut arguments = ["-b", "-r", &deck].map(str::to_owned).to_vec();
    let paths = [(job.gds_variable, gds.as_str()), (job.report_variable, report.as_str())];
    for (name, value) in paths.into_iter().chain(job.variables.iter().map(|(name, value)| (name.as_str(), value.as_str()))) {
        arguments.extend(["-rd".to_owned(), format!("{name}={value}")]);
    }
    let job = Job { what: WHAT, tool, arguments, inputs, output: REPORT, classify };
    let (mut run, report) = job.run(workdir, options)?;
    run.outputs.push(files::hash(WHAT, &report)?);
    Ok((report, run))
}

/// The version that `klayout -v` prints, such as `KLayout 0.29.7`.
pub(crate) fn version(text: &str) -> Option<String> {
    let mut versions = text.lines().filter_map(|line| line.trim().strip_prefix("KLayout ").filter(|version| is_version(version)));
    versions.next().filter(|_| versions.next().is_none()).map(str::to_owned)
}

/// What a line of KLayout's output says about the result.
fn classify(line: &str) -> Notice {
    let line = line.trim_start().to_ascii_lowercase();
    match line.split(|c: char| !c.is_ascii_alphanumeric()).next() {
        Some("error") => Notice::Problem,
        Some("warning") => Notice::Warning,
        _ => Notice::Nothing,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_only_the_documented_version_line() {
        assert_eq!(version("KLayout 0.29.7\n"), Some("0.29.7".to_owned()));
        assert_eq!(version("a note\r\nKLayout 0.30\r\n"), Some("0.30".to_owned()));
        for unknown in ["", "0.29.7", "KLayout", "KLayout x", "KLayout 0.29.", "KLayout 0.29.7 beta", "NotKLayout 0.29", "KLayout 0.29\nKLayout 0.30"]
        {
            assert_eq!(version(unknown), None, "{unknown:?}");
        }
    }

    #[test]
    fn errors_and_warnings_stand_at_the_start_of_a_line() {
        assert_eq!(classify("ERROR: In deck.drc: undefined method"), Notice::Problem);
        assert_eq!(classify("  Error: no such layer"), Notice::Problem);
        assert_eq!(classify("Warning: layer 5/0 is empty"), Notice::Warning);
        for harmless in ["checked 12 rules, 3 errors", "Errors: 0", "", "\"input\" in: deck.drc:4"] {
            assert_eq!(classify(harmless), Notice::Nothing, "{harmless:?}");
        }
    }
}
