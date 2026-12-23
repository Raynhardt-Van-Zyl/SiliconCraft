//! Guard rings.

use std::cell::Cell;

use proptest::prelude::*;
use siliconcraft_geometry::{Coord, Rect};
use siliconcraft_pdk::{DesignRule, LayerId, Technology};

use super::checker::Checker;
use super::deck::*;
use super::properties::{legal_cell, on_decks};
use super::{TestResult, faults, invalid, on_layer, rect, rectangles, unsupported};
use crate::{Allowed, Generator, GuardRing, ParamValue, guard_ring, nmos, pmos};

#[test]
fn a_ring_repeats_the_devices_bulk_tap_around_the_area() -> TestResult {
    let technology = page_deck();
    let around = rect(0, 0, 1000, 600);
    let ring = guard_ring(&technology, "nmos_core", around, 100)?;
    assert_eq!(ring.shapes.len(), 52);
    let band = [rect(-220, -220, 1220, -120), rect(-220, -120, -120, 720), rect(1120, -120, 1220, 720), rect(-220, 720, 1220, 820)];
    assert_eq!(on_layer(&ring, ACTIVE), band);
    assert_eq!(on_layer(&ring, METAL1), band);
    let implant = [rect(-250, -250, 1250, -90), rect(-250, -90, -90, 690), rect(1090, -90, 1250, 690), rect(-250, 690, 1250, 850)];
    assert_eq!(on_layer(&ring, PPLUS), implant);
    let cuts = on_layer(&ring, CONTACT);
    let bottom: Vec<_> = cuts.iter().filter(|cut| cut.min.y == -195).map(|cut| cut.min.x).collect();
    assert_eq!(bottom, [-195, -75, 35, 145, 255, 365, 475, 585, 695, 805, 915, 1025, 1145]);
    let left: Vec<_> = cuts.iter().filter(|cut| cut.min.x == -195).map(|cut| cut.min.y).collect();
    assert_eq!(left, [-195, -55, 55, 165, 275, 385, 495, 605, 745]);
    assert_eq!(cuts.len(), 40);
    let [bulk] = &ring.pins[..] else { panic!("one pin") };
    assert_eq!((bulk.name.as_str(), bulk.islands.len(), bulk.islands[0].area), ("b", 1, band[0]));
    assert_eq!(rectangles(&ring)[bulk.islands[0].shape], (METAL1, band[0]));
    assert_eq!(faults(&technology, &rectangles(&ring)), Vec::<String>::new());

    let ring = guard_ring(&technology, "pmos_low_vt", around, 100)?;
    assert_eq!(ring.shapes.len(), 53);
    assert_eq!(on_layer(&ring, NWELL), [rect(-320, -320, 1320, 920)]);
    assert_eq!(on_layer(&ring, NPLUS), implant);
    assert!(on_layer(&ring, LOW_VT).is_empty());
    assert_eq!(faults(&technology, &rectangles(&ring)), Vec::<String>::new());
    Ok(())
}

/// The cuts sit 25 nm inside the band, so the band itself may come that much closer than they may.
#[test]
fn a_wide_contact_spacing_moves_the_whole_ring_out() -> TestResult {
    let technology = with_rule(page_deck(), "contact.gate_space", spacing(CONTACT, GATE, 400));
    let ring = guard_ring(&technology, "nmos_core", rect(0, 0, 1000, 600), 100)?;
    assert_eq!(on_layer(&ring, ACTIVE)[0], rect(-475, -475, 1475, -375));
    assert!(on_layer(&ring, CONTACT).contains(&rect(-450, -450, -400, -400)));
    Ok(())
}

/// The contacts inside the ring may be cuts of another via on the same layer, with a wider spacing than
/// the tap's own.
#[test]
fn the_cut_spacing_of_every_via_on_the_layer_moves_the_ring_out() -> TestResult {
    let mut technology = page_deck();
    technology.vias.push(via("sparse_contact", [ACTIVE, CONTACT, METAL1], 50, 398));
    technology.devices[0].layout.as_mut().unwrap().source_drain_via = "sparse_contact".to_owned();
    let around = rect(0, 0, 1000, 600);
    let ring = guard_ring(&technology, "nmos_core", around, 100)?;
    let nearest = on_layer(&ring, CONTACT).iter().map(|cut| gap(&around, cut)).min().unwrap();
    assert_eq!(nearest, 400, "398 nm is drawn as 400 nm");
    assert_eq!(on_layer(&ring, ACTIVE)[0], rect(-475, -475, 1475, -375));
    assert_eq!(faults(&technology, &rectangles(&ring)), Vec::<String>::new());
    let transistor = nmos(&technology, &nmos_params(300, 100, 1, 1, false))?;
    let ring_cuts = on_layer(&guard_ring(&technology, "nmos_core", transistor.bounding_box()?, 100)?, CONTACT);
    assert!(on_layer(&transistor, CONTACT).iter().all(|inside| ring_cuts.iter().all(|cut| gap(inside, cut) >= 398)));
    // The ring's own contacts keep the pitch of the tap's via.
    assert_eq!(on_layer(&ring, CONTACT)[2].min.x - on_layer(&ring, CONTACT)[1].max.x, 60);
    Ok(())
}

/// The implant grows outwards to its minimum width, and past the metal and the contacts if the package asks
/// for it.
#[test]
fn the_implant_of_a_ring_covers_what_the_rules_ask_for() -> TestResult {
    let around = rect(0, 0, 1000, 600);
    let implant = |technology: &Technology| -> crate::Result<[Rect; 2]> {
        let ring = guard_ring(technology, "nmos_core", around, 100)?;
        assert_eq!(faults(technology, &rectangles(&ring)), Vec::<String>::new());
        let bands = on_layer(&ring, PPLUS);
        Ok([bands[0], bands[1]])
    };
    let wide = with_rule(page_deck(), "pplus.width", width(PPLUS, 300));
    assert_eq!(implant(&wide)?, [rect(-390, -390, 1390, -90), rect(-390, -90, -90, 690)]);
    let metal = with_rule(page_deck(), "M1.in_pplus", enclosure(METAL1, PPLUS, 55));
    assert_eq!(implant(&metal)?, [rect(-290, -290, 1290, -80), rect(-290, -80, -80, 680)]);
    // The contacts sit 25 nm inside the band.
    let contact = with_rule(page_deck(), "contact.in_pplus", enclosure(CONTACT, PPLUS, 90));
    assert_eq!(implant(&contact)?, [rect(-310, -310, 1310, -80), rect(-310, -80, -80, 680)]);
    Ok(())
}

#[test]
fn a_ring_around_a_transistor_keeps_every_rule() -> TestResult {
    let technology = page_deck();
    for (device, cell) in
        [("nmos_core", nmos(&technology, &nmos_params(300, 100, 3, 2, true))?), ("pmos_low_vt", pmos(&technology, &pmos_params(300, 150))?)]
    {
        let ring = guard_ring(&technology, device, cell.bounding_box()?, 100)?;
        let mut shapes = rectangles(&cell);
        shapes.extend(rectangles(&ring));
        // The ring's well covers the transistor's, which is the point, so merge the two before checking.
        let inside = on_layer(&cell, NWELL);
        shapes.retain(|(layer, area)| *layer != NWELL || !inside.contains(area));
        assert_eq!(faults(&technology, &shapes), Vec::<String>::new(), "{device}");
        let both: Vec<_> = rectangles(&cell).into_iter().chain(rectangles(&ring)).collect();
        assert_eq!(Checker::new(&both).islands(NWELL), usize::from(!inside.is_empty()));
        assert!(
            on_layer(&ring, NWELL).iter().all(|well| inside.iter().all(|area| well.contains(area.min).unwrap() && well.contains(area.max).unwrap()))
        );
    }
    Ok(())
}

#[test]
fn bad_rings_are_refused_by_name() -> TestResult {
    let technology = page_deck();
    let around = rect(0, 0, 1000, 600);
    let ring = |width: Coord| guard_ring(&technology, "nmos_core", around, width);
    // The tap's active has to be 100 wide, and one contact with its enclosure needs only 90.
    let reason = invalid(ring(95));
    assert!(reason.contains("ring_width must be at least 100 nm in steps of 5 nm, not 95"), "{reason}");
    assert!(invalid(ring(102)).contains("not 102"));
    for area in [rect(0, 0, 0, 10), rect(10, 0, 0, 10)] {
        assert!(invalid(guard_ring(&technology, "nmos_core", area, 100)).contains("positive width and height"));
    }
    assert!(invalid(guard_ring(&technology, "nmos_core", rect(1, 0, 10, 10), 100)).contains("5 nm manufacturing grid"));
    let edge = rect(i64::MAX - 107, 0, i64::MAX - 2, 10);
    assert_eq!(guard_ring(&technology, "nmos_core", edge, 100), Err(crate::Refusal::overflow("pcell::guard_ring")));
    assert!(invalid(guard_ring(&technology, "none", around, 100)).contains("unknown device \"none\""));
    assert!(invalid(guard_ring(&technology, "gate_resistor", around, 100)).contains("not a MOS transistor"));
    let mut without_tap = technology.clone();
    without_tap.devices[0].layout.as_mut().unwrap().bulk_tap = None;
    let reason = unsupported(guard_ring(&without_tap, "nmos_core", around, 100));
    assert!(reason.contains("\"nmos_core\" declares no bulk_tap"), "{reason}");

    let mut wrong_tap = technology.clone();
    wrong_tap.devices[0].layout.as_mut().unwrap().bulk_tap.as_mut().unwrap().via = "gate_contact".to_owned();
    let reason = unsupported(guard_ring(&wrong_tap, "nmos_core", around, 100));
    assert!(reason.contains("bulk_tap.via \"gate_contact\", which starts on \"gate\" (ID 2), not on \"active\" (ID 1)"), "{reason}");

    let mut bare = technology.clone();
    bare.rules.retain(|rule| rule.id == "M1.width");
    let reason = unsupported(guard_ring(&bare, "pmos_low_vt", around, 100));
    assert_eq!(reason.matches("min_width of").count(), 3, "{reason}");
    assert_eq!(reason.matches("min_spacing of").count(), 7, "{reason}");
    assert_eq!(reason.matches("min_enclosure of").count(), 4, "{reason}");
    Ok(())
}

fn declared(technology: &Technology, a: LayerId, b: LayerId) -> Coord {
    let gaps = technology.rules.iter().filter_map(|rule| match rule.rule {
        DesignRule::MinSpacing { layer, other, spacing, .. } if [(a, b), (b, a)].contains(&(layer, other.unwrap_or(layer))) => Some(spacing),
        _ => None,
    });
    gaps.max().unwrap_or(0)
}

fn gap(a: &Rect, b: &Rect) -> Coord {
    [b.min.x - a.max.x, a.min.x - b.max.x, b.min.y - a.max.y, a.min.y - b.max.y].into_iter().max().unwrap()
}

#[test]
fn rings_are_closed_contacted_in_the_corners_and_clear_of_their_content() {
    let counts = Cell::default();
    on_decks(|mut dice| {
        let mut technology = with_meanings(random_deck(&mut dice), Drawn::Ring, &mut dice);
        // Judged on their own below: a ring too small for these is refused, and rightly so.
        technology.rules.retain(|rule| !matches!(rule.rule, DesignRule::MinArea { .. }));
        let grid = technology.grid;
        // A contact that the area inside may hold, on the cut layer of the tap.
        let tap_cut = technology.via("t")?.cut;
        technology.vias.push(via("sparse", [ACTIVE, tap_cut, METAL1], 2 * grid, dice.roll(1, 300)));
        let values = [("device".to_owned(), ParamValue::Text("x".to_owned()))];
        let Allowed::Length { min, step, .. } = GuardRing.parameters(&technology, &values)?[3].allowed else { panic!("a length") };
        let width = min + dice.roll(0, 25) * step;
        let mut steps = |low, high| dice.roll(low, high) * grid;
        let (x, y) = (steps(-90, 90), steps(-90, 90));
        // From a single grid step.
        let around = rect(x, y, x + steps(1, 60), y + steps(1, 60));
        if min > step {
            let refusal = invalid(guard_ring(&technology, "x", around, min - step));
            prop_assert!(refusal.contains(&format!("at least {min} nm")), "{}", refusal);
        }
        let ring = legal_cell(&technology, &counts, || guard_ring(&technology, "x", around, width))?;

        let tap = technology.devices[0].layout.as_ref().unwrap().bulk_tap.clone().unwrap();
        let via = technology.via(&tap.via)?.clone();
        let checker = Checker::new(&rectangles(&ring));
        prop_assert_eq!([tap.active, METAL1].map(|layer| checker.islands(layer)), [1, 1]);
        prop_assert_eq!(on_layer(&ring, tap.active), on_layer(&ring, METAL1));
        prop_assert_eq!(ring.pins[0].islands.len(), 1);
        let bounds = on_layer(&ring, METAL1).into_iter().reduce(|a, b| a.union(&b).unwrap()).unwrap();
        // Closed: the band reaches all four corners and leaves no gap on any side.
        let area: i128 = on_layer(&ring, METAL1).iter().map(|side| side.area().unwrap()).sum();
        let (long, tall) = (i128::from(bounds.max.x - bounds.min.x), i128::from(bounds.max.y - bounds.min.y));
        let band = i128::from(width);
        prop_assert_eq!(area, long * tall - (long - 2 * band) * (tall - 2 * band));
        let cuts = on_layer(&ring, via.cut);
        for (x, y) in [
            (bounds.min.x, bounds.min.y),
            (bounds.max.x - width, bounds.min.y),
            (bounds.min.x, bounds.max.y - width),
            (bounds.max.x - width, bounds.max.y - width),
        ] {
            prop_assert!(cuts.iter().any(|cut| cut.min.x >= x && cut.max.x <= x + width && cut.min.y >= y && cut.max.y <= y + width));
        }
        // No side is left without contacts for longer than two more would need.
        let bottom: Vec<_> = cuts.iter().filter(|cut| cut.min.y == cuts[0].min.y).collect();
        let largest = bottom.windows(2).map(|pair| pair[1].min.x - pair[0].max.x).max().unwrap();
        let pitch = via.cut_size + (declared(&technology, via.cut, via.cut).max(via.cut_spacing) + grid - 1) / grid * grid;
        prop_assert!(largest < 2 * pitch, "a gap of {largest} between contacts {pitch} apart");

        // Whatever fills the area inside keeps its distance on every layer, except to the well.
        for (layer, shape) in rectangles(&ring).iter().filter(|(layer, _)| *layer != NWELL) {
            for other in &technology.layers {
                let cuts = technology.vias.iter().filter(|via| [via.cut; 2] == [other.id, *layer]).map(|via| via.cut_spacing).max();
                let least = declared(&technology, other.id, *layer).max(cuts.unwrap_or(0));
                prop_assert!(gap(&around, shape) >= least, "{} is {} from {layer:?}, less than {least}", other.name, gap(&around, shape));
            }
        }
        Ok(())
    });
    // The only two layers of a ring that a spacing rule names are the tap's implant and active, which overlap.
    let [apart, rest @ ..] = counts.get();
    assert!(apart == 0 && rest.iter().all(|&count| count > 350), "{counts:?}");
}
