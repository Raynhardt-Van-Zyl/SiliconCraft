//! Which native layer the layer numbers of a file stand for.

use std::collections::BTreeMap;

use siliconcraft_pdk::{GdsLayer, LayerId};

/// Looks up the numbers of one file. Two pairs of them that are in use may not end up on one layer.
pub(crate) struct Layers<'a> {
    format: &'static str,
    map: &'a BTreeMap<GdsLayer, LayerId>,
    used: BTreeMap<LayerId, GdsLayer>,
}

impl<'a> Layers<'a> {
    pub(crate) fn new(format: &'static str, map: &'a BTreeMap<GdsLayer, LayerId>) -> Self {
        Self { format, map, used: BTreeMap::new() }
    }

    /// The layer of a shape that the file has as a `record`, or the reason why there is none.
    pub(crate) fn native(&mut self, pair: GdsLayer, record: &str) -> Result<LayerId, String> {
        let &layer = self.map.get(&pair).ok_or_else(|| format!("unmapped {} pair {}/{} on {record}", self.format, pair.layer, pair.datatype))?;
        match self.used.insert(layer, pair) {
            Some(previous) if previous != pair => Err(format!("{} pairs {previous:?} and {pair:?} both map to {layer:?}", self.format)),
            _ => Ok(layer),
        }
    }
}
