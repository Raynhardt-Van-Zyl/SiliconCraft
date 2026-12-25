//! Groups of circuits that are given as netlists. Those of drawn layouts are in `extract/tests/links.rs`.

use proptest::prelude::*;
use proptest::sample::select;
use siliconcraft_netlist::{Dialect, Netlist, parse};

use super::*;
use crate::compare::compare_and;
use crate::{Check, FingerCount, Mapping, ParallelTransistors, ParameterRule, Reduction};

/// A netlist of one subcircuit `top` with these ports and cards.
fn top(ports: &str, cards: &str) -> Netlist {
    parse(&format!("title\n.subckt top {ports}\n{cards}\n.ends"), Dialect::Ngspice).unwrap()
}

/// Compare two netlists as if every port of the layout had a label and nothing was left open.
fn linked_with(layout: &Netlist, schematic: &Netlist, options: &CompareOptions, effort: Effort) -> (Verdict, Correspondence) {
    let labelled = layout.subcircuits[0].ports.iter().map(|port| (port.clone(), BTreeSet::from([net_key(port)])));
    let evidence = Evidence { labelled: labelled.collect(), ..Evidence::default() };
    let [layout, schematic] = [layout, schematic].map(|netlist| Source { netlist, top: "top" });
    let (report, links) = compare_and(layout, schematic, options, None, effort, |compared| Correspondence::new(compared, &evidence)).unwrap();
    (report.verdict, links)
}

fn linked(layout: &Netlist, schematic: &Netlist) -> Correspondence {
    linked_with(layout, schematic, &CompareOptions::default(), EFFORT).1
}

/// The compared devices of the group of a device, each side sorted and with merged ones joined by `+`.
#[track_caller]
fn group(links: &Correspondence, side: Side, name: &str) -> [String; 2] {
    let Linked::Group(at) = links.device(side, name) else { panic!("{name} is {:?}", links.device(side, name)) };
    let DeviceGroup { layout, schematic, .. } = &links.device_groups()[at];
    [layout, schematic].map(|members| {
        let mut members: Vec<String> = members.iter().map(|parts| parts.join("+")).collect();
        members.sort_unstable();
        members.join(" ")
    })
}

#[track_caller]
fn net_group(links: &Correspondence, side: Side, name: &str) -> [String; 2] {
    let Linked::Group(at) = links.net(side, name) else { panic!("{name} is {:?}", links.net(side, name)) };
    let NetGroup { layout, schematic } = &links.net_groups()[at];
    [layout, schematic].map(|nets| {
        let mut nets = nets.clone();
        nets.sort_unstable();
        nets.join(" ")
    })
}

const NAND: &str = "\
MPA y a vdd vdd pch w=2u l=100n
MPB y b vdd vdd pch w=2u l=100n
MNA y a mid vss nch w=2u l=100n
MNB mid b vss vss nch w=2u l=100n";

#[test]
fn a_circuit_without_symmetry_has_only_pairs() {
    let layout = top(
        "VSS VDD Y B A",
        "\
M1 VSS B n7 VSS NCH L=0.1u W=2.0U
M2 VDD B Y VDD PCH L=1e-7 W=2e-6
M3 n7 A Y VSS nch L=100n W=2u m=1
M4 VDD A Y VDD pch L=100n W=2u",
    );
    let links = linked(&layout, &top("a b y vdd vss", NAND));
    assert_eq!((links.basis(), links.findings(), links.device_groups().len(), links.net_groups().len()), (Basis::Match, 0, 4, 6));
    for (own, other) in [("m1", "MNB"), ("M2", "MPB"), ("M3", "MNA"), ("M4", "MPA")] {
        assert_eq!(group(&links, Side::Layout, own), [own.to_uppercase(), other.to_owned()]);
        assert_eq!(links.device(Side::Layout, own), links.device(Side::Schematic, other));
    }
    assert_eq!(net_group(&links, Side::Schematic, "MID"), ["n7", "mid"]);
    assert_eq!(links.device(Side::Layout, "MNB"), Linked::None(Unlinked::NotCompared), "a name of the other side");
    assert_eq!(links.net(Side::Schematic, "n7"), Linked::None(Unlinked::NotCompared));
}

/// The mapping of such a match lists pairs, and they are arbitrary.
#[test]
fn equal_transistors_are_one_group_whatever_they_are_called_and_however_they_are_listed() {
    let cards = ["y a vss vss n w=1u", "y a vss vss n w=1u"];
    let schematic = top("a y vss", &format!("M1 {}\nM2 {}", cards[0], cards[1]));
    for layout in [
        "M1 y a vss vss n w=1u\nM2 y a vss vss n w=1u",
        "M2 vss a y vss n w=1u\nM1 y a vss vss n w=1u",
        "M8 y a vss vss n w=1u\nM9 y a vss vss n w=1u",
    ] {
        let (verdict, links) = linked_with(&top("a y vss", layout), &schematic, &CompareOptions::default(), EFFORT);
        assert!(matches!(verdict, Verdict::Matched(Mapping { devices, .. }) if devices.len() == 2));
        assert_eq!((links.basis(), links.device_groups().len()), (Basis::Match, 1));
        assert_eq!(group(&links, Side::Schematic, "M1")[1], "M1 M2");
        assert_eq!(group(&links, Side::Schematic, "M1")[0].split(' ').count(), 2);
        assert_eq!(links.device(Side::Schematic, "M1"), links.device(Side::Schematic, "M2"));
    }
    // One symmetric pair does not make the others uncertain.
    let more = "\nM3 y b vss vss n w=1u";
    let [layout, schematic] = [("M8", "M9", "M7"), ("M1", "M2", "M3")]
        .map(|(one, two, three)| top("a b y vss", &format!("{one} y a vss vss n w=1u\n{two} y a vss vss n w=1u{}", more.replace("M3", three))));
    let links = linked(&layout, &schematic);
    assert_eq!(
        (group(&links, Side::Schematic, "M3"), group(&links, Side::Schematic, "M1")),
        (["M7", "M3"].map(str::to_owned), ["M8 M9", "M1 M2"].map(str::to_owned))
    );
}

/// Two latches that nothing outside tells apart. Refinement keeps the halves of both together.
#[test]
fn a_port_tells_symmetric_parts_apart_and_a_name_does_not() {
    let half = |name: &str, own: &str, other: &str| format!("{name} {own} {other} vss vss n w=1u\n");
    let latch = |ports: &str, first: &str, second: &str| top(ports, &(half(first, "q", "x") + &half(second, "x", "q")));
    let links = linked(&latch("vss", "M1", "M2"), &latch("vss", "M1", "M2"));
    assert_eq!(group(&links, Side::Layout, "M1"), ["M1 M2", "M1 M2"]);
    assert_eq!(net_group(&links, Side::Layout, "q"), ["q x", "q x"]);
    // With a port on one of the nets, only one pairing is left. A device that has the name of another does not count.
    let links = linked(&latch("vss q", "M2", "M1"), &latch("vss q", "M1", "M2"));
    assert_eq!((links.basis(), group(&links, Side::Layout, "M1")), (Basis::Match, ["M1", "M2"].map(str::to_owned)));
    assert_eq!(net_group(&links, Side::Schematic, "x"), ["x", "x"]);
}

#[test]
fn a_missing_port_name_leaves_values_in_force() {
    let cards = "M1 y en a vss n w=1u\nM2 y en a vss n w=2u\nM3 a b vss vss n w=1u";
    let layout = top("b y vss", &cards.replace("en", "_net4").replace("M1", "M9"));
    let links = linked(&layout, &top("b en y vss", cards));
    assert_eq!(links.basis(), Basis::ExceptPorts);
    assert_eq!(net_group(&links, Side::Schematic, "en"), ["_net4", "en"]);
    assert_eq!(group(&links, Side::Schematic, "M1"), ["M9", "M1"]);
    assert_eq!(group(&links, Side::Schematic, "M2"), ["M2", "M2"]);
}

#[test]
fn wrong_values_leave_connections_and_never_choose_between_equal_places() {
    let schematic = top("a b y vss", "M1 y a vss vss n w=1u\nM2 y b vss vss n w=2u");
    let links = linked(&top("a b y vss", "M8 y a vss vss n w=3u\nM9 y b vss vss n w=2u"), &schematic);
    assert_eq!((links.basis(), group(&links, Side::Schematic, "M1")), (Basis::Connections, ["M8", "M1"].map(str::to_owned)));
    // Either of the parallel ones may have been drawn wrong, or both.
    let links =
        linked(&top("a y vss", "M8 y a vss vss n w=1u\nM9 y a vss vss n w=3u"), &top("a y vss", "M1 y a vss vss n w=1u\nM2 y a vss vss n w=2u"));
    assert_eq!((links.basis(), group(&links, Side::Schematic, "M1")), (Basis::Connections, ["M8 M9", "M1 M2"].map(str::to_owned)));
    // Another model, and a missing name beside a wrong value.
    let links = linked(&top("a b vss", "M8 y a vss vss p w=1u\nM9 y b vss vss n w=2u"), &schematic);
    assert_eq!((links.basis(), group(&links, Side::Schematic, "M1")), (Basis::Connections, ["M8", "M1"].map(str::to_owned)));
}

#[test]
fn different_circuits_are_linked_by_names_only() {
    let schematic = top("a b y vdd vss", &format!("{NAND}\nM5 x a vss vss nch w=2u l=100n\nR1 y vdd 1k"));
    let layout = top("a b y vdd vss", &format!("{}\nM9 z a vss vss other w=2u l=100n", NAND.replace('M', "ML").replace(" mid", " _net3")));
    let links = linked(&layout, &schematic);
    assert_eq!(links.basis(), Basis::NamedNets);
    assert_eq!(group(&links, Side::Schematic, "MPA"), ["MLPA", "MPA"]);
    assert_eq!(group(&links, Side::Layout, "mlpb"), ["MLPB", "MPB"]);
    assert_eq!(net_group(&links, Side::Schematic, "vdd"), ["vdd", "vdd"]);
    // One terminal of these is inside, and inside names prove nothing.
    for device in ["MNA", "MNB", "M5", "R1"] {
        assert_eq!(links.device(Side::Schematic, device), Linked::None(Unlinked::Undetermined), "{device}");
    }
    assert_eq!(links.net(Side::Schematic, "mid"), Linked::None(Unlinked::Undetermined));
    assert_eq!(links.net(Side::Layout, "_net3"), Linked::None(Unlinked::Undetermined));
    // The schematic has no such model at all.
    assert_eq!(links.device(Side::Layout, "M9"), Linked::None(Unlinked::NoneOfModel));
}

/// A model that is there with other connections is not missing.
#[test]
fn a_device_on_other_named_nets_is_not_missing() {
    let layout = top("a b y vss", "M8 y a vss vss n w=1u\nM9 y a b vss n w=1u");
    let links = linked(&layout, &top("a b y vss", "M1 y a vss vss n w=1u\nM2 y b vss vss n w=1u\nM3 y b vss vss q w=1u"));
    assert_eq!(group(&links, Side::Schematic, "M1"), ["M8", "M1"]);
    assert_eq!(links.device(Side::Schematic, "M2"), Linked::None(Unlinked::NoneConnectedAlike { same_model: 2 }));
    assert_eq!(links.device(Side::Schematic, "M3"), Linked::None(Unlinked::NoneOfModel));
    assert_eq!(links.device(Side::Layout, "M9"), Linked::None(Unlinked::NoneConnectedAlike { same_model: 2 }));
}

/// Groups of unequal size name nobody. The ends are not told apart, because a layout does not say which is which: a
/// schematic with parameters for one end is compared with a layout that has none.
#[test]
fn unequal_groups_and_exchanged_ends() {
    let fingers: String = (1..=4).map(|finger| format!("M{finger} y a vss vss n w=1u\n")).collect();
    let links = linked(&top("a y vss", &fingers), &top("a y vss", "MX y a vss vss n w=4u"));
    assert_eq!((links.basis(), group(&links, Side::Schematic, "MX")), (Basis::NamedNets, ["M1 M2 M3 M4", "MX"].map(str::to_owned)));
    let links = linked(&top("a y vss", "M1 y a vss vss n w=1u\nM2 vss a y vss n w=1u"), &top("a y vss", &fingers.replace("M4", "*")));
    assert_eq!(group(&links, Side::Schematic, "M3"), ["M1 M2", "M1 M2 M3"]);
    let links = linked(&top("a y vss", "M1 vss a y vss n w=1u"), &top("a y vss", "M1 y a vss vss n w=1u geomod=1\nM2 y y y y n w=1u"));
    assert_eq!((links.basis(), group(&links, Side::Schematic, "M1")), (Basis::NamedNets, ["M1", "M1"].map(str::to_owned)));
}

fn merge(parallel_transistors: ParallelTransistors) -> CompareOptions {
    CompareOptions { reduction: Reduction { parallel_transistors, ..Reduction::default() }, ..CompareOptions::default() }
}

/// `nch` counts its fingers with `ng`.
fn counting(parallel_transistors: ParallelTransistors) -> CompareOptions {
    CompareOptions { finger_counts: vec![FingerCount { model: "nch".into(), parameter: "ng".into() }], ..merge(parallel_transistors) }
}

#[test]
fn merged_devices_are_listed_with_all_their_parts() {
    let fingers =
        top("a b y vss", "M1 y a vss vss n w=1u\nM2 y a vss vss n w=1u\nM3 y b vss vss n w=1u\nM4 vss a y vss n w=1u\nM5 y a vss vss n w=1u");
    let single = top("a b y vss", "MX y a vss vss n w=4u\nMY y b vss vss n w=1u");
    let (verdict, links) = linked_with(&fingers, &single, &merge(ParallelTransistors::AddWidths), EFFORT);
    assert!(matches!(verdict, Verdict::Matched(_)));
    for finger in ["M1", "m2", "M4", "M5"] {
        assert_eq!(group(&links, Side::Layout, finger), ["M1+M2+M4+M5", "MX"]);
    }
    assert_eq!(group(&links, Side::Schematic, "MY"), ["M3", "MY"]);
    let multiplied = top("a b y vss", "MX y a vss vss n w=1u m=4\nMY y b vss vss n w=1u");
    let (_, links) = linked_with(&fingers, &multiplied, &merge(ParallelTransistors::AddMultipliers), EFFORT);
    assert_eq!((links.basis(), group(&links, Side::Schematic, "MX")), (Basis::Match, ["M1+M2+M4+M5", "MX"].map(str::to_owned)));
    // Which finger is whose of two merged instances is not known, and one compared device says so.
    let halves = top("a b y vss", "MX y a vss vss n w=2u\nMZ y a vss vss n w=2u\nMY y b vss vss n w=1u");
    let (_, links) = linked_with(&fingers, &halves, &merge(ParallelTransistors::AddWidths), EFFORT);
    assert_eq!(group(&links, Side::Schematic, "MZ"), ["M1+M2+M4+M5", "MX+MZ"]);
}

#[test]
fn an_instance_says_for_how_many_channels_it_stands() {
    let layout = top("d g s b", "M1 d g s b nch w=1u l=1u");
    let ignoring = |name: &str| {
        let parameters = vec![ParameterRule { element: 'M', parameter: name.into(), check: Check::Ignored }];
        CompareOptions { parameters, ..counting(ParallelTransistors::Keep) }
    };
    let channels = |sizes: &str, options: &CompareOptions| {
        let schematic = top("d g s b", &format!("M1 d g s b {sizes}\nR1 d s 1k"));
        let links = linked_with(&layout, &schematic, options, EFFORT).1;
        assert_eq!((links.channels("R1"), links.channels("M2")), (None, None));
        assert_eq!(links.channels("M1"), links.channels("m1"));
        links.channels("M1")
    };
    for how in [ParallelTransistors::Keep, ParallelTransistors::AddMultipliers] {
        for (sizes, expected) in [
            ("nch w=1u l=1u", Some(1)),
            ("nch w=1u l=1u m=3", Some(3)),
            ("NCH w=1u l=1u NG=2", Some(2)),
            ("nch w=1u l=1u ng=2 M=3", Some(6)),
            ("nch w=1u l=1u ng=1 m=1", Some(1)),
            ("nch w=1u l=1u m=0", Some(0)),
            ("nch w=1u l=1u m=1.5", None),
            ("nch w=1u l=1u m=-1", None),
            ("nch w=1u l=1u m=1e18", None),
            // Nothing says what `ng` is for this model.
            ("pch w=1u l=1u ng=2 m=2", Some(2)),
        ] {
            assert_eq!(channels(sizes, &counting(how)), expected, "{sizes}");
        }
    }
    assert_eq!(channels("nch w=1u l=1u ng=2", &counting(ParallelTransistors::AddWidths)), None, "one width can be any number of fingers");
    // What is ignored is not read, but it is known whether it is there.
    for (sizes, ignored, expected) in [("m=2", "m", None), ("ng=1", "m", Some(1)), ("ng=2 m=2", "ng", None), ("m=2", "ng", Some(2))] {
        assert_eq!(channels(&format!("nch w=1u l=1u {sizes}"), &ignoring(ignored)), expected, "{sizes} without {ignored}");
    }
    // The `m` of a block counts for each transistor in it.
    let cell = ".subckt cell d g s b n=1\nM1 d g s b nch w={n*1u} l=1u ng={n}\n.ends";
    let schematic = parse(&format!("title\n{cell}\n.subckt top d g s b\nX1 d g s b cell m=3 n=4\nX2 d g s b cell\n.ends"), Dialect::Ngspice).unwrap();
    let links = linked_with(&layout, &schematic, &counting(ParallelTransistors::AddMultipliers), EFFORT).1;
    assert_eq!(["M.X1.M1", "m.x2.m1"].map(|name| links.channels(name)), [Some(12), Some(1)]);
}

/// With one finger of two, a comparison that puts fingers together has one device on each side. The channels differ.
#[test]
fn a_finger_that_is_missing_or_different_shows_in_the_channels_and_not_in_the_counts() {
    let schematic = top("d g s b", "MX d g s b nch w=2u l=1u ng=2");
    let drawn = |widths: &[&str]| {
        let cards: Vec<_> = widths.iter().zip(1..).map(|(width, finger)| format!("M{finger} d g s b nch w={width} l=1u")).collect();
        top("d g s b", &cards.join("\n"))
    };
    for (how, widths, basis, layout) in [
        (ParallelTransistors::Keep, &["1u", "1u"][..], Basis::NamedNets, "M1 M2"),
        (ParallelTransistors::AddMultipliers, &["1u", "1u"], Basis::Match, "M1+M2"),
        (ParallelTransistors::AddWidths, &["1u", "1u"], Basis::Match, "M1+M2"),
        (ParallelTransistors::Keep, &["1u"], Basis::Connections, "M1"),
        (ParallelTransistors::AddMultipliers, &["1u"], Basis::Connections, "M1"),
        (ParallelTransistors::AddWidths, &["1u"], Basis::Connections, "M1"),
        (ParallelTransistors::Keep, &["1u", "1.5u"], Basis::NamedNets, "M1 M2"),
        (ParallelTransistors::AddMultipliers, &["1u", "1.5u"], Basis::NamedNets, "M1 M2"),
        (ParallelTransistors::AddWidths, &["1u", "1.5u"], Basis::Connections, "M1+M2"),
        // The total is right, and nothing was said about one finger.
        (ParallelTransistors::AddWidths, &["0.5u", "1.5u"], Basis::Match, "M1+M2"),
        (ParallelTransistors::AddWidths, &["2u"], Basis::Match, "M1"),
    ] {
        let links = linked_with(&drawn(widths), &schematic, &counting(how), EFFORT).1;
        assert_eq!((links.basis(), group(&links, Side::Schematic, "MX")), (basis, [layout.to_owned(), "MX".to_owned()]), "{how:?} {widths:?}");
        assert_eq!(links.channels("MX"), (how != ParallelTransistors::AddWidths).then_some(2));
        assert_eq!(links.device(Side::Layout, "M1"), links.device(Side::Schematic, "MX"));
    }
}

/// How many of a model are drawn does not depend on how many of them were merged.
#[test]
fn others_of_the_model_are_counted_before_they_are_merged() {
    let fingers: String = (1..=3).map(|finger| format!("M{finger} y a vss vss nch w=1u\n")).collect();
    // One more transistor, so that the circuits differ in more than values however much is merged.
    let layout = top("a b y vss", &(fingers + "M4 a a a a pch w=1u"));
    let schematic = top("a b y vss", "MX y b vss vss nch w=3u ng=3\nMY y b vss vss nch w=1u");
    for how in [ParallelTransistors::Keep, ParallelTransistors::AddMultipliers, ParallelTransistors::AddWidths] {
        let links = linked_with(&layout, &schematic, &counting(how), EFFORT).1;
        assert_eq!(links.basis(), Basis::NamedNets);
        for (side, name, same_model) in [(Side::Schematic, "MX", 3), (Side::Schematic, "MY", 3), (Side::Layout, "M2", 2)] {
            assert_eq!(links.device(side, name), Linked::None(Unlinked::NoneConnectedAlike { same_model }), "{name} {how:?}");
        }
    }
}

#[test]
fn a_search_that_stopped_leaves_only_names() {
    let resistor = |(index, (a, b)): (usize, (usize, usize))| format!("R{index} n{a} n{b} 1");
    let circulant = |steps: [usize; 2]| {
        let edges = (0..40).flat_map(|net| steps.map(|step| (net, (net + step) % 40)));
        top("a y vss", &(edges.enumerate().map(resistor).collect::<Vec<_>>().join("\n") + "\nM1 y a vss vss n w=1u"))
    };
    let little = Effort { fixed: 100, per_terminal: 0 };
    let (verdict, links) = linked_with(&circulant([1, 5]), &circulant([1, 7]), &CompareOptions::default(), little);
    assert!(matches!(verdict, Verdict::Undecided { .. }), "{verdict:?}");
    assert_eq!((links.basis(), group(&links, Side::Schematic, "M1")), (Basis::NamedNets, ["M1", "M1"].map(str::to_owned)));
    assert_eq!(links.device(Side::Schematic, "R1"), Linked::None(Unlinked::Undetermined));
}

/// A small device: element, nets and a value from few choices, so that circuits are often symmetric.
type Card = (usize, [usize; 4], usize);

const NETS: [&str; 6] = ["a", "b", "x", "y", "z", "0"];
const GROUND: usize = 5;
/// The ports that a small circuit has, without the ground.
const PORTS: [&str; 3] = ["", "a", "a b"];

/// How one side writes the ground, and whether it is a port. A port cannot be called 0.
type Ground = (&'static str, bool);

/// The same for both sides, in the names that each has for it. It has to be a port on both or on neither.
fn grounds() -> impl Strategy<Value = [Ground; 2]> {
    let names = || select(vec!["0", "gnd", "GND"]);
    (names(), names(), any::<bool>()).prop_map(|(left, right, port)| [(left, port), (right, port)])
}

fn small(ports: usize, ground: Ground, prefix: &str, cards: &[Card]) -> Netlist {
    let text = cards.iter().enumerate().map(|(index, &(element, nets, value))| {
        let [a, b, c, d] = nets.map(|net| if net == GROUND { ground.0 } else { NETS[net] });
        match element {
            0 => format!("M{prefix}{index} {a} {b} {c} {d} nch w={}", value + 1),
            1 => format!("R{prefix}{index} {a} {b} {}", value + 1),
            _ => format!("D{prefix}{index} {a} {b} dio {}", value + 1),
        }
    });
    let port = ["", " gnd"][usize::from(ground.1)];
    top(&(PORTS[ports].to_owned() + port), &text.collect::<Vec<_>>().join("\n"))
}

fn letter(card: &Card) -> char {
    ['M', 'R', 'D'][card.0]
}

/// A device in one spelling: the ends of transistors and resistors in order.
fn canonical(&(element, [a, b, c, d], value): &Card, image: &[usize; 6]) -> (usize, [usize; 4], usize) {
    let [a, b, c, d] = [a, b, c, d].map(|net| image[net]);
    match element {
        0 => (0, [a.min(c), b, a.max(c), d], value),
        1 => (1, [a.min(b), a.max(b), 0, 0], value),
        _ => (element, [a, b, 0, 0], value),
    }
}

fn used(cards: &[Card]) -> BTreeSet<usize> {
    cards.iter().flat_map(|card| card.1[..if card.0 == 0 { 4 } else { 2 }].to_vec()).collect()
}

/// Every way to send the nets of one circuit to those of the other, with ports and ground on themselves, that makes
/// the devices equal.
fn isomorphisms(ports: usize, left: &[Card], right: &[Card]) -> Vec<[usize; 6]> {
    if used(left).contains(&GROUND) != used(right).contains(&GROUND) {
        return Vec::new();
    }
    let sorted = |cards: &[Card], image: &[usize; 6]| {
        let mut all: Vec<_> = cards.iter().map(|card| canonical(card, image)).collect();
        all.sort_unstable();
        all
    };
    let goal = sorted(right, &[0, 1, 2, 3, 4, 5]);
    // The nets that are neither a port nor ground, in every order.
    let free: Vec<usize> = (ports..GROUND).collect();
    let orders = (0..free.len().pow(free.len() as u32)).map(|code| {
        let mut image = [0, 1, 2, 3, 4, 5];
        free.iter().enumerate().for_each(|(place, &net)| image[net] = free[code / free.len().pow(place as u32) % free.len()]);
        image
    });
    let is_order = |image: &[usize; 6]| image.iter().collect::<BTreeSet<_>>().len() == 6;
    orders.filter(is_order).filter(|image| sorted(left, image) == goal).collect()
}

fn cards(count: std::ops::Range<usize>, elements: usize) -> impl Strategy<Value = Vec<Card>> {
    let net = 0..NETS.len();
    prop::collection::vec((0..elements, [net.clone(), net.clone(), net.clone(), net], 0..2_usize), count)
}

/// The position in its circuit of each device of a group.
fn numbers(members: &[Vec<String>]) -> Vec<usize> {
    members.iter().flatten().map(|name| name[2..].parse().unwrap()).collect()
}

/// Instances with a pair of nets, the width of a finger, the number of fingers and `m`.
type Fingered = (usize, u64, u64, u64);

/// The instance that a finger was drawn for, by the name of the finger.
fn instance_of(finger: &str) -> usize {
    finger[2..].split('_').next().unwrap().parse().unwrap()
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(1000))]

    /// A layout with every finger of a schematic, or with one of them missing. Each finger is in the group of its own
    /// instance, and the channels of a group say whether all of them are drawn.
    #[test]
    fn channels_say_whether_every_finger_is_drawn(
        instances in prop::collection::vec((0..3_usize, 1..3_u64, 1..4_u64, 1..3_u64), 1..5),
        missing in prop::option::of(any::<prop::sample::Index>()),
        how in select(vec![ParallelTransistors::Keep, ParallelTransistors::AddMultipliers, ParallelTransistors::AddWidths]),
    ) {
        let instances: Vec<Fingered> = instances;
        let nets = ["y a vss vss", "vss b y vss", "x a vss vss"];
        let mut fingers = Vec::new();
        for (index, &(place, width, count, m)) in instances.iter().enumerate() {
            fingers.extend((0..count * m).map(|finger| format!("ML{index}_{finger} {} nch w={width}u l=1u", nets[place])));
        }
        let touched = missing.map(|missing| instance_of(&fingers.remove(missing.index(fingers.len()))));
        let lines = instances.iter().enumerate().map(|(index, (place, width, count, m))| {
            format!("MS{index} {} nch w={}u l=1u ng={count} m={m}", nets[*place], width * count)
        });
        let schematic = top("a b x y vss", &lines.collect::<Vec<_>>().join("\n"));
        let (verdict, links) = linked_with(&top("a b x y vss", &fingers.join("\n")), &schematic, &counting(how), EFFORT);

        let has_folded = how == ParallelTransistors::Keep && instances.iter().any(|(.., count, m)| count * m > 1);
        prop_assert_eq!(matches!(verdict, Verdict::Matched(_)), touched.is_none() && !has_folded);
        for finger in fingers.iter().map(|card| card.split(' ').next().unwrap()) {
            let own = links.device(Side::Schematic, &format!("MS{}", instance_of(finger)));
            prop_assert!(matches!(own, Linked::Group(_)) && links.device(Side::Layout, finger) == own, "{} {:?}", finger, own);
        }
        for DeviceGroup { layout, schematic, .. } in links.device_groups() {
            let drawn: Vec<usize> = layout.iter().flatten().map(|name| instance_of(name)).collect();
            let asked: Vec<usize> = schematic.iter().flatten().map(|name| instance_of(name)).collect();
            prop_assert!(drawn.iter().all(|instance| asked.contains(instance)));
            let channels: Option<u64> = schematic.iter().flatten().map(|name| links.channels(name)).sum();
            let truth = drawn.len() as u64 + u64::from(touched.is_some_and(|touched| asked.contains(&touched)));
            prop_assert_eq!(channels, (how != ParallelTransistors::AddWidths).then_some(truth), "{:?} {:?}", layout, schematic);
        }
    }

    /// Whatever pairing is possible stays within the groups, so a pair on its own is in every possible pairing.
    #[test]
    fn every_possible_pairing_stays_within_the_groups(left in cards(1..7, 3), order in Just([0, 1, 2, 3, 4, 5_usize]).prop_shuffle(), renamed in Just([2, 3, 4_usize]).prop_shuffle(), ports in 0..3_usize, grounds in grounds(), looked_up in select(vec!["0", "gnd", "Gnd"])) {
        let image = [0, 1, renamed[0], renamed[1], renamed[2], 5];
        let right: Vec<Card> = order.iter().filter_map(|&at| left.get(at)).map(|&(element, nets, value)| (element, nets.map(|net| image[net]), value)).collect();
        let links = linked(&small(ports, grounds[0], "L", &left), &small(ports, grounds[1], "S", &right));
        prop_assert_eq!(links.basis(), Basis::Match);
        let possible = isomorphisms(ports, &left, &right);
        prop_assert!(possible.contains(&image) || ports == 0);
        for image in &possible {
            for (at, card) in left.iter().enumerate() {
                let Linked::Group(group) = links.device(Side::Layout, &format!("{}L{at}", letter(card))) else { panic!("{at} has no group") };
                let group = numbers(&links.device_groups()[group].schematic);
                let partners = right.iter().enumerate().filter(|(_, other)| canonical(card, image) == canonical(other, &[0, 1, 2, 3, 4, 5]));
                prop_assert!(partners.into_iter().all(|(partner, _)| group.contains(&partner)), "{at} is not only in {group:?}");
            }
            for &net in &used(&left) {
                let name = if net == GROUND { looked_up } else { NETS[net] };
                let Linked::Group(group) = links.net(Side::Layout, name) else { panic!("{net} has no group") };
                prop_assert!(links.net_groups()[group].schematic.iter().any(|name| net_key(name) == NETS[image[net]]));
            }
        }
        let groups = links.device_groups().iter().map(|group| (group.layout.len(), group.schematic.len()));
        prop_assert!(groups.clone().all(|(layout, schematic)| layout == schematic && layout > 0));
        prop_assert_eq!(groups.map(|(layout, _)| layout).sum::<usize>(), left.len());
    }

    /// Close values are not always close to each other. A group still holds everything within the tolerance.
    #[test]
    fn a_tolerance_never_puts_a_possible_partner_outside(left in prop::collection::vec(95..110_i64, 1..5), right in prop::collection::vec(95..110_i64, 1..5)) {
        let circuit = |prefix: &str, values: &[i64]| {
            let cards = values.iter().enumerate().map(|(index, value)| format!("R{prefix}{index} a b {value}"));
            top("a b", &cards.collect::<Vec<_>>().join("\n"))
        };
        let within = ParameterRule { element: 'R', parameter: "r".into(), check: Check::Within { ppm: 40_000 } };
        let options = CompareOptions { parameters: vec![within], ..CompareOptions::default() };
        let (verdict, links) = linked_with(&circuit("L", &left), &circuit("S", &right), &options, EFFORT);
        let fits = |value: i64, other: i64| (value - other).abs() * 25 <= other;
        // Whether each of these can have one of the others to itself.
        fn all_fit(left: &[i64], right: &[i64], fits: &dyn Fn(i64, i64) -> bool) -> bool {
            let Some((&first, rest)) = left.split_first() else { return true };
            (0..right.len()).any(|index| {
                let mut others = right.to_vec();
                let value = others.remove(index);
                fits(first, value) && all_fit(rest, &others, fits)
            })
        }
        match links.basis() {
            Basis::Match => {
                prop_assert!(matches!(verdict, Verdict::Matched(_)));
                for (at, &value) in left.iter().enumerate() {
                    let Linked::Group(group) = links.device(Side::Layout, &format!("RL{at}")) else { panic!("{at} has no group") };
                    let group = numbers(&links.device_groups()[group].schematic);
                    for (partner, &other) in right.iter().enumerate() {
                        let (mut left, mut right) = (left.clone(), right.clone());
                        left.remove(at);
                        right.remove(partner);
                        let is_possible = fits(value, other) && all_fit(&left, &right, &fits);
                        prop_assert!(!is_possible || group.contains(&partner));
                    }
                }
            }
            Basis::Connections => prop_assert!(left.len() == right.len() && links.device_groups().len() == 1),
            basis => prop_assert!(basis == Basis::NamedNets && links.device_groups().is_empty()),
        }
    }

    /// After one change, nothing is certain, and what names show still agrees with the circuit before the change.
    #[test]
    fn one_change_leaves_no_wrong_pair_by_name(right in cards(1..7, 1), change in (0..6_usize, 0..5_usize, 0..6_usize), ports in 0..3_usize, grounds in grounds()) {
        let mut left = right.clone();
        let changed = change.0 % right.len();
        // Another net on one terminal, or the device goes.
        if change.1 < 4 { left[changed].1[change.1] = change.2 } else { left.remove(changed); }
        prop_assume!(!left.is_empty() && isomorphisms(ports, &left, &right).is_empty());
        let origin = |at: usize| if change.1 == 4 && at >= changed { at + 1 } else { at };
        let links = linked(&small(ports, grounds[0], "L", &left), &small(ports, grounds[1], "S", &right));
        prop_assert!(links.basis() != Basis::Match);
        if links.basis() == Basis::NamedNets {
            for group in links.device_groups() {
                let (own, others) = (numbers(&group.layout), numbers(&group.schematic));
                for at in own.into_iter().map(origin).filter(|&at| change.1 == 4 || at != changed) {
                    prop_assert!(others.contains(&at), "{at} is not in {others:?}");
                }
            }
        }
    }
}
