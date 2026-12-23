use proptest::prelude::*;
use siliconcraft_netlist::{Dialect, Subcircuit, parse};

use super::*;
use crate::circuit::Globals;
use crate::{Check, ParameterRule, Side};

fn resistors(values: &[i64]) -> Subcircuit {
    let cards: Vec<_> = values.iter().enumerate().map(|(index, value)| format!("R{index} a b {value}")).collect();
    parse(&format!("title\n.subckt top a b\n{}\n.ends", cards.join("\n")), Dialect::Ngspice).unwrap().subcircuits.remove(0)
}

proptest! {
    /// Values within the tolerance share a class. Unless the problem is loose, no others do.
    #[test]
    fn classes_never_separate_values_within_tolerance(
        left in prop::collection::vec(-30..200_i64, 1..8),
        right in prop::collection::vec(-30..200_i64, 1..8),
        ppm in prop::sample::select(vec![0, 1, 20_000, 100_000, 333_333, 999_999]),
    ) {
        let rules = Rules::new(&[ParameterRule { element: 'R', parameter: "r".into(), check: Check::Within { ppm } }], "test")?;
        let (layout, schematic) = (resistors(&left), resistors(&right));
        let mut kinds = Kinds::default();
        let mut number = |circuit, side| Circuit::new(circuit, side, &mut kinds, &rules, &Globals::new([]));
        let circuits = [number(&layout, Side::Layout)?, number(&schematic, Side::Schematic)?];
        let problem = Problem::new(circuits, kinds, rules);
        let [a, b] = problem.device_classes(Level::Exact);
        let mut loose = false;
        for (x, class) in left.iter().zip(&a) {
            for (y, other) in right.iter().zip(&b) {
                let within = (x - y).abs() * 1_000_000 <= y.abs() * i64::from(ppm);
                prop_assert!(!within || class == other, "{} and {}", x, y);
                loose |= !within && class == other;
            }
        }
        prop_assert_eq!(problem.loose, loose);

        // Merged classes are equal for the values that one side has more often, and stay apart for others.
        let merged = problem.device_classes(Level::Merged);
        for (exact, merged) in a.iter().zip(&merged[0]) {
            let count = |classes: &[u32]| classes.iter().filter(|class| *class == exact).count();
            prop_assert_eq!(count(&a) == count(&b), exact == merged);
        }
    }
}
