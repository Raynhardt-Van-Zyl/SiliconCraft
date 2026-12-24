use std::collections::BTreeMap;

use proptest::prelude::*;
use siliconcraft_netlist::{Dialect, Netlist, parse};

use crate::{Check, CompareOptions, LvsReport, Mismatch, ParallelTransistors, ParameterRule, Reduction, Result, Source, Verdict, compare, reduce};

fn netlist(text: &str) -> Netlist {
    parse(&format!("title\n{text}"), Dialect::Ngspice).unwrap()
}

fn with(layout: &str, schematic: &str, options: &CompareOptions) -> Result<LvsReport> {
    let (layout, schematic) = (netlist(layout), netlist(schematic));
    compare(Source { netlist: &layout, top: "top" }, Source { netlist: &schematic, top: "top" }, options)
}

fn report(layout: &str, schematic: &str) -> LvsReport {
    with(layout, schematic, &CompareOptions::default()).unwrap()
}

#[track_caller]
fn matches(layout: &str, schematic: &str) {
    let report = report(layout, schematic);
    assert!(report.matched(), "{layout}\nand\n{schematic}\ngave {:?}", report.verdict);
}

/// The mismatches as text.
#[track_caller]
fn differs(layout: &str, schematic: &str) -> Vec<String> {
    match report(layout, schematic).verdict {
        Verdict::Mismatched { mismatches, omitted: 0 } => mismatches.iter().map(Mismatch::to_string).collect(),
        other => panic!("{layout}\nand\n{schematic}\ngave {other:?}"),
    }
}

/// The text is refused on either side of a comparison with `other`, and the refusal says which.
#[track_caller]
fn refused(text: &str, other: &str, reason: &str) {
    for (result, side) in
        [(with(text, other, &CompareOptions::default()), "layout: "), (with(other, text, &CompareOptions::default()), "schematic: ")]
    {
        let refusal = result.map(|report| report.verdict).expect_err(text).to_string();
        assert!(refusal.starts_with("lvs::compare ") && refusal.contains(&format!("{side}{reason}")), "{reason:?} is not in {refusal}");
    }
}

const PARAMETERISED: &str = "\
.param wu=0.5u ratio=2.5
.param lmin=0.13u
.subckt inv a y vdd vss wn=wu wp={ratio*wn} l={lmin} k=1
MN y a vss vss nch w={wn} l=l ad='wn * 0.3u' m={k}
MP y a vdd vdd pch w={wp} l={l} m={2*k}
.ends
.subckt top in out vdd vss wload=1u
X1 in n1 vdd vss inv wn={wload}
X2 n1 n2 vdd vss inv wn={taper*wload} k=4
X3 n2 out vdd vss inv wp=wload
C1 out vss {wload*2n}
.param taper=3
.ends";

/// The same circuit, worked out by hand.
const FLAT: &str = "\
.subckt top in out vdd vss
M1 a in vss vss nch w=1u l=130n ad=0.3p
M2 a in vdd vdd pch w=2.5u l=130n m=2
M3 b a vss vss nch w=3u l=130n ad=0.9p m=4
M4 b a vdd vdd pch w=7.5u l=130n m=8
M5 out b vss vss nch w=0.5u l=130n ad=0.15p
M6 out b vdd vdd pch w=1u l=130n m=2
C7 out vss 2f
.ends";

#[test]
fn a_parameterised_hierarchy_matches_the_flat_circuit_it_describes() {
    matches(PARAMETERISED, FLAT);
    matches(FLAT, PARAMETERISED);
    // Other names, defaults and expressions for the same values, and a value that no device uses.
    for (from, to) in [
        ("taper", "j"),
        ("wn", "width"),
        ("wu=0.5u", "wu={1u/2}"),
        ("taper=3", "taper='wload*3e6'"),
        ("l={lmin}", "l=130n"),
        ("l={lmin}", "unused={1/4} l={lmin}"),
        ("wn * 0.3u", "0.1*wn*3u"),
        ("k=4", "k={2**(taper-1)}"),
        ("inv wp=wload", "INV wn=5e-7 wp={wload}"),
        ("wload=1u", "wload={2*wu}"),
    ] {
        let other = PARAMETERISED.replace(from, to);
        assert_ne!(other, PARAMETERISED);
        matches(&other, FLAT);
        matches(PARAMETERISED, &other);
    }
}

#[test]
fn one_other_value_or_connection_in_a_hierarchy_is_a_mismatch() {
    for (from, to) in [
        ("wu=0.5u", "wu=0.51u"),
        ("ratio=2.5", "ratio=2.6"),
        ("lmin=0.13u", "lmin=0.131u"),
        ("wn * 0.3u", "wn * 0.31u"),
        ("m={2*k}", "m={k}"),
        ("wload=1u", "wload=1.1u"),
        ("inv wn={wload}", "inv"),
        ("k=4", "k=5"),
        (" k=4", ""),
        ("wp=wload", "wn=wload"),
        ("2n", "2.01n"),
        ("taper=3", "taper=4"),
        ("X2 n1 n2", "X2 n1 out"),
        ("X3 n2 out vdd vss", "X3 n2 out vss vdd"),
        ("MN y a vss vss", "MN y a vdd vss"),
        ("nch", "nlvt"),
    ] {
        let other = PARAMETERISED.replacen(from, to, 1);
        assert_ne!(other, PARAMETERISED);
        assert!(!differs(&other, FLAT).is_empty());
        assert!(!differs(PARAMETERISED, &other).is_empty());
    }
    // A mismatch shows the value that an expression came to.
    let other = PARAMETERISED.replace("ratio=2.5", "ratio=2");
    assert_eq!(
        differs(&other, FLAT),
        ["w is 0.000002 in the layout, 2.5u in the schematic: M.X1.MP = M2", "w is 0.000006 in the layout, 7.5u in the schematic: M.X2.MP = M4"]
    );
}

/// What ngspice 42 reads differently has no single circuit to compare. The rules are those of `flatten`.
#[test]
fn a_value_with_two_readings_is_refused_on_either_side() {
    let plain = ".subckt top a\nR1 a 0 1\n.ends";
    let text = |device: &str, instance: &str| format!(".subckt cell p r=1 s=1\n{device}\n.ends\n.subckt top a r=2\nX1 a cell {instance}\n.ends");
    refused(&text("R1 p 0 {r} m=2", "m=3"), plain, "instance \"X1\": \"R.X1.R1\": multipliers multiply here, and in ngspice 42 the m of an instance");
    refused(&text("R1 p 0 {r}", "s={2*r}"), plain, "\"s\" of \"X1\" in subcircuit \"top\": \"{2*r}\": subcircuit \"cell\" has \"r\" too");
    refused(&text("R1 p 0 {1mil}", ""), plain, "instance \"X1\": \"R1\" in subcircuit \"cell\": \"{1mil}\": MIL is 25.4e-6 to some simulators");
    // Written so that they mean the same everywhere.
    matches(&text("R1 p 0 {r} m={2*s}", "s=3"), ".subckt top a\nR1 a 0 1 m=6\n.ends");
    matches(&text("R1 p 0 {s}", "s={2*r_outer}\n.param r_outer={r}"), ".subckt top a\nR1 a 0 4\n.ends");
    // The `m` of a device does not matter if it is ignored.
    let report = with(&text("R1 p 0 {r} m=2", "m=3"), plain, &ignoring(&[('R', "m")], Reduction::default())).unwrap();
    assert!(report.matched());
}

/// Two copies of a circuit share its inner nets if `m` makes them, and do not if they are written out.
#[test]
fn a_multiplier_is_not_two_instances() {
    let cell = |cards: &str| format!(".subckt cell a y\n{cards}\n.ends\n");
    let twice = |cell: &str| format!("{cell}.subckt top a y\nX1 a y cell\nX2 a y cell\n.ends");
    let double = |cell: &str| format!("{cell}.subckt top a y\nX1 a y cell m=2\n.ends");
    let merged = CompareOptions {
        reduction: Reduction { parallel_transistors: ParallelTransistors::AddMultipliers, ..Reduction::default() },
        ..CompareOptions::default()
    };
    let (single, stack) = (cell("M1 y a 0 0 nch"), cell("M1 y a x 0 nch\nM2 x a 0 0 nch"));
    for cell in [&single, &stack] {
        assert!(!differs(&twice(cell), &double(cell)).is_empty());
    }
    assert!(with(&twice(&single), &double(&single), &merged).unwrap().matched());
    assert!(!with(&twice(&stack), &double(&stack), &merged).unwrap().matched());
}

#[test]
fn the_top_has_its_default_parameters() {
    let divider = |defaults: &str| format!(".subckt top a {defaults}\nR1 a 0 {{r}}\n.ends");
    let plain = |value: &str| format!(".subckt top a\nR1 a 0 {value}\n.ends");
    matches(&divider("r=1k"), &plain("1k"));
    matches(&divider("r=1k"), &divider("half=500 r={2*half}"));
    assert_eq!(differs(&divider("r=2k"), &plain("1k")), ["r is 2000 in the layout, 1k in the schematic: R1 = R1"]);
    // The report says for which values the verdict holds.
    let report = report(&divider("half=500 R={2*half}"), &plain("1k"));
    assert_eq!(report.layout_defaults, [("half", "500"), ("R", "{2*half}")].map(|(name, value)| (name.to_owned(), value.to_owned())));
    assert!(report.matched() && report.schematic_defaults.is_empty());
    // An instance in another circuit gives it other values.
    let other = divider("r=1k").replace("top", "cell") + "\n.subckt top a\nX1 a cell r=2k\n.ends";
    matches(&other, &plain("2k"));
}

fn ignoring(parameters: &[(char, &str)], reduction: Reduction) -> CompareOptions {
    let rule = |&(element, parameter): &(char, &str)| ParameterRule { element, parameter: parameter.into(), check: Check::Ignored };
    CompareOptions { parameters: parameters.iter().map(rule).collect(), reduction, ..CompareOptions::default() }
}

#[test]
fn a_value_that_is_ignored_is_not_read() {
    let text = |ad: &str, r: &str| {
        format!(
            ".subckt cell p q rpoly=5\nM1 p q 0 0 nch w=1u AD={ad} as=1p\nR1 p q {r} rpoly\nR2 p q {r}\nC1 p q cmim c={ad}\n.ends\n\
             .subckt top a b dvt=1\nX1 a b cell\n.ends"
        )
    };
    let schematic = ".subckt top a b\nM1 a b 0 0 nch w=1u\nR1 a b rpoly\nR2 a b 7\nC1 a b cmim\n.ends";
    let options = ignoring(&[('M', "AS"), ('R', "r"), ('C', "C")], Reduction::default());
    let exact = CompareOptions::default();
    for value in ["{x}", "{1/0}", "{1/3}", "'sqrt(2)'"] {
        let report = with(&text(value, value), schematic, &options).unwrap();
        assert!(report.matched() && report.text_parameters.is_empty(), "{value}: {report:?}");
        assert!(with(schematic, &text(value, value), &options).unwrap().matched(), "{value}");
        assert!(with(&text(value, "1"), &text("1", "1"), &exact).is_err(), "{value}");
    }
    // Misread numbers, misspelt names, and words that a circuit further out could give a value.
    for value in ["10A", "wide", "dvt"] {
        assert!(with(&text(value, "1"), schematic, &options).unwrap().matched(), "{value}");
        assert!(with(&text(value, "1"), &text("1", "1"), &exact).is_err(), "{value}");
    }

    // The same fault anywhere else is still found.
    let other = text("{x}", "1").replace("w=1u", "w={x}");
    let refusal = with(&other, schematic, &options).unwrap_err().to_string();
    assert!(refusal.contains("layout: \"w\" of \"M1\" in subcircuit \"cell\": \"{x}\""), "{refusal}");
    let other = text("{x}", "1").replace("X1 a b cell", "X1 a b cell rpoly={x}");
    assert!(with(schematic, &other, &options).unwrap_err().to_string().contains("schematic: \"rpoly\" of \"X1\""));
    // Other elements are not covered.
    assert!(with(&text("1", "{x}"), schematic, &ignoring(&[('M', "as"), ('C', "c")], Reduction::default())).is_err());
}

/// If the caller does not care about a parameter, it does not keep devices from merging either.
#[test]
fn what_is_ignored_does_not_keep_devices_apart() {
    let circuit = |cards: &str| format!(".subckt top d g s b\n{cards}\n.ends");
    let reduction = |parallel_transistors| Reduction { parallel_transistors, parallel_capacitors: true, series_resistors: true };
    let multipliers = reduction(ParallelTransistors::AddMultipliers);
    let widths = reduction(ParallelTransistors::AddWidths);

    let fingers = circuit("M1 d g s b nch w=1u l=1u nf=2 sa=1u ad=1p geomod=1\nM2 s g d b nch w=1u l=1u nf=1 sa={x}");
    let ignored = [('M', "nf"), ('M', "sa"), ('M', "ad"), ('M', "geomod")];
    for (rules, single) in [(multipliers, "w=1u m=2"), (widths, "w=2u"), (widths, "w=1u m=2 nf=4")] {
        let single = circuit(&format!("M9 d g s b nch l=1u {single}"));
        assert!(with(&fingers, &single, &ignoring(&ignored, rules)).unwrap().matched(), "{single}");
        assert!(!with(&fingers.replace("{x}", "1"), &single, &ignoring(&ignored[1..], rules)).unwrap().matched());
    }

    // The same goes for capacitors and resistors.
    let parts = circuit("C1 d s 1 ic={x}\nC2 d s 2\nR1 d x 1 tc1=1\nR2 x s 2 tc1=2");
    let whole = circuit("C1 d s 3\nR1 s d 3");
    assert!(with(&parts, &whole, &ignoring(&[('C', "ic"), ('R', "tc1")], widths)).unwrap().matched());
    assert!(!with(&parts.replace("{x}", "1"), &whole, &ignoring(&[('R', "tc1")], widths)).unwrap().matched());

    // The sums themselves can be ignored: 1 stands for a value that is not read or not there.
    let parts = circuit("M1 d g s b nch l=1u w={x}\nM2 d g s b nch l=1u m=3\nC1 d s {x}\nC2 d s 2 m=2\nR1 d x {x}\nR2 x s 5");
    let whole = circuit("M1 d g s b nch l=1u\nC1 d s 3\nR1 s d 7");
    let sums = ignoring(&[('M', "w"), ('C', "c"), ('R', "r")], widths);
    let report = with(&parts, &whole, &sums).unwrap();
    assert!(report.matched(), "{:?}", report.verdict);
    assert_eq!(report.layout_merges.len(), 3);

    // An ignored multiplier counts neither on a device nor on an instance.
    let cell = ".subckt cell d g s b\nM1 d g s b nch w=1u l=1u m={x}\n.ends\n";
    let instance = format!("{cell}{}", circuit("X1 d g s b cell m=2"));
    for rules in [Reduction::default(), multipliers, widths] {
        let report = with(&instance, &circuit("M1 d g s b nch w=1u l=1u m=3"), &ignoring(&[('M', "m")], rules)).unwrap();
        assert!(report.matched(), "{:?}", report.verdict);
    }
}

#[test]
fn refusals_name_the_side_and_the_place() {
    let plain = ".subckt top a\nR1 a 0 1\n.ends";
    let cell = |defaults: &str, value: &str, instance: &str| {
        format!(".subckt cell p {defaults}\nR1 p 0 {value}\n.ends\n.subckt top a\nX1 a cell {instance}\n.ends")
    };
    for (defaults, value, instance, reason) in [
        ("r=1", "{r/3}", "", "instance \"X1\": \"R1\" in subcircuit \"cell\": \"{r/3}\": the result 1/3 has no finite decimal"),
        ("r=1", "{1/(r-2)}", "r=2", "instance \"X1\": \"R1\" in subcircuit \"cell\": \"{1/(r-2)}\": a division by zero"),
        ("r=1", "{int(r)}", "", "\"R1\" in subcircuit \"cell\": \"{int(r)}\": the function \"int\""),
        ("", "{r}", "", "\"R1\" in subcircuit \"cell\": \"{r}\": \"r\" at character 2 is not defined"),
        ("r=1", "{r}", "s=2", "\"s\" of \"X1\" in subcircuit \"top\": subcircuit \"cell\" has no such parameter"),
        ("r=1", "{r}", "r=10A", "\"r\" of \"X1\" in subcircuit \"top\": \"10A\": \"10A\" is ambiguous"),
        ("r=1", "{r}", "r=big", "\"r\" of \"X1\" in subcircuit \"top\": \"big\""),
        ("r=1", "{r}", "m=1.5", "\"m\" of \"X1\" in subcircuit \"top\": \"1.5\": a multiplier counts parallel copies"),
        ("r={s} s={r}", "1", "", "the parameter \"r\" in subcircuit \"cell\" depends on itself"),
        ("", "1\nX9 p nfet", "", "instance \"X9\" in \"cell\": subcircuit \"nfet\" is not defined"),
    ] {
        refused(&cell(defaults, value, instance), plain, reason);
    }
    // A fault that nothing uses does not matter.
    matches(&cell("r=1 bad={x}", "{r}", ""), plain);
}

/// Some simulators look a name up in the circuits around an instance. There, equal words could be different values.
#[test]
fn a_word_with_a_value_further_out_is_refused() {
    let text = |cell: &str, mid: &str, top: &str| {
        format!(
            ".subckt cell p {cell}\n.ends\n.subckt mid p {mid}\nX1 p cell\n.ends\n.subckt beside p dvt=1\nR1 p 0 {{dvt}}\n.ends\n\
             .subckt top a {top}\nX0 a cell\nX1 a mid\nX2 a beside\n.ends"
        )
    };
    let word = "\nM1 p p 0 0 nch delvto=dvt";
    let refusal = "\"delvto\" of \"M1\" in subcircuit \"cell\" is the word \"dvt\", which has a value only outside \"cell\"";
    // Nothing around `cell` has it, so it can only be a word.
    let free = text(word, "", "");
    let report = report(&free, &free);
    assert!(report.matched());
    assert_eq!(report.text_parameters.iter().map(|text| (text.parameter.as_str(), text.devices)).collect::<Vec<_>>(), [("delvto", 4)]);
    refused(&text(word, "", "dvt=1m"), &free, refusal);
    refused(&text(word, "", "dvt=1m").replace("X0 a cell\n", ""), &free, refusal);
    refused(&text(word, "DVT=1m", ""), &free, refusal);
    refused(&text(word, "\n.param dvt=1m", ""), &free, refusal);

    // A value that `cell` sees itself is that value.
    for text in [text(&format!("dvt=1m{word}"), "", "dvt=2m"), text(word, "", "") + "\n.param dvt=0.001"] {
        matches(&text, &free.replace("delvto=dvt", "delvto=1m"));
    }

    // Wherever a word can stand.
    let cards = "\nM1 p p 0 0 nch delvto=kind\nX9 p leaf";
    let leaf = "\n.subckt leaf p kind=x\nR1 p 0 1 note={kind}\n.ends";
    for (cell, reason) in [
        (format!("kind=dvt{cards}"), "\"kind\" in subcircuit \"cell\" is the word \"dvt\""),
        (format!("kind=y{cards} kind=dvt"), "\"kind\" of \"X9\" in subcircuit \"cell\": \"dvt\": a circuit that contains this one has a parameter"),
        ("\nR1 p 0 dvt".into(), "\"model\" of \"R1\" in subcircuit \"cell\" is the word \"dvt\""),
        // Without a value, this could be one. `flatten` refuses it if `cell` itself has `dvt`.
        ("\nR1 p 0 dvt*2".into(), "\"model\" of \"R1\" in subcircuit \"cell\" is the word \"dvt*2\", in which \"dvt\" has a value only outside"),
        ("\nC1 p 0 x-DVT ic=1".into(), "\"model\" of \"C1\" in subcircuit \"cell\" is the word \"x-DVT\", in which \"DVT\" has a value only outside"),
        // A parameter `m` would not help: then no instance could have a multiplier.
        ("\nR1 p 0 1 note=m".into(), "\"note\" of \"R1\" in subcircuit \"cell\" is the word \"m\", which is the multiplier of the instance"),
    ] {
        refused(&(text(&cell, "", "dvt=1") + leaf), &free, reason);
    }
    // A model beside a value is only a model, and other names that contain this one are other words.
    let plain = text("\nR1 p 0 1 dvt\nL1 p 0 my_dvt\nM1 p p 0 0 nch delvto=dvt2", "", "dvt=1");
    matches(&plain, &plain);
    refused(&text("\nL1 p 0 dvt", "", "dvt=1"), &free, "\"model\" of \"L1\" in subcircuit \"cell\" is the word \"dvt\", which has a value only");
    // A definition in the circuit itself counts, on either card.
    matches(&text(&format!("{word}\n.param dvt=1m"), "", "dvt=2m"), &free.replace("delvto=dvt", "delvto=1m"));
    // Nothing is further out than the top.
    let words = ".subckt top a\nR1 a 0 1 note=m\nR2 a 0 dvt\n.ends";
    matches(words, words);

    // Names are looked up 64 at a time. Only the last of these is a parameter around `cell`.
    let names: Vec<String> = (100..200).map(|number| format!("n{number}")).collect();
    let words: String = names.iter().map(|name| format!(" a{name}={name}")).collect();
    let defaults: String = names.iter().map(|name| format!(" {name}=1")).collect();
    let many = |top: &str| text(&format!("\nR1 p 0 1{words}"), "", top).replace("dvt=1", &format!("dvt=1{defaults}"));
    matches(&many(""), &many(""));
    refused(&many("n199=1"), &many(""), "\"an199\" of \"R1\" in subcircuit \"cell\" is the word \"n199\"");
}

/// `flatten` takes the model of a transistor or diode as a name. If it is also a parameter, instances may give that
/// parameter another model on each side, and nothing in the flat circuits would show it.
#[test]
fn a_model_with_the_name_of_a_parameter_is_refused() {
    let cell = |cards: &str, defaults: &str, instance: &str| {
        format!(".subckt cell d g s b {defaults}\n{cards}\n.ends\n.subckt top d g s b\nX1 d g s b cell {instance}\n.ends")
    };
    let transistor = "M1 d g s b Kind w=1u";
    let plain = cell(transistor, "", "");
    matches(&plain, &plain);
    let refusal = "\"model\" of \"M1\" in subcircuit \"cell\" is the word \"Kind\", which is also the name of a parameter";
    for model in ["nch", "pch"] {
        refused(&cell(transistor, "kind=nch", &format!("kind={model}")), &plain, refusal);
    }
    refused(&cell(transistor, "kind=nch", ""), &plain, refusal);
    for (card, name) in [("Q1 d g s Kind", "Q1"), ("D1 d s Kind", "D1")] {
        refused(&cell(card, "kind=a", "kind=b"), &plain, &format!("\"model\" of {name:?} in subcircuit \"cell\" is the word \"Kind\""));
    }
    // The top itself, and a parameter further out.
    refused(&format!(".subckt top d g s b kind=nch\n{transistor}\n.ends"), &plain, &refusal.replace("cell", "top"));
    refused(&plain.replace("top d g s b", "top d g s b kind=nch"), &plain, refusal);
    // A parameter of a circuit beside it is no concern.
    let beside = plain.replace("\nX1", "\nX2 d g s b other\nX1") + "\n.subckt other d g s b kind=1\nR1 d s {kind}\n.ends";
    matches(&beside, &beside);
}

#[test]
fn an_instance_of_nothing_is_refused() {
    let text =
        |cards: &str| format!(".subckt pad p w=1\n.ends\n.subckt wrapper p\nR1 p 0 1\nX1 p PAD\n.ends\n.subckt top a\nR1 a 0 1\n{cards}\n.ends");
    matches(&text(""), &text(""));
    refused(&text("X7 a pad w=2"), &text(""), "instance \"X7\" in \"top\" is of subcircuit \"pad\", which has nothing in it");
    refused(&text("X7 a wrapper"), &text(""), "instance \"X1\" in \"wrapper\" is of subcircuit \"PAD\", which has nothing in it");

    // The resistors are in series only if nothing is connected between them.
    let series = netlist(".subckt pad p\n.ends\n.subckt top a b\nR1 a x 1\nR2 x b 1\nX1 x pad\n.ends");
    let rules = Reduction { series_resistors: true, ..Reduction::default() };
    let refusal = reduce(Source { netlist: &series, top: "top" }, &rules).unwrap_err().to_string();
    assert!(refusal.starts_with("lvs::reduce ") && refusal.contains("the instance would be lost"), "{refusal}");
}

/// The names of the parameters that a circuit sees: two that an instance can set, one of its own, and one from
/// outside every subcircuit. The number of the circuit follows the first three. Then a value on an instance has no name
/// that the subcircuit has too, which could mean something else there.
const NAMES: [&str; 4] = ["ka", "kb", "kc", "kg"];

fn name_in(circuit: usize, name: usize) -> String {
    if name == 3 { NAMES[name].to_owned() } else { format!("{}{circuit}", NAMES[name]) }
}

/// A way to write a number of nano-units with the parameters in [`NAMES`].
#[derive(Debug, Clone, Copy)]
enum Written {
    Number(u64),
    Name(usize),
    Product(usize, u64),
    Sum(usize, usize),
}

impl Written {
    /// With names only from this list.
    fn within(self, names: &[usize]) -> Self {
        let name = |name: usize| names[name % names.len()];
        match self {
            Self::Number(_) => self,
            Self::Name(a) => Self::Name(name(a)),
            Self::Product(a, factor) => Self::Product(name(a), factor),
            Self::Sum(a, b) => Self::Sum(name(a), name(b)),
        }
    }

    fn value(self, parameters: &[u64; 4]) -> u64 {
        match self {
            Self::Number(number) => number,
            Self::Name(a) => parameters[a],
            Self::Product(a, factor) => parameters[a] * factor,
            Self::Sum(a, b) => parameters[a] + parameters[b],
        }
    }

    /// As it is written in the circuit with this number.
    fn text(self, circuit: usize) -> String {
        let name = |name| name_in(circuit, name);
        match self {
            Self::Number(number) => format!("{number}n"),
            Self::Name(a) => format!("{{{}}}", name(a)),
            Self::Product(a, factor) => format!("{{{}*{}/3}}", name(a), factor * 3),
            Self::Sum(a, b) => format!("'{} + {}'", name(a), name(b)),
        }
    }
}

const NETS: [&str; 5] = ["p", "q", "x", "0", "Gnd"];

/// A subcircuit with ports `p` and `q`.
#[derive(Debug, Clone)]
struct Cell {
    defaults: [Written; 2],
    local: Written,
    /// Whether it is a transistor and not a resistor, its nets, its width or resistance, and its multiplier.
    devices: Vec<(bool, [usize; 4], Written, u64)>,
    instances: Vec<Instance>,
}

/// Which of the later cells it is, its nets, what it sets, and its multiplier.
type Instance = (usize, [usize; 2], [Option<Written>; 2], u64);

/// A device of the flat circuit: whether it is a transistor, its nets, its value and its multiplier.
type Flat = (bool, Vec<String>, u64, u64);

fn cell_text(cells: &[Cell], at: usize) -> String {
    let Cell { defaults, local, devices, instances } = &cells[at];
    let name = |at: usize| if at == 0 { "top".to_owned() } else { format!("c{at}") };
    let [ka, kb] = defaults.map(|value| value.text(at));
    // The number of copies is a parameter, because simulators differ on an `m` inside an instance with an `m`.
    let mut text = format!(".subckt {} p q ka{at}={ka} kb{at}={kb} copies=1\n", name(at));
    for (index, (transistor, nets, value, m)) in devices.iter().enumerate() {
        let ([a, b, c, d], value) = (nets.map(|net| NETS[net]), value.text(at));
        let device = if *transistor { format!("M{index} {a} {b} {c} {d} nch w={value}") } else { format!("R{index} {a} {b} {value}") };
        text += &format!("{device} m={{{m}*copies}}\n");
    }
    for (index, (child, nets, given, m)) in instances.iter().enumerate().filter(|_| at + 1 < cells.len()) {
        let [a, b] = nets.map(|net| NETS[net]);
        let child = at + 1 + child % (cells.len() - at - 1);
        let given = given.iter().enumerate().filter_map(|(parameter, value)| Some(format!(" {}={}", name_in(child, parameter), (*value)?.text(at))));
        text += &format!("X{index} {a} {b} {}{} copies={{copies*{m}}}\n", name(child), given.collect::<String>());
    }
    text + &format!(".param kc{at}={}\n.ends\n", local.text(at))
}

/// The oracle: list the devices under one instance, with plain integers.
fn expand(cells: &[Cell], at: usize, global: u64, path: &str, ports: [&str; 2], given: [Option<u64>; 2], copies: u64) -> Vec<Flat> {
    let Cell { defaults, local, devices, instances } = &cells[at];
    let mut parameters = [0, 0, 0, global];
    for (place, value) in defaults.iter().chain([local]).enumerate() {
        parameters[place] = given.get(place).copied().flatten().unwrap_or_else(|| value.value(&parameters));
    }
    let net = |net: usize| match NETS[net] {
        "p" => ports[0].to_owned(),
        "q" => ports[1].to_owned(),
        "0" | "Gnd" => "0".to_owned(),
        inner => format!("{path}{inner}"),
    };
    let device = |(transistor, nets, value, m): &(bool, [usize; 4], Written, u64)| {
        let nets = nets[..if *transistor { 4 } else { 2 }].iter().map(|&place| net(place)).collect();
        (*transistor, nets, value.value(&parameters), m * copies)
    };
    let mut flat: Vec<Flat> = devices.iter().map(device).collect();
    for (index, (child, nets, values, m)) in instances.iter().enumerate().filter(|_| at + 1 < cells.len()) {
        let values = values.map(|value| value.map(|value| value.value(&parameters)));
        let (nets, child) = (nets.map(net), at + 1 + child % (cells.len() - at - 1));
        flat.extend(expand(cells, child, global, &format!("{path}{index}_"), [&nets[0], &nets[1]], values, copies * m));
    }
    flat
}

/// The devices as a netlist, in another order, with other names and units, and some of them turned around.
fn flat_text(devices: &[Flat]) -> String {
    let card = |(index, (transistor, nets, value, m)): (usize, &Flat)| {
        let mut nets: Vec<_> = nets.iter().map(|net| if ["p", "q", "0"].contains(&net.as_str()) { net.clone() } else { format!("w{net}") }).collect();
        let last = nets.len() - if *transistor { 2 } else { 1 };
        if index % 2 == 0 {
            nets.swap(0, last);
        }
        let (nets, m) = (nets.join(" "), if *m == 1 { String::new() } else { format!(" m={m}") });
        if *transistor { format!("M{index} {nets} nch{m} w={value}000p\n") } else { format!("R{index} {nets} {value}e-9{m}\n") }
    };
    format!(".subckt top p q\n{}.ends", devices.iter().enumerate().rev().map(card).collect::<String>())
}

/// A connection of a net: whether to a transistor, to which terminal, and the value and multiplier of the device.
type Connection = (bool, usize, u64, u64);

/// The name of every net, if that counts, and its connections. Circuits for which this differs cannot correspond.
fn connections(devices: &[Flat]) -> Vec<(String, Vec<Connection>)> {
    let mut nets = BTreeMap::from([("p", Vec::new()), ("q", Vec::new())]);
    for (transistor, terminals, value, m) in devices {
        for (terminal, net) in terminals.iter().enumerate() {
            // Drain and source are one role, and so are the ends of a resistor.
            let role = if (*transistor && terminal == 2) || (!transistor && terminal == 1) { 0 } else { terminal };
            nets.entry(net.as_str()).or_default().push((*transistor, role, *value, *m));
        }
    }
    let named = |net: &str| if ["p", "q", "0"].contains(&net) { net.to_owned() } else { String::new() };
    let mut nets: Vec<_> = nets.into_iter().map(|(net, terminals)| (named(net), terminals)).collect();
    nets.iter_mut().for_each(|(_, terminals)| terminals.sort_unstable());
    nets.sort_unstable();
    nets
}

fn written() -> impl Strategy<Value = Written> {
    prop_oneof![
        (1..50_u64).prop_map(Written::Number),
        (0..4_usize).prop_map(Written::Name),
        (0..4_usize, 1..5_u64).prop_map(|(a, factor)| Written::Product(a, factor)),
        (0..4_usize, 0..4_usize).prop_map(|(a, b)| Written::Sum(a, b)),
    ]
}

fn cell() -> impl Strategy<Value = Cell> {
    let net = 0..NETS.len();
    let device = (any::<bool>(), [net.clone(), net.clone(), net.clone(), net.clone()], written(), 1..3_u64);
    let given = [prop::option::of(written()), prop::option::of(written())];
    let instance = (0..2_usize, [net.clone(), net], given, 1..3_u64);
    let lists = (prop::collection::vec(device, 1..3), prop::collection::vec(instance, 1..3));
    ([written(), written()], written(), lists).prop_map(|([ka, kb], local, (devices, instances))| Cell {
        // Each sees only those before it, so that there is no circle.
        defaults: [ka.within(&[3]), kb.within(&[0, 3])],
        local: local.within(&[0, 1, 3]),
        devices,
        instances,
    })
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(600))]

    /// A hierarchy with parameters matches the flat circuit it describes, and no longer does after one change.
    #[test]
    fn a_random_hierarchy_matches_its_flat_form_only(
        cells in prop::collection::vec(cell(), 3),
        global in 1..50_u64,
        reduction in prop::sample::select(vec![ParallelTransistors::Keep, ParallelTransistors::AddMultipliers, ParallelTransistors::AddWidths]),
        change in (any::<prop::sample::Index>(), 0..4_usize, any::<prop::sample::Index>()),
        other_default in (0..3_usize, 0..2_usize, written()),
    ) {
        let hierarchy = |cells: &[Cell]| {
            let text: String = (0..cells.len()).map(|at| cell_text(cells, at)).collect();
            format!("{text}.param kg={global}n")
        };
        let expanded = |cells: &[Cell]| expand(cells, 0, global, "", ["p", "q"], [None, None], 1);
        let (text, flat) = (hierarchy(&cells), expanded(&cells));
        let merged = CompareOptions {
            reduction: Reduction { parallel_transistors: reduction, parallel_capacitors: true, series_resistors: true },
            ..CompareOptions::default()
        };
        for options in [&CompareOptions::default(), &merged] {
            for (layout, schematic) in [(&text, &flat_text(&flat)), (&flat_text(&flat), &text)] {
                let verdict = with(layout, schematic, options)?.verdict;
                prop_assert!(matches!(verdict, Verdict::Matched(_)), "{}\nand\n{}\ngave {:?}", layout, schematic, verdict);
            }
        }
        let differ = |text: &str, flat: &str| -> std::result::Result<(), TestCaseError> {
            for (layout, schematic) in [(text, flat), (flat, text)] {
                let verdict = report(layout, schematic).verdict;
                prop_assert!(matches!(verdict, Verdict::Mismatched { .. }), "{}\nand\n{}\ngave {:?}", layout, schematic, verdict);
            }
            Ok(())
        };

        // Another value or multiplier of one device.
        let device = change.0.index(flat.len());
        let (mut value, mut multiplier) = (flat.clone(), flat.clone());
        value[device].2 += 1;
        multiplier[device].3 += 1;
        differ(&text, &flat_text(&value))?;
        differ(&text, &flat_text(&multiplier))?;

        // Another net at one terminal, unless that may give the same circuit.
        let nets: Vec<String> = flat.iter().flat_map(|device| device.1.clone()).chain(["floating".to_owned()]).collect();
        let mut moved = flat.clone();
        let terminal = change.1 % moved[device].1.len();
        moved[device].1[terminal] = nets[change.2.index(nets.len())].clone();
        if connections(&moved) != connections(&flat) {
            differ(&text, &flat_text(&moved))?;
        }

        // Another default in the hierarchy matters exactly if it reaches a device.
        let mut cells = cells;
        let (at, place, default) = other_default;
        cells[at].defaults[place] = default.within(if place == 0 { &[3] } else { &[0, 3] });
        let changed = expanded(&cells);
        if changed == flat {
            prop_assert!(report(&hierarchy(&cells), &flat_text(&flat)).matched());
        } else if connections(&changed) != connections(&flat) {
            differ(&hierarchy(&cells), &flat_text(&flat))?;
        }
    }
}

/// Two inverters whose transistors are subcircuits of a model library.
const LIBRARY: &str = "\
.subckt inv a y vdd vss w=300n k=1
XP y a vdd vdd pfet_lib w={2*w} l=150n m={3*k}
XN y a vss vss nfet_lib w=w l=150n m={k}
.ends
.subckt top in out vdd vss
X1 in mid vdd vss inv
X2 mid out vdd vss inv w=0.4u k=2
.ends";

fn library(names: &[&str]) -> CompareOptions {
    CompareOptions { device_subcircuits: names.iter().map(|name| (*name).to_owned()).collect(), ..CompareOptions::default() }
}

#[test]
fn library_transistors_are_compared_as_transistors() {
    let options = library(&["PFET_LIB", "nfet_lib"]);
    // The same circuit without a hierarchy, with other spellings and with exchanged ends.
    let flat = "\
.subckt top in out vdd vss
XPA vdd in n1 vdd pfet_lib w=600n l=0.15u m=3
XNA n1 in vss vss NFET_LIB w=300n l=150n
XPB out n1 vdd vdd Pfet_Lib w=800n l=150n m=6
XNB out n1 vss vss nfet_lib w=400n l=150n m=2
.ends";
    let result = with(LIBRARY, flat, &options).unwrap();
    assert!(result.matched(), "{:?}", result.verdict);
    assert_eq!(result.options, options);
    for (from, to) in
        [("m=6", "m=5"), ("w=400n", "w=401n"), ("vss vss NFET_LIB", "vss vdd NFET_LIB"), ("XPA vdd in n1", "XPA in vdd n1"), ("NFET_LIB", "pfet_lib")]
    {
        assert!(!with(LIBRARY, &flat.replace(from, to), &options).unwrap().matched(), "{from} {to}");
    }
    // An `m` on the instance is that of a transistor without one. With another on the transistor it has two readings.
    let on_instance = LIBRARY.replace("inv w=0.4u k=2", "inv w=0.4u m=2");
    let refusal = with(&on_instance, flat, &options).unwrap_err().to_string();
    assert!(refusal.contains("\"M.X1.XP\"") && refusal.contains("\"X2\" of \"inv\" has an m, so its m is 3 or 1"), "{refusal}");
    let plain = on_instance.replace(" m={3*k}", "").replace(" m={k}", "");
    assert!(with(&plain, &flat.replace(" m=3", "").replace("m=6", "m=2"), &options).unwrap().matched());
    // They merge as transistors do.
    let split = flat.replace("XNA", "XNC n1 in vss vss nfet_lib w=300n l=150n\nXNA");
    let joined = flat.replace("w=300n l=150n", "w=300n l=150n m=2");
    let reduction = Reduction { parallel_transistors: ParallelTransistors::AddMultipliers, ..Reduction::default() };
    assert!(!with(&split, &joined, &options).unwrap().matched());
    assert!(with(&split, &joined, &CompareOptions { reduction, ..options.clone() }).unwrap().matched());
    // Rules for an M hold for them.
    let parameters = vec![ParameterRule { element: 'M', parameter: "w".into(), check: Check::Ignored }];
    assert!(with(LIBRARY, &flat.replace("w=400n", "w=wrong"), &CompareOptions { parameters, ..options }).unwrap().matched());
}

/// Schematic tools write CDL with `M` lines for transistors that are subcircuits of the model library.
#[test]
fn an_m_line_can_call_a_library_transistor() {
    let options = library(&["PFET_LIB", "nfet_lib"]);
    let on_m = LIBRARY.replace("XP y", "MP y").replace("XN y", "MN y");
    for (layout, schematic, lines) in [(LIBRARY, LIBRARY, 0), (LIBRARY, &on_m, 2), (&on_m, LIBRARY, 2), (&on_m, &on_m, 4)] {
        let result = with(layout, schematic, &options).unwrap();
        assert!(result.matched(), "{:?}", result.verdict);
        // One line of a subcircuit that is placed twice is one line.
        assert_eq!(result.model_lines, lines);
    }
    // They differ as any two transistors do, in a size, a net or the model.
    for (from, to) in [("l=150n m={k}", "l=151n m={k}"), ("MN y a vss vss", "MN y a vss vdd"), ("MN y a vss vss nfet_lib", "MN y a vss vss pfet_lib")]
    {
        assert!(!with(LIBRARY, &on_m.replace(from, to), &options).unwrap().matched(), "{from}");
    }
    // Lines of a circuit that the top does not use, and of other models, are not counted.
    let unused = format!("{on_m}\n.subckt spare d g s b\nM1 d g s b nfet_lib w=1u\n.ends");
    assert_eq!(with(LIBRARY, &unused, &options).unwrap().model_lines, 2);
    let other = ".subckt top d g s b\nM1 d g s b nch w=1u\nX1 d g s b nfet_lib w=1u\n.ends";
    assert_eq!(with(other, other, &options).unwrap().model_lines, 0);
    // An X line needs no .model card, and one that the netlist has anyway does not make it ambiguous.
    let with_card = format!(".model nfet_lib nmos level=1\n{other}");
    assert!(with(&with_card, other, &options).unwrap().matched());
    // Without the option the name is a model like any other.
    let report = with(&on_m, &on_m, &CompareOptions::default()).unwrap();
    assert_eq!((report.matched(), report.model_lines), (true, 0));
}

#[test]
fn a_library_transistor_that_a_netlist_contradicts_is_refused() {
    let options = library(&["nfet_lib"]);
    let circuit = |cards: &str| format!(".subckt top d g s b\n{cards}\n.ends");
    let good = circuit("X1 d g s b nfet_lib w=1u");
    assert!(with(&good, &good, &options).unwrap().matched());
    let refused_with = |text: &str, reason: &str| {
        for (result, side) in [(with(text, &good, &options), "layout: "), (with(&good, text, &options), "schematic: ")] {
            let refusal = result.map(|report| report.verdict).expect_err(text).to_string();
            assert!(refusal.starts_with("lvs::compare ") && refusal.contains(&format!("{side}{reason}")), "{reason:?} is not in {refusal}");
        }
    };
    refused_with(
        &format!(".subckt NFET_LIB d g s b\nM1 d g s b nch\n.ends\n{good}"),
        "the netlist defines subcircuit \"NFET_LIB\", which the options list as one transistor of a model library",
    );
    // An M line of the same name is that transistor, unless the netlist says what else it is.
    let model = |place: &str| format!("{place}\nM1 d g s b Nfet_Lib w=1u\n.ends");
    let reason = "\"M1\" in \"top\" uses the model \"Nfet_Lib\", for which the netlist has a .model card, but the options list it as a subcircuit";
    refused_with(&model(".model nfet_lib nmos level=1\n.subckt top d g s b"), reason);
    refused_with(&model(".subckt top d g s b\n.model NFET_LIB nmos level=1"), reason);
    refused_with(&model(".subckt other a b\n.model nfet_lib nmos level=1\nR1 a b 1\n.ends\n.subckt top d g s b"), reason);
    refused_with(&circuit("X1 d g s nfet_lib w=1u"), "\"X1\" in \"top\" connects 3 nets to the transistor \"nfet_lib\", which has 4");
    refused_with(&circuit("X1 d g s b b nfet_lib w=1u"), "\"X1\" in \"top\" connects 5 nets to the transistor \"nfet_lib\", which has 4");
    // Without the option, or for any other name, nothing has changed.
    let refusal = with(&good, &good, &CompareOptions::default()).unwrap_err().to_string();
    assert!(refusal.contains("layout: instance \"X1\" in \"top\": subcircuit \"nfet_lib\" is not defined"), "{refusal}");
    let unknown = circuit("X1 d g s b nfet_lib w=1u\nX2 d g s b other_lib w=1u");
    refused_with(&unknown, "instance \"X2\" in \"top\": subcircuit \"other_lib\" is not defined");
}
