//! What extraction could not recognise or decide, and where.

use std::fmt;

use siliconcraft_geometry::{Point, Rect};
use siliconcraft_pdk::LayerId;

use crate::report::few;

/// A place in the extracted view's coordinates.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Place {
    pub layer: LayerId,
    /// The box around what was found. A label is a box without area at its anchor.
    pub area: Rect,
}

/// Something in the layout that extraction does not understand or that contradicts itself. Any finding
/// makes the extraction incomplete.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Finding {
    pub problem: Problem,
    /// Where it is. Empty only for the substrate, which has no outline, and for a port of the view that
    /// is on no net or has an unusable name.
    pub places: Vec<Place>,
}

/// Why something in the layout is not in the netlist, or not to be trusted there.
///
/// A channel is a connected piece of active under a gate. One that is not a device has exactly one of the
/// first seven problems: the first that applies, in this order.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum Problem {
    /// The channel is not one rectangle, as under a bent gate, so its width and length are not defined.
    ChannelNotRectangle,
    /// More than one gate layer covers the channel or a part of it.
    SeveralGates { gates: Vec<LayerId> },
    /// The channel does not have diffusion along the whole of two opposite sides, and none at the other two.
    /// `full` sides have it along their whole length and `partial` ones along some of it.
    ChannelSides { full: u8, partial: u8 },
    /// Diffusion on two layers overlaps or shares an edge, and the technology does not say whether the
    /// two connect. This is about a channel with its source and drain, or about a connected piece of
    /// diffusion that is beside no channel.
    DiffusionLayersMeet { other: LayerId },
    /// These layers cover only a part of the channel with its source and drain, or of a connected piece
    /// of diffusion beside no channel. A source or drain counts with the diffusion that abuts it under another
    /// implant, so a well that covers only one of the two is one of these layers.
    PartlyCovered { by: Vec<LayerId> },
    /// No device is declared for this active and gate layer under exactly these implants, wells and markers.
    NoSuchDevice { covers: Vec<LayerId> },
    /// These devices are all declared with exactly the layers found here.
    SeveralDevices { devices: Vec<String> },
    /// The device is extracted, but its size is outside the limits that the technology declares for it.
    OutsideLimits { device: String, width: u64, length: u64 },
    /// The device is extracted, but it declares no parameter `w` or `l` and allows several sizes, so a
    /// comparison would never see this one.
    SizeNotInNetlist { device: String, size: &'static str },
    /// Diffusion beside no channel, which something connects to, under implants and wells that are not those
    /// of a tap.
    UnexplainedDiffusion { covers: Vec<LayerId> },
    /// This body, a position in [`Extraction::bodies`](crate::Extraction::bodies), has devices and no
    /// connected tap.
    BodyWithoutTap { body: usize },
    /// The taps of one body are on different nets.
    TapsDisagree { body: usize, nets: Vec<String> },
    /// Bodies that are one piece of silicon have taps on different nets.
    BodiesNotIsolated { bodies: Vec<usize>, nets: Vec<String> },
    /// One net has several names.
    Short { net: usize, names: Vec<String> },
    /// One name is on several nets, which stay apart. The first keeps the name.
    NameOnSeveralNets { name: String, nets: Vec<usize> },
    /// The names `0` and `gnd` of the ground are on several nets, which stay apart. The first is the ground.
    GroundOnSeveralNets { names: Vec<String>, nets: Vec<usize> },
    /// A name that cannot stand in a netlist, or that another port already has in other letter case.
    UnusableName { name: String },
    /// No label puts this port of the view on a net.
    PortWithoutNet { name: String },
    /// A label of the view that is on no net, or between two. `conductor` is the layer that the label's layer
    /// belongs to, and `None` for a label on a conducting layer.
    LooseLabel { text: String, conductor: Option<LayerId> },
    /// A cut that covers a conductor it does not join, or none.
    DanglingCut,
    /// A rectangle without width or height on a conducting or cut layer, or on the pin or label layer of a
    /// conductor.
    WithoutArea,
    /// A shape on a pin or label layer that is not wholly on the `conductor` of that layer. `gap` is the lower left
    /// corner of a unit square of it without conductor: the lowest, then the leftmost. Nothing was connected
    /// through the shape, so a net could lack a piece here.
    UncoveredPin { conductor: LayerId, gap: Point },
}

impl Problem {
    /// Whether it can stand for a transistor that is not in the netlist: one of the first seven.
    pub(crate) fn may_hide_transistor(&self) -> bool {
        match self {
            Self::ChannelNotRectangle
            | Self::SeveralGates { .. }
            | Self::ChannelSides { .. }
            | Self::DiffusionLayersMeet { .. }
            | Self::PartlyCovered { .. }
            | Self::NoSuchDevice { .. }
            | Self::SeveralDevices { .. } => true,
            Self::OutsideLimits { .. }
            | Self::SizeNotInNetlist { .. }
            | Self::UnexplainedDiffusion { .. }
            | Self::BodyWithoutTap { .. }
            | Self::TapsDisagree { .. }
            | Self::BodiesNotIsolated { .. }
            | Self::Short { .. }
            | Self::NameOnSeveralNets { .. }
            | Self::GroundOnSeveralNets { .. }
            | Self::UnusableName { .. }
            | Self::PortWithoutNet { .. }
            | Self::LooseLabel { .. }
            | Self::DanglingCut
            | Self::WithoutArea
            | Self::UncoveredPin { .. } => false,
        }
    }

    /// The number of names and layers it lists, and the length of the names. One that stands for a label or a port
    /// is there once, so it counts as nothing.
    pub(super) fn size(&self) -> (usize, usize) {
        let text = |names: &[String]| (names.len(), names.iter().map(String::len).sum());
        match self {
            Self::SeveralGates { gates: layers }
            | Self::PartlyCovered { by: layers }
            | Self::NoSuchDevice { covers: layers }
            | Self::UnexplainedDiffusion { covers: layers } => (layers.len(), 0),
            Self::SeveralDevices { devices: names } | Self::TapsDisagree { nets: names, .. } | Self::BodiesNotIsolated { nets: names, .. } => {
                text(names)
            }
            Self::OutsideLimits { device, .. } | Self::SizeNotInNetlist { device, .. } => (1, device.len()),
            Self::ChannelNotRectangle
            | Self::ChannelSides { .. }
            | Self::DiffusionLayersMeet { .. }
            | Self::BodyWithoutTap { .. }
            | Self::Short { .. }
            | Self::NameOnSeveralNets { .. }
            | Self::GroundOnSeveralNets { .. }
            | Self::UnusableName { .. }
            | Self::PortWithoutNet { .. }
            | Self::LooseLabel { .. }
            | Self::DanglingCut
            | Self::WithoutArea
            | Self::UncoveredPin { .. } => (0, 0),
        }
    }
}

fn layers(layers: &[LayerId]) -> String {
    match layers {
        [] => "no layer".to_owned(),
        [layer] => format!("layer {}", layer.0),
        _ => format!("layers {}", few(layers, |layer| layer.0.to_string())),
    }
}

fn body(body: usize) -> String {
    if body == 0 { "the substrate".to_owned() } else { format!("well {body}") }
}

/// One line that says what is wrong and what would change it.
impl fmt::Display for Problem {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::ChannelNotRectangle => f.write_str("the channel is not a rectangle, so its width and length are not defined; use a straight gate"),
            Self::SeveralGates { gates } => write!(f, "gates on {} cover the channel; leave one of them", layers(gates)),
            Self::ChannelSides { full, partial } => write!(
                f,
                "the channel has diffusion along {full} whole sides and part of {partial}; a transistor has it along two opposite sides and \
                 nowhere else"
            ),
            Self::DiffusionLayersMeet { other } => {
                write!(f, "the diffusion meets diffusion on layer {}, and the technology does not say whether they connect; move them apart", other.0)
            }
            Self::PartlyCovered { by } => write!(f, "only a part of the diffusion is under {}; cover all of it or none", layers(by)),
            Self::NoSuchDevice { covers } => {
                write!(f, "the technology declares no device under exactly {}; check the implants, wells and markers", layers(covers))
            }
            Self::SeveralDevices { devices } => write!(
                f,
                "the technology declares {} with exactly these layers, so the layout cannot tell them apart; it needs a marker layer",
                few(devices, String::clone)
            ),
            Self::OutsideLimits { device, width, length } => {
                write!(f, "{device} is {width} nm wide and {length} nm long, which is outside its declared limits")
            }
            Self::SizeNotInNetlist { device, size } => {
                write!(f, "{device} declares no parameter {size:?}, so its {} cannot be compared", if *size == "w" { "width" } else { "length" })
            }
            Self::UnexplainedDiffusion { covers } => {
                write!(f, "connected diffusion under {} is neither the source, drain nor tap of a declared device", layers(covers))
            }
            Self::BodyWithoutTap { body: number } => write!(f, "{} has transistors and no connected tap; add one with a contact", body(*number)),
            Self::TapsDisagree { body: number, nets } => {
                write!(f, "the taps of {} are on different nets: {}", body(*number), few(nets, String::clone))
            }
            Self::BodiesNotIsolated { bodies, nets } => {
                let bodies = few(bodies, |&number| body(number));
                write!(f, "{bodies} are one piece of silicon with taps on different nets: {}", few(nets, String::clone))
            }
            Self::Short { net, names } => write!(f, "net {net} has several names: {}", few(names, String::clone)),
            Self::NameOnSeveralNets { name, nets } => {
                write!(f, "{name:?} names nets that do not connect: {}", few(nets, usize::to_string))
            }
            Self::GroundOnSeveralNets { names, nets } => {
                let names = few(names, |name| format!("{name:?}"));
                write!(f, "{names} are all names of the ground, but the nets with them do not connect: {}", few(nets, usize::to_string))
            }
            Self::UnusableName { name } => write!(
                f,
                "{name:?} cannot be a name in the netlist; use one word without ,;=(){{}}'\" that no other port has in other letter case, and not 0 \
                 for a port"
            ),
            Self::PortWithoutNet { name } => write!(f, "no label puts the port {name:?} on a net; add one on its conductor"),
            Self::LooseLabel { text, conductor: None } => write!(f, "the label {text:?} is not on one conductor of its layer"),
            Self::LooseLabel { text, conductor: Some(layer) } => {
                write!(f, "the label {text:?} is not on one conductor of layer {}, which its layer belongs to", layer.0)
            }
            Self::DanglingCut => f.write_str("the cut covers a conductor that it does not join, or none"),
            Self::WithoutArea => f.write_str("the rectangle has no width or no height, so it connects nothing"),
            Self::UncoveredPin { conductor, gap } => write!(
                f,
                "the pin is not wholly on layer {}, which its layer belongs to: nothing is there at ({}, {}); a pin is not read as conductor, so \
                 draw it on that layer as well",
                conductor.0, gap.x, gap.y
            ),
        }
    }
}
