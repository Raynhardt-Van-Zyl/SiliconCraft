use siliconcraft_database::{ArraySpec, Geometry, LibraryId};
use siliconcraft_geometry::{Point, Transform};
use siliconcraft_pdk::{PdkLock, Permission, Qualification, Rule};

use super::*;

mod scale;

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

fn density_rule(id: &str) -> Rule {
    Rule { id: id.into(), rule: DesignRule::Density { layer: METAL, min_percent: 20, max_percent: 80, window: 100 } }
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
        parasitics: None,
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
    assert_eq!(report.coverage.checked, ["M1.width", "M1.area", "M1.small"]);
    assert_eq!(report.coverage.unsupported, [UnsupportedRule { rule_id: "M1.antenna".into(), reason: "antenna".into() }]);
    assert!(report.truncated.is_empty());
    assert_eq!((report.engine, report.view), (Engine::Native, view));
    assert_eq!(report.provenance.revision, db.revision()?);
    assert_eq!(report.provenance.pdk, technology.lock);
    assert_eq!(report.provenance.tool_version, env!("CARGO_PKG_VERSION"));
    assert_eq!(db, before);
    Ok(())
}

#[test]
fn a_run_without_checkable_rules_is_not_a_pass() -> Result<()> {
    let mut db = Database::new()?;
    let library = db.create_library("lib")?;
    let (cell, view) = layout(&mut db, library, "top", &[(METAL, rect(0, 0, 1, 1))])?;
    let density = density_rule("M1.density");
    let unchecked = technology(vec![density.clone()]);
    assert_eq!(run(&db, view, &unchecked, Engine::Native)?.status(), Status::NotVerified);
    assert_eq!(run(&db, view, &technology(Vec::new()), Engine::Native)?.status(), Status::NotVerified);
    let checked = technology(vec![density, area_rule("M1.area", METAL, 1)]);
    assert_eq!(run(&db, view, &checked, Engine::Native)?.status(), Status::PassedCoveredRules);

    assert!(matches!(run(&db, view, &checked, Engine::KLayout), Err(Refusal::Unsupported { .. })));
    let schematic = db.add_view(cell, ViewKind::Schematic)?;
    assert!(matches!(run(&db, schematic, &unchecked, Engine::Native), Err(Refusal::Invalid { .. })));
    Ok(())
}

#[test]
fn the_status_follows_the_checked_rules_of_any_engine() -> Result<()> {
    let mut db = Database::new()?;
    let library = db.create_library("lib")?;
    let (_, view) = layout(&mut db, library, "top", &[])?;
    let mut report = run(&db, view, &technology(vec![density_rule("M1.density")]), Engine::Native)?;
    assert_eq!(report.status(), Status::NotVerified);
    report.engine = Engine::KLayout;
    report.coverage.checked.push("M1.density".into());
    assert_eq!(report.status(), Status::PassedCoveredRules);
    report.truncated.push("M1.density".into());
    assert_eq!(report.status(), Status::Failed, "a truncated rule is a broken rule even without a listed violation");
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

fn rule(id: &str, rule: DesignRule) -> Rule {
    Rule { id: id.into(), rule }
}

/// A spacing rule from [`METAL`].
fn spacing(other: Option<LayerId>, overlap: Permission, spacing: Coord) -> DesignRule {
    DesignRule::MinSpacing { layer: METAL, other, overlap, spacing }
}

/// An enclosure rule in [`METAL`].
fn enclosure(inner: LayerId, inner_beside_outer: Permission, enclosure: Coord) -> DesignRule {
    DesignRule::MinEnclosure { inner, outer: METAL, inner_beside_outer, enclosure }
}

/// One rule of every kind, and the two kinds that make no sense on a single layer.
fn every_kind() -> Vec<Rule> {
    vec![
        rule("width", DesignRule::MinWidth { layer: METAL, width: 5 }),
        rule("space", spacing(None, Permission::Forbidden, 5)),
        // With a single layer there is nothing to allow.
        rule("space.same", spacing(Some(METAL), Permission::Allowed, 4)),
        rule("space.other", spacing(Some(OTHER), Permission::Forbidden, 3)),
        rule("space.crossing", spacing(Some(OTHER), Permission::Allowed, 3)),
        rule("enclose", enclosure(OTHER, Permission::Forbidden, 2)),
        rule("enclose.met", enclosure(OTHER, Permission::Allowed, 2)),
        rule("enclose.same", enclosure(METAL, Permission::Allowed, 2)),
        rule("extend", DesignRule::MinExtension { layer: OTHER, over: METAL, extension: 6 }),
        rule("extend.same", DesignRule::MinExtension { layer: METAL, over: METAL, extension: 6 }),
        area_rule("area", METAL, 30),
        density_rule("density"),
        rule("antenna", DesignRule::Unsupported { description: "needs the nets".into() }),
    ]
}

#[test]
fn the_coverage_names_every_rule_once_and_is_the_coverage_of_a_run() -> Result<()> {
    let technology = technology(every_kind());
    let covered = coverage(&technology);
    let checked = ["width", "space", "space.same", "space.other", "space.crossing", "enclose", "enclose.met", "extend", "area"];
    assert_eq!(covered.checked, checked);
    // What a checked rule allows is named, because a pass says nothing about it.
    let exempt: Vec<_> = covered.exempt.iter().map(|exemption| (exemption.rule_id.as_str(), exemption.what.as_str())).collect();
    let expected = [
        ("space.crossing", "area that layers 11 and 12 share is not judged"),
        ("enclose.met", "a shape of layer 12 that shares no area with layer 11 is not judged"),
    ];
    assert_eq!(exempt, expected);
    let unsupported: Vec<_> = covered.unsupported.iter().map(|rule| rule.rule_id.as_str()).collect();
    assert_eq!(unsupported, ["enclose.same", "extend.same", "density", "antenna"]);
    let reasons = ["can't enclose itself", "can't extend past itself", "neither the step between windows nor the chip area", "needs the nets"];
    assert!(covered.unsupported.iter().zip(reasons).all(|(rule, reason)| rule.reason.contains(reason)), "{covered:?}");

    let mut db = Database::new()?;
    let library = db.create_library("lib")?;
    let (_, view) = layout(&mut db, library, "top", &[])?;
    let report = run(&db, view, &technology, Engine::Native)?;
    assert_eq!(report.coverage, covered);
    assert_eq!(report.status(), Status::PassedCoveredRules);
    Ok(())
}

#[test]
fn every_kind_of_rule_is_checked_through_the_placed_hierarchy() -> Result<()> {
    let mut db = Database::new()?;
    let library = db.create_library("lib")?;
    // A 10 x 10 plate with a 4 x 6 one 3 nm to the right, and a bar of the other layer that sticks out of the
    // plate at the bottom only and ends 1 nm below its top.
    let shapes = [(METAL, rect(0, 0, 10, 10)), (METAL, rect(13, 0, 17, 6)), (OTHER, rect(4, -5, 8, 9))];
    let (leaf, _) = layout(&mut db, library, "leaf", &shapes)?;
    let (top, view) = layout(&mut db, library, "top", &[])?;
    let transform = Transform { mirror_x: true, rotation: siliconcraft_geometry::Rotation::R90, offset: Point { x: 1000, y: 500 } };
    let array = ArraySpec { columns: 2, rows: 1, column_pitch: Point { x: 100, y: 0 }, row_pitch: Point { x: 0, y: 0 } };
    db.place_array_instance(view, leaf, "pair", transform, array)?;

    let report = run(&db, view, &technology(every_kind()), Engine::Native)?;
    assert_eq!(report.status(), Status::Failed);
    assert!(report.truncated.is_empty() && report.violations.iter().all(|violation| violation.cell == top));
    let count =
        |id: &str, message: &str| report.violations.iter().filter(|violation| violation.rule_id == id && violation.message == message).count();
    // Each array element breaks each rule in the same places. The rotation exchanges x and y.
    assert_eq!(count("width", "width 4 nm is below the minimum 5 nm"), 2);
    assert_eq!(count("space", "spacing 3 nm is below the minimum 5 nm"), 2);
    assert_eq!(count("space.same", "spacing 3 nm is below the minimum 4 nm"), 2);
    assert_eq!(count("space.other", "layers 11 and 12 overlap, which this rule forbids; they must be 3 nm apart"), 2);
    assert_eq!(count("enclose", "layer 12 is not covered by layer 11, which must enclose it by 2 nm"), 2);
    assert_eq!(count("enclose", "enclosure 1 nm is below the minimum 2 nm"), 2);
    let partly = "layer 12 is only partly covered by layer 11, which must enclose it by 2 nm where the two meet";
    assert_eq!((count("enclose.met", partly), count("enclose.met", "enclosure 1 nm is below the minimum 2 nm")), (2, 2));
    assert!(!report.violations.iter().any(|violation| violation.rule_id == "space.crossing"), "the bar crosses the plate");
    assert_eq!(count("extend", "extension 5 nm is below the minimum 6 nm"), 2);
    assert_eq!(count("extend", "layer 12 ends or turns back on layer 11 instead of crossing it"), 2);
    assert_eq!(count("area", "area 24 nm^2 is below the minimum 30 nm^2"), 2);
    let order: Vec<_> = report.violations.iter().map(|violation| violation.rule_id.as_str()).collect();
    let mut sorted = order.clone();
    sorted.sort_by_key(|id| report.coverage.checked.iter().position(|rule| rule == id));
    assert_eq!(order, sorted, "violations follow the declared order of the rules");

    // Where exactly: the plate's overlap with the bar, (4, 0) to (8, 9) in the leaf.
    let overlap = report.violations.iter().find(|violation| violation.rule_id == "space.other");
    let corners = [Point { x: 4, y: 0 }, Point { x: 8, y: 9 }].map(|corner| transform.apply(corner));
    let [a, b] = corners;
    assert_eq!(overlap.map(|violation| violation.markers.clone()), Some(vec![Rect::from_corners(a?, b?).to_polygon()?]));
    Ok(())
}

/// The same layout and the same limits, with and without the permission.
#[test]
fn a_rule_passes_an_overlap_or_a_shape_beside_only_if_it_says_so() -> Result<()> {
    let mut db = Database::new()?;
    let library = db.create_library("lib")?;
    let cut = LayerId(13);
    let shapes = [(METAL, rect(0, 0, 100, 60)), (OTHER, rect(40, -20, 50, 75)), (cut, rect(10, 10, 20, 20)), (cut, rect(42, 65, 48, 71))];
    let (_, view) = layout(&mut db, library, "gate", &shapes)?;
    let deck =
        |permission, limit| technology(vec![rule("space", spacing(Some(OTHER), permission, limit)), rule("enclose", enclosure(cut, permission, 10))]);
    let messages = |db: &Database, deck: &Technology| -> Result<Vec<String>> {
        let report = run(db, view, deck, Engine::Native)?;
        assert_eq!(report.coverage, coverage(deck));
        assert_eq!(report.status(), if report.violations.is_empty() { Status::PassedCoveredRules } else { Status::Failed });
        Ok(report.violations.into_iter().map(|violation| format!("{}: {}", violation.rule_id, violation.message)).collect())
    };
    let silent = [
        "space: layers 11 and 12 overlap, which this rule forbids; they must be 0 nm apart",
        "enclose: layer 13 is not covered by layer 11, which must enclose it by 10 nm",
    ];
    assert_eq!(messages(&db, &deck(Permission::Forbidden, 0))?, silent);
    assert_eq!(messages(&db, &deck(Permission::Allowed, 15))?, [""; 0]);
    assert_eq!(coverage(&deck(Permission::Forbidden, 0)).exempt, []);

    // A bend 5 nm above the plate. The run says how close the two are, and the cut on the plate still counts.
    db.insert_shape(view, OTHER, Geometry::Rect(rect(50, 65, 90, 75)))?;
    db.insert_shape(view, cut, Geometry::Rect(rect(60, 45, 70, 55)))?;
    assert_eq!(
        messages(&db, &deck(Permission::Allowed, 15))?,
        ["space: spacing 5 nm is below the minimum 15 nm", "enclose: enclosure 5 nm is below the minimum 10 nm"]
    );
    Ok(())
}

/// [`check_rule`] gives what a run lists, without a database.
#[test]
fn one_rule_can_be_checked_on_its_own() -> Result<()> {
    let regions = BTreeMap::from([(METAL, region(&[rect(0, 0, 10, 10), rect(13, 0, 17, 6)])?), (OTHER, region(&[rect(4, -5, 8, 9)])?)]);
    let mut db = Database::new()?;
    let library = db.create_library("lib")?;
    let shapes: Vec<_> = regions.iter().flat_map(|(&layer, region)| region.rectangles().iter().map(move |&shape| (layer, shape))).collect();
    let (_, view) = layout(&mut db, library, "top", &shapes)?;
    let report = run(&db, view, &technology(every_kind()), Engine::Native)?;
    let mut checked = Vec::new();
    for Rule { id, rule } in every_kind() {
        let outcome = check_rule(&rule, |layer| Ok(Rc::new(regions.get(&layer).cloned().unwrap_or_default())))?;
        let listed = report.violations.iter().filter(|violation| violation.rule_id == id);
        match outcome {
            RuleCheck::Checked { breaches, truncated } => {
                assert!(!truncated);
                let polygons = |breach: &Breach| breach.markers.iter().map(Rect::to_polygon).collect::<Result<Vec<_>>>();
                let found = breaches.iter().map(|breach| Ok((breach.message.clone(), polygons(breach)?))).collect::<Result<Vec<_>>>()?;
                assert_eq!(found, listed.map(|violation| (violation.message.clone(), violation.markers.clone())).collect::<Vec<_>>());
                checked.push(id);
            }
            RuleCheck::NotChecked { reason } => {
                assert!(report.coverage.unsupported.contains(&UnsupportedRule { rule_id: id, reason }));
            }
        }
    }
    assert_eq!(checked, report.coverage.checked);

    // An outer layer without shapes encloses nothing. That is no reason to pass.
    let alone = |rule: &DesignRule| check_rule(rule, |layer| Ok(Rc::new(if layer == OTHER { regions[&OTHER].clone() } else { Region::default() })));
    let message = "layer 12 is not covered by layer 11, which must enclose it by 2 nm".to_owned();
    let breaches = vec![Breach { message, markers: vec![rect(4, -5, 8, 9)] }];
    assert_eq!(alone(&enclosure(OTHER, Permission::Forbidden, 2))?, RuleCheck::Checked { breaches, truncated: false });
    assert_eq!(alone(&enclosure(OTHER, Permission::Allowed, 2))?, RuleCheck::Checked { breaches: Vec::new(), truncated: false });
    // A refusal of the layer or of the check comes back as it is.
    let refused = check_rule(&spacing(None, Permission::Forbidden, 2), |_| Err(Refusal::overflow("test")));
    assert_eq!(refused, Err(Refusal::overflow("test")));
    assert!(matches!(alone(&spacing(None, Permission::Forbidden, -2)), Err(Refusal::Invalid { what: "drc::check_spacing", .. })));
    Ok(())
}

#[test]
fn one_rule_on_its_own_says_when_its_list_is_not_complete() -> Result<()> {
    let dots = |count: usize| region(&(0..count as Coord).map(|i| rect(2 * i, 0, 2 * i + 1, 1)).collect::<Vec<_>>()).map(Rc::new);
    for (count, more) in [(MAX_MARKERS, false), (MAX_MARKERS + 1, true)] {
        let dots = dots(count)?;
        for declared in [DesignRule::MinWidth { layer: METAL, width: 2 }, DesignRule::MinArea { layer: METAL, area_nm2: 2 }] {
            let RuleCheck::Checked { breaches, truncated } = check_rule(&declared, |_| Ok(Rc::clone(&dots)))? else { panic!("{declared:?}") };
            assert_eq!((breaches.len(), truncated), (MAX_MARKERS, more), "{declared:?}");
        }
    }
    Ok(())
}

#[test]
fn rules_with_a_permission_list_a_limited_number_of_markers_too() -> Result<()> {
    let mut db = Database::new()?;
    let library = db.create_library("lib")?;
    // Each element has a gap of 1 nm between the layers and a cut that hangs over the edge.
    let shapes = [(METAL, rect(0, 0, 2, 2)), (OTHER, rect(3, 0, 5, 2)), (LayerId(13), rect(1, 0, 3, 2))];
    let (leaf, _) = layout(&mut db, library, "leaf", &shapes)?;
    let (_, view) = layout(&mut db, library, "top", &[])?;
    let array = ArraySpec { columns: 137, rows: 73, column_pitch: Point { x: 20, y: 0 }, row_pitch: Point { x: 0, y: 20 } };
    db.place_array_instance(view, leaf, "pairs", Transform::default(), array)?;
    let deck = technology(vec![
        rule("space", spacing(Some(OTHER), Permission::Allowed, 2)),
        rule("enclose", enclosure(LayerId(13), Permission::Allowed, 0)),
    ]);
    let report = run(&db, view, &deck, Engine::Native)?;
    assert_eq!(report.truncated, ["space", "enclose"]);
    assert_eq!(report.violations.len(), 2 * MAX_MARKERS);
    Ok(())
}

#[test]
fn messages_give_both_extents_of_a_diagonal_distance() -> Result<()> {
    let mut db = Database::new()?;
    let library = db.create_library("lib")?;
    let (_, view) = layout(&mut db, library, "top", &[(METAL, rect(0, 0, 10, 10)), (METAL, rect(13, 14, 20, 20))])?;
    let space = |limit| technology(vec![rule("space", spacing(None, Permission::Forbidden, limit))]);
    assert!(run(&db, view, &space(5), Engine::Native)?.violations.is_empty());
    let report = run(&db, view, &space(6), Engine::Native)?;
    let messages: Vec<_> = report.violations.iter().map(|violation| violation.message.as_str()).collect();
    assert_eq!(messages, ["spacing between corners 3 nm apart in x and 4 nm in y is below the minimum 6 nm"]);
    Ok(())
}

#[test]
fn a_refused_check_names_its_rule_and_layers() -> Result<()> {
    let mut db = Database::new()?;
    let library = db.create_library("lib")?;
    let (_, view) = layout(&mut db, library, "top", &[(METAL, rect(0, 0, 10, 10))])?;
    let diagonal = Polygon { points: vec![Point { x: 0, y: 0 }, Point { x: 50, y: 0 }, Point { x: 50, y: 50 }] };
    db.insert_shape(view, OTHER, Geometry::Polygon(diagonal))?;
    let refused = |limit, inner| {
        let deck = technology(vec![rule("V1.enc", enclosure(inner, Permission::Forbidden, limit))]);
        run(&db, view, &deck, Engine::Native).unwrap_err().to_string()
    };
    // The layer that can't be read, or both layers when the check itself refuses.
    let sloped = refused(2, OTHER);
    assert!(sloped.contains("\"V1.enc\" on layer 12:"), "{sloped}");
    let negative = refused(-1, LayerId(13));
    assert!(negative.contains("\"V1.enc\" on layers 13 and 11:"), "{negative}");
    Ok(())
}

#[test]
fn a_run_limits_its_markers_but_shows_every_broken_rule() -> Result<()> {
    let mut db = Database::new()?;
    let library = db.create_library("lib")?;
    let (leaf, _) = layout(&mut db, library, "leaf", &[(METAL, rect(0, 0, 1, 1))])?;
    let (_, view) = layout(&mut db, library, "top", &[])?;
    let array = ArraySpec { columns: 137, rows: 73, column_pitch: Point { x: 9, y: 0 }, row_pitch: Point { x: 0, y: 9 } };
    db.place_array_instance(view, leaf, "dots", Transform::default(), array)?;
    // 10,001 undersized islands break each rule.
    let ids: Vec<_> = (0..28).map(|index| format!("area.{index}")).collect();
    let deck = technology(ids.iter().map(|id| area_rule(id, METAL, 2)).collect());
    let report = run(&db, view, &deck, Engine::Native)?;
    assert_eq!(report.truncated, ids);
    let listed = |id: &str| report.violations.iter().filter(|violation| violation.rule_id == id).count();
    let left = MAX_RUN_MARKERS - 26 * MAX_MARKERS;
    assert_eq!([listed("area.0"), listed("area.25"), listed("area.26"), listed("area.27")], [MAX_MARKERS, MAX_MARKERS, left, 1]);

    let single = technology(vec![area_rule("area", METAL, 2)]);
    let first = run(&db, view, &single, Engine::Native)?;
    assert_eq!((first.violations.len(), first.status()), (MAX_MARKERS, Status::Failed));
    assert_eq!(run(&db, view, &single, Engine::Native)?, first);
    Ok(())
}

/// Every violation repeats the ID of its rule, so a long one would multiply by the number of violations.
#[test]
fn a_rule_with_an_oversized_id_is_named_but_not_checked() -> Result<()> {
    let mut db = Database::new()?;
    let library = db.create_library("lib")?;
    let (_, view) = layout(&mut db, library, "top", &[(METAL, rect(0, 0, 1, 1))])?;
    let (longest, oversized) = ("i".repeat(256), "i".repeat(257));
    let deck = technology(vec![area_rule(&oversized, METAL, 2), area_rule(&longest, METAL, 2)]);
    let report = run(&db, view, &deck, Engine::Native)?;
    assert_eq!(report.coverage, coverage(&deck));
    assert_eq!(report.coverage.checked, std::slice::from_ref(&longest));
    let reason = "its ID has 257 bytes, more than the limit of 256 for a checked rule".into();
    assert_eq!(report.coverage.unsupported, [UnsupportedRule { rule_id: oversized, reason }]);
    let broken: Vec<_> = report.violations.iter().map(|violation| &violation.rule_id).collect();
    assert_eq!(broken, [&longest]);
    Ok(())
}

#[test]
fn merged_layers_are_kept_for_later_rules_up_to_a_limit() -> Result<()> {
    let dots = |count: Coord| Ok(Rc::new(region(&(0..count).map(|i| rect(2 * i, 0, 2 * i + 1, 1)).collect::<Vec<_>>())?));
    let kept = |limit, needed: &[u32]| -> Result<Vec<u32>> {
        let mut regions = BTreeMap::new();
        for (layer, count) in [(1, 4), (2, 9), (3, 3), (4, 3)] {
            regions.insert(LayerId(layer), dots(count)?);
        }
        release(&mut regions, limit, |layer| needed.contains(&layer.0));
        Ok(regions.into_keys().map(|layer| layer.0).collect())
    };
    assert_eq!(kept(19, &[1, 2, 3, 4])?, [1, 2, 3, 4]);
    assert_eq!(kept(18, &[1, 2, 3, 4])?, [1, 2, 3]);
    assert_eq!(kept(7, &[1, 2, 3, 4])?, [1, 3]);
    assert_eq!(kept(7, &[2, 3, 4])?, [3, 4]);
    assert_eq!(kept(0, &[1, 2, 3, 4])?, [0u32; 0]);
    Ok(())
}

#[test]
fn an_island_can_be_cut_off_at_the_marker_limit() -> Result<()> {
    // Three steps make one island of three rectangles.
    let stairs = region(&[rect(0, 0, 1, 1), rect(0, 1, 2, 2), rect(0, 2, 3, 3), rect(9, 9, 10, 10)])?;
    let counts = |cap| -> Result<(Vec<usize>, bool)> {
        let (breaches, truncated) = undersized(&stairs, 100, cap)?;
        Ok((breaches.iter().map(|breach| breach.markers.len()).collect(), truncated))
    };
    assert_eq!(counts(1)?, (vec![1], true));
    assert_eq!(counts(3)?, (vec![3], true));
    assert_eq!(counts(4)?, (vec![3, 1], false));
    Ok(())
}
