//! Circuit netlists: SPICE and CDL parsing and writing, hierarchy, parameters and SPICE number syntax
//!
//! - Design: DESIGN_SPEC.md §12.2
//! - Milestone: M2
//!
//! **Status: implemented.** Working, with tests: [`parse`], [`write`](fn@write), [`flatten`](fn@flatten),
//! [`resolve_parameters`] and [`parse_spice_number`].
//!
//! # What is read
//!
//! `M`, `Q`, `R`, `C`, `D` and `L` devices, `X` instances, `.subckt`, `.ends`, `.param`, `.include`
//! and `.end`, in any case. Every other card is refused with its line number, including `.model`,
//! `.global`, sources and nested subcircuits, because [`Netlist`] has no place for them. `.param` is
//! read in every dialect, though SPICE3 itself has none. Comments and line layout are not kept. Neither
//! is the order in which includes, parameters, subcircuits, devices and instances are mixed; the order
//! within each of those lists is.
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
//!
//! [`resolve_parameters`] and [`flatten`](fn@flatten) tell values apart like this, in this order:
//!
//! 1. Text that is a SPICE number is that number, and keeps its spelling.
//! 2. Text in braces or quotes is an expression. So is text without them that starts as a number does
//!    or has one of `+ - * / ^ % ? < > & | ( )` in it, such as `2*wn`.
//! 3. The name of a parameter that the circuit sees means that parameter.
//! 4. Anything else is a word, such as the name of a model, and is kept. That makes a misspelt name a
//!    word too, so a word is refused where only a number will do: in a `.param` definition, as the
//!    value of a device, for the common numeric parameters of a device (`w`, `l`, `m`, `nf`, `ad` and
//!    so on), for `m` on an instance, for a parameter of an instance whose default is a number, a
//!    calculation or the name of a parameter that is one, and in an expression.
//!
//! The model in `R1 a b rval` is refused if `rval` is a parameter, because some simulators take it as
//! the value. The model of an `M`, `Q` or `D` is always a name, even if a parameter has the same one.
//!
//! # Expressions
//!
//! ```text
//! sum     = product { ( "+" | "-" ) product }
//! product = signed { ( "*" | "/" ) signed }
//! signed  = { "+" | "-" } power
//! power   = atom [ "**" { "+" | "-" } atom ]
//! atom    = number | name | "(" sum ")" | "{" sum "}"
//! ```
//!
//! So `**` applies before a sign, a sign before `*` and `/`, and those before `+` and `-`. Operators of
//! equal rank apply from the left. A number is a SPICE number, scale factor included. A name has
//! letters, digits and `_`, does not start with a digit, and is compared without regard to case. Blanks
//! may stand between all of these. Parentheses and braces nest up to 100 deep, counting the braces around
//! the whole.
//!
//! Functions, `? :`, comparisons, logic, `%` and `\` are refused by name. So is what simulators read in
//! different ways: `^`, which is a power or an exclusive or; `-a**b` and `a**b**c`, which need
//! parentheses; `0**0`; and an odd power of a negative number.
//!
//! # Exact results
//!
//! Expressions are worked out as fractions, so `{w/3*3}` is exactly `w`. Only a result that goes into a
//! netlist has to be a decimal, with at most 36 digits and 18 fractional places as in
//! `siliconcraft-units`. One that is not, such as `1/3`, is refused: any rounding would be this crate's
//! choice, and not the one your simulator makes. A product of two lengths fits when both are whole
//! nanometres. A step that needs a numerator or denominator of 2^127 or more is refused, and so is a
//! power that is not a whole number. The number of steps is at most the length of the text.
//!
//! The numbers in an expression have the limits of [`parse_spice_number`], so `{1.6e-19*1e19}` is
//! refused. By itself `1.6e-19` is kept as it is written.
//!
//! # Which parameters a circuit sees
//!
//! - The main circuit sees the `.param` definitions outside every subcircuit.
//! - A subcircuit sees the parameters on its `.subckt` card, its own `.param` definitions, and those
//!   outside every subcircuit, which its own hide. Nothing outside sees what it defines.
//! - An instance can set the parameters on the `.subckt` card. Its values are worked out in the circuit
//!   that contains the instance. The other parameters keep their defaults, which are worked out for
//!   each instance: with `wn=1u wp={2*wn}`, an instance with `wn=2u` has a `wp` of 4u.
//! - The order of definitions does not matter. `w={w}` on a `.subckt` card is a definition in terms of
//!   itself, and is refused.
//!
//! An inner parameter hides an outer one in ngspice, and in HSPICE with `.option parhier=local`. By
//! default HSPICE does the opposite, so a netlist that relies on that comes to other values here.
//!
//! A subcircuit does not see the parameters of the circuits that contain it. Some simulators show them,
//! so a name that could mean one of those or one outside every subcircuit is refused. If only a
//! containing circuit has the name, it is undefined in an expression, and by itself it is a word.
//!
//! `m` on an instance is not a parameter but the number of parallel copies, a whole number above zero.
//! It multiplies the `m` of every device inside, or gives one to a device without. Some simulators show
//! it to the subcircuit as a parameter, so a subcircuit that uses an `m` from outside every subcircuit
//! is refused.

mod card;
mod expression;
mod flatten;
mod number;
mod parse;
mod rational;
mod resolve;
mod scope;
mod write;

pub use card::is_name;
pub use flatten::flatten;
pub use number::parse_spice_number;
pub use parse::parse;
pub use resolve::resolve_parameters;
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
    /// The parameters on the `.subckt` card with their default values. An instance can set them.
    pub parameters: Vec<(String, String)>,
    /// The parameters that `.param` cards inside the subcircuit define. An instance cannot set them.
    pub local_parameters: Vec<(String, String)>,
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
    /// The parameters that `.param` cards outside every subcircuit define.
    pub parameters: Vec<(String, String)>,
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

/// The form in which names are compared.
fn folded(name: &str) -> String {
    name.to_ascii_lowercase()
}

/// Text to quote in a refusal, cut short if it is long: many refusals may quote the same text.
fn brief(text: &str) -> String {
    match text.char_indices().nth(60) {
        Some((end, _)) => format!("{:?}...", &text[..end]),
        None => format!("{text:?}"),
    }
}

/// Report a refusal under the public function that was called, with the place it applies to. An empty
/// place adds nothing.
fn locate(refusal: Refusal, what: &'static str, place: &str) -> Refusal {
    let place = if place.is_empty() { String::new() } else { format!("{place}: ") };
    match refusal {
        Refusal::Unsupported { reason, .. } => Refusal::unsupported(what, format!("{place}{reason}")),
        Refusal::Invalid { reason, .. } => Refusal::invalid(what, format!("{place}{reason}")),
        other => other,
    }
}
