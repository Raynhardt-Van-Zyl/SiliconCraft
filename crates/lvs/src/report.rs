//! What a comparison is asked and what it answers.

use std::fmt;

use siliconcraft_database::{Provenance, Revision};
use siliconcraft_pdk::PdkLock;

use crate::{LayoutScope, Merge, Reduction};

/// How to compare. The default is exact and merges nothing.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct CompareOptions {
    /// How to check single parameters. A parameter without a rule has to be equal.
    pub parameters: Vec<ParameterRule>,
    /// What to merge on both sides before comparing them. This goes by exact values, whatever tolerance
    /// `parameters` gives. A parameter that it ignores does not count here either: devices merge as if they did
    /// not have it. If it is one that adds up, such as `w`, they merge whatever it is, and a multiplier that is
    /// turned into it is ignored too.
    pub reduction: Reduction,
    /// The design that both netlists were made from, for [`LvsReport::provenance`]. A netlist does not
    /// name its origin, so only the caller can know it. It stays `None` for netlist files.
    /// [`compare_layout`](crate::compare_layout) takes it from the extraction.
    pub design: Option<DesignRevision>,
    /// Subcircuits that a model library defines and that are one MOS transistor each, with the terminals drain,
    /// gate, source and bulk. An `X` line of one is compared as an `M` with that name as its model, on both
    /// sides. An `M` line that names one is the same transistor, as many schematic tools write it, and
    /// [`LvsReport::model_lines`] counts those. The names are compared without regard to case.
    /// [`compare_layout`](crate::compare_layout) adds those that the technology declares.
    pub device_subcircuits: Vec<String>,
    /// The models whose `w` is the width of several gate fingers together, each with the parameter that counts them. A
    /// transistor with `w=2u ng=2` is then compared as `w=1u m=2`, on both sides, and a missing count is 1. This comes
    /// before `reduction`. [`compare_layout`](crate::compare_layout) adds those that the technology declares.
    pub finger_counts: Vec<FingerCount>,
}

/// How the fingers of a transistor model are counted.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FingerCount {
    /// The model or the subcircuit in [`CompareOptions::device_subcircuits`], in any case.
    pub model: String,
    /// The parameter, in any case, such as `ng`.
    pub parameter: String,
}

/// A committed state of a design and the technology it is bound to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DesignRevision {
    pub revision: Revision,
    pub pdk: PdkLock,
}

impl ParameterRule {
    /// The parameter of the other end of a transistor that the rule covers too, such as `as` for `ad`.
    pub fn other_end(&self) -> Option<&'static str> {
        crate::circuit::other_end(self.element, &self.parameter)
    }
}

/// How to check one parameter of one kind of element.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParameterRule {
    /// `M`, `Q`, `R`, `C`, `D` or `L`.
    pub element: char,
    /// The name, in any case. `r`, `c`, `l` and `area` also stand for the value given by position. The two
    /// ends of a transistor share a rule: one for `ad` also covers `as`.
    pub parameter: String,
    pub check: Check,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Check {
    /// The layout may differ from the schematic by this many millionths of the schematic value, the limit included.
    /// Less than 1,000,000. The limit is not rounded. Words still have to be equal.
    Within { ppm: u32 },
    /// The parameter is not read, so its value may even be an expression with an undefined name. A match then
    /// says nothing about it. This is about parameters of devices, and `m` includes what the instances around a
    /// device multiply it by. A value that an instance gives to a parameter
    /// of its subcircuit has to be valid, even if only ignored parameters use it.
    Ignored,
}

/// The two sides of a comparison.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Side {
    Layout,
    Schematic,
}

/// The result of an LVS comparison.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LvsReport {
    /// The subcircuits compared, as each netlist spells them.
    pub tops: Pair,
    pub verdict: Verdict,
    /// The parameters on the `.subckt` card of the layout top, with their default values as they are written. The
    /// verdict holds for these values, and says nothing about an instance that sets others.
    pub layout_defaults: Vec<(String, String)>,
    /// The same for the schematic top.
    pub schematic_defaults: Vec<(String, String)>,
    /// The options the verdict depends on, with every tolerance and ignored parameter.
    pub options: CompareOptions,
    /// The parameters that were compared as text on some device, without a tolerance: those that are no numbers, and
    /// numbers with more than 36 digits or decimal places.
    pub text_parameters: Vec<TextParameter>,
    /// The ports named `gnd` on another net than the ground, of the layout and then of the schematic. The verdict takes
    /// each as connected to that net. ngspice 42 connects it to the ground and ignores the net, so **a simulation of the
    /// same netlist is about another circuit**.
    pub ground_ports: Vec<GroundPort>,
    /// The number of `M` lines under both tops whose model is one of [`CompareOptions::device_subcircuits`]. They were read
    /// as those transistors. ngspice looks for a `.model` card with that name and needs an `X` line instead, so it does not
    /// run the same netlist.
    pub model_lines: usize,
    /// The transistors that [`CompareOptions::finger_counts`] divided into several fingers. A match says that all fingers are
    /// there with the right sizes and nets. With [`AddWidths`](crate::ParallelTransistors::AddWidths) it only says that their
    /// widths add up to the right one, however many there are. It never says which of them share diffusion.
    pub fingers: Vec<Fingers>,
    /// What [`CompareOptions::reduction`] merged in the layout netlist. The verdict names merged devices.
    pub layout_merges: Vec<Merge>,
    /// The same for the schematic netlist.
    pub schematic_merges: Vec<Merge>,
    /// Present when the caller named the design in [`CompareOptions::design`].
    pub provenance: Option<Provenance>,
    /// What the layout side covers and rests on, if it was extracted from a layout. `None` for two netlists.
    pub layout: Option<LayoutScope>,
}

impl LvsReport {
    /// Whether a complete mapping was found and checked. `false` also covers [`Verdict::Undecided`] and
    /// [`Verdict::Incomplete`].
    pub fn matched(&self) -> bool {
        matches!(self.verdict, Verdict::Matched(_))
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Verdict {
    /// The circuits are the same within the options and with the default parameters of both tops, and this is
    /// how they correspond.
    Matched(Mapping),
    /// No mapping exists. The mismatches describe one way to line the circuits up, which is not always
    /// the one with the fewest differences.
    Mismatched {
        mismatches: Vec<Mismatch>,
        /// How many further entries were left out of `mismatches`, which holds at most 100.
        omitted: usize,
    },
    /// Neither a mapping nor a proof that there is none was found.
    Undecided { reason: String },
    /// The layout was not fully understood, whatever the rest of it says. A device that `found` misses may be one
    /// that extraction could not recognise, so this is no proof of a difference either. Only
    /// [`compare_layout`](crate::compare_layout) gives this verdict.
    Incomplete {
        /// How many [`findings`](crate::Extraction::findings) the extraction has.
        findings: usize,
        /// The verdict about the netlist of what was understood. It proves nothing.
        found: Box<Verdict>,
    },
}

/// Which device and which net of the schematic each one of the layout is.
///
/// This is one of the possible pairings. Where the circuit is symmetric, it holds arbitrary choices.
/// [`correspond`](crate::correspond) says which pairs are the only possible ones.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Mapping {
    /// Every device once, in layout order.
    pub devices: Vec<Pair>,
    /// Every net once: the layout's ports, then its other nets in order of use.
    pub nets: Vec<Pair>,
}

/// Two names that belong together.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Pair {
    pub layout: String,
    pub schematic: String,
}

/// A parameter that was compared as text.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TextParameter {
    pub element: char,
    pub parameter: String,
    /// The number of devices it is text on, over both sides.
    pub devices: usize,
}

/// A port of a subcircuit that is named `gnd` and is on another net than the ground, in at least one place under the top.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GroundPort {
    pub side: Side,
    pub subcircuit: String,
    /// The port, as its `.subckt` card spells it.
    pub port: String,
    /// The number of `X` lines that connect it to another net. One in a subcircuit that is placed twice counts once.
    pub instances: usize,
}

/// A transistor that a netlist describes as several gate fingers.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Fingers {
    pub side: Side,
    /// Its name in the flattened netlist.
    pub device: String,
    /// More than 1. Its `m` does not count here.
    pub count: u64,
}

/// One difference between layout and schematic. Differences with one cause share an entry.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Mismatch {
    /// Ports that only one side has, and nets with a global name that only one side uses or that are a
    /// port on one side only.
    Ports { layout: Vec<NetRef>, schematic: Vec<NetRef> },
    /// Ports of the layout whose connections are those of a schematic net with another name.
    MisplacedPorts { ports: Vec<NetRef> },
    /// Devices of one side that correspond to none on the other, for one element and model.
    Devices { side: Side, element: char, model: Option<String>, names: Vec<String> },
    /// Terminals on two nets that do not correspond.
    Connection { layout: NetRef, schematic: NetRef, terminals: Vec<(Terminal, Terminal)> },
    /// Corresponding devices with different models.
    Model { layout: Option<String>, schematic: Option<String>, devices: Vec<Pair> },
    /// Corresponding devices with different values for a parameter, as they are after flattening: an expression
    /// is its result. `None` is a parameter that side does not give.
    Parameter {
        element: char,
        /// The name in lower case. If the drain of one transistor corresponds to the source of the other, this
        /// is the name on each side, such as `ad = as`.
        parameter: String,
        layout: Option<String>,
        schematic: Option<String>,
        /// Whether a value could not be read as a number, so that the texts were compared.
        as_text: bool,
        devices: Vec<Pair>,
    },
}

/// A net, and what it corresponds to on the other side.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct NetRef {
    pub net: String,
    pub counterpart: Option<String>,
}

/// One terminal of a device.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Terminal {
    pub device: String,
    /// The role of the terminal, such as `gate`. The ends of `R`, `C` and `L` are `first` and `second`.
    pub terminal: &'static str,
}

impl fmt::Display for Side {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Layout => "layout",
            Self::Schematic => "schematic",
        })
    }
}

impl fmt::Display for Pair {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{} = {}", self.layout, self.schematic)
    }
}

impl fmt::Display for Terminal {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{} {}", self.device, self.terminal)
    }
}

impl fmt::Display for NetRef {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match &self.counterpart {
            Some(counterpart) => write!(f, "{} (= {counterpart})", self.net),
            None => write!(f, "{} (no counterpart)", self.net),
        }
    }
}

/// The first few of a list, and how many more there are.
pub(crate) fn few<T>(items: &[T], show: impl Fn(&T) -> String) -> String {
    const SHOWN: usize = 4;
    let shown: Vec<_> = items.iter().take(SHOWN).map(show).collect();
    let more = if items.len() > SHOWN { format!(" and {} more", items.len() - SHOWN) } else { String::new() };
    format!("{}{more}", shown.join(", "))
}

/// One line, with layout names before schematic names. Long lists are cut short.
impl fmt::Display for Mismatch {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let or_none = |text: &Option<String>| text.clone().unwrap_or_else(|| "none".to_owned());
        match self {
            Self::Ports { layout, schematic } => {
                let sides = [(Side::Layout, layout), (Side::Schematic, schematic)];
                let lists = sides.iter().filter(|(_, ports)| !ports.is_empty());
                let lists: Vec<_> = lists.map(|(side, ports)| format!("only in the {side}: {}", few(ports, NetRef::to_string))).collect();
                write!(f, "ports or global nets {}", lists.join("; "))
            }
            Self::MisplacedPorts { ports } => write!(f, "layout ports connected like other schematic nets: {}", few(ports, NetRef::to_string)),
            Self::Devices { side, element, model, names } => {
                let model = model.as_deref().map(|model| format!(" {model}")).unwrap_or_default();
                write!(f, "{} {element}{model} only in the {side}: {}", names.len(), few(names, String::clone))
            }
            Self::Connection { layout, schematic, terminals } => {
                let terminals = few(terminals, |(layout, schematic)| format!("{layout} = {schematic}"));
                write!(f, "connected to layout net {layout} but schematic net {schematic}: {terminals}")
            }
            Self::Model { layout, schematic, devices } => {
                write!(f, "model {} in the layout, {} in the schematic: {}", or_none(layout), or_none(schematic), few(devices, Pair::to_string))
            }
            Self::Parameter { parameter, layout, schematic, as_text, devices, .. } => {
                let note = if *as_text { " (compared as text)" } else { "" };
                let (layout, schematic) = (or_none(layout), or_none(schematic));
                write!(f, "{parameter} is {layout} in the layout, {schematic} in the schematic{note}: {}", few(devices, Pair::to_string))
            }
        }
    }
}
