use std::collections::{BTreeMap, BTreeSet};

use proptest::prelude::*;
use proptest::sample::Index as Pick;
use proptest::test_runner::TestCaseResult;
use siliconcraft_netlist::{Dialect, flatten, parse, parse_spice_number, resolve_parameters, write};

use super::*;
use crate::read::tests::spef;
use crate::{Attributes, Capacitor, Connection, Direction, Header, Name, NetParasitics, Resistor, read_spef, write_spef};

/// Two inverters in a row. The rest of the netlist has to stay as it is.
const BUFFER: &str = "\
Two inverters
.subckt buf in out vdd vss
MN1 mid in vss vss nch w=1u
MP1 mid in vdd vdd pch w=2u
MN2 out mid vss vss nch w=1u
MP2 out mid vdd vdd pch w=2u
.ends buf
.subckt other in
R1 in 0 1
.ends other
X1 a b vdd 0 buf
";

/// Ohms and femtofarads are a thousandth of the numbers here: the units are 1 KOHM and 1 PF.
const BUFFER_SPEF: &str = "
*D_NET in 0.0035
*CONN
*P in I
*I MN1:G I
*I MP1:G I
*CAP
1 in:1 0.002
2 in:1 mid:1 0.0005
3 MN1:G 0.001
*RES
1 in in:1 0.010
2 in:1 MN1:G 0.0025
3 in:1 MP1:G 0.004
*END
*D_NET mid 0.0015
*CONN
*I MN1:D O
*I MP1:D O
*I MN2:GATE I
*I MP2:g I
*CAP
1 mid:1 0.001
2 mid:1 in:1 0.0005
3 out:9 mid:1 0.00025
4 mid:1 vdd:3 0.0002
*RES
1 MN1:D mid:1 0.001
2 MP1:D mid:1 0.002
3 mid:1 mid:2 0.005
4 mid:2 MN2:GATE 0.001
5 mid:2 MP2:g 0
*END
*D_NET out 0.25
*CONN
*P out O
*I MN2:D O
*I MP2:D O
*CAP
1 out:1 0.003
2 out:9 mid:1 0.00025
*END
";

fn netlist(text: &str) -> Netlist {
    parse(text, Dialect::Spice3).unwrap()
}

/// With `gnd` as another name for the ground.
fn ngspice(text: &str) -> Netlist {
    parse(text, Dialect::Ngspice).unwrap()
}

/// The cards of one subcircuit.
fn cards(annotated: &Annotated, name: &str) -> Vec<String> {
    let text = write(&annotated.netlist, Dialect::Ngspice).unwrap();
    let start = format!(".subckt {name} ");
    text.lines().skip_while(|line| !line.starts_with(&start)).take_while(|line| !line.starts_with(".ends")).map(str::to_owned).collect()
}

#[test]
fn two_inverters_get_every_resistor_and_capacitor_once() -> Result<()> {
    let annotated = back_annotate(&netlist(BUFFER), "BUF", &read_spef(&spef(BUFFER_SPEF))?, "0")?;
    let expected = "\
.subckt buf in out vdd vss
MN1 mid:MN1:D in:MN1:G vss vss nch w=1u
MP1 mid:MP1:D in:MP1:G vdd vdd pch w=2u
MN2 out mid:MN2:G vss vss nch w=1u
MP2 out mid:MP2:G vdd vdd pch w=2u
R.in.1 in in:1 10
R.in.2 in:1 in:MN1:G 2.5
R.in.3 in:1 in:MP1:G 4
C.in.1 in:1 0 2f
C.in.2 in:1 mid:1 0.5f
C.in.3 in:MN1:G 0 1f
R.mid.1 mid:MN1:D mid:1 1
R.mid.2 mid:MP1:D mid:1 2
R.mid.3 mid:1 mid:2 5
R.mid.4 mid:2 mid:MN2:G 1
R.mid.5 mid:2 mid:MP2:G 0
C.mid.1 mid:1 0 1f
C.mid.3 out mid:1 0.25f
C.mid.4 mid:1 vdd 0.2f
C.out.1 out 0 3f";
    assert_eq!(cards(&annotated, "buf"), expected.lines().collect::<Vec<_>>());
    assert_eq!(annotated.ideal_nets, ["vdd", "vss"]);
    let difference = |net: &str, stated: &str, listed: &str| TotalDifference { net: net.into(), stated: stated.into(), listed: listed.into() };
    assert_eq!(annotated.total_differences, [difference("mid", "1.5", "1.95"), difference("out", "250", "3.25")]);

    let mut rest = annotated.netlist;
    rest.subcircuits[0] = netlist(BUFFER).subcircuits[0].clone();
    assert_eq!(rest, netlist(BUFFER));
    Ok(())
}

#[test]
fn ground_capacitors_go_to_the_net_that_is_named() -> Result<()> {
    let annotated = back_annotate(&netlist(BUFFER), "buf", &read_spef(&spef(BUFFER_SPEF))?, "VSS")?;
    let grounded: Vec<_> = cards(&annotated, "buf").into_iter().filter(|card| card.contains(" vss ") && card.starts_with('C')).collect();
    assert_eq!(grounded, ["C.in.1 in:1 vss 2f", "C.in.3 in:MN1:G vss 1f", "C.mid.1 mid:1 vss 1f", "C.out.1 out vss 3f"]);
    Ok(())
}

/// A netlist names the terminals of an instance by the ports of its subcircuit, whatever their case.
#[test]
fn the_pins_of_an_instance_are_the_ports_of_its_subcircuit() -> Result<()> {
    let gates = "gates\n.subckt inv A[0] Y\nM1 Y A[0] 0 0 nch\n.ends\n.subckt top i o\nXa i n inv\nXb n o inv\nR1 n 0 1k\n.ends";
    let body = "*D_NET n 0\n*CONN\n*I Xa:Y O\n*I xb:a[0] I\n*I R1:1 B\n*RES\n1 Xa:Y xb:a[0] 1\n2 xb:a[0] R1:1 1\n*END";
    let annotated = back_annotate(&netlist(gates), "top", &read_spef(&spef(body))?, "0")?;
    let expected =
        [".subckt top i o", "R1 n:R1:1 0 1k", "R.n.1 n:Xa:Y n:Xb:A[0] 1000", "R.n.2 n:Xb:A[0] n:R1:1 1000", "Xa i n:Xa:Y inv", "Xb n:Xb:A[0] o inv"];
    assert_eq!(cards(&annotated, "top"), expected);
    assert_eq!(annotated.ideal_nets, ["i", "o", "0"]);
    Ok(())
}

/// Hierarchical names of a SPEF file are the names that `flatten` makes.
#[test]
fn a_flattened_netlist_is_annotated_by_path() -> Result<()> {
    let hierarchy = "h\n.subckt s p\nQ1 p b 0 npn\nQ2 b p 0 0 pnp\n.ends\n.subckt top p\nX1 p s\nX2 p s\n.ends";
    let flat = Netlist { subcircuits: vec![flatten(&netlist(hierarchy), "top")?], ..Netlist::default() };
    let body = "*D_NET X1/b 0\n*CONN\n*I X1/Q1:B I\n*I Q\\.X1\\.Q2:COLLECTOR O\n*RES\n5 X1/Q1:B Q\\.X1\\.Q2:COLLECTOR 0.001\n*END";
    let annotated = back_annotate(&flat, "top", &read_spef(&spef(body))?, "0")?;
    let expected = [
        ".subckt top p",
        "Q.X1.Q1 p X1.b:Q.X1.Q1:B 0 npn",
        "Q.X1.Q2 X1.b:Q.X1.Q2:C p 0 0 pnp",
        "Q.X2.Q1 p X2.b 0 npn",
        "Q.X2.Q2 X2.b p 0 0 pnp",
        "R.X1.b.5 X1.b:Q.X1.Q1:B X1.b:Q.X1.Q2:C 1",
    ];
    assert_eq!(cards(&annotated, "top"), expected);
    Ok(())
}

/// The far end of a coupling capacitor on a net without a section is that ideal net, however the file
/// names the place.
#[test]
fn coupling_to_an_ideal_net_goes_to_the_net() -> Result<()> {
    let circuit = "c\n.subckt t a b c\nR1 a b 1\nR2 c 0 1\n.ends";
    let body = "*D_NET a 0\n*CONN\n*P a I\n*I R1:1 B\n*CAP\n1 a R1:2 0.001\n2 a b:5 0.002\n3 a b 0.003\n4 R2:X a 0.004\n5 a a:1 0.005\n*END";
    let refusal = back_annotate(&netlist(circuit), "t", &read_spef(&spef(body))?, "0").expect_err("no pin X").to_string();
    assert!(refusal.contains("the SPEF pin \"R2:X\" is not in the netlist: the pins of \"R2\" are [\"1\", \"2\"]"), "{refusal}");

    // Without a connection R1:2 is node 2 of a net R1, which the circuit does not have.
    let refusal = back_annotate(&netlist(circuit), "t", &read_spef(&spef(&body.replace("R2:X", "c")))?, "0").expect_err("no net R1").to_string();
    assert!(refusal.contains("the SPEF node \"R1:2\" is not in the subcircuit"), "{refusal}");

    let body = body.replace("R2:X", "c").replace("R1:2", "M1:B").replace("R1:1", "M1:G");
    let circuit = "c\n.subckt t a b c\nM1 c a c B nch\n.ends";
    let annotated = back_annotate(&netlist(circuit), "t", &read_spef(&spef(&body))?, "0")?;
    let expected = [".subckt t a b c", "M1 c a c b nch", "C.a.1 a b 1f", "C.a.2 a b 2f", "C.a.3 a b 3f", "C.a.4 c a 4f", "C.a.5 a a 5f"];
    assert_eq!(cards(&annotated, "t"), expected);
    Ok(())
}

#[test]
fn what_has_no_counterpart_is_refused_by_name() {
    type Change = fn(&str) -> String;
    let changes: [(Change, &str); 30] = [
        (|s| s.replace("*D_NET out", "*D_NET nout").replace("out:", "nout:"), "the SPEF net \"nout\" is not in the subcircuit \"buf\""),
        (|s| s.replace("MP2", "MP3"), "the SPEF instance \"MP3\" is not in the subcircuit \"buf\""),
        (|s| s.replace("MP2:D O", "MP2:Z O"), "net \"out\" is annotated, but its *CONN section lacks the pin D of \"MP2\""),
        (|s| s.replace("*I MP2:D O\n", ""), "net \"out\" is annotated, but its *CONN section lacks the pin D of \"MP2\""),
        (|s| s.replace("*P out O\n", ""), "net \"out\" is annotated, but its *CONN section lacks the port of that name"),
        (
            |s| s.replace("*P out O\n", "*P out O\n*I MN2:Z O\n"),
            "\"MN2:Z\" is not in the netlist: the pins of \"MN2\" are [\"D\", \"G\", \"S\", \"B\"]",
        ),
        (
            |s| s.replace("*P out O\n", "*P out O\n*I MN2:S O\n"),
            "\"MN2:S\" is on net \"vss\" in the netlist, but the SPEF net that lists it is \"out\"",
        ),
        (|s| s.replace("*P out O\n", "*P out O\n*I MN2:DRAIN O\n"), "\"MN2:D\" and \"MN2:DRAIN\" are the same terminal"),
        (|s| s.replace("*P out O\n", "*P out O\n*I mn2:d O\n"), "\"mn2:d\" and \"MN2:D\" are the same terminal"),
        (|s| s.replace("*P in I\n", "*P in I\n*P IN I\n"), "no resistors of net \"in\" lead from \"in\" to \"IN\""),
        (|s| s.replace("*P out O\n", "*P out O\n*P OUT O\n"), "\"OUT\" is the second one that stands for the port \"out\""),
        (|s| s.replace("*P out O\n", "*P out O\n*P q O\n"), "the SPEF port \"q\" is not in the subcircuit \"buf\""),
        (|s| s.replace("*P out O\n", "*P out O\n*P mid O\n"), "the SPEF port \"mid\" is not in the subcircuit \"buf\""),
        (|s| s.replace("*P out O\n", "*P out O\n*P vdd O\n"), "\"vdd\" is on net \"vdd\" in the netlist, which is not the SPEF net"),
        (|s| s.replace("vdd:3", "vcc:3"), "the SPEF node \"vcc:3\" is not in the subcircuit \"buf\""),
        (|s| s.replace("vdd:3", "OUT:3"), "\"OUT:3\" is on net \"out\" in the netlist, which is not the SPEF net"),
        (|s| format!("{s}*D_NET OUT 0\n*END"), "the SPEF nets \"out\" and \"OUT\" are both the net \"out\""),
        (|s| format!("*PORTS\nIN I\nclk I\n{s}"), "the SPEF port \"clk\" is not in the subcircuit \"buf\""),
        (|s| format!("*PORTS\nmid I\n{s}"), "the SPEF port \"mid\" is not in the subcircuit \"buf\""),
        (|s| format!("*PORTS\nin I\nout O\nIN I\n{s}"), "the SPEF port \"IN\" is the second one in *PORTS that stands for the port \"in\""),
        (|s| format!("*PORTS\nin I\nin O\n{s}"), "the SPEF port \"in\" is the second one in *PORTS that stands for the port \"in\""),
        // The first of several is named.
        (|s| s.replace("*P out O\n", "*P out O\n*I MN2:Y O\n*I MN2:X O\n*I MN1:Z O\n*I MN2:W O\n"), "the SPEF pin \"MN2:Y\" is not in the netlist"),
        // Coupling that the two nets do not agree on.
        (|s| s.replace("2 out:9 mid:1 0.00025\n", ""), "net \"mid\", capacitor 3: the net at the other end does not list"),
        (|s| s.replace("2 out:9 mid:1 0.00025", "2 out:9 mid:1 0.00026"), "net \"mid\", capacitor 3: the net at the other end does not list"),
        (|s| s.replace("2 out:9 mid:1 0.00025", "2 out:8 mid:1 0.00025"), "net \"mid\", capacitor 3: the net at the other end does not list"),
        (|s| s.replace("2 out:9 mid:1 0.00025\n", "2 out:9 mid:1 0.00025\n3 out:9 mid:1 0.00025\n"), "net \"mid\", capacitor 3: the net"),
        // Resistors that leave a pin or a node open.
        (|s| s.replace("5 mid:2 MP2:g 0\n", ""), "no resistors of net \"mid\" lead from \"MN1:D\" to \"MP2:g\""),
        (|s| s.replace("1 mid:1 0.001\n", "1 mid:7 0.001\n"), "no resistors of net \"mid\" lead from \"MN1:D\" to \"mid:7\""),
        (
            |s| s.replace("in:1 mid:1 0.0005", "in:1 mid:8 0.0005").replace("mid:1 in:1 0.0005", "mid:8 in:1 0.0005"),
            "lead from \"MN1:D\" to \"mid:8\"",
        ),
        (|s| s.replace("3 MN1:G 0.001\n", "1 MN1:G 0.001\n"), "two devices would be named \"C.in.1\""),
    ];
    for (change, reason) in changes {
        let text = change(BUFFER_SPEF);
        assert_ne!(text, BUFFER_SPEF);
        let parasitics = read_spef(&spef(&text)).expect(reason);
        let refusal = back_annotate(&netlist(BUFFER), "buf", &parasitics, "0").expect_err(reason).to_string();
        assert!(refusal.starts_with("pex::back_annotate ") && refusal.contains(reason), "{reason:?} gave {refusal}");
    }
}

#[test]
fn circuits_that_cannot_take_the_parasitics_are_refused() -> Result<()> {
    let body = "*D_NET n 0\n*CONN\n*I R1:1 B\n*I X1:p B\n*RES\n1 R1:1 n:1 1\n2 n:1 X1:p 1\n*END";
    let leaf = ".subckt s p\nR1 p 0 1\n.ends";
    let refused = |circuit: &str, subcircuit: &str, body: &str, ground: &str, reason: &str| {
        let refusal = back_annotate(&netlist(circuit), subcircuit, &read_spef(&spef(body)).unwrap(), ground).expect_err(reason).to_string();
        assert!(refusal.contains(reason), "{reason:?} gave {refusal}");
    };
    let top = |cards: &str| format!("t\n.subckt top\nR1 n 0 1\nX1 n s\n{cards}\n.ends\n{leaf}");
    assert!(back_annotate(&netlist(&top("")), "top", &read_spef(&spef(body))?, "0").is_ok());
    refused(&top(""), "missing", body, "0", "does not define the subcircuit \"missing\"");
    refused(&top(""), "top", body, "vss", "the ground net \"vss\" is not in the subcircuit \"top\"");
    refused(&top(""), "top", body, "N", "the ground net \"N\" has a *D_NET section");
    refused(&top("").replace(leaf, ""), "top", body, "0", "terminal 1 of \"X1\" has no name: the netlist does not define its subcircuit");
    refused(&top("").replace("X1 n s", "X1 n q s"), "top", body, "0", "terminal 1 of \"X1\" has no name");
    // A pin that a net does not reach cannot be checked either, unless the netlist has the subcircuit.
    let far = body.replace("*RES", "*CAP\n1 n:1 X2:A 1\n*RES");
    refused(&top("X2 q nand"), "top", &far, "0", "the SPEF pin \"X2:A\" cannot be matched: the netlist does not define the subcircuit of \"X2\"");
    refused(&top("X2 q s"), "top", &far, "0", "the SPEF pin \"X2:A\" is not in the netlist: the pins of \"X2\" are [\"p\"]");
    refused(&top(""), "top", &body.replace("*RES", "*CAP\n4 n:1 2e17\n*RES"), "0", "net \"n\": a sum has too many digits to be exact");
    refused(&top("R2 N:1 0 1"), "top", body, "0", "a node would be named \"n:1\", but there is another net with that name");
    refused(&top("R2 n:1 0 1").replace(" n ", " N "), "top", body, "0", "a node would be named \"N:1\", but there is another net with that name");
    refused(&top("R.N.1 a 0 1"), "top", body, "0", "two devices would be named \"R.n.1\"");
    refused(&top(""), "top", "*D_NET 0 0\n*CONN\n*I R1:2 B\n*RES\n1 R1:2 0:1 1\n*END", "0", "net \"0\" is ground everywhere");
    // Only a path stands for the names that `flatten` makes.
    let made = top("M.M1 n 0 0 0 nch");
    refused(&made, "top", "*D_NET n 0\n*CONN\n*I M1:D B\n*END", "0", "the SPEF instance \"M1\" is not in the subcircuit \"top\"");
    let both = ".subckt top\nM.X1.M1 n n n n nch\nX1.M1 n s\n.ends";
    refused(&format!("t\n{both}\n{leaf}"), "top", "*D_NET n 0\n*CONN\n*I X1/M1:D B\n*END", "0", "could be \"X1.M1\" or \"M.X1.M1\"");

    let mut repeated = netlist(&top(""));
    let copy = repeated.subcircuits[0].devices[0].clone();
    repeated.subcircuits[0].devices.push(copy);
    assert!(back_annotate(&repeated, "top", &read_spef(&spef(body))?, "0").is_err_and(|refusal| refusal.to_string().contains("two elements named")));
    let mut redefined = netlist(&top(""));
    redefined.subcircuits.push(redefined.subcircuits[1].clone());
    let refusal = back_annotate(&redefined, "top", &read_spef(&spef(body))?, "0").expect_err("defined twice").to_string();
    assert!(refusal.contains("defines the subcircuit \"s\" twice"), "{refusal}");
    let mut unreadable = read_spef(&spef(body))?;
    unreadable.nets[0].resistors[0].value = "1k".into();
    let refusal = back_annotate(&netlist(&top("")), "top", &unreadable, "0").expect_err("not a decimal").to_string();
    assert!(refusal.starts_with("pex::back_annotate ") && refusal.contains("net \"n\", resistor 1: \"1k\" is not a canonical decimal"), "{refusal}");
    Ok(())
}

/// Each name of each terminal, by its position on the card. A net with one pin matches at that position only.
#[test]
fn the_terminals_of_every_device_have_names() -> Result<()> {
    let devices: [(&str, &[[&str; 2]]); 7] = [
        ("M1 n0 n1 n2 n3 nch", &[["D", "drain"], ["G", "gate"], ["S", "source"], ["B", "bulk"]]),
        ("Q1 n0 n1 n2 n3 npn", &[["C", "collector"], ["B", "base"], ["E", "emitter"], ["S", "substrate"]]),
        ("Q1 n0 n1 n2 npn", &[["C", "collector"], ["B", "base"], ["E", "emitter"]]),
        ("D1 n0 n1 dio", &[["A", "anode"], ["K", "cathode"]]),
        ("R1 n0 n1 1", &[["1", "1"], ["2", "2"]]),
        ("C1 n0 n1 1", &[["1", "1"], ["2", "2"]]),
        ("L1 n0 n1 1", &[["1", "1"], ["2", "2"]]),
    ];
    for (card, terminals) in devices {
        let circuit = netlist(&format!("t\n.subckt t\n{card}\n.ends"));
        for (position, names) in terminals.iter().enumerate() {
            for (name, net) in names.iter().flat_map(|name| (0..terminals.len()).map(move |net| (name, net))) {
                let body = format!("*D_NET n{net} 0\n*CONN\n*I {}:{name} B\n*END", &card[..2]);
                let result = back_annotate(&circuit, "t", &read_spef(&spef(&body))?, "0");
                assert_eq!(result.is_ok(), net == position, "{card}: {name} on n{net} gave {result:?}");
            }
        }
    }
    Ok(())
}

/// Splitting a net takes its name away, and tools connect these names to nets elsewhere by name.
#[test]
fn a_global_net_is_only_split_at_a_port() -> Result<()> {
    for net in ["gnd", "GND", "vdd!"] {
        let circuit = |ports: &str| ngspice(&format!("g\n.subckt t a {ports}\nR1 a {net} 1\nR2 a {net} 1\n.ends"));
        let resistors = format!("*D_NET {net} 0\n*CONN\n*I R1:2 B\n*I R2:2 B\n*CAP\n1 R1:2 0.001\n*RES\n1 R1:2 R2:2 1\n*END");
        let refusal = back_annotate(&circuit(""), "t", &read_spef(&spef(&resistors))?, "0").expect_err(net);
        assert!(
            matches!(&refusal, Refusal::Unsupported { reason, .. } if reason.contains(&format!("{net:?}")) && reason.contains("its nodes would not have that name")),
            "{refusal}"
        );

        // The port keeps the name, and so does a net that stays in one piece.
        let with_port = resistors.replace("*CONN", &format!("*CONN\n*P {net} B")).replace("*RES", &format!("*RES\n0 {net} R1:2 1"));
        assert!(back_annotate(&circuit(net), "t", &read_spef(&spef(&with_port))?, "0").is_ok());
        let whole = resistors.replace("*RES\n1 R1:2 R2:2 1\n", "");
        assert!(back_annotate(&circuit(""), "t", &read_spef(&spef(&whole))?, "0").is_ok());
    }
    Ok(())
}

/// The netlist, the SPEF and the caller can each use another name for it.
#[test]
fn the_ground_is_one_net_by_each_of_its_names() -> Result<()> {
    let names = ["0", "gnd", "GND"];
    let body = |net: &str| format!("*D_NET {net} 0\n*CONN\n*I R1:2 B\n*I R2:2 B\n*CAP\n1 R1:2 0.001\n2 {net}:1 a:1 0.002\n*END");
    for at in 0..81 {
        let [own, other, spef_name, ground] = [at / 27, at / 9 % 3, at / 3 % 3, at % 3].map(|name| names[name]);
        let circuit = ngspice(&format!("t\n.subckt t a\nR1 a {own} 1\nR2 a {other} 1\n.ends"));
        let annotate = |body: &str| back_annotate(&circuit, "t", &read_spef(&spef(body))?, ground);
        // Capacitors alone leave it one net, so there is one name for it.
        let annotated = annotate(&body(spef_name))?;
        assert_eq!(annotated.ideal_nets, ["a"]);
        let expected = [
            ".subckt t a".to_owned(),
            format!("R1 a {own} 1"),
            format!("R2 a {own} 1"),
            format!("C.{own}.1 {own} {own} 1f"),
            format!("C.{own}.2 {own} a 2f"),
        ];
        assert_eq!(cards(&annotated, "t")[..5], expected);
        // Its nodes would be other nets, and a second section would be about the same net.
        let split = body(spef_name).replace("*END", "*RES\n1 R1:2 R2:2 1\n2 R2:2 0:1 1\n*END").replace("0:1", &format!("{spef_name}:1"));
        assert!(annotate(&split).is_err_and(|refusal| refusal.to_string().contains(&format!("net {own:?} is ground everywhere"))));
        let another = names.iter().find(|name| !name.eq_ignore_ascii_case(spef_name)).unwrap();
        let twice = format!("{}\n*D_NET {another} 0\n*CONN\n*END", body(spef_name));
        assert!(annotate(&twice).is_err_and(|refusal| refusal.to_string().contains("are both the net")));
    }
    // A subcircuit that does not use the ground gets it as 0.
    for ground in names {
        let circuit = ngspice("t\n.subckt t a b\nR1 a b 1\n.ends");
        let annotated = back_annotate(&circuit, "t", &read_spef(&spef("*D_NET a 0\n*CONN\n*P a I\n*I R1:1 B\n*CAP\n1 a 0.001\n*END"))?, ground)?;
        assert_eq!(cards(&annotated, "t")[2], "C.a.1 a 0 1f");
    }
    Ok(())
}

/// The port `GND` is the ground, so what is on `0` is on it as well.
#[test]
fn a_port_named_gnd_has_the_terminals_on_0_too() -> Result<()> {
    let circuit = ngspice("t\n.subckt t a GND\nR1 a gnd 1\nR2 a 0 1\n.ends");
    let body =
        "*D_NET gnd 0.003\n*CONN\n*P 0 B\n*I R1:2 B\n*I R2:2 B\n*CAP\n1 R1:2 0.001\n2 0:7 0.002\n*RES\n1 0 0:7 1\n2 0:7 R1:2 2\n3 0:7 R2:2 3\n*END";
    for body in [body.replace("D_NET gnd", "D_NET 0"), body.replace("0:7", "gnd:7").replace("*P 0", "*P gnd").replace("1 0 ", "1 gnd ")] {
        for ground in ["0", "gnd"] {
            let annotated = back_annotate(&circuit, "t", &read_spef(&spef(&body))?, ground)?;
            let expected = [
                ".subckt t a GND",
                "R1 a GND:R1:2 1",
                "R2 a GND:R2:2 1",
                "R.GND.1 GND GND:7 1k",
                "R.GND.2 GND:7 GND:R1:2 2k",
                "R.GND.3 GND:7 GND:R2:2 3k",
                "C.GND.1 GND:R1:2 GND 1f",
                "C.GND.2 GND:7 GND 2f",
            ];
            let ohms = |card: String| card.replace(" 1000", " 1k").replace(" 2000", " 2k").replace(" 3000", " 3k");
            assert_eq!(cards(&annotated, "t").into_iter().map(ohms).collect::<Vec<_>>()[..8], expected);
        }
        let lacks =
            body.replace("*I R2:2 B\n", "").lines().filter(|line| !line.starts_with("3 ")).map(|line| format!("{line}\n")).collect::<String>();
        let refusal = back_annotate(&circuit, "t", &read_spef(&spef(&lacks))?, "0").expect_err("a pin is missing").to_string();
        assert!(refusal.contains("net \"GND\" is annotated, but its *CONN section lacks the pin 2 of \"R2\""), "{refusal}");
    }
    Ok(())
}

/// ngspice would put the port on the ground, on the other side of the resistors.
#[test]
fn a_port_named_gnd_of_an_instance_gets_no_resistors_in_front_of_it() -> Result<()> {
    let cell = |port: &str| format!(".subckt inv a {port}\nR1 a {port} 1\n.ends");
    for (outer, port, is_refused) in [("gnd", "GND", true), ("vss", "gnd", true), ("gnd", "vss", false), ("vss", "vss", false)] {
        let circuit = ngspice(&format!("t\n.subckt t a {outer}\nX1 a {outer} inv\n.ends\n{}", cell(port)));
        let body = format!("*D_NET {outer} 0\n*CONN\n*P {outer} B\n*I X1:{port} B\n*CAP\n1 X1:{port} 0.001\n*RES\n1 {outer} X1:{port} 1\n*END");
        let found = back_annotate(&circuit, "t", &read_spef(&spef(&body))?, "0");
        match found {
            Err(refusal) if is_refused => {
                let expected = format!("the port {port:?} of \"X1\" would be behind the resistors of net {outer:?}");
                assert!(matches!(&refusal, Refusal::Unsupported { reason, .. } if reason.starts_with(&expected)), "{refusal}");
            }
            found => {
                let pin = format!("{outer}:X1:{port}");
                assert_eq!((is_refused, &found?.netlist.subcircuits[0].instances[0].connections[..]), (false, &["a".to_owned(), pin][..]));
            }
        }
        // Without resistors the net of the instance is the same one as before.
        let whole = body.split("*RES").next().unwrap().to_owned() + "*END";
        let annotated = back_annotate(&circuit, "t", &read_spef(&spef(&whole))?, "0")?.netlist;
        assert_eq!(annotated.subcircuits[0].instances, circuit.subcircuits[0].instances);
    }
    // Flattened first, the ground of the cell is behind the resistors as in the layout.
    let circuit = ngspice(&format!("t\n.subckt t a gnd\nX1 a gnd inv\n.ends\n{}", cell("GND")));
    let circuit = Netlist { subcircuits: vec![flatten(&circuit, "t")?], ..Netlist::default() };
    let body = "*D_NET gnd 0\n*CONN\n*P gnd B\n*I X1/R1:2 B\n*RES\n1 gnd X1/R1:2 1\n*END";
    let annotated = back_annotate(&circuit, "t", &read_spef(&spef(body))?, "0")?;
    assert_eq!(cards(&annotated, "t")[1], "R.X1.R1 a gnd:R.X1.R1:2 1");
    Ok(())
}

/// A net that the netlist declares global is one in every tool, whatever its name.
#[test]
fn a_declared_global_net_is_only_split_at_a_port() -> Result<()> {
    let circuit = |ports: &str| {
        let text = format!("g\n.global VDD n:1\n.subckt t a {ports}\nR1 a vdd 1\nR2 a vdd 1\nR3 n 0 1\n.ends");
        parse(&text, Dialect::Ngspice).expect("a netlist")
    };
    let body = "*D_NET vdd 0\n*CONN\n*I R1:2 B\n*I R2:2 B\n*RES\n1 R1:2 R2:2 1\n*END";
    let refusal = back_annotate(&circuit(""), "t", &read_spef(&spef(body))?, "0").expect_err("a global net").to_string();
    assert!(refusal.contains("net \"vdd\" is global, and its nodes would not have that name"), "{refusal}");
    let with_port = body.replace("*CONN", "*CONN\n*P vdd B").replace("*RES", "*RES\n0 vdd R1:2 1");
    assert_eq!(back_annotate(&circuit("vdd"), "t", &read_spef(&spef(&with_port))?, "0")?.netlist.globals, ["VDD", "n:1"]);
    // A new node cannot take the name of a global net either, though nothing in the subcircuit uses it.
    let node = "*D_NET n 0\n*CONN\n*I R3:1 B\n*RES\n1 R3:1 n:1 1\n*END";
    let refusal = back_annotate(&circuit(""), "t", &read_spef(&spef(node))?, "0").expect_err("a global name").to_string();
    assert!(refusal.contains("a node would be named \"n:1\", but there is another net with that name"), "{refusal}");
    Ok(())
}

/// A source has no pins in a layout, and it is not passed over.
#[test]
fn a_source_on_an_annotated_net_is_refused() -> Result<()> {
    for source in ["V1 n 0 1", "I1 n 0 1"] {
        let circuit = netlist(&format!("t\n.subckt top\nR1 n q 1\n{source}\n.ends"));
        let refused = |body: &str, reason: &str| {
            let refusal = back_annotate(&circuit, "top", &read_spef(&spef(body)).expect(body), "0").expect_err(reason).to_string();
            assert!(refusal.contains(reason), "{reason:?} gave {refusal}");
        };
        let name = &source[..2];
        refused("*D_NET n 0\n*CONN\n*I R1:1 B\n*END", &format!("net \"n\" is annotated, but \"{name}\" on it is no part of a layout"));
        let pin = format!("*D_NET q 0\n*CONN\n*I R1:2 B\n*CAP\n1 R1:2 {name}:p 1\n*END");
        refused(&pin, &format!("the SPEF pin \"{name}:p\" cannot be matched: \"{name}\" is no part of a layout"));
        let beside = "*D_NET q 0\n*CONN\n*I R1:2 B\n*END";
        assert_eq!(back_annotate(&circuit, "top", &read_spef(&spef(beside))?, "0")?.netlist, circuit);
    }
    Ok(())
}

/// Canonical decimals of every length up to 36 digits, 18 of them after the point.
fn values() -> impl Strategy<Value = String> {
    ("[1-9][0-9]{0,17}|0", "[0-9]{0,17}[1-9]|").prop_map(|(whole, fraction)| if fraction.is_empty() { whole } else { format!("{whole}.{fraction}") })
}

proptest! {
    /// SiliconCraft reads every value that it adds, exactly, and works with the circuit.
    #[test]
    fn added_values_are_read_exactly(capacitance in values(), resistance in values()) {
        // The units of the file are 1 PF and 1 KOHM.
        let body = "*D_NET a 0\n*CONN\n*P a I\n*I R1:1 B\n*CAP\n1 a 1\n*RES\n1 a R1:1 1\n*END";
        let mut parasitics = read_spef(&spef(body))?;
        parasitics.nets[0].capacitors[0].value.clone_from(&capacitance);
        parasitics.nets[0].resistors[0].value.clone_from(&resistance);
        let annotated = back_annotate(&netlist("t\n.subckt top a\nR1 a 0 1\n.ends"), "top", &parasitics, "0")?.netlist;

        let devices = &annotated.subcircuits[0].devices;
        let value = |device: &DeviceInstance| parse_spice_number(device.value.as_deref().unwrap());
        prop_assert_eq!(devices.iter().map(|device| device.name.as_str()).collect::<Vec<_>>(), ["R1", "R.a.1", "C.a.1"]);
        prop_assert_eq!(value(&devices[1])?, resistance);
        // Fifteen places from femtofarads to farads, by moving the point in the text.
        let (whole, fraction) = capacitance.split_once('.').unwrap_or((&capacitance, ""));
        let moved = format!("{whole:0>16}");
        let (whole, places) = moved.split_at(moved.len() - 15);
        let whole = match whole.trim_start_matches('0') { "" => "0", whole => whole };
        let farads = format!("{whole}.{places}{fraction}");
        prop_assert_eq!(value(&devices[2])?, farads.trim_end_matches('0').trim_end_matches('.'));

        prop_assert_eq!(&resolve_parameters(&annotated)?, &annotated);
        prop_assert_eq!(&flatten(&annotated, "top")?, &annotated.subcircuits[0]);
        // As a parameter of a calculation too.
        let mut doubled = annotated.clone();
        doubled.subcircuits[0].devices[2].value = Some(format!("{{{capacitance}f*1}}"));
        prop_assert_eq!(value(&flatten(&doubled, "top")?.devices[2])?, value(&devices[2])?);
    }
}

/// `r1:2` could be node 2 of the ideal net `r1`, or the pin of `R1` on the ideal net `b`.
#[test]
fn a_place_on_an_ideal_net_that_could_be_a_pin_is_refused() -> Result<()> {
    let circuit = netlist("c\n.subckt t a b r1\nR1 a b 1\nR2 a r1 1\n.ends");
    let annotate = |place: &str| {
        let body = format!("*D_NET a 0\n*CONN\n*P a I\n*I R1:1 B\n*I R2:1 B\n*CAP\n1 a {place} 0.001\n2 a R1:3 0.001\n*END");
        back_annotate(&circuit, "t", &read_spef(&spef(&body))?, "0")
    };
    let refusal = annotate("r1:2").expect_err("two meanings").to_string();
    assert!(refusal.contains("\"r1:2\" could be a node of the net \"r1\" or a pin of \"R1\""), "{refusal}");
    assert_eq!(cards(&annotate("r1:3")?, "t")[3..], ["C.a.1 a r1 1f", "C.a.2 a r1 1f"]);

    // In the section of net r1 itself the text can only be its node.
    let own = "*D_NET r1 0\n*CONN\n*P r1 I\n*I R2:2 B\n*CAP\n1 r1:2 0.001\n*END";
    assert_eq!(cards(&back_annotate(&circuit, "t", &read_spef(&spef(own))?, "0")?, "t")[3..], ["C.r1.1 r1 0 1f"]);
    Ok(())
}

#[test]
fn a_name_that_many_nodes_share_is_taken_apart_once() {
    let mut taken_apart = Vec::new();
    let names = ["a", "b", "a", "a"].map(Name::from);
    let mut length = once_per_name(|name| {
        taken_apart.push(name.clone());
        name.len()
    });
    assert_eq!(names.iter().map(&mut length).collect::<Vec<_>>(), [1; 4]);
    drop(length);
    assert_eq!(taken_apart, ["a", "b"].map(Name::from));
}

/// A netlist has no limit on names, so a million instances could each fold a port of a megabyte.
#[test]
fn a_port_too_long_for_a_spef_name_is_not_looked_up() -> Result<()> {
    let circuit = |length| netlist(&format!("t\n.subckt top\nX1 n m s\n.ends\n.subckt s {} Q\nR1 q 0 1\n.ends", "p".repeat(length)));
    for (length, count) in [(4096, 2), (4097, 0)] {
        let netlist = circuit(length);
        let top = Circuit::new(&netlist, &netlist.subcircuits[0])?;
        assert_eq!(top.pin_keys(0, 0).count(), count);
        assert_eq!(top.pin_keys(0, 1).next(), Some((0, "q".into())));
        // The other pins still match.
        let annotated = back_annotate(&netlist, "top", &read_spef(&spef("*D_NET m 0\n*CONN\n*I X1:Q B\n*END"))?, "0")?;
        assert_eq!(annotated.ideal_nets, ["n"]);
    }
    Ok(())
}

/// The pins of many instances can share one long name in the file.
#[test]
fn the_names_of_pins_count_towards_the_limit() -> Result<()> {
    let name = "p".repeat(4000);
    let count = 5000;
    let instances: String = (0..count).map(|at| format!("X{at} n s\n")).collect();
    let pins: String = (0..count).map(|at| format!("*I X{at}:*1 I\n")).collect();
    let circuit = netlist(&format!("t\n.subckt top\n{instances}.ends\n.subckt s p\nR1 p 0 1\n.ends"));
    let parasitics = read_spef(&spef(&format!("*NAME_MAP\n*1 {name}\n*D_NET n 0\n*CONN\n{pins}*END")))?;
    let limited = annotate_within(&circuit, "top", &parasitics, "0", 10_000_000);
    assert!(matches!(&limited, Err(Refusal::Unsupported { reason, .. }) if reason.contains("1 GiB")), "{:?}", limited.map(|_| ()));
    Ok(())
}

/// A net of 4000 bytes that stays whole is still copied for each of its pins, twice.
#[test]
fn the_name_of_a_whole_net_counts_for_each_pin() -> Result<()> {
    let name = "n".repeat(4000);
    let count = 5000;
    let resistors: String = (0..count).map(|at| format!("R{at} {name} 0 1\n")).collect();
    let pins: String = (0..count).map(|at| format!("*I R{at}:1 B\n")).collect();
    let circuit = netlist(&format!("t\n.subckt top\n{resistors}.ends"));
    let parasitics = read_spef(&spef(&format!("*NAME_MAP\n*1 {name}\n*D_NET *1 0\n*CONN\n{pins}*END")))?;
    assert!(annotate_within(&circuit, "top", &parasitics, "0", 30_000_000).is_err());
    assert!(annotate_within(&circuit, "top", &parasitics, "0", 45_000_000).is_ok());
    Ok(())
}

/// Short words take more memory than their text, so each counts for 64 bytes more.
#[test]
fn many_short_names_reach_the_limit_too() -> Result<()> {
    let count = 1000;
    let capacitors: String = (0..count).map(|id| format!("{id} a 1\n")).collect();
    let parasitics = read_spef(&spef(&format!("*D_NET a 0\n*CONN\n*P a I\n*I R1:1 B\n*CAP\n{capacitors}*END")))?;
    let circuit = netlist("t\n.subckt top a\nR1 a 0 1\n.ends");
    assert!(annotate_within(&circuit, "top", &parasitics, "0", count * 5 * 64).is_err());
    assert!(annotate_within(&circuit, "top", &parasitics, "0", count * 5 * 80).is_ok());
    Ok(())
}

/// A name of 4000 bytes that the file holds once is in the netlist for each end of each element.
#[test]
fn the_added_text_has_a_limit() -> Result<()> {
    let name = "n".repeat(4000);
    let resistors: String = (1..=1000).map(|id| format!("{id} *1:{id} *1:{} 1\n", id + 1)).collect();
    let body = format!("*NAME_MAP\n*1 {name}\n*D_NET *1 0\n*CONN\n*I R1:1 B\n*RES\n0 R1:1 *1:1 1\n{resistors}*END");
    let (circuit, parasitics) = (netlist(&format!("t\n.subckt top\nR1 {name} 0 1\n.ends")), read_spef(&spef(&body))?);
    let limited = annotate_within(&circuit, "top", &parasitics, "0", 10_000_000);
    assert!(matches!(&limited, Err(Refusal::Unsupported { reason, .. }) if reason.contains("1 GiB")), "{limited:?}");
    assert_eq!(annotate_within(&circuit, "top", &parasitics, "0", 40_000_000)?.netlist.subcircuits[0].devices.len(), 1002);
    Ok(())
}

/// A long chain of resistors is walked without recursion.
#[test]
fn a_net_can_have_many_nodes_in_a_row() -> Result<()> {
    let count = 200_000;
    let resistors: String = (1..count).map(|id| format!("{id} a:{id} a:{} 1\n", id + 1)).collect();
    let body = format!("*D_NET a 0\n*CONN\n*P a I\n*I R1:1 B\n*RES\n0 a a:1 1\n{resistors}{count} a:{count} R1:1 1\n*END");
    let annotated = back_annotate(&netlist("t\n.subckt top a\nR1 a 0 1\n.ends"), "top", &read_spef(&spef(&body))?, "0")?;
    assert_eq!(annotated.netlist.subcircuits[0].devices.len(), count + 2);
    Ok(())
}

const NETS: usize = 5;

/// Choices from which [`design`] makes a circuit and parasitics that belong together.
#[derive(Debug, Clone)]
struct Choices {
    ports: usize,
    devices: Vec<[usize; 4]>,
    nets: Vec<NetChoices>,
    /// Two nets, a node on each, whether the capacitor goes to ground, and its value.
    capacitors: Vec<(usize, usize, Pick, Pick, bool, u16)>,
}

#[derive(Debug, Clone)]
struct NetChoices {
    annotated: bool,
    has_resistors: bool,
    internal_nodes: u64,
    /// For each node a key to order it, its parent among the nodes before it, and the resistance to it.
    tree: Vec<(u32, Pick, u16)>,
}

fn choices() -> impl Strategy<Value = Choices> {
    let tree = prop::collection::vec((any::<u32>(), any::<Pick>(), any::<u16>()), 30);
    let net = (prop::bool::weighted(0.8), prop::bool::weighted(0.8), 0_u64..4, tree)
        .prop_map(|(annotated, has_resistors, internal_nodes, tree)| NetChoices { annotated, has_resistors, internal_nodes, tree });
    let capacitor = (0..NETS, 0..NETS, any::<Pick>(), any::<Pick>(), prop::bool::weighted(0.3), any::<u16>());
    (
        0..=NETS,
        prop::collection::vec([0..NETS, 0..NETS, 0..NETS, 0..NETS], 1..6),
        prop::collection::vec(net, NETS),
        prop::collection::vec(capacitor, 0..12),
    )
        .prop_map(|(ports, devices, nets, capacitors)| Choices { ports, devices, nets, capacitors })
}

/// A circuit, its parasitics, and the number of capacitors in them, not counting any twice.
fn design(choices: &Choices) -> (Netlist, Parasitics, usize) {
    let net_name = |net: usize| format!("n{net}");
    let devices = choices.devices.iter().enumerate().map(|(at, nets)| DeviceInstance {
        name: format!("M{at}"),
        element: 'M',
        terminals: nets.map(net_name).to_vec(),
        value: None,
        model: Some("nch".into()),
        parameters: Vec::new(),
        stimulus: None,
    });
    let ports = (0..choices.ports).map(net_name).collect();
    let circuit = Subcircuit { name: "top".into(), ports, devices: devices.collect(), ..Subcircuit::default() };

    // The nodes of each net: its port, its pins and its internal nodes.
    let nodes: Vec<Vec<Node>> = (0..NETS)
        .map(|net| {
            let port = (net < choices.ports).then(|| Node::Port(net_name(net).into()));
            let pins = choices.devices.iter().enumerate().flat_map(|(at, nets)| {
                let on_net = nets.iter().zip(["D", "G", "S", "B"]).filter(|(on, _)| **on == net);
                on_net.map(move |(_, pin)| Node::Pin { instance: format!("M{at}").into(), pin: pin.into() })
            });
            port.into_iter().chain(pins).collect()
        })
        .collect();
    let mut sections: Vec<Option<NetParasitics>> = Vec::new();
    let mut places = nodes.clone();
    for (net, NetChoices { annotated, has_resistors, internal_nodes, tree }) in choices.nets.iter().enumerate() {
        let name = Name::from(net_name(net));
        let used = !nodes[net].is_empty();
        places[net].extend((0..*internal_nodes).filter(|_| used).map(|index| Node::Internal { net: name.clone(), index }));
        let mut order: Vec<_> = places[net].iter().zip(tree).collect();
        order.sort_by_key(|(_, (key, ..))| *key);
        let resistors = (1..order.len()).map(|at| {
            let (node, (_, parent, ohms)) = order[at];
            Resistor { id: at as u64, a: order[parent.index(at)].0.clone(), b: node.clone(), value: ohms.to_string() }
        });
        let connection = |node: &Node| Connection { node: node.clone(), direction: Direction::Bidirectional, attributes: Attributes::default() };
        sections.push((*annotated && used).then(|| NetParasitics {
            net: name.clone(),
            total_capacitance: "0".into(),
            routing_confidence: None,
            connections: nodes[net].iter().map(connection).collect(),
            locations: Vec::new(),
            capacitors: Vec::new(),
            resistors: if *has_resistors { resistors.collect() } else { Vec::new() },
        }));
    }
    let mut count = 0;
    for (id, (net, other, node, to, grounded, value)) in choices.capacitors.iter().enumerate() {
        if places[*net].is_empty() || places[*other].is_empty() {
            continue;
        }
        let (node, to) = (node.get(&places[*net]).clone(), (!grounded).then(|| to.get(&places[*other]).clone()));
        let capacitor = Capacitor { id: id as u64, node: node.clone(), to: to.clone(), value: value.to_string() };
        count += usize::from(sections[*net].is_some() || (to.is_some() && sections[*other].is_some()));
        if let Some(section) = &mut sections[*net] {
            section.capacitors.push(capacitor);
        }
        // The other net lists it too, with its own number and its own node first.
        if let (Some(to), Some(section), true) = (to, &mut sections[*other], net != other) {
            section.capacitors.insert(0, Capacitor { id: 1000 + id as u64, node: to, to: Some(node), value: value.to_string() });
        }
    }
    let parasitics = Parasitics {
        header: Header::new("top"),
        power_nets: Vec::new(),
        ground_nets: Vec::new(),
        ports: Vec::new(),
        nets: sections.into_iter().flatten().collect(),
    };
    (Netlist { subcircuits: vec![circuit], ..Netlist::default() }, parasitics, count)
}

/// The sum of resistances from `start` to every place it reaches, along the one path to each.
fn distances<T: Ord + Clone>(resistors: &[(T, T, u64)], start: &T) -> BTreeMap<T, u64> {
    let mut found = BTreeMap::from([(start.clone(), 0)]);
    let mut pending = vec![start.clone()];
    while let Some(from) = pending.pop() {
        for (a, b, ohms) in resistors {
            let to = if *a == from {
                b
            } else if *b == from {
                a
            } else {
                continue;
            };
            if !found.contains_key(to) {
                found.insert(to.clone(), found[&from] + ohms);
                pending.push(to.clone());
            }
        }
    }
    found
}

fn check_design(choices: &Choices) -> TestCaseResult {
    let (netlist, parasitics, count) = design(choices);
    prop_assume!(!parasitics.nets.is_empty());
    let annotated = back_annotate(&netlist, "top", &parasitics, "0")?;
    prop_assert_eq!(&back_annotate(&netlist, "top", &read_spef(&write_spef(&parasitics)?)?, "0")?, &annotated);
    let reread = parse(&write(&annotated.netlist, Dialect::Spice3)?, Dialect::Spice3)?;
    prop_assert_eq!(&reread, &annotated.netlist);

    let (before, after) = (&netlist.subcircuits[0], &annotated.netlist.subcircuits[0]);
    let (kept, added) = after.devices.split_at(before.devices.len());
    let number = |device: &DeviceInstance| device.value.as_deref().unwrap().trim_end_matches('f').parse::<u64>().unwrap();
    let ends = |device: &DeviceInstance| (device.terminals[0].clone(), device.terminals[1].clone(), number(device));
    let resistors: Vec<_> = added.iter().filter(|device| device.element == 'R').map(ends).collect();
    let capacitors: Vec<_> = added.iter().filter(|device| device.element == 'C').map(ends).collect();
    prop_assert_eq!(capacitors.len(), count);
    // Where each terminal of the circuit is after annotation, by its name in the SPEF.
    let place = |node: &Node| match node {
        Node::Port(name) => name.to_string(),
        Node::Pin { instance, pin } => {
            let terminal = ["D", "G", "S", "B"].iter().position(|name| *name == &**pin).unwrap();
            kept.iter().find(|device| *device.name == **instance).unwrap().terminals[terminal].clone()
        }
        Node::Internal { .. } => String::new(),
    };

    for net in &parasitics.nets {
        let own: Vec<_> =
            net.resistors.iter().map(|resistor| (resistor.a.spelled(':'), resistor.b.spelled(':'), resistor.value.parse::<u64>().unwrap())).collect();
        let mut wire = BTreeSet::new();
        for from in &net.connections {
            let (model, result) = (distances(&own, &from.node.spelled(':')), distances(&resistors, &place(&from.node)));
            for to in &net.connections {
                let expected = if own.is_empty() { Some(&0) } else { model.get(&to.node.spelled(':')) };
                prop_assert_eq!(result.get(&place(&to.node)), expected, "{:?} to {:?}", from.node, to.node);
            }
            wire = result.into_keys().collect();
        }
        // Every capacitor that touches the wire, and no other, is one that the net lists.
        let touching = capacitors.iter().filter(|(a, b, _)| wire.contains(a) || wire.contains(b)).map(|(_, _, value)| value);
        prop_assert_eq!(touching.sum::<u64>().to_string(), net.listed_capacitance()?, "{}", net.net);
    }

    // Terminals on nets without a section stay where they were.
    let sections: BTreeSet<_> = parasitics.nets.iter().map(|net| net.net.to_string()).collect();
    for (before, after) in before.devices.iter().zip(kept) {
        for (net, now) in before.terminals.iter().zip(&after.terminals) {
            prop_assert!(sections.contains(net) || net == now);
        }
    }
    let circuit_nets: BTreeSet<_> = before.ports.iter().chain(before.devices.iter().flat_map(|device| &device.terminals)).cloned().collect();
    prop_assert_eq!(annotated.ideal_nets.into_iter().collect::<BTreeSet<_>>(), circuit_nets.difference(&sections).cloned().collect::<BTreeSet<_>>());
    Ok(())
}

/// The design with the net `n0` as the ground: each terminal on it has the next name of `picks`, and the SPEF has one name.
fn grounded(netlist: &Netlist, parasitics: &Parasitics, picks: &[usize], spef_name: &str) -> (Netlist, Parasitics) {
    let (mut netlist, mut parasitics) = (netlist.clone(), parasitics.clone());
    let mut picks = picks.iter().cycle();
    let circuit = &mut netlist.subcircuits[0];
    circuit.ports.iter_mut().filter(|port| *port == "n0").for_each(|port| *port = ["gnd", "GND"][picks.next().unwrap() % 2].to_owned());
    let terminals = circuit.devices.iter_mut().flat_map(|device| &mut device.terminals);
    terminals.filter(|net| *net == "n0").for_each(|net| *net = ["0", "gnd", "GND"][*picks.next().unwrap()].to_owned());

    let rename = |name: &mut Name| {
        if &**name == "n0" {
            *name = spef_name.into();
        }
    };
    let rename_node = |node: &mut Node| match node {
        Node::Port(name) | Node::Internal { net: name, .. } => rename(name),
        Node::Pin { .. } => {}
    };
    for net in &mut parasitics.nets {
        rename(&mut net.net);
        net.connections.iter_mut().for_each(|connection| rename_node(&mut connection.node));
        net.resistors.iter_mut().flat_map(|resistor| [&mut resistor.a, &mut resistor.b]).for_each(rename_node);
        net.capacitors.iter_mut().flat_map(|capacitor| [Some(&mut capacitor.node), capacitor.to.as_mut()]).flatten().for_each(rename_node);
    }
    (netlist, parasitics)
}

/// The subcircuit with `0` for `own` in the names of nets, nodes and added devices.
fn with_ground_as_0(annotated: &Annotated, own: &[&str]) -> Subcircuit {
    let mut circuit = annotated.netlist.subcircuits[0].clone();
    let rename = |name: &str, separator: char, at: usize| {
        let parts = name.split(separator).enumerate().map(|(index, part)| if index == at && own.contains(&part) { "0" } else { part });
        parts.collect::<Vec<_>>().join(&separator.to_string())
    };
    for net in circuit.ports.iter_mut().chain(circuit.devices.iter_mut().flat_map(|device| &mut device.terminals)) {
        *net = rename(net, ':', 0);
    }
    circuit.devices.iter_mut().for_each(|device| device.name = rename(&device.name, '.', 1));
    circuit
}

proptest! {
    /// The parasitics of the ground are those of any other net, whatever its names are. Only a port can have resistors.
    #[test]
    fn the_names_of_the_ground_change_no_annotation(
        choices in choices(), picks in prop::collection::vec(0..3_usize, 1..30), names in [0..3_usize, 0..3_usize]
    ) {
        let (netlist, parasitics, _) = design(&choices);
        let [spef_name, ground] = names.map(|name| ["0", "gnd", "GND"][name]);
        let is_split = parasitics.nets.iter().any(|net| &*net.net == "n0" && !net.resistors.is_empty());
        let (circuit, renamed) = grounded(&netlist, &parasitics, &picks, spef_name);
        let found = back_annotate(&circuit, "top", &renamed, ground);
        if is_split && choices.ports == 0 {
            prop_assert!(found.is_err_and(|refusal| refusal.to_string().contains("is ground everywhere")));
        } else {
            let expected = back_annotate(&netlist, "top", &parasitics, "0")?;
            prop_assert_eq!(with_ground_as_0(&found?, &["0", "gnd", "GND"]), with_ground_as_0(&expected, &["n0"]));
        }
    }

    /// Between any two pins of a net the resistance is that of the SPEF network, and each net has exactly the
    /// capacitance it lists.
    #[test]
    fn resistance_and_capacitance_are_conserved(choices in choices()) {
        check_design(&choices)?;
    }
}
