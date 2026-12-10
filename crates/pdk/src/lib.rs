//! Process design kits: layers, GDS mapping, design rules, devices, corners and version locks
//!
//! - Design: DESIGN_SPEC.md §8
//! - Milestone: M2
//! - Reuse: PDK content comes from the open PDK repositories (IHP SG13G2 first) under their own licences; never commit it here (AGENTS.md).
//!
//! **Status: architectural skeleton.** The types below are the proposed design. Every function
//! returns [`Refusal::NotImplemented`] until someone implements it: pick one, read its spec
//! section, and send a PR with tests (CONTRIBUTING.md, "Finding work").
#![allow(unused_variables)] // Stub parameters. Remove once this crate's functions are implemented.

use serde::{Deserialize, Serialize};
use siliconcraft_geometry::Coord;
pub use siliconcraft_refusal::{Refusal, Result};
use std::path::Path as FsPath;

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
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum LayerPurpose {
    Drawing,
    Pin,
    Label,
    Blockage,
    Fill,
    Marker,
}

/// One physical or marker layer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LayerDef {
    pub id: LayerId,
    pub name: String,
    pub gds: GdsLayer,
    pub purpose: LayerPurpose,
    pub conducting: bool,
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

/// The rules native DRC understands. A PDK rule outside this set is kept as `Unsupported` so
/// coverage reports name it (DESIGN_SPEC.md §4.4).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DesignRule {
    MinWidth { layer: LayerId, width: Coord },
    MinSpacing { layer: LayerId, other: Option<LayerId>, spacing: Coord },
    MinEnclosure { inner: LayerId, outer: LayerId, enclosure: Coord },
    MinExtension { layer: LayerId, over: LayerId, extension: Coord },
    MinArea { layer: LayerId, area_nm2: i128 },
    Density { layer: LayerId, min_percent: u8, max_percent: u8, window: Coord },
    Unsupported { description: String },
}

/// A rule with the PDK's own identifier, such as `M1.b`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Rule {
    pub id: String,
    pub rule: DesignRule,
}

/// Device families a PDK provides.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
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

/// A device the PDK offers, with its SPICE model and parameter names.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DeviceDef {
    pub name: String,
    pub kind: DeviceKind,
    pub spice_model: String,
    pub terminals: Vec<String>,
    pub parameters: Vec<String>,
}

/// A process corner: its name and the model library section that selects it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Corner {
    pub name: String,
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

/// How much of a PDK's rule deck each engine covers.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct RuleCoverage {
    pub native: Vec<String>,
    pub external_only: Vec<String>,
    pub unsupported: Vec<String>,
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
}

impl Technology {
    /// TODO(M2): The layer with this name.
    pub fn layer(&self, name: &str) -> Result<&LayerDef> {
        Err(Refusal::not_implemented("pdk::Technology::layer", "§8"))
    }

    /// TODO(M2): The layer with these GDS numbers.
    pub fn layer_by_gds(&self, gds: GdsLayer) -> Result<&LayerDef> {
        Err(Refusal::not_implemented("pdk::Technology::layer_by_gds", "§8"))
    }

    /// TODO(M2): Rules that constrain this layer.
    pub fn rules_for(&self, layer: LayerId) -> Result<Vec<&Rule>> {
        Err(Refusal::not_implemented("pdk::Technology::rules_for", "§8"))
    }

    /// TODO(M2): The device with this name.
    pub fn device(&self, name: &str) -> Result<&DeviceDef> {
        Err(Refusal::not_implemented("pdk::Technology::device", "§8"))
    }

    /// TODO(M2): Vias that connect these two conducting layers, bottom first.
    pub fn via_between(&self, bottom: LayerId, top: LayerId) -> Result<Vec<&ViaDef>> {
        Err(Refusal::not_implemented("pdk::Technology::via_between", "§8"))
    }

    /// TODO(M2): What native and external DRC cover of this PDK's rules.
    pub fn coverage(&self) -> Result<RuleCoverage> {
        Err(Refusal::not_implemented("pdk::Technology::coverage", "§8"))
    }
}

/// TODO(M2): Load a technology package from an installed PDK directory.
pub fn load(dir: &FsPath) -> Result<Technology> {
    Err(Refusal::not_implemented("pdk::load", "§8"))
}

/// TODO(M2): Hash an installed PDK and compare it with a project's lock.
pub fn verify(lock: &PdkLock, dir: &FsPath) -> Result<bool> {
    Err(Refusal::not_implemented("pdk::verify", "§8"))
}

/// TODO(M2): Install a PDK version from its upstream release into `dest`, returning its lock.
pub fn install(name: &str, version: &str, dest: &FsPath) -> Result<PdkLock> {
    Err(Refusal::not_implemented("pdk::install", "§8"))
}

/// TODO(M2): PDKs installed under `root`.
pub fn list_installed(root: &FsPath) -> Result<Vec<PdkLock>> {
    Err(Refusal::not_implemented("pdk::list_installed", "§8"))
}

/// TODO(M2): Read a PDK's GDS layer map file into layer definitions.
pub fn read_layer_map(text: &str) -> Result<Vec<LayerDef>> {
    Err(Refusal::not_implemented("pdk::read_layer_map", "§8"))
}

/// TODO(M2): Read the design rules SiliconCraft can express from a PDK's rule description.
pub fn read_rules(text: &str) -> Result<Vec<Rule>> {
    Err(Refusal::not_implemented("pdk::read_rules", "§8"))
}
