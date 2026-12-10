//! Layout versus schematic: device extraction, netlist reduction and graph comparison
//!
//! - Design: DESIGN_SPEC.md §4.4
//! - Milestone: M3
//!
//! **Status: architectural skeleton.** The types below are the proposed design. Every function
//! returns [`Refusal::NotImplemented`] until someone implements it: pick one, read its spec
//! section, and send a PR with tests (CONTRIBUTING.md, "Finding work").
#![allow(unused_variables)] // Stub parameters. Remove once this crate's functions are implemented.

use siliconcraft_database::{Database, Provenance, ViewId};
use siliconcraft_netlist::Netlist;
use siliconcraft_pdk::Technology;
pub use siliconcraft_refusal::{Refusal, Result};

/// One difference between layout and schematic.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Mismatch {
    MissingDevice { name: String },
    ExtraDevice { name: String },
    Net { schematic: String, layout: String },
    Parameter { device: String, parameter: String, schematic: String, layout: String },
    Port { name: String },
}

/// The result of an LVS run.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LvsReport {
    pub matched: bool,
    pub mismatches: Vec<Mismatch>,
    pub provenance: Provenance,
}

/// TODO(M3): Recognise devices in layout geometry and netlist them.
pub fn extract_netlist(database: &Database, view: ViewId, technology: &Technology) -> Result<Netlist> {
    Err(Refusal::not_implemented("lvs::extract_netlist", "§4.4"))
}

/// TODO(M3): Merge parallel and series devices the way the PDK's LVS rules allow.
pub fn reduce(netlist: &Netlist, technology: &Technology) -> Result<Netlist> {
    Err(Refusal::not_implemented("lvs::reduce", "§4.4"))
}

/// TODO(M3): Compare two netlists by graph isomorphism, with parameter tolerances.
pub fn compare(layout: &Netlist, schematic: &Netlist, top: &str) -> Result<LvsReport> {
    Err(Refusal::not_implemented("lvs::compare", "§4.4"))
}
