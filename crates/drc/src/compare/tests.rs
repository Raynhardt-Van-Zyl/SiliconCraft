use siliconcraft_database::{CellId, Provenance, Revision, ViewId};
use siliconcraft_geometry::Coord;
use siliconcraft_pdk::PdkLock;

use super::*;
use crate::test_cells::rect;
use crate::{Engine, RuleCoverage};

fn polygon(points: &[(Coord, Coord)]) -> Polygon {
    Polygon { points: points.iter().map(|&(x, y)| Point { x, y }).collect() }
}

fn bar(x0: Coord, y0: Coord, x1: Coord, y1: Coord) -> Polygon {
    polygon(&[(x0, y0), (x1, y0), (x1, y1), (x0, y1)])
}

fn violation(rule: &str, markers: Vec<Polygon>) -> Violation {
    Violation { rule_id: rule.into(), message: format!("{rule} is broken"), cell: CellId(3), markers }
}

fn report(engine: Engine, checked: &[&str], violations: Vec<Violation>) -> DrcReport {
    DrcReport {
        engine,
        view: ViewId(4),
        violations,
        truncated: Vec::new(),
        coverage: RuleCoverage { checked: checked.iter().map(|&rule| rule.into()).collect(), ..RuleCoverage::default() },
        provenance: Provenance {
            revision: Revision(7),
            pdk: PdkLock { name: "example".into(), version: "1".into(), sha256: "ab".repeat(32) },
            tool: format!("{engine:?}"),
            tool_version: "1".into(),
        },
    }
}

fn native(violations: Vec<Violation>) -> DrcReport {
    report(Engine::Native, &["width", "space"], violations)
}

fn reference(violations: Vec<Violation>) -> DrcReport {
    report(Engine::KLayout, &["space", "width"], violations)
}

#[test]
fn equal_reports_agree_even_if_places_and_messages_are_split_differently() -> Result<()> {
    let ours = native(vec![violation("space", vec![bar(0, 0, 5, 5), bar(10, 0, 15, 5)])]);
    assert!(compare(&ours, &ours)?.agrees());
    let mut theirs = reference(vec![violation("space", vec![bar(12, 1, 90, 2)]), violation("space", vec![bar(0, 0, 1, 1)])]);
    theirs.provenance.pdk.sha256 = "AB".repeat(32);
    let same = compare(&ours, &theirs)?;
    assert!(same.agrees(), "{same:?}");
    assert_eq!(same, Comparison { compared: vec!["width".into(), "space".into()], ..Comparison::default() });
    assert!(compare(&native(Vec::new()), &reference(Vec::new()))?.agrees());
    Ok(())
}

#[test]
fn a_marker_missing_from_a_larger_place_is_a_difference_on_the_right_side() -> Result<()> {
    let ours = native(vec![violation("space", vec![bar(0, 0, 5, 5), bar(5, 0, 9, 5)]), violation("width", vec![bar(50, 0, 60, 5)])]);
    let theirs = reference(vec![violation("space", vec![bar(0, 0, 5, 5)]), violation("width", vec![bar(50, 0, 60, 5), bar(70, 0, 71, 5)])]);
    let found = compare(&ours, &theirs)?;
    assert_eq!(found.only_native, [violation("space", vec![bar(5, 0, 9, 5)])]);
    assert_eq!(found.only_reference, [violation("width", vec![bar(70, 0, 71, 5)])]);
    assert!(!found.agrees());
    // The same place under another rule is no match.
    let other = compare(&native(vec![violation("width", vec![bar(0, 0, 5, 5)])]), &reference(vec![violation("space", vec![bar(0, 0, 5, 5)])]))?;
    assert_eq!((other.only_native.len(), other.only_reference.len()), (1, 1));
    Ok(())
}

#[test]
fn markers_that_only_touch_do_not_match() -> Result<()> {
    let ours = native(vec![violation("space", vec![bar(0, 0, 5, 5)])]);
    for touching in [
        bar(5, 0, 9, 5),
        bar(5, 5, 9, 9),
        polygon(&[(5, 0), (9, 0), (5, 9)]),
        polygon(&[(5, 5), (9, 1), (9, 9)]),
        polygon(&[(0, 10), (10, 0), (10, 10)]),
    ] {
        let found = compare(&ours, &reference(vec![violation("space", vec![touching.clone()])]))?;
        assert_eq!((found.only_native.len(), found.only_reference.len()), (1, 1), "{touching:?}");
    }
    Ok(())
}

#[test]
fn sloped_markers_are_compared_exactly_and_not_by_their_bounds() -> Result<()> {
    let triangle = polygon(&[(0, 0), (100, 0), (0, 100)]);
    let theirs = reference(vec![violation("space", vec![triangle.clone()])]);
    let matches = |marker: Polygon| -> Result<bool> { Ok(compare(&native(vec![violation("space", vec![marker])]), &theirs)?.agrees()) };
    assert!(matches(bar(10, 10, 20, 20))?);
    // The corner (50, 50) is on the sloped edge. One nanometre further in, the shapes overlap.
    assert!(!matches(bar(50, 50, 99, 99))?, "inside the bounds, outside the triangle");
    assert!(matches(bar(49, 50, 99, 99))?);
    assert!(matches(triangle)?);
    // A concave marker around a square that it doesn't cover, wound clockwise.
    let mut hook = polygon(&[(0, 0), (90, 1), (90, 90), (80, 90), (80, 10), (10, 10), (10, 90), (0, 90)]);
    hook.points.reverse();
    let around = reference(vec![violation("space", vec![hook])]);
    assert!(!compare(&native(vec![violation("space", vec![bar(10, 10, 80, 90)])]), &around)?.agrees());
    assert!(compare(&native(vec![violation("space", vec![bar(10, 9, 80, 90)])]), &around)?.agrees());
    Ok(())
}

#[test]
fn a_rule_that_one_side_covers_is_a_difference_in_coverage_only() -> Result<()> {
    let ours = report(Engine::Native, &["a", "width", "b"], vec![violation("a", vec![bar(0, 0, 1, 1)])]);
    let theirs = report(Engine::KLayout, &["c", "width"], vec![violation("c", vec![bar(0, 0, 1, 1)])]);
    let found = compare(&ours, &theirs)?;
    let expected = Comparison {
        compared: vec!["width".into()],
        checked_only_by_native: vec!["a".into(), "b".into()],
        checked_only_by_reference: vec!["c".into()],
        ..Comparison::default()
    };
    assert_eq!(found, expected);
    assert!(found.agrees());
    let nothing = compare(&ours, &report(Engine::KLayout, &["c"], Vec::new()))?;
    assert!(nothing.compared.is_empty() && !nothing.agrees());
    Ok(())
}

#[test]
fn a_truncated_rule_only_reports_what_the_complete_side_lacks() -> Result<()> {
    let mut ours = native(vec![violation("space", vec![bar(0, 0, 5, 5)])]);
    let theirs = reference(vec![violation("space", vec![bar(20, 0, 25, 5)])]);
    ours.truncated.push("space".into());
    let found = compare(&ours, &theirs)?;
    assert_eq!(found.incomplete, ["space"]);
    assert_eq!(found.only_native, ours.violations);
    assert!(found.only_reference.is_empty() && !found.agrees());
    let other = compare(&theirs, &ours)?;
    assert!(other.only_native.is_empty());
    assert_eq!(other.only_reference, ours.violations);
    // Complete matches still don't make an incomplete list agree.
    let mut same = theirs.clone();
    same.truncated.push("space".into());
    assert!(!compare(&theirs, &same)?.agrees());
    Ok(())
}

/// One report lists its rules in turns, so the violations of one rule are not next to each other.
#[test]
fn violations_of_a_rule_are_found_wherever_they_are_listed() -> Result<()> {
    let at = |rule: &str, x: Coord| violation(rule, vec![bar(x, 0, x + 1, 1)]);
    let ours = native(vec![at("space", 0), at("width", 10), at("space", 20), at("width", 30), at("space", 40)]);
    let theirs = reference(vec![at("width", 10), at("width", 50), at("space", 40), at("space", 0)]);
    let found = compare(&ours, &theirs)?;
    assert_eq!(found.only_native, [at("space", 20), at("width", 30)]);
    assert_eq!(found.only_reference, [at("width", 50)]);
    Ok(())
}

#[test]
fn markers_in_the_coordinates_of_different_cells_are_refused() {
    // The same numbers, but in a cell that may be placed anywhere.
    let ours = native(vec![violation("space", vec![bar(0, 0, 5, 5)]), violation("space", vec![bar(9, 0, 12, 5)])]);
    let mut theirs = reference(ours.violations.clone());
    theirs.violations[1].cell = CellId(8);
    for refused in [compare(&ours, &theirs), compare(&theirs, &ours), compare(&native(Vec::new()), &theirs)] {
        let explained = |reason: &str| reason.contains("cells 3 and 8");
        assert!(matches!(&refused, Err(Refusal::Invalid { what: WHAT, reason }) if explained(reason)), "{refused:?}");
    }
}

#[test]
fn reports_about_different_designs_are_a_conflict() {
    let ours = native(Vec::new());
    let changes: [fn(&mut DrcReport); 5] = [
        |report| report.view = ViewId(5),
        |report| report.provenance.revision = Revision(8),
        |report| report.provenance.pdk.name = "Example".into(),
        |report| report.provenance.pdk.version = "2".into(),
        |report| report.provenance.pdk.sha256 = "ac".repeat(32),
    ];
    for change in changes {
        let mut theirs = reference(Vec::new());
        change(&mut theirs);
        let refused = compare(&ours, &theirs);
        assert!(matches!(refused, Err(Refusal::Conflict { what: WHAT, .. })), "{refused:?}");
    }
}

#[test]
fn malformed_reports_are_refused() {
    let refused = |theirs: DrcReport, part: &str| {
        let refused = compare(&native(Vec::new()), &theirs);
        let reason = match &refused {
            Err(Refusal::Invalid { reason, .. } | Refusal::Unsupported { reason, .. }) => reason.clone(),
            other => panic!("{other:?}"),
        };
        assert!(reason.contains(part), "{reason}");
    };
    refused(reference(vec![violation("other", vec![bar(0, 0, 1, 1)])]), "other");
    refused(reference(vec![violation("space", Vec::new())]), "without a marker");
    refused(reference(vec![violation("space", vec![bar(0, 0, 0, 5)])]), "nonzero area");
    refused(reference(vec![violation("space", vec![polygon(&[(0, 0), (5, 5), (9, 9)])])]), "space");
    refused(reference(vec![violation("space", vec![Polygon::default()])]), "space");
    let refused_native = compare(&native(vec![violation("other", vec![bar(0, 0, 1, 1)])]), &reference(Vec::new()));
    assert!(matches!(&refused_native, Err(Refusal::Invalid { reason, .. }) if reason.contains("native report")), "{refused_native:?}");
    let mut truncated = reference(Vec::new());
    truncated.truncated.push("other".into());
    refused(truncated, "other");
    // A saw with more corners than one marker may have.
    let mut saw: Vec<_> = (0..4100).map(|i| (i, 10 + i % 2)).collect();
    saw.extend([(4100, 0), (0, 0)]);
    refused(reference(vec![violation("space", vec![polygon(&saw)])]), "4102 corners");
}

#[test]
fn rectangles_match_over_the_full_coordinate_range() -> Result<()> {
    let everything = rect(Coord::MIN, Coord::MIN, Coord::MAX, Coord::MAX).to_polygon()?;
    let ours = native(vec![violation("space", vec![everything.clone()])]);
    assert!(compare(&ours, &reference(vec![violation("space", vec![bar(0, 0, 1, 1)])]))?.agrees());
    // The products of a sloped comparison don't fit at this size.
    let refused = compare(&ours, &reference(vec![violation("space", vec![polygon(&[(0, 0), (9, 0), (0, 9)])])]));
    assert!(matches!(&refused, Err(Refusal::Unsupported { reason, .. }) if reason.contains("overflow")), "{refused:?}");
    Ok(())
}
