//! Circuit netlists: SPICE and CDL parsing and writing, hierarchy and SPICE number syntax
//!
//! - Design: DESIGN_SPEC.md §12.2
//! - Milestone: M2
//!
//! **Status: architectural skeleton.** The types below are the proposed design. Every function
//! returns [`Refusal::NotImplemented`] until someone implements it: pick one, read its spec
//! section, and send a PR with tests (CONTRIBUTING.md, "Finding work").
#![allow(unused_variables)] // Stub parameters. Remove once this crate's functions are implemented.

pub use siliconcraft_refusal::{Refusal, Result};

/// A device instance, by its SPICE element letter (M, Q, R, C, D, L, ...).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DeviceInstance {
    pub name: String,
    pub element: char,
    pub model: String,
    pub terminals: Vec<String>,
    pub parameters: Vec<(String, String)>,
}

/// A subcircuit instance (an X line).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SubcircuitInstance {
    pub name: String,
    pub subcircuit: String,
    pub connections: Vec<String>,
    pub parameters: Vec<(String, String)>,
}

/// A subcircuit definition.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Subcircuit {
    pub name: String,
    pub ports: Vec<String>,
    pub parameters: Vec<(String, String)>,
    pub devices: Vec<DeviceInstance>,
    pub instances: Vec<SubcircuitInstance>,
}

/// A whole netlist.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Netlist {
    pub title: String,
    pub includes: Vec<String>,
    pub subcircuits: Vec<Subcircuit>,
    pub top: Option<String>,
}

/// Netlist syntaxes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Dialect {
    Spice3,
    Ngspice,
    Cdl,
}

/// TODO(M2): Parse a netlist. Unknown cards are refused with their line, never skipped.
pub fn parse(text: &str, dialect: Dialect) -> Result<Netlist> {
    Err(Refusal::not_implemented("netlist::parse", "§12.2"))
}

/// TODO(M2): Write a netlist. Deterministic output.
pub fn write(netlist: &Netlist, dialect: Dialect) -> Result<String> {
    Err(Refusal::not_implemented("netlist::write", "§12.2"))
}

/// TODO(M2): Flatten the hierarchy under `top` into one subcircuit, with hierarchical names.
pub fn flatten(netlist: &Netlist, top: &str) -> Result<Subcircuit> {
    Err(Refusal::not_implemented("netlist::flatten", "§12.2"))
}

/// TODO(M2): Read a SPICE number (`1.5u`, `10MEG`, `3m`: case-insensitive, `M` is milli) as an exact
/// canonical decimal, like `siliconcraft-units` quantities.
pub fn parse_spice_number(text: &str) -> Result<String> {
    Err(Refusal::not_implemented("netlist::parse_spice_number", "§12.2"))
}

/// TODO(M2): Resolve `.param` expressions to canonical decimals.
pub fn resolve_parameters(netlist: &Netlist) -> Result<Netlist> {
    Err(Refusal::not_implemented("netlist::resolve_parameters", "§12.2"))
}
