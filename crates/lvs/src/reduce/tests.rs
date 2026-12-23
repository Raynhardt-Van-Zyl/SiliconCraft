use proptest::prelude::*;
use siliconcraft_netlist::{Dialect, Netlist, parse, write};

use super::*;

fn top(ports: &str, cards: &str) -> Netlist {
    parse(&format!("title\n.subckt top {ports}\n{cards}\n.ends"), Dialect::Ngspice).unwrap()
}

const ALL_WIDTHS: Reduction = Reduction { parallel_transistors: ParallelTransistors::AddWidths, parallel_capacitors: true, series_resistors: true };
const ALL_MULTIPLIERS: Reduction = Reduction { parallel_transistors: ParallelTransistors::AddMultipliers, ..ALL_WIDTHS };

/// The cards after reduction, and the merges as `device: from`.
fn reduced(ports: &str, cards: &str, rules: &Reduction) -> (Vec<String>, Vec<String>) {
    let Reduced { circuit, merges } = reduce(Source { netlist: &top(ports, cards), top: "top" }, rules).unwrap();
    let text = write(&Netlist { subcircuits: vec![circuit], ..Netlist::default() }, Dialect::Spice3).unwrap();
    let cards = text.lines().filter(|line| !line.is_empty() && !line.starts_with('.')).map(str::to_owned).collect();
    (cards, merges.iter().map(|merge| format!("{}: {}", merge.device, merge.from.join(" "))).collect())
}

#[track_caller]
fn unchanged(ports: &str, cards: &str) {
    for rules in [ALL_WIDTHS, ALL_MULTIPLIERS] {
        assert_eq!(reduced(ports, cards, &rules), (cards.lines().map(str::to_owned).collect(), Vec::new()));
    }
}

#[test]
fn fingers_add_their_widths_and_the_areas_at_each_net() {
    let cards = "\
M1 d g s b nch w=1u l=0.1u ad=1p as=2p pd=1u ps=2u
R1 d x 1
M2 s g d b NCH L=100n W=2u as=10p ad=20p ps=10u pd=20u m=3
M3 d g s b nch w=1u l=0.2u ad=1p as=2p pd=1u ps=2u";
    let (after, merges) = reduced("d g s b x", cards, &ALL_WIDTHS);
    // M2 is turned around, so its source areas are at d.
    assert_eq!(after[0], "M1 d g s b nch w=0.000007 l=0.1u ad=0.000000000031 as=0.000000000062 pd=0.000031 ps=0.000062");
    assert_eq!(after[1..], ["R1 d x 1", "M3 d g s b nch w=1u l=0.2u ad=1p as=2p pd=1u ps=2u"]);
    assert_eq!(merges, ["M1: M1 M2"]);
    // A single device turns `m` into width too, so that it equals two fingers.
    assert_eq!(
        reduced("d g s b", "M1 d g s b nch w=1u l=1u m=2", &ALL_WIDTHS),
        (vec!["M1 d g s b nch w=0.000002 l=1u".into()], vec!["M1: M1".into()])
    );
}

#[test]
fn equal_transistors_add_their_multipliers() {
    let cards = "\
M1 d g s b nch w=1u nf=2 ad=1p as=2p
M2 s g d b nch W=1e-6 ad=2p as=1p m=3 NF=2
M3 d g s b nch w=2u nf=2 ad=1p as=2p
M4 s g d b nch w=1u nf=2 ad=1p as=2p";
    let (after, merges) = reduced("d g s b", cards, &ALL_MULTIPLIERS);
    assert_eq!(after[0], "M1 d g s b nch w=1u nf=2 ad=1p as=2p m=4");
    assert_eq!(after[1..], cards.lines().skip(2).collect::<Vec<_>>());
    assert_eq!(merges, ["M1: M1 M2"]);
    // An area at only one end is not the same area at the other.
    unchanged("d g s b", "M1 d g s b nch nf=1 ad=1p\nM2 d g s b nch nf=1 as=1p");
    let (after, _) = reduced("d g s b", "M1 d g s b nch nf=1 ad=1p\nM2 s g d b nch nf=1 as=1p", &ALL_MULTIPLIERS);
    assert_eq!(after, ["M1 d g s b nch nf=1 ad=1p m=2"]);
}

#[test]
fn capacitors_add_and_resistor_chains_add() {
    let cards = "C1 a b 1.5f\nR1 a x 1k\nR2 y x 0.5\nC2 b a c=2f m=2\nR3 y b 2k m=1\nC3 a a 1p";
    let (after, merges) = reduced("a b", cards, &ALL_WIDTHS);
    assert_eq!(after, ["C1 a b 0.0000000000000055", "R1 a b 3000.5", "C3 a a 1p"]);
    assert_eq!(merges, ["C1: C1 C2", "R1: R1 R2 R3"]);
    // Merges are listed in the order of the devices.
    assert_eq!(reduced("a b", "R1 a x 1\nC1 a b 1\nR2 x b 1\nC2 a b 1", &ALL_WIDTHS).1, ["R1: R1 R2", "C1: C1 C2"]);
    // A value that has a name gives way to the sum.
    assert_eq!(reduced("a b", "C1 a b C=1\nC2 a b 2\nR1 a x r=1\nR2 x b 2", &ALL_WIDTHS).0, ["C1 a b 3", "R1 a b 3"]);
    // The first resistor keeps its direction.
    assert_eq!(reduced("a b", "R1 x a 1\nR2 x b 2", &ALL_WIDTHS).0, ["R1 b a 3"]);
    // A ring with one connection to the rest ends as one resistor on that net.
    assert_eq!(reduced("a", "R1 a x 1\nR2 x y 1\nR3 y a 1", &ALL_WIDTHS).0, ["R1 a a 3"]);
    assert_eq!(reduced("", "R1 z x 1\nR2 x y 1\nR3 y z 1", &ALL_WIDTHS).0, ["R1 y y 3"]);
}

#[test]
fn what_is_not_exact_or_needs_a_pdk_rule_stays() {
    // Stacked transistors, different lengths, models and bulks, and one transistor on other nets.
    unchanged("d g s b", "M1 d g x b nch w=1u l=1u\nM2 x g s b nch w=1u l=1u");
    unchanged(
        "d g s b",
        "M1 d g s b nch w=1u l=1u\nM2 d g s b nch w=1u l=2u\nM3 d g s b pch w=1u l=1u\nM4 d g s s nch w=1u l=1u\nM5 g d s b nch w=1u l=1u",
    );
    unchanged("a b", "R1 a b 1\nR2 a b 1\nC1 a x 1\nC2 x b 1\nD1 a b dio\nD2 a b dio\nL1 a b 1\nL2 a b 1");
    // Models and parameters of resistors and capacitors.
    unchanged("a b", "R1 a x 1 rpoly\nR2 x b 1 rpoly\nC1 a b 1 cmim\nC2 a b 1 cmim\nC3 a b 1 ic=0\nC4 a b 1 ic=0");
    unchanged("a b", "R1 a x 1 tc1=1\nR2 x b 1 tc1=1\nR3 a y 1 m=2\nR4 y b 1 m=2");
    // Nets that something else could be connected to.
    unchanged("a b x", "R1 a x 1\nR2 x b 1");
    for net in ["0", "vdd!"] {
        unchanged("a b", &format!("R1 a {net} 1\nR2 {net} b 1"));
    }
    assert_eq!(reduced("a b", "R1 a gnd 1\nR2 0 b 1", &ALL_WIDTHS), (vec!["R1 a 0 1".to_owned(), "R2 0 b 1".to_owned()], vec![]));
    unchanged("a b c", "R1 a x 1\nR2 x b 1\nC1 x c 1");
    // Multipliers that are not whole, and numbers outside the limits.
    unchanged("a b", "C1 a b 1 m=1.5\nC2 b b 1 m=0.5");
    unchanged("d g s b", "M1 d g s b nch w=3u l=1u m=1.5\nM2 d g s b nch w=3u l=1u m=0");
    unchanged("a b", "R1 a x 1e-40\nR2 x b 1e-40\nC1 a b 1e40\nC2 a b 1e40");
    // Sums that need more than 36 digits.
    unchanged("a b", "C1 a b 1e35\nC2 a b 0.5\nR1 a x 999999999999999999.000000000000000001\nR2 x b 1");
    unchanged("a b", "C1 a b 5e35\nC2 a b 5e35");
    unchanged("d g s b", "M1 d g s b nch w=1u nf=1\nM2 d g s b nch w=1u nf=1 m=999999999999999999.000000000000000001");
    // Lengths that differ or cannot be read, widths that are not positive, and areas that one of two transistors does not
    // give.
    unchanged("d g s b", "M1 d g s b nch w=1u l=1e-19\nM2 d g s b nch w=1u l=2e-19");
    assert_eq!(reduced("d g s b", "M1 d g s b nch w=1u l=1e-40\nM2 d g s b nch w=1u l=1e-40", &ALL_WIDTHS).1, Vec::<String>::new());
    unchanged("d g s b", "M1 d g s b nch w=0 l=1u\nM2 d g s b nch w=1u l=1u\nM3 d g s b nch w=-1u l=1u");
    unchanged("d g s b", "M1 d g s b nch w=1u l=1u ad=1p\nM2 d g s b nch w=1u l=1u\nM3 d g s b nch w=1u l=1u pd=1u");
    // Parameters whose meaning after a merge depends on the model keep widths apart.
    let fingers = "M1 d g s b nch w=1u l=1u nf=1\nM2 d g s b nch w=1u l=1u nf=1";
    assert_eq!(reduced("d g s b", fingers, &ALL_WIDTHS).1, Vec::<String>::new());
    assert_eq!(reduced("d g s b", fingers, &ALL_MULTIPLIERS).0, ["M1 d g s b nch w=1u l=1u nf=1 m=2"]);
    // The default merges nothing.
    assert_eq!(reduced("a b", "C1 a b 1\nC2 a b 1", &Reduction::default()).1, Vec::<String>::new());
}

/// Very small and very large values add up like any others.
#[test]
fn values_of_any_size_add_up() {
    let cards = "C1 a b 1.2345f\nC2 b a 1.2345f m=2\nR1 a x 1e35\nR2 x b 1\nC3 a a 1e-36\nC4 a a 1e-36 m=100000000000000000000000000000000000";
    let whole = "R1 a b 100000000000000000000000000000000001";
    assert_eq!(reduced("a b", cards, &ALL_WIDTHS).0, ["C1 a b 0.0000000000000037035", whole, "C3 a a 0.100000000000000000000000000000000001"]);
    let fingers = "M1 d g s b nch w=1.23456789f l=1u ad=1.2345e-30\nM2 s g d b nch w=1e-24 l=1000n as=1e-34 m=3";
    let sum = "M1 d g s b nch w=0.000000000000001234567893 l=1u ad=0.0000000000000000000000000000012348";
    assert_eq!(reduced("d g s b", fingers, &ALL_WIDTHS).0, [sum]);
    let copies = "M1 d g s b nch w=1.2345f m=1e34\nM2 d g s b nch w=0.0012345p m=0.5";
    assert_eq!(reduced("d g s b", copies, &ALL_MULTIPLIERS).0, ["M1 d g s b nch w=1.2345f m=10000000000000000000000000000000000.5"]);
}

/// Circuits with the same parts match in whatever order those come, also where some of the sums do not fit a decimal.
#[test]
fn the_order_of_a_chain_does_not_matter() {
    let chain = |values: [&str; 3]| format!("R1 a x {}\nR2 x y {}\nR3 y b {}", values[0], values[1], values[2]);
    // One half does not fit beside 1e35, and both halves do.
    for values in [["1e35", "0.5", "0.5"], ["0.5", "1e35", "0.5"], ["0.5", "0.5", "1e35"]] {
        assert_eq!(reduced("a b", &chain(values), &ALL_WIDTHS).0, ["R1 a b 100000000000000000000000000000000001"]);
    }
    // The first two fit, and the whole does not.
    let values = ["999999999999999998", "1", "1.000000000000000001"];
    unchanged("a b", &chain(values));
    let turned = chain([values[2], values[1], values[0]]);
    let (one, other) = (top("a b", &chain(values)), top("b a", &turned.replace("a x", "b x").replace("y b", "y a")));
    let options = crate::CompareOptions { reduction: ALL_WIDTHS, ..crate::CompareOptions::default() };
    assert!(crate::compare(Source { netlist: &one, top: "top" }, Source { netlist: &other, top: "top" }, &options).unwrap().matched());
}

/// Every value is worked out for its instance before devices are compared or added.
#[test]
fn expressions_and_parameters_are_worked_out_first() {
    let (after, merges) = reduced("a b r=1k half={r/2}", "R1 a x {r}\nR2 x b {half}\nC1 a b {r*1p}\nC2 a b 1n", &ALL_WIDTHS);
    assert_eq!((after, merges.len()), (vec!["R1 a b 1500".to_owned(), "C1 a b 0.000000002".to_owned()], 2));

    // The transistors of two instances have one text for their width, and it means 1u in one and 3u in the other.
    let text = |parameters: &str| {
        format!(
            "title\n.subckt cell d g s b w=1u {parameters}\nM1 d g s b nch w={{w}} l=1u delvto=dvt\n.ends\n.subckt mid d g s b dvt=1m\n\
             X1 d g s b cell\n.ends\n.subckt top d g s b\nX1 d g s b mid\nX2 d g s b cell w=3u\nX3 d g s b cell m=2\n.ends"
        )
    };
    let reduced = |text: &str, rules: &Reduction| reduce(Source { netlist: &parse(text, Dialect::Ngspice).unwrap(), top: "top" }, rules);
    let Reduced { circuit, merges } = reduced(&text("dvt=2m"), &ALL_MULTIPLIERS).unwrap();
    let devices: Vec<_> = circuit.devices.iter().map(|device| (device.name.as_str(), device.parameters[0].1.as_str())).collect();
    assert_eq!(devices, [("M.X1.X1.M1", "0.000001"), ("M.X2.M1", "0.000003")]);
    assert_eq!(circuit.devices[0].parameters.last(), Some(&("m".to_owned(), "3".to_owned())));
    assert_eq!(merges, [Merge { device: "M.X1.X1.M1".into(), from: vec!["M.X1.X1.M1".into(), "M.X3.M1".into()] }]);
    // Without a parameter of its own, `dvt` may be 1m in the first instance and nothing in the others.
    let refusal = reduced(&text(""), &ALL_MULTIPLIERS).unwrap_err().to_string();
    assert!(refusal.starts_with("lvs::reduce ") && refusal.contains("is the word \"dvt\", which has a value only outside \"cell\""), "{refusal}");

    for (value, reason) in [("{r}", "\"r\" at character 2 is not defined"), ("{1/3}", "no finite decimal")] {
        let netlist = top("a b", &format!("R1 a x {value}\nR2 x b {value}"));
        let refusal = reduce(Source { netlist: &netlist, top: "top" }, &ALL_WIDTHS).unwrap_err().to_string();
        assert!(refusal.starts_with("lvs::reduce ") && refusal.contains(reason), "{refusal}");
    }
}

/// A device that cannot be merged does not keep those beside it apart.
#[test]
fn a_multiplier_that_is_not_whole_stays_alone() {
    let cards = "\
M1 d g s b nch w=1u l=1u m=1.5
M2 d g s b nch w=1u l=1u
M3 s g d b nch w=2u l=1u
C1 d s 1p m=0.5
C2 d s 1p
C3 s d 1p m=2";
    let (after, merges) = reduced("d g s b", cards, &ALL_WIDTHS);
    let single = ["M1 d g s b nch w=1u l=1u m=1.5", "M2 d g s b nch w=0.000003 l=1u", "C1 d s 1p m=0.5", "C2 d s 0.000000000003"];
    assert_eq!((after, merges), (single.map(str::to_owned).to_vec(), vec!["M2: M2 M3".into(), "C2: C2 C3".into()]));
}

/// With both ends on one net, as in a gate capacitor, either end can be the drain. The sums must not depend on it.
#[test]
fn fingers_with_both_ends_on_one_net_add_up_whichever_way_they_turn() {
    let fingers = |second: &str| top("g s b", &format!("M1 s g s b nch w=1u l=1u ad=1p as=2p pd=5u ps=4u\nM2 s g s b nch w=1u l=1u {second}"));
    let (layout, schematic) = (fingers("ad=1p as=2p pd=5u ps=4u"), fingers("ad=2p as=1p pd=4u ps=5u"));
    let options = crate::CompareOptions { reduction: ALL_WIDTHS, ..crate::CompareOptions::default() };
    let report = crate::compare(Source { netlist: &layout, top: "top" }, Source { netlist: &schematic, top: "top" }, &options).unwrap();
    assert!(report.matched(), "{:?}", report.verdict);
}

/// The body resistances of drain and source belong to their ends, like the areas.
#[test]
fn resistances_of_one_end_keep_exchanged_transistors_apart() {
    unchanged("d g s b", "M1 d g s b nch w=1u rbdb=1 rbsb=2 rbpd=3 rbps=4\nM2 s g d b nch w=1u rbdb=1 rbsb=2 rbpd=3 rbps=4");
    unchanged("d g s b", "M1 d g s b nch w=1u geo=1\nM2 s g d b nch w=1u geo=1");
    let cards = "M1 d g s b nch w=1u rbdb=1 rbsb=2 rbpd=3 rbps=4\nM2 s g d b nch w=1u rbdb=2 rbsb=1 rbpd=4 rbps=3";
    assert_eq!(reduced("d g s b", cards, &ALL_MULTIPLIERS).0, ["M1 d g s b nch w=1u rbdb=1 rbsb=2 rbpd=3 rbps=4 m=2"]);
}

#[test]
fn unread_files_and_broken_devices_are_refused() {
    let mut netlist = top("a", "R1 a 0 1");
    netlist.includes.push("more.sp".into());
    let refusal = reduce(Source { netlist: &netlist, top: "top" }, &ALL_WIDTHS).unwrap_err().to_string();
    assert!(refusal.starts_with("lvs::reduce ") && refusal.contains("\"more.sp\", which has not been read"), "{refusal}");
    let mut netlist = top("a", "R1 a 0 1");
    netlist.subcircuits[0].devices[0].terminals.pop();
    let refusal = reduce(Source { netlist: &netlist, top: "top" }, &ALL_WIDTHS).unwrap_err().to_string();
    assert!(refusal.contains("\"R1\" has 1 terminals, which does not fit element R"), "{refusal}");
}

#[test]
fn long_chains_take_linear_time() {
    let mut cards: Vec<_> = (0..50_000).map(|index| format!("R{index} n{index} n{} 1", index + 1)).collect();
    // Join them from both ends and from the middle.
    cards.rotate_left(20_000);
    let (after, merges) = reduced("n0 n50000", &cards.join("\n"), &ALL_WIDTHS);
    assert_eq!((after.len(), merges.len()), (1, 1));
    assert!(after[0].ends_with(" 50000"), "{after:?}");
}

/// The conductances between the outside nets, with all inside nets eliminated.
fn conductances(circuit: &Subcircuit) -> Vec<Vec<f64>> {
    let mut nets: Vec<String> = circuit.ports.clone();
    circuit.devices.iter().flat_map(|device| &device.terminals).for_each(|net| {
        if !nets.contains(net) {
            nets.push(net.clone())
        }
    });
    let mut matrix = vec![vec![0.0; nets.len()]; nets.len()];
    for device in &circuit.devices {
        let [a, b] = [0, 1].map(|end| nets.iter().position(|net| *net == device.terminals[end]).unwrap());
        let conductance = 1.0 / device.value.as_ref().unwrap().parse::<f64>().unwrap();
        for (row, column, sign) in [(a, a, 1.0), (b, b, 1.0), (a, b, -1.0), (b, a, -1.0)] {
            matrix[row][column] += sign * conductance;
        }
    }
    for inside in (circuit.ports.len()..nets.len()).rev() {
        let pivot = matrix[inside][inside];
        for row in (0..inside).filter(|_| pivot.abs() > 1e-9) {
            let factor = matrix[row][inside] / pivot;
            for column in 0..inside {
                matrix[row][column] -= factor * matrix[inside][column];
            }
        }
        matrix.truncate(inside);
    }
    matrix.into_iter().map(|row| row[..circuit.ports.len()].to_vec()).collect()
}

proptest! {
    /// Merging series resistors changes nothing that can be measured at the ports.
    #[test]
    fn resistor_networks_keep_their_conductances(edges in prop::collection::vec((0..7_usize, 0..7_usize, 1..9_u32), 1..10)) {
        let nets = ["a", "b", "c", "w", "x", "y", "z"];
        let cards: Vec<_> = edges.iter().enumerate().map(|(index, (a, b, value))| format!("R{index} {} {} {value}", nets[*a], nets[*b])).collect();
        let netlist = top("a b c", &cards.join("\n"));
        let Reduced { circuit, merges } = reduce(Source { netlist: &netlist, top: "top" }, &ALL_WIDTHS)?;
        let gone: usize = merges.iter().map(|merge| merge.from.len() - 1).sum();
        prop_assert_eq!(circuit.devices.len() + gone, edges.len());
        for (row, other) in conductances(&netlist.subcircuits[0]).iter().zip(conductances(&circuit)) {
            for (a, b) in row.iter().zip(other) {
                prop_assert!((a - b).abs() < 1e-9, "{a} became {b}");
            }
        }
        // Nothing is left to merge.
        let once = Netlist { subcircuits: vec![circuit.clone()], ..Netlist::default() };
        prop_assert_eq!(reduce(Source { netlist: &once, top: "top" }, &ALL_WIDTHS)?, Reduced { circuit, merges: Vec::new() });
    }

    /// The total width and capacitance between any nets stay, in whatever order the devices come.
    #[test]
    fn totals_stay_and_order_does_not_matter(
        fingers in prop::collection::vec((0..2_usize, any::<bool>(), 1..50_u64, 1..4_u64), 1..8),
        order in any::<prop::sample::Index>(),
    ) {
        let mut cards: Vec<_> = fingers.iter().enumerate().flat_map(|(index, &(gate, turned, width, m))| {
            let (drain, source) = if turned { ("s", "d") } else { ("d", "s") };
            [format!("M{index} {drain} g{gate} {source} b nch w={width}n l=1u m={m}"), format!("C{index} {drain} {source} {width}p m={m}")]
        }).collect();
        let ports = "d s b g0 g1";
        let (netlist, first) = (top(ports, &cards.join("\n")), order.index(cards.len()));
        cards.rotate_left(first);
        let Reduced { circuit, .. } = reduce(Source { netlist: &netlist, top: "top" }, &ALL_WIDTHS)?;
        for gate in 0..2 {
            let expected: u64 = fingers.iter().filter(|finger| finger.0 == gate).map(|&(_, _, width, m)| width * m).sum();
            let found: Vec<_> = circuit.devices.iter().filter(|device| device.element == 'M' && device.terminals[1] == format!("g{gate}")).collect();
            prop_assert_eq!(found.len(), usize::from(expected > 0));
            for device in found {
                prop_assert_eq!(Value::read(&device.parameters[0].1), Value::read(&format!("{expected}n")));
                prop_assert_eq!(device.parameters.iter().filter(|(name, value)| name == "m" && value != "1").count(), 0);
            }
        }
        let capacitance: u64 = fingers.iter().map(|&(_, _, width, m)| width * m).sum();
        let found: Vec<_> = circuit.devices.iter().filter(|device| device.element == 'C').collect();
        prop_assert_eq!(found.len(), 1);
        prop_assert_eq!(Value::read(found[0].value.as_ref().unwrap()), Value::read(&format!("{capacitance}p")));

        let options = crate::CompareOptions { reduction: ALL_WIDTHS, ..crate::CompareOptions::default() };
        let shuffled = top(ports, &cards.join("\n"));
        let sources = [&shuffled, &netlist].map(|netlist| Source { netlist, top: "top" });
        let matched = crate::compare(sources[0], sources[1], &options)?.matched();
        prop_assert!(matched);
    }
}
