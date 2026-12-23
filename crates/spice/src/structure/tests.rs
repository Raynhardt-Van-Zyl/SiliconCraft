use proptest::prelude::*;

use super::*;
use crate::testing::{Bench, bench, dc, wave};
use crate::{Analysis, InitialCondition, TransientSetup, ac, dc as operating};

fn still(bench: &Bench) -> Vec<Problem> {
    let mna = bench.mna();
    operating::structure(&mna, &operating::unheld(&mna))
}

fn start(bench: &Bench, initial: &[(&str, f64)]) -> Vec<Problem> {
    let initial = initial.iter().map(|(element, value)| InitialCondition { element: (*element).into(), value: *value }).collect();
    let setup = TransientSetup { initial, ..TransientSetup::new(1.0) };
    crate::transient::problems(&bench.mna(), &setup).expect("the initial conditions must be accepted")
}

fn strings(names: &[&str]) -> Vec<String> {
    names.iter().map(|name| (*name).to_owned()).collect()
}

fn no_path(nets: &[&str], through: &[&str]) -> Problem {
    Problem::NoPathToGround { nets: strings(nets), through: strings(through) }
}

fn closed(elements: &[&str]) -> Problem {
    Problem::Loop { elements: strings(elements) }
}

#[test]
fn series_capacitors_float_only_without_a_frequency() {
    let circuit = bench("C1 a b 1e-9\nC2 b 0 1e-9", &[wave("V1", "a", "0", 1.0, 0.0)]);
    assert_eq!(still(&circuit), [no_path(&["b"], &["C1", "C2"])]);
    assert_eq!(ac::structure_at(&circuit.mna(), &[1.0]).1, []);
    assert_eq!(ac::structure_at(&circuit.mna(), &[0.0, 1.0]).1, [no_path(&["b"], &["C1", "C2"])]);
    assert_eq!(start(&circuit, &[]), [no_path(&["b"], &["C1", "C2"])]);
    assert_eq!(start(&circuit, &[("c2", 0.0)]), []);
    assert_eq!(start(&circuit, &[("C1", 0.0)]), []);
    assert_eq!(start(&circuit, &[("C1", 0.0), ("C2", 0.0)]), [closed(&["C1", "C2", "V1"])]);
}

#[test]
fn an_inductor_across_a_source_is_a_loop_only_without_a_frequency() {
    let circuit = bench("L1 a 0 1e-6", &[wave("V1", "a", "0", 1.0, 0.0)]);
    assert_eq!(still(&circuit), [closed(&["L1", "V1"])]);
    assert_eq!(ac::structure_at(&circuit.mna(), &[1.0]).1, []);
    assert_eq!(start(&circuit, &[("L1", 0.0)]), []);
}

#[test]
fn voltage_sources_in_parallel_are_always_a_loop() {
    let circuit = bench("R1 a 0 1", &[wave("V1", "a", "0", 1.0, 0.0), dc("V2", "0", "a", 1.0)]);
    assert_eq!(still(&circuit), [closed(&["V1", "V2"])]);
    assert_eq!(ac::structure_at(&circuit.mna(), &[1.0]).1, [closed(&["V1", "V2"])]);
    assert_eq!(start(&circuit, &[]), [closed(&["V1", "V2"])]);
}

/// The loop is named in the order in which it runs, without the shorts beside it.
#[test]
fn a_long_loop_is_named_in_order() {
    let circuit = bench("L1 a b 1\nL2 b c 1\nL3 b side 1\nR1 side 0 1\nR2 c 0 1\nL4 c d 1", &[dc("V1", "d", "a", 1.0)]);
    assert_eq!(still(&circuit), [closed(&["L4", "L2", "L1", "V1"])]);
}

#[test]
fn an_element_on_one_net_is_a_loop_if_it_fixes_a_voltage() {
    let circuit = bench("R1 a 0 1\nR2 a a 1\nC1 a a 1\nL1 a a 1", &[dc("V1", "a", "a", 1.0)]);
    assert_eq!(still(&circuit), [closed(&["L1"]), closed(&["V1"])]);
}

#[test]
fn cut_sets_of_current_sources_and_capacitors_are_named() {
    let circuit = bench("C1 a 0 1e-9", &[wave("I1", "0", "a", 1.0, 0.0)]);
    assert_eq!(still(&circuit), [no_path(&["a"], &["C1", "I1"])]);
    assert_eq!(ac::structure_at(&circuit.mna(), &[1.0]).1, []);
    // Two current sources in series cut a net off at every frequency.
    let circuit = bench("R1 a 0 1", &[wave("I1", "a", "m", 1.0, 0.0), wave("I2", "m", "0", 1.0, 0.0)]);
    for problems in [still(&circuit), ac::structure_at(&circuit.mna(), &[1.0]).1, start(&circuit, &[])] {
        assert_eq!(problems, [no_path(&["m"], &["I1", "I2"])]);
    }
    // An inductor held at a current is a current source at the start.
    let circuit = bench("L1 a 0 1e-9", &[dc("I1", "0", "a", 1.0)]);
    assert_eq!(start(&circuit, &[]), []);
    assert_eq!(start(&circuit, &[("L1", 0.0)]), [no_path(&["a"], &["L1", "I1"])]);
}

#[test]
fn ground_must_be_there() {
    let circuit = bench("R1 a b 1", &[dc("V1", "a", "b", 1.0)]);
    assert_eq!(still(&circuit), [Problem::NoGround]);
}

#[test]
fn problems_are_listed_together_up_to_16() {
    let circuit = bench("R1 a 0 1\nR2 far away 1\nC1 a mid 1\nC2 mid far 1\nL1 a 0 1", &[dc("V1", "a", "0", 1.0), dc("V2", "a", "0", 1.0)]);
    let expected = [no_path(&["far", "away"], &["C2"]), no_path(&["mid"], &["C1", "C2"]), closed(&["L1", "V1"]), closed(&["L1", "V2"])];
    assert_eq!(still(&circuit), expected);

    let islands: Vec<_> = (0..40).map(|index| format!("C{index} a n{index} 1")).collect();
    let circuit = bench(&format!("R1 a 0 1\n{}", islands.join("\n")), &[dc("V1", "a", "0", 1.0)]);
    assert_eq!(still(&circuit).len(), MAX_PROBLEMS);
    let loops: Vec<_> = (0..40).map(|index| format!("L{index} a 0 1")).collect();
    let circuit = bench(&loops.join("\n"), &[dc("V1", "a", "0", 1.0)]);
    assert_eq!(still(&circuit).len(), MAX_PROBLEMS);
}

/// Each of 20 sources closes a loop through all inductors. A netlist of 800 bytes can place a million of
/// them, and 16 lists of their names took 2 GB.
#[test]
fn long_loops_are_listed_only_until_they_name_enough() {
    let stages = 8192;
    let chain: Vec<_> = (1..=stages).map(|k| format!("L{k} n{} {} 1", k - 1, if k == stages { "0".into() } else { format!("n{k}") })).collect();
    let sources: Vec<_> = (0..20).map(|index| dc(&format!("V{index}"), "n0", "0", 1.0)).collect();
    let problems = still(&bench(&chain.join("\n"), &sources));
    let named = problems.iter().map(|problem| if let Problem::Loop { elements } = problem { elements.len() } else { 0 });
    assert_eq!(named.collect::<Vec<_>>(), [8193; 8], "the eighth loop passes 65536 names");
}

#[test]
fn texts_name_at_most_8_items() {
    let nets: Vec<_> = (0..320).map(|index| format!("n{index}")).collect();
    let text = Problem::NoPathToGround { nets, through: Vec::new() }.to_string();
    assert!(text.contains("nets \"n0\", ") && text.contains("\"n7\" and 312 more") && !text.contains("\"n8\""), "{text}");
    assert!(text.contains("nothing connects to the rest"), "{text}");
    let text = no_path(&["b"], &["C1", "C2"]).to_string();
    assert!(text.contains("net \"b\"") && text.contains("only \"C1\", \"C2\""), "{text}");
    assert!(closed(&["V1"]).to_string().contains("itself"));
    assert!(closed(&["V1", "L1"]).to_string().contains("\"V1\", \"L1\" fix"));
    assert!(Problem::NoGround.to_string().contains("net 0"));
    let ill = |frequency_hz, movement| Problem::IllConditioned { unknown: "v(out)".into(), frequency_hz, movement }.to_string();
    let text = ill(Some(1e6), Some(0.25));
    assert!(text.contains("v(out) at 1000000.0 Hz") && text.contains("2.5e-1"), "{text}");
    assert!(ill(None, None).contains("singular"));
}

/// The determinant modulo the prime 2^61 - 1.
fn determinant(mut matrix: Vec<Vec<i64>>) -> i128 {
    const PRIME: i128 = (1 << 61) - 1;
    let mut rows: Vec<Vec<i128>> = matrix.drain(..).map(|row| row.into_iter().map(|value| i128::from(value).rem_euclid(PRIME)).collect()).collect();
    let mut result = 1;
    for step in 0..rows.len() {
        let Some(pivot) = (step..rows.len()).find(|&row| rows[row][step] != 0) else { return 0 };
        rows.swap(step, pivot);
        result = result * rows[step][step] % PRIME;
        // The inverse, by Fermat's little theorem.
        let (mut inverse, mut base, mut power) = (1, rows[step][step], PRIME - 2);
        while power > 0 {
            if power & 1 == 1 {
                inverse = inverse * base % PRIME;
            }
            base = base * base % PRIME;
            power >>= 1;
        }
        for row in step + 1..rows.len() {
            let factor = rows[row][step] * inverse % PRIME;
            for column in step..rows.len() {
                rows[row][column] = (rows[row][column] - factor * rows[step][column]).rem_euclid(PRIME);
            }
        }
    }
    result
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(2000))]

    /// The two rules hold exactly when the equations of the operating point have one solution.
    #[test]
    fn the_rules_are_complete(parts in prop::collection::vec((0usize..5, 0usize..8, 0usize..8, 1i64..=9), 1..14)) {
        let mut text = String::from("Rone 0 0 1");
        let mut sources = Vec::new();
        let mut names: Vec<usize> = Vec::new();
        let mut edges = Vec::new();
        for (index, (letter, a, b, conductance)) in parts.into_iter().enumerate() {
            let letter = b"RLCVI"[letter] as char;
            if letter == 'I' && a == b {
                continue;
            }
            names.extend([a, b]);
            edges.push((letter, a, b, conductance));
            let (plus, minus) = (net(a), net(b));
            if "VI".contains(letter) {
                sources.push(dc(&format!("{letter}{index}"), &plus, &minus, 1.0));
            } else {
                text.push_str(&format!("\n{letter}{index} {plus} {minus} 1"));
            }
        }
        // Sources only name nets that something else uses.
        let resistors: Vec<_> = names.iter().map(|&name| format!("\nC9{name} {} {} 1", net(name), net(name))).collect::<std::collections::BTreeSet<_>>().into_iter().collect();
        let circuit = bench(&(text + &resistors.concat()), &sources);

        names.sort_unstable();
        names.dedup();
        names.retain(|&name| name != 0);
        let branches = edges.iter().filter(|(letter, ..)| "LV".contains(*letter)).count();
        let mut matrix = vec![vec![0i64; names.len() + branches]; names.len() + branches];
        let position = |name: usize| names.binary_search(&name).ok();
        let mut branch = names.len();
        for (letter, a, b, conductance) in edges {
            let ends = [(position(a), 1), (position(b), -1)];
            for (net, sign) in ends {
                let Some(net) = net else { continue };
                match letter {
                    'R' => for (other, other_sign) in ends {
                        if let Some(other) = other {
                            matrix[net][other] += sign * other_sign * conductance;
                        }
                    },
                    'L' | 'V' => {
                        matrix[net][branch] += sign;
                        matrix[branch][net] += sign;
                    }
                    _ => {}
                }
            }
            branch += usize::from("LV".contains(letter));
        }
        prop_assert_eq!(still(&circuit).is_empty(), determinant(matrix) != 0, "{}", circuit.text);
    }
}

fn net(index: usize) -> String {
    if index == 0 { "0".into() } else { format!("n{index}") }
}

#[test]
fn diagnosis_reports_the_same_problems() {
    let circuit = bench("C1 a b 1e-9\nC2 b 0 1e-9", &[dc("V1", "a", "0", 1.0)]);
    let found = crate::diagnose_convergence(&circuit.mna(), &Analysis::OperatingPoint);
    assert_eq!(found, Ok(still(&circuit)));
}
