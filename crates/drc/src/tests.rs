use siliconcraft_database::{ArraySpec, Geometry, LibraryId};
use siliconcraft_geometry::{Point, Transform};
use siliconcraft_pdk::{PdkLock, Qualification, Rule};

use super::*;

const METAL: LayerId = LayerId(11);
const OTHER: LayerId = LayerId(12);

fn rect(x0: Coord, y0: Coord, x1: Coord, y1: Coord) -> Rect {
    Rect { min: Point { x: x0, y: y0 }, max: Point { x: x1, y: y1 } }
}

fn region(rectangles: &[Rect]) -> Result<Region> {
    Region::from_rectangles(rectangles.to_vec())
}

fn area_rule(id: &str, layer: LayerId, area_nm2: i128) -> Rule {
    Rule { id: id.into(), rule: DesignRule::MinArea { layer, area_nm2 } }
}

fn technology(rules: Vec<Rule>) -> Technology {
    Technology {
        name: "synthetic".into(),
        process: "Synthetic process".into(),
        lock: PdkLock { name: "synthetic".into(), version: "1".into(), sha256: "0".repeat(64) },
        qualification: Qualification::Experimental,
        grid: 1,
        layers: Vec::new(),
        vias: Vec::new(),
        rules,
        devices: Vec::new(),
        corners: Vec::new(),
    }
}

fn layout(database: &mut Database, library: LibraryId, name: &str, shapes: &[(LayerId, Rect)]) -> Result<(CellId, ViewId)> {
    let cell = database.create_cell(library, name)?;
    let view = database.add_view(cell, ViewKind::Layout)?;
    for &(layer, rect) in shapes {
        database.insert_shape(view, layer, Geometry::Rect(rect))?;
    }
    Ok((cell, view))
}

#[test]
fn area_limits_are_strict_and_apply_to_each_island() -> Result<()> {
    let square = region(&[rect(0, 0, 10, 10)])?;
    assert!(check_area(&square, 100)?.is_empty(), "an area equal to the limit passes");
    assert_eq!(check_area(&square, 101)?, [square]);

    // Two 50 nm^2 halves pass together when they share an edge, and fail when they only share a point.
    assert!(check_area(&region(&[rect(0, 0, 10, 5), rect(0, 5, 10, 10)])?, 100)?.is_empty());
    let corners = [rect(0, 0, 10, 5), rect(10, 5, 20, 10)];
    assert_eq!(check_area(&region(&corners)?, 100)?, [region(&corners[..1])?, region(&corners[1..])?]);
    Ok(())
}

#[test]
fn holes_do_not_count_towards_the_area() -> Result<()> {
    let ring = region(&[rect(0, 0, 10, 2), rect(0, 8, 10, 10), rect(0, 2, 2, 8), rect(8, 2, 10, 8)])?;
    assert!(check_area(&ring, 64)?.is_empty());
    assert_eq!(check_area(&ring, 65)?, [ring]);
    Ok(())
}

#[test]
fn limits_are_exact_over_the_full_coordinate_range() -> Result<()> {
    let (lo, hi) = (Coord::MIN, Coord::MAX);
    let everything = region(&[rect(lo, lo, hi, hi)])?;
    assert!(matches!(everything.area(), Err(Refusal::Overflow { .. })));
    assert!(check_area(&everything, i128::MAX)?.is_empty(), "an area beyond i128 exceeds every limit");

    let half = region(&[rect(lo, 0, hi, hi)])?;
    let area = half.area()?;
    assert!(check_area(&half, area)?.is_empty());
    assert_eq!(check_area(&half, area + 1)?, [half]);
    for limit in [0, -1] {
        assert!(matches!(check_area(&everything, limit), Err(Refusal::Invalid { .. })));
    }
    Ok(())
}

#[test]
fn a_run_checks_placed_geometry_and_reports_coverage_and_provenance() -> Result<()> {
    let mut db = Database::new()?;
    let library = db.create_library("lib")?;
    let (leaf, _) = layout(&mut db, library, "leaf", &[(METAL, rect(0, 0, 4, 5))])?;
    // The strap joins the first of three placed squares. The other two stay isolated.
    let (top, view) = layout(&mut db, library, "top", &[(METAL, rect(100, 5, 120, 10))])?;
    let array = ArraySpec { columns: 3, rows: 1, column_pitch: Point { x: 30, y: 0 }, row_pitch: Point { x: 0, y: 0 } };
    db.place_array_instance(view, leaf, "row", Transform { offset: Point { x: 100, y: 0 }, ..Transform::default() }, array)?;
    let technology = technology(vec![
        Rule { id: "M1.width".into(), rule: DesignRule::MinWidth { layer: METAL, width: 1 } },
        area_rule("M1.area", METAL, 21),
        Rule { id: "M1.antenna".into(), rule: DesignRule::Unsupported { description: "antenna".into() } },
        area_rule("M1.small", METAL, 20),
    ]);
    let before = db.clone();

    let report = run(&db, view, &technology, Engine::Native)?;
    let violation = |x| -> Result<Violation> {
        Ok(Violation {
            rule_id: "M1.area".into(),
            message: "area 20 nm^2 is below the minimum 21 nm^2".into(),
            cell: top,
            markers: vec![rect(x, 0, x + 4, 5).to_polygon()?],
        })
    };
    assert_eq!(report.violations, [violation(130)?, violation(160)?]);
    assert_eq!(report.status(), Status::Failed);
    assert_eq!(report.coverage.native, ["M1.area", "M1.small"]);
    assert_eq!(report.coverage.unsupported, ["M1.width", "M1.antenna"]);
    assert!(report.coverage.external_only.is_empty());
    assert_eq!(report.engine, Engine::Native);
    assert_eq!(report.provenance.revision, db.revision()?);
    assert_eq!(report.provenance.pdk, technology.lock);
    assert_eq!(report.provenance.tool_version, env!("CARGO_PKG_VERSION"));
    assert_eq!(db, before);
    Ok(())
}

/// A cell in an array can break rules millions of times. The markers of all rules count together.
#[test]
fn a_report_of_more_markers_than_the_limit_is_refused() -> Result<()> {
    let mut db = Database::new()?;
    let library = db.create_library("lib")?;
    // Each step of three squares is one island of three rectangles, on two layers.
    let steps = [rect(0, 0, 2, 1), rect(1, 1, 3, 2), rect(2, 2, 4, 3)];
    let (leaf, _) = layout(&mut db, library, "leaf", &steps.map(|step| (METAL, step)))?;
    let (_, view) = layout(&mut db, library, "top", &[(OTHER, rect(0, 0, 1, 1))])?;
    let array = ArraySpec { columns: 4, rows: 1, column_pitch: Point { x: 30, y: 0 }, row_pitch: Point { x: 0, y: 0 } };
    db.place_array_instance(view, leaf, "row", Transform::default(), array)?;
    let technology = technology(vec![area_rule("M1.area", METAL, 7), area_rule("M2.area", OTHER, 2), area_rule("M1.more", METAL, 8)]);
    // Four islands for each rule on one layer, and one on the other.
    let markers = 4 * 3 + 1 + 4 * 3;
    let report = run_within(markers, &db, view, &technology, Engine::Native)?;
    assert_eq!(report.violations.len(), 4 + 1 + 4);
    assert_eq!(report.violations.iter().map(|violation| violation.markers.len()).sum::<usize>(), markers);
    assert_eq!(run(&db, view, &technology, Engine::Native)?, report);
    let refused = |limit: usize, start: &str, count: usize| {
        let result = run_within(limit, &db, view, &technology, Engine::Native);
        let count = format!("needs {count} markers, more than the limit of {limit}");
        matches!(&result, Err(Refusal::Unsupported { reason, .. }) if reason.starts_with(start) && reason.contains(&count))
    };
    assert!(refused(markers - 1, "rule \"M1.more\" on layer 11", markers));
    assert!(refused(12, "rule \"M2.area\" on layer 12", 13));
    Ok(())
}

#[test]
fn a_run_without_checkable_rules_is_not_a_pass() -> Result<()> {
    let mut db = Database::new()?;
    let library = db.create_library("lib")?;
    let (cell, view) = layout(&mut db, library, "top", &[(METAL, rect(0, 0, 1, 1))])?;
    let width = Rule { id: "M1.width".into(), rule: DesignRule::MinWidth { layer: METAL, width: 5 } };
    let unchecked = technology(vec![width.clone()]);
    assert_eq!(run(&db, view, &unchecked, Engine::Native)?.status(), Status::NotVerified);
    assert_eq!(run(&db, view, &technology(Vec::new()), Engine::Native)?.status(), Status::NotVerified);
    let checked = technology(vec![width, area_rule("M1.area", METAL, 1)]);
    assert_eq!(run(&db, view, &checked, Engine::Native)?.status(), Status::PassedCoveredRules);

    assert!(matches!(run(&db, view, &checked, Engine::KLayout), Err(Refusal::Unsupported { .. })));
    let schematic = db.add_view(cell, ViewKind::Schematic)?;
    assert!(matches!(run(&db, schematic, &unchecked, Engine::Native), Err(Refusal::Invalid { .. })));
    Ok(())
}

#[test]
fn a_native_run_does_not_vouch_for_externally_covered_rules() -> Result<()> {
    let mut db = Database::new()?;
    let library = db.create_library("lib")?;
    let (_, view) = layout(&mut db, library, "top", &[])?;
    let mut report = run(&db, view, &technology(Vec::new()), Engine::Native)?;
    report.coverage.external_only.push("M1.width".into());
    assert_eq!(report.status(), Status::NotVerified);
    report.engine = Engine::KLayout;
    assert_eq!(report.status(), Status::PassedCoveredRules);
    Ok(())
}

#[test]
fn huge_or_out_of_range_placements_are_refused_with_the_rule() -> Result<()> {
    let technology = technology(vec![area_rule("M1.area", METAL, 1)]);
    let far = Transform { offset: Point { x: Coord::MAX - 1, y: 0 }, ..Transform::default() };
    let pitch = ArraySpec { columns: u32::MAX, rows: u32::MAX, column_pitch: Point { x: 3, y: 0 }, row_pitch: Point { x: 0, y: 3 } };
    for (transform, array, reason) in [(Transform::default(), Some(pitch), "outline corners"), (far, None, "overflow")] {
        let mut db = Database::new()?;
        let library = db.create_library("lib")?;
        let (leaf, _) = layout(&mut db, library, "leaf", &[(METAL, rect(0, 0, 2, 2))])?;
        let (_, view) = layout(&mut db, library, "top", &[])?;
        match array {
            Some(array) => db.place_array_instance(view, leaf, "leaf", transform, array)?,
            None => db.place_instance(view, leaf, "leaf", transform)?,
        };
        let refused = run(&db, view, &technology, Engine::Native);
        let explained = |text: &str| ["M1.area", "layer 11", reason].iter().all(|part| text.contains(part));
        assert!(matches!(&refused, Err(Refusal::Unsupported { reason, .. }) if explained(reason)), "{refused:?}");
    }
    Ok(())
}

#[test]
fn shapes_without_area_are_not_islands() -> Result<()> {
    let mut db = Database::new()?;
    let library = db.create_library("lib")?;
    let (_, view) = layout(&mut db, library, "top", &[(METAL, rect(0, 0, 0, 500)), (METAL, rect(10, 0, 20, 10))])?;
    db.insert_shape(view, METAL, Geometry::Label { at: Point { x: 0, y: 0 }, text: "net".into() })?;
    let report = run(&db, view, &technology(vec![area_rule("M1.area", METAL, 100)]), Engine::Native)?;
    assert_eq!(report.status(), Status::PassedCoveredRules);
    Ok(())
}

#[test]
fn unsupported_geometry_refuses_only_when_its_layer_is_checked() -> Result<()> {
    let mut db = Database::new()?;
    let library = db.create_library("lib")?;
    let (_, view) = layout(&mut db, library, "top", &[(METAL, rect(0, 0, 10, 10))])?;
    let diagonal = Polygon { points: vec![Point { x: 0, y: 0 }, Point { x: 50, y: 0 }, Point { x: 50, y: 50 }] };
    db.insert_shape(view, OTHER, Geometry::Polygon(diagonal))?;

    let metal_only = technology(vec![area_rule("M1.area", METAL, 1)]);
    assert_eq!(run(&db, view, &metal_only, Engine::Native)?.status(), Status::PassedCoveredRules);
    let both = technology(vec![area_rule("M1.area", METAL, 1), area_rule("M2.area", OTHER, 1)]);
    let refused = run(&db, view, &both, Engine::Native);
    assert!(matches!(&refused, Err(Refusal::Unsupported { reason, .. }) if reason.contains("M2.area") && reason.contains("layer 12")), "{refused:?}");
    Ok(())
}
