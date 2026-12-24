//! What the technology says about layers: which conduct, and which cuts join them.

use std::collections::BTreeMap;

use siliconcraft_pdk::{LayerId, Technology, check_conductors};

use crate::{Refusal, Result};

/// The part a declared layer plays in connectivity. A layer can conduct and hold cuts as well.
#[derive(Debug, Default)]
pub(crate) struct Layer {
    pub(crate) conducting: bool,
    /// The conducting layer that this pin or label layer belongs to.
    pub(crate) conductor: Option<LayerId>,
    /// The bottom and top layer of every via definition whose cut is on this layer.
    vias: Vec<[LayerId; 2]>,
    /// The layers named in `vias`, in ID order.
    pub(crate) lands_on: Vec<LayerId>,
}

impl Layer {
    pub(crate) fn is_cut(&self) -> bool {
        !self.vias.is_empty()
    }

    /// The layers joined by a cut that covers the `landed` layers: both layers of every via
    /// definition that finds its bottom and its top among them.
    pub(crate) fn joined(&self, landed: &[LayerId]) -> Vec<LayerId> {
        let complete = self.vias.iter().filter(|via| via.iter().all(|layer| landed.contains(layer)));
        let mut layers: Vec<_> = complete.flatten().copied().collect();
        layers.sort_unstable();
        layers.dedup();
        layers
    }
}

/// Read the declared layers and vias. [`Technology`] is a plain struct, so the promises package
/// loading makes about it are checked again here.
pub(crate) fn read_layers(what: &'static str, technology: &Technology) -> Result<BTreeMap<LayerId, Layer>> {
    let mut layers = BTreeMap::new();
    for layer in &technology.layers {
        let read = Layer { conducting: layer.conducting, conductor: layer.conductor, ..Layer::default() };
        if layers.insert(layer.id, read).is_some() {
            return Err(Refusal::invalid(what, format!("the technology declares layer {} twice", layer.id.0)));
        }
    }
    match layers.values().filter(|layer| layer.conducting).count() {
        0 => return Err(Refusal::invalid(what, format!("technology {:?} declares no conducting layer", technology.name))),
        // A package may leave out its via file. Every contact would then be passed over in silence.
        count @ 2.. if technology.vias.is_empty() => {
            let reason = format!("technology {:?} declares {count} conducting layers and no via that could join them", technology.name);
            return Err(Refusal::invalid(what, reason));
        }
        _ => {}
    }
    for via in &technology.vias {
        let conducts = |layer| layers.get(&layer).is_some_and(|layer: &Layer| layer.conducting);
        if !conducts(via.bottom) || !conducts(via.top) || via.bottom == via.top || [via.bottom, via.top].contains(&via.cut) {
            return Err(Refusal::invalid(what, format!("via {:?} must join two different conducting layers through a third layer", via.name)));
        }
        let Some(cut) = layers.get_mut(&via.cut) else {
            return Err(Refusal::invalid(what, format!("via {:?} has its cut on undeclared layer {}", via.name, via.cut.0)));
        };
        cut.vias.push([via.bottom, via.top]);
        cut.lands_on.extend([via.bottom, via.top]);
    }
    check_conductors(what, &technology.layers, &technology.vias)?;
    for layer in layers.values_mut() {
        layer.lands_on.sort_unstable();
        layer.lands_on.dedup();
    }
    Ok(layers)
}
