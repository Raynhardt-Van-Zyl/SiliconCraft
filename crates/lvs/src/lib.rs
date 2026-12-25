//! Layout versus schematic: device extraction, netlist reduction and graph comparison
//!
//! - Design: DESIGN_SPEC.md §4.4, §16.1 and §16.3
//! - Milestones: M3 and M5
//!
//! **Status: partly implemented.** Working, with tests: [`compare`], [`reduce`], [`extract_netlist`] for MOS
//! transistors, [`compare_layout`] and [`correspond`]. Resistors, capacitors, diodes, bipolar devices and inductors are not
//! recognised, and every result lists the declared devices that it did not look for. Results have not been
//! compared with a reference tool, and a match is not a sign-off result.
//!
//! # Transistors in a layout
//!
//! [`extract_netlist`] reads the merged shapes of the whole placed hierarchy, so it does not matter which cell a
//! shape is in. The technology says which layers make a device ([`MosLayout`](siliconcraft_pdk::MosLayout)).
//!
//! - A channel is a connected piece of active under a gate. It is a device if it is one rectangle under one
//!   gate layer, with diffusion along the whole of two opposite sides and none at the other two. Its width is
//!   the length of such a side and its length is the distance between them, in exact nanometres.
//! - The implants, wells and markers that cover the channel with its source and drain have to be those of
//!   exactly one declaration. A layer that covers a part of it is reported, however small the part is.
//! - Each finger is a device. [`CompareOptions::reduction`] can merge them. If the schematic has one transistor with the
//!   total width and a number of fingers, the technology says which parameter counts them
//!   ([`DeviceDef::finger_count`](siliconcraft_pdk::DeviceDef)), and the comparison goes finger by finger. If widths are added
//!   up, only the total counts.
//! - A device is named after the lower left corner of its channel, such as `M_100_n120`, so an edit elsewhere does
//!   not rename it. The source is the end at the lower coordinate, which [`compare`] may exchange with the drain.
//! - Only `w` and `l` are written, if the device declares them, as `300n` for 300 nm. [`LayoutScope::not_given`]
//!   lists the other declared parameters, `m`, `nf` and `ad` included, without the number of fingers. A schematic that sets
//!   one of those mismatches unless the caller ignores it, but a missing `m` is 1. A size that varies and is not declared as a
//!   parameter is reported, because no comparison would see it.
//! - The size limits of a device are checked and never choose between two declarations.
//! - A gate that ends exactly at the edge of the active gives a device. It lacks an end cap, which is for design
//!   rule checking to find: run DRC as well.
//! - Wires and cuts may have edges at any angle, and so may a gate where it is not over active. A sloped edge of a
//!   gate may touch active. If it runs through active, or if an active, implant, well or marker layer has a sloped
//!   edge, the layout is refused, because a width or length would not be exact.
//!
//! # Nets and bulk
//!
//! - Nets are those of [`extract_separated`](siliconcraft_connectivity::extract_separated) with every active layer
//!   cut under every gate. Only labels of the extracted view name them, and never join them.
//! - A label is on the layer of its conductor, or on a pin or label layer that belongs to it. The technology says
//!   so with [`LayerDef::conductor`](siliconcraft_pdk::LayerDef), and [`LayoutScope::linked_names`] says which names
//!   a result has from such layers. Shapes there mark pins. They connect nothing and have to lie on the conductor.
//! - The ports are those of the layout view, each on the net with a label of its name. If the view has none, every
//!   labelled net is a port, except one labelled only `0`: no port has that name.
//! - The labels `0` and `gnd` are two names of the ground. On one net they are no short. On nets that do not connect they are
//!   an open like any other name on two nets, and are reported.
//! - The bulk of a device in a declared well is that connected well, and of any other device the substrate, which
//!   is one p-type body for the whole view. A body is on the net of its taps. Those are pieces of diffusion beside
//!   no channel, under the layers of a declared tap, that something connects to. A label or the name of a
//!   global net cannot take the place of a tap, so a cell without its own taps is never complete.
//! - A tap may abut a source if the technology gives the smallest square that such a tap has to hold, see
//!   [`BulkTap::abutted_min`](siliconcraft_pdk::BulkTap). The diffusion is then divided at the edges of implants, never at
//!   those of wells or markers. The two parts are one net, because the surface connects them. A source or drain that goes
//!   on across the edge of a well is reported, also where an implant ends too. Diffusion under the layers of a
//!   source that is beside no channel and shares an edge with a tap in the same well or substrate is a junction with both
//!   sides on one net. It is no device, and [`LayoutScope::shorted_junctions`] counts it.
//!
//! # What is not understood
//!
//! Whatever the technology or the layout leaves open is a [`Finding`] with its place and reason: bent and ring
//! gates, layers that fit no device or several, partial covers, connected diffusion that is no source, drain or
//! tap, bodies with a device and no tap or with taps on different nets, shorted and repeated names, cuts that
//! join nothing, pins without metal ([`Problem`] has them all). Then [`Extraction::netlist`] refuses, and [`compare_layout`] answers
//! [`Verdict::Incomplete`], even if everything else matches. Nothing is left out or guessed without one.
//!
//! What does not prevent a match, but limits what it says, is in the [`LayoutScope`] of the report: layers that no
//! device declares, devices without a layout, models that several devices share, and wells with neither a device
//! nor a tap. A resistor drawn in poly or diffusion is a wire here.
//!
//! # What a match means
//!
//! [`Verdict::Matched`] carries a one-to-one [`Mapping`] of devices and nets. A separate check walks
//! every device under that mapping before it is reported. The [`LvsReport`] holds the options and default
//! parameters it depends on. A match of [`compare`] covers what two netlists say. Only [`compare_layout`] knows
//! what the layout netlist leaves out.
//!
//! The mapping is one of the possible ones: two equal transistors side by side are paired in some order. To lead from
//! one side to the other, use [`correspond`]. It gives groups of devices and nets that the comparison cannot tell
//! apart, also for circuits that do not match, and says what they rest on ([`Basis`]).
//!
//! # What corresponds
//!
//! - Names of devices and of nets inside the circuit are free. Names, models and words used as values
//!   are compared without regard to ASCII case.
//! - Ports correspond by name, in any order. So do nets that a `.global` card of either side names, and those
//!   with a name ending in `!`, which some tools make global. A name that only one side has is a
//!   mismatch, and so is a side without ports when the other has some. If neither side has ports or such nets,
//!   connections alone decide.
//! - The ground corresponds to the ground, whether a side calls it `0` or `gnd`
//!   ([`is_ground`](siliconcraft_netlist::is_ground)). Reports call it `0`, or by the name of the port on it. A side on which
//!   it is a port does not match one on which it is none, except for a layout whose ports are its labels.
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
//! Both sides are flattened by [`flatten_as_drawn`](siliconcraft_netlist::flatten_as_drawn) first, which gives every device
//! the values of its own instance.
//!
//! - A port `gnd` of a subcircuit is on the net that the instance connects to it, as in a library cell with the ports `VDD` and
//!   `GND` in a circuit with the supplies `vdd` and `vss`. That is how a layout is connected. ngspice 42 connects such a
//!   port to the ground and ignores the instance, so [`LvsReport::ground_ports`] lists each one that is on another net. A
//!   subcircuit that has a port `gnd` on another net and also uses `0`, in itself or in a subcircuit under it, is refused: it
//!   calls two nets the ground.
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
//! - A transistor that a model library defines as a subcircuit is compared as an `M` if
//!   [`CompareOptions::device_subcircuits`] names it, whether an `X` line or an `M` line calls it. An instance of
//!   anything else that the netlist does not define is refused.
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
mod correspond;
mod explain;
mod extract;
mod fingers;
mod flat;
mod layout;
mod number;
mod partition;
mod problem;
mod reduce;
mod report;
mod search;
mod verify;

use siliconcraft_netlist::Netlist;

pub use compare::compare;
pub use correspond::{Basis, Correspondence, DeviceGroup, Linked, NetGroup, Unlinked, correspond};
pub use extract::{
    Body, BodyKind, ExtractedDevice, Extraction, Finding, LayoutScope, LinkedNames, NetPlace, Place, PortSource, Problem, Unrecognised,
    extract_netlist,
};
pub use layout::compare_layout;
pub use reduce::{Merge, ParallelTransistors, Reduced, Reduction, reduce};
pub use report::{
    Check, CompareOptions, DesignRevision, FingerCount, Fingers, GroundPort, LvsReport, Mapping, Mismatch, NetRef, Pair, ParameterRule, Side,
    Terminal, TextParameter, Verdict,
};
pub use siliconcraft_refusal::{Refusal, Result};

/// The circuit to read: one subcircuit of a netlist, with everything under it.
#[derive(Debug, Clone, Copy)]
pub struct Source<'a> {
    pub netlist: &'a Netlist,
    /// The name of the subcircuit. The two sides of a comparison may use different names.
    pub top: &'a str,
}
