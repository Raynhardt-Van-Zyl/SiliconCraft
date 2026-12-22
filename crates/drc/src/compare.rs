//! Differential testing: what two reports about the same design disagree on (DESIGN_SPEC.md §16.1).

use std::collections::{BTreeMap, BTreeSet};

use siliconcraft_geometry::{AngleClass, Point, Polygon, Rect, decompose_rectangles, triangulate};

use crate::index::Index;
use crate::places::Search;
use crate::{DrcReport, Refusal, Result, Violation};

#[cfg(test)]
mod tests;

const WHAT: &str = "drc::compare";

/// Most corners of one marker, because splitting a polygon takes quadratic time.
const MAX_CORNERS: usize = 4096;

/// Where two reports about the same design differ.
///
/// A marker has a match if it shares area with a marker of the same rule in the other report. Markers
/// that only touch don't match. The measured values and the shapes of the markers are not compared.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Comparison {
    /// Rules that both reports checked.
    pub compared: Vec<String>,
    /// Violations of the compared rules with the markers that have no match in the reference.
    pub only_native: Vec<Violation>,
    /// Violations of the compared rules with the markers that have no match in the native report.
    pub only_reference: Vec<Violation>,
    /// Rules that only one report checked. They are a difference in coverage, never a violation.
    pub checked_only_by_native: Vec<String>,
    pub checked_only_by_reference: Vec<String>,
    /// Compared rules for which a report lists only part of the violations. Violations missing from a
    /// report that is incomplete for the rule are not listed as differences.
    pub incomplete: Vec<String>,
}

impl Comparison {
    /// Whether the reports agree on the rules that both checked. This needs at least one such rule,
    /// complete lists of violations, and no violation that only one report has. It says nothing about
    /// the rules that one report didn't check.
    pub fn agrees(&self) -> bool {
        !self.compared.is_empty() && self.incomplete.is_empty() && self.only_native.is_empty() && self.only_reference.is_empty()
    }
}

/// Compare a native report with a reference report by rule and place.
///
/// Reports about different views, revisions or PDK locks are a conflict. The digest in the lock may
/// differ in letter case. All violations must name the same cell, because markers are compared in its
/// coordinates. A report is invalid if it lists a violation without markers, a marker without area on a
/// compared rule, or a violation of a rule that it did not check. Markers may have edges at any angle, and
/// one with more than 4,096 corners is refused.
pub fn compare(native: &DrcReport, reference: &DrcReport) -> Result<Comparison> {
    refuse_other_design(native, reference)?;
    let (checked, truncated) = checked_rules(native, "native")?;
    let (reference_checked, reference_truncated) = checked_rules(reference, "reference")?;

    let compared: Vec<_> = native.coverage.checked.iter().filter(|rule| reference_checked.contains(rule.as_str())).cloned().collect();
    let only = |rules: &[String], other: &BTreeSet<&str>| rules.iter().filter(|rule| !other.contains(rule.as_str())).cloned().collect();
    let mut comparison = Comparison {
        checked_only_by_native: only(&native.coverage.checked, &reference_checked),
        checked_only_by_reference: only(&reference.coverage.checked, &checked),
        incomplete: compared
            .iter()
            .filter(|rule| truncated.contains(rule.as_str()) || reference_truncated.contains(rule.as_str()))
            .cloned()
            .collect(),
        ..Comparison::default()
    };
    let (by_rule, reference_by_rule) = (violations_by_rule(native), violations_by_rule(reference));
    let mut unmatched = [BTreeSet::new(), BTreeSet::new()];
    for rule in &compared {
        let explain = |refusal| crate::in_rule(WHAT, rule, "", refusal);
        let ours = Markers::of(by_rule.get(rule.as_str())).map_err(explain)?;
        let theirs = Markers::of(reference_by_rule.get(rule.as_str())).map_err(explain)?;
        if !reference_truncated.contains(rule.as_str()) {
            unmatched[0].extend(ours.without_match(&theirs).map_err(explain)?);
        }
        if !truncated.contains(rule.as_str()) {
            unmatched[1].extend(theirs.without_match(&ours).map_err(explain)?);
        }
    }
    let [only_native, only_reference] = unmatched;
    comparison.only_native = cut_down(native, &only_native);
    comparison.only_reference = cut_down(reference, &only_reference);
    comparison.compared = compared;
    Ok(comparison)
}

fn refuse_other_design(native: &DrcReport, reference: &DrcReport) -> Result<()> {
    let (ours, theirs) = (&native.provenance, &reference.provenance);
    let conflict =
        |what: &str, ours: String, theirs: String| Err(Refusal::conflict(WHAT, format!("the reports are about {what} {ours} and {theirs}")));
    if native.view != reference.view {
        return conflict("views", native.view.0.to_string(), reference.view.0.to_string());
    }
    if ours.revision != theirs.revision {
        return conflict("revisions", ours.revision.0.to_string(), theirs.revision.0.to_string());
    }
    let (a, b) = (&ours.pdk, &theirs.pdk);
    if a.name != b.name || a.version != b.version || !a.sha256.eq_ignore_ascii_case(&b.sha256) {
        let show = |lock: &siliconcraft_pdk::PdkLock| format!("{} {} (SHA-256 {})", lock.name, lock.version, lock.sha256);
        return conflict("PDKs", show(a), show(b));
    }
    let mut cells = native.violations.iter().chain(&reference.violations).map(|violation| violation.cell);
    if let Some(cell) = cells.next()
        && let Some(other) = cells.find(|&other| other != cell)
    {
        let reason = format!("the reports have markers in the coordinates of cells {} and {}, but a view belongs to one cell", cell.0, other.0);
        return Err(Refusal::invalid(WHAT, reason));
    }
    Ok(())
}

/// The violations of each rule, with their positions in the report.
fn violations_by_rule(report: &DrcReport) -> BTreeMap<&str, Vec<(usize, &Violation)>> {
    let mut rules: BTreeMap<_, Vec<_>> = BTreeMap::new();
    for (index, violation) in report.violations.iter().enumerate() {
        rules.entry(violation.rule_id.as_str()).or_default().push((index, violation));
    }
    rules
}

/// The rules a report checked, and those of them it lists only in part.
fn checked_rules<'a>(report: &'a DrcReport, name: &str) -> Result<(BTreeSet<&'a str>, BTreeSet<&'a str>)> {
    let checked: BTreeSet<_> = report.coverage.checked.iter().map(String::as_str).collect();
    let truncated: BTreeSet<_> = report.truncated.iter().map(String::as_str).collect();
    let mut broken = report.violations.iter().map(|violation| violation.rule_id.as_str()).chain(truncated.iter().copied());
    if let Some(rule) = broken.find(|rule| !checked.contains(rule)) {
        return Err(Refusal::invalid(WHAT, format!("the {name} report has violations of rule {rule:?}, but doesn't list it as checked")));
    }
    if let Some(violation) = report.violations.iter().find(|violation| violation.markers.is_empty()) {
        return Err(Refusal::invalid(WHAT, format!("the {name} report has a violation of rule {:?} without a marker", violation.rule_id)));
    }
    Ok((checked, truncated))
}

/// The violations with only the given markers, without those that have none left.
fn cut_down(report: &DrcReport, keep: &BTreeSet<(usize, usize)>) -> Vec<Violation> {
    let violations = report.violations.iter().enumerate().map(|(index, violation)| {
        let markers = keep.range((index, 0)..=(index, usize::MAX)).filter_map(|&(_, marker)| violation.markers.get(marker).cloned()).collect();
        Violation { rule_id: violation.rule_id.clone(), message: violation.message.clone(), cell: violation.cell, markers }
    });
    violations.filter(|violation| !violation.markers.is_empty()).collect()
}

/// A convex part of a marker.
enum Piece {
    Rect(Rect),
    Triangle([Point; 3]),
}

impl Piece {
    fn bounds(&self) -> Rect {
        match self {
            Self::Rect(rect) => *rect,
            Self::Triangle([a, b, c]) => Rect {
                min: Point { x: a.x.min(b.x).min(c.x), y: a.y.min(b.y).min(c.y) },
                max: Point { x: a.x.max(b.x).max(c.x), y: a.y.max(b.y).max(c.y) },
            },
        }
    }

    /// The corners, counter-clockwise.
    fn corners(&self) -> Vec<Point> {
        match self {
            Self::Rect(Rect { min, max }) => vec![*min, Point { x: max.x, y: min.y }, *max, Point { x: min.x, y: max.y }],
            Self::Triangle(corners) => corners.to_vec(),
        }
    }

    /// Whether the two pieces share a positive area. Two convex shapes don't if a line separates them,
    /// and then the line along an edge of one of them does.
    fn overlaps(&self, other: &Self) -> Result<bool> {
        if let (Self::Rect(a), Self::Rect(b)) = (self, other) {
            return Ok(a.min.x < b.max.x && b.min.x < a.max.x && a.min.y < b.max.y && b.min.y < a.max.y);
        }
        let (a, b) = (self.corners(), other.corners());
        Ok(!has_outside_edge(&a, &b)? && !has_outside_edge(&b, &a)?)
    }
}

/// Whether some edge of a counter-clockwise shape has all the points on its outer side or on its line.
fn has_outside_edge(shape: &[Point], points: &[Point]) -> Result<bool> {
    for (index, &from) in shape.iter().enumerate() {
        let to = shape[(index + 1) % shape.len()];
        let mut outside = true;
        for &point in points {
            outside &= turn(from, to, point)? <= 0;
        }
        if outside {
            return Ok(true);
        }
    }
    Ok(false)
}

/// Twice the signed area of a triangle: positive if its corners go counter-clockwise.
fn turn(a: Point, b: Point, c: Point) -> Result<i128> {
    let [ax, ay, bx, by, cx, cy] = [a.x, a.y, b.x, b.y, c.x, c.y].map(i128::from);
    let (left, right) = ((bx - ax).checked_mul(cy - ay), (by - ay).checked_mul(cx - ax));
    left.zip(right).and_then(|(left, right)| left.checked_sub(right)).ok_or(Refusal::overflow(WHAT))
}

/// The markers of one rule in one report, split into convex pieces. Each piece keeps the index of its
/// violation and of its marker there.
struct Markers(Vec<((usize, usize), Piece)>);

impl Markers {
    fn of(violations: Option<&Vec<(usize, &Violation)>>) -> Result<Self> {
        let mut pieces = Vec::new();
        for &(violation, broken) in violations.into_iter().flatten() {
            for (marker, polygon) in broken.markers.iter().enumerate() {
                pieces.extend(split(polygon)?.into_iter().map(|piece| ((violation, marker), piece)));
            }
        }
        Ok(Self(pieces))
    }

    /// The markers of which no piece shares area with the other markers.
    fn without_match(&self, others: &Self) -> Result<BTreeSet<(usize, usize)>> {
        let index = Index::new(others.0.iter().map(|(_, piece)| piece.bounds()));
        let mut near = Vec::new();
        let mut work = Search::new(WHAT, 1);
        let (mut all, mut matched) = (BTreeSet::new(), BTreeSet::new());
        for (marker, piece) in &self.0 {
            all.insert(*marker);
            if matched.contains(marker) {
                continue;
            }
            work.step(index.near(&piece.bounds(), &mut near))?;
            for &other in &near {
                if piece.overlaps(&others.0[other].1)? {
                    matched.insert(*marker);
                    break;
                }
            }
        }
        Ok(all.difference(&matched).copied().collect())
    }
}

fn split(marker: &Polygon) -> Result<Vec<Piece>> {
    let corners = marker.points.len();
    if corners > MAX_CORNERS {
        return Err(Refusal::unsupported(WHAT, format!("a marker has {corners} corners, more than the limit of {MAX_CORNERS}")));
    }
    if marker.angle_class()? == AngleClass::Manhattan {
        return Ok(decompose_rectangles(marker)?.into_iter().map(Piece::Rect).collect());
    }
    Ok(triangulate(marker)?.into_iter().map(Piece::Triangle).collect())
}
