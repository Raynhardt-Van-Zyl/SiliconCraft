use proptest::prelude::*;

use super::*;
use crate::write;

const DIALECTS: [Dialect; 3] = [Dialect::Spice3, Dialect::Ngspice, Dialect::Cdl];

#[track_caller]
fn refused(text: &str, dialect: Dialect, start: &str, reason: &str) {
    let (Err(Refusal::Invalid { what, reason: found }) | Err(Refusal::Unsupported { what, reason: found })) = parse(text, dialect) else {
        panic!("{text:?} gave {:?}", parse(text, dialect));
    };
    assert_eq!(what, "netlist::parse");
    assert!(found.starts_with(&format!("{start}: ")) && found.contains(reason), "{text:?} gave {found:?}");
}

#[test]
fn an_ngspice_netlist_reads_into_its_parts() -> Result<()> {
    let text = "\
Inverter chain
* a comment
.INCLUDE \"models/typical corner.sp\"

.subckt Inv A Y VDD VSS wn=1u
M1 Y A VSS VSS nch ; pull-down
+ W={wn}   // continued
+L=0.13u
MP Y A VDD VDD pch w = '2*wn' l=0.13u $ pull-up
.ends INV
X1 in mid vdd 0 inv wn=2u\r
C1 mid 0 10fF
.end
* trailing comment
";
    let netlist = parse(text, Dialect::Ngspice)?;
    assert_eq!(netlist.title, "Inverter chain");
    assert_eq!(netlist.includes, ["models/typical corner.sp"]);
    let [inv] = &netlist.subcircuits[..] else { panic!("{netlist:?}") };
    assert_eq!((inv.name.as_str(), inv.ports.join(" ").as_str()), ("Inv", "A Y VDD VSS"));
    assert_eq!(inv.parameters, [("wn".into(), "1u".into())]);
    assert_eq!(inv.devices.len(), 2);
    assert_eq!(inv.devices[0].element, 'M');
    assert_eq!(inv.devices[0].parameters, [("W".into(), "{wn}".into()), ("L".into(), "0.13u".into())]);
    assert_eq!(inv.devices[1].parameters, [("w".into(), "'2*wn'".into()), ("l".into(), "0.13u".into())]);
    // Elements outside every subcircuit are the main circuit.
    assert_eq!(netlist.devices.len(), 1);
    assert_eq!(netlist.devices[0].value.as_deref(), Some("10fF"));
    assert_eq!(netlist.instances.len(), 1);
    assert_eq!((netlist.instances[0].subcircuit.as_str(), netlist.instances[0].connections.join(" ").as_str()), ("inv", "in mid vdd 0"));
    assert_eq!(netlist.instances[0].parameters, [("wn".into(), "2u".into())]);
    Ok(())
}

#[test]
fn the_first_line_is_a_title_except_in_cdl() -> Result<()> {
    for dialect in [Dialect::Spice3, Dialect::Ngspice] {
        assert_eq!(parse("* R1 a b 1 ; x", dialect)?, Netlist { title: "* R1 a b 1 ; x".into(), ..Netlist::default() });
        assert_eq!(parse("\u{feff}title\r\n", dialect)?.title, "title");
        assert_eq!(parse("", dialect)?, Netlist::default());
        refused(".subckt inv a y\n.ends", dialect, "line 1", "the first line as the title");
        refused("  .include a", dialect, "line 1", "the first line as the title");
        refused("title\n+ more", dialect, "line 2", "straight after the card");
    }
    assert_eq!(parse("\u{feff}R1 a b 1", Dialect::Cdl)?.devices.len(), 1);
    refused("Inverter chain", Dialect::Cdl, "line 1", "\"Inverter\" is not");
    Ok(())
}

/// Nothing is skipped: every line that is not read is refused by its number.
#[test]
fn unknown_text_is_refused_with_its_line() {
    refused("t\n\nR1 a b 1\n.global w\n", Dialect::Ngspice, "line 4", "\".global\"");
    refused("t\r\nV1 a 0 5\r\n", Dialect::Spice3, "line 2", "\"V1\"");
    refused("t\nM1 d g s\n+ b nch\n+ w=1 off\n", Dialect::Spice3, "lines 2 to 4", "\"off\"");
    refused("t\nR1 a b\n+", Dialect::Spice3, "lines 2 to 3", "no value");
}

#[test]
fn a_continuation_must_follow_its_card() {
    refused("t\nR1 a b 1\n* note\n+ w=1", Dialect::Ngspice, "line 4", "straight after the card");
    refused("t\nR1 a b 1\n\n+ w=1", Dialect::Ngspice, "line 4", "straight after the card");
    refused("+ w=1", Dialect::Cdl, "line 1", "straight after the card");
}

/// Comments at the end of a line exist only in ngspice, and only after a blank.
#[test]
fn comment_markers_never_hide_text_in_other_dialects() -> Result<()> {
    for comment in ["; x", "// x", "$ x", "$"] {
        assert_eq!(parse(&format!("t\nX1 a inv {comment}"), Dialect::Ngspice)?, parse("t\nX1 a inv", Dialect::Ngspice)?);
        assert_eq!(parse(&format!("t\n{comment}"), Dialect::Ngspice)?, parse("t", Dialect::Ngspice)?);
        refused(&format!("t\nX1 a inv{comment}"), Dialect::Ngspice, "line 2", "only after a blank");
        refused(&format!("t\nX1 a inv {comment}"), Dialect::Spice3, "line 2", "only in ngspice");
        refused(&format!("X1 a inv {comment}"), Dialect::Cdl, "line 1", "only in ngspice");
    }
    refused("t\nR1 a b 'x ; y'", Dialect::Ngspice, "line 2", "not closed");
    Ok(())
}

#[test]
fn cdl_data_that_cannot_be_held_is_refused() -> Result<()> {
    refused("* fine\n*.PININFO A:I Y:O", Dialect::Cdl, "line 2", "directive \"*.PININFO A:I Y:O\"");
    refused(" *.scale meter", Dialect::Cdl, "line 1", "directive");
    refused("M1 d g s b nch $X=1", Dialect::Cdl, "line 1", "\"$X\"");
    refused("R1 a b 1k $[rp]", Dialect::Cdl, "line 1", "\"$[rp]\"");
    assert_eq!(parse("*.....\n**.x\n* .x", Dialect::Cdl)?, Netlist::default());
    // In SPICE the same line is a comment like any other.
    assert_eq!(parse("t\n*.PININFO A:I", Dialect::Spice3)?, parse("t", Dialect::Spice3)?);
    Ok(())
}

/// SPICE3 and ngspice run a line that starts with `*#`, so it is not a comment to skip.
#[test]
fn simulator_commands_behind_a_star_are_refused() -> Result<()> {
    for dialect in [Dialect::Spice3, Dialect::Ngspice] {
        refused("t\nR1 a b 1\n*# tran 1n 1u", dialect, "line 3", "\"*# tran 1n 1u\"");
        refused("t\n *#save all", dialect, "line 2", "a simulator command");
        // A ruled line holds no command.
        assert_eq!(parse("t\n*#####\n*#\n*# ---- #\n* # tran", dialect)?, parse("t", dialect)?);
    }
    assert_eq!(parse("*# tran 1n 1u", Dialect::Cdl)?, Netlist::default());
    Ok(())
}

#[test]
fn subcircuits_must_open_and_close_in_turn() {
    let ngspice = Dialect::Ngspice;
    refused("t\n.ends", ngspice, "line 2", "no .subckt");
    refused("t\n\n.subckt a\nR1 x y 1", ngspice, "line 3", "\"a\" has no .ends");
    refused("t\n.subckt a\n.end", ngspice, "line 3", ".end inside subcircuit \"a\"");
    refused("t\n.subckt a\n.subckt b", ngspice, "line 3", ".subckt inside subcircuit \"a\"");
    refused("t\n.subckt a\n.include b", ngspice, "line 3", ".include inside subcircuit \"a\"");
    refused("t\n.subckt a\n.ends b", ngspice, "line 3", "names \"b\"");
    refused("t\n.end\nR1 a b 1", ngspice, "line 3", "after .end");
    refused("t\n.end\n.end", ngspice, "line 3", "after .end");
}

#[test]
fn names_are_unique_without_regard_to_case() -> Result<()> {
    let ngspice = Dialect::Ngspice;
    refused("t\nR1 a b 1\nr1 c d 1", ngspice, "line 3", "\"r1\" is used twice");
    refused("t\nX1 a s\nx1 b s", ngspice, "line 3", "\"x1\" is used twice");
    refused("t\n.subckt a\n.ends\n.subckt A\n.ends", ngspice, "line 4", "\"A\" is defined twice");
    let netlist = parse("t\nR1 a b 1\n.subckt s\nR1 a b 1\n.ends\nC1 A b 1", ngspice)?;
    assert_eq!((netlist.devices.len(), netlist.subcircuits[0].devices.len()), (2, 1));
    Ok(())
}

#[test]
fn param_cards_belong_to_the_circuit_they_stand_in() -> Result<()> {
    let text = "t\n.param b={a} a=1\n.subckt s p w=1\n.param c=1\nR1 p 0 {c}\n.param b='c'\n.ends\n.param c=2";
    let pairs = |pairs: &[(&str, &str)]| pairs.iter().map(|(name, value)| ((*name).to_owned(), (*value).to_owned())).collect::<Vec<_>>();
    for dialect in DIALECTS {
        let netlist = parse(if dialect == Dialect::Cdl { &text[2..] } else { text }, dialect)?;
        assert_eq!(netlist.parameters, pairs(&[("b", "{a}"), ("a", "1"), ("c", "2")]));
        assert_eq!(netlist.subcircuits[0].parameters, pairs(&[("w", "1")]));
        assert_eq!(netlist.subcircuits[0].local_parameters, pairs(&[("c", "1"), ("b", "'c'")]));
    }

    let ngspice = Dialect::Ngspice;
    refused("t\n.param a=1\n.param A=2", ngspice, "line 3", "\"A\" is defined twice");
    refused("t\n.subckt s p w=1\n.param l=1\n+ W=2\n.ends", ngspice, "lines 3 to 4", "\"W\" is defined twice");
    refused("t\n.end\n.param a=1", ngspice, "line 3", "after .end");
    Ok(())
}

/// Some CDL tools would read two spellings as two nets, so neither reading is certain.
#[test]
fn cdl_names_have_one_spelling() -> Result<()> {
    let cdl = Dialect::Cdl;
    refused("R1 a b 1\nR2 A c 1", cdl, "line 2", "differ only in case");
    refused(".subckt s a\nR1 A b 1\n.ends", cdl, "line 2", "differ only in case");
    refused("X1 a / s\nX2 A / s", cdl, "line 2", "differ only in case");
    refused("X1 a / inv\n.subckt INV a\n.ends", cdl, "line 2", "differ only in case");
    refused(".subckt INV a\n.ends inv", cdl, "line 2", "differ only in case");
    assert!(parse("R1 a b 1\n.subckt s\nR1 A b 1\n.ends", cdl).is_ok());
    assert!(parse("t\nR1 a b 1\nR2 A c 1", Dialect::Spice3).is_ok());
    Ok(())
}

/// Lines that are often valid, and pieces that often break them.
fn lines() -> impl Strategy<Value = String> {
    let piece = prop::sample::select(vec![
        "a",
        "B",
        "0",
        "in+",
        "inv",
        "INV",
        "nch",
        "10k",
        "1e3k",
        "off",
        "w=1u",
        "l = {x * 2}",
        "m='y'",
        "{z}",
        "=",
        "/",
        "$",
        "$x",
        "; c",
        "// c",
        "(",
        "\"",
        "*",
        "\\",
        "+",
        "é",
        "\r",
        "\u{b}",
    ]);
    let head = prop::sample::select(vec![
        "M1",
        "m2",
        "Q1",
        "R1",
        "R2",
        "C1",
        "D1",
        "L1",
        "X1",
        "x2",
        "V1",
        ".subckt inv",
        ".subckt b a",
        ".ends",
        ".ends inv",
        ".end",
        ".include",
        ".include a.sp",
        ".param",
        ".param w=1",
        "+",
        "+ w=2",
        "*",
        "*.X",
        "* c",
        "",
        " ",
        "\t",
    ]);
    let good = prop::sample::select(vec![
        "M1 d g s b nch w=1u",
        "M2 d g s b pch",
        "+ l={ a + b }",
        "Q1 c b e 0 npn 2",
        "Q2 c b e npn",
        "R1 a b 10k",
        "R2 a b rp w=1",
        "C1 A b 1p cm",
        "D1 a k dio",
        "L1 a b 1n",
        "X1 a b inv m=2",
        "X2 a / inv",
        "X3 inv",
        ".include 'a b.sp'",
        ".param wn=1u wp='2 * wn'",
        ".param l={lmin}",
        ".subckt inv a y w=1",
        ".subckt buf",
        ".ends",
        "* note",
    ]);
    prop_oneof![8 => good.prop_map(str::to_owned), 1 => (head, prop::collection::vec(piece, 0..5)).prop_map(|(head, pieces)| format!("{head} {}", pieces.join(" ")))]
}

proptest! {
    /// Whatever `parse` accepts, `write` accepts in the same dialect, and it reads back equal.
    #[test]
    fn accepted_text_can_be_written_and_read_back(lines in prop::collection::vec(lines(), 0..9), dialect in prop::sample::select(DIALECTS.to_vec())) {
        if let Ok(netlist) = parse(&lines.join("\n"), dialect) {
            let text = write(&netlist, dialect)?;
            prop_assert_eq!(parse(&text, dialect)?, netlist, "{}", text);
        }
    }

    #[test]
    fn any_text_is_read_or_refused_with_a_line(text: String, dialect in prop::sample::select(DIALECTS.to_vec())) {
        match parse(&text, dialect) {
            Ok(_) => {}
            Err(Refusal::Invalid { reason, .. } | Refusal::Unsupported { reason, .. }) => prop_assert!(reason.starts_with("line"), "{reason}"),
            Err(refusal) => prop_assert!(false, "{refusal}"),
        }
    }
}
