use std::collections::BTreeMap;

use proptest::prelude::*;

use super::*;
use crate::{Dialect, SubcircuitInstance, parse, write};

fn netlist(text: &str) -> Netlist {
    parse(&format!("title\n{text}"), Dialect::Ngspice).unwrap()
}

#[track_caller]
fn refused(text: &str, reason: &str) {
    let refusal = flatten(&netlist(text), "top").expect_err(text).to_string();
    assert!(refusal.starts_with("netlist::flatten ") && refusal.contains(reason), "{text:?} gave {refusal}");
}

/// The cards of a flattened circuit, as `write` gives them.
fn cards(circuit: Subcircuit) -> Vec<String> {
    let text = write(&Netlist { subcircuits: vec![circuit], ..Netlist::default() }, Dialect::Spice3).unwrap();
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
.subckt inv a y vdd wn=wu wp={ratio * wn} l={lmin}
MN y a 0 0 nch w={wn} l=l ad='wn * 0.3u'
MP y a vdd vdd pch w={wp} l={l} m=2
.ends
.subckt chain in out vdd wn=1u
X1 in n1 vdd inv wn={wn}
X2 n1 n2 vdd inv wn={taper*wn} m=4
X3 n2 out vdd inv wn='taper * wn' wp={wn} m=taper
.param taper=3
.ends
.subckt top in out vdd
Xa in mid vdd chain
Xb mid out vdd chain wn={2*wu/1.6} m=2
Xc in out vdd inv l=1.50u
.ends";
    let flat = flatten(&netlist(text), "top")?;
    assert_eq!(
        cards(flat),
        [
            ".subckt top in out vdd",
            // wn = 1u
            "M.Xa.X1.MN Xa.n1 in 0 0 nch w=0.000001 l=0.00000013 ad=0.0000000000003",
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
            "M.Xc.MN out in 0 0 nch w=0.0000005 l=0.0000015 ad=0.00000000000015",
            "M.Xc.MP out in vdd vdd pch w=0.00000125 l=0.0000015 m=2",
        ]
    );
    Ok(())
}

/// A name means what it means where it is written, whatever the circuits above and below call theirs.
#[test]
fn each_circuit_has_its_own_parameters() -> Result<()> {
    let text = "\
.param w=5 x=7
.subckt low p w={2} v={w+x}
C1 p 0 {w}
C2 p 0 {v}
.param x={10*w}
.ends
.subckt top p w=1
X1 p low w={w} v={x}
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
Q1 p p p npn M={n/4}
D1 p 0 dio 1.5 m=2
R1 p 0 1k
C1 p 0 1p m=1
L1 p 0 1n
.ends
.subckt mid p
X1 p low m=3
X2 p low M=1
.ends
.subckt top p k=2
X1 p mid m={k*2.5}
.ends";
    let expected = [
        ".subckt top p",
        "M.X1.X1.M1 p p p p nch m=15",
        "Q.X1.X1.Q1 p p p npn M=7.5",
        "D.X1.X1.D1 p 0 dio 1.5 m=30",
        "R.X1.X1.R1 p 0 1k m=15",
        "C.X1.X1.C1 p 0 1p m=15",
        "L.X1.X1.L1 p 0 1n m=15",
        "M.X1.X2.M1 p p p p nch m=5",
        "Q.X1.X2.Q1 p p p npn M=2.5",
        "D.X1.X2.D1 p 0 dio 1.5 m=10",
        "R.X1.X2.R1 p 0 1k m=5",
        "C.X1.X2.C1 p 0 1p m=5",
        "L.X1.X2.L1 p 0 1n m=5",
    ];
    assert_eq!(cards(flatten(&netlist(text), "top")?), expected);

    for m in ["0", "-1", "1.5", "{1/2}", "1e-30"] {
        refused(&format!(".subckt s p\nR1 p 0 1\n.ends\n.subckt top\nX1 a s m={m}\n.ends"), "\"m\" of \"X1\" in subcircuit \"top\"");
    }
    refused(".subckt s p\nR1 p 0 1\n.ends\n.subckt top\nX1 a s m=x\n.ends", "\"x\" at character 1 is not defined");
    // 10^40 copies.
    let mut text = String::from(".subckt s0 p\nR1 p 0 1\n.ends\n");
    (0..40).for_each(|at| text += &format!(".subckt s{} p\nX1 p s{at} m=10\n.ends\n", at + 1));
    refused(&(text + ".subckt top\nX1 a s40\n.ends"), "2^127");

    let mut other = netlist(".subckt s p\nR1 p 0 1\n.ends\n.subckt top\nX1 a s m=2\n.ends");
    other.subcircuits[0].devices[0].element = 'V';
    assert!(flatten(&other, "top").is_err_and(|refusal| refusal.to_string().contains("an element letter without a multiplier")));
    Ok(())
}

/// A word goes to the devices that ask for it, and never where a number belongs.
#[test]
fn words_are_handed_on() -> Result<()> {
    let text = |device: &str| {
        format!(
            ".subckt low p kind=nch q=1.6e-19\n{device}\n.ends\n.subckt top flavour=slow.1\nX1 a low kind=flavour\nX2 b low kind=lvt\nX3 c low\n.ends"
        )
    };
    let flat = flatten(&netlist(&text("R1 p 0 1 type=kind note={kind} plain=other charge=q")), "top")?;
    let expected = [
        ".subckt top",
        "R.X1.R1 a 0 1 type=slow.1 note=slow.1 plain=other charge=1.6e-19",
        "R.X2.R1 b 0 1 type=lvt note=lvt plain=other charge=1.6e-19",
        "R.X3.R1 c 0 1 type=nch note=nch plain=other charge=1.6e-19",
    ];
    assert_eq!(cards(flat), expected);
    refused(
        &text("M1 p p p p n w=kind"),
        "instance \"X1\": \"w\" of \"M1\" in subcircuit \"low\": \"kind\": a parameter in it is the word \"slow.1\"",
    );
    refused(&text("R1 p 0 {2*kind}"), "is the word \"slow.1\", not a number");
    refused(&text("R1 p 0 {2*q}"), "\"1.6e-19\" is out of range");
    refused(&text("R1 p 0 kind"), "could also be a value");
    Ok(())
}

/// A word given to a parameter that is a number by default is most likely a misspelt name, however the
/// default says that it is a number.
#[test]
fn a_misspelt_name_on_an_instance_is_refused() -> Result<()> {
    let text = |defaults: &str| format!(".param wu=1u\n.subckt s p {defaults}\nR1 p 0 1 note={{wn}}\n.ends\n.subckt top\nX1 a s wn=wnn\n.ends");
    for defaults in ["wn=1u", "wn={2*wu}", "wn=wu", "wn={wu}", "wn=w w=1u", "wn=w w={l} l=wu", "wn=+w w=nch", "wn=l\n.param l=1u", "wn=1e-30"] {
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

/// In some simulators `m` inside a subcircuit is the multiplier of the instance, and hides an outer `m`.
#[test]
fn an_outer_m_inside_a_subcircuit_is_refused() -> Result<()> {
    let text = |cards: &str| format!(".param m=5\n.subckt s p\n{cards}\n.ends\n.subckt top\nX1 a s m=2\n.ends");
    for card in ["R1 p 0 {1k*m}", "R1 p 0 1 m=M", ".param k={m}\nR1 p 0 {k}"] {
        refused(&text(card), "subcircuit \"s\" uses \"m\" from outside the subcircuits, but some simulators give it the multiplier of its instance");
    }
    assert_eq!(cards(flatten(&netlist(&text("R1 p 0 1k m=3")), "top")?)[1], "R.X1.R1 a 0 1k m=6");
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
    let changes: [fn(&mut Subcircuit, String); 3] = [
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

    // One long word under many short names, 100 GB in all, is refused before it is copied that often.
    let source = |length: usize, count: usize| {
        let notes: String = (0..count).map(|at| format!(" a{at}=note")).collect();
        netlist(&format!(".subckt top note={}\nR1 a 0 1{notes}\n.ends", "n".repeat(length)))
    };
    assert!(is_limited(flatten_within(&source(1_000_000, 100_000), "top", 10_000_000)));
    assert_eq!(flatten_within(&source(1000, 1000), "top", 10_000_000)?.devices.len(), 1);
    Ok(())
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
    for net in ["gnd", "GND", "vdd!"] {
        refused(&format!(".subckt s p\nR1 p {net} 1\n.ends\n.subckt top\nX1 a s\n.ends"), "may be global or local");
        let text = format!(".subckt s {net}\nR1 {net} 0 1\n.ends\n.subckt top\nX1 {net} s\n.ends");
        assert_eq!(flatten(&netlist(&text), "top")?.devices[0].terminals, [net, "0"]);
    }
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
        (|n| n.subcircuits[0].devices = vec![n.subcircuits[0].devices[0].clone(); 2], "two different devices"),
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

/// Subcircuits `s0` to `s3`, each with two ports, whose instances only use later ones.
fn hierarchies() -> impl Strategy<Value = Netlist> {
    let net = prop::sample::select(vec!["p", "P", "q", "a", "A", "b", "0"]);
    let pair = (net.clone(), net);
    let level = (prop::collection::vec(pair.clone(), 0..3), prop::collection::vec((1_usize..4, pair), 0..3));
    prop::collection::vec(level, 4).prop_map(|levels| {
        let mut text = String::new();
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
        let node = |path: &str, net: &str| if net == "0" { "0".to_owned() } else { format!("{path}/{}", net.to_lowercase()) };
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
