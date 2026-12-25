use std::collections::BTreeSet;
use std::ffi::OsString;
use std::fs;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};

use serde::Deserialize;
use siliconcraft_geometry::Coord;

use super::conductors::check_conductors;
use super::corners::parse_corners;
use super::declarations::{parse_rules, parse_vias, validate_rule_layers};
use super::devices::parse_devices;
use super::fingerprint::{
    CORNERS, DEVICES, HashedPackage, PARASITICS, RULES, VIAS, read_package, read_package_and_file, read_package_with_declarations,
};
use super::parasitics::parse_parasitics;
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
    devices_file: Option<String>,
    corners_file: Option<String>,
    parasitics_file: Option<String>,
}

impl Manifest {
    /// Each optional declaration setting, its value and the one file name it may have.
    fn declarations(&self) -> [(&'static str, Option<&str>, &'static str); 5] {
        [
            ("rules_file", self.rules_file.as_deref(), RULES),
            ("vias_file", self.vias_file.as_deref(), VIAS),
            ("devices_file", self.devices_file.as_deref(), DEVICES),
            ("corners_file", self.corners_file.as_deref(), CORNERS),
            ("parasitics_file", self.parasitics_file.as_deref(), PARASITICS),
        ]
    }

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
        for (field, path, supported) in manifest.declarations() {
            if path.is_some_and(|path| path != supported) {
                return Err(Refusal::unsupported(what, format!("pdk.toml {field} must name {supported}")));
            }
        }
        Ok(manifest)
    }
}

/// Whether a name is a single path component: no separator of any platform, and nothing at the end
/// that Windows drops.
pub(super) fn package_component(value: &str) -> bool {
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
    conductor: Option<LayerId>,
}

/// Load an installed package and identify the exact contents used for this technology.
pub fn load(dir: &Path) -> Result<Technology> {
    const WHAT: &str = "pdk::load";
    let mut manifest = None;
    let package = read_package_with_declarations(dir, |bytes| {
        let parsed = manifest.insert(Manifest::parse(WHAT, bytes)?);
        Ok(parsed.declarations().into_iter().filter_map(|(_, path, file)| path.map(|_| file)).collect())
    })?;
    let manifest = manifest.ok_or_else(|| Refusal::invalid(WHAT, "the package has no pdk.toml"))?;
    let layer_map = package.layer_map.as_deref().ok_or_else(|| Refusal::invalid(WHAT, "the package has no layers.toml"))?;
    let layers = parse_layer_map(WHAT, utf8(WHAT, "layers.toml", layer_map)?)?;
    let rules = declared(WHAT, &package, manifest.rules_file.as_deref(), |text| parse_rules(WHAT, text))?.unwrap_or_default();
    validate_rule_layers(WHAT, &rules, &layers)?;
    let vias = declared(WHAT, &package, manifest.vias_file.as_deref(), |text| parse_vias(WHAT, text, &layers))?.unwrap_or_default();
    // The layer map was checked without the vias.
    check_conductors(WHAT, &layers, &vias)?;
    let devices = declared(WHAT, &package, manifest.devices_file.as_deref(), |text| parse_devices(WHAT, text, manifest.grid_nm, &layers, &vias))?;
    let devices = devices.unwrap_or_default();
    let corners = declared(WHAT, &package, manifest.corners_file.as_deref(), |text| parse_corners(WHAT, text, &package.members))?.unwrap_or_default();
    let parasitics = declared(WHAT, &package, manifest.parasitics_file.as_deref(), |text| parse_parasitics(WHAT, text, &layers, &vias, &devices))?;
    Ok(Technology {
        lock: PdkLock { name: manifest.name.clone(), version: manifest.version, sha256: package.sha256 },
        name: manifest.name,
        process: manifest.process,
        qualification: Qualification::Experimental,
        grid: manifest.grid_nm,
        layers,
        vias,
        rules,
        devices,
        corners,
        parasitics,
    })
}

/// Parse a declaration file from its hashed bytes. `None` if the package doesn't name the file.
fn declared<T>(what: &'static str, package: &HashedPackage, name: Option<&str>, parse: impl FnOnce(&str) -> Result<T>) -> Result<Option<T>> {
    let Some(name) = name else {
        return Ok(None);
    };
    let bytes =
        package.declarations.get(name).ok_or_else(|| Refusal::invalid(what, format!("the package declares {name} but the file is missing")))?;
    parse(utf8(what, name, bytes)?).map(Some)
}

/// Verify the installed release name, version and content hash against a project lock.
pub fn verify(lock: &PdkLock, dir: &Path) -> Result<bool> {
    let package = read_package(dir)?;
    let manifest = Manifest::parse("pdk::verify", &package.manifest)?;
    Ok(manifest.name == lock.name && manifest.version == lock.version && package.sha256.eq_ignore_ascii_case(&lock.sha256))
}

/// A file of an installed package, as it was when the package matched its lock.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LockedFile {
    pub path: PathBuf,
    /// The SHA-256 of the content, in lower-case hexadecimal.
    pub sha256: String,
}

/// Check an installed package against a lock as [`verify`] does, and identify one of its files, such as the
/// model library of a corner, from the same bytes. The path is relative to the package and separated by `/`.
///
/// A package that is not the locked one is refused. Whoever reads the file later must compare its hash with
/// this one, because the file can change in between.
pub fn locked_file(lock: &PdkLock, dir: &Path, relative: &str) -> Result<LockedFile> {
    const WHAT: &str = "pdk::locked_file";
    let (package, file) = read_package_and_file(dir, relative)?;
    let manifest = Manifest::parse(WHAT, &package.manifest)?;
    if manifest.name != lock.name || manifest.version != lock.version || !package.sha256.eq_ignore_ascii_case(&lock.sha256) {
        let reason = format!("{} no longer holds the package {} {} with the hash of the lock", dir.display(), lock.name, lock.version);
        return Err(Refusal::conflict(WHAT, reason));
    }
    let (path, sha256) = file.ok_or_else(|| Refusal::invalid(WHAT, format!("the package {} has no model file {relative:?}", lock.name)))?;
    Ok(LockedFile { path, sha256 })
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
        layers.push(LayerDef {
            id: record.id,
            name: record.name.clone(),
            gds: pair,
            purpose: record.purpose,
            conducting: record.conducting,
            conductor: record.conductor,
        });
    }
    // A layer may name one that comes after it.
    check_conductors(what, &layers, &[])?;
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
