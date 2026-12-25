//! Process design kits: layers, GDS mapping, design rules, devices, corners and version locks
//!
//! - Design: DESIGN_SPEC.md §8
//! - Milestone: M2
//! - Reuse: PDK content comes from the open PDK repositories (IHP SG13G2 first) under their own licences; never commit it here (AGENTS.md).
//!
//! Local packages supply process metadata, a manufacturing grid, layers, rules, vias, devices,
//! process corners and the capacitance of wires. A content hash identifies the installed revision. `siliconcraft-drc` checks the rules
//! and says which of them it covers.
//!
//! [`build_ihp_sg13g2`] makes such a package from a downloaded copy of the IHP Open PDK. Nothing downloads a PDK.

use serde::{Deserialize, Serialize};
use siliconcraft_geometry::Coord;
pub use siliconcraft_refusal::{Refusal, Result};

mod build;
mod conductors;
mod corners;
mod declarations;
mod devices;
mod fingerprint;
mod package;
mod parasitics;

pub use build::{BuildReport, BuildRequest, LeftOutLayer, NotChecked, RevisionSource, build_ihp_sg13g2};
pub use conductors::check_conductors;
pub use package::{LockedFile, list_installed, load, locked_file, read_layer_map, verify};
pub use parasitics::{Millionths, WireCapacitance, WireParasitics};

/// A layer of the active technology.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(transparent)]
pub struct LayerId(pub u32);

/// GDSII layer and datatype numbers.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct GdsLayer {
    pub layer: u16,
    pub datatype: u16,
}

/// What a layer's shapes are for.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LayerPurpose {
    Drawing,
    Pin,
    Label,
    Blockage,
    Fill,
    Marker,
}

impl LayerPurpose {
    /// The word for it in `layers.toml`.
    pub fn name(self) -> &'static str {
        match self {
            Self::Drawing => "drawing",
            Self::Pin => "pin",
            Self::Label => "label",
            Self::Blockage => "blockage",
            Self::Fill => "fill",
            Self::Marker => "marker",
        }
    }

    /// Whether layers of this purpose hold pin shapes or names, which describe the conductor of another layer.
    pub fn annotates(self) -> bool {
        matches!(self, Self::Pin | Self::Label)
    }
}

/// One physical or marker layer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LayerDef {
    pub id: LayerId,
    pub name: String,
    pub gds: GdsLayer,
    pub purpose: LayerPurpose,
    pub conducting: bool,
    /// The conducting drawing layer that this pin or label layer belongs to. Labels here name its nets, and shapes
    /// here have to lie on it. `None` if the package doesn't say.
    pub conductor: Option<LayerId>,
}

/// A via or contact: the layers it joins and its cut.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ViaDef {
    pub name: String,
    pub bottom: LayerId,
    pub cut: LayerId,
    pub top: LayerId,
    pub cut_size: Coord,
    pub cut_spacing: Coord,
}

/// Whether a rule permits a position of its two layers. A rule that doesn't say forbids it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Permission {
    #[default]
    Forbidden,
    Allowed,
}

/// The kinds of rule a package can declare. A PDK rule outside this set is kept as `Unsupported` so
/// coverage reports name it (DESIGN_SPEC.md §4.4).
///
/// `docs/pdk-package-format.md` defines what each kind means, with examples. All distances are
/// Euclidean, on layers merged through the hierarchy, and a value equal to the limit passes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DesignRule {
    /// Between parallel edges and across necks.
    MinWidth {
        layer: LayerId,
        width: Coord,
    },
    /// Between and within the shapes of one layer, or from one layer to another.
    MinSpacing {
        layer: LayerId,
        other: Option<LayerId>,
        /// Whether the two layers may share area. It has no effect without another layer.
        overlap: Permission,
        spacing: Coord,
    },
    /// From every point of `inner` to the nearest area without `outer`.
    MinEnclosure {
        inner: LayerId,
        outer: LayerId,
        /// Whether a shape of `inner` may share no area with `outer`.
        inner_beside_outer: Permission,
        enclosure: Coord,
    },
    /// How far `layer` goes on past `over`. It must cross `over` completely.
    MinExtension {
        layer: LayerId,
        over: LayerId,
        extension: Coord,
    },
    /// Of each separate shape, without its holes.
    MinArea {
        layer: LayerId,
        area_nm2: i128,
    },
    /// Covered area in a square window. Declares neither the step between windows nor their extent.
    Density {
        layer: LayerId,
        min_percent: u8,
        max_percent: u8,
        window: Coord,
    },
    Unsupported {
        description: String,
    },
}

/// A rule with the PDK's own identifier, such as `M1.b`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Rule {
    pub id: String,
    pub rule: DesignRule,
}

/// Device families a PDK provides.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DeviceKind {
    Nmos,
    Pmos,
    Npn,
    Pnp,
    Resistor,
    Capacitor,
    Diode,
    Inductor,
}

/// What the model library defines under a device's `spice_model` name. It decides which line a
/// netlist uses for the device.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SpiceDefinition {
    /// A `.model` card, used by the element line of the device's kind, such as `M` or `Q`.
    Model,
    /// A `.subckt`, used by an `X` line.
    Subcircuit,
}

/// A device the PDK offers, with its SPICE model and parameter names.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DeviceDef {
    pub name: String,
    pub kind: DeviceKind,
    pub spice_model: String,
    pub spice_definition: SpiceDefinition,
    /// Terminal names in SPICE netlist order. The position gives the role: drain, gate, source and
    /// bulk for a MOS device, collector, base, emitter and optional substrate for a bipolar one, and
    /// anode and cathode for a diode.
    pub terminals: Vec<String>,
    pub parameters: Vec<String>,
    /// Parameters an instance may leave out, so that the default of the model applies. Each is spelled as in
    /// `parameters`. Use [`DeviceDef::requires`], which also knows `m`.
    pub optional_parameters: Vec<String>,
    /// The one of `parameters`, of a MOS device, that counts gate fingers. `w` is then the width of all fingers together, so
    /// `w=2u ng=2` is two fingers of 1 um. Without it, `w` is the width of one finger for this program.
    pub finger_count: Option<String>,
    /// How the device is drawn. Without it the device can be netlisted, but not generated or
    /// recognised in a layout. Use [`DeviceDef::mos_layout`] to get a refusal that says so.
    pub layout: Option<MosLayout>,
}

impl DeviceDef {
    /// Whether an instance must set this one of [`DeviceDef::parameters`]. All are required unless the package
    /// lists them as optional, so a package that says nothing cannot give a transistor of the size its model
    /// happens to default to. `m`, in any case, is never required: SPICE takes a device without it as one.
    pub fn requires(&self, parameter: &str) -> bool {
        !parameter.eq_ignore_ascii_case("m") && !self.optional_parameters.iter().any(|optional| optional == parameter)
    }

    /// The layer roles and size limits a generator needs. Refuses a device declared without them.
    pub fn mos_layout(&self) -> Result<&MosLayout> {
        self.layout.as_ref().ok_or_else(|| {
            let reason = format!("device {:?} declares no MOS layout, so it can only be used in netlists", self.name);
            Refusal::unsupported("pdk::DeviceDef::mos_layout", reason)
        })
    }
}

/// How a MOS device is drawn in a p-type substrate. All layers with a role are distinct, except
/// that the bulk tap may use the same active layer as the device. The cut and top layers of the
/// contacts have no role.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MosLayout {
    /// Diffusion. The part under the gate is the channel and the rest is source and drain.
    pub active: LayerId,
    /// The gate conductor.
    pub gate: LayerId,
    /// Implant drawn over the source and drain. `None` means the process draws no layer for it.
    pub implant: Option<LayerId>,
    /// Well drawn around the device: n-type for a PMOS and p-type for an NMOS device. `None` means
    /// the device sits in the substrate, so a PMOS device always has one.
    pub well: Option<LayerId>,
    /// Other layers that cover the whole device, such as a thick oxide layer, in package order.
    /// They tell apart devices that share the layers above.
    pub markers: Vec<LayerId>,
    /// Name of the via that contacts the source and drain. Its bottom layer is `active`.
    pub source_drain_via: String,
    /// Name of the via that contacts the gate. Its bottom layer is `gate`.
    pub gate_via: String,
    /// Contact to the well, or to the substrate if there is no well. `None` means the package
    /// doesn't say how to draw one.
    pub bulk_tap: Option<BulkTap>,
    /// Drawn channel width of one gate finger, across the current.
    pub width: SizeLimits,
    /// Drawn channel length, along the current.
    pub length: SizeLimits,
}

/// The layers of a contact to a MOS device's well or substrate.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BulkTap {
    pub active: LayerId,
    /// Implant drawn over the tap. It is never the source and drain implant.
    pub implant: Option<LayerId>,
    /// Name of the via that contacts the tap. Its bottom layer is the tap's `active`.
    pub via: String,
    /// The side of the smallest square that a tap has to hold where it abuts other diffusion, in nanometres and on the
    /// manufacturing grid. The surface of such diffusion has to connect the two, as silicide does. `None` means that a tap
    /// never abuts anything.
    pub abutted_min: Option<Coord>,
}

/// Allowed values of a drawn dimension, in nanometres and on the manufacturing grid.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SizeLimits {
    pub min: Coord,
    /// `None` means the package declares no upper limit.
    pub max: Option<Coord>,
}

/// A process corner: its name and the model library section that selects it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Corner {
    pub name: String,
    /// Path of a file in the package, relative to the package directory and separated by `/`.
    pub model_library: String,
    pub section: String,
}

/// How far SiliconCraft trusts its support for a PDK (DESIGN_SPEC.md §8.3).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Qualification {
    Experimental,
    Reference,
    Production,
}

/// The exact PDK a project uses, recorded in `technology.lock`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PdkLock {
    pub name: String,
    pub version: String,
    pub sha256: String,
}

impl PdkLock {
    /// Whether both name the same package with the same files. The case of the digits is no difference.
    pub fn is_same_package(&self, other: &Self) -> bool {
        self.name == other.name && self.version == other.version && self.sha256.eq_ignore_ascii_case(&other.sha256)
    }
}

/// A loaded technology.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Technology {
    pub name: String,
    pub process: String,
    pub lock: PdkLock,
    pub qualification: Qualification,
    pub grid: Coord,
    pub layers: Vec<LayerDef>,
    pub vias: Vec<ViaDef>,
    pub rules: Vec<Rule>,
    pub devices: Vec<DeviceDef>,
    pub corners: Vec<Corner>,
    /// What wires add to a circuit. `None` if the package does not say, which is not the same as nothing.
    pub parasitics: Option<WireParasitics>,
}

impl Technology {
    /// The physical layer with this exact name.
    pub fn layer(&self, name: &str) -> Result<&LayerDef> {
        self.layers
            .iter()
            .find(|layer| layer.name == name)
            .ok_or_else(|| Refusal::invalid("pdk::Technology::layer", format!("unknown layer {name:?}")))
    }

    /// The physical layer mapped to this GDS layer and datatype.
    pub fn layer_by_gds(&self, gds: GdsLayer) -> Result<&LayerDef> {
        self.layers
            .iter()
            .find(|layer| layer.gds == gds)
            .ok_or_else(|| Refusal::invalid("pdk::Technology::layer_by_gds", format!("no layer maps to GDS {}/{}", gds.layer, gds.datatype)))
    }

    /// Declared rules that constrain this layer, in package order.
    pub fn rules_for(&self, layer: LayerId) -> Result<Vec<&Rule>> {
        self.require_layer("pdk::Technology::rules_for", layer)?;
        Ok(self.rules.iter().filter(|rule| declarations::rule_layers(&rule.rule).any(|candidate| candidate == layer)).collect())
    }

    /// The device with this exact name.
    pub fn device(&self, name: &str) -> Result<&DeviceDef> {
        self.devices
            .iter()
            .find(|device| device.name == name)
            .ok_or_else(|| Refusal::invalid("pdk::Technology::device", format!("unknown device {name:?}")))
    }

    /// Devices of one kind, in package order. A generator offers them as choices. A guard ring takes the
    /// name of a device as well, because the device's bulk tap gives the ring its layers.
    pub fn devices_of_kind(&self, kind: DeviceKind) -> Vec<&DeviceDef> {
        self.devices.iter().filter(|device| device.kind == kind).collect()
    }

    /// The via with this exact name, as a device layout refers to it.
    pub fn via(&self, name: &str) -> Result<&ViaDef> {
        self.vias.iter().find(|via| via.name == name).ok_or_else(|| Refusal::invalid("pdk::Technology::via", format!("unknown via {name:?}")))
    }

    /// Vias that connect the declared layers, in bottom-to-top order.
    pub fn via_between(&self, bottom: LayerId, top: LayerId) -> Result<Vec<&ViaDef>> {
        const WHAT: &str = "pdk::Technology::via_between";
        self.require_layer(WHAT, bottom)?;
        self.require_layer(WHAT, top)?;
        Ok(self.vias.iter().filter(|via| via.bottom == bottom && via.top == top).collect())
    }

    fn require_layer(&self, what: &'static str, id: LayerId) -> Result<()> {
        if self.layers.iter().any(|layer| layer.id == id) { Ok(()) } else { Err(Refusal::invalid(what, format!("unknown native layer id {}", id.0))) }
    }
}

/// Read native design rule declarations. Package loading also validates their layer references.
pub fn read_rules(text: &str) -> Result<Vec<Rule>> {
    declarations::parse_rules("pdk::read_rules", text)
}
