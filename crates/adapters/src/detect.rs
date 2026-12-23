//! Finding a tool and reading its version.

use std::env;
use std::ffi::{OsStr, OsString};
use std::path::{Path, PathBuf};

use crate::files::{self, Scratch};
use crate::log::Notice;
use crate::process::{self, End, Exit, Program};
use crate::record::{check_executable, check_options, environment};
use crate::{Refusal, Result, RunOptions, Tool, ToolVersion, klayout, ngspice};

const WHAT: &str = "adapters::detect";

/// How to recognise a tool.
struct Identity {
    /// The names of the program, the preferred one first.
    names: &'static [&'static str],
    /// The option that prints the version.
    option: &'static str,
    version: fn(&str) -> Option<String>,
}

fn identity(tool: Tool) -> Option<Identity> {
    match tool {
        // ngspice for Windows comes as a program with a window and as one for the console, whose
        // output can be read.
        Tool::Ngspice => Some(Identity {
            names: if cfg!(windows) { &["ngspice_con.exe", "ngspice.exe"] } else { &["ngspice"] },
            option: "--version",
            version: ngspice::version,
        }),
        Tool::KLayout => Some(Identity {
            names: if cfg!(windows) { &["klayout.exe", "klayout_app.exe"] } else { &["klayout"] },
            option: "-v",
            version: klayout::version,
        }),
        Tool::Netgen | Tool::Magic | Tool::Yosys | Tool::OpenRoad | Tool::OpenSta => None,
    }
}

/// Find a tool and read its version.
///
/// The first of these that is there is used, and refused if it is not the tool. The search does not
/// go on to the next, because that would hide the mistake.
/// 1. `path`, an absolute path to the program.
/// 2. The environment variable [`Tool::variable`], also an absolute path, unless it is empty.
/// 3. The directories in `PATH`. Those that are not absolute are skipped: they depend on the current
///    directory, which may hold a design from somebody else.
///
/// The program is started once to print its version, with `--version` for ngspice and `-v` for
/// KLayout. If the line with the version is missing, repeated or in another form, the program is
/// refused. Its exit code is not used.
pub fn detect(tool: Tool, path: Option<&Path>, options: &RunOptions) -> Result<ToolVersion> {
    let Some(identity) = identity(tool) else {
        return Err(Refusal::unsupported(WHAT, format!("reading the version of {}", tool.name())));
    };
    check_options(WHAT, options)?;
    let executable = locate(tool, &identity, path, env::var_os(tool.variable()), env::var_os("PATH"))?;
    check_executable(WHAT, &executable)?;
    let record = files::hash(WHAT, &executable)?;

    let scratch = Scratch::new(WHAT)?;
    let (_, directory) = files::absolute(WHAT, &scratch.0)?;
    let program = Program {
        what: WHAT,
        executable: &executable,
        arguments: &[identity.option.to_owned()],
        directory: &scratch.0,
        environment: &environment(&directory, options),
        output: None,
        classify: |_| Notice::Nothing,
    };
    let (end, log) = process::run(&program, options)?;
    let version = match end {
        End::Exited(Exit::Code(_)) => (identity.version)(&log.text).ok_or_else(|| "printed no version that this adapter knows".to_owned()),
        End::Exited(Exit::Signal(signal)) => Err(format!("was ended by signal {signal}")),
        End::Stopped(reason) => Err(reason),
    };
    let version = version.map_err(|happened| {
        let lines: String =
            log.text.lines().filter(|line| !line.trim().is_empty()).take(5).map(|line| format!("\n  {}", crate::log::shown(line))).collect();
        Refusal::tool(WHAT, format!("{} {} {happened}{lines}", executable.display(), identity.option))
    })?;
    Ok(ToolVersion { tool, version, executable: record.path, sha256: record.sha256 })
}

/// The program to look at. `variable` and `search` are the values of [`Tool::variable`] and `PATH`.
fn locate(tool: Tool, identity: &Identity, path: Option<&Path>, variable: Option<OsString>, search: Option<OsString>) -> Result<PathBuf> {
    if let Some(path) = path {
        return Ok(path.to_owned());
    }
    if let Some(path) = variable.filter(|path| !path.is_empty()) {
        return Ok(path.into());
    }
    let directories = search.as_deref().map(|search: &OsStr| env::split_paths(search).collect::<Vec<_>>()).unwrap_or_default();
    directories
        .iter()
        .flat_map(|directory| identity.names.iter().map(move |name| directory.join(name)))
        // This leaves out the directories that are not absolute.
        .find(|path| check_executable(WHAT, path).is_ok())
        .ok_or_else(|| {
            let names = identity.names.join(" or ");
            Refusal::unsupported(WHAT, format!("{} was not found: PATH has no {names}, and {} is not set", tool.name(), tool.variable()))
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn found(path: Option<&str>, variable: &str, search: &[PathBuf]) -> Result<PathBuf> {
        let identity = identity(Tool::Ngspice).expect("ngspice is known");
        let search = env::join_paths(search).expect("a search path");
        locate(Tool::Ngspice, &identity, path.map(Path::new), Some(variable.into()), Some(search))
    }

    #[test]
    fn a_given_path_comes_before_the_variable_and_the_variable_before_the_search() -> Result<()> {
        assert_eq!(found(Some("/given"), "/variable", &[])?, Path::new("/given"));
        assert_eq!(found(None, "/variable", &[])?, Path::new("/variable"));
        let missing = found(None, "", &[]).expect_err("nothing to find").to_string();
        assert!(missing.contains("PATH has no ngspice") && missing.contains("SILICONCRAFT_NGSPICE"), "{missing}");
        Ok(())
    }

    #[test]
    fn the_search_skips_what_depends_on_the_current_directory() -> Result<()> {
        // The tests run in the directory of the crate. Programs there must not be found.
        let here = env::current_dir().expect("a current directory");
        let scratch = Scratch::new(WHAT)?;
        let (first, second) = (scratch.0.join("first"), scratch.0.join("second"));
        let name = identity(Tool::Ngspice).expect("ngspice is known").names[0];
        for directory in [&first, &second] {
            std::fs::create_dir(directory).expect("a directory");
        }
        // A directory with the name of the program is not the program.
        std::fs::create_dir(first.join(name)).expect("a directory");
        std::fs::copy(env::current_exe().expect("this test"), second.join(name)).expect("a program");
        assert_eq!(found(None, "", &[first.clone(), second.clone()])?, second.join(name));

        let depth = here.components().count();
        let up: PathBuf = (0..depth).map(|_| "..").collect();
        let relative = up.join(second.strip_prefix(second.ancestors().last().expect("a root")).expect("below its root"));
        for skipped in [relative, PathBuf::new(), PathBuf::from("."), first] {
            assert!(matches!(found(None, "", std::slice::from_ref(&skipped)), Err(Refusal::Unsupported { .. })), "{skipped:?}");
        }
        Ok(())
    }

    #[test]
    fn tools_without_an_adapter_are_refused() {
        for tool in [Tool::Netgen, Tool::Magic, Tool::Yosys, Tool::OpenRoad, Tool::OpenSta] {
            assert!(matches!(detect(tool, None, &RunOptions::default()), Err(Refusal::Unsupported { .. })), "{tool:?}");
        }
    }
}
