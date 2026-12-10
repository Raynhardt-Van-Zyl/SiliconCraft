//! Transistor-level schematics: symbols, wires, labels, hierarchy, ERC and netlisting
//!
//! - Design: DESIGN_SPEC.md §4.1
//! - Milestone: M2
//! - Reuse: Port PCBCraft's schematic model (tangency-labs/pcbcraft crates/engine/src: schematic, wire, nets, net_labels, hierarchy, erc, netlist, sheets) with attribution.
//!
//! **Status: architectural skeleton.** The types below are the proposed design. Every function
//! returns [`Refusal::NotImplemented`] until someone implements it: pick one, read its spec
//! section, and send a PR with tests (CONTRIBUTING.md, "Finding work").
#![allow(unused_variables)] // Stub parameters. Remove once this crate's functions are implemented.

use siliconcraft_database::{CellId, Database, InstanceId, PortDirection, ShapeId, ViewId};
use siliconcraft_geometry::Point;
use siliconcraft_netlist::Netlist;
pub use siliconcraft_refusal::{Refusal, Result};

/// A pin on a symbol.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SymbolPin {
    pub name: String,
    pub at: Point,
    pub direction: PortDirection,
}

/// The symbol view of a cell or device.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Symbol {
    pub cell: CellId,
    pub pins: Vec<SymbolPin>,
}

/// An orthogonal wire.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Wire {
    pub points: Vec<Point>,
}

/// One instance pin on a net.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PinRef {
    pub instance: InstanceId,
    pub pin: String,
}

/// A net found from wires, labels and pins.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SchematicNet {
    pub name: String,
    pub pins: Vec<PinRef>,
}

/// An electrical rule violation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ErcViolation {
    pub rule: String,
    pub message: String,
    pub at: Option<Point>,
}

/// TODO(M2): Nets of a schematic view, from wires, junctions, labels and pins.
pub fn nets(database: &Database, view: ViewId) -> Result<Vec<SchematicNet>> {
    Err(Refusal::not_implemented("schematic::nets", "§4.1"))
}

/// TODO(M2): Netlist a schematic hierarchy for simulation or LVS.
pub fn to_netlist(database: &Database, top: CellId) -> Result<Netlist> {
    Err(Refusal::not_implemented("schematic::to_netlist", "§4.1"))
}

/// TODO(M2): Electrical rule check: floating inputs, shorted outputs, unconnected pins, missing supplies.
pub fn erc(database: &Database, view: ViewId) -> Result<Vec<ErcViolation>> {
    Err(Refusal::not_implemented("schematic::erc", "§4.1"))
}

/// TODO(M2): An orthogonal wire from `from` to `to`.
pub fn route_wire(from: Point, to: Point) -> Result<Wire> {
    Err(Refusal::not_implemented("schematic::route_wire", "§4.1"))
}

/// TODO(M2): Junction points where three or more wire ends meet.
pub fn junctions(wires: &[Wire]) -> Result<Vec<Point>> {
    Err(Refusal::not_implemented("schematic::junctions", "§4.1"))
}

/// TODO(M2): Generate a default symbol from a cell's ports.
pub fn generate_symbol(database: &Database, cell: CellId) -> Result<Symbol> {
    Err(Refusal::not_implemented("schematic::generate_symbol", "§4.1"))
}

/// TODO(M2): Layout shapes that implement a schematic instance, for cross-probing.
pub fn layout_counterparts(database: &Database, schematic: ViewId, instance: InstanceId) -> Result<Vec<ShapeId>> {
    Err(Refusal::not_implemented("schematic::layout_counterparts", "§4.1"))
}
