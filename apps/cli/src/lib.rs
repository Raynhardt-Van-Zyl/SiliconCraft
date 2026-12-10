//! The command line: every workflow headless and scriptable (MVP step 11)
//!
//! - Design: DESIGN_SPEC.md §19
//! - Milestone: M0
//!
//! **Status: architectural skeleton.** The types below are the proposed design. Every function
//! returns [`Refusal::NotImplemented`] until someone implements it: pick one, read its spec
//! section, and send a PR with tests (CONTRIBUTING.md, "Finding work").
#![allow(unused_variables)] // Stub parameters. Remove once this crate's functions are implemented.

pub use siliconcraft_refusal::{Refusal, Result};
use std::path::PathBuf;

/// A CLI command.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CliCommand {
    New { dir: PathBuf, pdk: Option<PathBuf> },
    Info { dir: PathBuf },
    ImportGds { dir: PathBuf, file: PathBuf },
    ExportGds { dir: PathBuf, cell: String, file: PathBuf },
    Drc { dir: PathBuf, cell: String },
    Lvs { dir: PathBuf, cell: String },
    Simulate { dir: PathBuf, testbench: String },
    Tools,
}

/// TODO(M0): Parse arguments. Every command has `--json` output for scripts and agents.
pub fn parse_args(args: &[String]) -> Result<CliCommand> {
    Err(Refusal::not_implemented("cli::parse_args", "§19"))
}

/// TODO(M0): Run a parsed command.
pub fn execute(command: &CliCommand) -> Result<()> {
    Err(Refusal::not_implemented("cli::execute", "§19"))
}

/// TODO(M0): Parse and run.
pub fn run(args: &[String]) -> Result<()> {
    Err(Refusal::not_implemented("cli::run", "§19"))
}
