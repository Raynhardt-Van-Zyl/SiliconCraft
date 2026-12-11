use std::collections::BTreeSet;
use std::ffi::OsString;
use std::fs;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};

use serde::Deserialize;
use siliconcraft_geometry::Coord;

use super::declarations::{parse_rules, parse_vias, validate_rule_layers};
use super::fingerprint::{DeclarationCapture, RULES, VIAS, read_package, read_package_with_declarations};
use super::{GdsLayer, LayerDef, LayerId, LayerPurpose, PdkLock, Qualification, Refusal, Result, Technology};

#[cfg(test)]
mod tests;

const PACKAGE_SCHEMA: u32 = 1;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Manifest {
    schema: u32,
    name: String,
    version: String,
    process: String,
    grid_nm: Coord,
    rules_file: Option<String>,
    vias_file: Option<String>,
}

impl Manifest {
    fn parse(what: &'static str, bytes: &[u8]) -> Result<Self> {
        let text = utf8(what, "pdk.toml", bytes)?;
        let manifest: Self = parse_toml(what, "pdk.toml", text)?;
        if manifest.schema != PACKAGE_SCHEMA {
            return Err(Refusal::unsupported(what, format!("pdk.toml schema {}, expected {PACKAGE_SCHEMA}", manifest.schema)));
        }
        if !package_component(&manifest.name) || !package_component(&manifest.version) {
            return Err(Refusal::invalid(what, "pdk.toml name and version must each be one directory name"));
        }
        if manifest.process.trim().is_empty() {
            return Err(Refusal::invalid(what, "pdk.toml process must be nonempty"));
        }
        if manifest.grid_nm <= 0 {
            return Err(Refusal::invalid(what, "pdk.toml grid_nm must be positive"));
        }
        for (field, path, supported) in [("rules_file", &manifest.rules_file, RULES), ("vias_file", &manifest.vias_file, VIAS)] {
            if path.as_deref().is_some_and(|path| path != supported) {
                return Err(Refusal::unsupported(what, format!("pdk.toml {field} must name {supported}")));
            }
        }
        Ok(manifest)
    }
}

fn package_component(value: &str) -> bool {
    !value.is_empty() && value == value.trim() && !value.ends_with('.') && !value.contains(['/', '\\', ':']) && !value.chars().any(char::is_control)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct LayerMap {
    layers: Vec<LayerRecord>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct LayerRecord {
    id: LayerId,
    name: String,
    gds_layer: u16,
    gds_datatype: u16,
    purpose: LayerPurpose,
    conducting: bool,
}

/// Load an installed package and identify the exact contents used for this technology.
pub fn load(dir: &Path) -> Result<Technology> {
    const WHAT: &str = "pdk::load";
    let mut manifest = None;
    let package = read_package_with_declarations(dir, |bytes| {
        let parsed = Manifest::parse(WHAT, bytes);
        let capture = parsed.as_ref().map_or_else(
            |_| DeclarationCapture::default(),
            |manifest| DeclarationCapture { rules: manifest.rules_file.is_some(), vias: manifest.vias_file.is_some() },
        );
        manifest = Some(parsed);
        capture
    })?;
    let manifest = manifest.ok_or_else(|| Refusal::invalid(WHAT, "the package has no pdk.toml"))??;
    let layer_map = package.layer_map.ok_or_else(|| Refusal::invalid(WHAT, "the package has no layers.toml"))?;
    let layers = parse_layer_map(WHAT, utf8(WHAT, "layers.toml", &layer_map)?)?;
    let rules = declared_file(WHAT, manifest.rules_file.as_deref(), package.rules.as_deref())?
        .map(|text| parse_rules(WHAT, text))
        .transpose()?
        .unwrap_or_default();
    validate_rule_layers(WHAT, &rules, &layers)?;
    let vias = declared_file(WHAT, manifest.vias_file.as_deref(), package.vias.as_deref())?
        .map(|text| parse_vias(WHAT, text, &layers))
        .transpose()?
        .unwrap_or_default();
    Ok(Technology {
        lock: PdkLock { name: manifest.name.clone(), version: manifest.version, sha256: package.sha256 },
        name: manifest.name,
        process: manifest.process,
        qualification: Qualification::Experimental,
        grid: manifest.grid_nm,
        layers,
        vias,
        rules,
        devices: Vec::new(),
        corners: Vec::new(),
    })
}

fn declared_file<'a>(what: &'static str, name: Option<&str>, bytes: Option<&'a [u8]>) -> Result<Option<&'a str>> {
    name.map(|name| {
        let bytes = bytes.ok_or_else(|| Refusal::invalid(what, format!("the package declares {name} but the file is missing")))?;
        utf8(what, name, bytes)
    })
    .transpose()
}

/// Verify the installed release name, version and content hash against a project lock.
pub fn verify(lock: &PdkLock, dir: &Path) -> Result<bool> {
    let package = read_package(dir)?;
    let manifest = Manifest::parse("pdk::verify", &package.manifest)?;
    Ok(manifest.name == lock.name && manifest.version == lock.version && package.sha256.eq_ignore_ascii_case(&lock.sha256))
}

/// Discover packages in `<root>/<name>/<version>` directories, sorted by name and version.
/// A directory is recognized by its `pdk.toml`. A recognized package must load successfully.
pub fn list_installed(root: &Path) -> Result<Vec<PdkLock>> {
    const WHAT: &str = "pdk::list_installed";
    let mut locks = Vec::new();
    for (name, package) in directories(root)? {
        for (version, release) in directories(&package)? {
            let manifest = release.join("pdk.toml");
            match fs::symlink_metadata(&manifest) {
                Ok(_) => {}
                Err(error) if error.kind() == ErrorKind::NotFound => continue,
                Err(error) => return Err(io_error(WHAT, &manifest, error)),
            }
            let lock = load(&release)?.lock;
            if name != lock.name.as_str() || version != lock.version.as_str() {
                return Err(Refusal::invalid(
                    WHAT,
                    format!("{} describes {}/{} instead of its directory name and version", release.display(), lock.name, lock.version),
                ));
            }
            locks.push(lock);
        }
    }
    locks.sort_unstable_by(|left, right| (&left.name, &left.version).cmp(&(&right.name, &right.version)));
    Ok(locks)
}

fn directories(dir: &Path) -> Result<Vec<(OsString, PathBuf)>> {
    const WHAT: &str = "pdk::list_installed";
    let mut entries = Vec::new();
    for entry in fs::read_dir(dir).map_err(|error| io_error(WHAT, dir, error))? {
        let entry = entry.map_err(|error| io_error(WHAT, dir, error))?;
        let path = entry.path();
        if entry.file_type().map_err(|error| io_error(WHAT, &path, error))?.is_dir() {
            entries.push((entry.file_name(), path));
        }
    }
    entries.sort_unstable_by(|left, right| left.0.cmp(&right.0));
    Ok(entries)
}

/// Read a `layers.toml` mapping grouped under `[[layers]]` entries in authored order.
pub fn read_layer_map(text: &str) -> Result<Vec<LayerDef>> {
    parse_layer_map("pdk::read_layer_map", text)
}

fn parse_layer_map(what: &'static str, text: &str) -> Result<Vec<LayerDef>> {
    let map: LayerMap = parse_toml(what, "layers.toml", text)?;
    if map.layers.is_empty() {
        return Err(Refusal::invalid(what, "layers.toml must define at least one layer"));
    }
    let (mut ids, mut names, mut pairs) = (BTreeSet::new(), BTreeSet::new(), BTreeSet::new());
    let mut layers = Vec::with_capacity(map.layers.len());
    for record in &map.layers {
        let pair = GdsLayer { layer: record.gds_layer, datatype: record.gds_datatype };
        if record.name.is_empty() || record.name.trim() != record.name || record.name.chars().any(char::is_control) {
            return Err(Refusal::invalid(what, format!("invalid layer name {:?}", record.name)));
        }
        if !ids.insert(record.id) {
            return Err(Refusal::invalid(what, format!("duplicate native layer id {}", record.id.0)));
        }
        if !names.insert(record.name.as_str()) {
            return Err(Refusal::invalid(what, format!("duplicate layer name {:?}", record.name)));
        }
        if !pairs.insert(pair) {
            return Err(Refusal::invalid(what, format!("duplicate GDS mapping {}/{}", pair.layer, pair.datatype)));
        }
        layers.push(LayerDef { id: record.id, name: record.name.clone(), gds: pair, purpose: record.purpose, conducting: record.conducting });
    }
    Ok(layers)
}

pub(super) fn parse_toml<T: for<'de> Deserialize<'de>>(what: &'static str, name: &str, text: &str) -> Result<T> {
    toml::from_str(text).map_err(|error| Refusal::invalid(what, format!("{name}: {error}")))
}

fn utf8<'a>(what: &'static str, name: &str, bytes: &'a [u8]) -> Result<&'a str> {
    std::str::from_utf8(bytes).map_err(|error| Refusal::invalid(what, format!("{name}: {error}")))
}

fn io_error(what: &'static str, path: &Path, error: std::io::Error) -> Refusal {
    Refusal::io(what, format!("{}: {error}", path.display()))
}
