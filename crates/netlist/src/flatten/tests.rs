use std::collections::BTreeMap;
use std::time::Instant;

use proptest::prelude::*;

use super::*;
use crate::{Dialect, SubcircuitInstance, ignored_connection, parse, write};

fn netlist(text: &str) -> Netlist {
    parse(&format!("title\n{text}"), Dialect::Ngspice).unwrap()
}

fn flatten_within(netlist: &Netlist, top: &str, budget: usize) -> Result<Subcircuit> {
    super::flatten_within(netlist, top, GroundPorts::AreGround, budget)
}

#[track_caller]
fn refused(text: &str, reason: &str) {
    let refusal = flatten(&netlist(text), "top").expect_err(text).to_string();
    assert!(refusal.starts_with("netlist::flatten ") && refusal.contains(reason), "{text:?} gave {refusal}");
}

/// The cards of a flattened circuit, as `write` gives them.
fn cards(circuit: Subcircuit) -> Vec<String> {
    let text = write(&Netlist { subcircuits: vec![circuit], ..Netlist::default() }, Dialect::Ngspice).unwrap();
    text.lines().filter(|line| !line.is_empty() && !line.starts_with(".end")).map(str::to_owned).collect()
}

#[test]
fn names_are_hierarchical_and_ports_take_the_outer_net() -> Result<()> {
    let text = "\
.subckt inv a y vdd
MN y a 0 0 nch w=1u
MP y a vdd vdd pch
.ends
.subckt buf in out VDD
X1 in mid vdd inv
X2 mid out vdd INV
C1 mid 0 1f
.ends
.subckt top a z vdd l=1u
Xb a n vdd buf
R1 N z {l * 2}
Xc n z Vdd buf
.ends
R9 a b 1";
    let flat = flatten(&netlist(text), "TOP")?;
    assert_eq!(
        cards(flat),
        [
            ".subckt top a z vdd",
            "R1 N z 0.000002",
            "C.Xb.C1 Xb.mid 0 1f",
            "M.Xb.X1.MN Xb.mid a 0 0 nch w=1u",
            "M.Xb.X1.MP Xb.mid a vdd vdd pch",
            "M.Xb.X2.MN N Xb.mid 0 0 nch w=1u",
            "M.Xb.X2.MP N Xb.mid vdd vdd pch",
            "C.Xc.C1 Xc.mid 0 1f",
            "M.Xc.X1.MN Xc.mid N 0 0 nch w=1u",
            "M.Xc.X1.MP Xc.mid N vdd vdd pch",
            "M.Xc.X2.MN z Xc.mid 0 0 nch w=1u",
            "M.Xc.X2.MP z Xc.mid vdd vdd pch",
        ]
    );
    Ok(())
}

/// The spelling is that of the port, or else of the first use, with devices before instances.
#[test]
fn a_net_has_one_spelling() -> Result<()> {
    let flat = flatten(&netlist(".subckt top A\nR1 a N 1\nR2 n A 1\nX1 n s\n.ends\n.subckt s p\nR1 P a 1\n.ends"), "top")?;
    assert_eq!(cards(flat), [".subckt top A", "R1 A N 1", "R2 N A 1", "R.X1.R1 N X1.a 1"]);
    Ok(())
}

/// Joining two ports outside joins them inside, and an unconnected name stays separate.
#[test]
fn one_net_on_two_ports_is_one_net() -> Result<()> {
    let flat = flatten(&netlist(".subckt s p q\nR1 p q 1\nR2 p r 1\n.ends\n.subckt top\nX1 n n s\nX2 0 r s\n.ends"), "top")?;
    assert_eq!(cards(flat), [".subckt top", "R.X1.R1 n n 1", "R.X1.R2 n X1.r 1", "R.X2.R1 0 r 1", "R.X2.R2 0 X2.r 1"]);
    Ok(())
}

#[test]
fn hierarchies_that_do_not_resolve_are_refused() {
    let leaf = ".subckt s p\nR1 p 0 1\n.ends\n";
    assert!(flatten(&Netlist::default(), "top").is_err_and(|refusal| refusal.to_string().contains("\"top\" is not defined")));
    refused(".subckt top\nX1 a b\n.ends", "instance \"X1\" in \"top\": subcircuit \"b\" is not defined");
    refused(".include b.sp\n.subckt top\nX1 a b\n.ends", "the files the netlist includes are not read");
    refused(&format!("{leaf}.subckt top\nX1 a b s\n.ends"), "\"X1\" in \"top\" has 2 connections, but \"s\" has 1 ports");
    refused(&format!("{leaf}.subckt top\nX1 s\n.ends"), "has 0 connections");
    refused(".subckt top\nX1 TOP\n.ends", "\"top\" contains itself");
    refused(".subckt top\nX1 a\n.ends\n.subckt a\nX1 b\nX2 b\n.ends\n.subckt b\nX1 a\n.ends", "\"a\" contains itself");
}

/// Only what is under the top has to resolve, and using a subcircuit twice is not recursion.
#[test]
fn unused_definitions_do_not_matter() -> Result<()> {
    let text = ".subckt top\nX1 a\nX2 b\nX3 a\n.ends\n.subckt a\nX1 b\n.ends\n.subckt b\nR1 0 n 1\n.ends\n.subckt bad\nX1 bad\nX2 missing\n.ends";
    let names: Vec<_> = flatten(&netlist(text), "top")?.devices.into_iter().map(|device| device.name).collect();
    assert_eq!(names, ["R.X1.X1.R1", "R.X2.R1", "R.X3.X1.R1"]);
    Ok(())
}

/// Widths by hand, for lmin = 0.13u, wu = 0.5u and a ratio of 2.5 between the two transistors:
/// the stages have wn = 1, 3 and 3 times the wn of the chain, which is 2 wu in `Xb`.
#[test]
fn a_parameterised_inverter_chain_has_the_widths_of_each_instance() -> Result<()> {
    let text = "\
.param wu=0.5u ratio=2.5
.param lmin = 0.13u
.subckt inv a y vdd wn=wu wp={ratio * wn} l={lmin} k=1
MN y a 0 0 nch w={wn} l=l ad='wn * 0.3u' m={k}
MP y a vdd vdd pch w={wp} l={l} m={2*k}
.ends
.subckt chain in out vdd wn=1u k=1
X1 in n1 vdd inv wn={wn} k={k}
X2 n1 n2 vdd inv wn={taper*wn} k={4*k}
X3 n2 out vdd inv wn='taper * wn' wp={first} k='taper * k'
.param taper=3 first={wn}
.ends
.subckt top in out vdd
Xa in mid vdd chain
Xb mid out vdd chain wn={2*wu/1.6} k=2
Xc in out vdd inv l=1.50u
.ends";
    let flat = flatten(&netlist(text), "top")?;
    assert_eq!(
        cards(flat),
        [
            ".subckt top in out vdd",
            // wn = 1u
            "M.Xa.X1.MN Xa.n1 in 0 0 nch w=0.000001 l=0.00000013 ad=0.0000000000003 m=1",
            "M.Xa.X1.MP Xa.n1 in vdd vdd pch w=0.0000025 l=0.00000013 m=2",
            "M.Xa.X2.MN Xa.n2 Xa.n1 0 0 nch w=0.000003 l=0.00000013 ad=0.0000000000009 m=4",
            "M.Xa.X2.MP Xa.n2 Xa.n1 vdd vdd pch w=0.0000075 l=0.00000013 m=8",
            "M.Xa.X3.MN mid Xa.n2 0 0 nch w=0.000003 l=0.00000013 ad=0.0000000000009 m=3",
            "M.Xa.X3.MP mid Xa.n2 vdd vdd pch w=0.000001 l=0.00000013 m=6",
            // wn = 0.625u, and two of everything.
            "M.Xb.X1.MN Xb.n1 mid 0 0 nch w=0.000000625 l=0.00000013 ad=0.0000000000001875 m=2",
            "M.Xb.X1.MP Xb.n1 mid vdd vdd pch w=0.0000015625 l=0.00000013 m=4",
            "M.Xb.X2.MN Xb.n2 Xb.n1 0 0 nch w=0.000001875 l=0.00000013 ad=0.0000000000005625 m=8",
            "M.Xb.X2.MP Xb.n2 Xb.n1 vdd vdd pch w=0.0000046875 l=0.00000013 m=16",
            "M.Xb.X3.MN out Xb.n2 0 0 nch w=0.000001875 l=0.00000013 ad=0.0000000000005625 m=6",
            "M.Xb.X3.MP out Xb.n2 vdd vdd pch w=0.000000625 l=0.00000013 m=12",
            // wn = wu, with another length.
            "M.Xc.MN out in 0 0 nch w=0.0000005 l=0.0000015 ad=0.00000000000015 m=1",
            "M.Xc.MP out in vdd vdd pch w=0.00000125 l=0.0000015 m=2",
        ]
    );
    Ok(())
}

/// A name means what it means where it is written, whatever the circuits above and below call theirs.
#[test]
fn each_circuit_has_its_own_parameters() -> Result<()> {
    let text = "\
.param w=5 x=7 z=7
.subckt low p w={2} v={w+x}
C1 p 0 {w}
C2 p 0 {v}
.param x={10*w}
.ends
.subckt top p w=1
X1 p low w={w} v={z}
X2 p low w={w+3}
X3 p low
C1 p 0 {w}
C2 p 0 {x}
.ends
C1 a b {w}";
    let expected = [
        ".subckt top p",
        "C1 p 0 1",
        "C2 p 0 7",
        "C.X1.C1 p 0 1",
        "C.X1.C2 p 0 7",
        "C.X2.C1 p 0 4",
        "C.X2.C2 p 0 44",
        "C.X3.C1 p 0 2",
        "C.X3.C2 p 0 22",
    ];
    assert_eq!(cards(flatten(&netlist(text), "top")?), expected);
    Ok(())
}

/// k copies in parallel have k times the multiplier of every device in them, whatever the element.
#[test]
fn a_multiplier_reaches_every_device_below() -> Result<()> {
    let text = "\
.subckt low p n=2
M1 p p p p nch
Q1 p p p npn M={n/2}
D1 p 0 dio 1.5
R1 p 0 1k
C1 p 0 1p m=1
L1 p 0 1n
I1 p 0 1m
V1 p 0 1
.ends
.subckt mid p
X1 p low
.ends
.subckt top p k=2
X1 p mid m={k*2.5}
X2 p low m=3
.ends";
    let expected = [
        ".subckt top p",
        "M.X1.X1.M1 p p p p nch m=5",
        "Q.X1.X1.Q1 p p p npn M=5",
        "D.X1.X1.D1 p 0 dio 1.5 m=5",
        "R.X1.X1.R1 p 0 1k m=5",
        "C.X1.X1.C1 p 0 1p m=5",
        "L.X1.X1.L1 p 0 1n m=5",
        "I.X1.X1.I1 p 0 DC 1m m=5",
        "V.X1.X1.V1 p 0 DC 1",
        "M.X2.M1 p p p p nch m=3",
        "Q.X2.Q1 p p p npn M=3",
        "D.X2.D1 p 0 dio 1.5 m=3",
        "R.X2.R1 p 0 1k m=3",
        "C.X2.C1 p 0 1p m=3",
        "L.X2.L1 p 0 1n m=3",
        "I.X2.I1 p 0 DC 1m m=3",
        "V.X2.V1 p 0 DC 1",
    ];
    assert_eq!(cards(flatten(&netlist(text), "top")?), expected);

    for m in ["0", "-1", "1.5", "{1/2}", "1e-40"] {
        refused(&format!(".subckt s p\nR1 p 0 1\n.ends\n.subckt top\nX1 a s m={m}\n.ends"), "\"m\" of \"X1\" in subcircuit \"top\"");
    }
    refused(".subckt s p\nR1 p 0 1\n.ends\n.subckt top\nX1 a s m=x\n.ends", "\"x\" at character 1 is not defined");
    // 10^40 copies.
    let mut text = String::from(".subckt s0 p\nR1 p 0 1\n.ends\n");
    (0..40).for_each(|at| text += &format!(".subckt s{} p\nX1 p s{at} m=10\n.ends\n", at + 1));
    refused(&(text + ".subckt top\nX1 a s40\n.ends"), "2^127");

    let mut other = netlist(".subckt s p\nR1 p 0 1\n.ends\n.subckt top\nX1 a s m=2\n.ends");
    other.subcircuits[0].devices[0].element = 'Z';
    assert!(flatten(&other, "top").is_err_and(|refusal| refusal.to_string().contains("an element letter without a multiplier")));
    Ok(())
}

/// A word goes to the devices that ask for it, and never where a number belongs.
#[test]
fn words_are_handed_on() -> Result<()> {
    let text = |device: &str| {
        format!(
            ".subckt low p kind=nch q=1.6e-49\n{device}\n.ends\n.subckt top flavour=slow.1\nX1 a low kind=flavour\nX2 b low kind=lvt\nX3 c low\n.ends"
        )
    };
    let flat = flatten(&netlist(&text("R1 p 0 1 type=kind note={kind} plain=other charge=q")), "top")?;
    let expected = [
        ".subckt top",
        "R.X1.R1 a 0 1 type=slow.1 note=slow.1 plain=other charge=1.6e-49",
        "R.X2.R1 b 0 1 type=lvt note=lvt plain=other charge=1.6e-49",
        "R.X3.R1 c 0 1 type=nch note=nch plain=other charge=1.6e-49",
    ];
    assert_eq!(cards(flat), expected);
    refused(
        &text("M1 p p p p n w=kind"),
        "instance \"X1\": \"w\" of \"M1\" in subcircuit \"low\": \"kind\": a parameter in it is the word \"slow.1\"",
    );
    refused(&text("R1 p 0 {2*kind}"), "is the word \"slow.1\", not a number");
    refused(&text("R1 p 0 {2*q}"), "\"1.6e-49\" is out of range");
    refused(&text("R1 p 0 kind"), "could also be a value");
    Ok(())
}

/// A word given to a parameter that is a number by default is most likely a misspelt name, however the
/// default says that it is a number.
#[test]
fn a_misspelt_name_on_an_instance_is_refused() -> Result<()> {
    let text = |defaults: &str| format!(".param wu=1u\n.subckt s p {defaults}\nR1 p 0 1 note={{wn}}\n.ends\n.subckt top\nX1 a s wn=wnn\n.ends");
    for defaults in ["wn=1u", "wn={2*wu}", "wn=wu", "wn={wu}", "wn=w w=1u", "wn=w w={l} l=wu", "wn=+w w=nch", "wn=l\n.param l=1u", "wn=1e-40"] {
        refused(
            &text(defaults),
            "\"wn\" of \"X1\" in subcircuit \"top\": \"wnn\": \"wnn\" is not a number, and the default in subcircuit \"s\" is one",
        );
    }
    refused(&text("wn={int(wu)}"), "\"wnn\" is not a number, and the default in subcircuit \"s\" cannot be read to see whether it is one");
    for defaults in ["wn=nch", "wn=w w=nch", "wn={w} w=l l=nch"] {
        assert_eq!(cards(flatten(&netlist(&text(defaults)), "top")?)[1], "R.X1.R1 a 0 1 note=wnn");
    }
    Ok(())
}

/// Nothing decides the value of a sign before a word, though leaving the sign out would look right.
#[test]
fn a_word_with_a_sign_is_refused() {
    for value in ["{+kind}", "+kind", "{--kind}", "-kind", "'+(kind)'"] {
        let text = format!(".subckt s p kind=nch\nR1 p 0 1 note={value}\n.ends\n.subckt top\nX1 a s\n.ends");
        refused(&text, "a parameter in it is the word \"nch\", not a number");
    }
}

/// What ngspice 42 gives each of these was measured. `None` is for those where it agrees with the product of all
/// multipliers. For the others there are the two values.
#[test]
fn a_multiplier_that_another_one_would_replace_is_refused() {
    let cell = |device: &str| format!(".subckt c p k=1\n{device}\n.ends\n");
    let [plain, two, one, count] = ["R1 p 0 1", "R1 p 0 1 m=2", "R1 p 0 1 m=1", "R1 p 0 1 m={2*k}"].map(cell);
    let around = |instance: &str| format!(".subckt o p\n{instance}\n.ends\n");
    let top = |cards: &str| format!(".subckt top p\n{cards}\n.ends\n");
    let own = |card: &str| format!(".subckt c p{card}\nX3 p d\n.ends\n.subckt d p\nR1 p 0 1\n.ends\n");
    let cases = [
        (format!("{plain}{}", top("X1 p c m=3")), None),
        (format!("{one}{}", top("X1 p c m=3")), None),
        (format!("{two}{}", top("X1 p c")), None),
        (format!("{two}{}", top("X1 p c m=3")), Some(("6", "3"))),
        // An `m` of 1 replaces the other one too, and so does the one of another instance.
        (format!("{two}{}", top("X1 p c m=1")), Some(("2", "1"))),
        (format!("{two}{}", top("X1 p c M={3-2}")), Some(("2", "1"))),
        (format!("{two}{}{}", around("X2 p c m=1"), top("X1 p c\nX2 p o")), Some(("2", "1"))),
        (format!("{two}{}X9 p c m=5\n", top("X1 p c")), Some(("2", "1"))),
        (format!("{two}{}{}X9 p o\n", around("X2 p c m=5"), top("X1 p c")), Some(("2", "1"))),
        // An instance that nothing places does not count.
        (format!("{two}{}{}", around("X2 p c m=5"), top("X1 p c")), None),
        (format!("{plain}{}", top("X1 p c\nX2 p c m=5")), None),
        // Outer multipliers replace inner ones.
        (format!("{plain}{}{}", around("X2 p c"), top("X1 p o m=3\nX3 p c m=1")), None),
        (format!("{plain}{}{}", around("X2 p c m=2"), top("X1 p o m=3")), Some(("6", "3"))),
        (format!("{plain}{}{}", around("X2 p c m=2"), top("X1 p o m=1")), Some(("2", "1"))),
        (format!("{plain}{}{}", around("X2 p c m=1"), top("X1 p o m=3")), None),
        (format!("{plain}{}{}", around("X2 p c m=2"), top("X1 p o\nX2 p o m=2")), Some(("2", "1"))),
        // Copies that are passed as a parameter mean the same everywhere.
        (format!("{count}{}", top("X1 p c k=3")), None),
        // The multiplier becomes the value of a parameter `m`, and nothing below that is multiplied.
        (own(" m=1") + &top("X1 p c"), None),
        (own(" m=2") + &around("X2 p c") + &top("X1 p o m=3"), Some(("2", "3"))),
        (own("\n.param m=2") + &around("X2 p c") + &top("X1 p o m=3"), Some(("2", "3"))),
        (own(" m=3") + &around("X2 p c") + &top("X1 p o m=3"), Some(("3", "1"))),
        (own(" m=2").replace("p d", "p d m=2") + &around("X2 p c") + &top("X1 p o\nX2 p c"), None),
        (own(" m=2").replace("p d", "p d m={m}") + &top("X1 p c") + "X9 p c m=5\n", None),
    ];
    for (text, values) in cases {
        let flat = flatten(&netlist(&text), "top").map(drop).map_err(|refusal| refusal.to_string());
        match values {
            None => assert_eq!(flat, Ok(()), "{text}"),
            Some((here, there)) if text.contains(" m=2\nX3") || text.contains(".param m=2") => {
                let reason = format!("subcircuit \"c\" has a parameter \"m\", and ngspice 42 sets it to {there}");
                assert!(flat.is_err_and(|refusal| refusal.contains("instance \"X1.X2\"") && refusal.contains(&reason)), "{text}{here}");
            }
            Some((here, there)) => {
                // A 1 is from another instance if that of the device has no `m`.
                let is_elsewhere = there == "1" && !["X1 p c m", "X1 p c M", "X1 p o m"].iter().any(|given| text.contains(given));
                let refusal = flat.expect_err(&text);
                assert!(
                    refusal.contains(".R1\": multipliers multiply here, and in ngspice 42 the m of an instance replaces every m below it"),
                    "{text}"
                );
                assert_eq!(refusal.contains("below it, also the m=1 that an instance of "), is_elsewhere, "{text}{refusal}");
                assert!(refusal.contains(&format!(", so its m is {here} or {there}; give the instances a parameter")), "{text}");
            }
        }
    }
    // The advice names the device, the instance it is in, and what to write.
    refused(&format!("{two}{}", top("X1 p c m=3")), "instance \"X1\": \"R.X1.R1\": multipliers");
    refused(&format!("{two}{}", top("X1 p c m=3")), "a parameter in place of m, such as k with k=1 on the .subckt card, and the device m={2*k}");
    refused(&format!("{plain}{}{}", around("X2 p c m=2"), top("X1 p o m=3")), "and the device m={k}");
    // A voltage source has no multiplier, so nothing can replace it.
    let source = format!("{}{}{}", cell("V1 p 0 1"), around("X2 p c m=2"), top("X1 p o m=3"));
    assert!(flatten(&netlist(&source), "top").is_ok());
}

/// The advice is for every instance of the subcircuit, so it has the text of the multiplier and not its value in one of
/// them. Whoever follows it gets the product that the refusal names.
#[test]
fn the_advice_on_a_multiplier_is_right_for_every_instance() -> Result<()> {
    for (own, advised, expected) in [
        ("", "{k}", ["3", "3", "42"]),
        (" m=1", "{k}", ["3", "3", "42"]),
        (" m=2", "{2*k}", ["6", "6", "84"]),
        (" m=0.5", "{0.5*k}", ["1.5", "1.5", "21"]),
        (" m={j}", "{j*k}", ["6", "15", "42"]),
        (" m=j", "{j*k}", ["6", "15", "42"]),
        (" m='j + 1'", "{(j + 1)*k}", ["9", "18", "84"]),
        (" m={{j}+(1)}", "{({{j}+(1)})*k}", ["9", "18", "84"]),
    ] {
        // `X3` has a multiplier inside another one.
        let text = |default: &str, own: &str, [copies, inner, outer]: [&str; 3]| {
            let c = format!(".subckt c p j=1{default}\nR1 p 0 1{own}\n.ends\n");
            let mid = format!(".subckt mid p{default}\nX3 p c {inner}\n.ends\n");
            c + &mid + &format!(".subckt top p\nX1 p c j=2 {copies}\nX2 p c j=5 {copies}\nX9 p mid {outer}\n.ends")
        };
        let given = text("", own, ["m=3", "m=7", "m=6"]);
        refused(&given, &format!("such as k with k=1 on the .subckt card, and the device m={advised}"));
        let flat = flatten(&netlist(&text(" k=1", &format!(" m={advised}"), ["k=3", "k={7*k}", "k=6"])), "top")?;
        assert_eq!(flat.devices.iter().map(|device| device.parameters[0].1.as_str()).collect::<Vec<_>>(), expected, "{own}");
    }
    let long = format!(".subckt c p j=2\nR1 p 0 1 m={{j{}}}\n.ends\n.subckt top p\nX1 p c m=3\n.ends", "+0".repeat(100));
    refused(&long, "such as k with k=1 on the .subckt card, and multiply the m of the device by it");
    assert_eq!(times_k("{j}+{j}").as_deref(), Some("{({j}+{j})*k}"));
    // Two instances above the device have an `m`.
    let nested = ".subckt c p\nR1 p 0 1\n.ends\n.subckt mid p\nX2 p c m=2\n.ends\n.subckt top p\nX1 p mid m=3\n.ends";
    refused(nested, "and the device m={k}; an instance with m=2 inside another one gets k={2*k}");
    let single = nested.replace(" m=2", "").replace("R1 p 0 1", "R1 p 0 1 m=2");
    let refusal = flatten(&netlist(&single), "top").expect_err("two multipliers").to_string();
    assert!(refusal.contains("and the device m={2*k}") && !refusal.contains("inside another one"), "{refusal}");
    Ok(())
}

/// If no instance above a device has an `m`, the refusal says which one elsewhere is the reason.
#[test]
fn a_multiplier_from_elsewhere_is_named() {
    let c = ".subckt c p k=1\nR1 p 0 1 m=2\n.ends\n.subckt mid p\nX2 p c\n.ends\n.subckt top p\nX1 p c\n.ends\n";
    let other = ".subckt other p\nX2 p c\n.ends\nX7 p c\nX8 p other m=6\nX9 p mid m=5";
    for (cards, by) in [("X9 p c m=5", r#""X9" of "c""#), ("X8 p mid m=1", r#""X8" of "mid""#), (other, r#""X9" of "mid""#)] {
        let reason = format!("replaces every m below it, also the m=1 that an instance of \"c\" has because {by} has an m, so its m is 2 or 1; give");
        // Which of several it is does not depend on the order of a hash table.
        (0..20).for_each(|_| refused(&format!("{c}{cards}"), &reason));
    }
    // By the order of the cards, ngspice 42 gives `X2` the m=1 of `X1` or leaves it its own. The device has 1 or 2.
    let half = ".subckt c p k=1\nR1 p 0 1 m=0.5\n.ends\n.subckt o p k=1\nX2 p c m=2\n.ends\n.subckt far p\nX7 p o\n.ends\n.subckt top p\nX1 p o\n.ends\nX9 q far m=5";
    refused(half, "\"R.X1.X2.R1\": multipliers multiply here, and in ngspice 42 the m of an instance replaces every m below it, so its m is 1 or 2;");
    let parameter = ".subckt d p m=2\nR1 p 0 {m}\n.ends\n.subckt c p\nX3 p d\n.ends\n.subckt top p\nX1 p c\n.ends\nX9 p c m=5";
    refused(parameter, "ngspice 42 sets it to 1, the m=1 that an instance of \"c\" has because \"X9\" of \"c\" has an m; rename the parameter");
    let name = ".subckt s p n=1\nR1 p 0 {n}\n.ends\n.subckt top p m=2\nX1 p s n={m}\n.ends\nX9 p s m=5";
    refused(
        name,
        "subcircuit \"s\" has \"m\" too, where m is 1 because \"X9\" of \"s\" has an m, and ngspice 42 may take that, so the value is 2 or 1;",
    );
}

/// ngspice 42 gives an `m` to the subcircuits of the instances it reads after the one that has it. Those it has read
/// before get none, and then each device in them keeps its own. A netlist does not have the order, so both count.
#[test]
fn an_instance_without_a_multiplier_can_hide_the_one_above_it() {
    let inner = |parameters: &str, device: &str| format!(".subckt c p{parameters}\n{device}\n.ends\n");
    let mid = |given: &str| format!(".subckt mid p\nX2 p c{given}\n.ends\n");
    let top = |cards: &str| format!(".subckt top p\n{cards}\n.ends\n");
    let outer = top("X1 p mid m=4");
    let hidden = "\"R.X1.X2.R1\": an instance without an m is inside one with an m, and by the order of the cards ngspice 42 can ignore that m \
        here, so its m is 4 or 1; write m=1 on each instance that is inside one with an m";
    refused(&(inner(" k=1", "R1 p 0 1") + &mid("") + &outer), &format!("instance \"X1.X2\": {hidden}"));
    refused(&(inner(" k=1", "R1 p 0 {k} m={k}") + &mid(" k=1") + &outer), hidden);
    refused(&(inner("\n.param k=1", "R1 p 0 1") + &mid("") + &outer), hidden);
    let deeper = inner(" k=1", "X3 p d m=1") + ".subckt d p k=1\nX4 p e\n.ends\n.subckt e p k=1\nR1 p 0 1\n.ends\n";
    refused(&(deeper.clone() + &mid(" m=1") + &outer), "instance \"X1.X2.X3.X4\": \"R.X1.X2.X3.X4.R1\": an instance without an m");
    // Below the instance that hides one, another `m` can take over. The advice is still right.
    let both = deeper.replace("X4 p e", "X4 p e m=1");
    refused(&(both.clone() + &mid("") + &outer), "instance \"X1.X2.X3.X4\": \"R.X1.X2.X3.X4.R1\": an instance without an m");
    for accepted in [
        // The advice.
        inner(" k=1", "R1 p 0 1") + &mid(" m=1") + &outer,
        both + &mid(" m=1") + &outer,
        // Any other instance with an `m` does the same.
        inner(" k=1", "R1 p 0 1") + &mid("") + &top("X1 p mid m=4\nX9 p c m=1"),
        // ngspice 42 stops with an error if it would ignore the `m` of a subcircuit without parameters.
        inner("", "R1 p 0 1") + &mid("") + &outer,
        // Nothing to ignore.
        inner(" k=1", "R1 p 0 1 m=2") + &mid("") + &top("X1 p mid"),
        inner(" k=1", "V1 p 0 1") + &mid("") + &outer,
    ] {
        assert!(flatten(&netlist(&accepted), "top").is_ok(), "{accepted}");
    }

    // An `m` that comes from the instance around another one replaces those of the device too.
    let elsewhere = |parameters: &str| inner(parameters, "R1 p 0 1 m=2") + &mid("") + &top("X1 p c") + "X9 p mid m=5\n";
    for parameters in [" k=1", ""] {
        refused(&elsewhere(parameters), "\"R.X1.R1\": multipliers multiply here");
        refused(&elsewhere(parameters), "because \"X9\" of \"mid\" has an m, so its m is 2 or 1;");
    }
    // It gets through several levels, but not to a parameter `m`.
    let far = "X9 p far m=5\n.subckt far p\nX1 p mid\n.ends\n";
    refused(&(inner(" k=1", "R1 p 0 1 m=2") + &mid("") + &top("X1 p c") + far), "\"R.X1.R1\": multipliers multiply here");
    assert!(flatten(&netlist(&(inner(" m=2", "R1 p 0 {m}") + &mid("") + &top("X1 p c") + far)), "top").is_ok());
    let named = inner(" k=1", "R1 p 0 {k}") + &mid("") + ".subckt top p m=2\nX1 p c k={m}\n.ends\n";
    assert!(flatten(&netlist(&named), "top").is_ok());
    refused(
        &(named + "X9 p mid m=5\n"),
        "has \"m\" too, where m is 1 because \"X9\" of \"mid\" has an m, and ngspice 42 may take that, so the value is 2 or 1;",
    );
}

/// The circuit `inv` has the parameters `wn`, `wp` and `kind`, and `.param` definitions of `low` and `own`. The
/// instance is in a circuit with other values for the same names.
#[test]
fn a_name_that_the_subcircuit_has_too_is_refused_where_it_matters() -> Result<()> {
    let flat = |values: &str| {
        let text = format!(
            "\
.param vdd=5
.subckt inv p wn=1 wp=1 kind=slow
.param low=3 own={{2*wn}} vdd=2
R1 p 0 {{wn}}
R2 p 0 {{wp}}
.ends
.subckt top p wn=5 low=4 own=10 b=1
X1 p inv {values}
.ends"
        );
        flatten(&netlist(&text), "top").map(|flat| [0, 1].map(|at| flat.devices[at].value.clone().unwrap()))
    };
    for (values, expected) in [
        // The names that the instance sets are its own.
        ("wn={wn}", ["5", "1"]),
        ("wn=wn", ["5", "1"]),
        ("wn={2*wn}", ["10", "1"]),
        ("wn={wn} wp={wn}", ["5", "5"]),
        ("wp='2*wn' wn=5", ["5", "10"]),
        // Only this circuit has `b`.
        ("wp={b+1}", ["1", "2"]),
        // Both mean the same, or it does not matter.
        ("wp={wn-wn}", ["1", "0"]),
        ("wp={0*low+7}", ["1", "7"]),
        ("wn=5 wp={own}", ["5", "10"]),
    ] {
        assert_eq!(flat(values)?, expected, "{values}");
    }
    for (values, name, here, there) in [
        ("wp={2*wn}", "wn", "10", "2"),
        ("wp=wn", "wn", "5", "1"),
        ("WP='2*WN'", "wn", "10", "2"),
        ("wn={2*wn} wp={2*wn}", "wn", "10", "20"),
        ("wp={wn} wn={2*wn}", "wn", "5", "10"),
        ("wp={low*2}", "low", "8", "6"),
        ("wp={own}", "own", "10", "2"),
        ("wp={vdd}", "vdd", "5", "2"),
        ("wp={1/(wn-1)}", "wn", "0.25", "none"),
        ("wp={1/(wn+2)}", "wn", "1/7", "1/3"),
        ("kind=wp", "wp", "\"wp\"", "1"),
    ] {
        let refusal = flat(values).expect_err(values).to_string();
        let start = format!("netlist::flatten does not support this: \"{}\" of \"X1\" in subcircuit \"top\": ", values_field(values, name));
        let reason = format!("subcircuit \"inv\" has \"{name}\" too and ngspice 42 may take that, so the value is {here} or {there}; ");
        assert!(refusal.starts_with(&start) && refusal.contains(&reason), "{values}: {refusal}");
    }
    let advice = "use a name that the subcircuit does not have, such as wn_outer after .param wn_outer={wn}";
    assert!(flat("wp={2*wn}").is_err_and(|refusal| refusal.to_string().ends_with(advice)));
    assert!(flat("kind=wp").is_err_and(|refusal| refusal.to_string().ends_with("rename the parameter of the subcircuit")));
    Ok(())
}

/// The name of the first value that uses `name`, other than its own.
fn values_field<'v>(values: &'v str, name: &str) -> &'v str {
    let uses = |(field, text): &(&str, &str)| !field.eq_ignore_ascii_case(name) && text.to_ascii_lowercase().contains(name);
    values.split(' ').filter_map(|value| value.split_once('=')).find(uses).unwrap().0
}

/// Two names can each make no difference and do so together, and either of them can be the one that matters.
#[test]
fn every_choice_of_circuit_for_each_name_counts() {
    let text = |value: &str| format!(".subckt s p x=0 a=1 b=1\nR1 p 0 {{x}}\n.ends\n.subckt top p a=0 b=0\nX1 p s x={{{value}}}\n.ends");
    refused(&text("a*b"), "subcircuit \"s\" has \"a\" and \"b\" too and ngspice 42 may take that, so the value is 0 or 1;");
    refused(&text("a+2*b"), "has \"a\" too and ngspice 42 may take that, so the value is 0 or 1;");
    refused(&text("a*b+2*b"), "has \"b\" too and ngspice 42 may take that, so the value is 0 or 2;");
    assert!(flatten(&netlist(&text("(a-a)*b")), "top").is_ok());
    // The reason with the fewest names is given, though `a` and `b` together make a difference too.
    let third = text("a*b+2*c").replace(" b=1", " b=1 c=1").replace(" b=0", " b=0 c=0");
    refused(&third, "has \"c\" too and ngspice 42 may take that, so the value is 0 or 2;");
    // The case of a word makes no difference.
    let word = ".subckt s p kind=slow typ=slow\n.ends\n.subckt top p\nX1 p s kind=typ typ=TYP\n.ends";
    assert!(flatten(&netlist(word), "top").is_ok());
    refused(&word.replace("TYP", "fast"), "has \"typ\" too and ngspice 42 may take that, so the value is \"typ\" or \"fast\";");

    // Eight names give 255 other readings. More are not compared.
    let names = |count: usize, value: usize| (0..count).map(|at| format!(" n{at}={value}")).collect::<String>();
    let product = |count: usize| (0..count).map(|at| format!("n{at}*")).collect::<String>() + "0";
    let many = |count| format!(".subckt s p x=0{}\n.ends\n.subckt top p{}\nX1 p s x={{{}}}\n.ends", names(count, 1), names(count, 2), product(count));
    assert!(flatten(&netlist(&many(8)), "top").is_ok());
    refused(&many(9), "and \"n7\" too and ngspice 42 may take that, and more than 8 such names are too many to compare");
}

/// In ngspice 42 a subcircuit has an `m` if some instance of it does, and it is 1 for the instances that have none.
#[test]
fn the_multiplier_of_an_instance_is_a_name_there_too() -> Result<()> {
    let text = |cards: &str| format!(".subckt s p n=1\nR1 p 0 {{n}}\n.ends\n.subckt top p m=2\n{cards}\n.ends");
    let value = |cards: &str| Ok::<_, Refusal>(flatten(&netlist(&text(cards)), "top")?.devices[0].value.clone().unwrap());
    assert_eq!(value("X1 p s n={m}")?, "2");
    assert_eq!(value("X1 p s n={m} m={m}")?, "2");
    assert_eq!(value("X1 p s n={m} m={2*m-2}")?, "2");
    let taken = "and ngspice 42 may take that, so the value is 2 or";
    let advice = "use a name that the subcircuit does not have, such as m_outer";
    refused(&text("X1 p s n={m} m=3"), &format!("has \"m\" too, as the multiplier of its instance, {taken} 3; {advice}"));
    refused(&text("X1 p s n={m}\nX2 p s m=5"), &format!("has \"m\" too, where m is 1 because \"X2\" of \"s\" has an m, {taken} 1; {advice}"));
    Ok(())
}

/// ngspice 42 looks a word on an instance up in all the circuits above it.
#[test]
fn a_word_on_an_instance_may_not_be_a_parameter_further_out() {
    let text = |word: &str| {
        let inner = format!(".subckt mid p\nX2 p low kind={word}\n.ends\n.subckt low p kind=slow\n.model r r ({word}=1 kind=kind)\n.ends");
        format!("{inner}\n.subckt top p fast=3\nX1 p mid\n.ends")
    };
    refused(&text("fast"), "\"kind\" of \"X2\" in subcircuit \"mid\": \"fast\": a circuit that contains this one has a parameter of that name");
    refused(&text("m"), "\"kind\" of \"X2\" in subcircuit \"mid\": \"m\": some simulators give it the multiplier of the instance");
    assert!(flatten(&netlist(&text("typical")), "top").is_ok());
}

/// A plain number keeps its meaning on a device and on a model. In a parameter it has two.
#[test]
fn mil_is_refused_in_parameters_and_expressions() -> Result<()> {
    let text = |default: &str, given: &str, cards: &str| {
        format!(".subckt s p w={default}\n.param l={default}\n{cards}\n.ends\n.subckt top p\nX1 p s w={given}\n.ends")
    };
    let devices = "M1 p p p p nch w=5mil\nR1 p 0 5MIL\nV1 p 0 PULSE(0 5mil)\n.model nch nmos tox=5mil";
    assert_eq!(cards(flatten(&netlist(&text("5mil", "1", devices)), "top")?).len(), 5);
    let both = "MIL is 25.4e-6 to some simulators, and a thousandth to ngspice 42 in a parameter or an expression, so the value is 0.000127 or 0.005; \
        write the number without MIL";
    refused(&text("1", "5mil", ""), &format!("\"w\" of \"X1\" in subcircuit \"top\": \"5mil\": {both}"));
    refused(&text("1", "{5mils}", ""), both);
    refused(&text("1", "1", "R1 p 0 {5mil}"), &format!("instance \"X1\": \"R1\" in subcircuit \"s\": \"{{5mil}}\": {both}"));
    refused(&text("1", "1", ".model nch nmos tox='5mil'"), both);
    // A definition counts only where it is used.
    refused(&text("5mil", "1", "R1 p 0 {l}"), &format!("the parameter \"l\" in subcircuit \"s\": \"5mil\": {both}"));
    assert!(flatten(&netlist(&text("5mil", "1", "R1 p 0 {w}")), "top").is_ok());
    // The same value either way.
    assert!(flatten(&netlist(&text("0mil", "{5mil/1mil}", "R1 p 0 {w + l}")), "top").is_ok());
    Ok(())
}

/// In some simulators `m` inside a subcircuit is the multiplier of the instance, and hides an outer `m`.
#[test]
fn an_outer_m_inside_a_subcircuit_is_refused() -> Result<()> {
    let text = |cards: &str| format!(".param m=5\n.subckt s p\n{cards}\n.ends\n.subckt top\nX1 a s m=2\n.ends");
    for card in ["R1 p 0 {1k*m}", "R1 p 0 1 m=M", ".param k={m}\nR1 p 0 {k}"] {
        refused(&text(card), "subcircuit \"s\" uses \"m\" from outside the subcircuits, but some simulators give it the multiplier of its instance");
    }
    assert_eq!(cards(flatten(&netlist(&text("R1 p 0 1k")), "top")?)[1], "R.X1.R1 a 0 1k m=2");
    // Its own `m` can only mean one thing.
    let own = ".param m=5\n.subckt s p m=3\nR1 p 0 {m} m=m\n.ends\n.subckt top\nX1 a s\n.ends";
    assert_eq!(cards(flatten(&netlist(own), "top")?)[1], "R.X1.R1 a 0 3 m=3");
    Ok(())
}

/// Whether an instance breaks the circle cannot depend on which definition comes first.
#[test]
fn a_circle_is_refused_in_any_order_of_definition() {
    for defaults in ["w={x} x={w}", "x={w} w={x}"] {
        for given in ["w=1", "x=1", "w=1 x=1"] {
            let text = format!(".subckt s p {defaults}\nR1 p 0 {{w*x}}\n.ends\n.subckt top\nX1 a s {given}\n.ends");
            refused(&text, "in subcircuit \"s\" depends on itself: ");
        }
    }
}

#[test]
fn a_value_that_cannot_be_worked_out_is_refused_with_its_instance() {
    let text = |card: &str| {
        format!(
            ".subckt low p n=1\nC1 p 0 {{1/(n-2)}}\n{card}\n.ends\n.subckt mid p n=1\nX1 p low n={{n}}\n.ends\n.subckt top\nX1 a mid\nX2 a mid n=2\n.ends"
        )
    };
    refused(&text(""), "instance \"X2.X1\": \"C1\" in subcircuit \"low\": \"{1/(n-2)}\": a division by zero");
    refused(&text("R1 p 0 1 w=wn"), "\"w\" of \"R1\" in subcircuit \"low\": \"wn\": \"wn\" at character 1 is not defined");
    refused(&text("R1 p 0 {n/3}"), "instance \"X1.X1\": \"R1\" in subcircuit \"low\": \"{n/3}\": the result 1/3 has no finite decimal");
    refused(
        &text("X9 p other y=1\n.ends\n.subckt other p\nR1 p 0 1"),
        "\"y\" of \"X9\" in subcircuit \"low\": subcircuit \"other\" has no such parameter",
    );
    refused(".subckt top w=1\nX1 a s\n.ends\n.subckt s p\nR1 p 0 {w}\n.ends", "\"w\" at character 2 is not defined");
    refused(".param w=1\n.subckt top w=2\nX1 a s\n.ends\n.subckt s p\nR1 p 0 {w}\n.ends", "simulators differ on which one \"s\" sees");
    refused(".param a={b} b={a}\n.subckt top\nR1 a 0 {b}\n.ends", "depends on itself: \"a\" -> \"b\" -> \"a\"");
}

/// What nothing under the top uses cannot change the result.
#[test]
fn faults_matter_only_where_they_are_used() -> Result<()> {
    let unused = ".param bad={sqrt(2)} worse={bad} ring={ring}\n.subckt other p\nR1 p 0 {x}\n.ends\n";
    let used = |instances: &str| {
        format!("{unused}.subckt low p w=1 ad={{int(w)*2}} pd={{ad+bad}}\nC1 p 0 {{pd}}\nC2 p 0 {{1/w}}\n.ends\n.subckt top\n{instances}\n.ends")
    };
    assert_eq!(flatten(&netlist(&used("X1 a low pd=3")), "top")?.devices[0].value.as_deref(), Some("3"));
    refused(&used("X1 a low"), "the parameter \"ad\" in subcircuit \"low\": \"{int(w)*2}\": the function \"int\" at character 2");
    refused(&used("X1 a low ad=1"), "the parameter \"bad\" in the main circuit: \"{sqrt(2)}\": the function \"sqrt\"");
    refused(&used("X1 a low pd=3 w={sqrt(4)}"), "\"w\" of \"X1\" in subcircuit \"top\": \"{sqrt(4)}\": the function \"sqrt\"");
    Ok(())
}

/// The work of evaluating long expressions in many instances counts too, though the results are short.
#[test]
fn the_limit_covers_what_is_evaluated() -> Result<()> {
    let is_limited = |result: Result<Subcircuit>| result.is_err_and(|refusal| refusal.to_string().contains("1 GiB"));
    // 10,001 characters and as many steps, in a definition, on a device and on an instance.
    let long = format!("0{}", "+1".repeat(5000));
    let changes: [fn(&mut Subcircuit, String); 5] = [
        |circuit, long| circuit.models = vec![Model { parameters: vec![("a".into(), format!("{{{long}}}"))], ..Model::default() }],
        |circuit, long| {
            circuit.devices = netlist("V1 p 0").devices;
            circuit.devices[0].stimulus = Some(Stimulus { dc: Some(long), ..Stimulus::default() });
        },
        |circuit, long| circuit.local_parameters = vec![("a".into(), long)],
        |circuit, long| circuit.devices[0].value = Some(long),
        |circuit, long| {
            circuit.instances = netlist("X1 p leaf a=1").instances;
            circuit.instances[0].parameters[0].1 = long;
        },
    ];
    for change in changes {
        let mut source = tower(11, 2);
        change(&mut source.subcircuits[10], long.clone());
        source.subcircuits.extend(netlist(".subckt leaf p a=1\n.ends").subcircuits);
        assert!(is_limited(flatten_within(&source, "s0", 1024 * 90_000)));
        assert_eq!(flatten_within(&source, "s0", 1024 * 100_000)?.devices.len(), 1024);
    }

    // So does comparing what a name on an instance can mean: the parameters of the subcircuit, and each reading.
    let instances = |parameters: usize, value: &str| {
        let unused: String = (0..parameters).map(|at| format!(" p{at}=1")).collect();
        let instances: String = (0..100).map(|at| format!("X{at} p s x={{0*{value}}}\n")).collect();
        netlist(&format!(".subckt s p x=0 a=1 b=1{unused}\n.ends\n.subckt top p a=2 b=2 c=2\n{instances}.ends"))
    };
    for (parameters, factor, budget) in [(1000, "1", 1_500_000), (0, long.as_str(), 30_000_000)] {
        assert!(flatten_within(&instances(parameters, &format!("c*c*({factor})")), "top", budget).is_ok());
        assert!(is_limited(flatten_within(&instances(parameters, &format!("a*b*({factor})")), "top", budget)));
    }

    // One long word under many short names, 100 GB in all, is refused before it is copied that often.
    let source = |length: usize, count: usize| {
        let notes: String = (0..count).map(|at| format!(" a{at}=note")).collect();
        netlist(&format!(".subckt top note={}\nR1 a 0 1{notes}\n.ends", "n".repeat(length)))
    };
    assert!(is_limited(flatten_within(&source(1_000_000, 100_000), "top", 10_000_000)));
    assert_eq!(flatten_within(&source(1000, 1000), "top", 10_000_000)?.devices.len(), 1);
    Ok(())
}

/// Values by hand. Every instance has its own copy of the models of its subcircuit, with its own values, and three
/// voltage sources in parallel are one, but three current sources are not.
#[test]
fn sources_and_models_are_flattened_with_the_devices() -> Result<()> {
    let text = "\
.param vdd=1.8
.global vdd! GND
.model nch nmos vto=0.3
.subckt cell a y w=1u k=1
.model nch nmos version=4.8.2 (vto={0.4 + w*1e5} kind=w)
.model pch.1 pmos lmin=0
.model pch.2 pmos lmin=1u
M1 y a gnd gnd NCH w=w
M2 y a vdd! vdd! pch m={2*k}
M3 y a 0 0 other
V1 y a {w*1e6} AC {w} PULSE(0 vdd 0 {1n})
I1 a y 1m SIN(0 {w} 1.0k)
I2 a y PWL(0 0 1n {w}) m={4*k}
.ends
.subckt top in
.model nch.1 nmos
M1 in in 0 0 nch
X1 in n1 cell
X2 n1 n2 cell w=2u k=3
V9 VDD! 0 'vdd'
.ends
.tran 1n 1u";
    let text = text.replace(" version=4.8.2 (", " (version=4.8.2 ");
    let flat = flatten(&netlist(&text), "top")?;
    assert_eq!(
        cards(flat),
        [
            ".subckt top in",
            ".model nch.1 nmos",
            ".model X1.nch nmos version=4.8.2 vto=0.5 kind=0.000001",
            ".model X1.pch.1 pmos lmin=0",
            ".model X1.pch.2 pmos lmin=1u",
            ".model X2.nch nmos version=4.8.2 vto=0.6 kind=0.000002",
            ".model X2.pch.1 pmos lmin=0",
            ".model X2.pch.2 pmos lmin=1u",
            "M1 in in 0 0 nch",
            "V9 VDD! 0 DC 1.8",
            "M.X1.M1 n1 in 0 0 X1.NCH w=0.000001",
            "M.X1.M2 n1 in VDD! VDD! X1.pch m=2",
            "M.X1.M3 n1 in 0 0 other",
            "V.X1.V1 n1 in DC 1 AC 0.000001 0 PULSE(0 1.8 0 0.000000001)",
            "I.X1.I1 in n1 DC 1m SIN(0 0.000001 1.0k)",
            "I.X1.I2 in n1 PWL(0 0 1n 0.000001) m=4",
            "M.X2.M1 n2 n1 0 0 X2.NCH w=0.000002",
            "M.X2.M2 n2 n1 VDD! VDD! X2.pch m=6",
            "M.X2.M3 n2 n1 0 0 other",
            "V.X2.V1 n2 n1 DC 2 AC 0.000002 0 PULSE(0 1.8 0 0.000000001)",
            "I.X2.I1 n1 n2 DC 1m SIN(0 0.000002 1.0k)",
            "I.X2.I2 n1 n2 PWL(0 0 1n 0.000002) m=12",
        ]
    );
    let fault = "instance \"X1\": \"DC value\" of \"V1\" in subcircuit \"s\": \"{1/n}\": a division by zero";
    refused(".subckt s n=1\nV1 a 0 {1/n}\n.ends\n.subckt top\nX1 s n=0\n.ends", fault);
    let fault = "instance \"X1\": \"rsh\" of \"mod\" in subcircuit \"s\": \"{1/n}\": a division by zero";
    refused(".subckt s n=1\n.model mod r rsh={1/n}\n.ends\n.subckt top\nX1 s n=0\n.ends", fault);
    refused(".subckt s k=nch\nV1 a 0 k\n.ends\n.subckt top\nX1 s\n.ends", "\"k\": a parameter in it is the word \"nch\", not a number");
    Ok(())
}

/// A model name means what it means where it is written, and never the model of a circuit above.
#[test]
fn a_model_from_outside_does_not_turn_into_another_one() -> Result<()> {
    let text = |top: &str, low: &str| format!(".model nch nmos\n.subckt low\n{low}\n.ends\n.subckt top\n{top}\nX1 low\n.ends");
    let uses = "M1 a a 0 0 NCH";
    let captured = "\"M1\" in \"low\" uses the model \"NCH\" from outside the subcircuit, and in the flattened circuit another one has that name";
    refused(&text(".model nch nmos", uses), captured);
    refused(&text(".model nch.3 nmos", uses), captured);
    refused(&text(".model nch.3 nmos", ".model x1.y nmos\nM1 a a 0 0 nch"), "uses the model \"nch\" from outside");
    // In a circuit between them it has another name, and so it has in `low` itself.
    let between = ".model nch nmos\n.subckt low\nM1 a a 0 0 NCH\n.ends\n.subckt mid\n.model nch nmos\nX1 low\n.ends\n.subckt top\nX1 mid\n.ends";
    assert_eq!(cards(flatten(&netlist(between), "top")?), [".subckt top", ".model X1.nch nmos", "M.X1.X1.M1 X1.X1.a X1.X1.a 0 0 NCH"]);
    let own = text(".model nch nmos\nM1 a a 0 0 nch", &format!(".model nch nmos\n{uses}"));
    assert_eq!(cards(flatten(&netlist(&own), "top")?)[3..], ["M1 a a 0 0 nch", "M.X1.M1 X1.a X1.a 0 0 X1.NCH"]);

    // Names with a point can meet the ones that flattening makes.
    let local = ".model nch nmos\nM1 a a 0 0 nch";
    refused(&text(".model x1.nch nmos", local), "two different models would both be used by the name \"X1.nch\"");
    refused(&text(".model x1.nch.2 nmos", local), "two different models would both be used by the name \"X1.nch\"");
    refused(&text("M1 a a 0 0 x1.nch", local), "\"M1\" in \"top\" uses the model \"x1.nch\" from outside");
    Ok(())
}

#[test]
fn a_global_net_is_one_net_everywhere() -> Result<()> {
    let text = "\
.global vdd VSS! unused vdd
.subckt low p vdd
R1 p VDD 1
R2 p vss! 1
R3 p unused 1
.ends
.subckt top a Vdd
R1 a vss! 1
X1 n vdd low
X2 n vdd low
.ends";
    let expected = [
        ".subckt top a Vdd",
        "R1 a vss! 1",
        "R.X1.R1 n Vdd 1",
        "R.X1.R2 n vss! 1",
        "R.X1.R3 n unused 1",
        "R.X2.R1 n Vdd 1",
        "R.X2.R2 n vss! 1",
        "R.X2.R3 n unused 1",
    ];
    assert_eq!(cards(flatten(&netlist(text), "top")?), expected);
    // ngspice 42 would take the global net and leave `a` unconnected.
    refused(&text.replace("X2 n vdd", "X2 n a"), "the port \"vdd\" of \"low\" is connected to \"a\", but it has the name of a global net");
    refused(&text.replace("X2 n vdd", "X2 n 0"), "the port \"vdd\" of \"low\" is connected to \"0\"");
    // A net that is not global cannot take the name of one, used or not.
    let local = ".global X1.n\n.subckt low p\nR1 p n 1\n.ends\n.subckt top\nX1 a low\n.ends";
    refused(local, "two different nets would both be named \"X1.n\"");
    // Ground is ground, with a card or without one.
    for card in ["", ".global 0\n", ".global gnd\n", ".global GND x 0\n"] {
        let ground = format!("{card}.subckt low p\nR1 p 0 1\n.ends\n.subckt top\nX1 gnd low\n.ends");
        assert_eq!(cards(flatten(&netlist(&ground), "top")?)[1], "R.X1.R1 0 0 1");
    }
    Ok(())
}

/// The nets of a circuit are matched with the global ones. With a search through all of them for each, 40,000 took
/// 0.8 s, and twice as many take four times as long.
#[test]
fn many_global_nets_take_time_in_proportion() {
    const COUNT: usize = 50_000;
    let take = |globals: usize, nets: usize| {
        let mut source = netlist(".subckt top\nR1 a b 1\n.ends");
        source.globals = (0..globals).map(|number| format!("g{number}")).collect();
        source.subcircuits[0].devices[0].terminals = (0..nets).map(|number| format!("n{number}")).collect();
        let start = Instant::now();
        assert_eq!(flatten(&source, "top").map(|flat| flat.devices.len()), Ok(1));
        start.elapsed()
    };
    // Something else on the computer can slow one attempt down.
    let is_proportional = || take(COUNT, COUNT) < 8 * (take(COUNT, 1) + take(1, COUNT));
    assert!((0..3).any(|_| is_proportional()));
}

/// The main circuit has no name to flatten it by, so its caller gives it one. Then every name is that of ngspice.
#[test]
fn the_main_circuit_is_flattened_as_a_subcircuit() -> Result<()> {
    let mut source = netlist(
        "\
.param v=2
.global vdd
.model rm r rsh={v}
.subckt cell p r=1k
.model own r rsh={r}
R1 p n own
R2 n vdd rm m=v
I1 n gnd 1u
.ends
Vdd vdd 0 {v}
V1 a gnd AC 1
X1 a cell r={v*1k}
.save @r.x1.r1[i] v(x1.n)",
    );
    let main = Subcircuit { name: "main".into(), devices: source.devices.clone(), instances: source.instances.clone(), ..Subcircuit::default() };
    source.subcircuits.push(main);
    let expected = [
        ".subckt main",
        ".model X1.own r rsh=2000",
        "Vdd vdd 0 DC 2",
        "V1 a 0 AC 1 0",
        "R.X1.R1 a X1.n X1.own",
        "R.X1.R2 X1.n vdd rm m=2",
        "I.X1.I1 X1.n 0 DC 1u",
    ];
    assert_eq!(cards(flatten(&source, "main")?), expected);
    Ok(())
}

/// ngspice 42 gives `rs` the value it has in `top`, and `m` that of the instance. The flat circuit has neither.
#[test]
fn a_model_may_not_use_a_name_from_a_circuit_above() -> Result<()> {
    let text = |model: &str, between: &str| {
        format!(
            ".subckt low p\n.model rl r {model}\nR1 p 0 rl\n.ends\n.subckt mid p {between}\nX1 p low\n.ends\n.subckt top p rs=100\n.param vt=1\nX1 p mid m=2\n.ends"
        )
    };
    let place =
        |field: &str, word: &str| format!("{field:?} of \"rl\" in subcircuit \"low\": {word:?}: a circuit that contains this one has a parameter");
    refused(&text("rsh=RS", ""), &place("rsh", "RS"));
    refused(&text("tnom=27 vto=vt", ""), &place("vto", "vt"));
    refused(&text("rsh=w", "w=1"), &place("rsh", "w"));
    refused(&text("rsh=m", ""), "\"rsh\" of \"rl\" in subcircuit \"low\": \"m\": some simulators give it the multiplier of the instance");
    // Other words stay, and so does one that only a circuit elsewhere defines.
    let other = text("version=4.8.2 mfg=abc file=w", "") + "\n.subckt other w=1\n.ends\n.subckt beside\nX1 other\n.ends";
    assert_eq!(cards(flatten(&netlist(&other), "top")?)[1], ".model X1.X1.rl r version=4.8.2 mfg=abc file=w");
    Ok(())
}

/// The circuit without its options would mean something else.
#[test]
fn an_option_that_could_change_the_values_is_refused() -> Result<()> {
    let top = ".subckt top\nM1 a a 0 0 nch w=1\n.ends\n";
    refused(&format!("{top}.options scale=1u"), "the option \"scale\" could change what the values on a device card mean");
    refused(&format!("{top}.options parhier=global"), "the option parhier makes an outer parameter hide an inner one");
    assert_eq!(flatten(&netlist(&format!("{top}.options reltol=1e-5 parhier=local")), "top")?.devices.len(), 1);
    Ok(())
}

/// A netlist built in code can have a source without a stimulus, or a transistor with one.
#[test]
fn a_device_that_is_half_a_source_is_refused() {
    let base = netlist(".subckt top\nV1 a 0 1\nI1 a 0 1\nR1 a 0 1\n.ends");
    let changes: [fn(&mut [DeviceInstance]); 6] = [
        |devices| devices[0].stimulus = None,
        |devices| devices[1].value = Some("1".into()),
        |devices| devices[1].model = Some("nch".into()),
        |devices| devices[0].parameters = vec![("m".into(), "2".into())],
        |devices| devices[1].parameters = vec![("w".into(), "2".into())],
        |devices| devices[2].stimulus = Some(Stimulus::default()),
    ];
    for change in changes {
        let mut netlist = base.clone();
        change(&mut netlist.subcircuits[0].devices);
        let refusal = flatten(&netlist, "top").expect_err("refused").to_string();
        assert!(refusal.contains("a V or I has a stimulus"), "{refusal}");
    }
}

#[test]
fn names_that_would_collide_are_refused() {
    let leaf = ".subckt s p\nR1 p n 1\n.ends\n";
    refused(&format!("{leaf}.subckt top\nX1 a s\nR2 x1.N b 1\n.ends"), "two different nets would both be named \"X1.n\"");
    refused(&format!("{leaf}.subckt top\nX1 a s\nR.x1.r1 a b 1\n.ends"), "two different devices would both be named \"R.X1.R1\"");
    refused(&format!("{leaf}.subckt mid\nX2 a s\n.ends\n.subckt top\nX1 mid\nX1.X2 b s\n.ends"), "would both be named \"X1.X2.n\"");
}

#[test]
fn nets_that_some_tools_make_global_are_refused_below_the_top() -> Result<()> {
    for net in ["vdd!", "GND!", "0!"] {
        refused(&format!(".subckt s p\nR1 p {net} 1\n.ends\n.subckt top\nX1 a s\n.ends"), "may be global or local");
        let text = format!(".subckt s {net}\nR1 {net} 0 1\n.ends\n.subckt top\nX1 {net} s\n.ends");
        assert_eq!(flatten(&netlist(&text), "top")?.devices[0].terminals, [net, "0"]);
    }
    Ok(())
}

#[test]
fn the_ground_is_one_net_by_each_of_its_names() -> Result<()> {
    let text = "\
.subckt low p q
R1 p gnd 1
R2 p GND 1
R3 q 0 1
.ends
.subckt cell p Gnd
R1 p gnd 1
X1 p GND low
.ends
.subckt top a
R1 a Gnd 1
R2 a 0 1
X1 a gnd cell
X2 a 0 cell
.ends";
    let expected = [
        ".subckt top a",
        "R1 a 0 1",
        "R2 a 0 1",
        "R.X1.R1 a 0 1",
        "R.X1.X1.R1 a 0 1",
        "R.X1.X1.R2 a 0 1",
        "R.X1.X1.R3 0 0 1",
        "R.X2.R1 a 0 1",
        "R.X2.X1.R1 a 0 1",
        "R.X2.X1.R2 a 0 1",
        "R.X2.X1.R3 0 0 1",
    ];
    assert_eq!(cards(flatten(&netlist(text), "top")?), expected);
    assert_eq!(cards(flatten_as_drawn(&netlist(text), "top")?), expected);
    // Names that only look like it are other nets.
    let others = "X1 a low\n.ends\n.subckt low p\nR1 p 00 1\nR2 p gnd_a 1\n.ends";
    let flat = flatten(&netlist(&format!(".subckt top a\nR1 a gnd.x 1\nR2 a x.gnd 1\n{others}")), "top")?;
    let nets: Vec<_> = flat.devices.iter().map(|device| device.terminals[1].as_str()).collect();
    assert_eq!(nets, ["gnd.x", "x.gnd", "X1.00", "X1.gnd_a"]);
    Ok(())
}

/// The devices are on the name of the port only if that is the one way to the ground. Otherwise the result would lose that
/// they are on the ground whatever the port is connected to.
#[test]
fn a_port_of_the_top_named_gnd_is_the_ground_and_keeps_its_name() -> Result<()> {
    let leaf = ".subckt leaf p gnd\nR1 p gnd 1\n.ends\n";
    let top = |cards: &str| format!("{leaf}.subckt top a GND\nR1 a gnd 1\nX1 a GND leaf\n{cards}.ends\n");
    let with = |ground: &str| [".subckt top a GND".to_owned(), format!("R1 a {ground} 1"), format!("R.X1.R1 a {ground} 1")];
    assert_eq!(cards(flatten(&netlist(&top("")), "top")?), with("GND"));
    // A subcircuit that is not under it does not count.
    let beside = top("") + ".subckt other a\nR1 a 0 1\n.ends";
    assert_eq!(cards(flatten(&netlist(&beside), "top")?), with("GND"));
    for own in ["R2 a 0 1\n", "X2 a 0 leaf\n", "X2 a low\n"] {
        let text = top(own) + ".subckt low p\nR1 p gnd 1\n.ends";
        let flat = flatten(&netlist(&text), "top")?;
        assert_eq!(cards(flat.clone())[..2], with("0")[..2]);
        assert!(flat.devices.iter().all(|device| device.terminals == ["a", "0"]), "{flat:?}");
        // It is the same as a part of another netlist.
        let above =
            Netlist { subcircuits: vec![flat.clone(), netlist(".subckt above\nX1 b 0 top\n.ends").subcircuits.remove(0)], ..Netlist::default() };
        assert!(flatten(&above, "above")?.devices.iter().all(|device| device.terminals == ["b", "0"]));
        assert_eq!(flatten(&above, "top")?, flat);
    }
    Ok(())
}

/// ngspice 42 connects a port of that name to the ground and leaves the net of the instance open.
#[test]
fn a_port_named_gnd_on_another_net_is_refused_for_a_simulation_and_kept_as_drawn() -> Result<()> {
    let text = |port: &str, inside: &str| {
        format!(
            ".subckt inv a y {port}\nR1 a {port} 1\nR2 y {inside} 1\n.ends\n.subckt buf a y vss\nX1 a n vss inv\nX2 n y vss inv\n.ends\n\
             .subckt top a y vss\nR1 a gnd 1\nX1 a y vss buf\n.ends"
        )
    };
    let reason = "but ngspice 42 connects a port of that name to the ground and ignores the net; rename the port";
    for port in ["gnd", "GND"] {
        let source = netlist(&text(port, port));
        refused(&text(port, port), &format!("instance \"X1\": the port {port:?} of \"inv\" is connected to \"vss\", {reason}"));
        let [inv, buf, _] = &source.subcircuits[..] else { panic!("three") };
        assert_eq!(ignored_connection(&buf.instances[0], inv), Some((port, "vss")));
        let expected =
            [".subckt top a y vss", "R1 a 0 1", "R.X1.X1.R1 a vss 1", "R.X1.X1.R2 X1.n vss 1", "R.X1.X2.R1 X1.n vss 1", "R.X1.X2.R2 y vss 1"];
        assert_eq!(cards(flatten_as_drawn(&source, "top")?), expected);
        // On its own the cell has one ground, which is the port.
        for flatten in [flatten, flatten_as_drawn] {
            assert_eq!(cards(flatten(&source, "inv")?), [format!(".subckt inv a y {port}"), format!("R1 a {port} 1"), format!("R2 y {port} 1")]);
        }
    }
    // The netlist itself says that the port is the ground.
    let drawn = |text: &str| flatten_as_drawn(&netlist(text), "top").expect_err(text).to_string();
    let both = drawn(&text("gnd", "0"));
    assert!(both.contains("but the subcircuit uses the net \"0\" too, in itself or under it, which is the same ground"), "{both}");
    for (inside, own) in [("R1 a 0 1", "0"), ("X1 a leaf", "gnd"), ("R1 a gnd 1", "gnd")] {
        let below = format!("X1 y middle\n.ends\n.subckt middle a\n{inside}\n.ends\n.subckt leaf a\nR1 a gnd 1\n.ends\n.subckt buf");
        let below = drawn(&text("gnd", "gnd").replace(".ends\n.subckt buf", &below));
        assert!(below.contains(&format!("but the subcircuit uses the net {own:?} too, in itself or under it")), "{below}");
    }
    let declared = drawn(&format!(".global gnd\n{}", text("gnd", "gnd")));
    assert!(declared.contains("but a .global card makes that name one net everywhere"), "{declared}");
    assert!(flatten_as_drawn(&netlist(&format!(".global 0\n{}", text("gnd", "gnd"))), "top").is_ok());
    // The other way round it is an ordinary port on the ground.
    let source = netlist(".subckt s vss\nR1 vss a 1\n.ends\n.subckt top\nX1 gnd s\n.ends");
    assert_eq!(ignored_connection(&source.subcircuits[1].instances[0], &source.subcircuits[0]), None);
    assert_eq!(flatten(&source, "top")?.devices[0].terminals, ["0", "X1.a"]);
    Ok(())
}

/// A netlist built in code can break rules that `parse` checks.
#[test]
fn repeated_definitions_ports_and_devices_are_refused() {
    let base = netlist(".subckt top a b\nR1 a b 1\n.ends");
    for (change, reason) in [
        ((|n| n.subcircuits.push(n.subcircuits[0].clone())) as fn(&mut Netlist), "defined twice"),
        (|n| n.subcircuits[0].ports[1] = "A".into(), "port \"A\" twice"),
        (|n| n.subcircuits[0].ports[1] = "0".into(), "or it is ground"),
        (|n| n.subcircuits[0].ports = vec!["gnd".into(), "GND".into()], "port \"GND\" twice"),
        (|n| n.subcircuits[0].devices = vec![n.subcircuits[0].devices[0].clone(); 2], "two different devices"),
        (|n| n.subcircuits[0].models = vec![Model { name: "m".into(), ..Model::default() }; 2], "two different models"),
    ] {
        let mut netlist = base.clone();
        change(&mut netlist);
        let refusal = flatten(&netlist, "top").expect_err(reason).to_string();
        assert!(refusal.contains(reason), "{reason:?} gave {refusal}");
    }
}

/// A chain of `depth` subcircuits, each with `fanout` instances of the next.
fn tower(depth: usize, fanout: usize) -> Netlist {
    let level = |index: usize| {
        let instances = if index + 1 == depth { 0 } else { fanout };
        let instance = |copy| SubcircuitInstance {
            name: format!("X{copy}"),
            subcircuit: format!("s{}", index + 1),
            connections: vec!["p".into()],
            parameters: Vec::new(),
        };
        let devices = if instances == 0 { netlist("R1 p 0 1").devices } else { Vec::new() };
        Subcircuit {
            name: format!("s{index}"),
            ports: vec!["p".into()],
            devices,
            instances: (0..instances).map(instance).collect(),
            ..Subcircuit::default()
        }
    };
    Netlist { subcircuits: (0..depth).map(level).collect(), ..Netlist::default() }
}

#[test]
fn deep_hierarchies_do_not_recurse_and_wide_ones_stop_at_the_limit() -> Result<()> {
    let flat = flatten(&tower(10_000, 1), "s0")?;
    assert_eq!(flat.devices.len(), 1);
    assert_eq!(flat.devices[0].name.len(), "R.".len() + "X0.".len() * 9_999 + "R1".len());
    assert_eq!(flat.devices[0].terminals, ["p", "0"]);

    let mut looped = tower(10_000, 1);
    looped.subcircuits[9_999].instances = looped.subcircuits[0].instances.clone();
    assert!(flatten(&looped, "s0").is_err_and(|refusal| refusal.to_string().contains("contains itself")));

    // 2^60 devices.
    let limited = flatten_within(&tower(61, 2), "s0", 100_000);
    assert!(matches!(&limited, Err(Refusal::Unsupported { reason, .. }) if reason.contains("1 GiB")), "{limited:?}");
    assert_eq!(flatten(&tower(11, 2), "s0")?.devices.len(), 1024);
    Ok(())
}

/// The limit is on memory, so it has to count what short words cost: a vector entry each.
#[test]
fn the_limit_holds_for_devices_with_many_short_words() -> Result<()> {
    let mut source = tower(11, 2);
    source.subcircuits[10].devices[0].parameters = (0..1000).map(|index| (format!("a{index}"), "1".into())).collect();
    let entries = 1024 * 2 * 1000 * size_of::<String>();
    let limited = flatten_within(&source, "s0", entries);
    assert!(limited.is_err(), "{entries} bytes of parameters fitted in a limit of {entries} bytes");
    assert_eq!(flatten_within(&source, "s0", 4 * entries)?.devices.len(), 1024);

    // The same on a model and in a source, 2000 words each.
    let words = tower(11, 2);
    let mut model = words.clone();
    let parameters = std::mem::take(&mut source.subcircuits[10].devices[0].parameters);
    model.subcircuits[10].models = vec![Model { name: "m".into(), kind: "r".into(), parameters }];
    let mut points = words;
    points.subcircuits[10].devices = netlist(&format!("V1 p 0 PWL({})", "0 ".repeat(2000))).devices;
    for source in [model, points] {
        assert!(flatten_within(&source, "s0", entries).is_err(), "2000 words in each of 1024 instances fitted in {entries} bytes");
        assert_eq!(flatten_within(&source, "s0", 4 * entries)?.devices.len(), 1024);
    }
    Ok(())
}

/// Instances count even when there is nothing in them.
#[test]
fn an_empty_hierarchy_stops_at_the_limit() {
    let mut source = tower(61, 2);
    for circuit in &mut source.subcircuits {
        circuit.ports.clear();
        circuit.devices.clear();
        circuit.instances.iter_mut().for_each(|instance| instance.connections.clear());
    }
    assert!(flatten_within(&source, "s0", 100_000).is_err_and(|refusal| refusal.to_string().contains("1 GiB")));
}

/// Subcircuits `s0` to `s3`, each with two ports, whose instances only use later ones. `g` is global.
fn hierarchies() -> impl Strategy<Value = Netlist> {
    let net = prop::sample::select(vec!["p", "P", "q", "a", "A", "b", "0", "g", "G"]);
    let pair = (net.clone(), net);
    let level = (prop::collection::vec(pair.clone(), 0..3), prop::collection::vec((1_usize..4, pair), 0..3));
    prop::collection::vec(level, 4).prop_map(|levels| {
        let mut text = String::from(".global g\n");
        for (index, (devices, instances)) in levels.iter().enumerate() {
            text += &format!(".subckt s{index} p q\n");
            for (number, (a, b)) in devices.iter().enumerate() {
                text += &format!("R{number} {a} {b} 1\n");
            }
            for (number, (step, (a, b))) in instances.iter().enumerate().filter(|(_, (step, _))| index + step < 4) {
                text += &format!("X{number} {a} {b} S{}\n", index + step);
            }
            text += ".ends\n";
        }
        netlist(&text)
    })
}

/// The oracle: every net of every placement is a node, and each port connection joins two nodes.
#[derive(Default)]
struct Nodes {
    joined: BTreeMap<String, String>,
    devices: BTreeMap<String, Vec<String>>,
}

impl Nodes {
    fn root(&self, node: &str) -> String {
        self.joined.get(node).map_or_else(|| node.to_owned(), |next| self.root(next))
    }

    fn walk(&mut self, netlist: &Netlist, name: &str, path: &str) {
        let node = |path: &str, net: &str| match net {
            "0" => "0".to_owned(),
            "g" | "G" => "g".to_owned(),
            _ => format!("{path}/{}", net.to_lowercase()),
        };
        let circuit = netlist.subcircuits.iter().find(|circuit| circuit.name.eq_ignore_ascii_case(name)).unwrap();
        for device in &circuit.devices {
            self.devices.insert(format!("{path}/{}", device.name), device.terminals.iter().map(|net| node(path, net)).collect());
        }
        for instance in &circuit.instances {
            let inner = format!("{path}/{}", instance.name);
            for (port, net) in ["p", "q"].iter().zip(&instance.connections) {
                self.joined.insert(node(&inner, port), node(path, net));
            }
            self.walk(netlist, &instance.subcircuit, &inner);
        }
    }
}

proptest! {
    /// Two terminals share a net after flattening exactly when port connections join them before.
    #[test]
    fn flattening_keeps_every_device_and_connection(netlist in hierarchies()) {
        let flat = flatten(&netlist, "s0")?;
        let mut nodes = Nodes::default();
        nodes.walk(&netlist, "s0", "");

        let mut net_of_node = BTreeMap::new();
        let mut node_of_net = BTreeMap::new();
        prop_assert_eq!(flat.devices.len(), nodes.devices.len());
        for device in &flat.devices {
            let path = device.name.strip_prefix("R.").unwrap_or(&device.name);
            let terminals = nodes.devices.get(&format!("/{}", path.replace('.', "/"))).unwrap();
            for (net, node) in device.terminals.iter().zip(terminals) {
                let root = nodes.root(node);
                prop_assert_eq!(net_of_node.entry(root.clone()).or_insert_with(|| net.clone()), net);
                prop_assert_eq!(node_of_net.entry(net.clone()).or_insert_with(|| root.clone()), &root);
            }
        }

        // The result can be written, and flattening it again changes nothing.
        let once = Netlist { subcircuits: vec![flat.clone()], ..Netlist::default() };
        prop_assert_eq!(parse(&write(&once, Dialect::Cdl)?, Dialect::Cdl)?, once.clone());
        prop_assert_eq!(flatten(&once, "s0")?, flat);
    }
}

/// Subcircuits `s0` to `s3` with two ports, the second of which can be named `gnd`, on nets that are often the ground.
fn grounded_hierarchies() -> impl Strategy<Value = Netlist> {
    let net = prop::sample::select(vec!["p", "q", "q", "a", "0", "gnd", "GND"]);
    let pair = (net.clone(), net);
    let instances = prop::collection::vec((1_usize..4, pair.clone()), 0..3);
    let level = (prop::sample::select(vec!["q", "gnd", "GND"]), prop::collection::vec(pair, 1..3), instances);
    prop::collection::vec(level, 4).prop_map(|levels| {
        let mut text = String::new();
        for (index, (port, devices, instances)) in levels.iter().enumerate() {
            text += &format!(".subckt s{index} p {port}\n");
            for (number, (a, b)) in devices.iter().enumerate() {
                text += &format!("R{number} {a} {b} 1\n");
            }
            for (number, (step, (a, b))) in instances.iter().enumerate().filter(|(_, (step, _))| index + step < 4) {
                text += &format!("X{number} {a} {b} S{}\n", index + step);
            }
            text += ".ends\n";
        }
        netlist(&text)
    })
}

/// The same netlist with another name for the ground in each place that is no port, as `picks` say in turn.
fn renamed(netlist: &Netlist, picks: &[usize]) -> Netlist {
    let mut picks = picks.iter().cycle();
    let mut netlist = netlist.clone();
    for circuit in &mut netlist.subcircuits {
        let nets = circuit.devices.iter_mut().flat_map(|device| &mut device.terminals);
        for net in nets.chain(circuit.instances.iter_mut().flat_map(|instance| &mut instance.connections)).filter(|net| is_ground(net)) {
            *net = ["0", "gnd", "GND"][*picks.next().unwrap()].to_owned();
        }
        for port in circuit.ports.iter_mut().filter(|port| is_ground(port)) {
            *port = ["gnd", "GND"][picks.next().unwrap() % 2].to_owned();
        }
    }
    netlist
}

/// Whether a subcircuit, or one under it, has the ground without a port.
fn has_own_ground(netlist: &Netlist, name: &str) -> bool {
    let circuit = netlist.subcircuits.iter().find(|circuit| circuit.name.eq_ignore_ascii_case(name)).unwrap();
    let has_port = is_ground(&circuit.ports[1]);
    let mut nets =
        circuit.devices.iter().flat_map(|device| &device.terminals).chain(circuit.instances.iter().flat_map(|instance| &instance.connections));
    nets.any(|net| net == "0" || !has_port && is_ground(net))
        || circuit.instances.iter().any(|instance| has_own_ground(netlist, &instance.subcircuit))
}

/// The nets of the devices under one placement, each by its place, given those on the ports. Nothing if an instance gives a
/// port `gnd` another net, unless `as_drawn` and nothing in its circuit has the ground without the port.
fn connected(netlist: &Netlist, name: &str, path: &str, outer: [&str; 2], as_drawn: bool) -> Option<Vec<[String; 2]>> {
    let circuit = netlist.subcircuits.iter().find(|circuit| circuit.name.eq_ignore_ascii_case(name))?;
    let has_port = is_ground(&circuit.ports[1]);
    let node = |net: &str| match net {
        "p" => outer[0].to_owned(),
        "0" => "ground".to_owned(),
        "gnd" | "GND" => if has_port { outer[1] } else { "ground" }.to_owned(),
        "q" if !has_port => outer[1].to_owned(),
        _ => format!("{path}/{net}"),
    };
    if has_port && outer[1] != "ground" && (!as_drawn || has_own_ground(netlist, name)) {
        return None;
    }
    let mut found: Vec<_> = circuit.devices.iter().map(|device| [node(&device.terminals[0]), node(&device.terminals[1])]).collect();
    for instance in &circuit.instances {
        let [p, q] = [0, 1].map(|at| node(&instance.connections[at]));
        found.extend(connected(netlist, &instance.subcircuit, &format!("{path}/{}", instance.name), [&p, &q], as_drawn)?);
    }
    Some(found)
}

proptest! {
    /// The oracle follows each net by itself, with the rules of the documentation.
    #[test]
    fn the_ground_and_ports_named_gnd_are_connected_as_documented(netlist in grounded_hierarchies(), as_drawn in any::<bool>()) {
        let port = &netlist.subcircuits[0].ports[1];
        let outer = ["p", if is_ground(port) { "ground" } else { "q" }];
        let found = if as_drawn { flatten_as_drawn(&netlist, "s0") } else { flatten(&netlist, "s0") };
        let Some(expected) = connected(&netlist, "s0", "", outer, as_drawn) else {
            let refusal = found.expect_err("refused").to_string();
            prop_assert!(refusal.contains("rename the port"), "{}", refusal);
            return Ok(());
        };
        let flat = found?;
        let node = |net: &str| if is_ground(net) { "ground".to_owned() } else if let Some((path, net)) = net.rsplit_once('.') {
            format!("/{}/{net}", path.replace('.', "/"))
        } else if ["p", "q"].contains(&net) && outer.contains(&net) {
            net.to_owned()
        } else {
            format!("/{net}")
        };
        let nets: Vec<_> = flat.devices.iter().map(|device| [node(&device.terminals[0]), node(&device.terminals[1])]).collect();
        prop_assert_eq!(nets, expected);
        // One spelling, and that of the port only if nothing else leads to the ground.
        let mut spellings: Vec<_> = flat.devices.iter().flat_map(|device| &device.terminals).filter(|net| is_ground(net)).collect();
        spellings.sort();
        spellings.dedup();
        prop_assert!(spellings.is_empty() || spellings == ["0"] || spellings == [port], "{:?}", spellings);
        // Flattening it again changes nothing, and it is the same circuit under another one.
        let once = Netlist { subcircuits: vec![flat.clone()], ..Netlist::default() };
        prop_assert_eq!(parse(&write(&once, Dialect::Ngspice)?, Dialect::Ngspice)?, once.clone());
        prop_assert_eq!(&flatten(&once, "s0")?, &flat);
    }

    /// It does not matter which name the ground has in which place.
    #[test]
    fn renaming_the_ground_changes_no_flattened_circuit(
        netlist in grounded_hierarchies(), picks in prop::collection::vec(0_usize..3, 1..40), is_port in any::<bool>()
    ) {
        let mut netlist = netlist;
        // A port of the top keeps its name, so the devices on it can be on that name or on 0.
        if !is_port && is_ground(&netlist.subcircuits[0].ports[1]) {
            netlist.subcircuits[0].ports[1] = "vss".into();
        }
        let other = renamed(&netlist, &picks);
        let flat = |netlist: &Netlist| flatten(netlist, "s0").map(|mut flat| {
            if is_ground(&flat.ports[1]) {
                flat.ports[1] = "gnd".into();
                let nets = flat.devices.iter_mut().flat_map(|device| &mut device.terminals);
                nets.filter(|net| is_ground(net)).for_each(|net| *net = "0".into());
            }
            flat
        });
        match (flat(&netlist), flat(&other)) {
            (Ok(one), Ok(two)) => prop_assert_eq!(one, two),
            (one, two) => prop_assert!(one.is_err() && two.is_err(), "{:?} and {:?}", one, two),
        }
    }
}

const MODEL_NAMES: [&str; 5] = ["m", "m.1", "M.2", "k", "k.1"];

/// A subcircuit: which models it defines, which ones its devices use, and how far down its instances are.
type ModelLevel = (Vec<&'static str>, Vec<&'static str>, Vec<usize>);

fn model_levels() -> impl Strategy<Value = Vec<ModelLevel>> {
    let defined = prop::sample::subsequence(MODEL_NAMES.to_vec(), 0..=3);
    let used = prop::collection::vec(prop::sample::select(vec!["m", "M", "m.1", "k", "K.1", "z"]), 0..3);
    prop::collection::vec((defined, used, prop::collection::vec(1_usize..3, 0..3)), 4)
}

/// The numbers of the models that `used` stands for among `models`: the one of that name, or else its bins.
fn models_for<'m>(models: impl Iterator<Item = (&'m str, String)>, used: &str) -> Vec<String> {
    let models: Vec<_> = models.map(|(name, id)| (name.to_lowercase(), id)).collect();
    let used = used.to_lowercase();
    let exact = models.iter().filter(|(name, _)| *name == used);
    let bins = models.iter().filter(|(name, _)| name.strip_prefix(&used).is_some_and(|bin| bin.starts_with('.')));
    if exact.clone().next().is_some() { exact.map(|(_, id)| id.clone()).collect() } else { bins.map(|(_, id)| id.clone()).collect() }
}

proptest! {
    /// Each device of the flat circuit finds the models that it finds in its own circuit, or else outside all.
    #[test]
    fn every_device_keeps_its_model(levels in model_levels(), outside in prop::sample::subsequence(MODEL_NAMES.to_vec(), 0..=5)) {
        // Subcircuit 9 stands for what is outside. The number of an instance is its path, read as decimal digits.
        let model = |name: &str, circuit: usize, at: usize| format!(".model {name} nmos id={{{circuit}{at}*1000000+n}}\n");
        let mut text: String = outside.iter().enumerate().map(|(at, name)| model(name, 9, at).replace("+n", "")).collect();
        for (level, (defined, used, instances)) in levels.iter().enumerate() {
            text += &format!(".subckt s{level} n=1\n");
            text.extend(defined.iter().enumerate().map(|(at, name)| model(name, level, at)));
            text.extend(used.iter().enumerate().map(|(at, name)| format!("M{at} a a 0 0 {name}\n")));
            for (at, step) in instances.iter().enumerate().filter(|(_, step)| level + **step < 4) {
                text += &format!("X{at} s{} n={{10*n+{at}}}\n", level + step);
            }
            text += ".ends\n";
        }
        let source = netlist(&text);

        let mut expected = BTreeMap::new();
        let mut is_captured = false;
        let mut pending = vec![(0_usize, String::new(), 1_u64)];
        while let Some((level, path, number)) = pending.pop() {
            let (defined, used, instances) = &levels[level];
            for (at, name) in used.iter().enumerate() {
                let ids = |circuit: usize, names: &[&'static str], number: u64| {
                    let id = |at: usize| format!("{circuit}{at}").parse::<u64>().unwrap() * 1_000_000 + number;
                    models_for(names.iter().enumerate().map(|(at, name)| (*name, id(at).to_string())), name)
                };
                let mut found = ids(level, defined, number);
                if found.is_empty() {
                    found = ids(9, &outside, 0);
                    is_captured |= !ids(0, &levels[0].0, 1).is_empty();
                }
                expected.insert(if path.is_empty() { format!("M{at}") } else { format!("M.{path}M{at}") }, found);
            }
            for (at, step) in instances.iter().enumerate().filter(|(_, step)| level + **step < 4) {
                pending.push((level + step, format!("{path}X{at}."), 10 * number + at as u64));
            }
        }

        match flatten(&source, "s0") {
            Err(refusal) => prop_assert!(is_captured && refusal.to_string().contains("from outside the subcircuit"), "{refusal}"),
            Ok(flat) => {
                prop_assert!(!is_captured);
                let found = flat.devices.iter().map(|device| {
                    let used = device.model.as_deref().unwrap();
                    let own = models_for(flat.models.iter().map(|model| (model.name.as_str(), model.parameters[0].1.clone())), used);
                    let id = |at: u64| ((90 + at) * 1_000_000).to_string();
                    let outer = || models_for(source.models.iter().zip(0..).map(|(model, at)| (model.name.as_str(), id(at))), used);
                    (device.name.clone(), if own.is_empty() { outer() } else { own })
                });
                prop_assert_eq!(found.collect::<BTreeMap<_, _>>(), expected);
            }
        }
    }
}
