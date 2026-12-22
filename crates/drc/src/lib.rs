//! Design rule checking: native geometric checks, coverage reports and comparison with reference decks
//!
//! - Design: DESIGN_SPEC.md §4.4
//! - Milestone: M3
//! - Reuse: Reference results come from KLayout run as a black box (`siliconcraft-adapters`); never read KLayout's DRC source (GPL).
//!
//! **Status:** width, spacing, enclosure, extension and area rules are checked on Manhattan geometry, and
//! two reports can be compared. The meaning of each rule kind is in `docs/pdk-package-format.md`, and
//! [`check_rule`] is its only implementation: the generators in `siliconcraft-pcell` ask it too.
//! Density is checked only through [`check_density`], because a rule doesn't declare where its windows
//! go. The antenna check returns [`Refusal::NotImplemented`]. Results have not been compared with a
//! reference tool yet.

use std::collections::BTreeMap;
use std::collections::btree_map::Entry;
use std::rc::Rc;

use siliconcraft_database::{CellId, Database, Provenance, ViewId, ViewKind};
use siliconcraft_geometry::{Coord, Polygon, Rect, Region};
use siliconcraft_layout::merged_layer;
use siliconcraft_pdk::{DesignRule, LayerId, Permission, Rule, Technology};
pub use siliconcraft_refusal::{Refusal, Result};

mod compare;
mod density;
mod extension;
mod facing;
mod index;
mod places;
mod scan;
#[cfg(test)]
mod test_cells;
#[cfg(test)]
mod tests;

pub use compare::{Comparison, compare};
pub use density::{DensityWindow, check_density};
pub use extension::check_extension;
pub use facing::{check_crossing_spacing, check_enclosure, check_enclosure_where_met, check_spacing, check_width};
pub use places::{Fault, Findings, MAX_MARKERS, Place};

/// Most markers kept in one run. After that, each broken rule still lists one marker.
pub const MAX_RUN_MARKERS: usize = 1 << 18;

/// Longest ID of a checked rule in bytes, because every violation repeats it.
const MAX_ID_BYTES: usize = 256;

/// Most rectangles that a run keeps for later rules, which takes 256 MiB.
const MAX_KEPT_RECTANGLES: usize = 1 << 23;

/// One place where a rule is broken, or one undersized island. The markers are in the coordinates of the
/// checked `cell`. Markers of an area rule have disjoint interiors and together cover the island,
/// excluding its holes, unless the report names the rule as truncated. Markers of a distance rule may
/// overlap ([`Place`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Violation {
    pub rule_id: String,
    pub message: String,
    pub cell: CellId,
    pub markers: Vec<Polygon>,
}

/// Which engine ran the check.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Engine {
    Native,
    KLayout,
}

/// What a finished run shows about the design (§16.3).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Status {
    /// The technology declares no rule the engine can check, so the run shows nothing.
    NotVerified,
    /// At least one checked rule is broken.
    Failed,
    /// Every checked rule holds. Rules outside the coverage are still unverified.
    PassedCoveredRules,
}

/// Which rules of a technology an engine checks, in declared order. Every declared rule is either in `checked` or in
/// `unsupported`.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct RuleCoverage {
    /// Rules checked by the engine that made the report.
    pub checked: Vec<String>,
    pub unsupported: Vec<UnsupportedRule>,
    /// What checked rules leave out because their own meaning says so. Every rule here is also in `checked`.
    pub exempt: Vec<Exemption>,
}

/// A declared rule that an engine does not check.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UnsupportedRule {
    pub rule_id: String,
    pub reason: String,
}

/// What a checked rule says nothing about, such as area that two layers may share.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Exemption {
    pub rule_id: String,
    pub what: String,
}

/// The result of a DRC run. "Passed" only ever means "passed the covered rules" (§16.3).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DrcReport {
    pub engine: Engine,
    /// The layout view that was checked, with its placed hierarchy.
    pub view: ViewId,
    pub violations: Vec<Violation>,
    /// Checked rules with more markers than `violations` lists. More places may be broken. It is also
    /// possible that listed violations belong to one place, because the markers that join them are missing.
    pub truncated: Vec<String>,
    pub coverage: RuleCoverage,
    pub provenance: Provenance,
}

impl DrcReport {
    /// Whether the checked rules hold, and whether any were checked at all.
    pub fn status(&self) -> Status {
        if !self.violations.is_empty() || !self.truncated.is_empty() {
            Status::Failed
        } else if self.coverage.checked.is_empty() {
            Status::NotVerified
        } else {
            Status::PassedCoveredRules
        }
    }
}

/// What the native engine covers of a technology's rules, without a layout. A native report of [`run`]
/// has the same coverage.
pub fn coverage(technology: &Technology) -> RuleCoverage {
    let mut coverage = RuleCoverage::default();
    for rule in &technology.rules {
        match check_of(rule) {
            Ok(check) => {
                coverage.checked.push(rule.id.clone());
                coverage.exempt.extend(check.exempts().map(|what| Exemption { rule_id: rule.id.clone(), what }));
            }
            Err(reason) => coverage.unsupported.push(UnsupportedRule { rule_id: rule.id.clone(), reason }),
        }
    }
    coverage
}

/// The check that a run makes for a declared rule, or the reason why it makes none.
fn check_of(rule: &Rule) -> std::result::Result<Check, String> {
    let bytes = rule.id.len();
    if bytes > MAX_ID_BYTES {
        return Err(format!("its ID has {bytes} bytes, more than the limit of {MAX_ID_BYTES} for a checked rule"));
    }
    Check::new(&rule.rule)
}

/// What one rule says about a set of layers.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RuleCheck {
    /// The rule holds if there is no breach.
    Checked {
        breaches: Vec<Breach>,
        /// Whether there are more markers than the breaches list. The limit is [`MAX_MARKERS`].
        truncated: bool,
    },
    /// Nothing is known about the rule, because it's a density rule, a rule that the package gives only as text,
    /// or one that asks a layer to enclose or extend past itself.
    NotChecked { reason: String },
}

/// One place where a rule is broken, or one undersized island.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Breach {
    /// What is wrong, with the measured value and the limit.
    pub message: String,
    /// In the coordinates of the checked layers. There is at least one.
    pub markers: Vec<Rect>,
}

/// Check one rule on merged layers, exactly as [`run`] does. `layer` gives the geometry of a layer that the rule
/// names, and an empty region for a layer without shapes. That is not a reason to pass: a shape has to be
/// enclosed even if the enclosing layer has no shapes.
///
/// The result doesn't say what the rule leaves out. [`coverage`] does, and it also names the rules that a run skips
/// because their ID is too long.
pub fn check_rule(rule: &DesignRule, layer: impl FnMut(LayerId) -> Result<Rc<Region>>) -> Result<RuleCheck> {
    match Check::new(rule) {
        Ok(check) => {
            let (breaches, truncated) = check.run(MAX_MARKERS, layer, |refusal| refusal)?;
            Ok(RuleCheck::Checked { breaches, truncated })
        }
        Err(reason) => Ok(RuleCheck::NotChecked { reason }),
    }
}

/// A rule that the native engine checks exactly.
#[derive(Debug, Clone, Copy)]
enum Check {
    Width {
        layer: LayerId,
        min: Coord,
    },
    Spacing {
        layer: LayerId,
        other: Option<LayerId>,
        min: Coord,
    },
    /// Two layers that may share area.
    CrossingSpacing {
        layer: LayerId,
        other: LayerId,
        min: Coord,
    },
    Enclosure {
        inner: LayerId,
        outer: LayerId,
        min: Coord,
    },
    /// `inner` may also lie beside `outer`.
    EnclosureWhereMet {
        inner: LayerId,
        outer: LayerId,
        min: Coord,
    },
    Extension {
        layer: LayerId,
        over: LayerId,
        min: Coord,
    },
    Area {
        layer: LayerId,
        min_nm2: i128,
    },
}

impl Check {
    /// The check for a rule, or the reason why there is none.
    fn new(rule: &DesignRule) -> std::result::Result<Self, String> {
        match *rule {
            DesignRule::MinWidth { layer, width: min } => Ok(Self::Width { layer, min }),
            DesignRule::MinSpacing { layer, other, overlap, spacing: min } => match (other.filter(|&other| other != layer), overlap) {
                (Some(other), Permission::Allowed) => Ok(Self::CrossingSpacing { layer, other, min }),
                (other, _) => Ok(Self::Spacing { layer, other, min }),
            },
            DesignRule::MinEnclosure { inner, outer, .. } if inner == outer => Err(format!("layer {} can't enclose itself", inner.0)),
            DesignRule::MinEnclosure { inner, outer, inner_beside_outer, enclosure: min } => match inner_beside_outer {
                Permission::Forbidden => Ok(Self::Enclosure { inner, outer, min }),
                Permission::Allowed => Ok(Self::EnclosureWhereMet { inner, outer, min }),
            },
            DesignRule::MinExtension { layer, over, .. } if layer == over => Err(format!("layer {} can't extend past itself", layer.0)),
            DesignRule::MinExtension { layer, over, extension: min } => Ok(Self::Extension { layer, over, min }),
            DesignRule::MinArea { layer, area_nm2: min_nm2 } => Ok(Self::Area { layer, min_nm2 }),
            DesignRule::Density { .. } => {
                Err("the rule declares a density window, but neither the step between windows nor the chip area they must cover".to_owned())
            }
            DesignRule::Unsupported { ref description } => Err(description.clone()),
        }
    }

    /// The layers the check reads, in the order of the rule's fields.
    fn layers(self) -> (LayerId, Option<LayerId>) {
        match self {
            Self::Width { layer, .. } | Self::Area { layer, .. } => (layer, None),
            Self::Spacing { layer, other, .. } => (layer, other),
            Self::CrossingSpacing { layer, other, .. } => (layer, Some(other)),
            Self::Enclosure { inner, outer, .. } | Self::EnclosureWhereMet { inner, outer, .. } => (inner, Some(outer)),
            Self::Extension { layer, over, .. } => (layer, Some(over)),
        }
    }

    /// What the rule doesn't judge because it allows it.
    fn exempts(self) -> Option<String> {
        match self {
            Self::CrossingSpacing { layer, other, .. } => Some(format!("area that layers {} and {} share is not judged", layer.0, other.0)),
            Self::EnclosureWhereMet { inner, outer, .. } => {
                Some(format!("a shape of layer {} that shares no area with layer {} is not judged", inner.0, outer.0))
            }
            _ => None,
        }
    }

    /// What is wrong at a place, with exact values.
    fn message(self, fault: Fault) -> String {
        let (first, second) = self.layers();
        let (first, second) = (first.0, second.unwrap_or(first).0);
        let (name, min) = match self {
            Self::Width { min, .. } => ("width", i128::from(min)),
            Self::Spacing { min, .. } | Self::CrossingSpacing { min, .. } => ("spacing", i128::from(min)),
            Self::Enclosure { min, .. } | Self::EnclosureWhereMet { min, .. } => ("enclosure", i128::from(min)),
            Self::Extension { min, .. } => ("extension", i128::from(min)),
            Self::Area { min_nm2, .. } => ("area", min_nm2),
        };
        match fault {
            Fault::Distance { dx, dy } if dx == 0 || dy == 0 => format!("{name} {} nm is below the minimum {min} nm", dx.max(dy)),
            Fault::Distance { dx, dy } => format!("{name} between corners {dx} nm apart in x and {dy} nm in y is below the minimum {min} nm"),
            Fault::Overlap => format!("layers {first} and {second} overlap, which this rule forbids; they must be {min} nm apart"),
            Fault::Outside if matches!(self, Self::EnclosureWhereMet { .. }) => {
                format!("layer {first} is only partly covered by layer {second}, which must enclose it by {min} nm where the two meet")
            }
            Fault::Outside => format!("layer {first} is not covered by layer {second}, which must enclose it by {min} nm"),
            Fault::Ends => format!("layer {first} ends or turns back on layer {second} instead of crossing it"),
        }
    }

    /// Run the check and keep at most `cap` markers. Also returns whether there are more. `read` gives the
    /// merged geometry of a layer, and `explain` adds the rule to a refusal of the check itself.
    fn run(
        self,
        cap: usize,
        mut read: impl FnMut(LayerId) -> Result<Rc<Region>>,
        explain: impl Fn(Refusal) -> Refusal,
    ) -> Result<(Vec<Breach>, bool)> {
        let findings = match self {
            Self::Width { layer, min } => facing::width(&*read(layer)?, min, cap),
            Self::Spacing { layer, other: None, min } => facing::spacing(&*read(layer)?, None, min, cap),
            Self::Spacing { layer, other: Some(other), min } => facing::spacing(&*read(layer)?, Some(&*read(other)?), min, cap),
            Self::CrossingSpacing { layer, other, min } => facing::crossing_spacing(&*read(layer)?, &*read(other)?, min, cap),
            Self::Enclosure { inner, outer, min } => facing::enclosure(&*read(inner)?, &*read(outer)?, min, cap),
            Self::EnclosureWhereMet { inner, outer, min } => facing::enclosure_where_met(&*read(inner)?, &*read(outer)?, min, cap),
            Self::Extension { layer, over, min } => extension::extension(&*read(layer)?, &*read(over)?, min, cap),
            Self::Area { layer, min_nm2 } => return undersized(&*read(layer)?, min_nm2, cap).map_err(explain),
        }
        .map_err(explain)?;
        let breaches = findings.places.into_iter().map(|place| Breach { message: self.message(place.fault), markers: place.markers }).collect();
        Ok((breaches, findings.truncated))
    }
}

/// Run every rule the engine covers on a layout view and its placed hierarchy.
///
/// The native engine checks width, spacing, enclosure, extension and area rules, and the coverage names
/// every other declared rule with the reason. It also says what a checked rule leaves out because it allows
/// two layers to overlap, or one to lie beside the other. Each rule reads its layers as [`merged_layer`] returns
/// them: merged through the hierarchy, whatever the nets are. Labels and shapes without area play no
/// part. Rules run in declared order.
///
/// A rule lists at most [`MAX_MARKERS`] markers, and less once the run has [`MAX_RUN_MARKERS`], but
/// always at least one if it is broken. The report names every rule that has more.
///
/// Geometry that cannot be measured exactly on a layer of a checked rule refuses the whole run, and so
/// does a layer or a hierarchy above the size limits of the checks and of [`merged_layer`]. Layers
/// without a checked rule are not read.
///
/// The checks take seconds for 100,000 rectangles, but [`merged_layer`] can take much longer: its time
/// grows with the square of the number of shapes that lie side by side and end at different heights.
pub fn run(database: &Database, view: ViewId, technology: &Technology, engine: Engine) -> Result<DrcReport> {
    const WHAT: &str = "drc::run";
    if engine != Engine::Native {
        return Err(Refusal::unsupported(WHAT, format!("the {engine:?} engine is not connected yet")));
    }
    let layout = database.view(view)?;
    if layout.kind != ViewKind::Layout {
        return Err(Refusal::invalid(WHAT, format!("{view:?} is a {:?} view, expected a layout", layout.kind)));
    }
    let cell = layout.cell;
    let checks: Vec<_> = technology.rules.iter().filter_map(|rule| Some((&rule.id, check_of(rule).ok()?))).collect();
    // The last check that reads each layer. Its geometry is released after that.
    let mut last_use = BTreeMap::new();
    for (index, (_, check)) in checks.iter().enumerate() {
        let (first, second) = check.layers();
        last_use.extend([first].into_iter().chain(second).map(|layer| (layer, index)));
    }

    let (mut violations, mut truncated) = (Vec::new(), Vec::new());
    let mut markers_left = MAX_RUN_MARKERS;
    let mut regions: BTreeMap<LayerId, Rc<Region>> = BTreeMap::new();
    for (index, &(rule, check)) in checks.iter().enumerate() {
        let read = |layer: LayerId| match regions.entry(layer) {
            Entry::Occupied(entry) => Ok(Rc::clone(entry.get())),
            Entry::Vacant(entry) => {
                let merged =
                    merged_layer(database, view, layer).map_err(|refusal| in_rule(WHAT, rule, &format!(" on layer {}", layer.0), refusal))?;
                Ok(Rc::clone(entry.insert(Rc::new(merged))))
            }
        };
        let explain = |refusal| {
            let place = match check.layers() {
                (layer, None) => format!(" on layer {}", layer.0),
                (first, Some(second)) => format!(" on layers {} and {}", first.0, second.0),
            };
            in_rule(WHAT, rule, &place, refusal)
        };
        let (breaches, cut_off) = check.run(MAX_MARKERS.min(markers_left).max(1), read, explain)?;
        for Breach { message, markers } in breaches {
            markers_left = markers_left.saturating_sub(markers.len());
            let markers = markers.iter().map(Rect::to_polygon).collect::<Result<_>>()?;
            violations.push(Violation { rule_id: rule.clone(), message, cell, markers });
        }
        if cut_off {
            truncated.push(rule.clone());
        }
        release(&mut regions, MAX_KEPT_RECTANGLES, |layer| last_use.get(layer).is_some_and(|&last| last > index));
    }
    let provenance = Provenance {
        revision: database.revision()?,
        pdk: technology.lock.clone(),
        tool: "SiliconCraft native DRC".to_owned(),
        tool_version: env!("CARGO_PKG_VERSION").to_owned(),
    };
    Ok(DrcReport { engine, view, violations, truncated, coverage: coverage(technology), provenance })
}

/// Drop the merged layers that no later check needs, and those that would bring the rest above `limit`
/// rectangles. A few arrays on many layers are enough to fill the memory. A dropped layer is merged again for
/// the next check that reads it.
fn release(regions: &mut BTreeMap<LayerId, Rc<Region>>, limit: usize, needed: impl Fn(&LayerId) -> bool) {
    let mut kept = 0;
    regions.retain(|layer, region| {
        let count = region.rectangles().len();
        let keep = needed(layer) && count <= limit - kept;
        if keep {
            kept += count;
        }
        keep
    });
}

/// Say which rule and layers a refusal came from.
fn in_rule(what: &'static str, rule: &str, place: &str, refusal: Refusal) -> Refusal {
    let context = |reason: String| format!("rule {rule:?}{place}: {reason}");
    match refusal {
        Refusal::Unsupported { reason, .. } => Refusal::unsupported(what, context(reason)),
        Refusal::Invalid { reason, .. } => Refusal::invalid(what, context(reason)),
        Refusal::Overflow { .. } => Refusal::unsupported(what, context(refusal.to_string())),
        other => other,
    }
}

/// The undersized islands with at most `cap` markers in all, and whether there are more.
fn undersized(region: &Region, min_nm2: i128, cap: usize) -> Result<(Vec<Breach>, bool)> {
    let (mut breaches, mut left) = (Vec::new(), cap);
    for island in check_area(region, min_nm2)? {
        let markers = island.rectangles();
        if left > 0 {
            let message = format!("area {} nm^2 is below the minimum {min_nm2} nm^2", island.area()?);
            breaches.push(Breach { message, markers: markers.iter().take(left).copied().collect() });
        }
        if markers.len() > left {
            return Ok((breaches, true));
        }
        left -= markers.len();
    }
    Ok((breaches, false))
}

/// Islands whose area is strictly smaller than `min_nm2`, which must be positive. Pieces that share
/// an edge form one island, pieces that meet at a point do not, and holes do not count as area.
pub fn check_area(region: &Region, min_nm2: i128) -> Result<Vec<Region>> {
    if min_nm2 <= 0 {
        return Err(Refusal::invalid("drc::check_area", format!("the minimum area must be positive, not {min_nm2} nm^2")));
    }
    let mut undersized = Vec::new();
    for island in region.islands() {
        match island.area() {
            Ok(area) if area < min_nm2 => undersized.push(island),
            // An area beyond i128 is larger than any limit an i128 can hold.
            Ok(_) | Err(Refusal::Overflow { .. }) => {}
            Err(refusal) => return Err(refusal),
        }
    }
    Ok(undersized)
}

/// TODO(M3): Antenna ratio check per gate.
#[allow(unused_variables)] // Parameters of a stub.
pub fn check_antenna(database: &Database, view: ViewId, technology: &Technology) -> Result<Vec<Violation>> {
    Err(Refusal::not_implemented("drc::check_antenna", "§4.4"))
}
