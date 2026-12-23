//! Transistors worked out by hand from the rules of the package format page.

use siliconcraft_geometry::Rect;
use siliconcraft_pdk::{LayerId, Technology};

use super::deck::*;
use super::{TestResult, faults, on_layer, rect, rectangles};
use crate::{GeneratedCell, MosParams, Nmos, ParamValue, PinIsland, Refusal, generators, nmos, pmos};

fn pin(cell: &GeneratedCell, name: &str) -> Vec<Rect> {
    let pin = cell.pins.iter().find(|pin| pin.name == name).unwrap();
    pin.islands.iter().map(|island| island.area).collect()
}

/// Every island points at its own shape, and nothing else is wrong with the cell.
fn check(technology: &Technology, cell: &GeneratedCell) {
    let shapes = rectangles(cell);
    assert_eq!(faults(technology, &shapes), Vec::<String>::new());
    for PinIsland { shape, layer, area } in cell.pins.iter().flat_map(|pin| &pin.islands) {
        assert_eq!(shapes[*shape], (*layer, *area));
    }
    let keys: Vec<_> = shapes.iter().map(|(layer, r)| (*layer, r.min.y, r.min.x, r.max.y, r.max.x)).collect();
    assert!(keys.is_sorted());
}

fn device_shapes() -> Vec<(LayerId, Rect)> {
    vec![
        (ACTIVE, rect(-140, 0, 240, 300)),
        (GATE, rect(0, -65, 100, 365)),
        (GATE, rect(0, 365, 100, 465)),
        (NPLUS, rect(-170, -30, 270, 330)),
        (CONTACT, rect(-95, 70, -45, 120)),
        (CONTACT, rect(145, 70, 195, 120)),
        (CONTACT, rect(-95, 180, -45, 230)),
        (CONTACT, rect(145, 180, 195, 230)),
        (CONTACT, rect(25, 390, 75, 440)),
        (METAL1, rect(-105, 5, -35, 295)),
        (METAL1, rect(135, 5, 205, 295)),
        (METAL1, rect(15, 380, 85, 670)),
    ]
}

#[test]
fn one_finger_matches_the_drawing_worked_by_hand() -> TestResult {
    let technology = page_deck();
    let cell = nmos(&technology, &nmos_params(300, 100, 1, 1, false))?;
    assert_eq!(rectangles(&cell), device_shapes());
    assert_eq!([pin(&cell, "d"), pin(&cell, "g"), pin(&cell, "s")], [[rect(135, 5, 205, 295)], [rect(15, 380, 85, 670)], [rect(-105, 5, -35, 295)]]);
    assert_eq!(cell.pins.iter().map(|pin| pin.name.as_str()).collect::<Vec<_>>(), ["d", "g", "s", "b"]);
    assert!(pin(&cell, "b").is_empty(), "without a tap the bulk has no contact");
    assert_eq!((cell.source.generator.as_str(), cell.source.version, &cell.source.pdk), ("nmos", 1, &technology.lock));
    assert_eq!(cell.bounding_box()?, rect(-170, -65, 270, 670));
    check(&technology, &cell);

    let cell = nmos(&technology, &nmos_params(300, 100, 1, 1, true))?;
    let mut expected = device_shapes();
    expected.extend([
        (ACTIVE, rect(-140, -220, 240, -120)),
        (PPLUS, rect(-170, -250, 270, -90)),
        (CONTACT, rect(-85, -195, -35, -145)),
        (CONTACT, rect(25, -195, 75, -145)),
        (CONTACT, rect(135, -195, 185, -145)),
        (METAL1, rect(-140, -220, 240, -120)),
    ]);
    expected.sort_by_key(|(layer, r)| (*layer, r.min.y, r.min.x));
    assert_eq!(rectangles(&cell), expected);
    assert_eq!(expected.len(), 18);
    assert_eq!(pin(&cell, "b"), [rect(-140, -220, 240, -120)]);
    check(&technology, &cell);
    Ok(())
}

#[test]
fn fingers_share_diffusion_and_straps_join_their_strips() -> TestResult {
    let technology = page_deck();
    let two = nmos(&technology, &nmos_params(300, 100, 2, 1, true))?;
    assert_eq!(two.shapes.len(), 27);
    assert_eq!(pin(&two, "s"), [rect(-105, -135, 445, -65)]);
    assert_eq!(pin(&two, "d"), [rect(135, 5, 205, 295)]);
    assert_eq!(pin(&two, "g"), [rect(25, 380, 315, 450)]);
    assert_eq!(pin(&two, "b"), [rect(-140, -305, 480, -205)]);
    assert_eq!(on_layer(&two, ACTIVE), [rect(-140, -305, 480, -205), rect(-140, 0, 480, 300)]);
    check(&technology, &two);

    let three = nmos(&technology, &nmos_params(300, 100, 3, 1, true))?;
    assert_eq!(three.shapes.len(), 37);
    assert_eq!(pin(&three, "s"), [rect(-105, -135, 445, -65)]);
    assert_eq!(pin(&three, "d"), [rect(135, 365, 685, 435)]);
    assert_eq!(pin(&three, "g"), [rect(35, 505, 545, 575)]);
    assert_eq!(pin(&three, "b"), [rect(-140, -305, 720, -205)]);
    // The bar has to clear the drain strap.
    assert_eq!(on_layer(&three, GATE).last(), Some(&rect(0, 490, 580, 590)));
    check(&technology, &three);
    Ok(())
}

#[test]
fn units_of_a_multiplier_stay_separate_and_the_pins_say_so() -> TestResult {
    let technology = page_deck();
    let params = nmos_params(300, 100, 1, 2, true);
    let cell = nmos(&technology, &params)?;
    assert_eq!(cell.shapes.len(), 34);
    assert_eq!(pin(&cell, "d"), [rect(135, 5, 205, 295), rect(635, 5, 705, 295)]);
    assert_eq!(pin(&cell, "g"), [rect(15, 380, 85, 670), rect(515, 380, 585, 670)]);
    assert_eq!(pin(&cell, "s"), [rect(-105, 5, -35, 295), rect(395, 5, 465, 295)]);
    assert_eq!(pin(&cell, "b"), [rect(-140, -220, 740, -120)]);
    check(&technology, &cell);
    assert_eq!(params.total_width(), Ok(600));
    assert_eq!(nmos_params(300, 100, 4, 2, true).total_width(), Ok(2400));
    let widest = MosParams { finger_width: i64::MAX, fingers: u32::MAX, multiplier: u32::MAX, ..params };
    assert_eq!(widest.total_width(), Err(Refusal::overflow("pcell::MosParams::total_width")));
    Ok(())
}

#[test]
fn a_pmos_gets_its_well_and_marker_around_device_and_tap() -> TestResult {
    let technology = page_deck();
    let cell = pmos(&technology, &pmos_params(300, 150))?;
    assert_eq!(cell.shapes.len(), 21);
    for (layer, shapes) in [
        (GATE, vec![rect(0, -65, 150, 365), rect(0, 365, 150, 465)]),
        (PPLUS, vec![rect(-170, -30, 320, 330)]),
        (NPLUS, vec![rect(-170, -250, 320, -90)]),
        (NWELL, vec![rect(-240, -320, 390, 400)]),
        (LOW_VT, vec![rect(-180, -260, 330, 465)]),
    ] {
        assert_eq!(on_layer(&cell, layer), shapes, "{layer:?}");
    }
    assert_eq!(cell.source.generator, "pmos");
    check(&technology, &cell);
    Ok(())
}

#[test]
fn a_spare_grid_step_goes_right_or_up() -> TestResult {
    let technology = page_deck();
    let cell = nmos(&technology, &nmos_params(305, 105, 1, 1, true))?;
    assert_eq!(on_layer(&cell, ACTIVE), [rect(-140, -220, 245, -120), rect(-140, 0, 245, 305)]);
    assert_eq!(pin(&cell, "g"), [rect(15, 385, 85, 675)]);
    assert_eq!(pin(&cell, "d"), [rect(140, 5, 210, 295)]);
    assert!(on_layer(&cell, CONTACT).contains(&rect(25, 395, 75, 445)));
    check(&technology, &cell);
    Ok(())
}

/// Metal spacing sets the distance between the columns when the gate between them is short.
#[test]
fn metal_spacing_widens_the_diffusion_beside_a_short_gate() -> TestResult {
    let technology = with_rule(page_deck(), "M1.space", spacing(METAL1, METAL1, 200));
    let cell = nmos(&technology, &nmos_params(300, 100, 1, 1, false))?;
    assert_eq!(on_layer(&cell, ACTIVE), [rect(-170, 0, 270, 300)]);
    check(&technology, &cell);
    Ok(())
}

/// Two minimum widths that no other rule covers: a diffusion wider than the regions need, and a gate
/// wider than the finger is long.
#[test]
fn large_minimum_widths_stretch_the_cell_instead_of_refusing_it() -> TestResult {
    let mut technology = with_rule(page_deck(), "active.width", width(ACTIVE, 300));
    for id in ["active.over_gate", "gate.space", "M1.space"] {
        technology.rules.retain(|rule| rule.id != id);
    }
    technology.rules.extend([rule("gate.space", spacing(GATE, GATE, 5)), rule("M1.space", spacing(METAL1, METAL1, 5))]);
    technology = with_rule(technology, "contact.gate_space", allowed(spacing(CONTACT, GATE, 5)));
    technology = with_rule(technology, "contact.in_active", allowed(enclosure(CONTACT, ACTIVE, 5)));
    let cell = nmos(&technology, &nmos_params(300, 100, 1, 1, false))?;
    assert_eq!(on_layer(&cell, ACTIVE), [rect(-100, 0, 200, 300)]);
    check(&technology, &cell);

    let mut technology = with_rule(page_deck(), "gate.width", width(GATE, 600));
    technology = with_rule(technology, "gate.end_cap", extension(GATE, ACTIVE, 5));
    let cell = nmos(&technology, &nmos_params(200, 600, 2, 1, false))?;
    assert_eq!(on_layer(&cell, GATE), [rect(0, -5, 600, 595), rect(740, -5, 1340, 595), rect(0, 595, 1340, 1195)]);
    check(&technology, &cell);
    Ok(())
}

/// Implants, wells and markers grow in height for their minimum area, evenly to both sides.
#[test]
fn a_large_minimum_area_makes_the_covers_taller() -> TestResult {
    let mut technology = with_rule(page_deck(), "pplus.area", area(PPLUS, 200_000));
    technology.rules.extend([rule("nwell.area", area(NWELL, 630_000)), rule("low_vt.area", area(LOW_VT, 510_000))]);
    let cell = pmos(&technology, &MosParams { bulk_contact: false, ..pmos_params(300, 150) })?;
    // At widths of 490, 630 and 510 these areas need heights of 410, 1000 and 1000.
    for (layer, shape) in [(PPLUS, rect(-170, -55, 320, 355)), (NWELL, rect(-240, -350, 390, 650)), (LOW_VT, rect(-180, -300, 330, 700))] {
        assert_eq!(on_layer(&cell, layer), [shape], "{layer:?}");
    }
    check(&technology, &cell);
    Ok(())
}

#[test]
fn a_tap_grows_past_a_row_that_is_too_short_for_its_contact() -> TestResult {
    let mut technology = page_deck();
    technology.vias.push(via("tap_contact", [ACTIVE, CONTACT, METAL1], 500, 60));
    technology.devices[0].layout.as_mut().unwrap().bulk_tap.as_mut().unwrap().via = "tap_contact".to_owned();
    let cell = nmos(&technology, &nmos_params(300, 100, 1, 1, true))?;
    assert_eq!(pin(&cell, "b"), [rect(-220, -660, 320, -120)]);
    assert!(on_layer(&cell, CONTACT).contains(&rect(-200, -640, 300, -140)));
    check(&technology, &cell);
    Ok(())
}

/// The names come from the package and the roles from their positions.
#[test]
fn pins_take_the_devices_terminal_names_by_position() -> TestResult {
    let mut technology = page_deck();
    technology.devices[0].terminals = ["D", "gate", "s", "bulk"].map(str::to_owned).into();
    let cell = nmos(&technology, &nmos_params(300, 100, 1, 1, true))?;
    let pins: Vec<_> = cell.pins.iter().map(|pin| (pin.name.as_str(), pin.islands[0].area)).collect();
    let expected = [rect(135, 5, 205, 295), rect(15, 380, 85, 670), rect(-105, 5, -35, 295), rect(-140, -220, 240, -120)];
    assert_eq!(pins, ["D", "gate", "s", "bulk"].into_iter().zip(expected).collect::<Vec<_>>());
    Ok(())
}

/// No rule separates the tap's implant from the gate here. The tap group still stays clear of the end
/// of the gate as a whole, and every declared rule would pass if it didn't.
#[test]
fn a_tap_stays_off_the_gate_without_a_rule_between_them() -> TestResult {
    let mut technology = page_deck();
    technology = with_rule(technology, "pplus.active_space", spacing(PPLUS, ACTIVE, 30));
    technology = with_rule(technology, "nplus.of_active", enclosure(ACTIVE, NPLUS, 30));
    technology.vias.push(via("tap_contact", [TAP, CONTACT, METAL1], 50, 60));
    let tap = technology.devices[0].layout.as_mut().unwrap().bulk_tap.as_mut().unwrap();
    (tap.active, tap.via) = (TAP, "tap_contact".to_owned());
    technology.rules.extend([
        rule("tap.width", width(TAP, 100)),
        rule("tap.active_space", spacing(TAP, ACTIVE, 20)),
        rule("tap.gate_space", spacing(TAP, GATE, 5)),
        rule("tap.nplus_space", spacing(TAP, NPLUS, 10)),
        rule("tap.contact", allowed(enclosure(CONTACT, TAP, 20))),
        rule("tap.in_pplus", enclosure(TAP, PPLUS, 40)),
    ]);
    let cell = nmos(&technology, &nmos_params(300, 100, 1, 1, true))?;
    let [implant] = on_layer(&cell, PPLUS)[..] else { panic!("one tap implant") };
    let gate = on_layer(&cell, GATE)[0];
    assert_eq!((implant.max.y, gate.min.y), (-65, -65));
    check(&technology, &cell);
    Ok(())
}

#[test]
fn every_rule_is_reported_once_and_in_order() -> TestResult {
    use siliconcraft_pdk::DesignRule;
    let mut technology = page_deck();
    technology.rules.insert(3, rule("antenna", DesignRule::Unsupported { description: "gate area to metal area".to_owned() }));
    technology.rules.push(rule("fill", DesignRule::Density { layer: METAL1, min_percent: 20, max_percent: 80, window: 1000 }));
    let report = nmos(&technology, &nmos_params(300, 100, 1, 1, true))?.rules;
    assert_eq!(report.not_drawn, ["nwell.width", "nwell.of_active", "low_vt.width", "low_vt.of_active"]);
    assert_eq!(report.unchecked.iter().map(|rule| rule.id.as_str()).collect::<Vec<_>>(), ["antenna", "contact.landing", "fill"]);
    assert!(report.unchecked[0].reason.contains("gate area to metal area"));
    let named: Vec<_> = report.unchecked.iter().map(|rule| &rule.id).chain(&report.not_drawn).collect();
    let rest: Vec<_> = technology.rules.iter().map(|rule| &rule.id).filter(|id| !named.contains(id)).collect();
    assert_eq!(report.measured.iter().collect::<Vec<_>>(), rest);
    let without_tap = nmos(&technology, &nmos_params(300, 100, 1, 1, false))?.rules;
    assert!(without_tap.not_drawn.contains(&"pplus.width".to_owned()));
    Ok(())
}

#[test]
fn the_same_input_gives_the_same_cell_however_the_package_is_ordered() -> TestResult {
    let technology = page_deck();
    let params = nmos_params(300, 100, 3, 2, true);
    let cell = nmos(&technology, &params)?;
    assert_eq!(nmos(&technology, &params)?, cell);
    let mut shuffled = technology.clone();
    shuffled.rules.reverse();
    shuffled.vias.reverse();
    shuffled.devices.reverse();
    let other = nmos(&shuffled, &params)?;
    assert_eq!((&other.shapes, &other.pins, &other.source), (&cell.shapes, &cell.pins, &cell.source));

    let names: Vec<_> = generators().iter().map(|generator| (generator.name(), generator.version())).collect();
    assert_eq!(names, [("nmos", 1), ("pmos", 1), ("via_array", 1), ("guard_ring", 1)]);
    let values = [
        ("length".to_owned(), ParamValue::Length(100)),
        ("device".to_owned(), ParamValue::Text("nmos_core".to_owned())),
        ("finger_width".to_owned(), ParamValue::Length(300)),
    ];
    let by_name = crate::Generator::generate(&Nmos, &technology, &values)?;
    assert_eq!(by_name, nmos(&technology, &nmos_params(300, 100, 1, 1, true))?, "the defaults are one finger, one unit and a tap");
    Ok(())
}
