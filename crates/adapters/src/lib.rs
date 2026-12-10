//! External tools run as separate, version-pinned processes: ngspice, KLayout, Netgen, Magic, Yosys, OpenROAD, OpenSTA
//!
//! - Design: DESIGN_SPEC.md §15
//! - Milestone: M3
//! - Reuse: Tools are run, never linked or ported: several are GPL (AGENTS.md). Inputs, outputs, versions and logs are recorded for reproducibility.
//!
//! **Status: architectural skeleton.** The types below are the proposed design. Every function
//! returns [`Refusal::NotImplemented`] until someone implements it: pick one, read its spec
//! section, and send a PR with tests (CONTRIBUTING.md, "Finding work").
#![allow(unused_variables)] // Stub parameters. Remove once this crate's functions are implemented.

use siliconcraft_netlist::Netlist;
pub use siliconcraft_refusal::{Refusal, Result};
use siliconcraft_waveform::WaveformSet;
use std::path::{Path, PathBuf};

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

/// A detected tool.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ToolVersion {
    pub tool: Tool,
    pub version: String,
    pub executable: PathBuf,
}

/// A record of one run, kept with the results it produced.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ToolRun {
    pub tool: ToolVersion,
    pub arguments: Vec<String>,
    pub inputs: Vec<(PathBuf, String)>,
    pub outputs: Vec<PathBuf>,
    pub exit_code: i32,
    pub log: String,
}

/// TODO(M3): Find a tool and read its version.
pub fn detect(tool: Tool) -> Result<ToolVersion> {
    Err(Refusal::not_implemented("adapters::detect", "§15"))
}

/// TODO(M3): Simulate with ngspice.
pub fn run_ngspice(netlist: &Netlist, workdir: &Path) -> Result<(Vec<WaveformSet>, ToolRun)> {
    Err(Refusal::not_implemented("adapters::run_ngspice", "§15"))
}

/// TODO(M3): Run a KLayout DRC deck on a GDS file; returns the report database path in the run's outputs.
pub fn run_klayout_drc(gds: &Path, deck: &Path, workdir: &Path) -> Result<ToolRun> {
    Err(Refusal::not_implemented("adapters::run_klayout_drc", "§15"))
}

/// TODO(M3): Run KLayout LVS.
pub fn run_klayout_lvs(gds: &Path, netlist: &Path, deck: &Path, workdir: &Path) -> Result<ToolRun> {
    Err(Refusal::not_implemented("adapters::run_klayout_lvs", "§15"))
}

/// TODO(M3): Run Netgen LVS.
pub fn run_netgen(layout: &Path, schematic: &Path, setup: &Path, workdir: &Path) -> Result<ToolRun> {
    Err(Refusal::not_implemented("adapters::run_netgen", "§15"))
}

/// TODO(M3): Extract parasitics with Magic.
pub fn run_magic_pex(gds: &Path, tech: &Path, workdir: &Path) -> Result<ToolRun> {
    Err(Refusal::not_implemented("adapters::run_magic_pex", "§15"))
}

/// TODO(M3): Run a Yosys synthesis script.
pub fn run_yosys(script: &Path, workdir: &Path) -> Result<ToolRun> {
    Err(Refusal::not_implemented("adapters::run_yosys", "§15"))
}

/// TODO(M3): Run an OpenROAD script.
pub fn run_openroad(script: &Path, workdir: &Path) -> Result<ToolRun> {
    Err(Refusal::not_implemented("adapters::run_openroad", "§15"))
}

/// TODO(M3): Run OpenSTA.
pub fn run_opensta(script: &Path, workdir: &Path) -> Result<ToolRun> {
    Err(Refusal::not_implemented("adapters::run_opensta", "§15"))
}
