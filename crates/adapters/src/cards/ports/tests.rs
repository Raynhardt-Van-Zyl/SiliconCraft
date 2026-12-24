use proptest::prelude::*;
use siliconcraft_netlist::{Dialect, Netlist, Subcircuit, flatten, parse};

use super::*;

fn text<'a>(cards: &'a str, place: &'a str) -> Text<'a> {
    Text { bytes: cards.as_bytes(), section: None, place }
}

fn refusal(texts: &[Text<'_>]) -> Option<String> {
    refuse_misconnected(texts).err().map(|refusal| refusal.to_string())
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
        // The name of the instance ends at the first comma as well, and a slash is no net.
        ("X1,a y vdd vss inv", 4, "connects \"vss\""),
        ("X1 (a,y vdd) , (vss) / inv", 4, "connects \"vss\""),
        ("X1 \"a\" y a(0) vss inv", 4, "connects \"vss\""),
        (
            ".subckt two a y vdd vss\nX1 a y vdd vss inv\n.ends\nX1 a y vdd gnd two\nX2 a y vdd vee two",
            5,
            "connects \"vss\" to the port \"gnd\" of \"inv\"",
        ),
        // The outer port is the reason. What is inside has the ground as it says.
        (".subckt two a y vdd gnd\nX1 a y vdd gnd inv\n.ends\nX1 a y vdd vss two", 7, "connects \"vss\" to the port \"gnd\" of \"two\""),
        (".subckt zero a 0\nR1 a 0 1\n.ends\nX1 a vss zero", 7, "connects \"vss\" to the port \"0\" of \"zero\""),
        // What stands between the last port and the first parameter is not part of either.
        (".subckt load p gnd ,w=1\nR1 p gnd 1\n.ends\nX1 p vss load", 7, "connects \"vss\" to the port \"gnd\" of \"load\""),
        (".subckt load (p gnd)params: w = 1\nR1 p gnd 1\n.ends\nX1 p vss load", 7, "connects \"vss\" to the port \"gnd\" of \"load\""),
        // One subcircuit inside another.
        (".subckt two a y vdd vss\n.subckt in a gnd\nR1 a gnd 1\n.ends\nX1 a vss in\n.ends\nX1 a y vdd vss two", 8, "of \"in\""),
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
    let other = ".subckt load a b ; the port gnd is called b\nR1 a b 1\n.ends\nX1 a vss load";
    assert_eq!(refusal(&[text(other, "the netlist")]), None);
    let commented = INVERTER.replace("GND\n", "$ supply\n+ GND // ground\n");
    assert!(refusal(&[text(&format!("{commented}X1 a y vdd vss inv"), "the netlist")]).is_some());
}

/// ngspice 42 simulates an instance with too many nets as if the last ones were not there, and one that lacks a net with the
/// name of the subcircuit in its place.
#[test]
fn an_instance_has_one_net_for_each_port() {
    let two = ".subckt two a b\nX1 a b c 0 inv\n.ends\n";
    for (cards, line, reason) in [
        ("X1 a y vdd inv", 7, "\"X1 a y vdd inv\": the number of nets is 3, but the number of ports of \"inv\" is 4"),
        ("X1 a y vdd 0 0 INV m=2", 7, "the number of nets is 5"),
        ("X1 a y vdd / inv", 7, "the number of nets is 3"),
        ("X1 inv", 7, "the number of nets is 0"),
        ("X1 a b two\nX2 a b two\nX3 a b c 0 two", 9, "of \"two\" is 2"),
        // Under the main circuit, and not in the subcircuit that nothing places.
        (".subckt unused a\nX1 a inv\n.ends\n.subckt top\nX1 a inv\n.ends\nX1 top", 11, "the number of nets is 1"),
        (".if (0)\nX1 a b c 0 inv\n.else\nX1 a b c inv\n.endif", 10, "the number of nets is 3"),
    ] {
        let found = refusal(&[text(&format!("{INVERTER}{two}{cards}"), "the netlist")]).expect(cards);
        assert!(found.contains(&format!(": line {line} of the netlist: ")) && found.contains(reason), "{found}");
        assert!(found.ends_with("ngspice 42 does not compare them; connect one net to each port"), "{found}");
    }
    for cards in [
        "X1 a y vdd 0 / inv",
        "X1 a b two",
        ".subckt unused a\nX1 a inv\n.ends",
        ".subckt none\n.ends\nX1 none",
        // ngspice stops, because it does not know the subcircuit.
        "X1 a b inv2",
    ] {
        assert_eq!(refusal(&[text(&format!("{INVERTER}{two}{cards}"), "the netlist")]), None, "{cards}");
    }
    let found =
        refusal(&[text("X1 a b two", "the netlist"), text(".subckt two a b\nX1 a cell\n.ends", "x.lib"), text(".subckt cell\n.ends", "y.lib")]);
    assert!(found.is_some_and(|found| found.contains("line 2 of x.lib: \"X1 a cell\": the number of nets is 1")));
}

/// ngspice 42 uses the first of two subcircuits with one name, also if it is in a branch of an `.if` that does not count, and
/// only a warning says so.
#[test]
fn a_subcircuit_that_is_placed_is_defined_once() {
    let branches = ".if (0)\n.subckt res a b\nR1 a b 1\n.ends\n.else\n.subckt Res a b\nR1 a b 2\n.ends\n.endif\n";
    let reason = "\"res\" is defined twice, and ngspice 42 uses the one that it reads first, also if that is in a branch of an .if that does not \
                  count; leave only one of them";
    for (cards, line) in [
        (format!("{branches}X1 a b res"), 6),
        (".subckt res a\n.ends\n.subckt res a b\n.ends\nX1 a b res".to_owned(), 3),
        (format!(".subckt top a b\n{branches}X1 a b res\n.ends\nX1 a b top"), 7),
    ] {
        let found = refusal(&[text(&cards, "the netlist")]).expect(&cards);
        assert!(found.contains(&format!(": line {line} of the netlist: \".subckt")) && found.ends_with(reason), "{found}");
    }
    // In two texts of a run, whichever of them has the wrong number of ports for the instance.
    for own in [".subckt res a\n.ends", ".subckt res a b\n.ends"] {
        let library = ".subckt res a b\n.ends\n.subckt load a b\nX1 a b res\n.ends";
        let found = refusal(&[text(&format!("{own}\nX1 a b load"), "the netlist"), text(library, "x.lib")]);
        assert!(found.is_some_and(|found| found.contains("line 1 of x.lib: \".subckt res a b\"") && found.ends_with(reason)));
    }
    for cards in [
        // Nothing places it, and each of two cells has its own.
        format!("{branches}X1 a b other"),
        ".subckt one a\n.subckt in a\n.ends\nX1 a in\n.ends\n.subckt two a\n.subckt in a\n.ends\nX1 a in\n.ends\nX1 a one\nX2 a two".to_owned(),
    ] {
        assert_eq!(refusal(&[text(&cards, "the netlist")]), None, "{cards}");
    }
}

/// ngspice 42 stops at such a circuit, unless there is another subcircuit of that name outside. Then it uses that one after some
/// twenty rounds.
#[test]
fn a_subcircuit_that_places_itself_is_refused() {
    let with_other = ".subckt b x\nX1 x c\n.subckt c y\nX1 y d\n.ends\n.subckt d y\nX2 y c\n.ends\n.ends\n.subckt c z\nR1 z 0 1\n.ends\nX1 p b";
    for (cards, line, card) in [
        (".subckt loop a gnd\nX1 a b loop\n.ends\nX1 a 0 loop", 2, "\"X1 a b loop\" places \"loop\""),
        (with_other, 7, "\"X2 y c\" places \"c\""),
        // Not the way there, and not another instance of the same subcircuit.
        (".subckt leaf a\n.ends\n.subckt a p\nX1 p leaf\nX2 p leaf\nX3 p a\n.ends\nX1 p leaf\nX2 p a\nX3 p a", 6, "\"X3 p a\" places \"a\""),
    ] {
        let found = refusal(&[text(cards, "the netlist")]).expect(cards);
        assert!(found.contains(&format!(": line {line} of the netlist: {card} inside itself")), "{found}");
    }
    for cards in [
        // Nothing places the one that does.
        ".subckt loop a\nX1 a loop\n.ends\nR1 a 0 1",
        // One subcircuit on two ways.
        ".subckt leaf a\n.ends\n.subckt one a\nX1 a leaf\n.ends\n.subckt two a\nX1 a one\nX2 a leaf\n.ends\nX1 a two\nX2 a one\nX3 a leaf",
        // The one that is placed is the one outside.
        ".subckt in a\n.ends\n.subckt mid a\nX1 a in\n.ends\nX1 a mid",
    ] {
        assert_eq!(refusal(&[text(cards, "the netlist")]), None, "{cards}");
    }
}

/// The same text gives the same refusal each time, for the card that comes first.
#[test]
fn of_several_faults_the_first_is_named() {
    let each = |card: fn(usize) -> String| (0..20).map(card).collect::<String>();
    let cells = each(|at| format!(".subckt s{at} a\n.ends\n"));
    let placed = each(|at| format!("X{at} p s{at}\n"));
    for (cards, line, card) in [
        (format!("{cells}{cells}{placed}"), 41, "\".subckt s0 a\": \"s0\" is defined twice"),
        (each(|at| format!(".subckt s{at} a\nX1 a s{at}\n.ends\n")) + &placed, 2, "\"X1 a s0\" places \"s0\" inside itself"),
        (cells + &each(|at| format!("X{at} p q s{at}\n")), 41, "\"X0 p q s0\": the number of nets is 2"),
        (each(|at| format!(".subckt s{at} gnd\n.ends\n")) + &placed, 41, "\"X0 p s0\" connects \"p\" to the port \"gnd\""),
    ] {
        let found = refusal(&[text(&cards, "the netlist")]).expect(&cards);
        assert!(found.contains(&format!(": line {line} of the netlist: {card}")), "{found}");
    }
}

/// A subcircuit that is defined in another one is known only there, and there it comes before one of that name outside, also
/// if it is defined further down. All of this was tried with ngspice 42.
#[test]
fn a_subcircuit_is_the_one_that_is_defined_nearest() {
    let one = ".subckt one a b\n.subckt in a b\n.ends\nX1 a b in\n.ends\n";
    let other = ".subckt other a b\nX1 a b b in\n.subckt in a b c\n.ends\n.ends\n";
    let grounded = ".subckt low a\n.subckt in a gnd\nR1 a gnd 1\n.ends\nX1 a 0 in\n.ends\n";
    for cards in [
        format!("{one}{other}X1 a b one\nX2 a b other"),
        // The port `gnd` is that of another cell.
        format!("{one}{grounded}X1 a b one\nX2 a low"),
        format!("{grounded}{one}X1 a b one\nX2 a low"),
        format!("{one}.subckt in a b c\n.ends\nX1 a b one\nX2 a b c in"),
        // One in between, and the cell of the main circuit that is used in another one.
        ".subckt top a b\n.subckt mid a b\nX1 a b in\n.ends\n.subckt in a b\n.ends\nX1 a b mid\n.ends\n.subckt in a\n.ends\nX1 a b top".to_owned(),
        ".subckt mid a\nX1 a in\n.ends\n.subckt top a\n.subckt in a b\n.ends\nX1 a mid\n.ends\n.subckt in a\n.ends\nX1 a top".to_owned(),
        // One with the name of the cell that it is in.
        ".subckt same a b\n.subckt same a\n.ends\nX1 a same\n.ends\nX1 a b same".to_owned(),
        // ngspice does not know this one, and stops.
        format!("{one}X1 a b c in"),
    ] {
        assert_eq!(refusal(&[text(&cards, "the netlist")]), None, "{cards}");
    }
    for (cards, reason) in [
        (format!("{}{other}X1 a b one\nX2 a b other", one.replace("X1 a b in", "X1 a b b in")), "line 4 of the netlist: \"X1 a b b in\": the number"),
        (format!("{}{grounded}X1 a b other\nX2 a low", other.replace("a b b in", "a b in")), "line 2 of the netlist: \"X1 a b in\": the number"),
        (format!("{one}{}X1 a b one\nX2 b low", grounded.replace("a 0 in", "a a in")), "line 10 of the netlist: \"X1 a a in\" connects \"a\""),
        (format!("{one}.subckt in a b c\n.ends\nX1 a b one\nX2 a b in"), "line 9 of the netlist: \"X2 a b in\": the number of nets is 2"),
    ] {
        assert!(refusal(&[text(&cards, "the netlist")]).is_some_and(|found| found.contains(reason)), "{cards}");
    }
    // The main circuit and the files of models are one circuit, and each file can define its own cells in a cell.
    let found = refusal(&[text("X1 a b one\nX2 a b in", "the netlist"), text(one, "a.lib"), text(".subckt in a\n.ends", "b.lib")]);
    assert!(found.is_some_and(|found| found.contains("line 2 of the netlist: \"X2 a b in\": the number of nets is 2")));
}

/// ngspice 42 connects a port with the name of a global net to that net, wherever the `.global` card stands.
#[test]
fn a_port_with_the_name_of_a_global_net_is_that_net() {
    let cell = ".subckt cell a vdd\nR1 a vdd 1\n.ends\n";
    let reason = "but a .global card makes \"vdd\" one net everywhere, and ngspice 42 ignores the net of the instance; rename the port";
    for (cards, line) in [
        (".global VDD\nX1 a vcc cell", 5),
        ("X1 a vcc cell\n.global , \"vdd\" ; the supply", 4),
        ("X1 a gnd cell\n.global vdd", 4),
        ("X1 a vdd cell\n.subckt sub b\n.global vdd\nX1 b b cell\n.ends\nX2 c sub", 7),
        // Not the same net for both instances.
        (".global vdd vss\n.subckt sub b c\nX1 b c cell\n.ends\nX1 a vdd sub\nX2 a vss sub", 6),
    ] {
        let found = refusal(&[text(&format!("{cell}{cards}"), "the netlist")]).expect(cards);
        assert!(found.contains(&format!(": line {line} of the netlist: ")) && found.ends_with(reason), "{found}");
    }
    for cards in [
        "X1 a vcc cell",
        ".global vcc a\nX1 a vcc cell",
        ".global vdd\nX1 a vdd cell",
        ".global vdd\n.subckt sub b c\nX1 b c cell\nX2 c vdd cell\n.ends\nX1 a vdd sub\nX2 vdd vdd sub",
        ".global vdd\n.subckt unused b c\nX1 b c cell\n.ends\nX1 a vdd cell",
    ] {
        assert_eq!(refusal(&[text(&format!("{cell}{cards}"), "the netlist")]), None, "{cards}");
    }
    let library = Text { bytes: b".lib tt\n.global vdd\n.endl\n.lib ss\n.endl", section: Some("tt"), place: "x.lib" };
    let own = format!("{cell}X1 a vcc cell");
    assert!(refusal(&[text(&own, "the netlist"), library]).is_some_and(|found| found.contains("connects \"vcc\" to the port \"vdd\" of \"cell\"")));
    assert_eq!(refusal(&[text(&own, "the netlist"), Text { section: Some("ss"), ..library }]), None);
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
    let ports: String = (1..count).map(|at| format!(" p{at}")).collect();
    let long = format!(".subckt cell{ports} gnd\n.ends\nX1{} 0 cell", " a".repeat(count - 1));
    assert!(refuse_within(&[text(&long, "the netlist")], 2 * count + 1).is_err());
    refuse_within(&[text(&long, "the netlist")], 2 * count + 2)?;
    // What places what is kept for every text, but only once for each pair of subcircuits.
    let cells: String = (0..count).map(|at| format!("X{at} a c{at}\n")).collect();
    let refused = refuse_within(&[text(&cells, "the netlist")], count - 1).expect_err("too many").to_string();
    assert!(refused.contains("at most 999 subcircuits and different subcircuits in them"), "{refused}");
    refuse_within(&[text(&cells, "the netlist")], count)?;
    let nets: String = (0..count).map(|at| format!(" n{at}")).collect();
    assert!(refuse_within(&[text(&format!(".global{nets}"), "the netlist")], count).is_err());
    let nested = |count: usize| format!("{}{}", ".subckt s a\n".repeat(count), "X1 a s\n.ends\n".repeat(count));
    refuse_misconnected(&[text(&nested(MAX_NESTED), "the netlist")])?;
    let refused = refuse_misconnected(&[text(&nested(MAX_NESTED + 1), "the netlist")]).expect_err("too deep").to_string();
    assert!(refused.contains("line 65 of the netlist: at most 64 subcircuits may be defined inside one another"), "{refused}");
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
        ports in prop::collection::vec(prop::sample::select(vec!["q", "q", "GND", "vdd"]), 4),
        instances in prop::collection::vec((0..5_usize, 1..5_usize, prop::collection::vec(
            prop::sample::select(vec!["p", "q", "n", "0", "gnd", "GND", "0", "vdd", "VDD", "vdd"]), 2,
        ), prop::sample::select(vec![2, 2, 2, 2, 2, 2, 2, 2, 2, 2, 1, 3])), 0..9),
    ) {
        // Circuit 0 is the main circuit, and each places only later ones.
        let cards = |circuit: usize| -> String {
            let own = instances.iter().enumerate().filter(|(_, (outer, step, ..))| *outer == circuit && outer + step < 5);
            own.map(|(at, (outer, step, nets, count))| {
                let nets: String = nets.iter().chain(nets).take(*count).map(|net| format!("{net} ")).collect();
                format!("X{at} {nets}s{}\n", outer + step)
            }).collect()
        };
        let mut library = String::from(".global vdd\n");
        for (at, port) in (1..).zip(&ports) {
            library += &format!(".subckt s{at} p {port}\nR1 p n 1\n{}.ends\n", cards(at));
        }
        let main = cards(0);
        let found = refuse_misconnected(&[text(&main, "the netlist"), text(&library, "the library")]);

        let whole = parse(&format!("t\n{library}{main}"), Dialect::Ngspice).unwrap();
        let top = Subcircuit { name: "main".into(), instances: whole.instances, ..Subcircuit::default() };
        let whole = Netlist { subcircuits: [whole.subcircuits, vec![top]].concat(), globals: whole.globals, ..Netlist::default() };
        match flatten(&whole, "main") {
            Ok(_) => prop_assert_eq!(found, Ok(())),
            Err(refusal) => {
                let reason = refusal.to_string();
                prop_assert!(["ignores the net", "the name of a global net", "connections"].iter().any(|part| reason.contains(part)), "{}", reason);
                prop_assert!(found.is_err(), "{}", reason);
            }
        }
    }
}
