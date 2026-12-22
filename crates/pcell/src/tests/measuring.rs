//! The two rule checkers on small drawings: the one that guards every generated cell, and the
//! independent one of these tests.

use proptest::prelude::*;
use siliconcraft_geometry::Rect;
use siliconcraft_pdk::{DesignRule, LayerId};

use super::checker::Checker;
use super::deck::*;
use super::{TestResult, rect};
use crate::measure::{Layers, Outcome};

fn on(layer: LayerId, shapes: &[Rect]) -> Vec<(LayerId, Rect)> {
    shapes.iter().map(|&rect| (layer, rect)).collect()
}

/// What both checkers say about a rule. They must agree.
#[track_caller]
fn meets(shapes: &[(LayerId, Rect)], rule: &DesignRule) -> bool {
    let measured = Layers::new(shapes.iter().copied()).unwrap().outcome(rule);
    let met = match &measured {
        Outcome::Met => true,
        Outcome::Broken(_) => false,
        other => panic!("{rule:?} gave {other:?}"),
    };
    assert_eq!(Checker::new(shapes).meets(rule), Some(met), "{rule:?} on {shapes:?}: {measured:?}");
    met
}

#[test]
fn width_sees_thin_shapes_and_the_neck_between_two_squares() {
    let bar = on(METAL1, &[rect(0, 0, 100, 50)]);
    assert!(meets(&bar, &width(METAL1, 50)));
    assert!(!meets(&bar, &width(METAL1, 51)));
    // Every horizontal and vertical chord is at least 100, and yet the squares join in 10 nm.
    let squares = on(METAL1, &[rect(0, 0, 100, 100), rect(90, 90, 190, 190)]);
    assert!(meets(&squares, &width(METAL1, 10)));
    assert!(!meets(&squares, &width(METAL1, 50)));
    // Two rectangles that share an edge of 20.
    let step = on(METAL1, &[rect(0, 0, 100, 100), rect(80, 100, 180, 200)]);
    assert!(meets(&step, &width(METAL1, 20)));
    assert!(!meets(&step, &width(METAL1, 21)));
}

#[test]
fn spacing_on_one_layer_covers_corners_and_notches() {
    let diagonal = on(METAL1, &[rect(0, 0, 10, 10), rect(14, 13, 24, 23)]);
    assert!(meets(&diagonal, &spacing(METAL1, METAL1, 4)));
    assert!(!meets(&diagonal, &spacing(METAL1, METAL1, 5)));
    let corners = on(METAL1, &[rect(0, 0, 10, 10), rect(10, 10, 20, 20)]);
    assert!(meets(&corners, &spacing(METAL1, METAL1, 0)));
    assert!(!meets(&corners, &spacing(METAL1, METAL1, 1)));
    let notch = on(METAL1, &[rect(0, 0, 50, 10), rect(0, 10, 20, 40), rect(28, 10, 50, 40)]);
    assert!(meets(&notch, &spacing(METAL1, METAL1, 8)));
    assert!(!meets(&notch, &spacing(METAL1, METAL1, 9)));
    let same = DesignRule::MinSpacing { layer: METAL1, other: Some(METAL1), spacing: 9 };
    assert!(!meets(&notch, &same));
}

#[test]
fn spacing_between_layers_exempts_a_contact_from_its_own_pad_only() {
    let mut shapes = on(GATE, &[rect(0, 0, 60, 60), rect(70, 0, 130, 60)]);
    shapes.extend(on(CONTACT, &[rect(5, 5, 55, 55)]));
    assert!(meets(&shapes, &spacing(CONTACT, GATE, 15)));
    assert!(!meets(&shapes, &spacing(CONTACT, GATE, 45)));
    assert!(!meets(&shapes, &spacing(GATE, CONTACT, 16)));
    // An implant that lies inside a well is not beside it either.
    let mut nested = on(NWELL, &[rect(0, 0, 100, 100)]);
    nested.extend(on(NPLUS, &[rect(1, 1, 99, 99)]));
    assert!(meets(&nested, &spacing(NWELL, NPLUS, 50)));
}

#[test]
fn enclosure_judges_whole_islands() {
    let square = |x1: i64| {
        let mut shapes = on(CONTACT, &[rect(0, 0, 10, 10)]);
        shapes.extend(on(ACTIVE, &[rect(-5, -5, x1, 15)]));
        shapes
    };
    assert!(meets(&square(15), &enclosure(CONTACT, ACTIVE, 5)));
    assert!(!meets(&square(14), &enclosure(CONTACT, ACTIVE, 5)));
    // The left half of the island is covered and the right half is not.
    let mut straddling = on(CONTACT, &[rect(0, 0, 10, 10), rect(10, 0, 20, 10)]);
    straddling.extend(on(ACTIVE, &[rect(-5, -5, 10, 15)]));
    assert!(!meets(&straddling, &enclosure(CONTACT, ACTIVE, 0)));
    // The corner counts: a plus shape covers the sides of the grown square but not its corners.
    let mut plus = on(CONTACT, &[rect(0, 0, 10, 10)]);
    plus.extend(on(ACTIVE, &[rect(-5, 0, 15, 10), rect(0, -5, 10, 15)]));
    assert!(!meets(&plus, &enclosure(CONTACT, ACTIVE, 5)));
    assert!(meets(&plus, &enclosure(CONTACT, ACTIVE, 0)));
    // A contact elsewhere is none of this layer's business.
    let mut beside = on(CONTACT, &[rect(0, 0, 10, 10)]);
    beside.extend(on(ACTIVE, &[rect(10, 0, 30, 10)]));
    assert!(meets(&beside, &enclosure(CONTACT, ACTIVE, 5)));
}

#[test]
fn extension_needs_the_layer_to_cross() {
    let crossing = |gate: Rect| {
        let mut shapes = on(ACTIVE, &[rect(0, 0, 100, 40)]);
        shapes.extend(on(GATE, &[gate]));
        shapes
    };
    assert!(meets(&crossing(rect(40, -10, 50, 50)), &extension(GATE, ACTIVE, 10)));
    assert!(!meets(&crossing(rect(40, -10, 50, 49)), &extension(GATE, ACTIVE, 10)));
    assert!(meets(&crossing(rect(40, -10, 50, 50)), &extension(ACTIVE, GATE, 40)));
    assert!(!meets(&crossing(rect(40, -10, 50, 50)), &extension(ACTIVE, GATE, 41)));
    // A gate that stops inside the diffusion separates nothing, whatever the rule's value.
    assert!(!meets(&crossing(rect(40, -10, 50, 30)), &extension(GATE, ACTIVE, 0)));
    // A cover that passes all four sides has to pass each of them.
    assert!(meets(&crossing(rect(-10, -10, 110, 50)), &extension(GATE, ACTIVE, 10)));
    assert!(!meets(&crossing(rect(-9, -10, 110, 50)), &extension(GATE, ACTIVE, 10)));
}

#[test]
fn area_counts_each_island_on_its_own() {
    let shapes = on(METAL1, &[rect(0, 0, 10, 10), rect(10, 0, 20, 10), rect(30, 0, 40, 10)]);
    assert!(meets(&shapes, &area(METAL1, 100)));
    assert!(!meets(&shapes, &area(METAL1, 101)));
}

#[test]
fn a_breach_states_what_was_measured() -> TestResult {
    let gate = [(ACTIVE, rect(0, 0, 100, 40)), (GATE, rect(40, -10, 50, 47))];
    let shapes: Vec<_> =
        gate.into_iter().chain(on(CONTACT, &[rect(10, 10, 20, 20)])).chain(on(METAL1, &[rect(0, 0, 4, 4), rect(9, 0, 13, 4)])).collect();
    let layers = Layers::new(shapes)?;
    for (rule, found) in [
        (width(GATE, 12), "(40, -10, 50, 47) is 10 nm wide, less than 12 nm"),
        (spacing(METAL1, METAL1, 6), "are 5 nm apart, less than 6 nm"),
        (enclosure(CONTACT, ACTIVE, 30), "is enclosed by 10 nm, less than 30 nm"),
        (enclosure(GATE, ACTIVE, 3), "is only partly covered, and needs an enclosure of 3 nm"),
        (extension(GATE, ACTIVE, 9), "passes it by 7 nm, less than 9 nm"),
        (extension(CONTACT, ACTIVE, 9), "doesn't pass two opposite sides of it"),
        (area(METAL1, 17), "has an area of 16 nm^2, less than 17 nm^2"),
    ] {
        let outcome = layers.outcome(&rule);
        assert!(matches!(&outcome, Outcome::Broken(reason) if reason.contains(found)), "{found}: {outcome:?}");
    }
    assert_eq!(layers.outcome(&width(NWELL, 1)), Outcome::NotDrawn);
    assert_eq!(layers.outcome(&spacing(GATE, NWELL, 1)), Outcome::NotDrawn);
    Ok(())
}

#[test]
fn shapes_at_the_ends_of_the_coordinate_range_are_measured_without_overflow() {
    let (low, high) = (i64::MIN, i64::MAX);
    let everything =
        [(NWELL, rect(low, low, high, high)), (CONTACT, rect(low, low, low + 2, low + 2)), (CONTACT, rect(high - 2, high - 2, high, high))];
    let layers = Layers::new(everything).unwrap();
    assert_eq!(layers.outcome(&width(NWELL, high)), Outcome::Met);
    assert_eq!(layers.outcome(&spacing(CONTACT, CONTACT, high)), Outcome::Met);
    assert_eq!(layers.outcome(&area(NWELL, i128::MAX)), Outcome::Met);
    assert_eq!(layers.outcome(&enclosure(CONTACT, NWELL, 0)), Outcome::Met);
    assert_eq!(layers.outcome(&extension(NWELL, CONTACT, 0)), Outcome::Met);
    for rule in [enclosure(CONTACT, NWELL, 1), extension(NWELL, CONTACT, 1), enclosure(CONTACT, NWELL, high)] {
        assert!(matches!(layers.outcome(&rule), Outcome::Broken(_)));
    }
}

fn drawing() -> impl Strategy<Value = Vec<(LayerId, Rect)>> {
    let shape = (0..3_u32, 0..14_i64, 0..14_i64, 1..9_i64, 1..9_i64);
    let layer = |index: u32| [ACTIVE, GATE, CONTACT][index as usize];
    prop::collection::vec(shape.prop_map(move |(id, x, y, w, h)| (layer(id), rect(x, y, x + w, y + h))), 1..12)
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(2000))]

    /// On drawings that no generator would make, the guard and the independent checker still agree.
    #[test]
    fn both_checkers_agree_on_random_rectangles(shapes in drawing(), value in 0..8_i64) {
        let layers = Layers::new(shapes.iter().copied()).unwrap();
        let checker = Checker::new(&shapes);
        let mut rules = Vec::new();
        for a in [ACTIVE, GATE, CONTACT] {
            rules.extend([width(a, value + 1), area(a, i128::from(value * 9 + 1))]);
            for b in [ACTIVE, GATE, CONTACT] {
                rules.extend([spacing(a, b, value), enclosure(a, b, value), extension(a, b, value)]);
            }
        }
        for rule in rules {
            let expected = match checker.meets(&rule) {
                None => Outcome::NotDrawn,
                Some(true) => Outcome::Met,
                Some(false) => match layers.outcome(&rule) {
                    broken @ Outcome::Broken(_) => broken,
                    other => return Err(TestCaseError::fail(format!("{rule:?}: the checker finds a breach, but the measurement says {other:?}"))),
                },
            };
            prop_assert_eq!(layers.outcome(&rule), expected, "{:?}", rule);
        }
    }
}
