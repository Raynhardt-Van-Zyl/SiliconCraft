//! Random processes and sizes. Every cell has to pass the independent checker, and its pins have to
//! name the nets that a flood fill finds.

use std::cell::Cell;
use std::collections::BTreeSet;

use proptest::prelude::*;
use proptest::test_runner::TestRunner;
use siliconcraft_geometry::Rect;
use siliconcraft_pdk::{DeviceDef, DeviceKind, LayerId, Technology};

use super::checker::{Checker, faults};
use super::connect::Nets;
use super::deck::*;
use super::{on_layer, rect, rectangles};
use crate::{Allowed, GeneratedCell, Generator, MosParams, Nmos, ParamValue, Pmos, Refusal, nmos, pmos};

pub fn rolls() -> impl Strategy<Value = Vec<u32>> {
    prop::collection::vec(0..1_000_000_u32, 220)
}

/// The device of a random deck, and its generator.
fn generator(device: &DeviceDef) -> &'static dyn Generator {
    if device.kind == DeviceKind::Pmos { &Pmos } else { &Nmos }
}

/// Sizes at or a few grid steps above the least the generator says it accepts.
fn random_params(dice: &mut Dice, technology: &Technology) -> MosParams {
    let device = &technology.devices[0];
    let values = [("device".to_owned(), ParamValue::Text("x".to_owned()))];
    let definitions = generator(device).parameters(technology, &values).unwrap();
    let mut length = |name: &str, steps| {
        let definition = definitions.iter().find(|definition| definition.name == name).unwrap();
        let Allowed::Length { min, max: None, step } = definition.allowed else { panic!("{definition:?}") };
        min + dice.roll(0, steps) * step
    };
    let (finger_width, length) = (length("finger_width", 30), length("length", 15));
    MosParams {
        device: "x".to_owned(),
        finger_width,
        length,
        fingers: dice.roll(1, 5) as u32,
        multiplier: dice.roll(1, 3) as u32,
        bulk_contact: dice.chance(60),
    }
}

fn draw(technology: &Technology, params: &MosParams) -> crate::Result<GeneratedCell> {
    if technology.devices[0].kind == DeviceKind::Pmos { pmos(technology, params) } else { nmos(technology, params) }
}

/// The gate crosses the diffusion in exactly the channels asked for, at one pitch within a unit.
fn check_channels(cell: &GeneratedCell, params: &MosParams) {
    let gates = on_layer(cell, GATE);
    let mut channels: Vec<Rect> = Vec::new();
    for active in on_layer(cell, ACTIVE) {
        for gate in &gates {
            let (x0, y0) = (active.min.x.max(gate.min.x), active.min.y.max(gate.min.y));
            let (x1, y1) = (active.max.x.min(gate.max.x), active.max.y.min(gate.max.y));
            if x0 < x1 && y0 < y1 {
                channels.push(rect(x0, y0, x1, y1));
            }
        }
    }
    assert_eq!(channels.len(), (params.fingers * params.multiplier) as usize);
    assert!(channels.iter().all(|c| c.max.x - c.min.x == params.length && c.min.y == 0 && c.max.y == params.finger_width));
    assert!(channels.contains(&rect(0, 0, params.length, params.finger_width)));
}

/// Every pin island is a net of its own, the nets have the roles the pins claim, and nothing that
/// conducts is left without a pin.
fn check_pins(technology: &Technology, cell: &GeneratedCell, params: &MosParams) {
    let layout = technology.devices[0].layout.as_ref().unwrap();
    let tap = layout.bulk_tap.as_ref().unwrap().active;
    let nets = Nets::of(cell, &[ACTIVE, tap], GATE, METAL1, &[CONTACT, GATE_CUT, TAP_CUT]);
    let units = params.multiplier as usize;
    let [drain, gate, source, bulk] = &cell.pins[..] else { panic!("four pins") };
    assert_eq!([drain, gate, source, bulk].map(|pin| pin.islands.len()), [units, units, units, usize::from(params.bulk_contact)]);

    let net = |island: &crate::PinIsland| nets.at(METAL1, &island.area);
    let all: BTreeSet<_> = cell.pins.iter().flat_map(|pin| &pin.islands).map(net).collect();
    assert_eq!(all.len(), 3 * units + usize::from(params.bulk_contact), "two pins share a net");
    assert_eq!(nets.count(), all.len(), "a net has no pin");

    // The first region of each unit is a source, and the next one, across the first gate, a drain.
    let mut diffusions: Vec<_> = on_layer(cell, ACTIVE).into_iter().filter(|active| active.min.y == 0).collect();
    diffusions.sort_by_key(|active| active.min.x);
    assert_eq!(diffusions.len(), units);
    for (unit, active) in diffusions.iter().enumerate() {
        let region = -on_layer(cell, ACTIVE).iter().filter(|active| active.min.y == 0).map(|active| active.min.x).min().unwrap();
        let start = active.min.x + region;
        let slice = |x: i64| rect(x, 0, x + 1, 1);
        assert_eq!(nets.at(ACTIVE, &slice(active.min.x)), net(&source.islands[unit]));
        assert_eq!(nets.at(GATE, &slice(start)), net(&gate.islands[unit]));
        assert_eq!(nets.at(ACTIVE, &slice(start + params.length)), net(&drain.islands[unit]));
    }
    if let [island] = &bulk.islands[..] {
        let below = on_layer(cell, tap).into_iter().find(|area| area.max.y <= 0).unwrap();
        assert_eq!(nets.at(tap, &below), net(island));
    }
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(700))]

    /// A complete ordinary rule deck always gives a cell, and the cell is legal. A mistake in the
    /// drawing can only show up here as a refusal by the final measurement.
    #[test]
    fn ordinary_decks_always_give_a_legal_transistor(rolls in rolls()) {
        let mut dice = Dice::new(rolls);
        let technology = random_deck(&mut dice);
        let params = random_params(&mut dice, &technology);
        let cell = match draw(&technology, &params) {
            Ok(cell) => cell,
            Err(refusal) => return Err(TestCaseError::fail(format!("{refusal}\n{params:?}"))),
        };
        prop_assert_eq!(faults(&technology, &rectangles(&cell)), Vec::<String>::new());
        check_channels(&cell, &params);
        check_pins(&technology, &cell, &params);
        prop_assert!(cell.rules.unchecked.is_empty());
        prop_assert_eq!(cell.rules.measured.len() + cell.rules.not_drawn.len(), technology.rules.len());
    }
}

/// Rules that the construction never planned for end in a legal cell or in a refusal that names one.
#[test]
fn unusual_rules_give_a_legal_cell_or_a_refusal_that_names_the_rule() {
    let (drawn, refused) = (Cell::new(0), Cell::new(0));
    let mut runner = TestRunner::new(ProptestConfig { cases: 700, failure_persistence: None, ..ProptestConfig::default() });
    runner
        .run(&rolls(), |rolls| {
            let mut dice = Dice::new(rolls);
            let mut technology = random_deck(&mut dice);
            let params = random_params(&mut dice, &technology);
            for index in 0..dice.roll(1, 3) {
                let odd = odd_rule(&mut dice, technology.grid);
                technology.rules.push(rule(&format!("odd{index}"), odd));
            }
            match draw(&technology, &params) {
                Ok(cell) => {
                    drawn.set(drawn.get() + 1);
                    prop_assert_eq!(faults(&technology, &rectangles(&cell)), Vec::<String>::new());
                    check_pins(&technology, &cell, &params);
                }
                // A stricter enclosure can also need a wider finger than the ordinary deck did.
                Err(Refusal::Invalid { reason, .. }) => prop_assert!(reason.contains("finger_width must be at least"), "{}", reason),
                Err(Refusal::Unsupported { reason, .. }) => {
                    refused.set(refused.get() + 1);
                    prop_assert!(reason.contains("the cell would break rule \""), "{}", reason);
                }
                Err(other) => return Err(TestCaseError::fail(other.to_string())),
            }
            Ok(())
        })
        .unwrap();
    assert!(drawn.get() > 50 && refused.get() > 50, "{} drawn and {} refused", drawn.get(), refused.get());
}

/// The three wells or implants of a cell are one shape each, so nothing depends on an undeclared
/// spacing between them.
#[test]
fn covers_are_single_shapes_however_many_units_there_are() -> super::TestResult {
    let technology = page_deck();
    let params = MosParams { multiplier: 3, fingers: 2, ..pmos_params(300, 150) };
    let cell = pmos(&technology, &params)?;
    let checker = Checker::new(&rectangles(&cell));
    let single = |layer: LayerId| (on_layer(&cell, layer).len(), checker.islands(layer));
    assert_eq!([PPLUS, NPLUS, NWELL, LOW_VT].map(single), [(1, 1); 4]);
    check_channels(&cell, &params);
    check_pins(&technology, &cell, &params);
    Ok(())
}
