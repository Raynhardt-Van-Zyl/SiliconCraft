use std::time::Instant;

use super::*;
use crate::{Netlist, flatten, parse, write};

fn refusal(text: &str, dialect: Dialect) -> String {
    let title = if dialect == Dialect::Cdl { "" } else { "t\n" };
    parse(&format!("{title}{text}"), dialect).expect_err(text).to_string()
}

#[test]
fn only_two_whole_names_are_ground() {
    for net in ["0", "gnd", "GND", "Gnd"] {
        assert!(is_ground(net), "{net}");
        assert_eq!(net_key(net), "0");
    }
    for net in ["00", "0.0", "gnd!", "0!", "gnd_a", "agnd", "x1.gnd", "gnd.x", "ground", "vss", "gn", ""] {
        assert!(!is_ground(net), "{net}");
        assert_eq!(net_key(&net.to_uppercase()), net);
    }
}

#[test]
fn a_port_is_ignored_only_if_it_is_ground_and_its_net_is_not() -> Result<()> {
    let text = "t\n.subckt s a gnd b\n.ends\nX1 0 GND gnd s\nX2 n 0 n s\nX3 0 n 0 s\nX4 n vss m s";
    let Netlist { subcircuits, instances, .. } = parse(text, Dialect::Ngspice)?;
    let found: Vec<_> = instances.iter().map(|instance| ignored_connection(instance, &subcircuits[0])).collect();
    assert_eq!(found, [None, None, Some(("gnd", "n")), Some(("gnd", "vss"))]);
    Ok(())
}

/// ngspice has one ground, SPICE3 has two nets, and CDL tools disagree. A [`Netlist`] does not say what it was read from.
#[test]
fn a_net_gnd_that_is_no_port_is_only_read_where_it_is_ground() -> Result<()> {
    for card in ["R1 a gnd 1", "X1 a GND s", ".subckt s a\nR1 a Gnd 1\n.ends", ".subckt s a\nX1 a gnd t\n.ends"] {
        let netlist = parse(&format!("t\n{card}"), Dialect::Ngspice)?;
        for dialect in [Dialect::Spice3, Dialect::Cdl] {
            let why =
                if dialect == Dialect::Cdl { "CDL tools disagree on whether it is the ground 0" } else { "SPICE3 takes it for an ordinary net" };
            let refused = refusal(card, dialect);
            assert!(refused.contains(": line ") && refused.contains(why), "{refused}");
            // Its text would mean something else there.
            let written = write(&Netlist { title: String::new(), ..netlist.clone() }, dialect).expect_err(card).to_string();
            assert!(written.starts_with("netlist::write ") && written.contains(why), "{written}");
        }
    }
    for card in [".ic v(gnd)=1", ".nodeset v(a)=1 v(GND)=1"] {
        assert!(refusal(card, Dialect::Spice3).contains("SPICE3 takes it for an ordinary net"), "{card}");
        assert!(parse(&format!("t\n{card}"), Dialect::Ngspice).is_ok());
    }
    Ok(())
}

/// A port is a port in all dialects. The library cells of most kits have one.
#[test]
fn a_port_gnd_is_read_in_every_dialect_unless_the_ground_is_another_net_there() -> Result<()> {
    let cell = ".subckt inv a y vdd GND\nM1 y a gnd GND nch\n.ends\n.subckt buf a y vdd vss\nX1 a n vdd vss inv\nX2 n y vdd vss inv\n.ends\n";
    let main = "X1 a y vdd 0 buf\nR1 y 0 1";
    let below = ".subckt low p\nR1 p 0 1\n.ends\n.subckt mid p\nX1 p low\n.ends\n.subckt high p gnd\nX1 p mid\n.ends\n";
    for dialect in [Dialect::Spice3, Dialect::Cdl] {
        let text = |text: &str| {
            let text = if dialect == Dialect::Cdl { text.replace("vss inv", "vss / inv") } else { format!("t\n{text}") };
            parse(&text, dialect)
        };
        let netlist = text(&format!("{}{main}", cell.replace("GND nch", "gnd nch").replace("gnd", "GND")))?;
        assert_eq!(flatten(&netlist, "inv")?.devices[0].terminals, ["y", "a", "GND", "GND"]);
        for circuit in [".subckt s a gnd\nR1 a gnd 1\nR2 a 0 1\n.ends", ".subckt s a gnd\nX1 a 0 x\n.ends", below] {
            let refused = text(circuit).expect_err(circuit).to_string();
            assert!(refused.contains("has the port \"gnd\" and also uses the net 0"), "{refused}");
            let netlist = parse(&format!("\n{circuit}"), Dialect::Ngspice)?;
            let written = write(&netlist, dialect).expect_err(circuit).to_string();
            assert!(written.starts_with("netlist::write ") && written.contains("and also uses the net 0"), "{written}");
        }
        // The ground elsewhere is no reason, and neither is a circle.
        assert!(text(".subckt s a gnd\nR1 a gnd 1\n.ends\n.subckt t a\nR1 a 0 1\nX1 a 0 s\n.ends").is_ok());
        assert!(text(".subckt s a\nR1 a 0 1\nX1 a t\n.ends\n.subckt t a\nX1 a s\n.ends\n.subckt u gnd\nR1 gnd a 1\n.ends").is_ok());
    }
    Ok(())
}

/// ngspice 42 replaces the word in these places too. A transistor then has no model, and `{2*(gnd)}` is 0.
#[test]
fn models_subcircuits_and_parameters_cannot_be_named_gnd_in_ngspice() -> Result<()> {
    for (card, kind) in [
        (".model gnd nmos", "model"),
        ("M1 d g 0 0 GND", "model"),
        ("R1 a 0 gnd l=1u", "model"),
        (".subckt GND a\n.ends", "subcircuit"),
        ("X1 a gnd", "subcircuit"),
        (".param w=1 gnd=5", "parameter"),
        (".subckt s a Gnd=5\n.ends", "parameter"),
        (".subckt s a\n.param gnd=5\n.ends", "parameter"),
    ] {
        let found = refusal(card, Dialect::Ngspice);
        assert!(found.contains(&format!("the {kind} \"")) && found.contains("ngspice replaces the word gnd by 0"), "{card}: {found}");
        assert!(parse(&format!("t\n{card}"), Dialect::Spice3).is_ok(), "{card}");
    }
    // The names of elements are other words.
    assert_eq!(parse("t\nRgnd a 0 1\nXgnd a s", Dialect::Ngspice)?.devices.len(), 1);
    Ok(())
}

/// Finding which subcircuits reach the ground takes a list and no recursion, and looks at each instance once.
#[test]
fn a_deep_and_wide_hierarchy_is_checked_in_time() -> Result<()> {
    const DEPTH: usize = 20_000;
    let mut text = String::from("t\n.subckt s0 a gnd\nR1 a gnd 1\n.ends\n.subckt t0 a\nR1 a 0 1\n.ends\n");
    for depth in 1..DEPTH {
        let below = depth - 1;
        text += &format!(
            ".subckt s{depth} a gnd\nX1 a gnd s{below}\nX2 a gnd s{below}\n.ends\n.subckt t{depth} a\nX1 a t{below}\nX2 a t{below}\n.ends\n"
        );
    }
    assert_eq!(parse(&text, Dialect::Spice3)?.subcircuits.len(), 2 * DEPTH);
    text += &format!(".subckt top a gnd\nX1 a t{}\n.ends\n", DEPTH - 1);
    assert!(parse(&text, Dialect::Spice3).is_err_and(|refusal| refusal.to_string().contains("\"top\" has the port \"gnd\"")));
    Ok(())
}

/// Whether a subcircuit has a port `gnd` is found out once. Looking for it at each net `gnd` took 1.6 s for a file of
/// half a megabyte with 30,000 ports, and twice as many take four times as long.
#[test]
fn many_grounds_in_a_circuit_of_many_ports_take_time_in_proportion() {
    const COUNT: usize = 30_000;
    let letters = || ('a'..='z').chain('0'..='9');
    // As long as the word they are compared with.
    let names = letters().flat_map(|a| letters().flat_map(move |b| letters().map(move |c| format!(" {a}{b}{c}"))));
    let names: Vec<String> = names.filter(|name| name != " gnd").take(COUNT).collect();
    let take = |ports: usize, devices: usize| {
        let devices: String = (0..devices).map(|at| format!("R{at} aaa gnd 1\n")).collect();
        let text = format!("t\n.subckt s{} gnd\n{devices}.ends\n", names[..ports].concat());
        let start = Instant::now();
        assert!(parse(&text, Dialect::Spice3).is_ok());
        start.elapsed()
    };
    // Something else on the computer can slow one attempt down.
    let is_proportional = || take(COUNT, COUNT) < 4 * (take(COUNT, 1) + take(1, COUNT));
    assert!((0..3).any(|_| is_proportional()));
}
