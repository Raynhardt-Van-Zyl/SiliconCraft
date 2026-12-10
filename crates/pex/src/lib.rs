//! Parasitic extraction: wire resistance and capacitance, SPEF output and back-annotation
//!
//! - Design: DESIGN_SPEC.md §4.4
//! - Milestone: M3-M5
//!
//! **Status: architectural skeleton.** The types below are the proposed design. Every function
//! returns [`Refusal::NotImplemented`] until someone implements it: pick one, read its spec
//! section, and send a PR with tests (CONTRIBUTING.md, "Finding work").
#![allow(unused_variables)] // Stub parameters. Remove once this crate's functions are implemented.

use siliconcraft_database::{Database, ViewId};
use siliconcraft_netlist::Netlist;
use siliconcraft_pdk::Technology;
pub use siliconcraft_refusal::{Refusal, Result};

/// What to extract.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    CapacitanceOnly,
    ResistanceCapacitance,
}

/// One parasitic element between two nodes; values are canonical decimals in ohms or farads.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Element {
    pub a: String,
    pub b: String,
    pub value: String,
}

/// The parasitics of one net.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NetParasitics {
    pub net: String,
    pub total_capacitance: String,
    pub resistors: Vec<Element>,
    pub capacitors: Vec<Element>,
}

/// Extracted parasitics of a cell.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Parasitics {
    pub nets: Vec<NetParasitics>,
}

/// TODO(M3-M5): Extract parasitics from layout.
pub fn extract(database: &Database, view: ViewId, technology: &Technology, mode: Mode) -> Result<Parasitics> {
    Err(Refusal::not_implemented("pex::extract", "§4.4"))
}

/// TODO(M3-M5): Write SPEF.
pub fn write_spef(parasitics: &Parasitics, design: &str) -> Result<String> {
    Err(Refusal::not_implemented("pex::write_spef", "§4.4"))
}

/// TODO(M3-M5): Read SPEF.
pub fn read_spef(text: &str) -> Result<Parasitics> {
    Err(Refusal::not_implemented("pex::read_spef", "§4.4"))
}

/// TODO(M3-M5): Add parasitics to a netlist for post-layout simulation.
pub fn back_annotate(netlist: &Netlist, parasitics: &Parasitics) -> Result<Netlist> {
    Err(Refusal::not_implemented("pex::back_annotate", "§4.4"))
}
