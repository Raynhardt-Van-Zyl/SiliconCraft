//! Design rule checking: native geometric checks, coverage reports and comparison with reference decks
//!
//! - Design: DESIGN_SPEC.md §4.4
//! - Milestone: M3
//! - Reuse: Reference results come from KLayout run as a black box (`siliconcraft-adapters`); never read KLayout's DRC source (GPL).
//!
//! **Status:** native minimum-area checks are implemented. Every other rule kind is reported as
//! unsupported, and the remaining functions return [`Refusal::NotImplemented`].
#![allow(unused_variables)] // Stub parameters. Remove once this crate's functions are implemented.

use std::collections::BTreeMap;
use std::collections::btree_map::Entry;

use siliconcraft_database::{CellId, Database, Provenance, ViewId, ViewKind};
use siliconcraft_geometry::{Coord, Polygon, Rect, Region};
use siliconcraft_layout::merged_layer;
use siliconcraft_pdk::{DesignRule, LayerId, RuleCoverage, Technology};
pub use siliconcraft_refusal::{Refusal, Result};

#[cfg(test)]
mod tests;

/// The most marker polygons in one report, which takes about 400 MiB with one marker per violation.
const MAX_MARKERS: usize = 1 << 20;

/// One place where a rule is broken. The markers are in the coordinates of the checked `cell`.
/// They have disjoint interiors and together cover the offending geometry, excluding its holes.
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

/// The result of a DRC run. "Passed" only ever means "passed the covered rules" (§16.3).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DrcReport {
    pub engine: Engine,
    pub violations: Vec<Violation>,
    pub coverage: RuleCoverage,
    pub provenance: Provenance,
}

impl DrcReport {
    /// Whether the checked rules hold, and whether any were checked at all.
    pub fn status(&self) -> Status {
        // A native run has not checked the rules that only an external engine covers.
        let checked = !self.coverage.native.is_empty() || (self.engine != Engine::Native && !self.coverage.external_only.is_empty());
        if !self.violations.is_empty() {
            Status::Failed
        } else if !checked {
            Status::NotVerified
        } else {
            Status::PassedCoveredRules
        }
    }
}

/// Run every rule the engine covers on a layout view and its placed hierarchy.
///
/// The native engine checks minimum-area rules, and the coverage names every other declared rule
/// as unsupported. Rules run in declared order. Geometry that cannot be measured exactly on a
/// checked layer refuses the whole run, and so does a hierarchy larger than the limit of
/// [`merged_layer`]. A report of more than 2^20 markers is refused too: one small cell in an array can
/// break a rule millions of times. Labels and rectangles without width or height have no area and are
/// not reported. Layers without a checked rule are not read.
pub fn run(database: &Database, view: ViewId, technology: &Technology, engine: Engine) -> Result<DrcReport> {
    run_within(MAX_MARKERS, database, view, technology, engine)
}

fn run_within(limit: usize, database: &Database, view: ViewId, technology: &Technology, engine: Engine) -> Result<DrcReport> {
    const WHAT: &str = "drc::run";
    if engine != Engine::Native {
        return Err(Refusal::unsupported(WHAT, format!("the {engine:?} engine is not connected yet")));
    }
    let layout = database.view(view)?;
    if layout.kind != ViewKind::Layout {
        return Err(Refusal::invalid(WHAT, format!("{view:?} is a {:?} view, expected a layout", layout.kind)));
    }
    let cell = layout.cell;
    let mut coverage = RuleCoverage::default();
    let mut violations = Vec::new();
    let mut markers = 0;
    let mut regions: BTreeMap<LayerId, Region> = BTreeMap::new();
    for (index, rule) in technology.rules.iter().enumerate() {
        let DesignRule::MinArea { layer, area_nm2 } = rule.rule else {
            coverage.unsupported.push(rule.id.clone());
            continue;
        };
        let explain = |refusal| in_rule(WHAT, &rule.id, layer, refusal);
        let region = match regions.entry(layer) {
            Entry::Occupied(entry) => entry.into_mut(),
            Entry::Vacant(entry) => entry.insert(merged_layer(database, view, layer).map_err(explain)?),
        };
        let islands = check_area(region, area_nm2).map_err(explain)?;
        markers += islands.iter().map(|island| island.rectangles().len()).sum::<usize>();
        if markers > limit {
            let reason = format!("the rules are broken in so many places that the report needs {markers} markers, more than the limit of {limit}");
            return Err(explain(Refusal::unsupported(WHAT, format!("{reason}. Check the placed cells first"))));
        }
        // A region can take as much memory as the whole report. Keep it only for the rules that still need it.
        if !technology.rules[index + 1..].iter().any(|later| matches!(later.rule, DesignRule::MinArea { layer: next, .. } if next == layer)) {
            regions.remove(&layer);
        }
        for island in islands {
            violations.push(Violation {
                rule_id: rule.id.clone(),
                message: format!("area {} nm^2 is below the minimum {area_nm2} nm^2", island.area()?),
                cell,
                markers: island.without_holes()?,
            });
        }
        coverage.native.push(rule.id.clone());
    }
    let provenance = Provenance {
        revision: database.revision()?,
        pdk: technology.lock.clone(),
        tool: "SiliconCraft native DRC".to_owned(),
        tool_version: env!("CARGO_PKG_VERSION").to_owned(),
    };
    Ok(DrcReport { engine, violations, coverage, provenance })
}

/// Say which rule and layer a geometry refusal came from.
fn in_rule(what: &'static str, rule: &str, layer: LayerId, refusal: Refusal) -> Refusal {
    let context = |reason: String| format!("rule {rule:?} on layer {}: {reason}", layer.0);
    match refusal {
        Refusal::Unsupported { reason, .. } => Refusal::unsupported(what, context(reason)),
        Refusal::Invalid { reason, .. } => Refusal::invalid(what, context(reason)),
        Refusal::Overflow { .. } => Refusal::unsupported(what, context(refusal.to_string())),
        other => other,
    }
}

/// TODO(M3): Markers where the region is narrower than `min`.
pub fn check_width(region: &Region, min: Coord) -> Result<Vec<Polygon>> {
    Err(Refusal::not_implemented("drc::check_width", "§4.4"))
}

/// TODO(M3): Markers where shapes are closer than `min` (within one region, or between two).
pub fn check_spacing(a: &Region, b: Option<&Region>, min: Coord) -> Result<Vec<Polygon>> {
    Err(Refusal::not_implemented("drc::check_spacing", "§4.4"))
}

/// TODO(M3): Markers where `outer` encloses `inner` by less than `min`.
pub fn check_enclosure(inner: &Region, outer: &Region, min: Coord) -> Result<Vec<Polygon>> {
    Err(Refusal::not_implemented("drc::check_enclosure", "§4.4"))
}

/// TODO(M3): Markers where `layer` extends past `over` by less than `min`.
pub fn check_extension(layer: &Region, over: &Region, min: Coord) -> Result<Vec<Polygon>> {
    Err(Refusal::not_implemented("drc::check_extension", "§4.4"))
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

/// TODO(M3): Windows whose density is outside the limits.
pub fn check_density(region: &Region, extent: &Rect, window: Coord, step: Coord, min_percent: u8, max_percent: u8) -> Result<Vec<Rect>> {
    Err(Refusal::not_implemented("drc::check_density", "§4.4"))
}

/// TODO(M3): Antenna ratio check per gate.
pub fn check_antenna(database: &Database, view: ViewId, technology: &Technology) -> Result<Vec<Violation>> {
    Err(Refusal::not_implemented("drc::check_antenna", "§4.4"))
}

/// TODO(M3): Differences between a native and a reference report: the differential test (§16.1).
pub fn compare(native: &DrcReport, reference: &DrcReport) -> Result<Vec<String>> {
    Err(Refusal::not_implemented("drc::compare", "§4.4"))
}
