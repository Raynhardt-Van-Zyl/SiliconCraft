//! Native device declarations from an installed technology package.

use std::collections::{BTreeMap, BTreeSet};

use serde::Deserialize;
use siliconcraft_geometry::{Coord, Point, is_on_grid};

use super::declarations::identifier;
use super::fingerprint::DEVICES;
use super::package::parse_toml;
use super::{BulkTap, DeviceDef, DeviceKind, LayerDef, LayerId, LayerPurpose, MosLayout, Refusal, Result, SizeLimits, SpiceDefinition, ViaDef};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct DeviceDeck {
    devices: Vec<toml::Table>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct DeviceRecord {
    kind: DeviceKind,
    spice_model: String,
    spice_definition: SpiceDefinition,
    terminals: Vec<String>,
    parameters: Vec<String>,
    #[serde(default)]
    optional_parameters: Vec<String>,
    finger_count: Option<String>,
    layout: Option<toml::Table>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct LayoutRecord {
    active: LayerId,
    gate: LayerId,
    implant: Option<LayerId>,
    well: Option<LayerId>,
    #[serde(default)]
    markers: Vec<LayerId>,
    source_drain_via: String,
    gate_via: String,
    bulk_tap: Option<TapRecord>,
    min_width_nm: Coord,
    max_width_nm: Option<Coord>,
    min_length_nm: Coord,
    max_length_nm: Option<Coord>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct TapRecord {
    active: LayerId,
    implant: Option<LayerId>,
    via: String,
    abutted_min_nm: Option<Coord>,
}

/// Whether every SPICE dialect reads this as one word: ASCII letters, digits and underscores.
pub(super) fn is_spice_word(name: &str) -> bool {
    !name.is_empty() && name.bytes().all(|byte| byte.is_ascii_alphanumeric() || byte == b'_')
}

/// A word that can't be taken for a number: `R1 a b 2k` reads `2k` as a value, never as a model.
fn is_spice_name(name: &str) -> bool {
    is_spice_word(name) && !name.starts_with(|first: char| first.is_ascii_digit())
}

/// Usual names of each terminal, in SPICE netlist order: the short name, the full name, then others.
const fn usual_terminals(kind: DeviceKind) -> &'static [&'static [&'static str]] {
    match kind {
        DeviceKind::Nmos | DeviceKind::Pmos => &[&["d", "drain"], &["g", "gate"], &["s", "source"], &["b", "bulk", "body"]],
        DeviceKind::Npn | DeviceKind::Pnp => &[&["c", "collector"], &["b", "base"], &["e", "emitter"], &["s", "substrate", "sub"]],
        DeviceKind::Diode => &[&["a", "anode", "p"], &["k", "cathode", "c", "n"]],
        DeviceKind::Resistor | DeviceKind::Capacitor | DeviceKind::Inductor => &[&[], &[]],
    }
}

/// The entry being read, so every refusal names the file and the device.
struct Device<'a> {
    what: &'static str,
    name: &'a str,
    kind: DeviceKind,
}

impl Device<'_> {
    fn invalid(&self, reason: impl std::fmt::Display) -> Refusal {
        Refusal::invalid(self.what, format!("{DEVICES}: device {:?} {reason}", self.name))
    }

    fn unsupported(&self, reason: impl std::fmt::Display) -> Refusal {
        Refusal::unsupported(self.what, format!("{DEVICES}: device {:?} {reason}", self.name))
    }

    /// SPICE ignores letter case, so names that differ only in case would be one name in a netlist.
    fn check_distinct(&self, role: &str, names: &[String]) -> Result<()> {
        let mut seen = BTreeMap::new();
        for name in names {
            if let Some(other) = seen.insert(name.to_ascii_lowercase(), name) {
                return Err(self.invalid(format!("has {role}s {other:?} and {name:?}, which SPICE reads as one name")));
            }
        }
        Ok(())
    }

    fn check_terminals(&self, terminals: &[String]) -> Result<()> {
        let usual = usual_terminals(self.kind);
        let least = if matches!(self.kind, DeviceKind::Npn | DeviceKind::Pnp) { 3 } else { usual.len() };
        if !(least..=usual.len()).contains(&terminals.len()) {
            let count = if least == usual.len() { least.to_string() } else { format!("{least} or {}", usual.len()) };
            return Err(self.invalid(format!("requires {count} terminals, not {}", terminals.len())));
        }
        for (position, name) in terminals.iter().enumerate() {
            if !is_spice_word(name) {
                return Err(self.invalid(format!("has invalid terminal {name:?}: use ASCII letters, digits and underscores")));
            }
            let usual_position = usual.iter().position(|names| names.iter().any(|usual| name.eq_ignore_ascii_case(usual)));
            if usual_position.is_some_and(|usual| usual != position) {
                let order: Vec<_> = usual.iter().filter_map(|names| names.get(1).copied()).collect();
                return Err(self.invalid(format!("has terminal {name:?} in the wrong place: SPICE netlist order is {}", order.join(", "))));
            }
        }
        self.check_distinct("terminal", terminals)
    }

    fn check_parameters(&self, parameters: &[String]) -> Result<()> {
        if let Some(name) = parameters.iter().find(|name| !is_spice_name(name)) {
            return Err(self.invalid(format!("has invalid parameter {name:?}: use ASCII letters, digits and underscores, with no digit first")));
        }
        self.check_distinct("parameter", parameters)
    }

    /// An entry that names no parameter would leave the one it means required, so it is refused.
    fn check_optional_parameters(&self, parameters: &[String], optional: &[String]) -> Result<()> {
        let mut seen = BTreeSet::new();
        for name in optional {
            if !parameters.contains(name) {
                let spelling = parameters.iter().find(|parameter| parameter.eq_ignore_ascii_case(name));
                let hint = spelling.map(|parameter| format!(", only {parameter:?}")).unwrap_or_default();
                return Err(self.invalid(format!("has optional parameter {name:?}, which is not in its parameters{hint}")));
            }
            if !seen.insert(name) {
                return Err(self.invalid(format!("lists the optional parameter {name:?} twice")));
            }
        }
        Ok(())
    }

    /// The number of fingers divides `w`, so both have to be parameters, and different ones.
    fn check_finger_count(&self, parameters: &[String], count: Option<&str>) -> Result<()> {
        let Some(name) = count else { return Ok(()) };
        if !matches!(self.kind, DeviceKind::Nmos | DeviceKind::Pmos) {
            return Err(self.unsupported("has a finger_count, but only MOS devices have fingers"));
        }
        if !parameters.iter().any(|parameter| parameter == name) {
            return Err(self.invalid(format!("has the finger_count {name:?}, which is not in its parameters")));
        }
        if ["w", "l", "m"].iter().any(|other| name.eq_ignore_ascii_case(other)) {
            return Err(self.invalid(format!("has the finger_count {name:?}, which has another meaning for every transistor")));
        }
        if !parameters.iter().any(|parameter| parameter.eq_ignore_ascii_case("w")) {
            return Err(self.invalid(format!("has the finger_count {name:?} and no parameter w for it to divide")));
        }
        Ok(())
    }

    fn size_limits(&self, dimension: &str, min: Coord, max: Option<Coord>, grid: Coord) -> Result<SizeLimits> {
        if min <= 0 {
            return Err(self.invalid(format!("layout: min_{dimension}_nm must be positive")));
        }
        if max.is_some_and(|max| max < min) {
            return Err(self.invalid(format!("layout: max_{dimension}_nm must be at least min_{dimension}_nm")));
        }
        for (bound, value) in [("min", Some(min)), ("max", max)] {
            if let Some(value) = value
                && !is_on_grid(Point { x: value, y: 0 }, grid)?
            {
                return Err(self.invalid(format!("layout: {bound}_{dimension}_nm must be a multiple of the {grid} nm manufacturing grid")));
            }
        }
        Ok(SizeLimits { min, max })
    }
}

/// The parts of the package that a device layout refers to.
struct Process<'a> {
    grid: Coord,
    layers: BTreeMap<LayerId, &'a LayerDef>,
    vias: BTreeMap<&'a str, &'a ViaDef>,
}

impl Process<'_> {
    fn mos_layout(&self, device: &Device, record: LayoutRecord) -> Result<MosLayout> {
        let roles = self.check_roles(device, &record)?;
        self.check_via(device, "source_drain_via", &record.source_drain_via, record.active, &roles)?;
        self.check_via(device, "gate_via", &record.gate_via, record.gate, &roles)?;
        let bulk_tap = record
            .bulk_tap
            .map(|tap| {
                self.check_via(device, "bulk_tap.via", &tap.via, tap.active, &roles)?;
                if let Some(min) = tap.abutted_min_nm {
                    if tap.active != record.active {
                        return Err(device.invalid("layout: bulk_tap.abutted_min_nm needs a tap on the active layer of the device"));
                    }
                    if min <= 0 || !is_on_grid(Point { x: min, y: 0 }, self.grid)? {
                        let grid = self.grid;
                        return Err(device
                            .invalid(format!("layout: bulk_tap.abutted_min_nm must be a positive multiple of the {grid} nm manufacturing grid")));
                    }
                }
                Ok(BulkTap { active: tap.active, implant: tap.implant, via: tap.via, abutted_min: tap.abutted_min_nm })
            })
            .transpose()?;
        Ok(MosLayout {
            active: record.active,
            gate: record.gate,
            implant: record.implant,
            well: record.well,
            markers: record.markers,
            source_drain_via: record.source_drain_via,
            gate_via: record.gate_via,
            bulk_tap,
            width: device.size_limits("width", record.min_width_nm, record.max_width_nm, self.grid)?,
            length: device.size_limits("length", record.min_length_nm, record.max_length_nm, self.grid)?,
        })
    }

    /// Each layer has one role, because a layer in two roles would draw or recognise a different
    /// device. Only the active layer may serve the device and its tap, told apart by implant.
    /// Returns the role of each layer.
    fn check_roles(&self, device: &Device, record: &LayoutRecord) -> Result<BTreeMap<LayerId, &'static str>> {
        let mut drawn = vec![("active", record.active), ("gate", record.gate)];
        let mut covers: Vec<_> =
            [("implant", record.implant), ("well", record.well)].into_iter().filter_map(|(role, id)| Some((role, id?))).collect();
        covers.extend(record.markers.iter().map(|&id| ("markers", id)));
        if let Some(tap) = &record.bulk_tap {
            if tap.active != record.active {
                drawn.push(("bulk_tap.active", tap.active));
            } else if tap.implant.is_none() && record.implant.is_none() {
                return Err(device.invalid("layout: bulk_tap needs its own active or implant layer to differ from the source and drain"));
            }
            covers.extend(tap.implant.map(|id| ("bulk_tap.implant", id)));
        }
        let drawn = drawn.into_iter().map(|(role, id)| (role, id, false));
        let covers = covers.into_iter().map(|(role, id)| (role, id, true));
        let mut roles = BTreeMap::new();
        for (role, id, may_be_marker) in drawn.chain(covers) {
            let layer = self.layers.get(&id).ok_or_else(|| device.invalid(format!("layout: {role} refers to unknown layer ID {}", id.0)))?;
            if layer.purpose != LayerPurpose::Drawing && !(may_be_marker && layer.purpose == LayerPurpose::Marker) {
                let purposes = if may_be_marker { "drawing or marker" } else { "drawing" };
                return Err(device.invalid(format!("layout: {role} layer {:?} (ID {}) must have the purpose {purposes}", layer.name, id.0)));
            }
            if let Some(other) = roles.insert(id, role) {
                return Err(device.invalid(format!("layout: {other} and {role} both name layer {:?} (ID {})", layer.name, id.0)));
            }
        }
        Ok(roles)
    }

    /// A contact leads up from the layer it connects to one that has no role in the device. One that
    /// ended on another device layer would short two terminals, and an implant, well or marker drawn
    /// on the contact's own layers would add cuts or metal. The contact itself is drawn, so its layers
    /// have the drawing purpose.
    fn check_via(&self, device: &Device, role: &str, name: &str, bottom: LayerId, roles: &BTreeMap<LayerId, &str>) -> Result<()> {
        let via = self.vias.get(name).ok_or_else(|| device.invalid(format!("layout: {role} refers to unknown via {name:?}")))?;
        if via.bottom != bottom {
            return Err(device.invalid(format!("layout: {role} {name:?} starts on layer ID {}, not on layer ID {}", via.bottom.0, bottom.0)));
        }
        for (part, id) in [("cut", via.cut), ("top", via.top)] {
            if let Some(other) = roles.get(&id) {
                return Err(device.invalid(format!("layout: {role} {name:?} has the {part} layer ID {}, which {other} also names", id.0)));
            }
            if let Some(layer) = self.layers.get(&id)
                && layer.purpose != LayerPurpose::Drawing
            {
                let reason =
                    format!("layout: {role} {name:?} has the {part} layer {:?} (ID {}), which must have the purpose drawing", layer.name, id.0);
                return Err(device.invalid(reason));
            }
        }
        Ok(())
    }
}

/// How an earlier device refers to a SPICE model.
struct ModelUse {
    spelling: String,
    kind: DeviceKind,
    finger_count: Option<String>,
    device: String,
}

pub(super) fn parse_devices(what: &'static str, text: &str, grid: Coord, layers: &[LayerDef], vias: &[ViaDef]) -> Result<Vec<DeviceDef>> {
    let DeviceDeck { devices } = parse_toml(what, DEVICES, text)?;
    let process = Process {
        grid,
        layers: layers.iter().map(|layer| (layer.id, layer)).collect(),
        vias: vias.iter().map(|via| (via.name.as_str(), via)).collect(),
    };
    let mut names = BTreeMap::new();
    let mut models = BTreeMap::new();
    let mut dopings = BTreeMap::new();
    let mut taps = BTreeMap::new();
    devices
        .into_iter()
        .enumerate()
        .map(|(index, mut fields)| {
            let entry = format!("{DEVICES}: device entry {}", index + 1);
            let name = identifier(what, &mut fields, "name", &entry)?;
            if !is_spice_name(&name) {
                let reason = format!("{entry} has invalid name {name:?}: use ASCII letters, digits and underscores, with no digit first");
                return Err(Refusal::invalid(what, reason));
            }
            if let Some(other) = names.insert(name.to_ascii_lowercase(), name.clone()) {
                return Err(Refusal::invalid(
                    what,
                    format!("{DEVICES}: duplicate device name {name:?}: SPICE ignores letter case and {other:?} is already declared"),
                ));
            }
            let record: DeviceRecord = fields.try_into().map_err(|error| Refusal::invalid(what, format!("{DEVICES}: device {name:?}: {error}")))?;
            let device = Device { what, name: &name, kind: record.kind };
            if !is_spice_name(&record.spice_model) {
                let model = &record.spice_model;
                return Err(
                    device.invalid(format!("has invalid spice_model {model:?}: use ASCII letters, digits and underscores, with no digit first"))
                );
            }
            check_model(&device, &record, &mut models)?;
            device.check_terminals(&record.terminals)?;
            device.check_parameters(&record.parameters)?;
            device.check_optional_parameters(&record.parameters, &record.optional_parameters)?;
            device.check_finger_count(&record.parameters, record.finger_count.as_deref())?;
            let layout = record.layout.map(|layout| read_layout(&process, &device, layout)).transpose()?;
            if let Some(layout) = &layout {
                check_doping(&device, layout, &mut dopings)?;
                check_abutted(&device, layout, &mut taps)?;
            }
            Ok(DeviceDef {
                kind: record.kind,
                spice_model: record.spice_model,
                spice_definition: record.spice_definition,
                terminals: record.terminals,
                parameters: record.parameters,
                optional_parameters: record.optional_parameters,
                finger_count: record.finger_count,
                layout,
                name,
            })
        })
        .collect()
}

/// Devices may share a model, spelled the same way each time. A shared model has one polarity, so
/// it can't serve two kinds: SPICE would simulate one of them as the other without an error. It also reads
/// each parameter in one way, so its devices count fingers alike.
fn check_model(device: &Device, record: &DeviceRecord, models: &mut BTreeMap<String, ModelUse>) -> Result<()> {
    let model = record.spice_model.as_str();
    let finger_count = record.finger_count.as_ref().map(|name| name.to_ascii_lowercase());
    let first = models.entry(model.to_ascii_lowercase()).or_insert_with(|| ModelUse {
        spelling: model.to_owned(),
        kind: device.kind,
        finger_count: finger_count.clone(),
        device: device.name.to_owned(),
    });
    if first.spelling != model {
        return Err(device.invalid(format!("has spice_model {model:?}, but SPICE reads it as {:?} of device {:?}", first.spelling, first.device)));
    }
    if first.kind != device.kind {
        return Err(device.invalid(format!("shares spice_model {model:?} with device {:?} of another kind", first.device)));
    }
    if first.finger_count != finger_count {
        return Err(device.invalid(format!("shares spice_model {model:?} with device {:?}, which has another finger_count", first.device)));
    }
    Ok(())
}

/// A drawn implant or well has one purpose and one doping type in the whole package, and is never a
/// marker. A layer used in two ways means that one device names the wrong layer: it would be drawn
/// as the other kind, or with an implant in place of its well.
fn check_doping(device: &Device, layout: &MosLayout, dopings: &mut BTreeMap<LayerId, (&'static str, String)>) -> Result<()> {
    let [source_drain, tap, well] = if device.kind == DeviceKind::Pmos {
        ["a p-type implant", "an n-type implant", "an n-type well"]
    } else {
        ["an n-type implant", "a p-type implant", "a p-type well"]
    };
    let tap_layer = layout.bulk_tap.as_ref().and_then(|tap| tap.implant);
    let roles = [("implant", layout.implant, source_drain), ("well", layout.well, well), ("bulk_tap.implant", tap_layer, tap)];
    let markers = layout.markers.iter().map(|&id| ("markers", Some(id), "a marker"));
    for (role, layer, doping) in roles.into_iter().chain(markers) {
        let Some(layer) = layer else { continue };
        let (first, other) = dopings.entry(layer).or_insert_with(|| (doping, device.name.to_owned()));
        if *first != doping {
            return Err(device.invalid(format!("layout: {role} uses layer ID {} as {doping}, but device {other:?} uses it as {first}", layer.0)));
        }
    }
    Ok(())
}

/// Taps with the same layers look the same in a layout, so they have one smallest size.
fn check_abutted(device: &Device, layout: &MosLayout, taps: &mut BTreeMap<[Option<LayerId>; 3], (Option<Coord>, String)>) -> Result<()> {
    let Some(tap) = &layout.bulk_tap else { return Ok(()) };
    let (first, other) = taps.entry([Some(tap.active), tap.implant, layout.well]).or_insert_with(|| (tap.abutted_min, device.name.to_owned()));
    if *first != tap.abutted_min {
        return Err(device.invalid(format!("layout: the bulk_tap has the layers of that of device {other:?} and another abutted_min_nm")));
    }
    Ok(())
}

fn read_layout(process: &Process, device: &Device, fields: toml::Table) -> Result<MosLayout> {
    if !matches!(device.kind, DeviceKind::Nmos | DeviceKind::Pmos) {
        return Err(device.unsupported("has a layout, but only MOS layouts are supported: leave it out to use the device in netlists"));
    }
    let record: LayoutRecord = fields.try_into().map_err(|error| device.invalid(format!("layout: {error}")))?;
    if device.kind == DeviceKind::Pmos && record.well.is_none() {
        return Err(device.unsupported("is a PMOS whose layout has no well: only p-type substrates are supported"));
    }
    process.mos_layout(device, record)
}

#[cfg(test)]
mod tests;
