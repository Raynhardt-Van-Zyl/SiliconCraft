//! Packages that can't give a legal cell, and what the refusals name.

use std::path::{Path, PathBuf};

use siliconcraft_drc::Status;
use siliconcraft_geometry::Rect;
use siliconcraft_pdk::{DesignRule, LayerId, LayerPurpose, Permission, Rule, Technology};

use super::deck::*;
use super::{TestResult, drc, faults, invalid, on_layer, rect, rectangles, unsupported};
use crate::measure::{self, Shape};
use crate::mos::least_shapes;
use crate::place::{Area, Block, Span, count};
use crate::rules::Rules;
use crate::write::{Channels, check_size};
use crate::{GeneratedCell, MAX_SHAPES, MosParams, Refusal, guard_ring, nmos, pmos, via_array};

/// The rules that a refusal lists as missing.
fn missing(reason: &str) -> Vec<&str> {
    let list = reason.split_once("depends on: ").unwrap().1.split_once(". Declare 0").unwrap().0;
    list.split("; ").collect()
}

#[test]
fn a_package_without_rules_is_refused_with_everything_it_lacks() {
    let mut technology = page_deck();
    technology.rules.retain(|rule| rule.id == "M1.width");
    let nmos = |tap| unsupported(nmos(&technology, &nmos_params(300, 100, 1, 1, tap)));
    let pmos = |tap| unsupported(pmos(&technology, &MosParams { bulk_contact: tap, ..pmos_params(300, 150) }));
    assert_eq!([missing(&nmos(false)).len(), missing(&nmos(true)).len()], [14, 19]);
    assert_eq!([missing(&pmos(false)).len(), missing(&pmos(true)).len()], [18, 23]);
    let reason = nmos(true);
    assert_eq!(missing(&reason).iter().collect::<std::collections::BTreeSet<_>>().len(), 19, "each rule is named once");
    for name in [
        "min_width of \"gate\" (ID 2)",
        "min_spacing of \"active\" (ID 1) to \"gate\" (ID 2) with overlap = \"allowed\"",
        "min_spacing of \"metal1\" (ID 11)",
        "min_enclosure of \"active\" (ID 1) in \"pplus\" (ID 4) with inner_beside_outer = \"allowed\"",
        "min_enclosure of \"contact\" (ID 10) in \"metal1\" (ID 11)",
        "min_extension of \"gate\" (ID 2) over \"active\" (ID 1)",
    ] {
        assert!(missing(&reason).contains(&name), "{name}: {reason}");
    }
}

/// Take away each rule in turn. Either the cell needs it, and says so, or it stays legal without it.
#[test]
fn each_needed_rule_is_missed_by_name() -> TestResult {
    let technology = page_deck();
    let name = |id: LayerId| technology.layers.iter().find(|layer| layer.id == id).map(|layer| format!("{:?}", layer.name)).unwrap();
    let mut optional = Vec::new();
    for removed in &technology.rules {
        let mut partial = technology.clone();
        partial.rules.retain(|rule| rule != removed);
        let parts = match removed.rule {
            DesignRule::MinWidth { layer, .. } => vec!["min_width".to_owned(), name(layer)],
            DesignRule::MinSpacing { layer, other, .. } => vec!["min_spacing".to_owned(), name(layer), name(other.unwrap_or(layer))],
            DesignRule::MinEnclosure { inner, outer, .. } => vec!["min_enclosure".to_owned(), name(inner), name(outer)],
            DesignRule::MinExtension { layer, over, .. } => vec!["min_extension".to_owned(), name(layer), name(over)],
            DesignRule::MinArea { .. } | DesignRule::Density { .. } | DesignRule::Unsupported { .. } => Vec::new(),
        };
        let mut needed = false;
        for cell in [nmos(&partial, &nmos_params(300, 100, 2, 1, true)), pmos(&partial, &pmos_params(300, 150))] {
            match cell {
                Err(Refusal::Unsupported { reason, .. }) => {
                    assert_eq!(missing(&reason).len(), 1, "{reason}");
                    assert!(parts.iter().all(|part| reason.contains(part)), "{parts:?}: {reason}");
                    needed = true;
                }
                Err(other) => panic!("{other:?}"),
                Ok(cell) => assert_eq!(faults(&partial, &rectangles(&cell)), Vec::<String>::new()),
            }
        }
        if !needed {
            optional.push(removed.id.as_str());
        }
    }
    assert_eq!(optional, ["M1.area", "active.over_gate", "contact.landing", "nplus.space", "pplus.space"]);

    let mut partial = technology.clone();
    partial.rules.retain(|rule| !["gate.end_cap", "contact.in_active", "nplus.width"].contains(&rule.id.as_str()));
    let reason = unsupported(nmos(&partial, &nmos_params(300, 100, 1, 1, true)));
    assert_eq!(missing(&reason).len(), 3, "{reason}");
    for name in ["min_extension of \"gate\"", "min_enclosure of \"contact\" (ID 10) in \"active\"", "min_width of \"nplus\""] {
        assert!(reason.contains(name), "{reason}");
    }
    Ok(())
}

/// The lists of docs/pdk-package-format.md for a tap that shares no layer with the transistor. If the
/// generator asked for one rule less, it would draw the tap at a distance the package never gave.
#[test]
fn a_tap_with_its_own_layers_needs_its_own_rules() -> TestResult {
    let technology = separate_tap_deck();
    let around = rect(0, 0, 1000, 600);
    let (mut transistor, mut ring) = (Vec::new(), Vec::new());
    for removed in &technology.rules {
        let mut partial = technology.clone();
        partial.rules.retain(|rule| rule != removed);
        let cells = [nmos(&partial, &nmos_params(300, 100, 2, 1, true)), guard_ring(&partial, "nmos_core", around, 100)];
        for (needed, cell) in [&mut transistor, &mut ring].into_iter().zip(cells) {
            match cell {
                Ok(cell) => assert_eq!(faults(&partial, &rectangles(&cell)), Vec::<String>::new()),
                refused => {
                    let reason = unsupported(refused);
                    assert_eq!(missing(&reason).len(), 1, "{}: {reason}", removed.id);
                    needed.push(removed.id.as_str());
                }
            }
        }
    }
    let tap = ["tap.width", "tap.active_space", "tap.gate_space", "tap.nplus_space", "tap.in_pplus", "tap_cut.in_tap", "tap_cut.in_metal1"];
    assert_eq!(transistor.iter().copied().filter(|id| id.starts_with("tap")).collect::<Vec<_>>(), tap);
    let shared = ["M1.width", "M1.space", "pplus.width", "pplus.space", "pplus.active_space", "nplus.pplus_space"];
    let mut expected: Vec<_> = shared.into_iter().chain(tap).chain(["tap.space"]).collect();
    expected.sort_unstable();
    ring.sort_unstable();
    assert_eq!(ring, expected);
    Ok(())
}

#[test]
fn zero_is_accepted_between_implants_but_not_between_conductors() -> TestResult {
    let technology = page_deck();
    let params = nmos_params(300, 100, 1, 1, true);
    for id in ["active.space", "gate.space", "M1.space", "gate.active_space", "contact.gate_space", "contact.active_space", "gate.end_cap"] {
        let mut zero = technology.clone();
        let rule = zero.rules.iter_mut().find(|rule| rule.id == id).unwrap();
        match &mut rule.rule {
            DesignRule::MinSpacing { spacing, .. } => *spacing = 0,
            DesignRule::MinExtension { extension, .. } => *extension = 0,
            other => panic!("{other:?}"),
        }
        let reason = unsupported(nmos(&zero, &params));
        assert!(reason.contains("the package declares 0 for"), "{id}: {reason}");
    }
    let mut zero = with_rule(technology, "nplus.active_space", allowed(spacing(NPLUS, ACTIVE, 0)));
    zero = with_rule(zero, "pplus.active_space", allowed(spacing(PPLUS, ACTIVE, 0)));
    let cell = nmos(&zero, &params)?;
    assert_eq!(faults(&zero, &rectangles(&cell)), Vec::<String>::new());
    Ok(())
}

/// A rule the drawing doesn't plan for, and an area that the sizes asked for don't give.
#[test]
fn a_cell_that_breaks_a_rule_is_refused_with_the_rule_and_both_values() {
    let mut technology = page_deck();
    technology.rules.push(rule("M1.gate_space", allowed(spacing(METAL1, GATE, 35))));
    assert!(nmos(&technology, &nmos_params(300, 100, 1, 1, true)).is_ok(), "metal keeps 35 nm to the gate here anyway");
    technology.rules.push(rule("M1.over_active", extension(METAL1, ACTIVE, 1)));
    let reason = unsupported(nmos(&technology, &nmos_params(300, 100, 1, 1, true)));
    assert!(reason.contains("rule \"M1.over_active\" on \"metal1\" (ID 11) and \"active\" (ID 1)"), "{reason}");
    let technology = with_rule(page_deck(), "active.area", area(ACTIVE, 200_000));
    let reason = unsupported(nmos(&technology, &nmos_params(300, 100, 1, 1, true)));
    assert!(reason.contains("rule \"active.area\"") && reason.contains("area 114000 nm^2 is below the minimum 200000 nm^2"), "{reason}");
}

fn page_cells(technology: &Technology) -> [(&'static str, crate::Result<GeneratedCell>); 7] {
    let around = rect(0, 0, 1000, 600);
    [
        ("nmos", nmos(technology, &nmos_params(300, 100, 2, 1, true))),
        ("nmos without a tap", nmos(technology, &nmos_params(300, 100, 1, 1, false))),
        ("pmos", pmos(technology, &pmos_params(300, 150))),
        ("active contacts", via_array(technology, "active_contact", around)),
        ("gate contacts", via_array(technology, "gate_contact", around)),
        ("nmos ring", guard_ring(technology, "nmos_core", around, 100)),
        ("pmos ring", guard_ring(technology, "pmos_low_vt", around, 100)),
    ]
}

/// The page's rules without the permission of the ones that `take` picks, and their IDs.
fn silenced(take: impl Fn(&str) -> bool) -> (Technology, Vec<String>) {
    let mut technology = page_deck();
    let mut silenced = Vec::new();
    for rule in technology.rules.iter_mut().filter(|rule| take(&rule.id)) {
        if let Some(permission) = permission(&mut rule.rule).filter(|permission| **permission == Permission::Allowed) {
            *permission = Permission::Forbidden;
            silenced.push(rule.id.clone());
        }
    }
    (technology, silenced)
}

/// Take away each permission of the page in turn. Either a cell is still drawn and DRC still passes it, or the
/// refusal names the rule, both layers and the field.
#[test]
fn a_rule_that_forbids_what_a_cell_needs_is_named_with_the_field() {
    let (_, ids) = silenced(|_| true);
    assert_eq!(ids.len(), 11);
    for id in &ids {
        let (technology, _) = silenced(|other| other == id);
        let changed = technology.rules.iter().find(|rule| rule.id == *id).unwrap();
        let (layers, field) = match changed.rule {
            DesignRule::MinSpacing { layer, other: Some(other), .. } => ([layer, other], "overlap = \"allowed\""),
            DesignRule::MinEnclosure { inner, outer, .. } => ([inner, outer], "inner_beside_outer = \"allowed\""),
            ref other => panic!("{other:?}"),
        };
        // The cells that are refused before anything is drawn, and those that native DRC stops.
        let (mut before, mut after) = (Vec::new(), Vec::new());
        for (name, cell) in page_cells(&technology) {
            match cell {
                Ok(cell) => assert_eq!(faults(&technology, &rectangles(&cell)), Vec::<String>::new(), "{id}: {name}"),
                Err(refusal) => {
                    let (reason, rule) = (refusal.to_string(), format!("rule {id:?}"));
                    let layers = layers.map(|layer| format!("(ID {})", layer.0));
                    assert!([&rule, field, &layers[0], &layers[1]].iter().all(|text| reason.contains(*text)), "{name}: {reason}");
                    if reason.contains("the cell would break") { &mut after } else { &mut before }.push(name);
                }
            }
        }
        // Worked out by hand. The refusals after drawing come from layers that a cell has for another reason than the
        // rule, or doesn't have at all: an array has only its two conductors, a ring no gate, no implant and no marker
        // of the device, and only a transistor with a bulk contact has a second implant.
        let expected: (&[&str], &[&str]) = match id.as_str() {
            "gate.active_space" => (&["nmos", "nmos without a tap", "pmos"], &[]),
            "contact.gate_space" => (&["nmos", "nmos without a tap", "pmos"], &["gate contacts"]),
            "contact.active_space" => (&["nmos", "nmos without a tap", "pmos"], &["active contacts", "nmos ring", "pmos ring"]),
            "contact.in_active" => (&["nmos", "nmos without a tap", "pmos"], &["gate contacts"]),
            "contact.in_gate" => (&["nmos", "nmos without a tap", "pmos"], &["active contacts", "nmos ring", "pmos ring"]),
            "nplus.active_space" => (&["nmos", "pmos", "pmos ring"], &["nmos without a tap"]),
            "pplus.active_space" => (&["nmos", "pmos", "nmos ring"], &[]),
            "nplus.of_active" => (&["nmos", "pmos"], &["active contacts", "nmos ring"]),
            "pplus.of_active" => (&["nmos", "pmos"], &["nmos without a tap", "active contacts", "pmos ring"]),
            "nwell.of_active" => (&[], &["nmos", "nmos without a tap", "active contacts", "nmos ring"]),
            "low_vt.of_active" => (&[], &["nmos", "nmos without a tap", "active contacts", "nmos ring", "pmos ring"]),
            other => panic!("{other} is new"),
        };
        assert_eq!((&before[..], &after[..]), expected, "{id}");
    }
}

/// One refusal lists everything that has to change in the package, before anything is drawn.
#[test]
fn missing_rules_and_wrong_meanings_are_refused_together() {
    let (technology, _) = silenced(|_| true);
    let reason = unsupported(nmos(&technology, &nmos_params(300, 100, 2, 1, true)));
    let listed = |reason: &str| {
        technology.rules.iter().filter(|rule| reason.contains(&format!("rule {:?}", rule.id))).map(|rule| rule.id.clone()).collect::<Vec<_>>()
    };
    let needed = [
        "gate.active_space",
        "contact.gate_space",
        "contact.active_space",
        "contact.in_active",
        "contact.in_gate",
        "nplus.active_space",
        "nplus.of_active",
        "pplus.active_space",
        "pplus.of_active",
    ];
    assert_eq!(listed(&reason), needed, "{reason}");
    let gate = "rule \"gate.active_space\" doesn't say overlap = \"allowed\", but the cell needs \"gate\" (ID 2) to overlap \"active\" (ID 1)";
    let contact = "rule \"contact.in_active\" doesn't say inner_beside_outer = \"allowed\", but the cell also needs \"contact\" (ID 10) beside \"active\" (ID 1)";
    assert!([gate, contact].iter().all(|text| reason.contains(text)), "{reason}");

    let (mut mixed, _) = silenced(|id| ["gate.active_space", "contact.in_gate"].contains(&id));
    mixed.rules.retain(|rule| !["contact.in_active", "nplus.width"].contains(&rule.id.as_str()));
    let reason = unsupported(nmos(&mixed, &nmos_params(300, 100, 1, 1, true)));
    let lacking =
        ["min_width of \"nplus\" (ID 3)", "min_enclosure of \"contact\" (ID 10) in \"active\" (ID 1) with inner_beside_outer = \"allowed\""];
    assert_eq!((missing(&reason), listed(&reason)), (lacking.into(), vec!["gate.active_space".to_owned(), "contact.in_gate".to_owned()]), "{reason}");

    // Every rule for a pair has to hold, so one of them without the permission is enough.
    let mut both = page_deck();
    both.rules.push(rule("gate.silent", spacing(ACTIVE, GATE, 5)));
    both.rules.push(rule("contact.silent", enclosure(CONTACT, GATE, 5)));
    let reason = unsupported(nmos(&both, &nmos_params(300, 100, 1, 1, true)));
    assert!(["rule \"gate.silent\"", "rule \"contact.silent\""].iter().all(|text| reason.contains(text)), "{reason}");
    assert_eq!(listed(&reason), Vec::<String>::new());
}

/// Rules that the generator doesn't ask about are only seen once the cell is drawn.
#[test]
fn a_finished_cell_says_which_permission_would_let_it_pass() {
    let refused = |id: &str, declared: DesignRule| {
        let technology = with_rule(page_deck(), id, declared);
        unsupported(nmos(&technology, &nmos_params(300, 100, 1, 1, true)))
    };
    let reason = refused("nplus.gate_space", spacing(NPLUS, GATE, 10));
    let overlap = "layers 3 and 2 overlap, which this rule forbids; they must be 10 nm apart";
    let hint = "Only overlap = \"allowed\" in that rule lets this cell pass";
    assert!(
        ["rule \"nplus.gate_space\" on \"nplus\" (ID 3) and \"gate\" (ID 2) at (", overlap, hint].iter().all(|text| reason.contains(text)),
        "{reason}"
    );
    // This cell has no well at all.
    let reason = refused("nwell.of_active", enclosure(ACTIVE, NWELL, 100));
    let uncovered = "layer 1 is not covered by layer 5, which must enclose it by 100 nm";
    assert!([uncovered, "Only inner_beside_outer = \"allowed\" in that rule"].iter().all(|text| reason.contains(text)), "{reason}");
    // The metal on active is 5 nm from its edge, so a permission alone would not help.
    let reason = refused("M1.in_active", enclosure(METAL1, ACTIVE, 10));
    assert!(reason.contains("rule \"M1.in_active\"") && !reason.contains("lets this cell pass"), "{reason}");
}

/// One refusal of a finished cell is enough to correct the package: it names every rule that the cell breaks, and the
/// cell is drawn once each of them has its field.
#[test]
fn a_finished_cell_names_every_rule_that_it_breaks() -> TestResult {
    let (silent, ids) = silenced(|_| true);
    let array = |technology: &Technology| via_array(technology, "active_contact", rect(0, 0, 1000, 600));
    let reason = unsupported(array(&silent));
    let named = |id: &str| reason.contains(&format!("rule {id:?}"));
    let expected = ["contact.active_space", "contact.in_gate", "nplus.of_active", "pplus.of_active", "nwell.of_active", "low_vt.of_active"];
    assert_eq!(ids.iter().filter(|id| named(id)).collect::<Vec<_>>(), expected, "{reason}");
    assert_eq!(reason.matches(" = \"allowed\" in that rule lets this cell pass it").count(), expected.len(), "{reason}");
    let (corrected, _) = silenced(|id| !named(id));
    assert_eq!(array(&corrected)?.shapes, array(&page_deck())?.shapes);
    Ok(())
}

#[test]
fn devices_and_contacts_the_generator_cannot_draw_are_refused_by_name() {
    let technology = page_deck();
    let params = nmos_params(300, 100, 1, 1, true);
    let refuse = |change: &dyn Fn(&mut Technology), expected: &[&str]| {
        let mut changed = technology.clone();
        change(&mut changed);
        let refusal = nmos(&changed, &params).unwrap_err().to_string();
        assert!(expected.iter().all(|text| refusal.contains(text)), "{expected:?}: {refusal}");
    };
    refuse(&|t| t.devices[0].layout.as_mut().unwrap().bulk_tap = None, &["\"nmos_core\" declares no bulk_tap", "set bulk_contact to false"]);
    refuse(
        &|t| {
            t.vias.push(via("gate_to_metal2", [GATE, CONTACT, METAL2], 50, 60));
            t.devices[0].layout.as_mut().unwrap().gate_via = "gate_to_metal2".to_owned();
        },
        &["end on different metals", "\"metal1\"", "\"metal2\""],
    );
    // Here the cut of one contact is the metal of the other.
    refuse(
        &|t| {
            (t.vias[0].cut, t.vias[1].top) = (METAL2, METAL2);
        },
        &["end on different metals"],
    );
    refuse(&|t| t.devices[0].layout.as_mut().unwrap().markers = vec![NPLUS], &["uses the layer \"nplus\" (ID 3) in two roles"]);
    refuse(&|t| t.vias[0].bottom = GATE, &["\"active_contact\", which starts on \"gate\" (ID 2), not on \"active\" (ID 1)"]);
    refuse(&|t| t.vias[1].cut = NPLUS, &["whose cut layer \"nplus\" (ID 3) also has another role"]);
    refuse(&|t| t.vias[1].cut_size = 52, &["\"gate_contact\"", "52 nm", "5 nm manufacturing grid"]);
    refuse(&|t| t.vias[1].cut_size = 0, &["\"gate_contact\"", "positive cut_size"]);
    refuse(&|t| t.layers.iter_mut().find(|layer| layer.id == METAL1).unwrap().purpose = LayerPurpose::Pin, &["\"metal1\"", "purpose drawing"]);
    refuse(&|t| t.layers.retain(|layer| layer.id != CONTACT), &["no layer with the ID 10"]);
    refuse(&|t| t.layers.retain(|layer| layer.id != PPLUS), &["no layer with the ID 4"]);
    refuse(&|t| t.layers[2].purpose = LayerPurpose::Fill, &["draws on \"nplus\" (ID 3)", "purpose drawing or marker"]);
    refuse(&|t| t.layers[0].conducting = false, &["\"active\" (ID 1), which must be conducting"]);
    refuse(&|t| t.grid = 0, &["grid must be positive, not 0"]);
    refuse(&|t| t.rules.push(rule("bad", spacing(GATE, METAL1, -1))), &["rule \"bad\" has the value -1"]);
    refuse(&|t| t.rules.push(rule("flat", width(GATE, 0))), &["rule \"flat\" has the value 0", "at least 1"]);
    refuse(&|t| t.devices[0].terminals.truncate(3), &["needs 4 terminals, not 3"]);
    refuse(&|t| t.devices[0].layout = None, &["device \"nmos_core\" declares no MOS layout"]);
}

/// Counting never makes a list, so it can be asked about cells that no memory would hold.
#[test]
fn shapes_are_counted_without_drawing_them() {
    let most = i128::from(u32::MAX);
    assert_eq!(least_shapes(2, 1, 1), 7);
    assert_eq!(least_shapes(2, 3, 2), 30);
    let cuts = i128::from(i64::MAX) / 2;
    for shapes in [least_shapes(cuts, 1, 1), least_shapes(1, most, 1), least_shapes(1, 1, most), least_shapes(cuts, most, most)] {
        assert!(matches!(check_size("test", shapes), Err(Refusal::Unsupported { .. })), "{shapes}");
    }
    assert_eq!(check_size("test", MAX_SHAPES as i128), Ok(()));
    let unit = Area::new(Span::new(0, 1), Span::new(0, 1));
    let block = Block { rows: cuts, ..Block::columns(METAL1, unit, cuts, 2) };
    assert_eq!(count(&[Block::columns(METAL1, unit, 7, 2), Block::one(GATE, unit)]), 8);
    assert_eq!(count(&[block]), cuts * cuts);
    assert_eq!(count(&[block, block, block, block, block, block, block, block, block]), i128::MAX);
}

/// The number of fingers and contacts is small here. The long gate bar and tap are what fills up.
#[test]
fn contacts_along_a_long_channel_count_towards_the_limit() {
    let reason = unsupported(nmos(&page_deck(), &nmos_params(300, 110 * 9_000, 1, 1, true)));
    assert!(reason.contains("rectangles, more than the limit of 16384"), "{reason}");
}

/// Rule values as large as the format allows are refused if the cell doesn't fit, and never wrap. The
/// contacts are as far apart, so none of these cells has many shapes.
#[test]
fn huge_rule_values_never_wrap() -> TestResult {
    let mut sparse = page_deck();
    sparse.vias.iter_mut().for_each(|via| via.cut_spacing = i64::MAX);
    let draw = |id, declared| {
        let technology = with_rule(sparse.clone(), id, declared);
        nmos(&technology, &nmos_params(300, 100, 3, 2, true)).map(|cell| (technology, rectangles(&cell)))
    };
    for (id, declared) in [
        ("gate.end_cap", extension(GATE, ACTIVE, i64::MAX)),
        ("nplus.of_active", allowed(enclosure(ACTIVE, NPLUS, i64::MAX))),
        ("pplus.area", area(PPLUS, i128::MAX)),
        ("M1.area", area(METAL1, i128::MAX)),
        ("M1.space", spacing(METAL1, METAL1, i64::MAX)),
        ("contact.gate_space", allowed(spacing(CONTACT, GATE, i64::MAX))),
    ] {
        assert_eq!(draw(id, declared).err(), Some(Refusal::overflow("pcell::nmos")), "{id}");
    }
    let around = rect(0, 0, 10, 10);
    assert_eq!(guard_ring(&sparse, "nmos_core", around, 100), Err(Refusal::overflow("pcell::guard_ring")));
    let technology = with_rule(page_deck(), "contact.in_metal1", enclosure(CONTACT, METAL1, i64::MAX));
    assert!(invalid(via_array(&technology, "active_contact", rect(0, 0, 1000, 1000))).contains("one \"active_contact\" needs an area of"));

    // One implant this wide still fits when it is centred.
    let technology = with_rule(page_deck(), "nplus.width", width(NPLUS, i64::MAX));
    let cell = nmos(&technology, &nmos_params(300, 100, 1, 1, true))?;
    assert_eq!(faults(&technology, &rectangles(&cell)), Vec::<String>::new());
    Ok(())
}

/// The final measurement on a good transistor with one shape changed by hand.
fn measure_changed(change: impl Fn(&mut Vec<Shape>)) -> String {
    let technology = page_deck();
    let cell = nmos(&technology, &nmos_params(300, 100, 1, 1, true)).unwrap();
    let mut rules = Rules::new("test", &technology).unwrap();
    let contact = rules.draw_via("active_contact").unwrap();
    let gate_contact = rules.draw_via("gate_contact").unwrap();
    let mut shapes: Vec<_> = rectangles(&cell)
        .into_iter()
        .map(|(layer, rect)| Shape { layer, rect, via: (layer == CONTACT).then_some(if rect.min.y == 390 { gate_contact } else { contact }) })
        .collect();
    let islands = [(GATE, 1), (ACTIVE, 2)].into();
    assert!(measure::measure(&rules, &shapes, &cell.pins, &islands, None).is_ok());
    change(&mut shapes);
    unsupported(measure::measure(&rules, &shapes, &cell.pins, &islands, None))
}

#[test]
fn the_final_measurement_sees_what_the_declared_rules_do_not() {
    let find = |shapes: &[Shape], layer: LayerId, x: i64, y: i64| {
        shapes.iter().position(|shape| shape.layer == layer && (shape.rect.min.x, shape.rect.min.y) == (x, y)).unwrap()
    };
    // No min_spacing is declared for contacts: only the via says that they stay 60 nm apart.
    let reason = measure_changed(|shapes| {
        let cut = find(shapes, CONTACT, -95, 180);
        shapes[cut].rect = rect(-95, 175, -45, 225);
    });
    assert!(reason.contains("cut spacing of the via \"active_contact\"") && reason.contains("spacing 55 nm is below the minimum 60 nm"), "{reason}");
    // Two cuts that abut merge into one, so there is no gap left to measure.
    let reason = measure_changed(|shapes| {
        let cut = find(shapes, CONTACT, -95, 180);
        shapes[cut].rect = rect(-95, 120, -45, 170);
    });
    assert!(reason.contains("8 cuts on \"contact\" (ID 10) form 7 shapes"), "{reason}");
    // Metal that joins the source to the gate leaves every spacing legal.
    let reason = measure_changed(|shapes| shapes.push(Shape { layer: METAL1, rect: rect(-105, 295, 15, 670), via: None }));
    assert!(reason.contains("pin"), "{reason}");
    let reason = measure_changed(|shapes| shapes.push(Shape { layer: METAL1, rect: rect(1000, 0, 1200, 200), via: None }));
    assert!(reason.contains("5 separate shapes on \"metal1\" (ID 11), but 4 pins"), "{reason}");
    let reason = measure_changed(|shapes| shapes.push(Shape { layer: ACTIVE, rect: rect(1000, 0, 1200, 200), via: None }));
    assert!(reason.contains("3 separate shapes on \"active\" (ID 1), not 2"), "{reason}");
    let reason = measure_changed(|shapes| shapes.push(Shape { layer: ACTIVE, rect: rect(0, 0, 100, 100), via: None }));
    assert!(reason.contains("overlap on \"active\""), "{reason}");
    let reason = measure_changed(|shapes| shapes.push(Shape { layer: METAL2, rect: rect(0, 0, 1001, 1000), via: None }));
    assert!(reason.contains("off the 5 nm manufacturing grid"), "{reason}");
    let reason = measure_changed(|shapes| {
        let cut = find(shapes, CONTACT, 25, 390);
        shapes[cut].via = shapes[find(shapes, CONTACT, -95, 70)].via;
    });
    assert!(reason.contains("the via \"active_contact\" at (25, 390, 75, 440) is not enclosed by 20 nm of \"active\""), "{reason}");
}

#[test]
fn the_final_measurement_checks_contacts_and_channels() -> TestResult {
    let mut technology = page_deck();
    technology.rules.clear();
    let mut rules = Rules::new("test", &technology)?;
    rules.draw_via("active_contact")?;
    let via = Some(rules.draw_via("gate_contact")?);
    let measure = |cut: Rect, channel: Rect| {
        let drawn = [
            (ACTIVE, rect(0, 0, 300, 300), None),
            (GATE, rect(100, -50, 200, 500), None),
            (CONTACT, cut, via),
            (METAL1, rect(90, 90, 210, 450), None),
        ];
        let shapes = drawn.map(|(layer, rect, via)| Shape { layer, rect, via });
        let channels = Channels { gate: GATE, active: ACTIVE, areas: vec![Area::of(&channel)] };
        measure::measure(&rules, &shapes, &[], &Default::default(), Some(&channels))
    };
    let (cut, channel) = (rect(125, 350, 175, 400), rect(100, 0, 200, 300));
    assert!(measure(cut, channel).is_ok());
    let reason = unsupported(measure(rect(125, 125, 175, 175), channel));
    assert!(reason.contains("\"gate_contact\" at (125, 125, 175, 175) also touches \"active\""), "{reason}");
    let reason = unsupported(measure(rect(125, 350, 170, 400), channel));
    assert!(reason.contains("is not a 50 nm square on \"contact\""), "{reason}");
    let reason = unsupported(measure(cut, rect(100, 0, 195, 300)));
    assert!(reason.contains("exactly the channels asked for"), "{reason}");
    Ok(())
}

/// The package on the format page, written to disk and loaded.
struct Page(PathBuf);

impl Page {
    fn write() -> std::io::Result<Self> {
        let path = std::env::temp_dir().join(format!("siliconcraft-pcell-page-{}", std::process::id()));
        let page = Self(path);
        std::fs::create_dir_all(page.0.join("models"))?;
        for (fence, comment) in [("```toml\n", "# "), ("```spice\n", "* ")] {
            for block in include_str!("../../../../docs/pdk-package-format.md").split(fence).skip(1) {
                let text = block.split("```").next().unwrap();
                std::fs::write(page.0.join(Path::new(text.lines().next().unwrap().strip_prefix(comment).unwrap())), text)?;
            }
        }
        Ok(page)
    }
}

impl Drop for Page {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

#[test]
fn the_documented_package_generates_its_own_devices() -> TestResult {
    let page = Page::write()?;
    let technology = siliconcraft_pdk::load(&page.0)?;
    let deck = page_deck();
    assert_eq!((technology.grid, &technology.vias), (deck.grid, &deck.vias));
    let sorted = |rules: &[Rule]| {
        let mut rules: Vec<_> = rules.iter().map(|rule| (rule.id.clone(), format!("{:?}", rule.rule))).collect();
        rules.sort();
        rules
    };
    assert_eq!(sorted(&technology.rules), sorted(&deck.rules), "these tests and the page must use the same rules");
    let around = rect(0, 0, 1000, 600);
    let cells = [
        nmos(&technology, &nmos_params(300, 100, 2, 1, true))?,
        pmos(&technology, &pmos_params(300, 150))?,
        via_array(&technology, "active_contact", around)?,
        guard_ring(&technology, "nmos_core", around, 100)?,
        guard_ring(&technology, "pmos_low_vt", around, 100)?,
    ];
    for cell in &cells {
        assert_eq!(faults(&technology, &rectangles(cell)), Vec::<String>::new());
        assert_eq!(cell.source.pdk, technology.lock);
    }
    // Each transistor inside its own ring, where the two wells become one.
    for (transistor, device) in cells.iter().zip(["nmos_core", "pmos_low_vt"]) {
        let ring = guard_ring(&technology, device, transistor.bounding_box()?, 100)?;
        let report = drc(&technology, &[rectangles(transistor), rectangles(&ring)].concat())?;
        assert_eq!((report.status(), &report.violations[..]), (Status::PassedCoveredRules, &[][..]), "{device}");
        let unsupported: Vec<_> = report.coverage.unsupported.iter().map(|rule| rule.rule_id.as_str()).collect();
        assert_eq!(unsupported, ["contact.landing"]);
    }

    // The pass isn't empty: small mistakes break the rules that forbid them, and no others.
    let broken_by = |from: (LayerId, Rect), to: Rect| -> Result<Vec<String>, Refusal> {
        let mut shapes = rectangles(&cells[0]);
        let index = shapes.iter().position(|&shape| shape == from).unwrap();
        shapes[index].1 = to;
        let mut broken: Vec<_> = drc(&technology, &shapes)?.violations.into_iter().map(|violation| violation.rule_id).collect();
        broken.dedup();
        Ok(broken)
    };
    let contact = (CONTACT, rect(-95, 70, -45, 120));
    assert_eq!(broken_by(contact, rect(-145, 70, -95, 120))?, ["contact.in_active", "contact.in_metal1"]);
    let finger = on_layer(&cells[0], GATE)[0];
    assert_eq!((finger.min.x, finger.min.y), (0, -65));
    assert_eq!(broken_by((GATE, finger), Rect { min: siliconcraft_geometry::Point { x: 0, y: -60 }, ..finger })?, ["gate.end_cap"]);
    assert_eq!(cells[0].shapes, nmos(&deck, &nmos_params(300, 100, 2, 1, true))?.shapes);
    assert_eq!(on_layer(&cells[1], NWELL), [rect(-240, -320, 390, 400)]);
    Ok(())
}
