//! External tools run as separate, version-pinned processes: ngspice, KLayout, Netgen, Magic, Yosys, OpenROAD, OpenSTA
//!
//! - Design: DESIGN_SPEC.md §15, with §10.2, §14.2 and §16.3
//! - Milestone: M3
//! - Reuse: Tools are run, never linked or ported: several are GPL (AGENTS.md). Inputs, outputs, versions and logs are recorded for reproducibility.
//!
//! **Status: partly implemented.** Working, with tests: [`detect`](fn@detect) for ngspice and KLayout,
//! [`run_ngspice`] with [`check_ngspice`], and [`run_klayout_drc`]. The other functions return [`Refusal::NotImplemented`]:
//! send a PR with tests (CONTRIBUTING.md, "Finding work").
//!
//! **Tried with one real program: ngspice 42 on Linux** (`tests/installed_ngspice.rs`, which runs only
//! on request). Other versions of ngspice, ngspice on Windows and macOS, and every version of KLayout
//! have not been tried. Their command lines, version texts and log messages are those published for
//! their users, and the tests use a stand-in. A program that prints its version in another form is
//! refused by [`detect`](fn@detect). Which cards ngspice reads in another way than they are written was measured with
//! ngspice 42 only. [`run_ngspice`] lists them.
//!
//! # How a tool is run
//!
//! - It is started by its absolute path with separate arguments, never through a shell. On Windows
//!   it must be an `.exe` file, because Windows hands batch files to a shell.
//! - It runs in a directory that is new or empty. Its standard input is empty, and it gets no console
//!   window.
//! - It gets none of the caller's environment. `PATH` holds only the directories of the system, and
//!   the variables for the home and temporary directories name the run's own directory, so that
//!   settings of the user do not change a result. A program can still ask the system where the home
//!   directory is. Windows tools also get the variables that say where Windows is, and others an
//!   `LC_CTYPE` for UTF-8. A tool that needs more, such as `LD_LIBRARY_PATH`, gets it from
//!   [`RunOptions::environment`].
//! - Its output is read all the time, so it never waits for a reader, and kept up to a limit.
//! - It is ended, with the processes it started, when it takes too long or too much memory, writes too
//!   large a result or is cancelled ([`Cancel`]). That is a refusal, whatever it wrote before.
//!
//! On Unix, ending a run reaches every process that stays in the tool's process group. On Windows it
//! reaches every process whose chain of parents up to the tool is still running. A process that
//! escapes this way cannot hold up the caller. If it still has the tool's output open, the run is
//! refused and says that it may still be running. If SiliconCraft itself is killed, the tool goes on.
//!
//! Running a tool starts another program and gives it design data, so an agent needs permission for
//! it (DESIGN_SPEC.md §14.2). This crate does not ask for one. That is up to the caller.

use std::path::Path;

pub use siliconcraft_refusal::{Refusal, Result};

mod cards;
mod detect;
mod files;
mod klayout;
mod log;
mod memory;
mod ngspice;
mod process;
mod record;

pub use detect::detect;
pub use files::{FileRecord, TemporaryFolder, read_input};
pub use klayout::{DrcJob, run_klayout_drc};
pub use ngspice::{Analysis, ModelFile, NgspiceJob, check_ngspice, run_ngspice};
pub use process::{Cancel, Exit, RunOptions};
pub use record::{ToolRun, ToolVersion};

/// The tools SiliconCraft knows how to drive.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Tool {
    Ngspice,
    KLayout,
    Netgen,
    Magic,
    Yosys,
    OpenRoad,
    OpenSta,
}

impl Tool {
    /// The name as its project writes it.
    pub const fn name(self) -> &'static str {
        match self {
            Self::Ngspice => "ngspice",
            Self::KLayout => "KLayout",
            Self::Netgen => "Netgen",
            Self::Magic => "Magic",
            Self::Yosys => "Yosys",
            Self::OpenRoad => "OpenROAD",
            Self::OpenSta => "OpenSTA",
        }
    }

    /// The environment variable with the absolute path of the program, for a user who does not want
    /// the one in `PATH`.
    pub const fn variable(self) -> &'static str {
        match self {
            Self::Ngspice => "SILICONCRAFT_NGSPICE",
            Self::KLayout => "SILICONCRAFT_KLAYOUT",
            Self::Netgen => "SILICONCRAFT_NETGEN",
            Self::Magic => "SILICONCRAFT_MAGIC",
            Self::Yosys => "SILICONCRAFT_YOSYS",
            Self::OpenRoad => "SILICONCRAFT_OPENROAD",
            Self::OpenSta => "SILICONCRAFT_OPENSTA",
        }
    }
}

/// TODO(M3): Run KLayout LVS.
#[allow(unused_variables)] // Stub parameters.
pub fn run_klayout_lvs(gds: &Path, netlist: &Path, deck: &Path, workdir: &Path) -> Result<ToolRun> {
    Err(Refusal::not_implemented("adapters::run_klayout_lvs", "§15"))
}

/// TODO(M3): Run Netgen LVS.
#[allow(unused_variables)] // Stub parameters.
pub fn run_netgen(layout: &Path, schematic: &Path, setup: &Path, workdir: &Path) -> Result<ToolRun> {
    Err(Refusal::not_implemented("adapters::run_netgen", "§15"))
}

/// TODO(M3): Extract parasitics with Magic.
#[allow(unused_variables)] // Stub parameters.
pub fn run_magic_pex(gds: &Path, tech: &Path, workdir: &Path) -> Result<ToolRun> {
    Err(Refusal::not_implemented("adapters::run_magic_pex", "§15"))
}

/// TODO(M3): Run a Yosys synthesis script.
#[allow(unused_variables)] // Stub parameters.
pub fn run_yosys(script: &Path, workdir: &Path) -> Result<ToolRun> {
    Err(Refusal::not_implemented("adapters::run_yosys", "§15"))
}

/// TODO(M3): Run an OpenROAD script.
#[allow(unused_variables)] // Stub parameters.
pub fn run_openroad(script: &Path, workdir: &Path) -> Result<ToolRun> {
    Err(Refusal::not_implemented("adapters::run_openroad", "§15"))
}

/// TODO(M3): Run OpenSTA.
#[allow(unused_variables)] // Stub parameters.
pub fn run_opensta(script: &Path, workdir: &Path) -> Result<ToolRun> {
    Err(Refusal::not_implemented("adapters::run_opensta", "§15"))
}
