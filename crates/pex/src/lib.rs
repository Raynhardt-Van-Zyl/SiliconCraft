//! Parasitics of a layout: SPEF reading and writing, back-annotation, and extraction
//!
//! - Design: DESIGN_SPEC.md §4.4, §12.1
//! - Milestone: M3-M5
//!
//! **Status:** [`read_spef`], [`write_spef`] and [`back_annotate`] work, and so does [`extract`] for the capacitance of
//! wires to the substrate. The resistance of wires and the capacitance between them are not extracted. [`lumped`] turns
//! the values into SPEF.
//!
//! # What is extracted
//!
//! The package declares two values for a layer: the capacitance to the substrate for each um2 of area and for each um of
//! outline ([`siliconcraft_pdk::WireCapacitance`]). For each net, the value of its wire on that layer is
//!
//! ```text
//! C = area × area value + edge × edge value
//! ```
//!
//! The area and the edge are those of the merged layer, so shapes that overlap, abut or are drawn twice count once, and the
//! seam between two shapes is no edge. A hole is no area, and its outline counts. Pieces that only meet at a point keep all
//! their edges. The value of a net is the sum over its layers. Everything is calculated in whole numbers, and nothing is
//! rounded: with 40 aF/um2 and 40 aF/um, a line of 1000 by 100 nm has 4 aF + 88 aF = 0.092 fF.
//!
//! **Transistors.** The part of a gate over active belongs to the transistor, whose model has its capacitance. What counts of
//! a gate is its area outside active and the outline whose inner side is outside active. So the line where it enters active
//! is no edge. Source, drain and taps count nothing, because their junctions belong to the model too, and neither do
//! contacts, vias and wells. A gate of 130 by 1400 nm over 1000 nm of active leaves two ends with 52,000 nm2 and 1,060 nm.
//!
//! **What the number is.** It is the capacitance of each wire as if it were alone above the substrate. It shows which nets
//! have the most wire and roughly what the wires cost. **It is neither an upper nor a lower bound.** The real capacitance can
//! be higher, because wires beside, over and under a wire add coupling that is not counted. It can be lower too, because such
//! wires shield each other from the substrate, and because two layers of one net above each other are both counted in full.
//! [`LayerWire::overlapped_nm2`] says how much of a wire has another conductor over or under it.
//!
//! The same values serve every process corner and temperature.
//!
//! # What SPEF is read
//!
//! The header, `*NAME_MAP`, `*POWER_NETS`, `*GROUND_NETS`, `*PORTS` and `*D_NET` with its `*CONN`,
//! `*CAP` and `*RES` sections (IEEE 1481). Every other statement is refused with its line number,
//! including `*R_NET`, `*INDUC`, `*DEFINE`, `*PHYSICAL_PORTS` and `*VARIATION_PARAMETERS`. So is a
//! value with three corners, such as `1:2:3`, because choosing one of them is not up to a reader.
//!
//! The name map is expanded, and neither it nor comments are kept.
//!
//! # Values
//!
//! Values are canonical decimals, the form `siliconcraft-units` quantities use: at most 36 digits with
//! 18 of them after the point. Nothing is rounded. Resistance is in ohms, capacitance in femtofarads and
//! time in picoseconds, whatever units the file declares. In farads, 18 places would stop at 1 aF, and
//! extracted capacitors need more. Negative values and zeros are kept as they are.
//!
//! # Names
//!
//! A [`Name`] keeps the spelling of SPEF, where some characters have a role: with the usual header,
//! `a/b[3]` is bit 3 of `b` in `a`, and `a\/b` is one name with a slash in it. There is a backslash
//! before each character other than letters, digits, `_`, the divider and the bus delimiters. `a-b`
//! in a file is held as `a\-b`, which is the same name. Names are at most 4096 bytes long and keep their
//! case.

mod annotate;
mod check;
mod decimal;
mod extract;
mod lumped;
mod names;
mod read;
mod write;

use std::sync::Arc;

pub use annotate::{Annotated, TotalDifference, back_annotate};
pub use extract::{LayerWire, NetWires, Wires, declared_capacitances, extract};
pub use lumped::lumped;
pub use read::read_spef;
pub use siliconcraft_refusal::{Refusal, Result};
pub use write::write_spef;

/// A name in SPEF spelling, as the crate documentation describes. It is shared, so that a million
/// references to one net take one copy of its text.
pub type Name = Arc<str>;

/// What to extract.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    CapacitanceOnly,
    ResistanceCapacitance,
}

/// The parasitics of a design: the contents of a SPEF file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Parasitics {
    pub header: Header,
    pub power_nets: Vec<Name>,
    pub ground_nets: Vec<Name>,
    /// The ports of the design. [`NetParasitics::connections`] says which net each one is on.
    pub ports: Vec<Port>,
    pub nets: Vec<NetParasitics>,
}

/// The header of a SPEF file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Header {
    /// The version of the standard, such as `IEEE 1481-1999`. It is not interpreted.
    pub standard: String,
    pub design: String,
    /// The date as text. [`write_spef`] writes this one and never the date of the day.
    pub date: String,
    pub vendor: String,
    pub program: String,
    pub program_version: String,
    /// Notes on how the values were made, such as `PIN_CAP NONE`. They are not interpreted.
    pub design_flow: Vec<String>,
    /// What stands between the levels of hierarchy in a name: `.`, `/`, `:` or `|`.
    pub divider: char,
    /// What stands between an instance and its pin, or a net and its node: `.`, `/`, `:` or `|`.
    pub delimiter: char,
    /// What stands around a bus index, such as `[]`, or before it, such as `[`.
    pub bus_delimiters: String,
    /// The units of the text. The values in [`Parasitics`] do not depend on them.
    pub time: Scale,
    pub capacitance: Scale,
    pub resistance: Scale,
    pub inductance: Scale,
}

impl Header {
    /// A header for `design` without a date or a vendor, in the units [`Parasitics`] uses.
    pub fn new(design: impl Into<String>) -> Self {
        let one = |unit| Scale { multiplier: "1".into(), unit };
        Self {
            standard: "IEEE 1481-1999".into(),
            design: design.into(),
            date: String::new(),
            vendor: String::new(),
            program: "SiliconCraft".into(),
            program_version: env!("CARGO_PKG_VERSION").into(),
            design_flow: vec![String::new()],
            divider: '/',
            delimiter: ':',
            bus_delimiters: "[]".into(),
            time: one(Unit::Picosecond),
            capacitance: one(Unit::Femtofarad),
            resistance: one(Unit::Ohm),
            inductance: one(Unit::Henry),
        }
    }
}

/// The unit of the numbers in a SPEF file: `*C_UNIT 0.5 PF` makes 3 mean 1.5 pF.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Scale {
    /// A positive canonical decimal.
    pub multiplier: String,
    pub unit: Unit,
}

/// The units that a SPEF header can name.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Unit {
    Nanosecond,
    Picosecond,
    Picofarad,
    Femtofarad,
    Ohm,
    Kiloohm,
    Henry,
    Millihenry,
    Microhenry,
}

/// Which way a signal goes, seen from the design for a port and from the instance for a pin.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Direction {
    Input,
    Output,
    Bidirectional,
}

/// A port of the design.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Port {
    pub name: Name,
    pub direction: Direction,
    pub attributes: Attributes,
}

/// What a file may add to a port or a connection.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Attributes {
    pub coordinates: Option<Coordinates>,
    /// The capacitance of the port or pin itself, in femtofarads.
    pub load: Option<String>,
    pub slew: Option<Slew>,
    /// The cell that drives the port, or that the pin belongs to.
    pub cell: Option<Name>,
}

/// A position, as the file gives it: a SPEF header does not declare a unit of length.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Coordinates {
    pub x: String,
    pub y: String,
}

/// The transition times at a port or pin, in picoseconds.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Slew {
    pub rise: String,
    pub fall: String,
    /// The two thresholds between which the times are measured, if the file gives them.
    pub thresholds: Option<(String, String)>,
}

/// The parasitics of one net: a `*D_NET` section.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NetParasitics {
    pub net: Name,
    /// The total that the file states, in femtofarads. It may differ from the sum of `capacitors`,
    /// for example because it counts the pins too. Both are kept as they are: see
    /// [`listed_capacitance`](Self::listed_capacitance).
    pub total_capacitance: String,
    /// The number after `*V`, which says how sure the router was of the route.
    pub routing_confidence: Option<u64>,
    /// The ports and pins on the net.
    pub connections: Vec<Connection>,
    /// Where the internal nodes are, by index, if the file says so.
    pub locations: Vec<(u64, Coordinates)>,
    pub capacitors: Vec<Capacitor>,
    pub resistors: Vec<Resistor>,
}

/// A port or pin on a net.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Connection {
    /// A [`Node::Port`] or a [`Node::Pin`]. Each appears once in all of [`Parasitics::nets`].
    pub node: Node,
    pub direction: Direction,
    pub attributes: Attributes,
}

/// A place in the RC network of a net.
///
/// The text `x:1` can mean node 1 of net `x` or pin `1` of instance `x`. It is the pin if a `*CONN`
/// section anywhere in the file has it, and else the node.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum Node {
    /// A port of the design.
    Port(Name),
    /// A pin of an instance.
    Pin { instance: Name, pin: Name },
    /// A numbered node inside a net.
    Internal { net: Name, index: u64 },
}

/// A capacitor, in femtofarads.
///
/// SPEF lists a capacitor between two nets under both of them, and so does [`Parasitics`]: each net
/// has all the capacitors that touch it, and one of the two nodes is on the net. A sum over all nets
/// counts such a capacitor twice. [`back_annotate`] pairs the two and adds it once.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Capacitor {
    pub id: u64,
    pub node: Node,
    /// The other end, or `None` for a capacitor to ground.
    pub to: Option<Node>,
    pub value: String,
}

/// A resistor between two nodes of one net, in ohms.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Resistor {
    pub id: u64,
    pub a: Node,
    pub b: Node,
    pub value: String,
}

impl NetParasitics {
    /// The exact sum of `capacitors` in femtofarads, to compare with `total_capacitance`.
    ///
    /// A sum of 1.7e20 fF or more is refused as an overflow.
    pub fn listed_capacitance(&self) -> Result<String> {
        decimal::sum(self.capacitors.iter().map(|capacitor| capacitor.value.as_str()), "pex::NetParasitics::listed_capacitance")
    }
}

/// The exact sum of capacitances, each a canonical decimal in femtofarads. A sum of 1.7e20 fF or more is refused as an
/// overflow.
pub fn sum_capacitances<'a>(values: impl IntoIterator<Item = &'a str>) -> Result<String> {
    decimal::sum(values.into_iter(), "pex::sum_capacitances")
}

/// Report a refusal under the public function that was called, with the place it applies to.
fn locate(refusal: Refusal, what: &'static str, place: &str) -> Refusal {
    match refusal {
        Refusal::Unsupported { reason, .. } => Refusal::unsupported(what, format!("{place}: {reason}")),
        Refusal::Invalid { reason, .. } => Refusal::invalid(what, format!("{place}: {reason}")),
        // An overflow has no room for the place.
        Refusal::Overflow { .. } => Refusal::unsupported(what, format!("{place}: a sum has too many digits to be exact")),
        other => other,
    }
}
