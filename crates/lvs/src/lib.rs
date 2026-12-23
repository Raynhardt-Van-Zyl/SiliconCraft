//! Layout versus schematic: device extraction, netlist reduction and graph comparison
//!
//! - Design: DESIGN_SPEC.md §4.4, §16.1 and §16.3
//! - Milestones: M3 and M5
//!
//! **Status: partly implemented.** Working, with tests: [`compare`] and [`reduce`].
//! [`extract_netlist`] returns [`Refusal::NotImplemented`]: send a PR with tests (CONTRIBUTING.md,
//! "Finding work"). Results have not been compared with a reference tool.
//!
//! # What a match means
//!
//! [`Verdict::Matched`] carries a one-to-one [`Mapping`] of devices and nets. A separate check walks
//! every device under that mapping before it is reported. A match covers what the two netlists say, not
//! the layout they came from, and the [`LvsReport`] holds the options and default parameters it depends on.
//!
//! # What corresponds
//!
//! - Names of devices and of nets inside the circuit are free. Names, models and words used as values
//!   are compared without regard to ASCII case.
//! - Ports correspond by name, in any order. So do nets that a `.global` card of either side names, and those
//!   named `0`, `gnd` or ending in `!`, which some tools make global. A name that only one side has is a
//!   mismatch, and so is a side without ports when the other has some. If neither side has ports or such nets,
//!   connections alone decide.
//! - The source and drain of an `M` are interchangeable, and so are the two ends of an `R` or `C`. Every other
//!   terminal has its own role, including both ends of an `L` or `D`.
//! - When a transistor is turned around, the parameters of its drain are compared with those of the source:
//!   `ad` with `as`, `pd` with `ps`, `nrd` with `nrs`, `rbdb` with `rbsb`, `rbpd` with `rbps`, `rdc` with `rsc`,
//!   `pdbcp` with `psbcp`, `abdrain` with `absource`, `lsdrain` with `lssource`, `lgdrain` with `lgsource`,
//!   `adej` with `asej`, `pdej` with `psej`, `adeo` with `aseo`, `pdeo` with `pseo`, `covd` with `covs` and `cgdp`
//!   with `cgsp`.
//! - A device with `ic`, `icvds`, `icvgs`, `icvbs`, `vc1`, `geo`, `geomod`, `rgeomod`, `min` or `minz` is not turned
//!   around, because these tell its ends apart, unless the caller ignores them. Any other parameter is taken
//!   to describe the whole device.
//! - The bulk of an `M` is a terminal like any other: it has to be on the corresponding net. So does the
//!   substrate of a `Q`, and one with a substrate terminal does not match one without.
//! - Models correspond by name alone. What their `.model` cards say is not compared. A model inside a subcircuit is
//!   refused, because its name means nothing outside it.
//! - An independent source is refused, because no layout has one.
//!
//! # Subcircuits
//!
//! Both sides are flattened by [`flatten`](siliconcraft_netlist::flatten) first, which gives every device the
//! values of its own instance.
//!
//! - Only what reaches a device counts. The sides may divide the circuit into other subcircuits, call their
//!   parameters something else, and come to a value by other defaults, `.param` definitions and expressions.
//! - The top circuits have their default parameters, and a match holds for those. The [`LvsReport`] lists them. For
//!   other values, compare a subcircuit that has one instance of the top with these values on it.
//! - An instance with `m=2` is its devices with `m=2`. Two instances side by side are other devices.
//!   [`CompareOptions::reduction`] can merge those that are transistors or capacitors, if the subcircuit has no nets
//!   of its own.
//! - A value that ngspice 42 reads differently is refused, because a match would hold for one simulator only: an `m`
//!   inside an instance with another `m`, a name on an instance that its subcircuit has too, and `MIL` in a parameter
//!   or an expression. The documentation of `siliconcraft_netlist` has the rules. An `m` that is ignored on the devices
//!   still has to have one meaning on the instances.
//! - An instance of a subcircuit with nothing in it is refused, because flattening would drop it.
//!
//! # Parameters
//!
//! - Numbers are read by [`parse_spice_number`](siliconcraft_netlist::parse_spice_number) and are equal
//!   when their exact decimals are, or within the tolerance of a [`ParameterRule`]. The same goes for the results
//!   of expressions. One without an exact decimal, such as `{1/3}`, is refused.
//! - A tolerance is a part of the schematic value. The difference is compared with it exactly, for any two numbers:
//!   neither is rounded, so no rounding can turn a mismatch into a match or a match into a mismatch.
//! - A word, such as `region=sat`, is compared as text. So is a number with more than 36 digits or decimal places,
//!   such as `1e40`, which equals only the same spelling and has no tolerance. [`LvsReport::text_parameters`] lists
//!   both.
//! - A word is refused where only a number will do, such as `w=wide` if nothing defines `wide`, and so is text
//!   that starts as a number does and is none or has two readings, such as `3x` or `10A`.
//! - Below the top, a word is also refused if a circuit further out has a parameter of that name, or if it is
//!   `m`. Some simulators would use the value from there, so equal words could be different values. This includes
//!   each name in the model of an `R`, `C` or `L` without a value, as in `R1 a b rval` or `R1 a b rval*2`.
//! - The model of an `M`, `Q` or `D` is a name to `flatten`. It is refused if its circuit or one further out has a
//!   parameter of that name: instances could give that parameter different models, and the match would not show it.
//! - The value of a parameter that the caller ignores ([`Check::Ignored`]) is not read, whatever it is.
//! - A value given by position is the parameter `r`, `c` or `l` of an `R`, `C` or `L`, and `area` of a `Q`
//!   or `D`.
//! - `m` is 1 when it is not given, and so is the `area` of a `Q` or `D`. Any other parameter that only one
//!   side gives is a mismatch.

mod align;
mod circuit;
mod compare;
mod explain;
mod flat;
mod number;
mod partition;
mod problem;
mod reduce;
mod report;
mod search;
mod verify;

use siliconcraft_database::{Database, ViewId};
use siliconcraft_netlist::Netlist;
use siliconcraft_pdk::Technology;

pub use compare::compare;
pub use reduce::{Merge, ParallelTransistors, Reduced, Reduction, reduce};
pub use report::{
    Check, CompareOptions, DesignRevision, LvsReport, Mapping, Mismatch, NetRef, Pair, ParameterRule, Side, Terminal, TextParameter, Verdict,
};
pub use siliconcraft_refusal::{Refusal, Result};

/// The circuit to read: one subcircuit of a netlist, with everything under it.
#[derive(Debug, Clone, Copy)]
pub struct Source<'a> {
    pub netlist: &'a Netlist,
    /// The name of the subcircuit. The two sides of a comparison may use different names.
    pub top: &'a str,
}

/// TODO(M5): Recognise devices in layout geometry and netlist them.
#[allow(unused_variables)] // Stub parameters.
pub fn extract_netlist(database: &Database, view: ViewId, technology: &Technology) -> Result<Netlist> {
    Err(Refusal::not_implemented("lvs::extract_netlist", "§4.4"))
}
