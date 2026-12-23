//! Native DRC, which guards every generated cell, and the independent checker of these tests on small drawings. Both
//! read the rules from docs/pdk-package-format.md, so they have to agree.

use std::rc::Rc;

use proptest::prelude::*;
use siliconcraft_drc::{RuleCheck, check_rule};
use siliconcraft_geometry::{Rect, Region};
use siliconcraft_pdk::{DesignRule, LayerId};

use super::checker::Checker;
use super::deck::*;
use super::rect;

fn on(layer: LayerId, shapes: &[Rect]) -> Vec<(LayerId, Rect)> {
    shapes.iter().map(|&rect| (layer, rect)).collect()
}

/// Whether native DRC finds no breach of a rule.
fn passes_drc(shapes: &[(LayerId, Rect)], rule: &DesignRule) -> bool {
    let region = |layer: LayerId| {
        let drawn = shapes.iter().filter(|(id, _)| *id == layer).map(|&(_, rect)| rect).collect();
        Region::from_rectangles(drawn).map(Rc::new)
    };
    match check_rule(rule, region).unwrap() {
        RuleCheck::Checked { breaches, .. } => breaches.is_empty(),
        RuleCheck::NotChecked { reason } => panic!("{rule:?}: {reason}"),
    }
}

/// What both checkers say about a rule. They must agree.
#[track_caller]
fn meets(shapes: &[(LayerId, Rect)], rule: &DesignRule) -> bool {
    let met = passes_drc(shapes, rule);
    assert_eq!(Checker::new(shapes).meets(rule), Some(met), "{rule:?} on {shapes:?}");
    met
}

#[test]
fn width_sees_thin_shapes_and_the_neck_between_two_squares() {
    let bar = on(METAL1, &[rect(0, 0, 100, 50)]);
    assert!(meets(&bar, &width(METAL1, 50)));
    assert!(!meets(&bar, &width(METAL1, 51)));
    // Every horizontal and vertical chord is at least 100, and yet the squares join in a neck of 10 by 10 nm.
    let squares = on(METAL1, &[rect(0, 0, 100, 100), rect(90, 90, 190, 190)]);
    assert!(meets(&squares, &width(METAL1, 14)));
    assert!(!meets(&squares, &width(METAL1, 15)));
    // Two rectangles that share an edge of 20.
    let step = on(METAL1, &[rect(0, 0, 100, 100), rect(80, 100, 180, 200)]);
    assert!(meets(&step, &width(METAL1, 20)));
    assert!(!meets(&step, &width(METAL1, 21)));
    // Shapes that only touch at a point have no width there.
    assert!(!meets(&on(METAL1, &[rect(0, 0, 10, 10), rect(10, 10, 20, 20)]), &width(METAL1, 1)));
}

#[test]
fn spacing_on_one_layer_covers_corners_and_notches() {
    let diagonal = on(METAL1, &[rect(0, 0, 10, 10), rect(14, 13, 24, 23)]);
    assert!(meets(&diagonal, &spacing(METAL1, METAL1, 5)));
    assert!(!meets(&diagonal, &spacing(METAL1, METAL1, 6)));
    let corners = on(METAL1, &[rect(0, 0, 10, 10), rect(10, 10, 20, 20)]);
    assert!(meets(&corners, &spacing(METAL1, METAL1, 0)));
    assert!(!meets(&corners, &spacing(METAL1, METAL1, 1)));
    let notch = on(METAL1, &[rect(0, 0, 50, 10), rect(0, 10, 20, 40), rect(28, 10, 50, 40)]);
    assert!(meets(&notch, &spacing(METAL1, METAL1, 8)));
    let same = |overlap| DesignRule::MinSpacing { layer: METAL1, other: Some(METAL1), overlap, spacing: 9 };
    for rule in [spacing(METAL1, METAL1, 9), same(Default::default()), same(siliconcraft_pdk::Permission::Allowed)] {
        assert!(!meets(&notch, &rule), "{rule:?}");
    }
}

/// A contact in its own gate, next to another gate.
#[test]
fn spacing_between_layers_allows_an_overlap_only_if_the_rule_does() {
    let mut shapes = on(GATE, &[rect(0, 0, 60, 60), rect(70, 0, 130, 60)]);
    shapes.extend(on(CONTACT, &[rect(5, 5, 55, 55)]));
    assert!(meets(&shapes, &allowed(spacing(CONTACT, GATE, 15))));
    assert!(!meets(&shapes, &allowed(spacing(GATE, CONTACT, 16))));
    assert!(!meets(&shapes, &spacing(CONTACT, GATE, 0)));
    // Side by side the two meanings are the same.
    let mut beside = on(NWELL, &[rect(0, 0, 100, 100)]);
    beside.extend(on(NPLUS, &[rect(103, 104, 199, 199)]));
    for rule in [spacing(NWELL, NPLUS, 5), allowed(spacing(NWELL, NPLUS, 5))] {
        assert!(meets(&beside, &rule));
    }
    for rule in [spacing(NWELL, NPLUS, 6), allowed(spacing(NWELL, NPLUS, 6))] {
        assert!(!meets(&beside, &rule));
    }
    // In a gate with a hole, the far side of the hole counts. It is 25 nm away.
    let mut frame = on(GATE, &[rect(0, 0, 60, 20), rect(0, 20, 20, 40), rect(40, 20, 60, 40), rect(0, 40, 60, 60)]);
    frame.extend(on(CONTACT, &[rect(5, 20, 15, 30)]));
    assert!(meets(&frame, &allowed(spacing(CONTACT, GATE, 25))));
    assert!(!meets(&frame, &allowed(spacing(CONTACT, GATE, 30))));
}

#[test]
fn enclosure_judges_whole_shapes() {
    let square = |x1: i64| {
        let mut shapes = on(CONTACT, &[rect(0, 0, 10, 10)]);
        shapes.extend(on(ACTIVE, &[rect(-5, -5, x1, 15)]));
        shapes
    };
    // The left half of the shape is covered and the right half is not.
    let mut straddling = on(CONTACT, &[rect(0, 0, 10, 10), rect(10, 0, 20, 10)]);
    straddling.extend(on(ACTIVE, &[rect(-5, -5, 10, 15)]));
    // The corner counts: a plus covers the sides of the grown square but not its corners.
    let mut plus = on(CONTACT, &[rect(0, 0, 10, 10)]);
    plus.extend(on(ACTIVE, &[rect(-5, 0, 15, 10), rect(0, -5, 10, 15)]));
    // Within 3 nm of a side and 4 nm of the other one, the corner still has 5 nm.
    let mut notched = on(CONTACT, &[rect(0, 0, 10, 10)]);
    notched.extend(on(ACTIVE, &[rect(-9, -9, 13, 19), rect(13, -9, 19, 14)]));
    let within = |limit| enclosure(CONTACT, ACTIVE, limit);
    for rule in [within, |limit| allowed(enclosure(CONTACT, ACTIVE, limit))] {
        assert!(meets(&square(15), &rule(5)));
        assert!(!meets(&square(14), &rule(5)));
        assert!(!meets(&straddling, &rule(0)));
        assert!(!meets(&plus, &rule(5)));
        assert!(meets(&plus, &rule(0)));
        assert!(meets(&notched, &rule(5)));
        assert!(!meets(&notched, &rule(6)));
    }
    // A contact beside active, touching it. Only one of the two meanings lets it be.
    let mut beside = on(CONTACT, &[rect(0, 0, 10, 10)]);
    assert!(!meets(&beside, &within(0)), "without any active, nothing encloses the contact");
    assert!(meets(&beside, &allowed(within(5))));
    beside.extend(on(ACTIVE, &[rect(10, 0, 30, 10)]));
    assert!(meets(&beside, &allowed(within(5))));
    assert!(!meets(&beside, &within(0)));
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
    // A plus passes all four sides far enough, but no corner.
    let mut plus = on(ACTIVE, &[rect(0, 0, 10, 10)]);
    plus.extend(on(GATE, &[rect(-5, 0, 15, 10), rect(0, -5, 10, 15)]));
    assert!(!meets(&plus, &extension(GATE, ACTIVE, 5)));
    // The gate ends right where active gets wider.
    let mut wider = on(ACTIVE, &[rect(1, 2, 7, 5), rect(1, 5, 5, 7)]);
    wider.extend(on(GATE, &[rect(1, 5, 4, 7)]));
    assert!(!meets(&wider, &extension(GATE, ACTIVE, 0)));
}

#[test]
fn area_counts_each_island_on_its_own() {
    let shapes = on(METAL1, &[rect(0, 0, 10, 10), rect(10, 0, 20, 10), rect(30, 0, 40, 10)]);
    assert!(meets(&shapes, &area(METAL1, 100)));
    assert!(!meets(&shapes, &area(METAL1, 101)));
}

#[test]
fn shapes_at_the_ends_of_the_coordinate_range_are_measured_without_overflow() {
    let (low, high) = (i64::MIN, i64::MAX);
    let everything =
        [(NWELL, rect(low, low, high, high)), (CONTACT, rect(low, low, low + 2, low + 2)), (CONTACT, rect(high - 2, high - 2, high, high))];
    let met = [
        width(NWELL, high),
        spacing(CONTACT, CONTACT, high),
        allowed(spacing(CONTACT, NWELL, high)),
        area(NWELL, i128::MAX),
        enclosure(CONTACT, NWELL, 0),
        allowed(enclosure(CONTACT, NWELL, 0)),
        extension(NWELL, CONTACT, 0),
    ];
    assert!(met.iter().all(|rule| meets(&everything, rule)));
    let broken = [spacing(CONTACT, NWELL, 0), enclosure(CONTACT, NWELL, 1), allowed(enclosure(CONTACT, NWELL, high)), extension(NWELL, CONTACT, 1)];
    assert!(broken.iter().all(|rule| !meets(&everything, rule)));
}

fn drawing() -> impl Strategy<Value = Vec<(LayerId, Rect)>> {
    let shape = (0..3_u32, 0..14_i64, 0..14_i64, 1..9_i64, 1..9_i64);
    let layer = |index: u32| [ACTIVE, GATE, CONTACT][index as usize];
    prop::collection::vec(shape.prop_map(move |(id, x, y, w, h)| (layer(id), rect(x, y, x + w, y + h))), 1..12)
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(2000))]

    /// On drawings that no generator would make, DRC and the independent checker still agree. Of an extension the
    /// checker knows a stricter form, and whatever that accepts has to pass DRC.
    #[test]
    fn both_checkers_agree_on_random_rectangles(shapes in drawing(), value in 0..8_i64) {
        let checker = Checker::new(&shapes);
        let layers = [ACTIVE, GATE, CONTACT];
        let mut rules: Vec<_> = layers.into_iter().flat_map(|a| [width(a, value + 1), area(a, i128::from(value * 9 + 1)), spacing(a, a, value)]).collect();
        for (a, b) in layers.into_iter().flat_map(|a| layers.map(|b| (a, b))).filter(|(a, b)| a != b) {
            for rule in [spacing(a, b, value), enclosure(a, b, value)] {
                rules.extend([allowed(rule.clone()), rule]);
            }
            let rule = extension(a, b, value);
            prop_assert!(checker.meets(&rule) == Some(false) || passes_drc(&shapes, &rule), "{:?}", rule);
        }
        for rule in rules {
            prop_assert_eq!(checker.meets(&rule), Some(passes_drc(&shapes, &rule)), "{:?}", rule);
        }
    }
}
