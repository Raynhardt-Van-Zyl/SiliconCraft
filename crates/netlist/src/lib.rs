//! Circuit netlists: SPICE and CDL parsing and writing, hierarchy and SPICE number syntax
//!
//! - Design: DESIGN_SPEC.md §12.2
//! - Milestone: M2
//!
//! **Status: partly implemented.** Working, with tests: [`parse`], [`write`](fn@write), [`flatten`] and
//! [`parse_spice_number`]. [`resolve_parameters`] returns [`Refusal::NotImplemented`]: send a PR
//! with tests (CONTRIBUTING.md, "Finding work").
//!
//! # What is read
//!
//! `M`, `Q`, `R`, `C`, `D` and `L` devices, `X` instances, `.subckt`, `.ends`, `.include` and
//! `.end`, in any case. Every other card is refused with its line number, including `.param`,
//! `.model`, `.global`, sources and nested subcircuits, because [`Netlist`] has no place for them.
//! Comments and line layout are not kept. Neither is the order in which includes, subcircuits,
//! devices and instances are mixed; the order within each of those lists is.
//!
//! # Names
//!
//! Names keep the spelling they have in the text and are compared without regard to ASCII case, so
//! `VDD` and `vdd` are one net. CDL tools differ on case, so a CDL netlist that spells one net or
//! subcircuit two ways is refused.
//!
//! A name is one word of printable ASCII. It has none of `, ; = ( ) { } ' "` and no `//`. It does
//! not start with `*` or `$`, does not end with `$`, `\` or `:`, and is not a lone `/`. Some tool gives
//! each of these a meaning of its own.
//!
//! # Values
//!
//! Values and parameters keep their source text. A value is one word, or an expression in braces or
//! single quotes, delimiters included. [`parse_spice_number`] reads a plain number.

mod card;
mod flatten;
mod number;
mod parse;
mod write;

pub use flatten::flatten;
pub use number::parse_spice_number;
pub use parse::parse;
pub use siliconcraft_refusal::{Refusal, Result};
pub use write::write;

/// A device instance, by its SPICE element letter.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DeviceInstance {
    /// The whole name, element letter included: `M1`.
    pub name: String,
    /// The first letter of `name`, in upper case: `M`, `Q`, `R`, `C`, `D` or `L`.
    pub element: char,
    /// The nets, in the order the element defines: drain, gate, source and bulk for `M`;
    /// collector, base, emitter and optionally substrate for `Q`.
    pub terminals: Vec<String>,
    /// The number or expression given by position: the value of an `R`, `C` or `L`, or the area
    /// factor of a `Q` or `D`.
    pub value: Option<String>,
    /// The model. `R`, `C` and `L` can do without one. In `R1 a b rpoly`, the only word after the nets
    /// is the model, because a value starts as a number does or is an expression in delimiters.
    pub model: Option<String>,
    pub parameters: Vec<(String, String)>,
}

/// A subcircuit instance (an X line).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SubcircuitInstance {
    /// The whole name, `X` included: `X1`.
    pub name: String,
    pub subcircuit: String,
    /// One net for each port of the subcircuit, in port order.
    pub connections: Vec<String>,
    pub parameters: Vec<(String, String)>,
}

/// A subcircuit definition.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Subcircuit {
    pub name: String,
    pub ports: Vec<String>,
    /// Parameters with their default values.
    pub parameters: Vec<(String, String)>,
    pub devices: Vec<DeviceInstance>,
    pub instances: Vec<SubcircuitInstance>,
}

/// A whole netlist.
///
/// Netlist text does not name a top subcircuit, so there is no field for one: callers pass the top
/// to the functions that need it.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Netlist {
    /// The first line of a SPICE netlist. CDL has none.
    pub title: String,
    /// The files named by `.include`, which are not opened.
    pub includes: Vec<String>,
    pub subcircuits: Vec<Subcircuit>,
    /// Devices outside every subcircuit: the main circuit, such as a testbench.
    pub devices: Vec<DeviceInstance>,
    /// Subcircuit instances outside every subcircuit.
    pub instances: Vec<SubcircuitInstance>,
}

/// Netlist syntaxes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Dialect {
    /// The first line is the title. A line starting with `*` is a comment, but one starting with `*#`
    /// is a command that the simulator runs, and is refused if there is a letter or digit in it.
    Spice3,
    /// As [`Spice3`](Self::Spice3), and `;`, `//` or `$` with a blank after it starts a comment
    /// that runs to the end of the line. The marker needs a blank before it.
    Ngspice,
    /// There is no title line. `/` may stand between the nets and the subcircuit of an `X` line.
    /// `*.` directives such as `*.PININFO`, and `$` fields such as `$[model]`, carry data this
    /// crate cannot hold and are refused.
    Cdl,
}

/// TODO(M2): Resolve `.param` expressions to canonical decimals.
#[allow(unused_variables)] // Stub parameter.
pub fn resolve_parameters(netlist: &Netlist) -> Result<Netlist> {
    Err(Refusal::not_implemented("netlist::resolve_parameters", "§12.2"))
}

/// The form in which names are compared.
fn folded(name: &str) -> String {
    name.to_ascii_lowercase()
}

/// Report a refusal under the public function that was called, with the place it applies to.
fn locate(refusal: Refusal, what: &'static str, place: &str) -> Refusal {
    match refusal {
        Refusal::Unsupported { reason, .. } => Refusal::unsupported(what, format!("{place}: {reason}")),
        Refusal::Invalid { reason, .. } => Refusal::invalid(what, format!("{place}: {reason}")),
        other => other,
    }
}
