use std::collections::BTreeSet;

use proptest::prelude::*;
use siliconcraft_netlist::{Dialect, parse};

use super::super::{Role, Text, check, check_written, definitions, each_card_of, refuse_misconnected, without_comment};
use super::*;

#[path = "forms.rs"]
mod forms;

/// Each card of a text that passes the check, in lower case and without comments.
fn accepted(text: &str) -> Vec<String> {
    for role in [Role::Circuit, Role::Models] {
        assert_eq!(check(text.as_bytes(), role, "the text"), Ok(vec![]), "{text}");
    }
    assert_eq!(check_written(text, "the netlist"), Ok(vec![]), "{text}");
    let mut cards = Vec::new();
    let read = each_card_of(text.as_bytes(), "the text", without_comment, |card| {
        cards.push(card.to_ascii_lowercase());
        Ok(())
    });
    assert_eq!(read, Ok(()));
    cards
}

/// The refusal of a text, which the check of a file of models gives as well.
fn refusal(text: &str) -> String {
    let refusal = |role| check(text.as_bytes(), role, "the text").expect_err(text).to_string();
    let refused = refusal(Role::Circuit);
    assert_eq!(refused, refusal(Role::Models));
    refused
}

/// The names on the card of a subcircuit or an instance as the netlist crate reads them, if it does not refuse the card.
fn read_by_netlist(card: &str) -> Option<Vec<String>> {
    let end = if card.to_ascii_lowercase().starts_with(".subckt") { ".ends\n" } else { "" };
    let netlist = parse(&format!("title\n{card}\n{end}"), Dialect::Ngspice).ok()?;
    let subcircuits = netlist.subcircuits.into_iter().map(|circuit| [vec![circuit.name], circuit.ports].concat());
    let instances = netlist.instances.into_iter().map(|instance| [instance.connections, vec![instance.subcircuit]].concat());
    Some(subcircuits.chain(instances).flatten().map(|name| name.to_ascii_lowercase()).collect())
}

fn is_refused(cards: &[(&str, &str, &str)]) {
    for (card, word, reason) in cards {
        // That crate reads the word as a name, as ngspice does.
        let is_name = *word == "params";
        assert!(is_name || read_by_netlist(card).is_none(), "{card}: {:?}", read_by_netlist(card));
        let refused = refusal(card);
        let start = format!("line 1 of the text: {}: ", quoted(&card.replace("\n+", " ")));
        let (_, rest) = refused.split_once(&start).expect(&refused);
        assert!(rest.contains(&format!("{word:?}")) && rest.contains(reason), "{card}: {refused}");
        assert_eq!(check_written(card, "the text").expect_err(card).to_string(), refused);
    }
}

#[test]
fn cards_that_ngspice_reads_as_written_pass() {
    for form in forms::SUBCIRCUITS {
        let cards = accepted(&format!(".subckt {form}\nV1 a b 1\n.ends t"));
        assert_eq!(names(split_head(&cards[0]).1).collect::<Vec<_>>(), ["s", "a", "b"], "{form}");
    }
    for form in forms::INSTANCES {
        let cards = accepted(form);
        let nets: Vec<_> = names(split_head(&cards[0]).1).filter(|net| *net != "/").collect();
        assert_eq!(nets, ["p", "q", "s"], "{form}");
    }
    for form in forms::GLOBALS {
        let text = format!(".global {form}");
        assert_eq!(globals(split_head(&accepted(&text)[0]).1).collect::<Vec<_>>(), ["a", "b"], "{form}");
        // The same inside a subcircuit.
        let found = definitions(format!(".subckt s\n{text}\n.ends").as_bytes(), None, &BTreeSet::new());
        assert_eq!(found.map(|found| found.globals), Ok(["a".to_owned(), "b".to_owned()].into()), "{form}");
    }
    for form in forms::VOLTAGES {
        accepted(&format!(".ic {form}"));
        accepted(&format!(".NodeSet {form}"));
    }
    for card in [
        ".subckt s",
        ".subckt s ()",
        ".subckt s gnd a 0 gnd",
        ".subckt s in[0] out<1> vdd! a.b /c d/ - + n$1 1 #x a:b",
        // Names that a tool gives to nets, on instances and in devices.
        "X1 in[0] out<1> vdd! a.b /c d/ - + n$1 1 a: a(0) lib:s",
        "M1 d g s b nch w={2 * wn} l='ln'",
        "R1 a 0 {r}",
        "V1 (a 0) 'v'",
        "E1 (a b) (c d) 2",
        "B1 a 0 v='v(a, b) * 2'",
        ".ic v(a(0))=2 V(b)=dev(1)",
        ".ends , a b",
    ] {
        accepted(card);
    }
}

/// The netlist crate accepts fewer forms, but reads none of them in another way.
#[test]
fn the_netlist_crate_reads_the_same_names() {
    let mut count = 0;
    for (start, forms, expected) in [(".subckt ", &forms::SUBCIRCUITS[..], ["s", "a", "b"]), ("", &forms::INSTANCES[..], ["p", "q", "s"])] {
        for names in forms.iter().filter_map(|form| read_by_netlist(&format!("{start}{form}"))) {
            assert_eq!(names, expected);
            count += 1;
        }
    }
    assert!(count > 20, "{count}");
}

/// Each of these cards was tried with ngspice 42, which reads it in another way than somebody would who sees it, or
/// stops with an error that says less.
#[test]
fn a_subcircuit_whose_ports_ngspice_reads_differently_is_refused() {
    is_refused(&[
        (".subckt s a,b", "a,b", "does not split this card at a comma, so this is one port; put a blank behind the comma"),
        (".subckt s a,,b", "a,,b", "put a blank behind the comma"),
        (".SUBCKT s A,B c", "a,b", "put a blank behind the comma"),
        (".subckt s (a,b)", "(a,b)", "put a blank behind the comma"),
        (".subckt s c\n+ a,b", "a,b", "put a blank behind the comma"),
        (".subckt s,a b", "s,a", "put a blank between the name and the ports"),
        (".subckt s(a b)", "s(a", "put a blank between the name and the ports"),
        (".subckt (s a b)", "(s", "put a blank between the name and the ports"),
        (".subckt \"s\" a b", "\"s\"", "put a blank between the name and the ports"),
        (".subckt s a b)", "b)", "this bracket has no partner; leave it out"),
        (".subckt s a),b c", "a),b", "this bracket has no partner"),
        (".subckt s a in(0)", "in(0)", "leave the bracket out"),
        (".subckt s (a) (b) (c)", "(b)", "loses names in more than one pair of brackets; leave the brackets out"),
        (".subckt s (a),(b),(c)", "(a),(b),(c)", "loses names in more than one pair of brackets"),
        (".subckt s a ((b)) c", "((b))", "loses names in more than one pair of brackets"),
        (".subckt s ((a b))", "((a", "loses names in more than one pair of brackets"),
        (".subckt s ( ( a b ) )", "(", "loses names in more than one pair of brackets"),
        (".subckt s (a)b", "(a)b", "leave the bracket out"),
        (".subckt s 'a' b", "'a'", "write the name without quotes and braces"),
        (".subckt s {a} b", "{a}", "write the name without quotes and braces"),
        (".subckt s \"a b\"", "\"a", "does not read what is in double quotes as one name"),
        (".subckt s a\"b\"", "a\"b\"", "does not read what is in double quotes as one name"),
        (".subckt s a \"gnd\"", "\"gnd\"", "does not read what is in double quotes as one name"),
        (".subckt s a b a", "a", "the port \"a\" stands twice, and ngspice 42 leaves the second one open"),
        (".subckt s a \"A\"", "a", "stands twice"),
        (".subckt s a b * two ports", "*", "takes it for a name; leave it out, or start a comment with ;"),
        (".subckt s a b *c", "*c", "takes it for a name"),
        (".subckt s a / b", "/", "takes it for a name"),
        (".subckt s a params: b", "params:", "write params: once, straight before the first parameter"),
        (".subckt s a b params : w=1", "params", "write params: once"),
        (".subckt s a b params w=1", "params", "write params: once"),
        (".subckt s a b param: w=1", "param:", "write params: once"),
        (".subckt s a b optional: w=1", "optional:", "write params: once"),
        // Without a port gnd, nothing would see that an instance connects another net to it.
        (".subckt s a w=1 gnd", "gnd", "behind the parameter \"w\": ngspice 42 ignores it. Ports and nets stand before the first parameter"),
        (".subckt s a w=1\n+ b", "b", "behind the parameter \"w\""),
        (".subckt s w=1 a b", "a", "behind the parameter \"w\""),
        (".subckt s a params: w=1 b", "b", "behind the parameter \"w\""),
        (".subckt s a w={1} k='2' b", "b", "behind the parameter \"k\""),
        (".subckt s a w=1,b", "b", "behind the parameter \"w\""),
        (".subckt s a w=1 gnd k=2", "gnd", "behind the parameter \"w\""),
        (".subckt s a gnd,w=1", "gnd,w", "put a blank before the name of the parameter"),
        (".subckt s (a b)w=1", "b)w", "put a blank before the name of the parameter"),
        (".subckt s (a b),w = 1", "b),w", "put a blank before the name of the parameter"),
        (".subckt s (a b)params:w=1", "b)params:w", "put a blank before the name of the parameter"),
        (".subckt s a b w=1 + 1", "+", "a value with blanks stands in braces, and a comment starts with ;"),
        (".subckt s a b w=2 *3", "*3", "a value with blanks stands in braces, and a comment starts with ;"),
        (".subckt s a b w={1}*2", "*2", "a value with blanks stands in braces, and a comment starts with ;"),
        (".subckt s a b w='1'+1", "+1", "a value with blanks stands in braces, and a comment starts with ;"),
        (".subckt s a b w=\"1 + 1\"", "w", "has a value in double quotes, of which ngspice 42 reads only the start; put it in braces"),
        (".subckt =1", "", "does not set this parameter"),
        (".subckt s a b w=(1 + 1)", "w", "has a value with blanks, which ngspice 42 does not keep together on this card; put it in braces"),
        (".subckt s a b w=max(1, 2)", "w", "has a value with blanks"),
        (".subckt s a b w=", "w", "has no value"),
        (".subckt s a b w= k=1", "w", "has no value"),
        (".subckt s a b w={1 + 1", "w", "has a value that is not closed"),
        (".subckt s a \"b\"w=2", "\"b\"w", "does not set this parameter"),
        (".subckt s a b w=2\"k=3", "\"k", "does not set this parameter"),
        (".subckt s a b k(1)=3", "k(1)", "no bracket or comma at it"),
        (".subckt s a b w=2 k(1)=3", "k(1)", "does not set this parameter"),
    ]);
    assert!(refusal(".subckt s (a b").contains("a bracket is not closed"));
    for card in [".subckt", ".subckt w=1"] {
        assert!(refusal(card).contains("the subcircuit has no name"), "{card}");
    }
}

#[test]
fn an_instance_whose_nets_ngspice_reads_differently_is_refused() {
    let advice = "put a blank before the bracket if a net is in it, or leave it out of the name";
    is_refused(&[
        ("X1(p q) s", "x1(p", advice),
        ("X1( p q ) s", "x1(", advice),
        ("V1(p 0) 5", "v1(p", advice),
        ("V1(p,0) 5", "v1(p", advice),
        ("V1(p) 0 5", "v1(p)", advice),
        ("I1(1) 0 5", "i1(1)", advice),
        ("R1(p) 0 100", "r1(p)", advice),
        ("C1(p) 0 1n", "c1(p)", advice),
        ("L1(p 0) 1n", "l1(p", advice),
        ("D1(p 0) dio", "d1(p", advice),
        ("X1 'p' q s", "'p'", "write the name without quotes and braces"),
        ("X1 {p} q s", "{p}", "write the name without quotes and braces"),
        ("X1 \"gnd\" q s", "\"gnd\"", "does not read what is in double quotes as one name"),
        ("V1 p \"GND\" 5", "gnd", "in quotes, ngspice 42 takes it for another net than the ground"),
        ("E1 p 0 q \"gnd\" 5", "gnd", "in quotes, ngspice 42 takes it for another net than the ground"),
        ("M1 d g s '0' nch w=1u", "'0'", "write the name without quotes and braces"),
        ("R1 {p} 0 100", "{p}", "write the name without quotes and braces"),
        ("C1 p '0' 1n", "'0'", "write the name without quotes and braces"),
        ("Q1 c b {e} npn", "{e}", "write the name without quotes and braces"),
        ("T1 a 0 b '0' z0=50 td=1n", "'0'", "write the name without quotes and braces"),
        ("X1 \"p q\" s", "\"p", "does not read what is in double quotes as one name"),
        ("X1 p(0,1) q s", "p(0,1)", "leave the bracket out"),
        ("X1 (p(0)) q s", "(p(0))", "loses names in more than one pair of brackets"),
        ("X1 ((p q)) s", "((p", "loses names in more than one pair of brackets"),
        ("X1 p ( q ) s", "(", "takes this bracket for a net; leave it out"),
        // ngspice puts 0 with blanks around it in the place of gnd.
        ("X1 p (gnd) q s", "(gnd)", "takes this bracket for a net; leave it out"),
        ("X1 (p) (GND q) s", "(gnd", "takes this bracket for a net"),
        ("X1 a(gnd) q s", "a(gnd)", "takes this bracket for a net"),
        ("X1 p (q ) r s", ")", "takes this bracket for a net"),
        ("X1 p (q,r) s", "(q,r)", "takes this bracket for a net"),
        ("X1 p (, q r) s", "(,", "takes this bracket for a net"),
        ("X1 p,(q,r) s", "p,(q,r)", "takes this bracket for a net"),
        ("X1 , (p,q) r s", "(p,q)", "takes this bracket for a net"),
        ("X1,(p,q ) r s", ",(p,q", "takes this bracket for a net"),
        ("X1 (p) ( ) q s", "(", "takes this bracket for a net"),
        ("X1 (p) () q s", "()", "takes this bracket for a net"),
        ("X1 \"p\" (\"q\" r) s", "(\"q\"", "takes this bracket for a net"),
        ("X1 p ),( q s", "),(", "this bracket has no partner"),
        ("X1 (p ),( q) s", "),(", "takes this bracket for a net"),
        ("X(3) p q s", "x(3)", advice),
        ("X1 (p q)s", "q)s", "leave the bracket out"),
        ("X1 p q,s", "q,s", "takes all of it for the name of the subcircuit; put blanks around the name"),
        ("X1 (p q),s w=2", "q),s", "takes all of it for the name of the subcircuit"),
        ("X1 (p q s)", "s)", "takes all of it for the name of the subcircuit"),
        ("X1 p q \"s\"", "\"s\"", "takes all of it for the name of the subcircuit"),
        ("X1 p q s, w=2", "s,", "takes all of it for the name of the subcircuit"),
        ("X1 p q s params w=2", "params", "and params: behind it if you like"),
        ("X1 p q s param: w=2", "param:", "and params: behind it if you like"),
        ("X1 p q s /", "/", "takes all of it for the name of the subcircuit"),
        ("X1 p q s * a note", "*", "takes it for a name; leave it out, or start a comment with ;"),
        ("X1 p q) s", "q)", "this bracket has no partner"),
        ("X1 p q params: s", "params:", "write params: once"),
        ("X1 p q s ,w=2", "w", "does not set this parameter; write its name alone, with a blank before it"),
        ("X1 p q s \"w\"=2", "\"w\"", "does not set this parameter"),
        ("X1 p q s param:w=2", "param:w", "does not set this parameter"),
        ("X1 p q s w=2 ,k=3", "k", "does not set this parameter"),
        ("X1 p q s w=2,k=3", "w", "has a comma attached to its value"),
        ("X1 p q s w={2}, k=3", "w", "has a comma attached to its value"),
        ("X1 p q s (w=2)", "(w", "no bracket or comma at it"),
        ("X1 p q s,w=2", "s,w", "no bracket or comma at it"),
        ("X1 p q s w=1 + 1", "+", "a value with blanks stands in braces, and a comment starts with ;"),
        ("X1 p q s w={1}*2", "*2", "a value with blanks stands in braces, and a comment starts with ;"),
        ("X1 p q s w=2 t", "t", "behind the parameter \"w\": ngspice 42 ignores it"),
        ("X1 p q s w=\"1 + 1\"", "w", "put it in braces"),
        ("X1 p q s w==2", "w", "has no value"),
        ("X1 p q s w=2== k=3", "w", "has no value"),
        ("X1 p q s params:params:w=2", "params:", "does not set the parameter behind it; write params: once"),
        ("X1 p q s params: w=2 params:k=3", "params:", "does not set the parameter behind it"),
        ("X1 p q s w=2 params: x=1 PARAMS:k=3", "params:", "does not set the parameter behind it"),
        ("X1 p q s ,params:w=2", "params:", "does not set the parameter behind it"),
        ("X1 p q s w={2}params:k=3", "params:", "does not set the parameter behind it"),
        ("X1 p q s w=2 ,params:k=3", "params:", "does not set the parameter behind it"),
        ("X1 p q s w= k=2", "w", "has no value"),
    ]);
}

#[test]
fn a_net_that_would_not_be_global_and_a_voltage_that_would_be_lost_are_refused() {
    let advice = "put blanks between the names, and nothing else";
    is_refused(&[
        (".global a,b", "a,b", advice),
        (".GLOBAL A, b", "a,", advice),
        (".global a ,b", ",b", advice),
        (".global (a b)", "(a", advice),
        (".global a(b)", "a(b)", advice),
        (".global a=1", "a=1", advice),
        (".global 'a' b", "'a'", advice),
        (".global {a} b", "{a}", advice),
    ]);
    for card in [".ic", ".NODESET"] {
        for (voltages, net) in [
            ("v(a),v(b)=2", "a"),
            ("v(a) v(b)=2", "a"),
            ("v(a)v(b)=2", "a"),
            ("v(a)=2 V( b )", " b "),
            ("v(a)=2 v (b),", "b"),
            ("\"v(a)\" v(b)=2", "a"),
            ("v(a(0)) v(b)=2", "b"),
        ] {
            let text = format!("{card} {voltages}");
            // The first bracket ends the net, so the next one has no value here either.
            if net == "b" && voltages.contains("a(0)") {
                accepted(&text);
                continue;
            }
            assert!(parse(&format!("title\n{text}\n"), Dialect::Ngspice).is_err(), "{text}");
            let refused = refusal(&text);
            assert!(refused.contains("has no value, and ngspice 42 goes on without it; write v(net)=value for each net"), "{refused}");
            assert!(refused.contains(&format!(": v({}) ", net.trim())), "{refused}");
        }
        // ngspice takes the 2 for the net, and `b` gets nothing.
        for text in [format!("{card} v()=2 v(b)=3"), format!("{card} v(a)=1, V( )=2")] {
            assert!(refusal(&text).contains("v() has no net, and ngspice 42 takes the next word for one"), "{text}");
        }
        for text in [format!("{card} v(a)=2 v(b"), format!("{card} v(a = 2")] {
            assert!(refusal(&text).contains("a bracket is not closed; write v(net)=value for each net"), "{text}");
        }
    }
}

/// ngspice 42 reads `n=4-2` as 4 on a `.model` card. A resistor of `3-1` has -1 ohm, and a capacitor and an inductor are the same.
#[test]
fn a_sum_of_which_only_one_number_counts_is_refused() {
    for (card, value) in [
        (".model d1 d n=1+1", "1+1"),
        (".MODEL d1 D(is=1e-16, N = 4-2)", "4-2)"),
        (".model d1 d n=1e+1-8 is=1e-16", "1e+1-8"),
        (".model d1 d is=1e-16\n+ n=.5V+1.5", ".5v+1.5"),
        (".model d1 d n=2-m", "2-m"),
        (".model d1 d n={1}+1", "{1}+1"),
        (".model d1 d n='1 * 1'+1", "'1 * 1'+1"),
        (".model d1 d n=\"1+1\"", "\"1+1\""),
        ("R1 a 0 1k+1k", "1k+1k"),
        ("R1 (a 0) 3-1", "3-1"),
        ("R1 a 0 r = 1+1", "1+1"),
        ("R1 a 0 r=1-3", "1-3"),
        (".model d1 d n=w - 1", "w - 1"),
        ("C1 a 0 {1u}+1u", "{1u}+1u"),
        ("l1 a 0 '1u'-1u ic=0", "'1u'-1u"),
        (".model d1 d(n=4/2 is=1e-16)", "4/2"),
        (".model d1 d n={2}*3", "{2}*3"),
        (".model d1 d n=2^3 is=1e-16", "2^3"),
        (".model d1 d n=3%", "3%"),
        (".model d1 d n=3 - 1 is=1e-16", "3 - 1"),
        (".model d1 d n=3 -1 is=1e-16", "3 -1"),
        (".model d1 d n=2\t*  {3}", "2\t*  {3}"),
        (".model d1 d n=3 *max(1,2)", "3 *max(1"),
        (".model d1 d n=2 + dn is=1e-16", "2 + dn"),
        (".model d1 d n=\"4\"/2", "\"4\"/2"),
        (".model d1 d n=\"4\" - {2}", "\"4\" - {2}"),
        ("R1 a 0 2 * 3", "2 * 3"),
        (".model d1 d n=(2) * 3", "(2) * 3"),
        (".model d1 d n=max(1, 2)*2 - k is=1e-16", "max(1, 2)*2 - k"),
        // ngspice takes the last one of these.
        ("R1 a 0 3 -1", "3 -1"),
        ("R1 a 0 tc=1m -2u r=3 -1", "3 -1"),
    ] {
        let refused = refusal(card);
        let value = value.replace('\t', " ");
        assert!(refused.contains(&format!("{value:?}: ngspice 42 reads only one number of this; put all of it in braces")), "{card}: {refused}");
    }
    for card in [
        ".model d1 d(is=1e-14 n=+2, tnom=-2.7e+1 eg = 1.1V)",
        ".model d1 d n={1+1} is='1e-14 + 1e-15' bv=(1+1) cjo=max(1+1, 2) m=k+1 vj=x-1",
        ".model d1 d n='k==1+1 ? 2 : 1' is={k >= 1+1}",
        ".model d1 d n 1 is 1e-14",
        ".model d1 d n={{1}+1} is=1e-14",
        // There is only a word too many, and ngspice warns of it.
        ".model d1 d is=1e-14 + n=2",
        ".model d1 d is=1e-14 * n = 2",
        ".model d1 d is=1e-14 *",
        ".model n-1+2 nmos level=1",
        "R1 a+1 1-2 1k tc=1e-3,-2e-6",
        "R1 a 0 {1+1}",
        "R1 a 0 r='1+1' tc1=-1e-3",
        "R1 a 0 1k tc=1e-3 -2e-6",
        "R1 a 0 rmod tc = 1e-3 -2e-6 l=1u",
        ".model d1 d n=(1+1)*2-max(1, 2)/3 is=1e-14",
        "R1 1+1 2-1 rmod l=1e-6 w=1u",
        "C1 a 0 c='x+1'",
        "C1 a 0 1e-12",
    ] {
        accepted(card);
    }
}

/// `E1 p 0 q 0 {3}-1` is 3 - v(q) in ngspice 42, because it reads the coefficients 3 and -1 of a polynomial.
#[test]
fn a_gain_that_ngspice_takes_for_two_numbers_is_refused() {
    for (card, value) in [
        ("E1 p 0 q 0 {3}-1", "{3}-1"),
        ("F1 p 0 V1 '3'+1 m=2", "'3'+1"),
        ("G1 p 0 (q 0) {k == 1 ? {2} : 3}-1", "{k == 1 ? {2} : 3}-1"),
        ("H1 p 0 V1 {1} {3}-1", "{3}-1"),
        ("E1 p 0 q 0 {3}* 2", "{3}*"),
    ] {
        let refused = refusal(card);
        assert!(refused.contains(&format!("{value:?}: ngspice 42 reads two numbers here, the coefficients of a polynomial")), "{card}: {refused}");
    }
    for card in [
        "E1 p 0 q 0 {3-1}",
        "E1 p 0 POLY(1) q 0 {3} -1",
        // ngspice reads all of this expression.
        "E1 p 0 value={v(q)}-1",
        "E1 p 0 vol = 'v(q)'-1",
        "E1 p 0 vol='v(q)*{3}-1'",
    ] {
        accepted(card);
    }
}

/// ngspice 42 looks for the comment on each line by itself, and a quote hides it. What stands behind `;` is then a part of the
/// card: `.param w='1 +` with the line `+ 1' ; k=5` sets `k`.
#[test]
fn a_comment_that_ngspice_reads_is_refused() {
    for (text, line) in [
        (".subckt s a \"b\";c", 1),
        (".subckt s a w='2'; k=3", 1),
        (".subckt s a\n+ w='1 +\n+ 1' ; k=5", 3),
        (".param w='1 +\n+ 1' $ k=5", 2),
        (".param w='1 +\n+ 1' // k=5", 2),
        (".model d1 d n='1 +\n+ 1' ; is=1e-16", 2),
        ("X1 p q s w='1 ; one\n+ + 1'", 1),
        (".global \"a ; b\"", 1),
    ] {
        let refused = refusal(text);
        assert!(refused.contains(&format!("line {line} of the text: ngspice 42 does not start a comment here, because of the quote")), "{refused}");
    }
    for text in [
        ".subckt s \"a\" b;c",
        ".subckt s a \"b\" ; it's",
        ".subckt s a w='2' ; k=3",
        ".subckt s a w='2'// k=3",
        ".param w={1 +\n+ 1} ; k=5",
        ".param w={1 ; one\n+ + 1}",
        ".param w='1 +\n+ 1'\n* k=5",
        ".param w=1 ; it's one\n+ k='2' $ it's two",
        "* it's ; a note\n  * and it's // another\n.param w=1\n* it's $ the last",
    ] {
        accepted(text);
    }
}

/// ngspice 42 takes `R1 a b 1m` for a resistor of a thousandth of an ohm, also if there is a model `1m`.
#[test]
fn a_model_with_the_name_of_a_value_is_refused() {
    for name in ["1m", "2x", ".5x", "+3x", "-2k", ".x"] {
        for kind in ["r", "RES", "c", "l"] {
            let refused = refusal(&format!(".model {name} {kind}(tc1=0)"));
            assert!(refused.contains(&format!("takes the model name {name:?} on an element for a number")), "{refused}");
        }
        accepted(&format!(".model {name} d"));
    }
    for card in [".model r1k r", ".model _1 c", ".model 1n4148 d", ".model 2n2222 npn"] {
        accepted(card);
    }
}

#[test]
fn a_file_of_models_with_every_harmless_form_passes() {
    assert_eq!(check(forms::FOUNDRY.as_bytes(), Role::Models, "cells.lib"), Ok(vec!["tt".to_owned(), "ss".to_owned()]));
    let circuit = "Xr p n 0 rpoly w=1u\nXm d g s 0 nch_1 w=2u\nXt n 0 tie\nXd dummy";
    check(circuit.as_bytes(), Role::Circuit, "the netlist").unwrap();
    for section in ["tt", "SS"] {
        let texts = [
            Text { bytes: circuit.as_bytes(), section: None, place: "the netlist" },
            Text { bytes: forms::FOUNDRY.as_bytes(), section: Some(section), place: "cells.lib" },
        ];
        assert_eq!(refuse_misconnected(&texts), Ok(()));
        let found = definitions(texts[1].bytes, Some(section), &["mid".to_owned(), "vsub!".to_owned(), "supply".to_owned()].into()).unwrap();
        assert_eq!((found.globals, found.nets), (["vsub!".to_owned()].into(), ["mid".to_owned(), "vsub!".to_owned()].into()));
        // Words in a comment, such as `; the substrate` and `sheet=1`, are neither nets nor parameters.
        let parameters: Vec<_> =
            found.names.iter().filter(|(kind, _)| *kind == super::super::Kind::Parameter).map(|(_, name)| name.as_str()).collect();
        assert_eq!(parameters, ["halved", "late", "mm_sw", "par", "sheet", "skew", "twice"]);
    }
}

/// The time to read a card grows with its length, and not with the square of it.
#[test]
fn long_cards_are_read_in_time() {
    const COUNT: usize = 300_000;
    let list = |word: &str, separator: &str| (0..COUNT).map(|at| format!("{word}{at}{separator}")).collect::<String>();
    let circuit = format!(
        ".subckt s {}\n+ {}\n.ends\nX1 {} s {}\n.global {}\n.ic {}",
        list("a", " "),
        list("w", "={1} "),
        list("p", "\n+ "),
        list("w", "=2\n+ "),
        list("g", " "),
        list("v(p", ")=1 "),
    );
    assert!(circuit.len() > 10 << 20);
    accepted(&circuit);
    let text = Text { bytes: circuit.as_bytes(), section: None, place: "the netlist" };
    assert_eq!(refuse_misconnected(&[text]), Ok(()));
    accepted(&format!(".subckt s {}a", ",".repeat(COUNT)));
    accepted(&format!("X1 {} s", "a(0) ".repeat(COUNT)));
    accepted(&format!(".model d1 d {}", "n=1 (= '".repeat(COUNT)));
    // No brace is closed here, and there is an equal sign behind each.
    accepted(&format!(".model d1 d {}", "n={{}=".repeat(COUNT)));
    accepted(&format!("R1 a 0 {}", "{{}=".repeat(COUNT)));
    accepted(&format!("E1 a 0 b 0 {}", "{{}'".repeat(COUNT)));
    for unit in ["n={{} ", "{{} n=", "n={{},", "n={{}\""] {
        accepted(&format!(".model d1 d {}", unit.repeat(COUNT)));
        accepted(&format!("R1 a 0 {}", unit.repeat(COUNT)));
    }
    for text in [
        format!(".subckt s a w=1 {}", "b".repeat(COUNT)),
        format!("X{} s", "(".repeat(COUNT)),
        format!(".ic {}", "v(a)".repeat(COUNT)),
        format!(".subckt s a w={}", "{".repeat(COUNT)),
        format!(".subckt s a w={}", "(=".repeat(COUNT)),
    ] {
        assert!(refusal(&text).len() < 1000);
    }
}

#[test]
fn a_subcircuit_can_have_only_so_many_ports() {
    assert_eq!(refuse_second_port(" s a b gnd", 2), Ok(()));
    assert!(refuse_second_port(" s a b c", 2).is_err_and(|reason| reason.contains("more than 2 ports")));
}

proptest! {
    /// Whatever stands on a card, if both crates accept it, they find the same names. And every name that is written before the
    /// first parameter is one of them, but for the brackets, commas and quotes around it.
    #[test]
    fn accepted_cards_have_the_names_that_are_written(
        is_instance in any::<bool>(),
        pieces in prop::collection::vec(prop::sample::select(vec![
            " a", " b", " c", " gnd", " a", " b", " c", "d", " ", " ", ",", " ,", "(", ")", " (", ") ", "=", " w=1", " w=2", " k={1 + 2}", " params:", "\"", "'",
            "{", "}", " ; e", " // e", " $ e", "$", "\n+", "/", " / ", "*", ":", "1",
        ]), 0..9),
    ) {
        let card = if is_instance { format!("X1 {} s", pieces.concat()) } else { format!(".subckt s{}", pieces.concat()) };
        if check(card.as_bytes(), Role::Circuit, "the text").is_ok() {
            // Written without the code under test.
            let lines: Vec<&str> = card.split("\n+").map(|line| {
                let ends = [line.find(';'), line.find("//"), line.find(" $"), line.find(",$")];
                &line[..ends.into_iter().flatten().min().unwrap_or(line.len())]
            }).collect();
            let joined = lines.join(" ");
            let before = joined.split('=').next().unwrap_or_default().trim_end();
            let end = if joined.contains('=') { before.rfind([' ', '\t', ',']).unwrap_or(0) } else { before.len() };
            let written = before[..end].replace("params:", " ").replace(['(', ')', ',', '"'], " ");
            let written: Vec<_> = written.split_ascii_whitespace().skip(1).collect();

            let mut lower = String::new();
            each_card_of(card.as_bytes(), "the text", without_comment, |card| {
                lower = card.to_ascii_lowercase();
                Ok(())
            }).unwrap();
            let found: Vec<_> = names(split_head(&lower).1).map(|name| name.replace(['(', ')'], " ")).collect();
            let words = found.join(" ");
            prop_assert_eq!(words.split_ascii_whitespace().collect::<Vec<_>>(), written, "{:?}", card);
            if let Some(names) = read_by_netlist(&card) {
                prop_assert_eq!(names, found, "{:?}", card);
            }
        }
    }
}
