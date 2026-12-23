use std::collections::{BTreeMap, BTreeSet};

use proptest::prelude::*;
use siliconcraft_database::Revision;
use siliconcraft_netlist::{Dialect, Netlist, flatten, parse};
use siliconcraft_pdk::PdkLock;

use super::*;
use crate::{Check, DesignRevision, GroundPort, ParallelTransistors, ParameterRule, Reduction, Terminal};

/// A netlist of one subcircuit `top` with these ports and cards.
fn top(ports: &str, cards: &str) -> Netlist {
    parse(&format!("title\n.subckt top {ports}\n{cards}\n.ends"), Dialect::Ngspice).unwrap()
}

fn with(layout: &Netlist, schematic: &Netlist, options: &CompareOptions) -> Result<LvsReport> {
    compare(Source { netlist: layout, top: "top" }, Source { netlist: schematic, top: "top" }, options)
}

fn report(layout: &Netlist, schematic: &Netlist) -> LvsReport {
    with(layout, schematic, &CompareOptions::default()).unwrap()
}

#[track_caller]
fn matches(layout: &Netlist, schematic: &Netlist) -> Mapping {
    match report(layout, schematic).verdict {
        Verdict::Matched(mapping) => mapping,
        other => panic!("expected a match, got {other:#?}"),
    }
}

/// The mismatches as text.
#[track_caller]
fn differs(layout: &Netlist, schematic: &Netlist) -> Vec<String> {
    let report = report(layout, schematic);
    assert!(!report.matched());
    match report.verdict {
        Verdict::Mismatched { mismatches, omitted: 0 } => mismatches.iter().map(Mismatch::to_string).collect(),
        other => panic!("expected mismatches, got {other:#?}"),
    }
}

#[track_caller]
fn refused(result: Result<LvsReport>, reason: &str) {
    let refusal = result.expect_err(reason).to_string();
    assert!(refusal.starts_with("lvs::compare ") && refusal.contains(reason), "{reason:?} is not in {refusal}");
}

fn pairs(pairs: &[Pair]) -> Vec<(&str, &str)> {
    pairs.iter().map(|pair| (pair.layout.as_str(), pair.schematic.as_str())).collect()
}

const NAND: &str = "\
MPA y a vdd vdd pch w=2u l=100n
MPB y b vdd vdd pch w=2u l=100n
MNA y a mid vss nch w=2u l=100n
MNB mid b vss vss nch w=2u l=100n";

#[test]
fn order_names_case_and_exchanged_ends_do_not_matter() {
    let layout = top(
        "VSS VDD Y B A",
        "\
M1 VSS B n7 VSS NCH L=0.1u W=2.0U
M2 VDD B Y VDD PCH L=1e-7 W=2e-6
M3 n7 A Y VSS nch L=100n W=2u m=1
M4 VDD A Y VDD pch L=100n W=2u",
    );
    let mapping = matches(&layout, &top("a b y vdd vss", NAND));
    assert_eq!(pairs(&mapping.devices), [("M1", "MNB"), ("M2", "MPB"), ("M3", "MNA"), ("M4", "MPA")]);
    assert_eq!(pairs(&mapping.nets), [("VSS", "vss"), ("VDD", "vdd"), ("Y", "y"), ("B", "b"), ("A", "a"), ("n7", "mid")]);
}

/// The inputs of a NAND gate are not equal: only one of them is next to ground.
#[test]
fn exchanged_ports_are_found_by_their_connections() {
    let exchanged = NAND.replace(" a ", " x ").replace(" b ", " a ").replace(" x ", " b ");
    let ports = "a b y vdd vss";
    assert_eq!(differs(&top(ports, &exchanged), &top(ports, NAND)), ["layout ports connected like other schematic nets: a (= b), b (= a)"]);
    // Between the two ends of a resistor there is no difference to find.
    matches(&top("a b", "R1 a b 1k"), &top("a b", "R1 b a 1k"));
    assert_eq!(differs(&top("a b", "D1 a b dio"), &top("a b", "D1 b a dio")).len(), 1);
}

#[test]
fn ports_and_global_nets_correspond_by_name() {
    let schematic = top("a b y vdd vss", NAND);
    let ports = |ports: &str| differs(&top(ports, NAND), &schematic);
    assert_eq!(ports("a b y vdd"), ["ports or global nets only in the schematic: vss (= vss)"]);
    assert_eq!(
        differs(&top("a b y vdd gnd", &NAND.replace("vss", "gnd")), &schematic),
        ["ports or global nets only in the layout: gnd (= vss); only in the schematic: vss (= gnd)"]
    );
    // One side without ports is one entry, however many ports the other has.
    assert_eq!(ports("").len(), 1);
    // Without ports on either side, the connections decide.
    matches(&top("", NAND), &top("", NAND));

    // Ground is not just any net, and neither is one that some tools make global.
    let grounded = |net: &str| top("a", &format!("R1 a {net} 1"));
    matches(&grounded("0"), &grounded("0"));
    matches(&grounded("n1"), &grounded("n2"));
    matches(&grounded("VDD!"), &grounded("vdd!"));
    for (net, other) in [("0", "n1"), ("0", "gnd!"), ("gnd", "n1"), ("vdd!", "vdd"), ("vdd!", "vss!")] {
        assert_eq!(differs(&grounded(net), &grounded(other)).len(), 1, "{net} and {other}");
    }
    // A port on one side and a global net on the other.
    assert_eq!(differs(&top("a", "R1 a gnd 1"), &top("a gnd", "R1 a gnd 1")), ["ports or global nets only in the schematic: gnd (= 0)"]);
    // That is a mismatch, also where equal devices leave a choice.
    let equal = "C1 a gnd 1\nC2 a gnd 1";
    assert_eq!(differs(&top("a gnd", equal), &top("a", equal)), ["ports or global nets only in the layout: gnd (= 0)"]);
}

/// ngspice has one ground, so a circuit that uses both names has one too.
#[test]
fn the_ground_is_one_net_by_each_of_its_names() {
    let grounded = |source: &str, bulk: &str| top("a b y vdd", &NAND.replace("vss nch", &format!("{bulk} nch")).replace("vss", source));
    let names = ["0", "gnd", "GND"];
    for (layout, schematic) in names.into_iter().flat_map(|source| names.map(|bulk| (source, bulk))).flat_map(|pair| names.map(|name| (name, pair))) {
        let mapping = matches(&grounded(layout, layout), &grounded(schematic.0, schematic.1));
        let ground = |net: &str| net == "0" || net.eq_ignore_ascii_case("gnd");
        assert_eq!(mapping.nets.iter().filter(|pair| ground(&pair.layout) && ground(&pair.schematic)).count(), 1);
        // A bulk on another net is another circuit, also if its name looks like the ground.
        for other in ["sub", "gnd!", "x.gnd"] {
            assert!(!report(&grounded(layout, other), &grounded(schematic.0, schematic.1)).matched());
        }
    }
    // The port is the ground too, and gives it its name in the report.
    let port = |net: &str| top("a b y vdd GND", &NAND.replace("vss nch", &format!("{net} nch")).replace("vss", "gnd"));
    for net in names {
        let mapping = matches(&port(net), &port("0"));
        assert!(mapping.nets.contains(&Pair { layout: "GND".into(), schematic: "GND".into() }), "{:?}", mapping.nets);
    }
    assert_eq!(
        differs(&port("0"), &top("a b y vdd vss", NAND)),
        ["ports or global nets only in the layout: GND (= vss); only in the schematic: vss (= GND)"]
    );
}

/// A library cell with a port `GND` on the supply `vss`, as most kits have them. A layout is connected as the lines say.
#[test]
fn a_port_named_gnd_is_on_the_net_of_its_instance_and_the_report_says_so() {
    let cell = |bulk: &str| {
        format!("title\n.subckt inv a y VDD GND\nMP y a VDD VDD pch\nMN y a gnd {bulk} nch\n.ends\n.subckt unused a b\nX1 a a b b inv\n.ends\n")
    };
    let schematic = |cell: &str, net: &str, ports: &str| {
        parse(&format!("{cell}.subckt top a y vdd {ports}\nX1 a n vdd {net} inv\nX2 n y vdd {net} inv\n.ends"), Dialect::Ngspice).unwrap()
    };
    let flat = |net: &str, ports: &str| {
        let pair = |a: &str, y: &str| format!("MP{y} {y} {a} vdd vdd pch\nMN{y} {y} {a} {net} {net} nch\n");
        top(&format!("a y vdd {ports}"), &(pair("a", "n") + &pair("n", "y")))
    };
    let on_vss = schematic(&cell("GND"), "vss", "vss");
    let ground_port = GroundPort { side: Side::Schematic, subcircuit: "inv".into(), port: "GND".into(), instances: 2 };
    for (layout, matched) in [(flat("vss", "vss"), true), (flat("0", "vss"), false), (flat("gnd", ""), false)] {
        let report = report(&layout, &on_vss);
        assert_eq!((report.matched(), report.ground_ports), (matched, vec![ground_port.clone()]));
    }
    let both = report(&on_vss, &on_vss);
    assert!(both.matched());
    assert_eq!(both.ground_ports, [GroundPort { side: Side::Layout, ..ground_port.clone() }, ground_port]);
    // Through another cell, by its port `gnd` or by one with any name. An instance of that one on the ground is no reason.
    for (port, instances) in [("gnd", "XA a y vdd vss mid"), ("p", "XA a y vdd vss mid\nXB y z vdd 0 mid")] {
        let middle =
            format!("{}.subckt mid a y vdd {port}\nX1 a y vdd {port} inv\n.ends\n.subckt top a y z vdd vss\n{instances}\n.ends", cell("GND"));
        let netlist = parse(&middle, Dialect::Ngspice).unwrap();
        let found: Vec<_> = report(&netlist, &netlist).ground_ports.into_iter().map(|port| (port.side, port.subcircuit, port.instances)).collect();
        let expected = |side| [(side, "inv".to_owned(), 1), (side, "mid".to_owned(), 1)].into_iter().take(if port == "gnd" { 2 } else { 1 });
        assert_eq!(found, expected(Side::Layout).chain(expected(Side::Schematic)).collect::<Vec<_>>());
    }
    let grounded = format!("{}.subckt mid a y vdd p\nX1 a y vdd p inv\n.ends\n.subckt top a y vdd\nXA a y vdd 0 mid\n.ends", cell("GND"));
    let grounded = parse(&grounded, Dialect::Ngspice).unwrap();
    assert_eq!(report(&grounded, &grounded).ground_ports, []);
    // On the ground there is nothing to say, by whichever names.
    for (bulk, net, other) in [("GND", "0", "gnd"), ("0", "gnd", "0"), ("0", "GND", "GND")] {
        let report = report(&flat(other, ""), &schematic(&cell(bulk), net, ""));
        assert_eq!((report.matched(), report.ground_ports), (true, vec![]), "{bulk} {net} {other}");
    }
    // A cell that calls two nets the ground has no sound reading.
    let options = CompareOptions::default();
    refused(with(&flat("vss", "vss"), &schematic(&cell("0"), "vss", "vss"), &options), "but the subcircuit uses the net \"0\" too");
    let below = cell("GND").replace(".ends\n.subckt unused", "X1 y low\n.ends\n.subckt low a\nMN a a 0 0 nch\n.ends\n.subckt unused");
    refused(with(&flat("vss", "vss"), &schematic(&below, "vss", "vss"), &options), "in itself or under it, which is the same ground");
    let global = cell("GND").replace("title\n", "title\n.global gnd\n");
    refused(with(&flat("vss", "vss"), &schematic(&global, "vss", "vss"), &options), "a .global card makes that name one net everywhere");
}

#[test]
fn only_transistor_resistor_and_capacitor_ends_are_exchangeable() {
    let ports = "a b c d";
    for (card, other, same) in [
        ("M1 a b c d nch", "M1 c b a d nch", true),
        ("M1 a b c d nch", "M1 a c b d nch", false),
        ("M1 a b c d nch", "M1 d b c a nch", false),
        ("R1 a b 1", "R1 b a 1", true),
        ("C1 a b 1", "C1 b a 1", true),
        ("C1 a b 1 ic=1", "C1 b a 1 ic=1", false),
        ("C1 a b 1 ic=1", "C1 a b 1 ic=1", true),
        ("R1 a b 1 vc1=1", "R1 b a 1 vc1=1", false),
        ("M1 a b c d nch geomod=1", "M1 c b a d nch geomod=1", false),
        ("L1 a b 1", "L1 b a 1", false),
        ("D1 a b dio", "D1 b a dio", false),
        ("Q1 a b c npn", "Q1 c b a npn", false),
        ("Q1 a b c d npn", "Q1 a b c d npn", true),
        ("Q1 a b c d npn", "Q1 a b c npn", false),
        ("Q1 b c d a npn", "Q1 b c d npn", false),
        ("R1 a b 1", "C1 a b 1", false),
    ] {
        let report = report(&top(ports, card), &top(ports, other));
        assert_eq!(report.matched(), same, "{card} and {other}: {:?}", report.verdict);
        assert!(!matches!(report.verdict, Verdict::Undecided { .. }));
    }
}

#[test]
fn drain_and_source_parameters_turn_with_the_transistor() {
    let ports = "a b c d";
    let schematic = top(ports, "M1 a b c d nch w=1u ad=1p as=2p pd=3u ps=4u nrd=5 nrs=6");
    matches(&top(ports, "M1 c b a d nch w=1u ad=2p as=1p pd=4u ps=3u nrd=6 nrs=5"), &schematic);
    assert_eq!(
        differs(&top(ports, "M1 c b a d nch w=1u ad=1p as=2p pd=4u ps=3u nrd=6 nrs=5"), &schematic),
        ["ad = as is 1p in the layout, 2p in the schematic: M1 = M1", "as = ad is 2p in the layout, 1p in the schematic: M1 = M1"]
    );
    // With both ends on one net, either way round will do.
    matches(&top(ports, "M1 a b a d nch ad=1p as=2p"), &top(ports, "M1 a b a d nch ad=2p as=1p"));
    // Inside a larger circuit the parameters tell apart what the connections do not.
    let pair = |ad: &str, other: &str| top("g b", &format!("M1 x g y b nch ad={ad} as={other}\nR1 x b 1\nR2 y b 2"));
    matches(&pair("1p", "2p"), &pair("1p", "2p"));
    // Here only `ad` and `as` say that x is y, and the names say otherwise.
    let ends = |drain: &str, source: &str| top("g b", &format!("M1 {drain} g {source} b nch ad=1p as=2p\nR1 x p 1\nR2 y q 1"));
    let mapping = matches(&ends("x", "y"), &ends("y", "x"));
    assert!(pairs(&mapping.nets).contains(&("x", "y")));
    assert!(!report(&pair("1p", "2p"), &pair("2p", "1p")).matched());
}

#[test]
fn numbers_words_and_defaults() {
    let ports = "a b c d";
    let device = |parameters: &str| top(ports, &format!("M1 a b c d nch {parameters}"));
    matches(&device("w=1u l=0.18u"), &device("L=180n W=1e-6"));
    matches(&device("w=1u"), &device("w=1u m=1"));
    assert_eq!(differs(&device("w=1u"), &device("w=1.0001u")), ["w is 1u in the layout, 1.0001u in the schematic: M1 = M1"]);
    assert_eq!(differs(&device("w=1u m=2"), &device("w=1u")), ["m is 2 in the layout, 1 in the schematic: M1 = M1"]);
    assert_eq!(differs(&device("w=1u"), &device("w=1u nf=1")), ["nf is none in the layout, 1 in the schematic: M1 = M1"]);

    matches(&top(ports, "R1 a b 1k\nD1 a b dio\nQ1 a b c npn"), &top(ports, "R1 a b r=1000\nD1 a b dio 1\nQ1 a b c npn area=1"));
    assert!(!report(&top(ports, "D1 a b dio 2"), &top(ports, "D1 a b dio")).matched());
    assert!(!report(&top(ports, "R1 a b 1k rpoly"), &top(ports, "R1 a b 1k")).matched());

    // Words compare as text, and so do numbers with more than 36 digits or places. The report lists them.
    let words = report(&device("region=SAT w=1.2345F ad=1E-40"), &device("region=sat w=1.2345f ad=1e-40"));
    assert!(words.matched());
    let text = |parameter: &str| TextParameter { element: 'M', parameter: parameter.into(), devices: 2 };
    assert_eq!(words.text_parameters, [text("ad"), text("region")]);
    // The count is of devices, and the name is that of the end.
    let two = top(ports, "M1 a b c d nch as=1e-40\nM2 a b c d nch as=1e-40");
    assert_eq!(report(&two, &two).text_parameters, [TextParameter { element: 'M', parameter: "as".into(), devices: 4 }]);
    // A number equals itself in any spelling and as the result of an expression, and no other number, however small or
    // large they are. With more than 36 places only the spelling counts.
    matches(&device("w=1e-36"), &device("w=0.01e-34"));
    matches(&device("w=1.2345f"), &device("w={0.5*2.469f}"));
    matches(&device("w=1e35"), &device("w={1e20*1e15}"));
    assert_eq!(differs(&device("w=1e-36"), &device("w=0")), ["w is 1e-36 in the layout, 0 in the schematic: M1 = M1"]);
    assert_eq!(differs(&device("w=1e-36"), &device("w=1e35")), ["w is 1e-36 in the layout, 1e35 in the schematic: M1 = M1"]);
    let text = "in the schematic (compared as text): M1 = M1";
    assert_eq!(differs(&device("w=1e-40"), &device("w=0.1e-39")), [format!("w is 1e-40 in the layout, 0.1e-39 {text}")]);
    assert_eq!(differs(&device("w=0"), &device("w=1e-40")), [format!("w is 0 in the layout, 1e-40 {text}")]);
    // `10A` is ten ampere or ten atto, and `1e-12F` a picofarad or a millionth of a femto.
    let options = CompareOptions::default();
    refused(with(&device("w=10A"), &device("w=10A"), &options), "layout: \"w\" of \"M1\" in subcircuit \"top\": \"10A\": \"10A\" is ambiguous");
    refused(with(&device("w=1"), &device("w=1 cx=1e-12F"), &options), "schematic: \"cx\" of \"M1\" in subcircuit \"top\": \"1e-12F\"");
}

/// A `.global` card makes a net correspond by name, on whichever side it stands.
#[test]
fn declared_global_nets_correspond_by_name() {
    let globals = |cards: &str, nets: &[&str]| Netlist { globals: nets.iter().map(|&net| net.to_owned()).collect(), ..top("a", cards) };
    let (straight, crossed) = ("R1 a VDD 1\nR2 a VSS 2", "R1 a vss 1\nR2 a vdd 2");
    matches(&top("a", straight), &top("a", crossed));
    let declared = ["vdd", "Vss"];
    matches(&globals(straight, &declared), &globals("R2 a VSS 2\nR1 a vdd 1", &declared));
    for (left, right) in [(&declared[..], &declared[..]), (&declared, &[]), (&[], &declared)] {
        assert!(!report(&globals(straight, left), &globals(crossed, right)).matched());
    }
    // One that a side does not use is missing there.
    assert!(!report(&globals(straight, &declared), &top("a", "R1 a x 1\nR2 a y 2")).matched());

    // Both series resistors of a divider stay, because more can be on the net between them.
    let options = CompareOptions { reduction: Reduction { series_resistors: true, ..Reduction::default() }, ..CompareOptions::default() };
    let (divider, one) = (top("a b", "R1 a mid 1\nR2 mid b 1"), top("a b", "R1 a b 2"));
    assert!(with(&divider, &one, &options).unwrap().matched());
    let declared = Netlist { globals: vec!["MID".into()], ..divider.clone() };
    assert!(!with(&declared, &one, &options).unwrap().matched());
    assert!(with(&declared, &divider, &options).unwrap().matched());
}

/// Models are names. One inside a subcircuit has none that the other side could use, and no layout has a source.
#[test]
fn sources_and_local_models_are_refused() {
    let options = CompareOptions::default();
    let plain = top("a", "R1 a 0 1");
    for source in ["V1 a 0 1", "I1 a 0 dc 1"] {
        let with_source = top("a", &format!("R1 a 0 1\n{source}"));
        refused(with(&with_source, &plain, &options), &format!("layout: {:?} is an independent source", &source[..2]));
        refused(with(&plain, &with_source, &options), &format!("schematic: {:?} is an independent source", &source[..2]));
        let mut odd = plain.clone();
        odd.subcircuits[0].devices[0].stimulus = with_source.subcircuits[0].devices[1].stimulus.clone();
        refused(with(&odd, &plain, &options), "layout: \"R1\" in subcircuit \"top\": a V or I has a stimulus");
    }
    let card = ".model nch nmos level=14";
    let transistor = "M1 a a 0 0 nch w=1u";
    refused(with(&top("a", &format!("{card}\n{transistor}")), &top("a", transistor), &options), "layout: the model \"nch\" is defined inside");
    let below = |outside: &str, inside: &str| {
        let text = format!("title\n{outside}\n.subckt cell a\n{inside}\n{transistor}\n.ends\n.subckt top a\nX1 a cell\n.ends\nV1 a 0 1\n.op");
        parse(&text, Dialect::Ngspice).unwrap()
    };
    refused(with(&top("a", transistor), &below("", card), &options), "schematic: the model \"X1.nch\" is defined inside");
    // What is outside every subcircuit, as in a testbench, does no harm.
    matches(&top("a", transistor), &below(card, ""));
}

#[test]
fn what_cannot_be_compared_is_refused() {
    let plain = top("a", "R1 a 0 1");
    let options = CompareOptions::default();
    for text in ["{2*w}", "'w'", "w", "2*w", "{1/3}"] {
        let undefined = top("a", &format!("R1 a 0 1 w={text}"));
        refused(with(&undefined, &undefined, &options), &format!("layout: \"w\" of \"R1\" in subcircuit \"top\": {text:?}: "));
        refused(with(&plain, &undefined, &options), &format!("schematic: \"w\" of \"R1\" in subcircuit \"top\": {text:?}: "));
    }
    // A name is only a word as long as nothing gives it a value.
    let named = |parameters: &str| top(&format!("a {parameters}"), "R1 a 0 1 note=wide");
    assert_eq!(report(&named(""), &named("")).text_parameters.len(), 1);
    assert_eq!(report(&named("wide=1u"), &named("wide=1u")).text_parameters, []);
    matches(&named("wide=1u"), &top("a", "R1 a 0 1 note=1000n"));
    assert_eq!(differs(&named("wide=1u"), &named("wide=2u")), ["note is 0.000001 in the layout, 0.000002 in the schematic: R1 = R1"]);
    assert_eq!(differs(&named(""), &named("wide=2u")), ["note is wide in the layout, 0.000002 in the schematic (compared as text): R1 = R1"]);

    let mut included = plain.clone();
    included.includes.push("models.sp".into());
    refused(with(&plain, &included, &options), "schematic: the netlist includes \"models.sp\"");
    refused(with(&top("a", ""), &top("a", ""), &options), "neither circuit has a device");
    assert_eq!(differs(&top("a", ""), &plain), ["ports or global nets only in the schematic: 0 (no counterpart)", "1 R only in the schematic: R1"]);
    refused(compare(Source { netlist: &plain, top: "top" }, Source { netlist: &plain, top: "other" }, &options), "schematic: subcircuit \"other\"");

    // Only code can build these.
    for (change, reason) in [
        ((|n| n.subcircuits[0].devices[0].element = 'K') as fn(&mut Netlist), "element letter 'K'"),
        (|n| n.subcircuits[0].devices[0].terminals.truncate(1), "has 1 terminals, which does not fit element R"),
        (|n| n.subcircuits[0].devices[0].value = None, "no value, model or parameters"),
        (|n| n.subcircuits[0].devices[0].parameters.push(("R".into(), "2".into())), "\"r\" is given twice"),
        (|n| n.subcircuits[0].devices[0].element = 'D', "has no model"),
    ] {
        let mut broken = plain.clone();
        change(&mut broken);
        refused(with(&plain, &broken, &options), reason);
    }
}

fn rule(element: char, parameter: &str, check: Check) -> ParameterRule {
    ParameterRule { element, parameter: parameter.into(), check }
}

fn rules(parameters: Vec<ParameterRule>) -> CompareOptions {
    CompareOptions { parameters, ..CompareOptions::default() }
}

#[test]
fn tolerances_are_a_part_of_the_schematic_value() {
    let resistor = |value: &str| top("a b", &format!("R1 a b {value}"));
    let five_percent = rules(vec![rule('R', "R", Check::Within { ppm: 50_000 })]);
    for (layout, schematic, same) in [
        ("950", "1k", true),
        ("1050", "1k", true),
        ("1050.001", "1k", false),
        ("949.999", "1k", false),
        ("1k", "952", false),
        ("0", "0", true),
        ("1p", "0", false),
        ("-1050", "-1k", true),
        // As small and as large as they come.
        ("1.2345f", "1.25f", true),
        ("1.1874999999999999999999f", "1.25f", false),
        ("1.05e-34", "1e-34", true),
        ("1.06e-34", "1e-34", false),
        ("105e33", "1e35", true),
        ("105000000000000000000000000000000001", "1e35", false),
        ("1e-36", "1e35", false),
        ("1e35", "1e-36", false),
    ] {
        let report = with(&resistor(layout), &resistor(schematic), &five_percent).unwrap();
        assert_eq!(report.matched(), same, "{layout} and {schematic}");
        assert_eq!(report.options, five_percent);
    }
    // The rule is for resistors only, and exact without one.
    assert!(!with(&top("a b", "L1 a b 1"), &top("a b", "L1 a b 1.01"), &five_percent).unwrap().matched());
    assert!(!report(&resistor("1000.001"), &resistor("1k")).matched());

    for (parameters, reason) in [
        (vec![rule('R', "r", Check::Within { ppm: 1_000_000 })], "1,000,000 ppm or more"),
        (vec![rule('X', "r", Check::Ignored)], "is not for an M, Q, R, C, D or L"),
        (vec![rule('M', "ad", Check::Ignored), rule('M', "AS", Check::Within { ppm: 5 })], "contradicts another one"),
    ] {
        refused(with(&resistor("1"), &resistor("1"), &rules(parameters)), reason);
    }
}

/// 1.00k and 1.04k are within 5 %, and so are 1.04k and 1.08k, but 1.00k and 1.08k are not.
#[test]
fn tolerances_that_chain_still_compare_every_pair() {
    let five_percent = rules(vec![rule('R', "r", Check::Within { ppm: 50_000 })]);
    let parallel = |values: &[&str]| {
        let cards: Vec<_> = values.iter().enumerate().map(|(index, value)| format!("R{index} a b {value}")).collect();
        top("a b", &cards.join("\n"))
    };
    let compare = |layout: &[&str], schematic: &[&str]| with(&parallel(layout), &parallel(schematic), &five_percent).unwrap().verdict;
    // Only the pairing by size fits here, whatever the names suggest.
    let Verdict::Matched(mapping) = compare(&["1.08k", "1k"], &["1k", "1.04k"]) else { panic!("the pairing by size fits") };
    assert_eq!(pairs(&mapping.devices), [("R0", "R1"), ("R1", "R0")]);
    assert!(matches!(compare(&["1.08k", "1.08k"], &["1k", "1.04k"]), Verdict::Undecided { .. }));
    // The transistor fits only turned around, which its nets do not allow. As the capacitors had to be
    // paired by a guess, this is not proof that no other pairing fits.
    let transistor = |ad: &str, source: &str| top("a b g", &format!("M1 a g b b nch ad={ad} as={source}\nC1 a b 1\nC2 a b 1"));
    let areas = rules(vec![rule('M', "ad", Check::Within { ppm: 50_000 })]);
    let verdict = with(&transistor("1.08p", "1p"), &transistor("1p", "1.04p"), &areas).unwrap().verdict;
    assert!(matches!(&verdict, Verdict::Undecided { reason } if reason.starts_with("a tolerance links values")), "{verdict:?}");
    // Without a choice to make, a value out of tolerance is a mismatch.
    let series = |values: [&str; 3]| top("a d", &format!("R1 a b {}\nR2 b c {}\nR3 c d {}", values[0], values[1], values[2]));
    let verdict = with(&series(["1.08k", "1.04k", "1k"]), &series(["1k", "1.04k", "1.08k"]), &five_percent).unwrap().verdict;
    let Verdict::Mismatched { mismatches, .. } = verdict else { panic!("{verdict:?}") };
    assert_eq!(mismatches.len(), 2, "{mismatches:?}");
    // That is so whatever choices there are elsewhere.
    let beside = |values: [&str; 3]| top("a d", &format!("R1 a b {}\nR2 b c {}\nR3 c d {}\nC1 a d 1\nC2 a d 1", values[0], values[1], values[2]));
    let verdict = with(&beside(["1.08k", "1.04k", "1k"]), &beside(["1k", "1.04k", "1.08k"]), &five_percent).unwrap().verdict;
    assert!(matches!(&verdict, Verdict::Mismatched { mismatches, .. } if mismatches.len() == 2), "{verdict:?}");
}

/// Pairing dividers in the order of one resistor can put the other out of tolerance. The search then tries others.
#[test]
fn a_first_pairing_out_of_tolerance_is_taken_back() {
    let five_percent = rules(vec![rule('R', "r", Check::Within { ppm: 50_000 })]);
    // The second group has the two values of each divider exchanged, so one of the groups fails whichever end comes first.
    let dividers = |values: [(&str, &str); 2]| {
        let divider = |(index, (first, second)): (usize, &(&str, &str))| {
            format!("RA{index} a x{index} {first}\nRB{index} x{index} b {second}\nRC{index} c y{index} {second}\nRD{index} y{index} d {first}")
        };
        top("a b c d", &values.iter().enumerate().map(divider).collect::<Vec<_>>().join("\n"))
    };
    let (layout, schematic) = (dividers([("1k", "1.08k"), ("1.04k", "1k")]), dividers([("1k", "1k"), ("1.04k", "1.08k")]));
    let Verdict::Matched(mapping) = with(&layout, &schematic, &five_percent).unwrap().verdict else { panic!("the other pairing fits") };
    assert!(mapping.devices.iter().all(|pair| pair.layout[2..] != pair.schematic[2..]), "{mapping:?}");
}

/// Of equal devices, those with one name belong together, which keeps a mapping readable.
#[test]
fn equal_devices_are_paired_by_name() {
    let capacitors = |order: [usize; 4]| top("a b", &order.map(|index| format!("C{index} a b 1")).join("\n"));
    let mapping = matches(&capacitors([2, 0, 3, 1]), &capacitors([0, 1, 2, 3]));
    assert!(mapping.devices.iter().all(|pair| pair.layout == pair.schematic), "{mapping:?}");
}

#[test]
fn the_report_names_both_circuits() {
    let netlist = parse("title\n.subckt inv a r=1\nR1 a 0 1\n.ends\n.subckt Cell a w=1u\nR1 a 0 1\n.ends", Dialect::Ngspice).unwrap();
    let report = compare(Source { netlist: &netlist, top: "CELL" }, Source { netlist: &netlist, top: "inv" }, &CompareOptions::default()).unwrap();
    assert_eq!(report.tops, Pair { layout: "Cell".into(), schematic: "inv".into() });
    assert_eq!(report.layout_defaults, [("w".to_owned(), "1u".to_owned())]);
    assert_eq!(report.schematic_defaults, [("r".to_owned(), "1".to_owned())]);
}

#[test]
fn ignored_parameters_are_not_read_and_stay_on_record() {
    let layout = top("a b c d", "M1 a b c d nch w=1u l=1u ad={x} as=1p sa=3");
    let schematic = top("a b c d", "M1 a b c d nch w=1u l=1u");
    let options = rules(vec![rule('M', "as", Check::Ignored), rule('M', "SA", Check::Ignored)]);
    let report = with(&layout, &schematic, &options).unwrap();
    assert!(report.matched());
    assert_eq!(report.options, options);
}

/// An ignored parameter says nothing, and that includes which end of the device is which.
#[test]
fn an_ignored_parameter_does_not_hold_the_ends_in_place() {
    let ports = "a b c d";
    let geometry = rules(vec![rule('M', "geomod", Check::Ignored)]);
    let transistor = |card: &str| top(ports, &format!("M1 {card}"));
    let schematic = transistor("a b c d nch geomod=1");
    for layout in ["a b c d nch", "c b a d nch", "c b a d nch geomod=1", "c b a d nch geomod=2"] {
        let report = with(&transistor(layout), &schematic, &geometry).unwrap();
        assert!(report.matched(), "{layout}: {:?}", report.verdict);
    }
    // A second parameter that tells the ends apart still does.
    let both = |card: &str| transistor(&format!("{card} nch geomod=1 min=1"));
    assert!(!with(&both("c b a d"), &both("a b c d"), &geometry).unwrap().matched());
    let charged = rules(vec![rule('C', "ic", Check::Ignored)]);
    assert!(with(&top("a b", "C1 b a 1 ic=1"), &top("a b", "C1 a b 1 ic=2"), &charged).unwrap().matched());
}

/// Every parameter of one end moves to the other when a transistor is turned around.
#[test]
fn resistances_and_geometry_of_one_end_turn_with_the_transistor() {
    let transistor = |nets: &str, parameters: &str| top("a b c d", &format!("M1 {nets} d nch {parameters}"));
    let pairs = [
        ("rbdb", "rbsb"),
        ("rbpd", "rbps"),
        ("rdc", "rsc"),
        ("pdbcp", "psbcp"),
        ("abdrain", "absource"),
        ("lsdrain", "lssource"),
        ("lgdrain", "lgsource"),
        ("adej", "asej"),
        ("pdej", "psej"),
        ("adeo", "aseo"),
        ("pdeo", "pseo"),
        ("covd", "covs"),
        ("cgdp", "cgsp"),
    ];
    for (drain, source) in pairs {
        let schematic = transistor("a b c", &format!("{drain}=1 {source}=2"));
        matches(&transistor("c b a", &format!("{drain}=2 {source}=1")), &schematic);
        assert_eq!(differs(&transistor("c b a", &format!("{drain}=1 {source}=2")), &schematic).len(), 2, "{drain} and {source}");
    }
    // The names of the two ends do not sort alike.
    matches(&transistor("c b a", "rbdb=2 rbsb=1 rbpd=4 rbps=3"), &transistor("a b c", "rbdb=1 rbsb=2 rbpd=3 rbps=4"));
    for polar in ["geo", "minz", "rgeomod", "icvds", "icvgs", "icvbs"] {
        assert_eq!(differs(&transistor("c b a", &format!("{polar}=1")), &transistor("a b c", &format!("{polar}=1"))).len(), 2, "{polar}");
    }
}

#[test]
fn the_same_devices_in_another_hierarchy_match() {
    let inverter = ".subckt inv a y vdd vss\nMP y a vdd vdd pch\nMN y a vss vss nch\n.ends\n";
    let hierarchical = |cards: &str| parse(&format!("t\n{inverter}.subckt top in out vdd vss\n{cards}\n.ends"), Dialect::Ngspice).unwrap();
    let flat = top("in out vdd vss", "M1 n in vss vss nch\nM2 out n vss vss nch\nM3 vdd in n vdd pch\nM4 vdd n out vdd pch");
    let mapping = matches(&hierarchical("X1 in n vdd vss inv\nX2 n out vdd vss inv"), &flat);
    assert_eq!(pairs(&mapping.devices), [("M.X1.MP", "M3"), ("M.X1.MN", "M1"), ("M.X2.MP", "M4"), ("M.X2.MN", "M2")]);
    let crossed = differs(&hierarchical("X1 in n vdd vss inv\nX2 n out vss vdd inv"), &flat);
    assert!(!crossed.is_empty() && crossed.len() <= 4, "{crossed:#?}");
    // `m` on an instance multiplies every device in it.
    let doubled = hierarchical("X1 in n vdd vss inv m=2\nX2 n out vdd vss inv");
    assert_eq!(differs(&doubled, &flat), ["m is 2 in the layout, 1 in the schematic: M.X1.MP = M3, M.X1.MN = M1"]);
    matches(&doubled, &top("in out vdd vss", "M1 n in vss vss nch m=2\nM2 out n vss vss nch\nM3 vdd in n vdd pch m=2\nM4 vdd n out vdd pch"));
}

#[test]
fn nothing_is_merged_unless_the_caller_asks() {
    let fingers = top("d g s b", "M1 d g s b nch w=1u l=1u\nM2 s g d b nch w=1u l=1u\nC1 d s 1p\nC2 s d 1p\nR1 d x 1k\nR2 x s 1k");
    let single = |transistor: &str| top("d g s b", &format!("M9 d g s b nch l=1u {transistor}\nC9 d s 2p\nR9 d s 2k"));
    let reduction = |parallel_transistors| CompareOptions {
        reduction: Reduction { parallel_transistors, parallel_capacitors: true, series_resistors: true },
        ..CompareOptions::default()
    };
    assert!(!report(&fingers, &single("w=1u m=2")).matched());
    let merged = with(&fingers, &single("w=1u m=2"), &reduction(ParallelTransistors::AddMultipliers)).unwrap();
    assert!(merged.matched());
    let names: Vec<_> = merged.layout_merges.iter().map(|merge| (merge.device.as_str(), merge.from.join(" "))).collect();
    assert_eq!(names, [("M1", "M1 M2".to_owned()), ("C1", "C1 C2".to_owned()), ("R1", "R1 R2".to_owned())]);
    assert_eq!(merged.schematic_merges, []);

    let widths = reduction(ParallelTransistors::AddWidths);
    assert!(with(&fingers, &single("w=2u"), &widths).unwrap().matched());
    assert!(with(&fingers, &single("w=1u m=2"), &widths).unwrap().matched());
    assert!(!with(&fingers, &single("w=2.1u"), &widths).unwrap().matched());
}

#[test]
fn the_design_comes_from_the_caller() {
    let resistor = top("a b", "R1 a b 1");
    assert_eq!(report(&resistor, &resistor).provenance, None);
    let design = DesignRevision { revision: Revision(7), pdk: PdkLock { name: "p".into(), version: "1".into(), sha256: "0".repeat(64) } };
    let options = CompareOptions { design: Some(design.clone()), ..CompareOptions::default() };
    let provenance = with(&resistor, &resistor, &options).unwrap().provenance.unwrap();
    assert_eq!((provenance.revision, provenance.pdk, provenance.tool.as_str()), (design.revision, design.pdk, "SiliconCraft native LVS"));
}

/// An inverter for each stage, from net `n0` to net `n<stages>`.
fn chain(stages: usize) -> Vec<String> {
    let stage = |index: usize| {
        [format!("MN{index} n{} n{index} vss vss nch w=1u l=0.1u", index + 1), format!("MP{index} n{} n{index} vdd vdd pch w=2u l=0.1u", index + 1)]
    };
    (0..stages).flat_map(stage).collect()
}

fn renamed(cards: &[String]) -> Vec<String> {
    // Reverse the order, and give nets and devices names that say nothing about the originals.
    let rename = |word: &str| match word.strip_prefix('n').and_then(|number| number.parse::<usize>().ok()) {
        Some(number) if number > 0 => format!("w{}", (number * 7919) % 1_000_003),
        _ => word.to_owned(),
    };
    let card = |(index, card): (usize, &String)| {
        let words: Vec<_> = card.split(' ').skip(1).map(rename).collect();
        format!("M{index} {}", words.join(" "))
    };
    cards.iter().rev().enumerate().map(card).collect()
}

#[test]
fn a_chain_of_ten_thousand_inverters() {
    let stages = 10_000;
    let schematic = chain(stages);
    let layout = renamed(&schematic);
    let ports = ["n0 vdd vss", "vdd vss", ""];
    for ports in ports {
        let mapping = matches(&top(ports, &layout.join("\n")), &top(ports, &schematic.join("\n")));
        assert_eq!(mapping.devices[0], Pair { layout: "M0".into(), schematic: format!("MP{}", stages - 1) }, "{ports}");
    }

    // Move the gate of one transistor in the middle.
    let mut moved = layout.clone();
    let words: Vec<_> = moved[10_001].split(' ').map(str::to_owned).collect();
    let before = layout[4_001].split(' ').nth(2).unwrap();
    moved[10_001] = moved[10_001].replacen(&format!(" {} ", words[2]), &format!(" {before} "), 1);
    for ports in ports {
        let mismatches = differs(&top(ports, &moved.join("\n")), &top(ports, &schematic.join("\n")));
        assert_eq!(mismatches.len(), 1, "{ports}: {mismatches:#?}");
        assert!(mismatches[0].starts_with("connected to layout net ") && mismatches[0].contains(": M10001 gate = MN4999 gate"), "{mismatches:?}");
    }

    // One missing transistor, one wrong width, one wrong model.
    let schematic = top(ports[0], &schematic.join("\n"));
    let change = |change: &dyn Fn(&mut Vec<String>)| {
        let mut changed = layout.clone();
        change(&mut changed);
        differs(&top(ports[0], &changed.join("\n")), &schematic)
    };
    assert_eq!(change(&|cards| drop(cards.remove(10_001))), ["1 M nch only in the schematic: MN4999"]);
    assert_eq!(
        change(&|cards| cards[10_001] = cards[10_001].replace("w=1u", "w=2u")),
        ["w is 2u in the layout, 1u in the schematic: M10001 = MN4999"]
    );
    assert_eq!(
        change(&|cards| cards[10_001] = cards[10_001].replace("nch", "nlvt")),
        ["model nlvt in the layout, nch in the schematic: M10001 = MN4999"]
    );
    // A wrong unit everywhere is one entry for each value.
    assert_eq!(change(&|cards| cards.iter_mut().for_each(|card| *card = card.replace("l=0.1u", "l=0.1"))).len(), 1);
}

/// Six-transistor cells at the crossings of word lines and bit lines.
fn memory(rows: usize, columns: usize) -> Vec<String> {
    let cell = |(row, column): (usize, usize)| {
        let id = row * columns + column;
        [
            format!("MA{id} bl{column} wl{row} q{id} vss nch w=1"),
            format!("MB{id} br{column} wl{row} p{id} vss nch w=1"),
            format!("MC{id} q{id} p{id} vss vss nch w=2"),
            format!("MD{id} p{id} q{id} vss vss nch w=2"),
            format!("ME{id} q{id} p{id} vdd vdd pch w=1"),
            format!("MF{id} p{id} q{id} vdd vdd pch w=1"),
        ]
    };
    (0..rows * columns).map(|id| (id / columns, id % columns)).flat_map(cell).collect()
}

#[test]
fn memory_arrays_without_ports_need_no_exhaustive_search() {
    let schematic = memory(32, 32);
    // Another order and other names, with the bit lines of some columns exchanged.
    let layout: Vec<_> =
        schematic.iter().rev().map(|card| card.replace(" bl", " z").replace(" br", " bl").replace(" z", " br").replacen('M', "MX", 1)).collect();
    matches(&top("", &layout.join("\n")), &top("", &schematic.join("\n")));
    // The first choice fits every time, so the search follows few connections besides those of refinement.
    let sides = [&layout, &schematic].map(|cards| top("vdd vss", &cards.join("\n")));
    let [layout_side, schematic_side] = sides.each_ref().map(|netlist| Source { netlist, top: "top" });
    let little = Effort { fixed: 0, per_terminal: 64 };
    assert!(compare_within(layout_side, schematic_side, &CompareOptions::default(), true, little).unwrap().matched());

    // Move one access transistor to another word line.
    let mut moved = layout.clone();
    let index = moved.iter().position(|card| card.starts_with("MXA100 ")).unwrap();
    moved[index] = moved[index].replace(" wl3 ", " wl4 ");
    let mismatches = differs(&top("vdd vss", &moved.join("\n")), &top("vdd vss", &schematic.join("\n")));
    assert!(mismatches.len() <= 2, "{mismatches:#?}");
}

#[test]
fn many_equal_devices_and_blocks_do_not_multiply_the_search() {
    let equal: Vec<_> = (0..3000).map(|index| format!("C{index} a b 1p")).collect();
    // Not even a port helps to find the one that is missing.
    let all = top("", &equal.join("\n"));
    assert_eq!(differs(&top("", &equal[1..].join("\n")), &all), ["1 C only in the schematic: C2999"]);
    let ring = |prefix: usize, stages: usize| {
        (0..stages).map(move |stage| format!("R{prefix}x{stage} r{prefix}x{stage} r{prefix}x{} 1", (stage + 1) % stages))
    };
    let blocks: Vec<_> = (0..200).flat_map(|block| [format!("R{block}a vdd x{block} 1"), format!("R{block}b x{block} vss 1")]).collect();
    let circuit = |rings: Vec<String>| {
        let cards = [equal.clone(), blocks.clone(), rings].concat();
        top("vdd vss", &cards.join("\n"))
    };
    let two: Vec<_> = ring(0, 3).chain(ring(1, 3)).collect();
    let one: Vec<_> = ring(0, 6).collect();
    matches(&circuit(two.clone()), &circuit(two.clone()));
    // Every net has two resistors either way, so only the search can tell these apart, and the equal
    // parts around them must not make it start over.
    let mismatches = differs(&circuit(two), &circuit(one));
    assert!(mismatches.len() <= 4, "{mismatches:#?}");
}

/// A tolerance that links a chain of values anywhere must not make equal parts elsewhere hard to pair.
#[test]
fn a_chained_tolerance_does_not_make_equal_parts_hard_to_pair() {
    let five_percent = rules(vec![rule('R', "r", Check::Within { ppm: 50_000 })]);
    let values = ["1k", "1.04k", "1.08k"];
    let chained = values.iter().enumerate().map(|(index, value)| format!("R{index} vdd vss {value}"));
    let capacitors = (0..2000).map(|index| format!("C{index} vdd vss 1p"));
    let cards: Vec<_> = capacitors.chain(memory(16, 16)).chain(chained).collect();
    let schematic = top("vdd vss", &cards.join("\n"));
    let compared = |layout: &Netlist, effort: Effort| {
        let [layout, schematic] = [layout, &schematic].map(|netlist| Source { netlist, top: "top" });
        compare_within(layout, schematic, &five_percent, true, effort).unwrap().verdict
    };
    let little = Effort { fixed: 0, per_terminal: 64 };
    let layout: Vec<_> = cards.iter().rev().map(|card| card.replace(" 1k", " 1.01k")).collect();
    for cards in [&cards, &layout] {
        let verdict = compared(&top("vdd vss", &cards.join("\n")), little);
        assert!(matches!(verdict, Verdict::Matched(_)), "{verdict:?}");
    }
    // If the limit is reached, the tolerance is named as a reason.
    let verdict = compared(&schematic, Effort { fixed: 100, per_terminal: 0 });
    assert!(matches!(&verdict, Verdict::Undecided { reason } if reason.contains("a smaller tolerance")), "{verdict:?}");
}

/// Graphs whose vertices all look alike to refinement: nets joined by resistors, `a` to `a + step`.
fn circulant(nets: usize, steps: &[usize]) -> Netlist {
    let edges = (0..nets).flat_map(|net| steps.iter().map(move |step| (net, (net + step) % nets)));
    let cards: Vec<_> = edges.enumerate().map(|(index, (a, b))| format!("R{index} n{a} n{b} 1")).collect();
    top("", &cards.join("\n"))
}

#[test]
fn a_search_beyond_the_limit_is_undecided() {
    let (layout, schematic) = (circulant(40, &[1, 5]), circulant(40, &[1, 7]));
    assert!(matches!(report(&layout, &schematic).verdict, Verdict::Mismatched { .. }));
    let [layout, schematic] = [&layout, &schematic].map(|netlist| Source { netlist, top: "top" });
    let limited = compare_within(layout, schematic, &CompareOptions::default(), true, Effort { fixed: 100, per_terminal: 0 }).unwrap();
    assert!(!limited.matched());
    assert!(matches!(&limited.verdict, Verdict::Undecided { reason } if reason.contains("reached its limit")), "{limited:?}");
    // Circuits with different ports differ, however far the search gets.
    let mut named = layout.netlist.clone();
    named.subcircuits[0].ports.push("n0".into());
    let named = Source { netlist: &named, top: "top" };
    let limited = compare_within(named, schematic, &CompareOptions::default(), true, Effort { fixed: 100, per_terminal: 0 }).unwrap();
    assert!(matches!(&limited.verdict, Verdict::Mismatched { mismatches, .. } if matches!(mismatches[0], Mismatch::Ports { .. })), "{limited:?}");
}

/// A line names the first four and counts the others.
#[test]
fn long_lists_are_cut_short() {
    let resistors = |count: usize| top("a b", &(0..count).map(|index| format!("R{index} a b 1\n")).collect::<String>());
    let missing = |count: usize| differs(&resistors(1), &resistors(1 + count));
    assert_eq!(missing(4), ["4 R only in the schematic: R1, R2, R3, R4"]);
    assert_eq!(missing(6), ["6 R only in the schematic: R1, R2, R3, R4 and 2 more"]);
}

#[test]
fn reports_are_deterministic_and_limited() {
    let cards = |value: &dyn Fn(usize) -> usize| -> Vec<String> {
        (0..150).map(|index| format!("R{index} n{index} n{} {}", index + 1, value(index))).collect()
    };
    let layout = top("n0", &cards(&|index| index + 1).join("\n"));
    let schematic = top("n0", &cards(&|index| index + 1000).join("\n"));
    let first = report(&layout, &schematic);
    let Verdict::Mismatched { mismatches, omitted } = &first.verdict else { panic!("{first:?}") };
    assert_eq!((mismatches.len(), *omitted), (100, 50));
    assert_eq!(first, report(&layout, &schematic));
}

/// A small device: element, nets and a value from few choices, so that circuits are often alike.
type Card = (usize, [usize; 4], usize);

const NETS: [&str; 5] = ["a", "b", "x", "y", "0"];

fn card(&(element, nets, value): &Card) -> String {
    let [a, b, c, d] = nets.map(|net| NETS[net]);
    match element {
        0 => format!("{a} {b} {c} {d} nch w={}", value + 1),
        1 => format!("{a} {b} {}", value + 1),
        _ => format!("{a} {b} dio {}", value + 1),
    }
}

fn small(ports: &str, cards: &[Card]) -> Netlist {
    let text: Vec<_> = cards.iter().enumerate().map(|(index, device)| format!("{}{index} {}", ["M", "R", "D"][device.0], card(device))).collect();
    top(ports, &text.join("\n"))
}

fn cards(count: std::ops::Range<usize>) -> impl Strategy<Value = Vec<Card>> {
    let net = 0..NETS.len();
    prop::collection::vec((0..3_usize, [net.clone(), net.clone(), net.clone(), net], 0..2_usize), count)
}

/// A device in one spelling: the ends of transistors and resistors in order.
fn canonical(&(element, [a, b, c, d], value): &Card, image: &[usize; 5]) -> (usize, [usize; 4], usize) {
    let [a, b, c, d] = [a, b, c, d].map(|net| image[net]);
    match element {
        0 => (0, [a.min(c), b, a.max(c), d], value),
        1 => (1, [a.min(b), a.max(b), 0, 0], value),
        _ => (element, [a, b, 0, 0], value),
    }
}

/// The oracle: try every way to send the nets of one circuit to those of the other, ports and ground to
/// themselves, and compare the devices as multisets.
fn isomorphic(ports: usize, left: &[Card], right: &[Card]) -> bool {
    let used = |cards: &[Card]| -> BTreeSet<usize> { cards.iter().flat_map(|card| card.1[..if card.0 == 0 { 4 } else { 2 }].to_vec()).collect() };
    let fixed = |net: usize| net < ports || net == 4;
    if used(left).contains(&4) != used(right).contains(&4) {
        return false;
    }
    let count = |cards: &[Card], image: &[usize; 5]| {
        let mut counts = BTreeMap::new();
        cards.iter().for_each(|card| *counts.entry(canonical(card, image)).or_insert(0) += 1);
        counts
    };
    let goal = count(right, &[0, 1, 2, 3, 4]);
    let images = (0..5_usize.pow(5)).map(|code| [0, 1, 2, 3, 4].map(|place| code / 5_usize.pow(place) % 5));
    let permutations = images.filter(|image| image.iter().collect::<BTreeSet<_>>().len() == 5 && (0..5).all(|net| !fixed(net) || image[net] == net));
    permutations.into_iter().any(|image| count(left, &image) == goal)
}

/// Whether the second port is called `gnd`, the nets of the transistors, and those of the instances with how many levels down
/// each is. Net 0 is the first port, 1 the second one, 2 an inner net and all others the ground.
type Level = (bool, Vec<[usize; 4]>, Vec<(usize, [usize; 2])>);

/// `top` and two subcircuits under it. Each place that is the ground gets the next name of `picks`.
fn hierarchy(levels: &[Level], picks: &[usize]) -> Netlist {
    let mut picks = picks.iter().cycle();
    let mut text = String::from("title\n");
    for (at, (is_ground, transistors, instances)) in levels.iter().enumerate() {
        let port = if *is_ground { ["gnd", "GND"][picks.next().unwrap() % 2] } else { "q" };
        let mut net = |net: usize| ["p", port, "x"].get(net).copied().unwrap_or_else(|| ["0", "gnd", "GND"][*picks.next().unwrap()]);
        let name = |at: usize| if at == 0 { "top".to_owned() } else { format!("c{at}") };
        text += &format!(".subckt {} p {port}\n", name(at));
        for (index, nets) in transistors.iter().enumerate() {
            text += &format!("M{index} {} nch\n", nets.map(&mut net).join(" "));
        }
        for (index, (down, nets)) in instances.iter().enumerate().filter(|(_, (down, _))| at + down < levels.len()) {
            text += &format!("X{index} {} {}\n", nets.map(&mut net).join(" "), name(at + down));
        }
        text += ".ends\n";
    }
    parse(&text, Dialect::Ngspice).unwrap()
}

fn levels() -> impl Strategy<Value = Vec<Level>> {
    let net = 0..6_usize;
    let transistors = prop::collection::vec([net.clone(), net.clone(), net.clone(), net.clone()], 1..3);
    let instances = prop::collection::vec((1..3_usize, [net.clone(), net]), 0..3);
    prop::collection::vec((any::<bool>(), transistors, instances), 3)
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(1500))]

    /// Which name the ground has in which place changes no verdict, and a circuit matches itself by other names. One that puts
    /// a port `gnd` on another net can be refused by one name and not by the other, because then they are two nets in it.
    #[test]
    fn renaming_the_ground_changes_no_verdict(
        levels in levels(),
        change in prop::option::of((0..3_usize, 0..2_usize, 0..4_usize, 0..4_usize)),
        picks in prop::collection::vec(prop::collection::vec(0..3_usize, 1..40), 4),
    ) {
        let mut other = levels.clone();
        if let Some((level, transistor, terminal, net)) = change {
            let transistors = &mut other[level].1;
            let at = transistor % transistors.len();
            transistors[at][terminal] = net;
        }
        let [a, b, c, d] = [(&other, 0), (&levels, 1), (&other, 2), (&levels, 3)].map(|(levels, at)| hierarchy(levels, &picks[at]));
        let is_simulated = [&a, &b, &c, &d].map(|netlist| flatten(netlist, "top").is_ok());
        prop_assert_eq!((is_simulated[0], is_simulated[1]), (is_simulated[2], is_simulated[3]));
        let options = CompareOptions::default();
        match (with(&a, &b, &options), with(&c, &d, &options)) {
            (Ok(one), Ok(two)) => {
                prop_assert_eq!(one.matched(), two.matched());
                prop_assert_eq!(std::mem::discriminant(&one.verdict), std::mem::discriminant(&two.verdict));
                prop_assert!(one.matched() || change.is_some());
                // The report says so exactly if a simulation would be about another circuit.
                for (report, first) in [(&one, 0), (&two, 2)] {
                    let has = |side| report.ground_ports.iter().any(|port| port.side == side);
                    prop_assert_eq!([has(Side::Layout), has(Side::Schematic)], [!is_simulated[first], !is_simulated[first + 1]]);
                }
            }
            (one, two) => {
                prop_assert!(!is_simulated[0] || !is_simulated[1]);
                for refusal in [one, two].into_iter().filter_map(Result::err) {
                    prop_assert!(refusal.to_string().contains("rename the port"), "{}", refusal);
                }
            }
        }
    }

    /// The verdict on small circuits is that of trying every mapping.
    #[test]
    fn small_circuits_agree_with_brute_force(left in cards(1..5), right in cards(1..5), related in 0..4_usize, change in (0..4_usize, 0..4_usize, 0..5_usize), ports in 0..3_usize) {
        // Most random pairs differ, so derive some from each other: a copy, or a copy with one terminal moved.
        let mut right = if related == 0 { right } else { left.clone() };
        if related == 1 {
            let device = change.0 % right.len();
            right[device].1[change.1] = change.2;
        }
        if related == 3 {
            right.iter_mut().flat_map(|card| &mut card.1).for_each(|net| *net = [0, 1, 3, 2, 4][*net]);
        }
        right.reverse();
        let names = ["", "a", "a b"][ports];
        let verdict = report(&small(names, &left), &small(names, &right)).verdict;
        match &verdict {
            Verdict::Matched(mapping) => prop_assert_eq!(mapping.devices.len(), left.len()),
            Verdict::Mismatched { mismatches, .. } => prop_assert!(!mismatches.is_empty()),
            Verdict::Undecided { .. } => prop_assert!(false, "undecided"),
            Verdict::Incomplete { .. } => prop_assert!(false, "only a layout can be incomplete"),
        }
        prop_assert_eq!(matches!(verdict, Verdict::Matched(_)), isomorphic(ports, &left, &right));
    }

    /// With a tolerance, a match always has a fitting pairing, and a mismatch never does.
    #[test]
    fn tolerant_verdicts_agree_with_brute_force(left in prop::collection::vec(95..110_i64, 1..5), right in prop::collection::vec(95..110_i64, 1..5), bridge in any::<bool>()) {
        let circuit = |values: &[i64]| {
            let cards = values.iter().enumerate().map(|(index, value)| format!("R{index} a {} {value}", if bridge { "b".to_owned() } else { format!("x{index}") }));
            top("a b", &cards.collect::<Vec<_>>().join("\n"))
        };
        let options = rules(vec![rule('R', "r", Check::Within { ppm: 40_000 })]);
        // Every resistor goes to a net of its own or all share two nets, so any pairing of them will do.
        fn fits(left: &[i64], right: &[i64]) -> bool {
            let Some((&first, rest)) = left.split_first() else { return right.is_empty() };
            (0..right.len()).any(|index| {
                let mut others = right.to_vec();
                let value = others.remove(index);
                (first - value).abs() * 25 <= value && fits(rest, &others)
            })
        }
        match with(&circuit(&left), &circuit(&right), &options)?.verdict {
            Verdict::Matched(_) => prop_assert!(fits(&left, &right)),
            Verdict::Mismatched { .. } => prop_assert!(!fits(&left, &right)),
            Verdict::Undecided { .. } => prop_assert!(!fits(&left, &right), "a pairing by value exists"),
            Verdict::Incomplete { .. } => prop_assert!(false, "only a layout can be incomplete"),
        }
    }
}

/// Every single change of some kinds to every transistor of a short chain.
#[test]
fn a_single_change_never_matches_and_reports_little() {
    let schematic = chain(8);
    let original = renamed(&schematic);
    let count = original.len();
    for ports in ["n0 vdd vss", "vdd vss", "n0 n8 vdd vss"] {
        let check = |layout: &[String]| {
            let report = report(&top(ports, &layout.join("\n")), &top(ports, &schematic.join("\n")));
            let Verdict::Mismatched { mismatches, .. } = report.verdict else { panic!("{layout:#?} gave {report:?}") };
            assert!(mismatches.len() <= 2, "{ports}: {layout:#?} gave {:#?}", mismatches.iter().map(Mismatch::to_string).collect::<Vec<_>>());
        };
        for index in 0..count {
            let words: Vec<&str> = original[index].split(' ').collect();
            let change = |card: String| {
                let mut layout = original.clone();
                layout[index] = card;
                check(&layout);
            };
            for terminal in 1..=4 {
                let nets: BTreeSet<&str> = original.iter().flat_map(|card| card.split(' ').skip(1).take(4)).collect();
                for net in nets.into_iter().chain(["floating"]).filter(|net| *net != words[terminal]) {
                    let mut words = words.clone();
                    words[terminal] = net;
                    change(words.join(" "));
                }
            }
            change(original[index].replace("w=", "w=1"));
            change(original[index].replace("ch ", "lvt "));
            change(format!("{}\nMX {}", original[index], words[1..].join(" ")));
            change(String::new());
        }
    }
}

#[test]
fn terminals_are_named_by_role() {
    let ports = "a b c d";
    let report = report(&top(ports, "Q1 a b c d npn\nR1 a b 1\nR2 c d 1"), &top(ports, "Q7 a b d d npn\nR8 b a 1\nR9 c d 1"));
    let Verdict::Mismatched { mismatches, .. } = report.verdict else { panic!("{report:?}") };
    let terminal = |device: &str| Terminal { device: device.into(), terminal: "emitter" };
    let net = |net: &str| crate::NetRef { net: net.into(), counterpart: Some(net.into()) };
    assert_eq!(mismatches, [Mismatch::Connection { layout: net("c"), schematic: net("d"), terminals: vec![(terminal("Q1"), terminal("Q7"))] }]);
}

/// 105,000 devices, most of them with values of their own: fingers, capacitors in parallel and resistors in series. To
/// see how long each comparison takes, run it with `--ignored --nocapture`.
#[test]
#[ignore = "takes a minute"]
fn a_hundred_thousand_devices() {
    let stage = |at: usize| {
        let (gate, next) = (format!("n{at}"), format!("n{}", at + 1));
        [
            format!("MA{at} {next} {gate} vss vss nch w={at}.5n l=0.1u ad=1.{at}p"),
            format!("MB{at} {next} {gate} vss vss nch w=1u l=0.1u ad=1p"),
            format!("MP{at} {next} {gate} vdd vdd pch w=2.{at}u l=0.1u"),
            format!("CA{at} {next} vss 1.{at}f"),
            format!("CB{at} vss {next} 2f"),
            format!("RA{at} {next} x{at} 1.{at}k"),
            format!("RB{at} x{at} vdd 3{at}"),
        ]
    };
    let cards: Vec<String> = (0..15_000).flat_map(stage).collect();
    let (schematic, layout) = (top("n0 vdd vss", &cards.join("\n")), top("n0 vdd vss", &cards.iter().rev().cloned().collect::<Vec<_>>().join("\n")));
    let reduction = Reduction { parallel_transistors: ParallelTransistors::AddWidths, parallel_capacitors: true, series_resistors: true };
    let tolerance = [('M', "w"), ('C', "c"), ('R', "r")].map(|(element, parameter)| rule(element, parameter, Check::Within { ppm: 1 }));
    for (name, options) in [
        ("exact", CompareOptions::default()),
        ("with a tolerance", rules(tolerance.to_vec())),
        ("reduced", CompareOptions { reduction, ..CompareOptions::default() }),
        ("reduced, with a tolerance", CompareOptions { reduction, ..rules(tolerance.to_vec()) }),
    ] {
        let start = std::time::Instant::now();
        let report = with(&layout, &schematic, &options).unwrap();
        println!("{name}: {:?}, merged: {}", start.elapsed(), report.layout_merges.len());
        assert!(report.matched(), "{name}");
    }
}
