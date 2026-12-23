//! The conductor that a pin or label layer belongs to.

use std::collections::{BTreeMap, BTreeSet};

use super::{LayerDef, LayerId, LayerPurpose, Refusal, Result, ViaDef};

#[cfg(test)]
mod tests;

/// Check the `conductor` of every layer, in the order of the layers. The first one that is wrong is refused with the
/// name of its layer.
///
/// Only a pin or label layer that does not conduct may have one, and it has to be another layer that conducts, is
/// for drawing and has no `conductor` of its own. Neither of the two may be the cut layer of a via.
///
/// Loading a package and extracting nets both use this function. `vias` is empty when only a layer map is read.
pub fn check_conductors(what: &'static str, layers: &[LayerDef], vias: &[ViaDef]) -> Result<()> {
    let by_id: BTreeMap<LayerId, &LayerDef> = layers.iter().map(|layer| (layer.id, layer)).collect();
    let cuts: BTreeSet<LayerId> = vias.iter().map(|via| via.cut).collect();
    for layer in layers {
        let Some(id) = layer.conductor else { continue };
        if let Err(problem) = check(layer, id, &by_id, &cuts) {
            return Err(Refusal::invalid(what, format!("layer {:?} (ID {}) has conductor {}, {problem}", layer.name, layer.id.0, id.0)));
        }
    }
    Ok(())
}

fn check(layer: &LayerDef, id: LayerId, layers: &BTreeMap<LayerId, &LayerDef>, cuts: &BTreeSet<LayerId>) -> std::result::Result<(), String> {
    if !layer.purpose.annotates() {
        return Err("but only a layer with the purpose pin or label can belong to a conductor".into());
    }
    if layer.conducting {
        return Err("but it conducts itself, so its shapes are conductors of their own".into());
    }
    if id == layer.id {
        return Err("which is the layer itself".into());
    }
    let Some(conductor) = layers.get(&id) else {
        return Err("which is not a layer of the package".into());
    };
    let name = &conductor.name;
    if conductor.conductor.is_some() {
        return Err(format!("but {name:?} has a conductor itself: name the layer that the metal is drawn on"));
    }
    if !conductor.conducting {
        return Err(format!("but {name:?} does not conduct"));
    }
    if conductor.purpose != LayerPurpose::Drawing {
        return Err(format!("but {name:?} is not for drawing: name the layer that the metal is drawn on"));
    }
    if cuts.contains(&layer.id) {
        return Err(format!("but a via has its cuts on {:?}", layer.name));
    }
    if cuts.contains(&id) {
        return Err(format!("but a via has its cuts on {name:?}"));
    }
    Ok(())
}
