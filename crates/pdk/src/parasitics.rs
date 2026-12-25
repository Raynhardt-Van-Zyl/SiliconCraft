//! What wires add to a circuit, declared by an installed technology package.
//!
//! So far this is the capacitance of a wire to the substrate. `docs/pdk-package-format.md` says what the two values of a
//! layer mean and where to take them from.

use std::collections::BTreeMap;
use std::fmt;

use serde::Deserialize;

use super::fingerprint::PARASITICS;
use super::package::parse_toml;
use super::{DeviceDef, LayerDef, LayerId, LayerPurpose, Refusal, Result, ViaDef};

#[cfg(test)]
mod tests;

/// The longest `source`, in bytes.
const MAX_SOURCE_BYTES: usize = 500;
/// Decimal places of a value.
const PLACES: usize = 6;
/// The largest value, in aF/um2 or aF/um. It is far above any wire: a gate on 1 nm of oxide has 34,500 aF/um2.
const MAX_VALUE: u64 = 1_000_000;

/// The values of `parasitics.toml`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WireParasitics {
    /// One line: the document, the process condition and the temperature that the values hold for. Everything that shows a
    /// number made from them shows it too.
    pub source: String,
    /// In layer ID order, each layer once, at least one.
    pub capacitances: Vec<WireCapacitance>,
}

impl WireParasitics {
    /// The values of a layer, if the package declares them.
    pub fn capacitance(&self, layer: LayerId) -> Option<&WireCapacitance> {
        self.capacitances.iter().find(|capacitance| capacitance.layer == layer)
    }
}

/// The capacitance to the substrate of a wire that has nothing else near it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct WireCapacitance {
    pub layer: LayerId,
    /// For each um2 of area, in aF.
    pub area: Millionths,
    /// For each um of outline, in aF.
    pub edge: Millionths,
}

/// A decimal above 0 and at most 1,000,000 with at most six places. It is held as a whole number of millionths, so it is exact.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct Millionths(u64);

impl Millionths {
    /// The decimal with this many millionths. Refuses 0 and more than 10^12.
    pub fn new(millionths: u64) -> Result<Self> {
        if (1..=MAX_VALUE * 1_000_000).contains(&millionths) {
            Ok(Self(millionths))
        } else {
            Err(Refusal::invalid("pdk::Millionths::new", format!("{millionths} millionths are not above 0 and at most {MAX_VALUE}")))
        }
    }

    /// 1 to 10^12.
    pub const fn get(self) -> u64 {
        self.0
    }

    /// Digits with at most one point, which has digits on both sides.
    fn parse(text: &str) -> Option<Self> {
        let (whole, fraction) = text.split_once('.').unwrap_or((text, "0"));
        let is_number = |digits: &str| !digits.is_empty() && digits.bytes().all(|byte| byte.is_ascii_digit());
        if !is_number(whole) || !is_number(fraction) || fraction.len() > PLACES {
            return None;
        }
        Self::new(format!("{whole}{fraction:0<PLACES$}").parse().ok()?).ok()
    }
}

/// The shortest decimal, such as `62.3`.
impl fmt::Display for Millionths {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let (whole, rest) = (self.0 / 1_000_000, self.0 % 1_000_000);
        if rest == 0 {
            return write!(f, "{whole}");
        }
        let fraction = format!("{rest:0PLACES$}");
        write!(f, "{whole}.{}", fraction.trim_end_matches('0'))
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ParasiticsFile {
    source: String,
    wire_capacitances: Vec<toml::Table>,
}

/// Read `parasitics.toml`. Its layers are checked against the rest of the package.
pub(super) fn parse_parasitics(
    what: &'static str,
    text: &str,
    layers: &[LayerDef],
    vias: &[ViaDef],
    devices: &[DeviceDef],
) -> Result<WireParasitics> {
    let invalid = |reason: String| Refusal::invalid(what, format!("{PARASITICS}: {reason}"));
    let ParasiticsFile { source, wire_capacitances } = parse_toml(what, PARASITICS, text)?;
    check_source(&source).map_err(|reason| invalid(format!("source {reason}")))?;
    if wire_capacitances.is_empty() {
        return Err(invalid("wire_capacitances must have at least one entry".into()));
    }
    let mut capacitances = BTreeMap::new();
    for (entry, mut fields) in (1..).zip(wire_capacitances) {
        let Some(toml::Value::Integer(id)) = fields.remove("layer") else {
            return Err(invalid(format!("wire_capacitances entry {entry} requires a whole number layer")));
        };
        let Some(layer) = layers.iter().find(|layer| i64::from(layer.id.0) == id) else {
            return Err(invalid(format!("wire_capacitances entry {entry} has layer {id}, which is not a layer of the package")));
        };
        let of_layer = |reason: String| invalid(format!("layer {:?} (ID {id}) {reason}", layer.name));
        check_layer(layer, vias, devices).map_err(of_layer)?;
        let mut value = |field: &str| read_value(field, fields.remove(field)).map_err(of_layer);
        let capacitance = WireCapacitance { layer: layer.id, area: value("area_af_per_um2")?, edge: value("edge_af_per_um")? };
        if let Some(field) = fields.keys().next() {
            return Err(of_layer(format!("has the unknown field {field:?}")));
        }
        if capacitances.insert(layer.id, capacitance).is_some() {
            return Err(of_layer("has two entries".into()));
        }
    }
    Ok(WireParasitics { source, capacitances: capacitances.into_values().collect() })
}

/// The source goes into the header of a SPEF file, which can hold neither quotes nor line ends.
fn check_source(source: &str) -> std::result::Result<(), &'static str> {
    if source.is_empty() || source.trim() != source {
        return Err("must say which document, process condition and temperature the values are for, without blanks at its ends");
    }
    if source.len() > MAX_SOURCE_BYTES {
        return Err("must have at most 500 bytes");
    }
    if source.contains(|c: char| c == '"' || c.is_control() || matches!(c, '\u{2028}' | '\u{2029}')) {
        return Err("must be one line without control characters and double quotes");
    }
    Ok(())
}

/// Whether wires on this layer can have a value of their own.
fn check_layer(layer: &LayerDef, vias: &[ViaDef], devices: &[DeviceDef]) -> std::result::Result<(), String> {
    if !layer.conducting {
        return Err("does not conduct, so it has no wires".into());
    }
    if layer.purpose != LayerPurpose::Drawing {
        let purpose = layer.purpose.name();
        return Err(format!("has the purpose {purpose}: declare the layer that the metal is drawn on, or its wires could count twice"));
    }
    if let Some(via) = vias.iter().find(|via| via.cut == layer.id) {
        return Err(format!("has the cuts of via {:?}, and cuts are not counted", via.name));
    }
    let is_active = |device: &&DeviceDef| {
        let layout = device.layout.as_ref();
        layout.is_some_and(|layout| layout.active == layer.id || layout.bulk_tap.as_ref().is_some_and(|tap| tap.active == layer.id))
    };
    if let Some(device) = devices.iter().find(is_active) {
        return Err(format!("is the active of device {:?}, and the capacitance of its junctions belongs to the device model", device.name));
    }
    Ok(())
}

fn read_value(field: &str, value: Option<toml::Value>) -> std::result::Result<Millionths, String> {
    let read = match &value {
        None => return Err(format!("needs {field}: both values are required, because the area alone can be a small part of the whole")),
        Some(toml::Value::Integer(value)) => u64::try_from(*value).ok().and_then(|value| Millionths::new(value.checked_mul(1_000_000)?).ok()),
        Some(toml::Value::String(text)) => Millionths::parse(text),
        Some(_) => return Err(format!("{field} must be a whole number, or a string such as \"62.3\" for decimal places")),
    };
    read.ok_or_else(|| format!("{field} must be above 0 and at most {MAX_VALUE}, in digits with at most {PLACES} decimal places"))
}
