//! Building a package from a downloaded copy of a public PDK (DESIGN_SPEC.md §8).
//!
//! The repository of SiliconCraft holds no PDK data. It holds a [`Mapping`]: which layers of a PDK a package needs and what
//! for, and which of its design rules a rule kind can say. Layer numbers, limits, sizes and texts are read from the files of
//! the PDK that is on the user's disk, and only when the package is built.
//!
//! What a build does not understand stops it. A layer that the mapping does not name is left out of the package, so a GDSII
//! import refuses it. A rule that no kind can say is declared as unsupported, with the text of the PDK and the reason, so
//! every DRC report names it. A rule is checked only if its text is the one that was read when its kind was chosen. If the
//! PDK gives its limit in a table and in the settings, both have to agree.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use siliconcraft_geometry::Coord;

use crate::{DeviceKind, GdsLayer, LayerPurpose, PdkLock, Permission, Refusal, Result};

mod assemble;
mod files;
mod ihp_sg13g2;
mod layer_properties;
mod models;
mod numbers;
mod revision;
mod rule_tables;
#[cfg(test)]
mod tests;
mod toml_text;

const WHAT: &str = "pdk::build_ihp_sg13g2";

/// What to build a package from, and where to.
#[derive(Debug, Clone, Copy)]
pub struct BuildRequest<'a> {
    /// The folder of the PDK that holds `LICENSE`, `AUTHORS` and `ihp-sg13g2`. It is only read.
    pub source: &'a Path,
    /// The commit of the PDK, as 40 hexadecimal digits in lower case. It is needed if `.git` in the source does not say it, and
    /// refused if that says another one.
    pub revision: Option<&'a str>,
    /// The folder of all packages. The new one is in `<packages>/ihp-sg13g2/<version>`, which may not exist yet.
    pub packages: &'a Path,
}

/// Where the revision of a package comes from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RevisionSource {
    /// The `.git` folder of the PDK. Files that were changed after the checkout do not show there.
    Git,
    /// The caller stated it, and nothing could confirm it.
    Stated,
}

/// A finished package, and what it covers.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BuildReport {
    /// The identity of the package, from loading the finished folder.
    pub lock: PdkLock,
    pub directory: PathBuf,
    /// The commit of the PDK.
    pub revision: String,
    pub revision_from: RevisionSource,
    /// The rules that DRC runs.
    pub checked: Vec<String>,
    /// Every other rule of the PDK, and why DRC does not run it. The package says so in words.
    pub unsupported: Vec<(String, NotChecked)>,
    /// The layers that the package does not declare. A GDSII import refuses a shape on one.
    pub left_out: Vec<LeftOutLayer>,
    /// Whether the document of design rules is the one that the mapping was written from.
    pub document_read: bool,
}

/// Why a rule of the PDK is not checked.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum NotChecked {
    /// No rule kind says the same.
    NoKind,
    /// It is about layers that the package leaves out.
    LayerLeftOut,
    /// It is the largest size of a rule whose smallest size is checked under this ID.
    MaximumOf(String),
    /// It holds wherever this rule holds.
    HoldsWith(String),
    /// It allows more in some places than a rule that is checked everywhere. This rule has the limit for those places.
    Relaxed(String),
    /// The PDK has only numbers for it, and no text that says what they limit.
    Unexplained,
    /// The document of design rules is missing or is another one, so its rules may not all be in the list.
    Unread,
}

/// A layer of the PDK that a package does not declare.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LeftOutLayer {
    pub name: String,
    pub gds: GdsLayer,
    pub reason: String,
}

/// Build an installed package from a copy of the [IHP Open PDK](https://github.com/IHP-GmbH/IHP-Open-PDK) for the process
/// SG13G2.
///
/// The package has the layers of transistors, contacts and metals, the vias, the design rules that a rule kind can say, and
/// four MOS transistors. `provenance.toml` in it has the revision, the hash of every file that was read and the layers left
/// out. The licence and the list of authors of the PDK are copied. The same files of the PDK give the same package on every
/// computer, but the package says whether `.git` or the caller gave the revision, so these two differ.
///
/// # Refused
///
/// - A PDK that differs from the one the mapping was written for in something that matters: layers, rules or settings that
///   are gone, new or renamed, a changed text or two different limits of a checked rule, and other forms of the transistor
///   models. The refusal lists all of these. A changed text of an unsupported rule and a new layer do not stop the build.
/// - A version folder that exists, also one without `pdk.toml` that a stopped build left. Nothing is ever replaced.
/// - A folder for packages inside the PDK.
///
/// A build that fails leaves nothing behind that loads as a package.
pub fn build_ihp_sg13g2(request: &BuildRequest<'_>) -> Result<BuildReport> {
    build(request, &ihp_sg13g2::MAPPING)
}

fn build(request: &BuildRequest<'_>, mapping: &Mapping) -> Result<BuildReport> {
    files::check_folders(request.source, request.packages)?;
    // The files come first: a folder that is not the PDK has no revision to ask for.
    let inputs = files::Inputs::read(request.source, mapping)?;
    let (revision, revision_from) = revision::find(request.source, request.revision)?;
    let made = assemble::assemble(&inputs, mapping, &revision, revision_from)?;
    let check = |directory: &Path| made.check(mapping.name, directory);
    let (directory, lock) = files::write_package(request.packages, mapping.name, &made.version, &made.files, check)?;
    Ok(BuildReport {
        lock,
        directory,
        revision,
        revision_from,
        checked: made.checked,
        unsupported: made.unsupported,
        left_out: made.left_out,
        document_read: inputs.document_read,
    })
}

/// A layer by the name that the PDK gives it, never by its number.
type L = &'static str;

/// What SiliconCraft knows about one PDK. It is only data, and holds no layer number, limit or text of the PDK.
struct Mapping {
    /// Goes up with every change that gives another package for the same files.
    number: u32,
    name: &'static str,
    process: &'static str,
    repository: &'static str,
    /// The licence and the words that its file starts with.
    licence: (&'static str, &'static str),
    files: Files,
    /// The SHA-256 of the document that the mapping was written from.
    document_sha256: &'static str,
    /// The key of the manufacturing grid in the settings.
    grid: &'static str,
    layers: &'static [LayerRow],
    left_out: &'static [LeftOutRow],
    vias: &'static [ViaRow],
    transistor: TransistorLayers,
    devices: &'static [DeviceRow],
    checked: &'static [CheckedRow],
    unsupported: &'static [Group],
    /// A rule, its key and the checked rule that it always holds with.
    holds_with: &'static [(&'static str, &'static str, &'static str)],
    /// A checked rule, the place where the PDK allows more, and the checked rule with the limit for that place.
    relaxed: Option<(&'static str, &'static str, &'static str)>,
    /// Rules that are not checked, but whose text and limit the mapping uses, with the fingerprint of the text.
    relied_on: &'static [(&'static str, u64)],
    conditions: &'static [Condition],
    /// Settings that belong to a listed rule beside its limit, such as the length from which it holds, or that steer the making of
    /// fill.
    helper_keys: &'static [&'static str],
    /// Settings that no rule in the tables or in the document explains. They may be limits.
    unexplained_keys: &'static [&'static str],
}

impl Mapping {
    /// Every rule that the tables have, with its key in the settings or an empty text.
    fn table_rules(&self) -> impl Iterator<Item = (&'static str, &'static str)> {
        let checked = self.checked.iter().filter(|row| row.sentence.is_some()).map(|row| (row.id, row.key));
        let grouped = self.unsupported.iter().flat_map(|group| group.rules).copied();
        checked.chain(grouped).chain(self.holds_with.iter().map(|&(id, key, _)| (id, key)))
    }

    /// Every rule that only the document has.
    fn document_rules(&self) -> impl Iterator<Item = (&'static str, &'static str)> {
        let checked = self.checked.iter().filter(|row| row.sentence.is_none()).map(|row| (row.id, row.key));
        checked.chain(self.unsupported.iter().flat_map(|group| group.document_only).copied())
    }

    /// Every setting that the PDK has to have, some of them more than once.
    fn keys(&self) -> impl Iterator<Item = &'static str> {
        let rules = self.table_rules().chain(self.document_rules()).map(|(_, key)| key).filter(|key| !key.is_empty());
        rules.chain(self.helper_keys.iter().chain(self.unexplained_keys).copied()).chain([self.grid])
    }

    fn key_of(&self, id: &str) -> Option<&'static str> {
        self.table_rules().chain(self.document_rules()).find(|(known, key)| *known == id && !key.is_empty()).map(|(_, key)| key)
    }
}

/// Files of a PDK, relative to its folder.
struct Files {
    licence: &'static str,
    authors: &'static str,
    layers: &'static str,
    rules: &'static [&'static str],
    values: &'static str,
    document: &'static str,
}

struct LayerRow {
    name: L,
    purpose: LayerPurpose,
    conducting: bool,
    conductor: Option<L>,
}

struct LeftOutRow {
    /// Whole names, or with a `*` for any start or end.
    names: &'static [&'static str],
    reason: &'static str,
}

struct ViaRow {
    name: &'static str,
    bottom: L,
    cut: L,
    top: L,
    /// The rules with its size and its spacing.
    size: &'static str,
    spacing: &'static str,
}

struct TransistorLayers {
    active: L,
    gate: L,
    source_drain_via: &'static str,
    gate_via: &'static str,
}

struct DeviceRow {
    /// Of the device, and of its subcircuit in the file `header`.
    name: &'static str,
    kind: DeviceKind,
    header: &'static str,
    /// The file whose comments say for which sizes the model is valid.
    ranges: &'static str,
    implant: Option<L>,
    well: Option<L>,
    marker: Option<L>,
    tap: TapRow,
    length: Range,
    width: Range,
}

struct TapRow {
    implant: Option<L>,
    /// The rule with the side of the smallest square of a tap that abuts a source.
    abutted: &'static str,
}

struct Range {
    /// What the comment says after the range, if one file has several.
    of: &'static str,
    /// A rule that has to have the same smallest size.
    least: Option<&'static str>,
}

/// A rule that DRC checks.
struct CheckedRow {
    id: &'static str,
    /// Its limit in the settings of the rule deck, or empty.
    key: &'static str,
    /// The fingerprint of its text in the tables. `None` if only the document has the rule.
    sentence: Option<u64>,
    kind: Kind,
    /// Whether the PDK gives the same size as the largest one too, which is not checked.
    minimum_only: bool,
}

impl CheckedRow {
    /// The ID of the rule in the package.
    fn shown(&self) -> String {
        if self.minimum_only { format!("{} (min)", self.id) } else { self.id.to_owned() }
    }
}

#[derive(Clone, Copy)]
enum Kind {
    Width(L),
    Space(L),
    Area(L),
    /// Between two layers that may also overlap.
    SpaceBeside {
        layer: L,
        other: L,
    },
    Enclosure {
        inner: L,
        outer: L,
        beside: Permission,
    },
    Extension {
        layer: L,
        over: L,
    },
}

/// Rules that are not checked for one reason, each with its key in the settings or an empty text.
struct Group {
    /// Whether that is because the package leaves out their layers.
    left_out: bool,
    /// Goes on from "Not checked: ".
    reason: &'static str,
    rules: &'static [(&'static str, &'static str)],
    /// Rules that the tables do not have.
    document_only: &'static [(&'static str, &'static str)],
}

impl Group {
    fn why(&self) -> NotChecked {
        if self.left_out { NotChecked::LayerLeftOut } else { NotChecked::NoKind }
    }
}

/// Something between the limits of rules that the mapping relies on.
enum Condition {
    NotAbove { limit: &'static str, other: &'static str },
    SumAbove { sum: [&'static str; 2], limit: &'static str },
    SquareNotBelow { side: &'static str, area: &'static str },
}

/// Every reason to stop, so that one build shows all of them.
#[derive(Default)]
struct Problems(BTreeSet<String>);

impl Problems {
    /// The most problems that a refusal spells out.
    const SHOWN: usize = 40;

    fn add(&mut self, problem: impl Into<String>) {
        self.0.insert(problem.into());
    }

    /// The value, or `None` after noting why there is none.
    fn take<T>(&mut self, name: &str, result: Result<T>) -> Option<T> {
        result.map_err(|refusal| self.add(format!("{name}: {}", reason_of(&refusal)))).ok()
    }

    fn finish(self, mapping: &Mapping) -> Result<()> {
        if self.0.is_empty() {
            return Ok(());
        }
        let count = self.0.len();
        let shown: Vec<_> = self.0.into_iter().take(Self::SHOWN).collect();
        let more = if count > shown.len() { format!("\n  and {} more", count - shown.len()) } else { String::new() };
        let reason = format!(
            "this PDK is not the one that mapping {} of {} was written for, in {count} place(s). Somebody has to read them before a package can \
             be built\n  {}{more}",
            mapping.number,
            mapping.name,
            shown.join("\n  ")
        );
        Err(Refusal::unsupported(WHAT, reason))
    }
}

/// The reason of a refusal without the name of the operation.
fn reason_of(refusal: &Refusal) -> String {
    match refusal {
        Refusal::Unsupported { reason, .. } | Refusal::Invalid { reason, .. } | Refusal::Conflict { reason, .. } | Refusal::Io { reason, .. } => {
            reason.clone()
        }
        other => other.to_string(),
    }
}

/// Data of a PDK by the names that it uses.
type ByName<T> = BTreeMap<String, T>;

/// A smallest and a largest size in nanometres.
type Sizes = (Coord, Coord);
