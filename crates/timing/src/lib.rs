//! Static timing analysis: SDC constraints, timing graphs, path reports and parasitic-aware delays
//!
//! - Design: DESIGN_SPEC.md §11.1
//! - Milestone: M6
//! - Reuse: OpenSTA (GPL) is a black-box reference only, through `siliconcraft-adapters`.
//!
//! **Status: architectural skeleton.** The types below are the proposed design. Every function
//! returns [`Refusal::NotImplemented`] until someone implements it: pick one, read its spec
//! section, and send a PR with tests (CONTRIBUTING.md, "Finding work").
#![allow(unused_variables)] // Stub parameters. Remove once this crate's functions are implemented.

use siliconcraft_pex::Parasitics;
pub use siliconcraft_refusal::{Refusal, Result};
use siliconcraft_synthesis::{GateNetlist, Liberty};

/// Timing constraints read from SDC. Representation is open.
#[derive(Debug, Clone, Default)]
pub struct Constraints {
    _todo: (),
}

/// The timing graph of a netlist. Representation is open.
#[derive(Debug, Clone, Default)]
pub struct TimingGraph {
    _todo: (),
}

/// One timing path. Times are whole picoseconds.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TimingPath {
    pub startpoint: String,
    pub endpoint: String,
    pub arrival_ps: i64,
    pub required_ps: i64,
    pub slack_ps: i64,
    pub stages: Vec<String>,
}

/// A timing report.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct TimingReport {
    pub worst_slack_ps: i64,
    pub total_negative_slack_ps: i64,
    pub paths: Vec<TimingPath>,
}

/// TODO(M6): Read SDC constraints, refusing unsupported commands by name.
pub fn read_sdc(text: &str) -> Result<Constraints> {
    Err(Refusal::not_implemented("timing::read_sdc", "§11.1"))
}

/// TODO(M6): Build the timing graph.
pub fn build_graph(netlist: &GateNetlist, library: &Liberty) -> Result<TimingGraph> {
    Err(Refusal::not_implemented("timing::build_graph", "§11.1"))
}

/// TODO(M6): Analyse setup and hold, with parasitics when given.
pub fn analyse(graph: &TimingGraph, constraints: &Constraints, parasitics: Option<&Parasitics>) -> Result<TimingReport> {
    Err(Refusal::not_implemented("timing::analyse", "§11.1"))
}
