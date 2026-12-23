use proptest::prelude::*;
use siliconcraft_waveform::Complex;

use super::*;
use crate::structure::Groups;
use crate::testing::{Bench, bench, close, dc, dense, netlist, real, refused, source};
use crate::wide::Arithmetic;
use crate::{Source, SourceValue, build_mna};

/// The operating point, with Kirchhoff's laws recomputed from the text of the circuit.
#[track_caller]
fn solved(circuit: &Bench) -> WaveformSet {
    let mna = circuit.mna();
    let set = operating_point(&mna).expect("the circuit must have an operating point");
    let x: Vec<_> = mna.unknowns().iter().map(|name| Complex::real(real(&set, name)[0])).collect();
    let values: Vec<_> = circuit.sources.iter().map(|source| Complex::real(source.value.at_start())).collect();
    circuit.assert_kirchhoff(mna.unknowns(), 0.0, &values, &x);
    set
}

#[track_caller]
fn refuse(circuit: &Bench, parts: &[&str]) {
    refused(operating_point(&circuit.mna()), "Unsupported", parts);
}

fn at(set: &WaveformSet, name: &str) -> f64 {
    real(set, name)[0]
}

/// The SPICE manual: positive current flows into the plus node, through the source, to the minus node.
#[test]
fn currents_flow_from_plus_through_the_element_to_minus() {
    let set = solved(&bench("R1 out 0 1e3", &[dc("V1", "out", "0", 1.0)]));
    assert_eq!((at(&set, "v(out)"), at(&set, "i(v1)")), (1.0, -0.001));
    let set = solved(&bench("R1 out 0 1e3", &[dc("I1", "0", "out", 1e-3)]));
    assert_eq!(at(&set, "v(out)"), 1.0);
    let set = solved(&bench("R1 out 0 1e3", &[dc("I1", "out", "0", 1e-3)]));
    assert_eq!(at(&set, "v(out)"), -1.0);
    // An inductor is a short, and its current runs from its first terminal to its second.
    let set = solved(&bench("R1 a b 1e3\nL1 b 0 1e-3\nC1 a b 1", &[dc("V1", "a", "0", 2.0)]));
    assert_eq!([at(&set, "v(b)"), at(&set, "i(l1)"), at(&set, "i(v1)")], [0.0, 0.002, -0.002]);
}

#[test]
fn dividers_and_bridges_match_their_fractions() {
    let set = solved(&bench("R1 in out 1e3\nR2 out 0 3e3", &[dc("V1", "in", "0", 1.0)]));
    close(at(&set, "v(out)"), 0.75, 1e-15);
    let text = "R1 a l 1e3\nR2 a r 2e3\nR3 l 0 3e3\nR4 r 0 4e3\nR5 l r 5e3";
    let set = solved(&bench(text, &[dc("V1", "a", "0", 10.0)]));
    close(at(&set, "v(l)"), 126.0 / 17.0, 1e-14);
    close(at(&set, "v(r)"), 116.0 / 17.0, 1e-14);
    close(at(&set, "i(v1)"), -71.0 / 17000.0, 1e-17);
}

#[test]
fn the_result_describes_itself() -> Result<()> {
    let set = solved(&bench("R1 out 0 1e3", &[dc("V1", "out", "0", 1.0)]));
    assert_eq!((set.title.as_str(), set.date.as_str(), set.analysis.as_str()), ("a test", "", "Operating Point"));
    assert_eq!(set.sweep, None);
    assert!(set.commands[0].starts_with("siliconcraft-spice ") && set.commands[0].ends_with("not compared with a reference simulator"));
    let quantities: Vec<_> = set.signals.iter().map(|signal| signal.quantity.unit()).collect();
    assert_eq!(quantities, [Some("V"), Some("A")]);
    // The same circuit as a subcircuit and as the main circuit.
    let text = ".subckt t in out\nR1 in out 1k\nR2 out 0 3k\n.ends\nR1 in out 1k\nR2 out 0 3k";
    let sources = [dc("V1", "in", "0", 1.0)];
    assert_eq!(operating_point(&build_mna(&netlist(text), None, &sources)?), operating_point(&build_mna(&netlist(text), Some("t"), &sources)?));
    Ok(())
}

#[test]
fn sources_have_their_value_at_time_0() {
    let pulse = SourceValue::Pulse { initial: 2.0, pulsed: 5.0, delay: 0.0, rise: 1.0, width: 1.0, fall: 1.0, period: None };
    let sine = SourceValue::Sine { offset: 3.0, amplitude: 5.0, frequency_hz: 1.0, delay: 0.0 };
    let line = SourceValue::PiecewiseLinear(vec![(0.0, 4.0), (1.0, 5.0)]);
    for (value, expected) in [(pulse, 2.0), (sine, 3.0), (line, 4.0)] {
        assert_eq!(at(&solved(&bench("R1 a 0 1", &[source("V1", "a", "0", value)])), "v(a)"), expected);
    }
}

#[test]
fn circuits_without_a_source_or_with_a_wrong_structure_are_refused() {
    refused(operating_point(&bench("R1 a 0 1", &[]).mna()), "Invalid", &["no source"]);
    let circuit = bench("C1 a b 1\nC2 b 0 1\nL1 a 0 1", &[dc("V1", "a", "0", 1.0)]);
    refused(operating_point(&circuit.mna()), "Invalid", &["net \"b\"", "\"C1\", \"C2\"", "lists 1 more"]);
}

/// A plain solution in `f64` is off by 2.3% and 4.6% here.
#[test]
fn resistances_16_decades_apart_keep_their_digits() {
    let set = solved(&bench("R1 a b 1e-3\nR2 a 0 1e12\nR3 b 0 1e12", &[dc("I1", "0", "a", 1e-12)]));
    close(at(&set, "v(a)"), 0.5, 1e-12);
    close(at(&set, "v(b)"), 0.5, 1e-12);
    let set = solved(&bench("R1 a b 1e-6\nR2 b 0 1e9", &[dc("I1", "0", "a", 1e-9)]));
    close(at(&set, "v(a)"), 1.0, 1e-12);
    let set = solved(&bench("R1 a b 0.1\nR2 b 0 1e15", &[dc("I1", "0", "a", 1e-15)]));
    close(at(&set, "v(a)"), 1.0, 1e-12);
    // Beyond that the answer is refused, not guessed.
    refuse(&bench("R1 a b 0.1\nR2 b 0 1e17", &[dc("I1", "0", "a", 1e-17)]), &["rounding decides", "singular"]);
}

/// 0.25 V on both ends of 1e-29 ohm allow a rounding of 2.5 A at every net. The current through 1e12 ohm
/// was lost in it, and `v(b)` came out as -5e-8 V. In the second circuit 9 mA in 10 kohm made 32 MV.
#[test]
fn a_tiny_resistance_does_not_hide_the_currents_elsewhere() {
    let lost = &["rounding decides", "singular"];
    refuse(&bench("R1 a b 1e12\nR2 b c 1e5\nR3 b d 1e-29\nR4 c e 1e-28", &[dc("V1", "a", "0", 0.25)]), lost);
    refuse(&bench("R1 a 0 1e4\nR2 a b 7e5\nR3 b c 2e-28\nR4 a d 1e-28", &[dc("I1", "a", "0", 9e-3)]), lost);
    let set = solved(&bench("R1 a b 1e12\nR2 b c 1e5\nR3 b d 1e-3\nR4 c e 1e-3", &[dc("V1", "a", "0", 0.25)]));
    for net in ["a", "b", "c", "d", "e"] {
        close(at(&set, &format!("v({net})")), 0.25, 1e-15);
    }
}

/// No current reaches R5, so `v(a)` is 0. It came out as 20 times the largest voltage in the circuit: both
/// large resistors were taken for the ones that settle the voltages, because the error analysis left out
/// that the entries beside them were lost altogether.
#[test]
fn entries_that_are_lost_in_rounding_do_not_pass_for_zeros() {
    let text = "R1 a b 9.2e3\nR2 c a 5.7e-15\nR3 d c 4.4e5\nR4 b d 7.2e-27\nR5 a 0 1e24";
    refuse(&bench(text, &[dc("I1", "a", "c", 1e-3)]), &["rounding decides", "singular"]);
}

/// All of these have currents or voltages of exactly 0, where a relative test has nothing to hold on to.
#[test]
fn results_of_zero_are_not_refused() {
    let equal = [dc("V1", "a", "0", 1.0), dc("V2", "b", "0", 1.0)];
    let set = solved(&bench("R1 a b 1e3", &equal));
    assert_eq!([at(&set, "i(v1)"), at(&set, "i(v2)")], [0.0, 0.0]);
    let opposite = [dc("V1", "a", "0", 1.0), dc("V2", "b", "0", -1.0)];
    let set = solved(&bench("R1 a m 1e3\nR2 b m 1e3", &opposite));
    assert_eq!(at(&set, "v(m)"), 0.0);
    // Currents that cancel, exactly and up to the rounding of their decimals.
    let set = solved(&bench("R1 a 0 1e3", &[dc("I1", "0", "a", 1e-3), dc("I2", "a", "0", 1e-3)]));
    assert_eq!(at(&set, "v(a)"), 0.0);
    let three = [dc("I1", "0", "a", 0.1), dc("I2", "0", "a", 0.2), dc("I3", "a", "0", 0.3)];
    close(at(&solved(&bench("R1 a 0 1e3", &three)), "v(a)"), 0.0, 1e-13);
    let set = solved(&bench("R1 a 0 1e3\nL1 a b 1\nR2 b 0 1", &three));
    close(at(&set, "i(l1)"), 0.0, 1e-16);
    let set = solved(&bench("R1 a 0 1e3", &[dc("V1", "a", "0", 0.0)]));
    assert_eq!([at(&set, "v(a)"), at(&set, "i(v1)")], [0.0, 0.0]);
}

/// The current that circulates in a section does not reach the resistor that ties it to ground, so
/// that resistor may be as large as a user makes it.
#[test]
fn a_section_tied_to_ground_by_a_large_resistor_is_solved() {
    let set = solved(&bench("R1 a b 1\nR2 b 0 1e12", &[dc("V1", "a", "b", 1.0)]));
    assert_eq!([at(&set, "v(a)"), at(&set, "v(b)"), at(&set, "i(v1)")], [1.0, 0.0, -1.0]);
}

/// A resistor with both ends on one net does not even add rounding: 1e6 S that cancel would hide the
/// 1e-12 S to ground.
#[test]
fn a_resistor_on_one_net_adds_nothing() {
    let set = solved(&bench("R1 a 0 1e12\nR2 a a 1e-6", &[dc("I1", "0", "a", 1e-12)]));
    close(at(&set, "v(a)"), 1.0, 1e-15);
}

/// Every voltage is 0 here, because the current returns through the inductor. The voltages that rounding
/// leaves behind are no unit to measure corrections in.
#[test]
fn a_current_that_circulates_through_a_short_is_solved() {
    let text = "R1 a 0 33.6\nR2 b a 1857\nR3 c b 37.7\nR4 d a 182\nR5 e c 1274\nL1 e d 2e-7";
    let set = solved(&bench(text, &[dc("I1", "e", "d", 3.1e-4)]));
    close(at(&set, "i(l1)"), -3.1e-4, 1e-18);
    for net in ["a", "b", "c", "d", "e"] {
        close(at(&set, &format!("v({net})")), 0.0, 1e-20);
    }
    // Here only the voltages of the nets beside the loop are 0.
    let set = solved(&bench("R1 a 0 580\nR2 b a 44\nR3 c b 147", &[dc("V1", "b", "c", 558.0)]));
    close(at(&set, "v(c)"), -558.0, 1e-12);
    close(at(&set, "v(a)"), 0.0, 1e-20);
}

#[test]
fn a_chain_of_10000_resistors_divides_evenly() {
    let stages = 10_000;
    let text: String = (1..=stages).map(|k| format!("R{k} n{} {} 1\n", k - 1, if k == stages { "0".into() } else { format!("n{k}") })).collect();
    let set = solved(&bench(text.trim_end(), &[dc("V1", "n0", "0", 1.0)]));
    for k in 0..stages {
        close(at(&set, &format!("v(n{k})")), 1.0 - k as f64 / stages as f64, 1e-9);
    }
}

/// Each stage of 1 ohm in series and 1 ohm to ground passes on 0.38 of its voltage. After some 740
/// stages that is below the range of `f64`, and the voltages end in zeros.
#[test]
fn a_ladder_of_10000_stages_has_the_golden_ratio() {
    let stages = 10_000;
    let text: String = (1..=stages).map(|k| format!("Ra{k} n{} n{k} 1\nRb{k} n{k} 0 1\n", k - 1)).collect();
    let circuit = bench(text.trim_end(), &[dc("V1", "n0", "0", 1.0)]);
    let set = solved(&circuit);
    close(at(&set, "i(v1)"), -0.618_033_988_749_894_9, 1e-12);
    for k in 1..100 {
        close(at(&set, &format!("v(n{k})")) / at(&set, &format!("v(n{})", k - 1)), 0.381_966_011_250_105_1, 1e-12);
    }
    let mna = circuit.mna();
    let (system, _) = mna.system::<f64>(Storage::Still(&unheld(&mna)), []);
    let factors = crate::sparse::Lu::new(system.size, &system.terms, LIMITS.factor_entries).expect("the ladder is regular");
    assert!(factors.entries() < 6 * system.size, "{} entries", factors.entries());
}

#[test]
fn the_entries_of_the_factors_are_limited() {
    let limits = Limits { factor_entries: 20, ..LIMITS };
    let ladder = |stages: usize| {
        let text: Vec<_> = (1..=stages).map(|k| format!("Ra{k} n{} n{k} 1\nRb{k} n{k} 0 1", k - 1)).collect();
        bench(&text.join("\n"), &[dc("V1", "n0", "0", 1.0)]).mna()
    };
    assert!(solve(&ladder(3), &limits).is_ok());
    refused(solve(&ladder(9), &limits), "Unsupported", &["more than 20 entries"]);
}

/// The net of a node number; 0 is ground.
pub(crate) fn net(index: usize) -> String {
    if index == 0 { "0".into() } else { format!("n{index}") }
}

/// A tree of resistors from ground to 1 to 6 nets, and a few elements anywhere, except that inductors and
/// voltage sources form no loop. Resistances span three
/// decades, so that dense elimination in `f64` can serve as the reference.
fn circuits() -> impl Strategy<Value = Bench> {
    let tree = prop::collection::vec((any::<prop::sample::Index>(), 1u32..1000), 1..7);
    let extra = prop::collection::vec((0usize..5, any::<prop::sample::Index>(), any::<prop::sample::Index>(), 1u32..1000), 1..8);
    (tree, extra).prop_map(|(tree, extra)| {
        let mut text = Vec::new();
        let mut sources: Vec<Source> = Vec::new();
        for (node, (to, value)) in tree.iter().enumerate() {
            text.push(format!("R{node} {} {} {value}", net(node + 1), net(to.index(node + 1))));
        }
        let mut shorted = Groups::new(tree.len() + 1);
        for (index, (letter, a, b, value)) in extra.into_iter().enumerate() {
            let (a, b) = (a.index(tree.len() + 1), b.index(tree.len() + 1));
            let letter = b"RCLVI"[letter] as char;
            match letter {
                _ if a == b => {}
                'V' | 'L' if !shorted.join(a, b) => {}
                'V' | 'I' => {
                    sources.push(dc(&format!("{letter}{index}"), &net(a), &net(b), f64::from(value) / if letter == 'V' { 1.0 } else { 1e3 }))
                }
                _ => text.push(format!("{letter}x{index} {} {} {value}", net(a), net(b))),
            }
        }
        sources.push(dc("Ilast", "0", "n1", 0.25));
        bench(&text.join("\n"), &sources)
    })
}

proptest! {
    #[test]
    fn random_circuits_match_a_dense_solution(circuit in circuits()) {
        let mna = circuit.mna();
        let set = solved(&circuit);
        let values: Vec<_> = circuit.sources.iter().map(|source| Complex::real(source.value.at_start())).collect();
        let (matrix, right) = circuit.equations(mna.unknowns(), 0.0, &values);
        let expected = dense(matrix, right).expect("the structure is sound");
        let largest = expected.iter().map(|x| x.magnitude()).fold(0.0, f64::max);
        for (name, expected) in mna.unknowns().iter().zip(&expected) {
            prop_assert!((at(&set, name) - expected.re).abs() <= 1e-9 * largest, "{name} in\n{}", circuit.text);
        }

        // Twice the sources give twice the result.
        let doubled = circuit.sources.iter().map(|source| Source { value: SourceValue::Dc(2.0 * source.value.at_start()), ..source.clone() }).collect();
        let doubled = solved(&Bench { sources: doubled, ..circuit.clone() });
        for name in mna.unknowns() {
            prop_assert!((at(&doubled, name) - 2.0 * at(&set, name)).abs() <= 1e-15 * largest);
        }
    }

    /// The voltage at one net per ampere into another is the same both ways.
    #[test]
    fn transfer_resistances_are_reciprocal(circuit in circuits(), from in any::<prop::sample::Index>(), to in any::<prop::sample::Index>()) {
        let quiet = Bench { sources: Vec::new(), ..circuit };
        let nets = quiet.mna().nets;
        let (from, to) = (&nets[from.index(nets.len())], &nets[to.index(nets.len())]);
        let transfer = |from: &str, to: &str| at(&solved(&Bench { sources: vec![dc("I1", "0", from, 1.0)], ..quiet.clone() }), &format!("v({to})"));
        prop_assert!((transfer(from, to) - transfer(to, from)).abs() <= 1e-12 * transfer(from, from).max(transfer(to, to)));
    }

    /// Resistances over 21 decades, and some near the ends of what a netlist may give: an answer agrees
    /// with exact elimination in fractions, or is refused.
    #[test]
    fn answers_over_many_decades_are_right_or_refused(
        tree in prop::collection::vec((any::<prop::sample::Index>(), decades()), 2..6),
        extra in prop::collection::vec((any::<prop::sample::Index>(), any::<prop::sample::Index>(), decades()), 0..6),
        into in any::<prop::sample::Index>(),
    ) {
        let nodes = tree.len() + 1;
        let mut edges: Vec<_> = tree.iter().enumerate().map(|(node, (to, decade))| (node + 1, to.index(node + 1), *decade)).collect();
        edges.extend(extra.iter().map(|(a, b, decade)| (a.index(nodes), b.index(nodes), *decade)));
        let text: Vec<_> = edges.iter().enumerate().map(|(index, (a, b, decade))| format!("R{index} {} {} 1e{decade}", net(*a), net(*b))).collect();
        let into = 1 + into.index(nodes - 1);
        let circuit = bench(&text.join("\n"), &[dc("I1", "0", &net(into), 1.0)]);
        if let Ok(set) = operating_point(&circuit.mna()) {
            let resistance = resistance(nodes, &edges, into);
            prop_assert!((at(&set, &format!("v({})", net(into))) / resistance - 1.0).abs() <= 1e-6, "{}", circuit.text);
        }
    }
}

proptest! {
    /// A section of random resistors in which a current circulates, tied to ground by one resistor. No
    /// current flows through the tie, so its net is at 0 V. Beyond about 1e15 times the resistances of
    /// the section the tie is lost in rounding, and then only a refusal is right: without the test of
    /// the pivots the net got up to 70 times the voltage across the section.
    #[test]
    fn a_tie_to_ground_holds_or_is_refused(
        tree in prop::collection::vec((any::<prop::sample::Index>(), 100u32..100_000), 2..7),
        ring in prop::collection::vec(100u32..100_000, 2..7),
        decade in 6i32..=30,
    ) {
        let nodes = tree.len() + 1;
        let mut text = vec![format!("Rtie n0 0 1e{decade}")];
        text.extend(tree.iter().enumerate().map(|(node, (to, value))| format!("Ra{node} n{} n{} {value}e-2", node + 1, to.index(node + 1))));
        text.extend(ring.iter().enumerate().map(|(node, value)| format!("Rb{node} n{} n{} {value}e-2", node % nodes, (node + 1) % nodes)));
        let last = format!("n{}", nodes - 1);
        match operating_point(&bench(&text.join("\n"), &[dc("I1", "n0", &last, 1e-3)]).mna()) {
            Ok(set) => {
                prop_assert!(decade < 19, "{}", text.join("\n"));
                prop_assert!(at(&set, "v(n0)").abs() <= 1e-12 * at(&set, &format!("v({last})")).abs(), "{}", text.join("\n"));
            }
            Err(refusal) => prop_assert!(decade > 13, "{refusal}\n{}", text.join("\n")),
        }
    }
}

fn decades() -> impl Strategy<Value = i32> {
    prop_oneof![4 => -6i32..=15, 1 => -30i32..=-26, 1 => 26i32..=30]
}

/// The resistance between a node and ground, by joining nodes until two are left (the star-mesh
/// transform). It only adds, multiplies and divides positive numbers, so it keeps nearly all digits
/// whatever the values are.
fn resistance(nodes: usize, edges: &[(usize, usize, i32)], from: usize) -> f64 {
    let mut conductance = vec![vec![0.0; nodes]; nodes];
    for &(a, b, decade) in edges {
        if a != b {
            conductance[a][b] += 10f64.powi(-decade);
            conductance[b][a] = conductance[a][b];
        }
    }
    for star in (1..nodes).filter(|&node| node != from) {
        let arms = conductance[star].clone();
        let sum: f64 = arms.iter().sum();
        for a in 0..nodes {
            for b in 0..nodes {
                if a != b && a != star && b != star {
                    conductance[a][b] += arms[a] * arms[b] / sum;
                }
            }
        }
        for node in 0..nodes {
            conductance[star][node] = 0.0;
            conductance[node][star] = 0.0;
        }
    }
    1.0 / conductance[from][0]
}
