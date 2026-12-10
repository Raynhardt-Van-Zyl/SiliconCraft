//! Digital front end: Verilog reading, elaboration, logic synthesis, Liberty and technology mapping
//!
//! - Design: DESIGN_SPEC.md §4.5
//! - Milestone: M6
//! - Reuse: Yosys (ISC) is the reference, run through `siliconcraft-adapters`.
//!
//! **Status: architectural skeleton.** The types below are the proposed design. Every function
//! returns [`Refusal::NotImplemented`] until someone implements it: pick one, read its spec
//! section, and send a PR with tests (CONTRIBUTING.md, "Finding work").
#![allow(unused_variables)] // Stub parameters. Remove once this crate's functions are implemented.

pub use siliconcraft_refusal::{Refusal, Result};

/// A parsed and elaborated RTL design. Representation is open.
#[derive(Debug, Clone, Default)]
pub struct RtlDesign {
    _todo: (),
}

/// A gate-level netlist of standard cells.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct GateNetlist {
    pub top: String,
    pub cells: Vec<GateInstance>,
    pub nets: Vec<String>,
}

/// One standard-cell instance.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GateInstance {
    pub name: String,
    pub cell: String,
    pub pins: Vec<(String, String)>,
}

/// A Liberty library: timing and power of standard cells. Representation is open.
#[derive(Debug, Clone, Default)]
pub struct Liberty {
    _todo: (),
}

/// TODO(M6): Parse Verilog (and the SystemVerilog subset that is supported, refusing the rest).
pub fn read_verilog(text: &str) -> Result<RtlDesign> {
    Err(Refusal::not_implemented("synthesis::read_verilog", "§4.5"))
}

/// TODO(M6): Elaborate the hierarchy under `top`.
pub fn elaborate(design: &RtlDesign, top: &str) -> Result<RtlDesign> {
    Err(Refusal::not_implemented("synthesis::elaborate", "§4.5"))
}

/// TODO(M6): Technology-independent logic synthesis.
pub fn synthesize(design: &RtlDesign) -> Result<GateNetlist> {
    Err(Refusal::not_implemented("synthesis::synthesize", "§4.5"))
}

/// TODO(M6): Map onto a standard-cell library.
pub fn map(netlist: &GateNetlist, library: &Liberty) -> Result<GateNetlist> {
    Err(Refusal::not_implemented("synthesis::map", "§4.5"))
}

/// TODO(M6): Read a Liberty file.
pub fn read_liberty(text: &str) -> Result<Liberty> {
    Err(Refusal::not_implemented("synthesis::read_liberty", "§4.5"))
}

/// TODO(M6): Write a gate netlist as structural Verilog.
pub fn write_verilog(netlist: &GateNetlist) -> Result<String> {
    Err(Refusal::not_implemented("synthesis::write_verilog", "§4.5"))
}

/// TODO(M6): Formal equivalence of two netlists.
pub fn equivalent(a: &GateNetlist, b: &GateNetlist) -> Result<bool> {
    Err(Refusal::not_implemented("synthesis::equivalent", "§4.5"))
}
