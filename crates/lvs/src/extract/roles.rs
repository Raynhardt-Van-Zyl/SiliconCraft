//! What the technology says about transistors: which layers play which part, and which declaration fits.

use std::collections::{BTreeMap, BTreeSet};

use siliconcraft_geometry::Coord;
use siliconcraft_netlist::is_name;
use siliconcraft_pdk::{DeviceDef, DeviceKind, LayerId, MosLayout, Technology};

use super::WHAT;
use crate::circuit::folded;
use crate::{Refusal, Result};

/// The part a layer plays in every device that names it. Doping is that of the drawn layer: the source
/// and drain of an NMOS device and the well tap of a PMOS device share the n-type implant.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Role {
    Active,
    Gate,
    Implant { n_type: bool },
    Well { n_type: bool },
    Marker,
}

impl Role {
    fn text(self) -> &'static str {
        match self {
            Self::Active => "active",
            Self::Gate => "gate",
            Self::Implant { n_type: true } => "n-type implant",
            Self::Implant { n_type: false } => "p-type implant",
            Self::Well { n_type: true } => "n-type well",
            Self::Well { n_type: false } => "p-type well",
            Self::Marker => "marker",
        }
    }
}

/// A device that can be recognised.
pub(super) struct Known<'a> {
    pub(super) device: &'a DeviceDef,
    pub(super) layout: &'a MosLayout,
    /// Every layer that covers the whole device, in ID order: implant, well and markers.
    covers: Vec<LayerId>,
}

pub(super) struct Roles<'a> {
    layers: BTreeMap<LayerId, Role>,
    pub(super) devices: Vec<Known<'a>>,
    /// The active layer of every tap, with the implant and well over it, and the smallest square that it has to hold where
    /// it abuts other diffusion.
    taps: BTreeMap<(LayerId, Vec<LayerId>), Option<Coord>>,
}

/// Layers in ID order, each once.
fn sorted(layers: impl IntoIterator<Item = LayerId>) -> Vec<LayerId> {
    layers.into_iter().collect::<BTreeSet<_>>().into_iter().collect()
}

impl<'a> Roles<'a> {
    /// Read the layer roles of all devices together. [`Technology`] is a plain struct, and package loading
    /// checks the roles within each device only, so what recognition relies on is checked here.
    pub(super) fn read(technology: &'a Technology) -> Result<Self> {
        let mut roles = Self { layers: BTreeMap::new(), devices: Vec::new(), taps: BTreeMap::new() };
        for device in &technology.devices {
            let Some(layout) = &device.layout else {
                continue;
            };
            let invalid = |reason: String| Refusal::invalid(WHAT, format!("device {:?} {reason}", device.name));
            let n_type = match device.kind {
                DeviceKind::Nmos => true,
                DeviceKind::Pmos => false,
                kind => return Err(invalid(format!("is a {kind:?} with the layout of a MOS transistor"))),
            };
            if device.terminals.len() != 4 {
                return Err(invalid(format!("has {} terminals, and a MOS transistor has 4", device.terminals.len())));
            }
            if !n_type && layout.well.is_none() {
                return Err(invalid("is a PMOS transistor without a well, which would sit in the p-type substrate".to_owned()));
            }
            if !is_name(&device.spice_model) {
                return Err(invalid(format!("has the model {:?}, which cannot be a name in a netlist", device.spice_model)));
            }
            let mut names = BTreeSet::new();
            if let Some(twice) = device.parameters.iter().find(|name| !names.insert(folded(name))) {
                return Err(invalid(format!("declares the parameter {twice:?} twice")));
            }
            let tap = layout.bulk_tap.as_ref();
            let drawn = [(Some(layout.active), Role::Active), (tap.map(|tap| tap.active), Role::Active), (Some(layout.gate), Role::Gate)];
            let covers = [
                (layout.implant, Role::Implant { n_type }),
                (tap.and_then(|tap| tap.implant), Role::Implant { n_type: !n_type }),
                (layout.well, Role::Well { n_type: !n_type }),
            ];
            let markers = layout.markers.iter().map(|&marker| (Some(marker), Role::Marker));
            for (layer, role) in drawn.into_iter().chain(covers).chain(markers) {
                if let Some(layer) = layer {
                    roles.assign(technology, device, layer, role)?;
                }
            }
            if let Some(tap) = tap {
                if tap.abutted_min.is_some_and(|min| min <= 0) {
                    return Err(invalid("has a smallest abutted tap that is not positive".to_owned()));
                }
                let layers = (tap.active, sorted([tap.implant, layout.well].into_iter().flatten()));
                if *roles.taps.entry(layers).or_insert(tap.abutted_min) != tap.abutted_min {
                    return Err(invalid("has a tap with the layers of another one and another smallest abutted size".to_owned()));
                }
            }
            let covers = sorted([layout.implant, layout.well].into_iter().flatten().chain(layout.markers.iter().copied()));
            roles.devices.push(Known { device, layout, covers });
        }
        if roles.devices.is_empty() {
            let reason = format!("technology {:?} declares no device with a layout, so no transistor can be recognised", technology.name);
            return Err(Refusal::unsupported(WHAT, reason));
        }
        for Known { device, layout, .. } in &roles.devices {
            let source = (layout.active, sorted([layout.implant, layout.well].into_iter().flatten()));
            if roles.taps.contains_key(&source) {
                let reason = format!(
                    "the source and drain of device {:?} have the active, implant and well layers of a declared tap, so the two cannot be told apart",
                    device.name
                );
                return Err(Refusal::unsupported(WHAT, reason));
            }
        }
        Ok(roles)
    }

    fn assign(&mut self, technology: &Technology, device: &DeviceDef, layer: LayerId, role: Role) -> Result<()> {
        let refuse = |reason: String| Err(Refusal::invalid(WHAT, format!("device {:?} has {reason}", device.name)));
        let Some(declared) = technology.layers.iter().find(|declared| declared.id == layer) else {
            return refuse(format!("the {} layer {}, which the technology does not declare", role.text(), layer.0));
        };
        let is_drawn = matches!(role, Role::Active | Role::Gate);
        if declared.conducting != is_drawn {
            let problem = if is_drawn { "does not conduct" } else { "conducts, so its shapes would be nets of their own" };
            return refuse(format!("the {} layer {}, which {problem}", role.text(), layer.0));
        }
        let first = *self.layers.entry(layer).or_insert(role);
        if first != role {
            let reason = format!("layer {} as its {}, and it is also used as {} layer", layer.0, role.text(), first.text());
            return refuse(reason);
        }
        Ok(())
    }

    fn with(&self, test: impl Fn(Role) -> bool) -> Vec<LayerId> {
        self.layers.iter().filter(|(_, role)| test(**role)).map(|(&layer, _)| layer).collect()
    }

    pub(super) fn actives(&self) -> Vec<LayerId> {
        self.with(|role| role == Role::Active)
    }

    pub(super) fn gates(&self) -> Vec<LayerId> {
        self.with(|role| role == Role::Gate)
    }

    pub(super) fn implants(&self) -> Vec<LayerId> {
        self.with(|role| matches!(role, Role::Implant { .. }))
    }

    /// Every implant, well and marker layer.
    pub(super) fn covers(&self) -> Vec<LayerId> {
        self.with(|role| !matches!(role, Role::Active | Role::Gate))
    }

    /// The well layers, and whether each is n-type.
    pub(super) fn wells(&self) -> Vec<(LayerId, bool)> {
        let wells = self.layers.iter().filter_map(|(&layer, role)| if let Role::Well { n_type } = role { Some((layer, *n_type)) } else { None });
        wells.collect()
    }

    pub(super) fn is_well(&self, layer: LayerId) -> bool {
        matches!(self.layers.get(&layer), Some(Role::Well { .. }))
    }

    pub(super) fn is_marker(&self, layer: LayerId) -> bool {
        self.layers.get(&layer) == Some(&Role::Marker)
    }

    pub(super) fn has_role(&self, layer: LayerId) -> bool {
        self.layers.contains_key(&layer)
    }

    /// The declarations with exactly these layers. `covers` is in ID order.
    pub(super) fn devices_with(&self, active: LayerId, gate: LayerId, covers: &[LayerId]) -> Vec<&Known<'a>> {
        self.devices.iter().filter(|known| known.layout.active == active && known.layout.gate == gate && known.covers == covers).collect()
    }

    /// Whether diffusion under exactly these layers is the source and drain of some device. `covers` is in ID order.
    pub(super) fn is_source(&self, active: LayerId, covers: &[LayerId]) -> bool {
        self.devices.iter().any(|known| known.layout.active == active && known.covers == covers)
    }

    /// Whether diffusion under exactly these implants and wells is a declared tap, and then its smallest size where it abuts
    /// other diffusion, if it may do that. `covers` is in ID order.
    pub(super) fn tap(&self, active: LayerId, covers: &[LayerId]) -> Option<Option<Coord>> {
        self.taps.get(&(active, covers.to_vec())).copied()
    }

    /// Whether some tap may abut other diffusion on this active layer.
    pub(super) fn may_abut(&self, active: LayerId) -> bool {
        self.taps.iter().any(|((layer, _), min)| *layer == active && min.is_some())
    }
}
