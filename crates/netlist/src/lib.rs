//! Circuit netlists: SPICE and CDL parsing and writing, hierarchy, parameters and SPICE number syntax
//!
//! - Design: DESIGN_SPEC.md §12.2
//! - Milestone: M2
//!
//! **Status: implemented.** Working, with tests: [`parse`], [`write`](fn@write), [`flatten`](fn@flatten),
//! [`flatten_as_drawn`], [`resolve_parameters`] and [`parse_spice_number`].
//!
//! ```
//! use siliconcraft_netlist::{Dialect, Refusal, TimeFunction, parse, parse_spice_number, resolve_parameters, write};
//!
//! let text = "\
//! RC low-pass
//! .param vdd=1.8
//! V1 in 0 PULSE(0 {vdd} 1n)
//! R1 in out 1meg
//! C1 out 0 0.0123434f
//! .tran 1p 10n
//! .end
//! ";
//! let netlist = resolve_parameters(&parse(text, Dialect::Ngspice)?)?;
//! let function = netlist.devices[0].stimulus.as_ref().and_then(|stimulus| stimulus.function.as_ref());
//! assert!(matches!(function, Some(TimeFunction::Pulse { pulsed, rise: None, .. }) if pulsed == "1.8"));
//! let farads = netlist.devices[2].value.as_deref().unwrap_or_default();
//! assert_eq!(parse_spice_number(farads)?, "0.0000000000000000123434");
//! assert_eq!(parse(&write(&netlist, Dialect::Ngspice)?, Dialect::Ngspice)?, netlist);
//! # Ok::<(), Refusal>(())
//! ```
//!
//! # What is read
//!
//! | Card | Held in | Dialects |
//! | --- | --- | --- |
//! | `M`, `Q`, `R`, `C`, `D`, `L` | [`DeviceInstance`] | all |
//! | `V`, `I` with `DC`, `AC` and `PULSE`, `SIN`, `EXP` or `PWL` | [`DeviceInstance`] with a [`Stimulus`] | SPICE3, ngspice |
//! | `X`, `.subckt`, `.ends` | [`SubcircuitInstance`], [`Subcircuit`] | all |
//! | `.model` | [`Model`] | SPICE3, ngspice |
//! | `.param`, `.include` | [`Netlist`] | all, though SPICE3 itself has no `.param` |
//! | `.global` | [`Netlist::globals`] | ngspice |
//! | `.op`, `.dc`, `.ac`, `.tran`, `.save`, `.ic`, `.nodeset`, `.options` | [`Directive`] | SPICE3, ngspice |
//! | `.temp` | [`Directive`] | ngspice |
//!
//! The case of letters does not matter. **Every other card is refused with its line number**, because
//! [`Netlist`] has no place for it. Among them are nested subcircuits, `.lib`, controlled sources, the source functions
//! `SFFM`, `AM`, `TRNOISE` and `TRRANDOM`, and `DISTOF1`. So are `.control` blocks and `*#` lines, code models and
//! numerical models: they can run programs and write files.
//!
//! Comments and line layout are not kept. Neither is the order in which cards of different kinds are mixed; the
//! order within each list of a [`Netlist`] or [`Subcircuit`] is.
//!
//! # Fields or text
//!
//! What a card says is held in fields, with each value as the text on the card. Text alone would have to be read
//! again by everyone who uses it, and expressions in it would stay unresolved. An option is a name with a text,
//! because SPICE programs have several hundred, and a signal in `.save` is a text. What the fields have no place
//! for is refused, and never kept as a line of text that nobody has checked.
//!
//! # For a simulator
//!
//! - A source is one of the devices. So it is flattened, connected and named like them. A comparison with a layout
//!   meets it there too, and has to refuse or compare it: no source is in a list that such a tool could overlook.
//! - An adapter for a SPICE program can pass the text of [`write`](fn@write) on. It still has to check it: a model or
//!   an option can be more than the program should get.
//! - A solver gets numbers from [`resolve_parameters`] or [`flatten`](fn@flatten) and reads each with
//!   [`parse_spice_number`]. [`TimeFunction`] has the defaults, which need the `step` and `stop` of a
//!   [`Directive::Transient`].
//!
//! # Names
//!
//! Names keep the spelling they have in the text and are compared without regard to ASCII case, so
//! `VDD` and `vdd` are one net. CDL tools differ on case, so a CDL netlist that spells one net or
//! subcircuit two ways is refused.
//!
//! A name is one word of printable ASCII. It has none of `, ; = ( ) { } ' "` and no `//`. It does
//! not start with `*` or `$`, does not end with `$`, `\` or `:`, has no `params:` in it, and is not a lone `/`. Some tool
//! gives each of these a meaning of its own.
//!
//! Only blanks separate the names on a card, and all of them stand before its first parameter. ngspice 42 would leave out the
//! port `b` of `.subckt s a w=1 b` without a word, so that is refused. So is `params:`, by itself or attached to a parameter
//! or a name.
//!
//! # Ground
//!
//! `0` and `gnd` are one net, the ground, in any case of the letters and in every circuit, port or not. [`is_ground`] says
//! whether a name is one of them, and [`net_key`] gives all of them the same key. Other names, such as `gnd!`, `00` and
//! `X1.gnd`, are nets like any other.
//!
//! This is the reading of ngspice 42, which was measured. It replaces the word `gnd` by `0` on every card before it reads
//! the circuit, unless its variable `no_auto_gnd` is set. [`parse`] and [`write`](fn@write) keep the names as they are.
//!
//! What a net `gnd` is depends on the dialect, and a [`Netlist`] does not say which one it was read from:
//!
//! | Dialect | A net `gnd` | What is done |
//! | --- | --- | --- |
//! | ngspice | is the ground | It is read. |
//! | SPICE3 | is an ordinary net, and another one in each subcircuit | It is refused, unless it is a port. |
//! | CDL | is the ground to some tools and an ordinary net to others | It is refused, unless it is a port. |
//!
//! In SPICE3 and CDL a subcircuit with a port `gnd` that also reaches the net `0`, in itself or below, is refused too: it
//! can have two nets there, and would have one here. A netlist that is built in code is taken as one for ngspice.
//!
//! **A port `gnd`** is common in library cells. In ngspice 42 everything on it is on the ground, and the net that an instance
//! connects to it is left open, without a warning. The same goes for a port `0`. What is right depends on the use:
//!
//! - For a simulation, [`flatten`](fn@flatten) refuses an instance that connects such a port to another net than the ground.
//!   The author can only have meant the net, and the simulator would not use it.
//! - For a comparison with a layout, [`flatten_as_drawn`] takes the port as connected to that net. A layout has no names that
//!   join nets by themselves, so for it there is no other reading.
//! - [`ignored_connection`] finds such an instance by the names in the circuit around it, without following that circuit further up.
//! - A port `0` is refused everywhere. No cell has one that means anything else than the ground.
//!
//! ngspice 42 replaces the word in other places as well. A transistor with a model `gnd` stops it, a resistor with one gets a
//! thousandth of an ohm without a warning, and with `.param gnd=3` it takes `{2*(gnd)}` for 0. So a model, a subcircuit and a
//! parameter with that name are refused in ngspice syntax.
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
//!    or has one of `+ - * / ^ % ? < > & | ( )` in it, such as `2*wn`. Only digits with two or more points
//!    between them, such as the `4.8.2` of a model version, are a word. On a model, a calculation that starts with a
//!    number has to be in braces or quotes, because ngspice 42 reads `2*wn` there as 2.
//! 3. The name of a parameter that the circuit sees means that parameter.
//! 4. Anything else is a word, such as the name of a model, and is kept. That makes a misspelt name a
//!    word too, so a word is refused where only a number will do: in a `.param` definition, as the
//!    value of a device, anywhere in a source, for the common numeric parameters of a device (`w`, `l`, `m`,
//!    `nf`, `ad` and so on), for `m` on an instance, for a parameter of an instance whose default is a number, a
//!    calculation or the name of a parameter that is one, in a directive, and in an expression. In a model it is
//!    kept: this crate does not know which parameters of a model are numbers.
//!
//! `.options` is an exception, because ngspice takes `method=gear` as it is even if there is a parameter `gear`: only
//! text in braces or quotes is an expression there, and everything else is kept.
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
//! netlist has to be a decimal within the limits of [`parse_spice_number`]: at most 36 digits, and at most 36
//! after the point. One that is not, such as `1/3`, is refused: any rounding would be this crate's
//! choice, and not the one your simulator makes. A step that needs a numerator or denominator of 2^127 or
//! more is refused, and so is a power that is not a whole number. The number of steps is at most the length
//! of the text.
//!
//! The numbers in an expression have the same limits, so `{1.5e-40*1e40}` is refused. By itself `1.5e-40` is kept
//! as it is written.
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
//! containing circuit has the name, it is undefined in an expression, and by itself it is a word. On a model and on an
//! instance, [`flatten`](fn@flatten) refuses such a word. **One that is a default on a `.subckt` card it keeps**, though
//! ngspice 42 takes the value from the containing circuit there too.
//!
//! `m` on an instance is not a parameter but the number of parallel copies, a whole number above zero.
//! It multiplies the `m` of every device inside, or gives one to a device without. Some simulators show
//! it to the subcircuit as a parameter, so a subcircuit that uses an `m` from outside every subcircuit
//! is refused.
//!
//! # Values that ngspice 42 reads differently
//!
//! Some rules above are not those of ngspice 42. A value is worked out by both, and **refused if they differ**. Then
//! the refusal has the two values and a way to write it that means the same everywhere. What this says of ngspice 42
//! was measured with it.
//!
//! - **A name on an instance that the subcircuit has too.** In `X1 a y inv wp={2*wn}` the `wn` is that of the circuit
//!   with the instance. If `inv` has a parameter `wn` as well, ngspice 42 can take that one, by the order in which it
//!   works out the parameters of `inv`. So each such name is tried with both meanings, in every combination. That
//!   includes the names on the `.param` cards of the subcircuit, a word such as `kind=w`, and `m`. In ngspice 42 a
//!   subcircuit can have an `m` as soon as some instance of it, or one around that, gives one. A parameter that the
//!   instance sets is no such name in its own value, so `wn={wn}` and `wn={2*wn}` are fine. Otherwise use another name:
//!   `.param wn_outer={wn}` and `wp={2*wn_outer}`. A value with more than 8 names whose meanings differ is refused.
//! - **`MIL` in an expression or a parameter.** It is 25.4e-6, and there it is a thousandth to ngspice 42. So `{5mil}`,
//!   `.param l=5mil` and `X1 a y inv l=5mil` are refused, and `{5mil/1mil}` is 5. As a plain number on a device, a
//!   model or a directive it is 25.4e-6 to both. Otherwise write the number without `MIL`. A `.temp` is an exception:
//!   ngspice 42 takes no scale factor there, also not in `0.085k`. It prints a warning and uses 27 degrees Celsius.
//! - **An `m` inside an instance with an `m`.** In ngspice 42 the `m` of an instance replaces every `m` below it,
//!   also if it is 1. In a subcircuit of which only another instance has an `m`, each `m` becomes 1. So
//!   [`flatten`](fn@flatten) refuses an `m=2` inside an instance with `m=3`, on a device or on another instance. A
//!   subcircuit with a parameter `m` below an instance with an `m` gets that value there, and is refused too. Otherwise
//!   pass the number of copies as a parameter: `k=1` on the `.subckt` card, `m={2*k}` on the device, and `k=3` on the
//!   instance. In a subcircuit that has a `k` itself, an instance with `m=2` gets `k={2*k}`.
//! - **An instance without an `m` inside one with an `m`.** ngspice 42 hands the `m` down only if it reads the outer
//!   instance first. If the subcircuits stand before the instances that use them, as is usual, it ignores the `m` for
//!   everything in the inner one. A [`Netlist`] does not have the order of its subcircuits and instances, and
//!   [`write`](fn@write) puts the subcircuits first, so both readings count and [`flatten`](fn@flatten) refuses it if
//!   they differ. Otherwise write `m=1` on the inner instance. An inner subcircuit without any parameters is accepted:
//!   there ngspice 42 hands the `m` down or stops with an error.
//!
//! [`resolve_parameters`] keeps the hierarchy and its multipliers, so it refuses only the first two. Of a subcircuit
//! that is not in the netlist it knows only the parameters that the instance gives.
//!
//! # Which models a circuit sees
//!
//! A model inside a subcircuit is known only there, and hides one of the same name outside. A device in another
//! subcircuit that is placed there does not see it. SPICE3 documents this, and ngspice 42 does it. A model that is
//! not in the netlist is not an error, since it can be in an included file.
//!
//! A device can also use a binned model: `nch` stands for the cards `nch.1`, `nch.2` and so on, of which the
//! simulator picks one by the size of the device.

mod card;
mod directive;
mod expression;
mod flatten;
mod ground;
mod model;
mod number;
mod parse;
mod rational;
mod resolve;
mod scope;
mod shared;
mod source;
mod token;
mod write;

pub use card::is_name;
pub use directive::{Directive, FrequencySpacing, Sweep};
pub use flatten::{flatten, flatten_as_drawn};
pub use ground::{ignored_connection, is_ground, net_key};
pub use model::Model;
pub use number::parse_spice_number;
pub use parse::parse;
pub use resolve::resolve_parameters;
pub use siliconcraft_refusal::{Refusal, Result};
pub use source::{AcStimulus, Stimulus, TimeFunction};
pub use write::write;

/// A device or an independent source, by its SPICE element letter.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DeviceInstance {
    /// The whole name, element letter included: `M1`.
    pub name: String,
    /// The first letter of `name`, in upper case: `M`, `Q`, `R`, `C`, `D`, `L`, `V` or `I`.
    pub element: char,
    /// The nets, in the order the element defines: drain, gate, source and bulk for `M`;
    /// collector, base, emitter and optionally substrate for `Q`; plus and minus for `V` and `I`. The current of
    /// an `I` flows from plus through the source to minus, so it lifts the voltage of minus.
    pub terminals: Vec<String>,
    /// The number or expression given by position: the value of an `R`, `C` or `L`, or the area
    /// factor of a `Q` or `D`.
    pub value: Option<String>,
    /// The model. `R`, `C` and `L` can do without one. In `R1 a b rpoly`, the only word after the nets
    /// is the model, because a value starts as a number does or is an expression in delimiters.
    pub model: Option<String>,
    /// An `I` can have only `m`, and a `V` has none.
    pub parameters: Vec<(String, String)>,
    /// For a `V` or `I`, and for no other element, what it supplies. `value` and `model` are then `None`.
    pub stimulus: Option<Stimulus>,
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
    /// The models that are known only here.
    pub models: Vec<Model>,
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
    /// The nets that `.global` cards name. Each is one net in the whole netlist, wherever a circuit uses it.
    pub globals: Vec<String>,
    /// The models outside every subcircuit, which all of them see.
    pub models: Vec<Model>,
    pub subcircuits: Vec<Subcircuit>,
    /// Devices outside every subcircuit: the main circuit, such as a testbench.
    pub devices: Vec<DeviceInstance>,
    /// Subcircuit instances outside every subcircuit.
    pub instances: Vec<SubcircuitInstance>,
    /// The analyses of the main circuit and what goes with them, in the order of their cards.
    pub directives: Vec<Directive>,
}

/// Netlist syntaxes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Dialect {
    /// The first line is the title. A line starting with `*` is a comment, but one starting with `*#`
    /// is a command that the simulator runs, and is refused if there is a letter or digit in it. The ground is `0`
    /// alone. A net `gnd` is another one, and is refused unless it is a port.
    Spice3,
    /// As [`Spice3`](Self::Spice3), and `;`, `//` or `$` with a blank after it starts a comment
    /// that runs to the end of the line. The marker needs a blank before it. In `.ic`, `.nodeset` and a source,
    /// except for its AC magnitude, the name of a parameter is a value without braces too. The ground is `0` or `gnd`.
    Ngspice,
    /// There is no title line, and sources, `.model`, `.global` and the cards of a [`Directive`] are not read. `/` may
    /// stand between the nets and the subcircuit of an `X` line.
    /// `*.` directives such as `*.PININFO`, and `$` fields such as `$[model]`, carry data this
    /// crate cannot hold and are refused. So is a net `gnd` that is no port, because tools disagree on what it is.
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
