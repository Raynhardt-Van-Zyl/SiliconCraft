//! Transistor-level schematics: symbols, wires, labels, hierarchy, ERC and netlisting
//!
//! - Design: DESIGN_SPEC.md §4.1, with the stored form in `docs/adr/0003-schematic-representation.md`
//! - Milestone: M2
//! - Reuse: nothing ported. DESIGN_SPEC.md §5.4 names PCBCraft's schematic modules as a source, but
//!   this crate stores wires in the design database and connects them with exact integers.
//!
//! **Status: partly implemented.** Working, with tests: [`nets`], [`junctions`], [`route_wire`],
//! [`erc`], [`erc_hierarchy`], [`symbol`], [`generate_symbol`] and [`to_netlist`], with [`device_table`] and
//! [`device_symbol`] for the devices of a PDK package. [`check_edit`] and the functions beside it decide
//! what an edit may connect, and the engine's session makes the edits. [`layout_counterparts`] returns
//! [`Refusal::NotImplemented`], because nothing stored links a schematic instance to layout shapes
//! (CONTRIBUTING.md, "Finding work").
//!
//! # What connects
//!
//! A node is a wire end, a stored junction dot or an instance pin. At a node, every wire through the
//! point and every pin on it are one net. Nothing else joins by geometry, so two wires that cross
//! without a node stay apart. All comparisons are on integers, over the full coordinate range.
//!
//! A label names the one piece of wire or pin its anchor is on. Pieces with labels of the same text are
//! one net, and a port belongs to the net that carries its name.
//!
//! An edit that is made through this crate's checks connects only what it was asked to connect: see
//! [`check_edit`]. Commands that are run without them can store any drawing, and the readers here refuse
//! what they cannot read.
//!
//! # Names
//!
//! Labels, ports, symbol pins and instances have names of 1 to [`MAX_NAME`] ASCII letters, digits and
//! underscores, compared exactly. Labels and schematic ports do not start with `_`, because nets
//! without a label get names that do. Instance arrays and names such as `d[3:0]` are refused until
//! buses are defined.
//!
//! # Units
//!
//! Schematic coordinates have no physical length. Symbols from [`generate_symbol`] have their pins on
//! multiples of [`PIN_PITCH`]; nothing else needs a grid.

use std::fmt;

use siliconcraft_database::{CellId, Database, Geometry, InstanceId, PortDirection, PortId, Revision, ShapeId, ViewId};
use siliconcraft_geometry::{Coord, Point};
pub use siliconcraft_refusal::{Refusal, Result};

mod device;
mod edit;
mod erc;
mod item;
mod netlisting;
mod nets;
mod read;
mod symbol;
#[cfg(test)]
mod testing;
mod wire;

pub use device::{check_cell_name, check_device_cell, check_placed, device_symbol, device_table};
pub use edit::{Anchor, Asked, Loosened, check_edit, check_symbol_edit, loosened, missing_dots, needs_label, wire_routes};
pub use erc::{ErcHierarchy, ErcObject, ErcReport, ErcRule, ErcStatus, ErcViolation, erc, erc_hierarchy};
pub use item::{Item, check_instance_name, layers};
pub use netlisting::{Device, DeviceLine, DeviceParameter, Element, to_netlist};
pub use nets::nets;
pub use symbol::{generate_symbol, symbol};
pub use wire::{junctions, route_wire};

/// The distance between pins of a generated symbol, which lie on multiples of it.
pub const PIN_PITCH: Coord = 200;
/// The drawn width of a wire. It has no electrical meaning. It is positive and even because bounds,
/// picking and triangles need a path with an outline.
pub const WIRE_WIDTH: Coord = 10;
/// The longest name, in characters.
pub const MAX_NAME: usize = 128;
/// The most instance pins in one schematic view: 2^18.
pub const MAX_PINS_PER_VIEW: usize = 1 << 18;
/// The most instance pins in all the schematics of one netlist: 2^20.
pub const MAX_CONNECTIONS: usize = 1 << 20;

/// A straight horizontal or vertical wire. A bend is two wires that share an end.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct Wire {
    pub from: Point,
    pub to: Point,
}

/// A pin on a symbol.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SymbolPin {
    pub name: String,
    pub at: Point,
    pub direction: PortDirection,
}

/// The symbol of a cell or device.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Symbol {
    pub cell: CellId,
    /// In the order of the ports they belong to.
    pub pins: Vec<SymbolPin>,
    /// Lines and text that are only drawn.
    pub graphics: Vec<Geometry>,
}

/// One pin of one instance.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct PinRef {
    pub instance: InstanceId,
    pub pin: String,
}

/// An instance pin at its place in the schematic.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlacedPin {
    pub pin: PinRef,
    pub at: Point,
    pub direction: PortDirection,
}

/// What a net is called.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NetName {
    /// The text of its labels, or the name of its port.
    Named(String),
    /// A name for a net with no label or port: `_n31_Y` is the net at pin `Y` of instance 31, its lowest
    /// pin, and `_w8` is the net of wire 8, when it has no pin. Identifiers are never reused, so a saved
    /// name never comes to mean another pin or wire. It does go with its pin: after an edit that connects
    /// the pin somewhere else, the name is on another net.
    Generated(String),
    /// Two or more names, sorted. None of them is chosen.
    Conflict(Vec<String>),
}

/// A net of a schematic view.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SchematicNet {
    pub name: NetName,
    /// By instance, then by port of the symbol.
    pub pins: Vec<PlacedPin>,
    /// More than one only in a conflict, because each port brings its own name.
    pub ports: Vec<PortId>,
    /// The wires of the net and the dots and labels that act on it, in id order.
    pub shapes: Vec<ShapeId>,
}

/// Why a label or a dot does nothing.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LooseReason {
    /// No wire or pin is at the label's anchor.
    LabelOnNothing,
    /// The anchor is where two wires cross without connecting, so the label could mean either.
    LabelOnCrossing,
    /// Fewer than two things meet at the dot. The wires along one line count as one, even where they
    /// are drawn in pieces.
    DotJoinsNothing,
}

impl fmt::Display for LooseReason {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::LabelOnNothing => "the label is not on a wire or a pin",
            Self::LabelOnCrossing => "the label is where two unconnected wires cross, so it could name either",
            Self::DotJoinsNothing => "the junction dot joins nothing",
        })
    }
}

/// A label or a dot that does nothing. It is in no net.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Loose {
    pub shape: ShapeId,
    pub at: Point,
    pub reason: LooseReason,
}

/// The nets of one schematic view at one revision (DB-010). They are derived and never stored (DB-007).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Nets {
    pub view: ViewId,
    pub revision: Revision,
    /// By the lowest id among each net's shapes, ports and instances, then by its lowest pin.
    pub nets: Vec<SchematicNet>,
    /// In id order.
    pub loose: Vec<Loose>,
}

/// TODO(M2): Layout shapes that implement a schematic instance, for cross-probing.
///
/// This needs a device match from LVS: nothing stored links an instance to layout shapes. The result
/// also has to change, because a shape id names a shape in a cell and not one placement of it.
#[allow(unused_variables)] // Stub parameters.
pub fn layout_counterparts(database: &Database, schematic: ViewId, instance: InstanceId) -> Result<Vec<ShapeId>> {
    Err(Refusal::not_implemented("schematic::layout_counterparts", "§4.1"))
}

/// Say which object a refusal is about.
fn locate(refusal: Refusal, place: impl fmt::Display) -> Refusal {
    match refusal {
        Refusal::Unsupported { what, reason } => Refusal::unsupported(what, format!("{place}: {reason}")),
        Refusal::Invalid { what, reason } => Refusal::invalid(what, format!("{place}: {reason}")),
        other => other,
    }
}

/// The form in which SPICE compares names.
fn folded(name: &str) -> String {
    name.to_ascii_lowercase()
}

/// Whether simulators read a net name as the ground of the whole netlist.
fn is_ground(name: &str) -> bool {
    name == "0" || name.eq_ignore_ascii_case("gnd")
}

/// A point as text.
fn place(at: Point) -> String {
    format!("({}, {})", at.x, at.y)
}
