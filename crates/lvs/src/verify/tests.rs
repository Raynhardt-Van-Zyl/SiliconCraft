use siliconcraft_netlist::{Dialect, Netlist, Subcircuit, parse};

use super::*;
use crate::circuit::{Circuit, Globals, Kinds, Rules};
use crate::{Check, ParameterRule, Side};

fn top(ports: &str, cards: &str) -> Subcircuit {
    let netlist: Netlist = parse(&format!("title\n.subckt top {ports}\n{cards}\n.ends"), Dialect::Ngspice).unwrap();
    netlist.subcircuits.into_iter().next().unwrap()
}

fn holds(layout: &Subcircuit, schematic: &Subcircuit, devices: &[u32], nets: &[u32]) -> bool {
    let rules = Rules::new(&[ParameterRule { element: 'M', parameter: "w".into(), check: Check::Within { ppm: 1000 } }], "test").unwrap();
    let mut kinds = Kinds::default();
    let circuits = [(layout, Side::Layout), (schematic, Side::Schematic)];
    let circuits = circuits.map(|(source, side)| Circuit::new(source, side, &mut kinds, &rules, &Globals::new([])).unwrap());
    is_isomorphism(&Problem::new(circuits, kinds, rules), devices, nets)
}

/// The mapping of these two circuits is right. Every change to the mapping or to a circuit is noticed.
#[test]
fn only_a_complete_and_consistent_mapping_passes() {
    // Nets in order: a, y, vss, x and a, y, vss, n.
    let ports = "a y vss";
    let cards = "M1 x a vss vss nch w=1u ad=1p as=2p\nR1 x y 1k\nD1 y vss dio";
    let layout = top(ports, cards);
    let schematic =
        |change: &dyn Fn(String) -> String| top(ports, &change("D9 y vss dio\nM9 vss a n vss nch w=1.001u ad=2p as=1p\nR9 y n 1k".to_owned()));
    let same = schematic(&|cards| cards);
    let (devices, nets) = ([1, 2, 0], [0, 1, 2, 3]);
    assert!(holds(&layout, &same, &devices, &nets));

    for (devices, nets) in [
        (vec![1, 2, 1], vec![0, 1, 2, 3]),
        (vec![1, 2], vec![0, 1, 2, 3]),
        (vec![1, 2, 3], vec![0, 1, 2, 3]),
        (vec![1, 2, 0], vec![0, 1, 2, 2]),
        (vec![1, 2, 0], vec![0, 1, 2]),
        (vec![2, 1, 0], vec![0, 1, 2, 3]),
        (vec![1, 2, 0], vec![1, 0, 2, 3]),
        (vec![1, 2, 0], vec![0, 1, 3, 2]),
    ] {
        assert!(!holds(&layout, &same, &devices, &nets), "{devices:?} {nets:?}");
    }
    for (from, to) in [
        ("w=1.001u", "w=1.0011u"),
        ("ad=2p", "ad=1p"),
        ("nch", "pch"),
        ("a n vss", "a n n"),
        ("a n vss", "y n vss"),
        ("y vss dio", "vss y dio"),
        ("1k", "2k"),
        ("1k", "1k tc1=0"),
    ] {
        assert!(!holds(&layout, &schematic(&|cards| cards.replace(from, to)), &devices, &nets), "{to}");
    }
    // A device that tells its ends apart is not turned around.
    let (capacitor, turned) = (top("a b", "C1 a b 1 ic=1"), top("a b", "C1 b a 1 ic=1"));
    assert!(holds(&capacitor, &capacitor, &[0], &[0, 1]) && !holds(&capacitor, &turned, &[0], &[0, 1]));
    // The same circuits with other names or roles of the ports.
    assert!(!holds(&layout, &top("b y vss", "D9 y vss dio\nM9 vss b n vss nch w=1u ad=2p as=1p\nR9 y n 1k"), &devices, &nets));
    assert!(!holds(&layout, &top("a y vss n", "D9 y vss dio\nM9 vss a n vss nch w=1u ad=2p as=1p\nR9 y n 1k"), &devices, &nets));
}
