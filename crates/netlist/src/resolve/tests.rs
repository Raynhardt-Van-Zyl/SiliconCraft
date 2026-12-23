use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;
use std::time::Instant;

use proptest::prelude::*;

use super::*;
use crate::{Dialect, Directive, flatten, parse, write};

fn netlist(text: &str) -> Netlist {
    parse(&format!("title\n{text}"), Dialect::Ngspice).unwrap()
}

/// The cards after resolving, without the title and the end.
#[track_caller]
fn resolves(text: &str, expected: &[&str]) {
    let resolved = resolve_parameters(&netlist(text)).unwrap_or_else(|refusal| panic!("{text}\n{refusal}"));
    let written = write(&resolved, Dialect::Ngspice).unwrap();
    let cards: Vec<_> = written.lines().filter(|line| !matches!(*line, "title" | ".end") && !line.starts_with(".ends")).collect();
    assert_eq!(cards, expected, "{text}");
    assert_eq!(resolve_parameters(&resolved).as_ref(), Ok(&resolved), "{text}");
}

#[track_caller]
fn refused(text: &str, reason: &str) {
    let refusal = resolve_parameters(&netlist(text)).expect_err(text).to_string();
    assert!(refusal.starts_with("netlist::resolve_parameters ") && refusal.contains(reason), "{text:?} gave {refusal}");
}

#[test]
fn values_in_the_main_circuit_become_numbers() {
    resolves(
        ".param rl=10k n=2\nR1 a b {rl/n}\nR2 a b 1.50k rp w='n*1u' l=n note=rp\nQ1 c b e npn {n}\nX1 a b outside w={n*2u} m=n kind=slow",
        &[
            ".param rl=10k",
            ".param n=2",
            "R1 a b 5000",
            "R2 a b 1.50k rp w=0.000002 l=2 note=rp",
            "Q1 c b e npn 2",
            "X1 a b outside w=0.000004 m=2 kind=slow",
        ],
    );
}

/// An expression is replaced when every instance gives it one value, and otherwise it stays.
#[test]
fn only_what_is_the_same_in_every_instance_is_replaced() {
    let inverter = ".subckt inv a y wn=1u wp={r*wn}\n.param l={2*lmin}\nMN y a 0 0 nch w={wn} l={l}\nMP y a 1 1 pch w={wp} l=l\n.ends\n";
    let text = |instances: &str| format!(".param lmin=50n r=2\n{inverter}{instances}");
    let head = [".param lmin=50n", ".param r=2"];
    let expected = |header: &'static str, widths: [&'static str; 2], instances: &[&'static str]| {
        let mut cards = head.to_vec();
        cards.extend([header, ".param l=0.0000001"]);
        cards.extend(widths);
        cards.extend(instances);
        cards
    };
    let same = ["MN y a 0 0 nch w=0.000001 l=0.0000001", "MP y a 1 1 pch w=0.000002 l=0.0000001"];
    resolves(&text(""), &expected(".subckt inv a y wn=1u wp=0.000002", same, &[]));
    // The same value as the default, however it is written.
    let instances = "X1 a b inv\nX2 b c inv wn={1000n}\nX3 b c inv wp=2u";
    resolves(&text(instances), &expected(".subckt inv a y wn=1u wp=0.000002", same, &["X1 a b inv", "X2 b c inv wn=0.000001", "X3 b c inv wp=2u"]));
    // Another width: the default of `wp` depends on it, and the length does not.
    let differ = ["MN y a 0 0 nch w={wn} l=0.0000001", "MP y a 1 1 pch w={wp} l=0.0000001"];
    resolves(
        &text("X1 a b inv\nX2 b c inv wn={r*1u}"),
        &expected(".subckt inv a y wn=1u wp={r*wn}", differ, &["X1 a b inv", "X2 b c inv wn=0.000002"]),
    );
    let differ = ["MN y a 0 0 nch w=0.000001 l=0.0000001", "MP y a 1 1 pch w={wp} l=0.0000001"];
    resolves(&text("X1 a b inv wp=3u"), &expected(".subckt inv a y wn=1u wp=0.000002", differ, &["X1 a b inv wp=3u"]));
}

#[test]
fn sources_models_and_directives_are_resolved() {
    resolves(
        ".param v=1.8 f=1meg t='1/f' note=v\n.model nch nmos (version=4.8.2 vto={v/4} kind=v mfg=abc)\nV1 a 0 v AC {v} {2*45} PULSE(0 {v} 0 'f/1e15' 1n)\nI1 a 0 1.0m PWL(0 0 {t} {v}) m={1+1}\n.param gear=1\n.dc V1 0 {v} {v/18} V2 {v} 'v+1' {gear}\n.ac dec {5*2} 1 {f}\n.tran {t/1000} {5*t} {2*t} {t/10}\n.save v(a)\n.ic v(a)={v}\n.nodeset v(a)=v\n.temp {30-3}\n.options reltol={1/1000} method=gear gmin=1e-12 num='2*gear'",
        &[
            ".param v=1.8",
            ".param f=1meg",
            ".param t=0.000001",
            ".param note=1.8",
            ".param gear=1",
            ".model nch nmos version=4.8.2 vto=0.45 kind=1.8 mfg=abc",
            "V1 a 0 DC 1.8 AC 1.8 90 PULSE(0 1.8 0 0.000000001 1n)",
            "I1 a 0 DC 1.0m PWL(0 0 0.000001 1.8) m=2",
            ".dc V1 0 1.8 0.1 V2 1.8 2.8 1",
            ".ac dec 10 1 1000000",
            ".tran 0.000000001 0.000005 0.000002 0.0000001",
            ".save v(a)",
            ".ic v(a)=1.8",
            ".nodeset v(a)=1.8",
            ".temp 27",
            ".options reltol=0.001 method=gear gmin=1e-12 num=2",
        ],
    );
    // What differs between instances stays, on every card.
    resolves(
        ".subckt s p a=1 b=2\n.model mod r rsh={a} tc1={b}\nV1 p 0 {a} SIN(0 {b} 1k)\n.ends\nX1 n s\nX2 n s a=3",
        &[".subckt s p a=1 b=2", ".model mod r rsh={a} tc1=2", "V1 p 0 DC {a} SIN(0 2 1k)", "X1 n s", "X2 n s a=3"],
    );
    refused("V1 a 0 {x}", "\"DC value\" of \"V1\" in the main circuit: \"{x}\": \"x\" at character 2 is not defined");
    refused("V1 a 0 PWL(0 0 1n vd)", "\"value of a point\" of \"V1\" in the main circuit: \"vd\"");
    refused("V1 a 0 SIN(0 1 {1/3})", "\"frequency\" of \"V1\" in the main circuit: \"{1/3}\": the result 1/3 has no finite decimal");
    refused(".model mod r rsh={x}", "\"rsh\" of \"mod\" in the main circuit: \"{x}\"");
    // ngspice 42 reads `2*v` on a model as 2, `1+1` as 1 and `-.5*v` as -0.5, and goes on.
    for value in ["2*v", "1+1", "1-v", "-.5*v", "+2/v", "1e1-3"] {
        let reason =
            format!("\"rsh\" of \"mod\" in the main circuit: {value:?}: some simulators read only the number at its start; put it in braces");
        refused(&format!(".param v=4\n.model mod r rsh={value}"), &reason);
        refused(&format!(".subckt s v=4\n.model mod r rsh={value}\n.ends"), "read only the number at its start");
    }
    resolves(
        ".param v=4\n.model mod r rsh=v*2 tc1=-v tc2={2*v} w='1+1' l=-1.5e-3k",
        &[".param v=4", ".model mod r rsh=8 tc1=-4 tc2=8 w=2 l=-1.5e-3k"],
    );
    refused(".tran 1n {x}", "\"stop\" of \".tran\" in the main circuit: \"{x}\"");
    refused(".ic v(out)=vd", "\"out\" of \".ic\" in the main circuit: \"vd\": \"vd\" at character 1 is not defined");
    // A netlist that was not read from a file can have a model version here. It is no number, and stays out of the result.
    let mut source = netlist(".ic v(out)=1");
    source.directives = vec![Directive::InitialConditions(vec![("out".into(), "4.8.2".into())])];
    let refusal = resolve_parameters(&source).expect_err("refused").to_string();
    assert!(refusal.contains("\"out\" of \".ic\" in the main circuit: \"4.8.2\""), "{refusal}");
    refused(".ic v(out)={x}", "\"out\" of \".ic\" in the main circuit: \"{x}\"");
    refused(".options reltol={x}", "\"reltol\" of \".options\" in the main circuit: \"{x}\"");
    refused(".options parhier=global", "the option parhier makes an outer parameter hide an inner one");
    // A model or a source inside a subcircuit can use an outer parameter that one above it hides, as a device can.
    let hidden = |card: &str| format!(".param l=1\n.subckt low p\n{card}\n.ends\n.subckt mid p l=2\nX1 p low\n.ends");
    refused(&hidden(".model mod r rsh={l}"), "subcircuit \"low\" uses \"l\" from outside the subcircuits");
    refused(&hidden("V1 p 0 {l}"), "subcircuit \"low\" uses \"l\" from outside the subcircuits");
}

/// A difference at the top reaches everything below it that depends on it, and nothing else.
#[test]
fn differences_pass_down_the_hierarchy() {
    resolves(
        "\
.subckt low p a=1 b=1
C1 p 0 {a}
C2 p 0 {b}
.ends
.subckt mid p a=1
X1 p low a={a} b={1+0}
.ends
.subckt top p
X1 p mid
X2 p mid a=2
.ends",
        &[".subckt low p a=1 b=1", "C1 p 0 {a}", "C2 p 0 1", ".subckt mid p a=1", "X1 p low a={a} b=1", ".subckt top p", "X1 p mid", "X2 p mid a=2"],
    );
}

/// Whether a multiplier that differs between instances is a whole number is for `flatten` to say.
#[test]
fn a_multiplier_that_differs_stays() {
    let cards = [".subckt low p", "R1 p 0 1", ".subckt mid p n=1", "X1 p low m={n}", "X1 a mid", "X2 a mid n=2"];
    let text = format!("{}\n{}\n.ends\n{}\n{}\n.ends\n{}\n{}", cards[0], cards[1], cards[2], cards[3], cards[4], cards[5]);
    resolves(&text, &cards);
}

/// Words, and numbers that are no exact decimals, are handed on under the name of their parameter.
#[test]
fn words_and_numbers_outside_the_limits_stay_as_they_are_written() {
    let cards = [".subckt s p kind=nch.1 q=1.6e-49", "R1 p 0 1 note=kind x={q} y=nch", "X1 p outside kind=kind"];
    resolves(&(cards.join("\n") + "\n.ends"), &cards);
    refused(".param q=1.6e-49 e={2*q}", "\"{2*q}\": \"1.6e-49\" is out of range");
    refused(".subckt s p kind=nch\nR1 p 0 {2*kind}\n.ends", "\"R1\" in subcircuit \"s\": \"{2*kind}\": a parameter in it is the word \"nch\"");
    refused(".subckt s p kind=nch\nR1 p 0 1 w=kind\n.ends", "\"w\" of \"R1\" in subcircuit \"s\": \"kind\": a parameter in it is the word \"nch\"");
}

/// Any number of parameters may be calculated from one long number, and each keeps its own refusal.
#[test]
fn a_refusal_quotes_only_the_start_of_a_long_number() {
    let digits = "1".repeat(10_000);
    let handed_on = format!(".param q={digits}\n.subckt s p\n.param e={{2*q}}\nR1 p 0 {{e}}\n.ends");
    for text in [format!(".param q={digits} e={{2*q}}"), format!(".param e={{2*{digits}}}"), format!(".param e={{2*{digits}x}}"), handed_on.clone()] {
        let refusal = resolve_parameters(&netlist(&text)).expect_err("refused").to_string();
        assert!(refusal.len() < 400 && refusal.contains("\"e\" in ") && refusal.contains("\"1111"), "{refusal}");
    }
    let refusal = flatten(&netlist(&handed_on), "s").expect_err("refused").to_string();
    assert!(refusal.len() < 400 && refusal.contains("is out of range"), "{refusal}");
}

/// The number that replaces the name of a parameter must not change which words an instance can give.
#[test]
fn a_replaced_default_takes_the_same_words() -> Result<()> {
    let text = |defaults: &str| format!(".param wu=1u\n.subckt s p {defaults}\nR1 p 0 1 note={{wn}}\n.ends\n.subckt top\nX1 a s wn=wnn\n.ends");
    refused(&text("wn=wu"), "\"wnn\" is not a number, and the default in subcircuit \"s\" is one");
    refused(&text("w=1u wn=w"), "\"wnn\" is not a number, and the default in subcircuit \"s\" is one");
    let words = netlist(&text("wn=w w=nch"));
    assert_eq!(resolve_parameters(&words)?, words);
    Ok(())
}

#[test]
fn a_misspelt_name_is_refused_wherever_a_number_belongs() {
    let undefined = "is not defined";
    refused(".param a=b", "the parameter \"a\" in the main circuit: \"b\": \"b\" at character 1 is not defined");
    refused("R1 a b {x}", "\"R1\" in the main circuit: \"{x}\": \"x\" at character 2 is not defined");
    refused("M1 d g s b nch W=wnn", undefined);
    refused("M1 d g s b nch nf=two", undefined);
    refused("X1 a s m=k", undefined);
    refused("X1 a s w={k}", undefined);
    refused("X1 a s w=2*k", undefined);
    refused(".subckt s p\n.param a={b}\n.ends\n.subckt t p\n.param b=1\n.ends", "the parameter \"a\" in subcircuit \"s\"");
    // Nothing outside a subcircuit sees what it defines.
    refused(".subckt s p b=1\n.param c=1\n.ends\nR1 a b {c}", undefined);
    refused(".subckt s p b=1\n.param c=1\n.ends\nR1 a b {b}", undefined);
}

#[test]
fn definitions_that_depend_on_themselves_are_refused_with_the_cycle() {
    refused(".param a={a+1}", "the parameter \"a\" in the main circuit depends on itself: \"a\" -> \"a\"");
    refused(".param a={b} b={2*C} c='A' d=1", "\"a\" -> \"b\" -> \"c\" -> \"a\"");
    refused(".subckt s p w={w}\n.ends\n.param w=1", "the parameter \"w\" in subcircuit \"s\" depends on itself: \"w\" -> \"w\"");
    refused(".subckt s p w={x}\n.param x={w}\n.ends\nX1 a s w=1", "\"w\" -> \"x\" -> \"w\"");
    let ring: String = (0..1000).map(|at| format!(".param a{at}={{a{}}}\n", (at + 1) % 1000)).collect();
    refused(&ring, "\"a7\" -> 992 more -> \"a0\"");
    refused(".subckt a\nX1 b\n.ends\n.subckt b\nX1 a\n.ends", "contains itself");
}

/// A netlist built in code can break rules that `parse` checks.
#[test]
fn names_that_cannot_be_told_apart_are_refused() {
    let pair = |name: &str| (name.to_owned(), "1".to_owned());
    let refusal = |netlist: Netlist| resolve_parameters(&netlist).unwrap_err().to_string();
    assert!(refusal(Netlist { parameters: vec![pair("a"), pair("A")], ..Netlist::default() }).contains("is defined twice"));
    let circuit = Subcircuit { name: "s".into(), parameters: vec![pair("a")], local_parameters: vec![pair("a")], ..Subcircuit::default() };
    assert!(refusal(Netlist { subcircuits: vec![circuit], ..Netlist::default() }).contains("\"a\" in subcircuit \"s\" is defined twice"));
    let circuit = Subcircuit { name: "s".into(), ..Subcircuit::default() };
    assert!(refusal(Netlist { subcircuits: vec![circuit.clone(), circuit], ..Netlist::default() }).contains("subcircuit \"s\" is defined twice"));
    let mut twice = netlist("R1 a b 1 w=1");
    twice.devices[0].parameters.push(pair("W"));
    assert!(refusal(twice).contains("\"W\" of \"R1\" in the main circuit is given twice"));
    refused(".subckt s p a.b=1\n.ends", "\"a.b\" in subcircuit \"s\": the name is not made of letters");
}

#[test]
fn a_model_that_may_be_a_value_is_refused() {
    for card in ["R1 a b rval", "C1 a b RVAL", "L1 a b k*rval", "R1 a b rval w=1"] {
        refused(&format!(".param rval=1k\n{card}"), "could also be a value, because \"");
    }
    resolves(
        ".param rval=1k\nR1 a b 5 rval\nM1 d g s b rval\nR2 a b rvalue",
        &[".param rval=1k", "R1 a b 5 rval", "M1 d g s b rval", "R2 a b rvalue"],
    );
}

#[test]
fn instances_set_only_what_a_subckt_card_declares() {
    let s = ".subckt s p w=1\n.param l=1\n.ends\n";
    refused(&format!("{s}X1 a s x=1"), "\"x\" of \"X1\" in the main circuit: subcircuit \"s\" has no such parameter");
    refused(&format!("{s}X1 a s l=2"), "subcircuit \"s\" sets it with .param");
    let word = "\"w\" of \"X1\" in the main circuit: \"wnn\": \"wnn\" is not a number, and the default in subcircuit \"s\" is one";
    refused(&format!("{s}X1 a s w=wnn"), word);
    refused(".param n=1\n.subckt s p w={n*2}\n.ends\nX1 a s w=wnn", word);
    resolves(".subckt s p w=nch\n.ends\nX1 a s w=wnn\nX2 a s w=5", &[".subckt s p w=nch", "X1 a s w=wnn", "X2 a s w=5"]);
    refused(".subckt s p m=1\n.ends\nX1 a s m=2", "both the multiplier of the instance and a parameter");
    refused(".subckt s p\n.ends\nX1 a s m=0", "a whole number above zero");
    refused(".subckt s p\n.ends\nX1 a s m={3/2}", "a whole number above zero");
}

/// Some simulators would show `low` the `l` of `mid`, and others the outermost one.
#[test]
fn a_name_that_could_come_from_a_calling_circuit_is_refused() {
    let low = ".param l=1\n.subckt low p\nR1 p 0 {l}\n.ends\n";
    let between = ".subckt between p\nX1 p low\n.ends\n";
    let captured = "subcircuit \"low\" uses \"l\" from outside the subcircuits, but one that contains it has its own \"l\"";
    refused(&format!("{low}.subckt mid p L=2\nX1 p low\n.ends"), captured);
    refused(&format!("{low}{between}.subckt mid p\n.param l=2\nX1 p between\n.ends"), captured);
    // Beside or below it, the other `l` cannot be meant.
    let beside = ".subckt beside p l=3\nR1 p 0 {l}\n.ends\n.subckt mid p\nX1 p low\nX2 p beside\n.ends";
    assert!(resolve_parameters(&netlist(&format!("{low}{beside}"))).is_ok());
    let own = ".param l=1\n.subckt low p l=1\nR1 p 0 {l}\n.ends\n.subckt mid p l=2\nX1 p low l={l}\n.ends";
    assert!(resolve_parameters(&netlist(own)).is_ok());

    refused(".param m=1\n.subckt s p\nR1 p 0 {m}\n.ends", "some simulators give it the multiplier of its instance");

    // More names than one pass over the hierarchy takes.
    let mut text = String::from(".subckt low p\n");
    (0..200).for_each(|at| writeln!(text, "R{at} p 0 {{g{at}}}").unwrap());
    text += ".ends\n.subckt mid p g199=1\nX1 p low\n.ends\n.subckt other p\n";
    (0..200).for_each(|at| writeln!(text, ".param g{at}=1").unwrap());
    text += ".ends\n";
    (0..200).for_each(|at| writeln!(text, ".param g{at}=1").unwrap());
    refused(&text, "uses \"g199\" from outside");
}

#[test]
fn long_chains_neither_recurse_nor_repeat_a_fault() -> Result<()> {
    let chain = |last: &str| {
        let mut text: String = (0..50_000).map(|at| format!(".param a{at}={{a{}+1}}\n", at + 1)).collect();
        writeln!(text, ".param a50000={last}").unwrap();
        netlist(&text)
    };
    assert_eq!(resolve_parameters(&chain("1"))?.parameters[0].1, "50001");
    let refusal = resolve_parameters(&chain("{1/0}")).expect_err("refused").to_string();
    assert!(refusal.contains("the parameter \"a50000\"") && refusal.len() < 300, "{refusal}");

    // Every definition closes a cycle with the first one.
    let text: String = (0..50_000).map(|at| format!(".param a{at}={{a{}+a0}}\n", at + 1)).collect();
    refused(&(text + ".param a50000=1"), "depends on itself");
    Ok(())
}

/// A name that the subcircuit has too is refused if that changes the value, as in `flatten`. If that differs between
/// instances, the value keeps its text and `flatten` decides.
#[test]
fn a_name_that_the_subcircuit_has_too_is_refused_or_kept() {
    let s = ".subckt s p a=1 b=1\n.param c={3*a}\n.ends\n";
    let reason = "\"b\" of \"X1\" in the main circuit: \"{2*a}\": subcircuit \"s\" has \"a\" too and ngspice 42 may take that, so the value is 10 or 2; \
        use a name that the subcircuit does not have, such as a_outer after .param a_outer={a}";
    refused(&format!("{s}.param a=5\nX1 p s b={{2*a}}"), reason);
    refused(&format!("{s}.param c=5\nX1 p s b=c"), "so the value is 5 or 3");
    resolves(
        &format!("{s}.param a=5\nX1 p s a=a b={{2*a}}\nX2 p s a={{2*a}}"),
        &[".param a=5", ".subckt s p a=1 b=1", ".param c={3*a}", "X1 p s a=5 b=10", "X2 p s a=10"],
    );
    // In `mid` the value of `a` differs between instances, so that of `b` does too. That of `d` is always 1 here, and
    // in `s` it is 1 or 2.
    let mid = ".subckt mid p a=1 d=1\nX1 p s b={2*a}\nX2 p s b=d a={d+0*a}\n.ends\n.subckt s p a=1 b=1 d=1\n.ends\n";
    resolves(
        &format!("{mid}X1 p mid\nX2 p mid a=2"),
        &[".subckt mid p a=1 d=1", "X1 p s b={2*a}", "X2 p s b=1 a={d+0*a}", ".subckt s p a=1 b=1 d=1", "X1 p mid", "X2 p mid a=2"],
    );
    let nested = ".subckt mid p a=1 d=1\nX1 p s b=d d={a}\n.ends\n.subckt s p b=1 d=1\n.ends\n";
    resolves(
        &format!("{nested}X1 p mid\nX2 p mid a=2"),
        &[".subckt mid p a=1 d=1", "X1 p s b=d d={a}", ".subckt s p b=1 d=1", "X1 p mid", "X2 p mid a=2"],
    );
    let netlist = netlist(&format!("{nested}X1 p mid\nX2 p mid a=2\n.subckt top p\nX1 p mid a=2\n.ends"));
    let resolved = resolve_parameters(&netlist).unwrap();
    assert!(flatten(&resolved, "mid").is_ok());
    assert!(flatten(&resolved, "top").is_err_and(|refusal| refusal.to_string().contains("so the value is 1 or 2")));
}

/// Of a subcircuit in an included file only the parameters are known that the instance gives.
#[test]
fn an_instance_of_an_unknown_subcircuit_has_the_parameters_it_gives() {
    refused(".param w=5 l=1\nX1 p nfet w={2*w} l={w}", "subcircuit \"nfet\" has \"w\" too and ngspice 42 may take that, so the value is 5 or 10");
    resolves(".param w=5 l=1\nX1 p nfet w={2*l} l={l+0*w}", &[".param w=5", ".param l=1", "X1 p nfet w=2 l=1"]);
    refused(
        ".param m=2\nX1 p nfet w={m}\nX2 p nfet m=1",
        "has \"m\" too, where m is 1 because \"X2\" of \"nfet\" has an m, and ngspice 42 may take that, so the value is 2 or 1",
    );
    resolves(".param m=2\nX1 p nfet w={m}", &[".param m=2", "X1 p nfet w=2"]);
}

#[test]
fn comparing_the_readings_has_a_limit() {
    let within = |text: &str, budget: usize| resolve_within(&netlist(text), budget).map(drop).map_err(|refusal| refusal.to_string());
    // Each of the two parameters of `s` counts by its text and its steps, and so does each reading of a value.
    for (card, place, work) in
        [("b={a}", "the main circuit", 2 * 9), ("b={0*b*a}", "the main circuit", 2 * 9), ("b={0*a}", "subcircuit \"mid\"", 2 * 9 + 5 + 8 * 4)]
    {
        let text =
            if place.starts_with("sub") { format!(".subckt mid p a=2\nX1 p s {card}\n.ends") } else { format!(".param a=1 b=1\nX1 p s {card}") };
        let text = text + "\n.subckt s p b=1 a=1\n.ends";
        assert_eq!(within(&text, work), Ok(()), "{card}");
        let least = work - 1;
        let reason = format!(
            "instance \"X1\" in {place}: comparing what the names on the instances up to this one can mean takes more than {least} characters and steps"
        );
        assert!(within(&text, least).is_err_and(|refusal| refusal.contains(&reason)), "{card}: {reason}");
    }
    // Each step of an expression with `MIL` is worked out twice.
    let mil = ".param a=5\nX1 p s b={a}\n.subckt s p b=1 a={5mil/1mil}\n.ends";
    let work = 9 + "{5mil/1mil}".len() + 8 * (1 + 2 * 3);
    assert!(within(mil, work).is_ok() && within(mil, work - 1).is_err());
}

/// Whether a subcircuit has a parameter `m` is found out once. Looking for it at each instance took 10 s for a file of
/// 2 MB with 100,000 instances and as many parameters.
#[test]
fn many_instances_of_many_parameters_take_time_in_proportion() {
    const COUNT: usize = 60_000;
    let take = |instances: usize, parameters: usize| {
        let mut source = netlist("X1 p s\n.subckt s p\n.ends");
        source.instances = (0..instances).map(|at| SubcircuitInstance { name: format!("X{at}"), ..source.instances[0].clone() }).collect();
        source.subcircuits[0].parameters = (0..parameters).map(|at| (format!("p{at}"), "1".into())).collect();
        let start = Instant::now();
        assert!(resolve_parameters(&source).is_ok());
        start.elapsed()
    };
    // Something else on the computer can slow one attempt down.
    let is_proportional = || take(COUNT, COUNT) < 4 * (take(COUNT, 1) + take(1, COUNT));
    assert!((0..3).any(|_| is_proportional()));
}

/// The main circuit has values on every kind of card. Only a plain number on a device, a model or a directive has one
/// meaning.
#[test]
fn mil_is_refused_where_simulators_differ() {
    let kept = ["R1 a b 5mil", "M1 d g s b nch l=5mil", ".model nch nmos tox=5mil", ".tran 1mil 5mil", ".param w={5mil/1mil}"];
    for card in kept {
        assert!(resolve_parameters(&netlist(card)).is_ok(), "{card}");
    }
    let both = "so the value is 0.000127 or 0.005; write the number without MIL";
    for card in [
        ".param w=5mil",
        ".param w={5mil}",
        "X1 a s w=5MIL",
        "R1 a b {5mil}",
        "M1 d g s b nch l='5mil'",
        ".tran 1m {5mil}",
        ".subckt s w=5mil\n.ends",
    ] {
        refused(card, both);
    }
    refused(".param w={1/(1mil-1m)}", "or none; write the number");
    refused(".param w={1mil*3/7*7}", "so the value is 0.0000762 or 0.003;");
    refused(".param w=1e-40mil", "so the value is out of range or out of range;");
}

/// Integers and the names of parameters that the circuit of the text sees.
#[derive(Debug, Clone)]
enum Tree {
    Number(i64),
    Name(usize),
    Binary(char, Box<Tree>, Box<Tree>),
}

impl Tree {
    /// The expression in full parentheses. `names` has the parameters it may use.
    fn text(&self, names: &[&str]) -> String {
        match self {
            Self::Number(number) => number.to_string(),
            Self::Name(at) => names[at % names.len()].to_owned(),
            Self::Binary(operator, a, b) => format!("({}{operator}{})", a.text(names), b.text(names)),
        }
    }

    fn value(&self, names: &[&str], values: &BTreeMap<&str, i128>) -> i128 {
        match self {
            Self::Number(number) => i128::from(*number),
            Self::Name(at) => values[names[at % names.len()]],
            Self::Binary(operator, a, b) => {
                let (a, b) = (a.value(names, values), b.value(names, values));
                match operator {
                    '+' => a + b,
                    '-' => a - b,
                    _ => a * b,
                }
            }
        }
    }
}

fn trees() -> impl Strategy<Value = Tree> {
    let leaf = prop_oneof![1 => (0_i64..4).prop_map(Tree::Number), 2 => (0_usize..60).prop_map(Tree::Name)];
    leaf.prop_recursive(2, 4, 2, |inner| {
        // One factor is a small number, so that no value outgrows the oracle.
        let product = (inner.clone(), -3_i64..4).prop_map(|(a, b)| Tree::Binary('*', a.into(), Tree::Number(b).into()));
        let sum = (prop::sample::select(vec!['+', '-']), inner.clone(), inner);
        prop_oneof![product, sum.prop_map(|(operator, a, b)| Tree::Binary(operator, a.into(), b.into()))]
    })
}

/// What the definitions and cards of a circuit may use.
const GLOBAL: &[&str] = &["g"];
const FIRST: &[&str] = &["a", "g"];
const SEEN: &[&str] = &["a", "b", "c", "g"];

/// An instance: how many levels below it is, what it gives `a` and `b`, and its multiplier.
type Instance = (usize, Option<Tree>, Option<Tree>, Option<i64>);

/// One subcircuit: `a` depends on what is outside, `b` on `a` too, and `c` on both.
#[derive(Debug, Clone)]
struct Level {
    definitions: [Tree; 3],
    value: Tree,
    multiplier: Option<Tree>,
    instances: Vec<Instance>,
}

const LEVELS: usize = 4;

fn levels() -> impl Strategy<Value = Vec<Level>> {
    let instance = (1..LEVELS, prop::option::of(trees()), prop::option::of(trees()), prop::option::of(1_i64..4));
    let level = ([trees(), trees(), trees()], trees(), prop::option::of(trees()), prop::collection::vec(instance, 0..3));
    let level = level.prop_map(|(definitions, value, multiplier, instances)| Level { definitions, value, multiplier, instances });
    prop::collection::vec(level, LEVELS)
}

/// What the values of an instance may use: any name, or only those that mean the same to every simulator.
const CERTAIN: [&[&str]; 2] = [&["a", "g"], &["b", "g"]];

/// The levels as text, with every definition before the ones it uses. `given` has the names that the values for `a` and
/// `b` may use.
fn hierarchy(levels: &[Level], given: [&[&str]; 2], global: &Tree) -> String {
    let mut text = String::new();
    for (at, Level { definitions: [a, b, c], value, multiplier, instances }) in levels.iter().enumerate() {
        writeln!(text, ".subckt s{at} p b={{{}}} a='{}'", b.text(FIRST), a.text(GLOBAL)).unwrap();
        writeln!(text, "C1 p 0 {{{}}}{}", value.text(SEEN), multiplier.iter().map(|m| format!(" m={{{}}}", m.text(SEEN))).collect::<String>())
            .unwrap();
        writeln!(text, "V1 p 0 {{{}}} PWL(0 c 1 {{{}}})\n.model mod r (rsh={{{}}})", value.text(SEEN), a.text(SEEN), value.text(SEEN)).unwrap();
        writeln!(text, ".param c={{{}}}", c.text(&["a", "b", "g"])).unwrap();
        for (number, (step, a, b, m)) in instances.iter().enumerate().filter(|(_, (step, ..))| at + step < LEVELS) {
            let [a, b] = [("a", a, given[0]), ("b", b, given[1])]
                .map(|(name, tree, names)| tree.iter().map(|tree| format!(" {name}={{{}}}", tree.text(names))).collect::<String>());
            let m = m.iter().map(|m| format!(" m={m}")).collect::<String>();
            writeln!(text, "X{number} p s{}{b}{m}{a}", at + step).unwrap();
        }
        text += ".ends\n";
    }
    text + &format!(".param g={{{}}}\n", global.text(&["h"])) + ".param h=3\n"
}

/// The oracle: walks the hierarchy with the names of each value taken from every circuit they could be from, and with
/// multipliers that multiply or replace each other.
struct Walk<'l> {
    levels: &'l [Level],
    given: [&'l [&'l str]; 2],
    global: i128,
    /// The levels with an `m` in ngspice 42, for each order of the cards that gives others.
    multiplied: BTreeSet<BTreeSet<usize>>,
    /// The value and the multiplier of every capacitor, as the crate documentation has them.
    found: BTreeMap<String, [i128; 2]>,
    /// Whether some value on an instance, and some multiplier, has another reading.
    is_ambiguous: [bool; 2],
}

impl Walk<'_> {
    /// Flatten this level.
    fn from<'l>(levels: &'l [Level], given: [&'l [&'l str]; 2], global: i128, top: usize) -> Walk<'l> {
        let inside = |at: usize| levels[at].instances.iter().filter_map(move |(step, .., m)| Some((at + step, *m)).filter(|(at, _)| *at < LEVELS));
        let mut used = BTreeSet::from([top]);
        for at in top..LEVELS {
            if used.contains(&at) {
                used.extend(inside(at).map(|(at, _)| at));
            }
        }
        // ngspice reads the instances in the order of the cards. One with an `m` gives an `m` to its circuit, and that to
        // all the instances in there. Those it has already read do not count any more.
        let mut orders = vec![Vec::new()];
        for at in used {
            orders = orders
                .iter()
                .flat_map(|order| (0..=order.len()).map(move |place| (order, place)))
                .map(|(order, place)| {
                    let mut order: Vec<usize> = order.clone();
                    order.insert(place, at);
                    order
                })
                .collect();
        }
        let read = |order: Vec<usize>| {
            let mut multiplied = BTreeSet::new();
            for at in order {
                let is_multiplied = multiplied.contains(&at);
                multiplied.extend(inside(at).filter(|(_, m)| is_multiplied || m.is_some()).map(|(at, _)| at));
            }
            multiplied
        };
        let multiplied: BTreeSet<_> = orders.into_iter().map(read).collect();
        let kept = vec![None; multiplied.len()];
        let mut walk = Walk { levels, given, global, multiplied, found: BTreeMap::new(), is_ambiguous: [false; 2] };
        let values = walk.values(top, [None, None]);
        walk.place(top, &values, 1, &kept, "");
        walk
    }

    fn values(&self, at: usize, given: [Option<i128>; 2]) -> BTreeMap<&'static str, i128> {
        let [a, b, c] = &self.levels[at].definitions;
        let mut values = BTreeMap::from([("g", self.global)]);
        values.insert("a", given[0].unwrap_or_else(|| a.value(GLOBAL, &values)));
        values.insert("b", given[1].unwrap_or_else(|| b.value(FIRST, &values)));
        values.insert("c", c.value(&["a", "b", "g"], &values));
        values
    }

    fn place(&mut self, at: usize, values: &BTreeMap<&'static str, i128>, copies: i128, replacements: &[Option<i128>], path: &str) {
        let levels = self.levels;
        let Level { value, multiplier, instances, .. } = &levels[at];
        let own = multiplier.as_ref().map_or(1, |m| m.value(SEEN, values));
        self.is_ambiguous[1] |= replacements.iter().any(|replacement| own * copies != replacement.unwrap_or(own));
        self.found.insert(format!("C.{path}C1").replace("C.C1", "C1"), [value.value(SEEN, values), own * copies]);
        for (number, (step, a, b, m)) in instances.iter().enumerate().filter(|(_, (step, ..))| at + step < LEVELS) {
            let names = self.given;
            let given = [0, 1].map(|at| [a, b][at].as_ref().map(|tree| tree.value(names[at], values)));
            let inner = self.values(at + step, given);
            for (own, tree) in [a, b].into_iter().enumerate() {
                // Each name but its own can be that of either circuit.
                for choice in 0..8 {
                    let mut mixed = values.clone();
                    let taken = ["a", "b", "c"].into_iter().enumerate().filter(|(at, _)| *at != own && choice >> at & 1 == 1);
                    mixed.extend(taken.map(|(_, name)| (name, inner[name])));
                    self.is_ambiguous[0] |= tree.as_ref().map(|tree| tree.value(names[own], &mixed)) != given[own];
                }
            }
            let m = m.map(i128::from);
            let replace = |(replacement, multiplied): (&Option<i128>, &BTreeSet<usize>)| {
                multiplied.contains(&(at + step)).then(|| replacement.or(m).unwrap_or(1))
            };
            let replacements: Vec<_> = replacements.iter().zip(&self.multiplied).map(replace).collect();
            self.place(at + step, &inner, copies * m.unwrap_or(1), &replacements, &format!("{path}X{number}."));
        }
    }
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(1000))]

    /// Every device in every instance has the value that walking the hierarchy gives it, or the hierarchy is refused
    /// because there is a second reading that gives another one. Resolving first changes nothing.
    #[test]
    fn flattening_gives_each_instance_its_own_values(
        mut levels in levels(), global in trees(), is_certain in prop::bool::weighted(0.7), multipliers in 0..3
    ) {
        // Most hierarchies in which everything goes are refused.
        for level in &mut levels {
            if multipliers != 0 {
                level.multiplier = None;
            }
            if multipliers != 1 {
                level.instances.iter_mut().for_each(|(.., m)| *m = None);
            }
        }
        let given = if is_certain { CERTAIN } else { [SEEN; 2] };
        let netlist = netlist(&hierarchy(&levels, given, &global));
        let global = global.value(&["h"], &BTreeMap::from([("h", 3)]));
        let walks = [0, 1, 2, 3].map(|top| Walk::from(&levels, given, global, top));
        for (top, walk) in walks.iter().enumerate() {
            let flat = flatten(&netlist, &format!("s{top}"));
            prop_assert_eq!(flat.is_err(), walk.is_ambiguous != [false; 2], "s{}: {:?}", top, flat);
        }
        // It looks only at values, and it sees each of them with the defaults of the circuit that it is in.
        let resolved = resolve_parameters(&netlist);
        prop_assert!(resolved.is_ok() || walks.iter().any(|walk| walk.is_ambiguous[0]), "{:?}", resolved);
        if let Ok(resolved) = &resolved {
            for top in ["s0", "s1", "s2", "s3"] {
                prop_assert_eq!(flatten(resolved, top).ok(), flatten(&netlist, top).ok());
            }
            prop_assert_eq!(&resolve_parameters(resolved)?, resolved);
            prop_assert_eq!(&parse(&write(resolved, Dialect::Ngspice)?, Dialect::Ngspice)?, resolved);
        }

        let Ok(flat) = flatten(&netlist, "s0") else { return Ok(()) };
        let (sources, capacitors): (Vec<_>, Vec<_>) = flat.devices.iter().partition(|device| device.element == 'V');
        // The source and the model beside each capacitor have the same expression.
        let place = |name: &str, own: &str| {
            let path = name.strip_suffix(own).unwrap();
            path.strip_prefix(&format!("{}.", &own[..1])).unwrap_or(path).to_owned()
        };
        let mut values = [BTreeMap::new(), BTreeMap::new(), BTreeMap::new()];
        for device in &capacitors {
            values[0].insert(place(&device.name, "C1"), device.value.clone().unwrap());
        }
        for source in &sources {
            values[1].insert(place(&source.name, "V1"), source.stimulus.clone().unwrap().dc.unwrap());
        }
        for model in &flat.models {
            values[2].insert(place(&model.name, "mod"), model.parameters[0].1.clone());
        }
        prop_assert_eq!(&values[1], &values[0]);
        prop_assert_eq!(&values[2], &values[0]);
        let found = capacitors.iter().map(|device| {
            let number = |text: &str| text.parse::<i128>().unwrap();
            let m = device.parameters.iter().find(|(name, _)| name == "m").map_or(1, |(_, m)| number(m));
            (device.name.clone(), [number(device.value.as_deref().unwrap()), m])
        });
        prop_assert_eq!(&found.collect::<BTreeMap<_, _>>(), &walks[0].found);
        prop_assert!(flat.parameters.is_empty() && flat.local_parameters.is_empty() && flat.instances.is_empty());
    }
}
