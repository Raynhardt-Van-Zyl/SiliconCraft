use proptest::prelude::*;
use siliconcraft_netlist::{Dialect, Netlist, Subcircuit, flatten, parse};

use super::*;

fn text<'a>(cards: &'a str, place: &'a str) -> Text<'a> {
    Text { bytes: cards.as_bytes(), section: None, place }
}

fn refusal(texts: &[Text<'_>]) -> Option<String> {
    refuse_ground_ports(texts).err().map(|refusal| refusal.to_string())
}

const INVERTER: &str = ".subckt inv a y VDD GND\nMn y a GND gnd nch\n.ends\n";

#[test]
fn only_a_ground_port_on_another_net_is_refused() {
    for cards in [
        "X1 a y vdd 0 inv",
        "X1 a y vdd Gnd INV m=2",
        "Xgnd vss vss vss gnd inv",
        // A port is the ground if everything that places its subcircuit says so.
        ".subckt two a y vdd vss\nX1 a n vdd vss inv\nX2 n y vdd vss inv\n.ends\nX1 a y vdd gnd two\nX2 b z vdd 0 two",
        // Nothing places the subcircuit that has another net on the port of `two`.
        ".subckt two a y vdd vss\nX1 a y vdd vss inv\n.ends\n.subckt unused a y vdd\nX1 a y vdd n two\n.ends\nX1 a y vdd 0 two",
        // Nothing places this one.
        ".subckt unused a y vdd vss\nX1 a y vdd vss inv\n.ends\nX1 a y vdd 0 inv",
        // The subcircuit is not known, or has another port there.
        "X1 a y vdd vss other",
        "X1 a gnd vss 0 inv",
    ] {
        assert_eq!(refusal(&[text(&format!("{INVERTER}{cards}"), "the netlist")]), None, "{cards}");
    }
    for (cards, line, port) in [
        ("X1 a y vdd VSS inv", 4, "\"X1 a y vdd VSS inv\" connects \"vss\" to the port \"gnd\" of \"inv\""),
        ("X1 a y vdd gnd inv\nX2 a y vdd gnd! inv w=1 l = 2", 5, "connects \"gnd!\""),
        ("X1 (a y vdd vss) inv params: w=1", 4, "connects \"vss\""),
        ("X1 a y\n* a note\n+ vdd vss\n+ inv params:", 4, "connects \"vss\""),
        ("X1 a y vdd vss inv w,=2", 4, "connects \"vss\""),
        // The name of the instance ends at the first bracket or comma as well.
        ("X1,a y vdd vss inv", 4, "connects \"vss\""),
        ("X1( a y vdd vss ) inv", 4, "connects \"vss\""),
        ("X1(a y vdd vss) inv", 4, "connects \"vss\""),
        (
            ".subckt two a y vdd vss\nX1 a y vdd vss inv\n.ends\nX1 a y vdd gnd two\nX2 a y vdd vee two",
            5,
            "connects \"vss\" to the port \"gnd\" of \"inv\"",
        ),
        // The outer port is the reason. What is inside has the ground as it says.
        (".subckt two a y vdd gnd\nX1 a y vdd gnd inv\n.ends\nX1 a y vdd vss two", 7, "connects \"vss\" to the port \"gnd\" of \"two\""),
        (".subckt zero a 0\nR1 a 0 1\n.ends\nX1 a vss zero", 7, "connects \"vss\" to the port \"0\" of \"zero\""),
        // A comma ends the port in front of the first parameter as well.
        (".subckt load p gnd,w=1\nR1 p gnd 1\n.ends\nX1 p vss load", 7, "connects \"vss\" to the port \"gnd\" of \"load\""),
        (".subckt load (p gnd),w = 1\nR1 p gnd 1\n.ends\nX1 p vss load", 7, "connects \"vss\" to the port \"gnd\" of \"load\""),
        // One subcircuit inside another, and one that places itself.
        (".subckt two a y vdd vss\n.subckt in a gnd\nR1 a gnd 1\n.ends\nX1 a vss in\n.ends\nX1 a y vdd vss two", 8, "of \"in\""),
        (".subckt loop a gnd\nX1 a b loop\n.ends\nX1 a 0 loop", 5, "connects \"b\""),
    ] {
        let found = refusal(&[text(&format!("{INVERTER}{cards}"), "the netlist")]).expect(cards);
        assert!(found.starts_with("adapters::run_ngspice ") && found.contains(&format!(": line {line} of the netlist: ")), "{found}");
        assert!(
            found.contains(port) && found.ends_with("ngspice 42 connects a port of that name to the ground and ignores the net; rename the port"),
            "{found}"
        );
    }
}

/// ngspice 42 leaves out what follows `;`, `//`, and a `$` after a blank or a comma, on each line before it joins them. The
/// cards that have a comment here connect `vss` to the port as well.
#[test]
fn a_comment_at_the_end_of_a_line_hides_no_connection() {
    for cards in [
        "X1 a y vdd vss inv ; the first stage",
        "X1 a y vdd vss inv;note",
        "X1 a y vdd vss inv // w=1 in the layout",
        "X1 a y vdd vss inv $ note",
        "X1 a y vdd vss inv\t$note",
        "X1 a y vdd vss inv m=2 ; m = 3",
        "X1 a y ; the supplies follow\n+ vdd vss $ both\n+ inv // note",
    ] {
        let found = refusal(&[text(&format!("{INVERTER}{cards}"), "the netlist")]).expect(cards);
        assert!(found.contains("connects \"vss\" to the port \"gnd\" of \"inv\""), "{cards}: {found}");
    }
    // A comment has no ports, and a `$` inside a word starts none.
    for cards in ["X1 a y vdd 0 inv ; not vss", "X1 a y vdd gnd inv $ vss inv", "X1 a y vdd vss inv$a"] {
        assert_eq!(refusal(&[text(&format!("{INVERTER}{cards}"), "the netlist")]), None, "{cards}");
    }
    let other = ".subckt load a b ; the port gnd is called b\nR1 a b 1\n.ends\nX1 a y vdd vss load";
    assert_eq!(refusal(&[text(other, "the netlist")]), None);
    let commented = INVERTER.replace("GND\n", "$ supply\n+ GND // ground\n");
    assert!(refusal(&[text(&format!("{commented}X1 a y vdd vss inv"), "the netlist")]).is_some());
}

/// The library has the cells, the netlist places them, and the testbench can place the circuit.
#[test]
fn the_texts_of_a_run_are_followed_together() {
    let library = format!(".lib tt\n{INVERTER}.endl\n.lib ss\n{}.endl\n", INVERTER.replace("GND\n", "VSS\n"));
    let corner = |section| Text { bytes: library.as_bytes(), section: Some(section), place: "cells.lib" };
    let netlist = ".subckt top a y vdd vss\nX1 a y vdd vss inv\n.ends";
    let found =
        refusal(&[text(netlist, "the netlist"), text("Vss vss 0 0\nX0 a y vdd vss top", "the testbench"), corner("TT")]).expect("another net");
    assert!(found.contains("line 2 of the netlist: \"X1 a y vdd vss inv\" connects \"vss\" to the port \"gnd\""), "{found}");
    // On the ground, in the section with another port, and without anything that places it.
    for (testbench, section) in [("X0 a y vdd 0 top", "tt"), ("X0 a y vdd vss top", "ss"), ("", "tt")] {
        assert_eq!(refusal(&[text(netlist, "the netlist"), text(testbench, "the testbench"), corner(section)]), None, "{testbench} {section}");
    }
    // A cell that places another one, and a text that does not end its subcircuit.
    let library = format!("{INVERTER}.subckt buf a y vdd vss\nX1 a y vdd vss inv\n.ends\n");
    let found = refusal(&[text("X1 a y vdd vss buf\n.subckt open vss", "the netlist"), text(&library, "cells.spice")]).expect("another net");
    assert!(found.contains("line 5 of cells.spice"), "{found}");
    let found = refusal(&[text(".subckt open vss", "a"), text("X1 a y vdd vss inv", "b"), text(INVERTER, "c")]).expect("another net");
    assert!(found.contains("line 1 of b"), "{found}");
}

/// What is kept in memory is counted, and only if there is a port to look for.
#[test]
fn the_followed_connections_have_a_limit() -> Result<()> {
    let count = 1000;
    let instances: String = (0..count).map(|at| format!("X{at} a b cell\n")).collect();
    let circuit = |port: &str| format!(".subckt cell a {port}\nR1 a {port} 1\n.ends\n{instances}");
    refuse_within(&[text(&circuit("b"), "the netlist")], 100)?;
    let refused = refuse_within(&[text(&circuit("gnd"), "the netlist")], 100).expect_err("too many").to_string();
    assert!(refused.contains("there may be at most 100 ports and nets of instances"), "{refused}");
    let grounded = circuit("gnd").replace(" a b cell", " a 0 cell");
    let words = 3 + 3 * count;
    assert!(refuse_within(&[text(&grounded, "the netlist")], words - 1).is_err());
    refuse_within(&[text(&grounded, "the netlist")], words)?;
    // One card with many words.
    let long = format!("{INVERTER}X1{} inv", " a".repeat(count));
    assert!(refuse_within(&[text(&long, "the netlist")], count).is_err());
    Ok(())
}

/// Each instance is looked at once, however many there are of a subcircuit and however deep it is.
#[test]
fn a_deep_and_wide_hierarchy_is_followed_in_time() {
    const DEPTH: usize = 20_000;
    let mut cards = String::from(".subckt c0 a gnd\nR1 a gnd 1\n.ends\n");
    for depth in 1..DEPTH {
        let below = depth - 1;
        cards += &format!(".subckt c{depth} a b\nX1 a b c{below}\nX2 b a c{below}\n.ends\n");
    }
    // One subcircuit that is placed often, and places another one often.
    cards += &format!(".subckt wide a b\n{}.ends\n{}", "X1 a b c1\n".repeat(DEPTH), "X1 0 gnd wide\n".repeat(DEPTH));
    assert_eq!(refusal(&[text(&format!("{cards}X1 0 gnd c{}", DEPTH - 1), "the netlist")]), None);
    assert!(refusal(&[text(&format!("{cards}X1 p gnd c{}", DEPTH - 1), "the netlist")]).is_some_and(|found| found.contains("of \"c0\"")));
    assert!(refusal(&[text(&format!("{cards}X1 0 p wide"), "the netlist")]).is_some_and(|found| found.contains("of \"c0\"")));
}

proptest! {
    /// The oracle is `netlist::flatten`, which looks at every single placement and refuses the same circuits.
    #[test]
    fn the_refused_circuits_are_those_that_flatten_refuses(
        ports in prop::collection::vec(any::<bool>(), 4),
        instances in prop::collection::vec((0..5_usize, 1..5_usize, prop::sample::select(vec!["p", "q", "n", "0", "gnd", "GND", "0"]),
            prop::sample::select(vec!["p", "q", "n", "0", "gnd", "GND", "0"])), 0..9),
    ) {
        // Circuit 0 is the main circuit, and each places only later ones.
        let cards = |circuit: usize| -> String {
            let own = instances.iter().enumerate().filter(|(_, (outer, step, ..))| *outer == circuit && outer + step < 5);
            own.map(|(at, (outer, step, a, b))| format!("X{at} {a} {b} s{}\n", outer + step)).collect()
        };
        let mut library = String::new();
        for (at, is_ground) in (1..).zip(&ports) {
            library += &format!(".subckt s{at} p {}\nR1 p n 1\n{}.ends\n", if *is_ground { "GND" } else { "q" }, cards(at));
        }
        let main = cards(0);
        let found = refuse_ground_ports(&[text(&main, "the netlist"), text(&library, "the library")]);

        let whole = parse(&format!("t\n{library}{main}"), Dialect::Ngspice).unwrap();
        let top = Subcircuit { name: "main".into(), instances: whole.instances, ..Subcircuit::default() };
        let whole = Netlist { subcircuits: [whole.subcircuits, vec![top]].concat(), ..Netlist::default() };
        match flatten(&whole, "main") {
            Ok(_) => prop_assert_eq!(found, Ok(())),
            Err(refusal) => {
                prop_assert!(refusal.to_string().contains("ignores the net"), "{}", refusal);
                prop_assert!(found.is_err());
            }
        }
    }
}
