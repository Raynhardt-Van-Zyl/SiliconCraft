//! Making the files of a package from the files of a PDK and a mapping, in memory.

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use sha2::{Digest, Sha256};
use siliconcraft_geometry::Coord;

use super::files::Inputs;
use super::layer_properties::read_layer_properties;
use super::models::{PARAMETERS, TERMINALS, check_subcircuit, valid_range};
use super::numbers::{same_value, whole_nm, whole_nm2};
use super::rule_tables::{TableRule, read_rule_table, read_values};
use super::toml_text::{TomlText, quoted};
use super::{ByName, CheckedRow, Condition, DeviceRow, Kind, L, LeftOutLayer, Mapping, NotChecked, Problems, Range, RevisionSource, WHAT};
use crate::{DeviceKind, GdsLayer, LayerPurpose, PdkLock, Permission, Refusal, Result};

/// Layer IDs have the GDSII datatype in their last three digits, so that a person can read them.
const DATATYPES: u32 = 1000;
/// The ID of the entry that tells that the document of rules was not the known one.
const DOCUMENT: &str = "rules document";
/// The ID of the entry for the settings that no rule explains.
const UNEXPLAINED: &str = "unexplained settings";

/// The files of a package and what is in it.
pub(super) struct Made {
    pub(super) version: String,
    /// By name, with the manifest as the last one.
    pub(super) files: Vec<(&'static str, String)>,
    pub(super) checked: Vec<String>,
    pub(super) unsupported: Vec<(String, NotChecked)>,
    pub(super) left_out: Vec<LeftOutLayer>,
    counts: [usize; 4],
}

impl Made {
    /// Load the package from its folder, as every command does, and count what came back.
    pub(super) fn check(&self, name: &str, directory: &Path) -> Result<PdkLock> {
        let loaded = crate::load(directory)?;
        let counts = [loaded.layers.len(), loaded.rules.len(), loaded.vias.len(), loaded.devices.len()];
        if counts != self.counts || loaded.lock.name != name || loaded.lock.version != self.version {
            return Err(Refusal::conflict(WHAT, format!("{} does not hold what was written into it", directory.display())));
        }
        Ok(loaded.lock)
    }
}

pub(super) fn assemble(inputs: &Inputs, mapping: &Mapping, revision: &str, revision_from: RevisionSource) -> Result<Made> {
    let mut problems = Problems::default();
    check_licence(inputs, mapping, &mut problems);
    let pdk = Pdk::read(inputs, mapping, &mut problems);
    let layers = Layers::find(&pdk, mapping, &mut problems);
    pdk.check_rules_known(&mut problems);
    pdk.check_relied_on(&mut problems);
    let limits = pdk.limits(&mut problems);
    pdk.check_conditions(&mut problems);
    let grid = pdk.values.get(mapping.grid).and_then(|grid| problems.take(&format!("the setting {}", mapping.grid), whole_nm(grid)));
    let devices: Vec<_> = mapping.devices.iter().filter_map(|row| Some((row, pdk.device_sizes(row, inputs, &mut problems)?))).collect();
    problems.finish(mapping)?;
    // Nothing below can be missing: every name was looked up above, and what was missing stopped the build.
    let lost = || Refusal::invalid(WHAT, "a name in the mapping leads nowhere");
    let grid = grid.ok_or_else(lost)?;

    let left_out = layers.left_out(&pdk, mapping);
    let mut rules = Rules::new(mapping);
    for row in mapping.checked {
        rules.checked(row, *limits.get(row.id).ok_or_else(lost)?, &layers)?;
    }
    for (id, why, reason) in pdk.unsupported() {
        rules.unsupported(&id.shown, why, &pdk.describe(&id, &reason));
    }
    if !mapping.unexplained_keys.is_empty() {
        rules.unsupported(UNEXPLAINED, NotChecked::Unexplained, &pdk.describe_unexplained());
    }
    if !inputs.document_read {
        let state = if inputs.hashes.contains_key(mapping.files.document) { "is another one than" } else { "is missing. It is not" };
        let reason = format!(
            "The file {} {state} the document of design rules that this list was written from. Rules that only the document has may be missing here, \
             and the figures may have changed",
            mapping.files.document
        );
        rules.unsupported(DOCUMENT, NotChecked::Unread, &reason);
    }
    let version = format!("{}-{}", revision.get(..12).ok_or_else(lost)?, mapping.number);
    let counts = [mapping.layers.len(), rules.checked.len() + rules.unsupported.len(), mapping.vias.len(), devices.len()];
    let files = vec![
        ("LICENSE", inputs.text(mapping.files.licence).to_owned()),
        ("AUTHORS", inputs.text(mapping.files.authors).to_owned()),
        ("provenance.toml", provenance(inputs, mapping, revision, revision_from, &left_out)),
        ("layers.toml", layers.file(mapping)?),
        ("rules.toml", rules.text.finish()),
        ("vias.toml", vias(mapping, &layers, &limits)?),
        ("devices.toml", device_file(mapping, &layers, &devices)?),
        ("pdk.toml", manifest(mapping, &version, grid)),
    ];
    Ok(Made { version, files, checked: rules.checked, unsupported: rules.unsupported, left_out, counts })
}

/// The package copies the licence and names it, so it has to be the one that is named.
fn check_licence(inputs: &Inputs, mapping: &Mapping, problems: &mut Problems) {
    let (_, heading) = mapping.licence;
    let words: Vec<_> = inputs.text(mapping.files.licence).split_whitespace().take(heading.split_whitespace().count()).collect();
    if words.join(" ") != heading {
        problems.add(format!("{}: it starts with {:?}, not with {heading:?}", mapping.files.licence, words.join(" ")));
    }
}

/// A rule that is not checked: its name in the package, its row in the tables and its setting.
struct Unchecked<'a> {
    shown: String,
    table: Option<&'a TableRule>,
    key: &'static str,
}

/// What the files of a PDK say, by name.
struct Pdk<'a> {
    mapping: &'a Mapping,
    layers: ByName<GdsLayer>,
    rules: Vec<TableRule>,
    /// Where each rule is in the tables.
    index: BTreeMap<String, usize>,
    values: ByName<String>,
    /// The files that could not be read, so that nobody reports everything in them as missing.
    unread: BTreeSet<&'static str>,
}

impl<'a> Pdk<'a> {
    fn read(inputs: &Inputs, mapping: &'a Mapping, problems: &mut Problems) -> Self {
        let files = &mapping.files;
        let mut pdk = Pdk {
            mapping,
            layers: problems.take(files.layers, read_layer_properties(inputs.text(files.layers))).unwrap_or_default(),
            rules: Vec::new(),
            index: BTreeMap::new(),
            values: problems.take(files.values, read_values(inputs.text(files.values))).unwrap_or_default(),
            unread: BTreeSet::new(),
        };
        if pdk.layers.is_empty() {
            pdk.unread.insert(files.layers);
        }
        if pdk.values.is_empty() {
            pdk.unread.insert(files.values);
        }
        for &file in files.rules {
            let Some(rules) = problems.take(file, read_rule_table(inputs.text(file))) else {
                pdk.unread.insert(file);
                continue;
            };
            for rule in rules {
                match pdk.index.get(&rule.id).and_then(|&index| pdk.rules.get(index)) {
                    None => {
                        pdk.index.insert(rule.id.clone(), pdk.rules.len());
                        pdk.rules.push(rule);
                    }
                    Some(known) if known.sentence == rule.sentence && same_value(&known.value, &rule.value) => {}
                    Some(_) => problems.add(format!("rule {}: the tables have it twice with another text or value", rule.id)),
                }
            }
        }
        pdk
    }

    fn rule(&self, id: &str) -> Option<&TableRule> {
        self.index.get(id).and_then(|&index| self.rules.get(index))
    }

    /// Every rule of the tables and every setting has to be in the mapping, and the other way round.
    fn check_rules_known(&self, problems: &mut Problems) {
        let mapping = self.mapping;
        let in_tables: BTreeSet<_> = mapping.table_rules().map(|(id, _)| id).collect();
        let tables_read = !mapping.files.rules.iter().any(|file| self.unread.contains(file));
        for rule in &self.rules {
            if !in_tables.contains(rule.id.as_str()) {
                problems.add(format!("rule {}: it is new in the tables: {:?}, {}", rule.id, rule.sentence, rule.value));
            }
        }
        for id in in_tables {
            if tables_read && self.rule(id).is_none() {
                problems.add(format!("rule {id}: the tables do not have it any more"));
            }
        }
        if self.unread.contains(mapping.files.values) {
            return;
        }
        let keys: BTreeSet<_> = mapping.keys().collect();
        for (key, value) in &self.values {
            if !keys.contains(key.as_str()) {
                problems.add(format!("setting {key}: it is new, with the value {value:?}"));
            }
        }
        for key in keys {
            if !self.values.contains_key(key) {
                problems.add(format!("setting {key}: it is not there any more"));
            }
        }
    }

    /// The mapping uses the values of some rules that it does not check, or claims something about them. Their texts may not
    /// change either.
    fn check_relied_on(&self, problems: &mut Problems) {
        for &(id, sentence) in self.mapping.relied_on {
            self.check_sentence(id, sentence, problems);
        }
        for row in self.mapping.checked {
            if let Some(sentence) = row.sentence {
                self.check_sentence(row.id, sentence, problems);
            }
        }
    }

    fn check_sentence(&self, id: &str, expected: u64, problems: &mut Problems) {
        if let Some(rule) = self.rule(id) {
            let found = fingerprint(&rule.sentence);
            if found != expected {
                problems.add(format!("rule {id}: its text is now {:?} (fingerprint {found:#018x})", rule.sentence));
            }
        }
    }

    /// The limit of a rule as the whole number that every place of the PDK gives for it. `None` after noting a problem.
    fn limit(&self, id: &str, area: bool, problems: &mut Problems) -> Option<i128> {
        let read = |text: &str| if area { whole_nm2(text) } else { whole_nm(text).map(i128::from) };
        let name = format!("rule {id}");
        let table = self.rule(id).map(|rule| rule.value.as_str());
        let setting = self.mapping.key_of(id).and_then(|key| self.values.get(key));
        let table_limit = table.map(|text| problems.take(&name, read(text)));
        let setting_limit = setting.map(|text| problems.take(&name, read(text)));
        match (table_limit, setting_limit) {
            (Some(Some(table)), Some(Some(setting))) if table != setting => {
                problems.add(format!(
                    "{name}: its limit is {} in the tables and {} in the settings",
                    table_text(table, area),
                    table_text(setting, area)
                ));
                None
            }
            // A missing one was noted as such, unless its file could not be read.
            (Some(None), _) | (_, Some(None)) | (None, None) => None,
            (Some(limit), _) | (None, Some(limit)) => limit,
        }
    }

    /// The limits of all checked rules, as far as they are clear.
    fn limits(&self, problems: &mut Problems) -> BTreeMap<&'static str, i128> {
        self.mapping.checked.iter().filter_map(|row| Some((row.id, self.limit(row.id, matches!(row.kind, Kind::Area(_)), problems)?))).collect()
    }

    fn check_conditions(&self, problems: &mut Problems) {
        let mut read = |id, area| self.limit(id, area, problems);
        let mut failed = Vec::new();
        for condition in self.mapping.conditions {
            match *condition {
                Condition::NotAbove { limit: id, other } => {
                    if let (Some(limit), Some(most)) = (read(id, false), read(other, false))
                        && limit > most
                    {
                        failed.push(format!(
                            "rule {id}: its limit of {limit} nm is above the {most} nm of {other}, so that it does not hold with it any more"
                        ));
                    }
                }
                Condition::SumAbove { sum: [first, second], limit: id } => {
                    if let (Some(one), Some(two), Some(limit)) = (read(first, false), read(second, false), read(id, false))
                        && one.saturating_add(two) <= limit
                    {
                        failed.push(format!("rule {id}: its limit of {limit} nm is not below the {one} nm of {first} plus the {two} nm of {second}"));
                    }
                }
                Condition::SquareNotBelow { side, area } => {
                    if let (Some(length), Some(limit)) = (read(side, false), read(area, true))
                        && length.saturating_mul(length) < limit
                    {
                        failed.push(format!("rule {area}: its limit of {limit} nm2 is above a square with the {length} nm of {side}"));
                    }
                }
            }
        }
        failed.into_iter().for_each(|problem| problems.add(problem));
    }

    /// Check the model of a transistor, and read the sizes for which it is valid.
    fn device_sizes(&self, row: &'a DeviceRow, inputs: &Inputs, problems: &mut Problems) -> Option<DeviceSizes> {
        let name = format!("{}: device {}", row.header, row.name);
        problems.take(&name, check_subcircuit(inputs.text(row.header), row.name));
        let mut range = |dimension: &str, range: &Range| {
            let sizes = problems.take(&format!("{}: device {}", row.ranges, row.name), valid_range(inputs.text(row.ranges), dimension, range.of));
            if let (Some((least, _)), Some(id)) = (sizes, range.least)
                && let Some(limit) = self.limit(id, false, problems)
                && limit != i128::from(least)
            {
                problems.add(format!(
                    "rule {id}: its limit of {limit} nm is not the smallest {dimension} of {least} nm that the model of {} has",
                    row.name
                ));
            }
            sizes
        };
        let (length, width) = (range("L", &row.length), range("W", &row.width));
        let abutted = self.limit(row.tap.abutted, false, problems).and_then(|side| Coord::try_from(side).ok());
        Some(DeviceSizes { length: length?, width: width?, abutted: abutted? })
    }

    /// Every rule that is not checked, in the order of the tables, and then those that only the document has.
    fn unsupported(&self) -> Vec<(Unchecked<'_>, NotChecked, String)> {
        let mapping = self.mapping;
        let mut reasons = BTreeMap::new();
        for row in mapping.checked.iter().filter(|row| row.minimum_only) {
            let reason = format!("no rule of a package limits a size from above. The smallest size is checked as {:?}", row.shown());
            reasons.insert(row.id, (format!("{} (max)", row.id), NotChecked::MaximumOf(row.shown()), reason));
        }
        for &(id, _, other) in mapping.holds_with {
            reasons.insert(id, (id.to_owned(), NotChecked::HoldsWith(other.to_owned()), format!("it holds wherever {other} holds")));
        }
        for group in mapping.unsupported {
            for &(id, _) in group.rules {
                reasons.insert(id, (id.to_owned(), group.why(), group.reason.to_owned()));
            }
        }
        let mut found = Vec::new();
        for rule in &self.rules {
            if let Some((shown, why, reason)) = reasons.remove(rule.id.as_str()) {
                found.push((Unchecked { shown, table: Some(rule), key: mapping.key_of(&rule.id).unwrap_or_default() }, why, reason));
            }
        }
        if let Some((id, place, other)) = mapping.relaxed {
            let reason = format!(
                "{id} is checked everywhere with its larger limit. A shape {place} that breaks {id} and keeps {other} at the same place is no error"
            );
            let key = mapping.key_of(other).unwrap_or_default();
            found.push((Unchecked { shown: format!("{id} ({place})"), table: None, key }, NotChecked::Relaxed(other.to_owned()), reason));
        }
        for group in mapping.unsupported {
            for &(id, key) in group.document_only {
                found.push((Unchecked { shown: id.to_owned(), table: None, key }, group.why(), group.reason.to_owned()));
            }
        }
        found
    }

    fn describe(&self, rule: &Unchecked<'_>, reason: &str) -> String {
        let setting = self.values.get(rule.key).map(String::as_str);
        let table = rule.table.map(|rule| rule.value.as_str()).filter(|value| *value != "-");
        let sentence = rule.table.map_or("Only the document of design rules has this rule", |rule| rule.sentence.trim_end_matches('.'));
        let value = match (table, setting) {
            (Some(table), Some(setting)) if !same_value(table, setting) => {
                format!(" Value in the PDK: {table} in the tables, {setting} in the settings.")
            }
            (Some(value), _) | (None, Some(value)) => format!(" Value in the PDK: {value}."),
            (None, None) => String::new(),
        };
        format!("{sentence}.{value} Not checked: {reason}.")
    }

    /// They may be limits, so a report has to say that nothing checks them.
    fn describe_unexplained(&self) -> String {
        let shown = |key: &&str| format!("{key} is {}", self.values.get(*key).map_or("", String::as_str));
        let settings: Vec<_> = self.mapping.unexplained_keys.iter().map(shown).collect();
        format!(
            "The settings have values that no rule in the tables or in the document explains: {}. Not checked: nothing says what they limit.",
            settings.join(", ")
        )
    }
}

/// A limit in nanometres or square nanometres, for a message.
fn table_text(limit: i128, area: bool) -> String {
    format!("{limit} {}", if area { "nm2" } else { "nm" })
}

/// The first eight bytes of the SHA-256 of a sentence.
fn fingerprint(sentence: &str) -> u64 {
    Sha256::digest(sentence.as_bytes()).iter().take(8).fold(0, |value, &byte| (value << 8) | u64::from(byte))
}

struct DeviceSizes {
    length: super::Sizes,
    width: super::Sizes,
    abutted: Coord,
}

/// The layers of the package, by the name in the PDK.
struct Layers {
    found: BTreeMap<L, (u32, GdsLayer)>,
}

impl Layers {
    fn find(pdk: &Pdk<'_>, mapping: &Mapping, problems: &mut Problems) -> Self {
        let mut found = BTreeMap::new();
        for row in mapping.layers {
            match pdk.layers.get(row.name) {
                Some(gds) if u32::from(gds.datatype) < DATATYPES => {
                    found.insert(row.name, (u32::from(gds.layer) * DATATYPES + u32::from(gds.datatype), *gds));
                }
                Some(gds) => problems.add(format!("layer {}: its datatype {} is not below {DATATYPES}", row.name, gds.datatype)),
                None if pdk.unread.contains(mapping.files.layers) => {}
                None => problems.add(format!("layer {}: {} does not have it", row.name, mapping.files.layers)),
            }
        }
        Self { found }
    }

    fn id(&self, name: L) -> Result<u32> {
        self.found.get(name).map(|&(id, _)| id).ok_or_else(|| Refusal::invalid(WHAT, format!("the mapping names no layer {name}")))
    }

    fn left_out(&self, pdk: &Pdk<'_>, mapping: &Mapping) -> Vec<LeftOutLayer> {
        let reason = |name: &str| {
            let fits = |pattern: &&str| match (pattern.strip_prefix('*'), pattern.strip_suffix('*')) {
                (Some(end), _) => name.ends_with(end),
                (None, Some(start)) => name.starts_with(start),
                (None, None) => name == *pattern,
            };
            mapping.left_out.iter().find(|row| row.names.iter().any(fits)).map_or_else(String::new, |row| row.reason.to_owned())
        };
        let mut layers: Vec<_> = pdk
            .layers
            .iter()
            .filter(|(name, _)| !self.found.contains_key(name.as_str()))
            .map(|(name, &gds)| LeftOutLayer { name: name.clone(), gds, reason: reason(name) })
            .collect();
        layers.sort_by_key(|layer| layer.gds);
        layers
    }

    fn file(&self, mapping: &Mapping) -> Result<String> {
        let mut text = TomlText::new(&notice(mapping));
        for row in mapping.layers {
            let &(id, gds) = self.found.get(row.name).ok_or_else(|| Refusal::invalid(WHAT, format!("the layer {} is lost", row.name)))?;
            text.table("[[layers]]");
            text.plain("id", id);
            text.text("name", row.name);
            text.plain("gds_layer", gds.layer);
            text.plain("gds_datatype", gds.datatype);
            text.text("purpose", purpose(row.purpose));
            text.plain("conducting", row.conducting);
            if let Some(conductor) = row.conductor {
                text.plain("conductor", self.id(conductor)?);
            }
        }
        Ok(text.finish())
    }
}

const fn purpose(purpose: LayerPurpose) -> &'static str {
    match purpose {
        LayerPurpose::Drawing => "drawing",
        LayerPurpose::Pin => "pin",
        LayerPurpose::Label => "label",
        LayerPurpose::Blockage => "blockage",
        LayerPurpose::Fill => "fill",
        LayerPurpose::Marker => "marker",
    }
}

/// Every file says that it was made from the PDK, which its licence asks for.
fn notice(mapping: &Mapping) -> String {
    format!(
        "Made by SiliconCraft from files of {}, which are under the licence in LICENSE ({}).\nprovenance.toml says from which ones.",
        mapping.repository, mapping.licence.0
    )
}

struct Rules {
    text: TomlText,
    checked: Vec<String>,
    unsupported: Vec<(String, NotChecked)>,
}

impl Rules {
    fn new(mapping: &Mapping) -> Self {
        Self { text: TomlText::new(&notice(mapping)), checked: Vec::new(), unsupported: Vec::new() }
    }

    fn checked(&mut self, row: &CheckedRow, limit: i128, layers: &Layers) -> Result<()> {
        let text = &mut self.text;
        text.table("[[rules]]");
        text.text("id", &row.shown());
        let mut write = |kind: &str, fields: &[(&str, L)], limit_name: &str| -> Result<()> {
            text.text("kind", kind);
            for (field, layer) in fields {
                text.plain(field, layers.id(layer)?);
            }
            // TOML has only 64-bit numbers. An area may be longer and is then a text.
            match i64::try_from(limit) {
                Ok(limit) => text.plain(limit_name, limit),
                Err(_) => text.text(limit_name, &limit.to_string()),
            }
            Ok(())
        };
        match row.kind {
            Kind::Width(layer) => write("min_width", &[("layer", layer)], "width_nm")?,
            Kind::Space(layer) => write("min_spacing", &[("layer", layer)], "spacing_nm")?,
            Kind::Area(layer) => write("min_area", &[("layer", layer)], "area_nm2")?,
            Kind::SpaceBeside { layer, other } => {
                write("min_spacing", &[("layer", layer), ("other", other)], "spacing_nm")?;
                text.text("overlap", "allowed");
            }
            Kind::Enclosure { inner, outer, beside } => {
                write("min_enclosure", &[("inner", inner), ("outer", outer)], "enclosure_nm")?;
                if beside == Permission::Allowed {
                    text.text("inner_beside_outer", "allowed");
                }
            }
            Kind::Extension { layer, over } => write("min_extension", &[("layer", layer), ("over", over)], "extension_nm")?,
        }
        self.checked.push(row.shown());
        Ok(())
    }

    fn unsupported(&mut self, id: &str, why: NotChecked, description: &str) {
        self.text.table("[[rules]]");
        self.text.text("id", id);
        self.text.text("kind", "unsupported");
        self.text.text("description", description);
        self.unsupported.push((id.to_owned(), why));
    }
}

fn vias(mapping: &Mapping, layers: &Layers, limits: &BTreeMap<&'static str, i128>) -> Result<String> {
    let limit = |id| limits.get(id).copied().ok_or_else(|| Refusal::invalid(WHAT, format!("a via needs the rule {id}, which is not checked")));
    let mut text = TomlText::new(&notice(mapping));
    for row in mapping.vias {
        text.table("[[vias]]");
        text.text("name", row.name);
        text.plain("bottom", layers.id(row.bottom)?);
        text.plain("cut", layers.id(row.cut)?);
        text.plain("top", layers.id(row.top)?);
        text.plain("cut_size_nm", limit(row.size)?);
        text.plain("cut_spacing_nm", limit(row.spacing)?);
    }
    Ok(text.finish())
}

fn device_file(mapping: &Mapping, layers: &Layers, devices: &[(&DeviceRow, DeviceSizes)]) -> Result<String> {
    let list = |names: &[&str]| format!("[{}]", names.iter().map(|name| quoted(name)).collect::<Vec<_>>().join(", "));
    let names: Vec<_> = PARAMETERS.iter().map(|(name, _)| *name).collect();
    let optional: Vec<_> = PARAMETERS.iter().filter(|(_, default)| default.is_some()).map(|(name, _)| *name).collect();
    let roles = &mapping.transistor;
    let mut text = TomlText::new(&notice(mapping));
    for (row, sizes) in devices {
        text.table("[[devices]]");
        text.text("name", row.name);
        text.text("kind", if row.kind == DeviceKind::Pmos { "pmos" } else { "nmos" });
        text.text("spice_model", row.name);
        text.text("spice_definition", "subcircuit");
        text.plain("terminals", list(&TERMINALS));
        text.plain("parameters", list(&names));
        text.plain("optional_parameters", list(&optional));
        text.text("finger_count", "ng");
        text.table("[devices.layout]");
        text.plain("active", layers.id(roles.active)?);
        text.plain("gate", layers.id(roles.gate)?);
        for (role, layer) in [("implant", row.implant), ("well", row.well)] {
            if let Some(layer) = layer {
                text.plain(role, layers.id(layer)?);
            }
        }
        if let Some(marker) = row.marker {
            text.plain("markers", format!("[{}]", layers.id(marker)?));
        }
        text.text("source_drain_via", roles.source_drain_via);
        text.text("gate_via", roles.gate_via);
        text.plain("min_width_nm", sizes.width.0);
        text.plain("max_width_nm", sizes.width.1);
        text.plain("min_length_nm", sizes.length.0);
        text.plain("max_length_nm", sizes.length.1);
        text.table("[devices.layout.bulk_tap]");
        text.plain("active", layers.id(roles.active)?);
        if let Some(implant) = row.tap.implant {
            text.plain("implant", layers.id(implant)?);
        }
        text.text("via", roles.source_drain_via);
        text.plain("abutted_min_nm", sizes.abutted);
    }
    Ok(text.finish())
}

fn manifest(mapping: &Mapping, version: &str, grid: Coord) -> String {
    let mut text = TomlText::new(&notice(mapping));
    text.plain("schema", 1);
    text.text("name", mapping.name);
    text.text("version", version);
    text.text("process", mapping.process);
    text.plain("grid_nm", grid);
    for file in ["rules", "vias", "devices"] {
        text.text(&format!("{file}_file"), &format!("{file}.toml"));
    }
    text.finish()
}

fn provenance(inputs: &Inputs, mapping: &Mapping, revision: &str, revision_from: RevisionSource, left_out: &[LeftOutLayer]) -> String {
    let mut text = TomlText::new(
        "How SiliconCraft made this package. Nothing reads this file, but it is part of the hash of the package.\n\
         The SHA-256 of a text is the one with LF at the end of its lines.",
    );
    text.text("repository", mapping.repository);
    text.text("revision", revision);
    text.text(
        "revision_from",
        match revision_from {
            RevisionSource::Git => "the .git folder of the copy",
            RevisionSource::Stated => "the person who built the package",
        },
    );
    text.plain("mapping", mapping.number);
    text.text("licence", mapping.licence.0);
    text.plain("rules_document_is_the_known_one", inputs.document_read);
    for (path, hash) in &inputs.hashes {
        text.table("[[files]]");
        text.text("path", path);
        text.text("sha256", hash);
    }
    for layer in left_out {
        text.table("[[layers_left_out]]");
        text.text("name", &layer.name);
        text.plain("gds_layer", layer.gds.layer);
        text.plain("gds_datatype", layer.gds.datatype);
        text.text("reason", &layer.reason);
    }
    text.finish()
}
