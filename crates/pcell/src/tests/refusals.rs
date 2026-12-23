//! Packages that can't give a legal cell, and what the refusals name.

use std::path::{Path, PathBuf};

use siliconcraft_geometry::Rect;
use siliconcraft_pdk::{DesignRule, LayerId, LayerPurpose, Rule, Technology};

use super::checker::faults;
use super::deck::*;
use super::{TestResult, invalid, on_layer, rect, rectangles, unsupported};
use crate::measure::{self, Shape};
use crate::mos::least_shapes;
use crate::place::{Area, Block, Span, count};
use crate::rules::Rules;
use crate::write::{Channels, check_size};
use crate::{MAX_SHAPES, MosParams, Refusal, guard_ring, nmos, pmos, via_array};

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
        "min_spacing of \"active\" (ID 1) to \"gate\" (ID 2)",
        "min_spacing of \"metal1\" (ID 11)",
        "min_enclosure of \"active\" (ID 1) in \"pplus\" (ID 4)",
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
            _ => vec!["min_area".to_owned()],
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
    assert_eq!(optional, ["M1.area", "active.over_gate", "nplus.space", "pplus.space"]);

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
    let mut zero = with_rule(technology, "nplus.active_space", spacing(NPLUS, ACTIVE, 0));
    zero = with_rule(zero, "pplus.active_space", spacing(PPLUS, ACTIVE, 0));
    let cell = nmos(&zero, &params)?;
    assert_eq!(faults(&zero, &rectangles(&cell)), Vec::<String>::new());
    Ok(())
}

/// A rule the drawing doesn't plan for, and an area that the sizes asked for don't give.
#[test]
fn a_cell_that_breaks_a_rule_is_refused_with_the_rule_and_both_values() {
    let mut technology = page_deck();
    technology.rules.push(rule("M1.gate_space", spacing(METAL1, GATE, 40)));
    assert!(nmos(&technology, &nmos_params(300, 100, 1, 1, true)).is_ok(), "metal keeps 45 nm to the gate here anyway");
    technology.rules.push(rule("M1.over_active", extension(METAL1, ACTIVE, 1)));
    let reason = unsupported(nmos(&technology, &nmos_params(300, 100, 1, 1, true)));
    assert!(reason.contains("rule \"M1.over_active\" on \"metal1\" (ID 11) and \"active\" (ID 1)"), "{reason}");
    let technology = with_rule(page_deck(), "active.area", area(ACTIVE, 200_000));
    let reason = unsupported(nmos(&technology, &nmos_params(300, 100, 1, 1, true)));
    assert!(reason.contains("rule \"active.area\"") && reason.contains("114000 nm^2, less than 200000 nm^2"), "{reason}");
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
        ("nplus.of_active", enclosure(ACTIVE, NPLUS, i64::MAX)),
        ("pplus.area", area(PPLUS, i128::MAX)),
        ("M1.area", area(METAL1, i128::MAX)),
        ("M1.space", spacing(METAL1, METAL1, i64::MAX)),
        ("contact.gate_space", spacing(CONTACT, GATE, i64::MAX)),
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
    assert!(reason.contains("cut spacing of the via \"active_contact\"") && reason.contains("55 nm apart, less than 60 nm"), "{reason}");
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
    assert_eq!(cells[0].shapes, nmos(&deck, &nmos_params(300, 100, 2, 1, true))?.shapes);
    assert_eq!(on_layer(&cells[1], NWELL), [rect(-240, -320, 390, 400)]);
    Ok(())
}
