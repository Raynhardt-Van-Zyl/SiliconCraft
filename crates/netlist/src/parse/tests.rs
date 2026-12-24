use proptest::prelude::*;

use super::*;
use crate::{DeviceInstance, Directive, Model, write};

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
    refused("Buffer chain", Dialect::Cdl, "line 1", "\"Buffer\" is not");
    refused("Inverter chain", Dialect::Cdl, "line 1", "\"Inverter\" would be a V or I source");
    Ok(())
}

/// Nothing is skipped: every line that is not read is refused by its number.
#[test]
fn unknown_text_is_refused_with_its_line() {
    refused("t\n\nR1 a b 1\n.lib w\n", Dialect::Ngspice, "line 4", "\".lib\"");
    refused("t\r\nE1 a 0 b 0 5\r\n", Dialect::Spice3, "line 2", "\"E1\"");
    refused("t\nM1 d g s\n+ b nch\n+ w=1 off\n", Dialect::Spice3, "lines 2 to 4", "\"off\"");
    refused("t\nR1 a b\n+", Dialect::Spice3, "lines 2 to 3", "no value");
}

/// A whole testbench, with every card that has a place in a netlist.
#[test]
fn a_testbench_reads_into_its_parts() -> Result<()> {
    let text = "\
Common source stage
.param vdd=1.8
.global vdd!
.model nch.1 nmos (level=1 vto=0.4)
.subckt stage in out
.model rload r (rsh=50)
M1 out in 0 0 nch w=1u
R1 out vdd! rload w=1u
Ib 0 in 1u m=2
.ends
Vdd vdd! 0 {vdd}
Vin in 0 dc 0.6
+ ac 1
+ sin(0.6 1m 1meg)
X1 in out stage
.save v(out)
.op
.tran 1n 5u
.ic v(x1.out)=0
.options reltol=1e-4
.end";
    let netlist = parse(text, Dialect::Ngspice)?;
    let names = |devices: &[DeviceInstance]| devices.iter().map(|device| device.name.clone()).collect::<Vec<_>>();
    assert_eq!(
        (names(&netlist.devices), names(&netlist.subcircuits[0].devices)),
        (vec!["Vdd".into(), "Vin".into()], vec!["M1".into(), "R1".into(), "Ib".into()])
    );
    assert_eq!(netlist.globals, ["vdd!"]);
    let model = |model: &Model| (model.name.clone(), model.kind.clone(), model.parameters.len());
    assert_eq!(netlist.models.iter().map(model).collect::<Vec<_>>(), [("nch.1".into(), "nmos".into(), 2)]);
    assert_eq!(netlist.subcircuits[0].models.iter().map(model).collect::<Vec<_>>(), [("rload".into(), "r".into(), 1)]);
    let stimulus = netlist.devices[1].stimulus.clone().unwrap_or_default();
    assert_eq!((stimulus.dc.as_deref(), stimulus.ac.is_some(), stimulus.function.is_some()), (Some("0.6"), true, true));
    assert_eq!(netlist.directives.iter().map(Directive::head).collect::<Vec<_>>(), [".save", ".op", ".tran", ".ic", ".options"]);
    Ok(())
}

/// Each of these would change what the netlist means if it were passed over.
#[test]
fn cards_without_a_place_are_refused_with_their_line() -> Result<()> {
    for (card, reason) in [
        (".control\nshell rm x\n.endc", "a .control block, whose commands can run any program and write any file"),
        (".endc", "a .control block"),
        (".model buf d_buffer(rise_delay=1n)", "\"d_buffer\", the kind of the model \"buf\", is not a kind that is read"),
        ("A1 [in] [out] buf", "\"A1\" is not an M"),
        ("B1 a 0 V=v(b)*2", "\"B1\" is not an M"),
        ("E1 a 0 b 0 2", "\"E1\" is not an M"),
        (".measure tran x max v(a)", "the control card \".measure\""),
        (".print tran v(a)", "the control card \".print\""),
        (".plot tran v(a)", "the control card \".plot\""),
        (".probe v(a)", "the control card \".probe\""),
        (".four 1k v(a)", "the control card \".four\""),
        (".noise v(a) V1 dec 10 1 1k", "the control card \".noise\""),
        (".tf v(a) V1", "the control card \".tf\""),
        (".width out=80", "the control card \".width\""),
        (".func f(x) {x}", "the control card \".func\""),
        (".csparam a=1", "the control card \".csparam\""),
        (".if (1)", "the control card \".if\""),
        ("V1 a 0 sffm(0 1 1 1 1)", "\"V1\": the source function or parameter \"sffm\""),
    ] {
        refused(&format!("t\nR1 a b 1\n{card}\nR2 a b 1"), Dialect::Ngspice, "line 3", reason);
    }
    let ngspice = Dialect::Ngspice;
    for card in [".global a", ".op", ".tran 1n 1u", ".temp 27", ".options reltol=1", ".ic v(a)=1", ".save a"] {
        let head = card.split(' ').next().unwrap_or_default();
        refused(&format!("t\n.subckt s\n{card}\n.ends"), ngspice, "line 3", &format!("{head} inside subcircuit \"s\""));
        refused(&format!("R1 a b 1\n{card}"), Dialect::Cdl, "line 2", &format!("the card {head:?} is not read in CDL"));
    }
    refused("t\n.model a d\n.subckt s\n.model a d\n.model A r\n.ends", ngspice, "line 5", "the model \"A\" is defined twice in one circuit");
    refused("t\n.global a", Dialect::Spice3, "line 2", "SPICE3 has no .global card");
    refused("t\n.global", ngspice, "line 2", ".global names no net");
    refused("t\n.global a {b}", ngspice, "line 2", "a name belongs");
    assert_eq!(parse("t\n.global a b\n.global A", ngspice)?.globals, ["a", "b", "A"]);
    Ok(())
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
    Ok(())
}

/// ngspice 42 sets `k` in all of these, so what looks like a comment is none.
#[test]
fn a_comment_that_a_quote_hides_from_ngspice_is_refused() -> Result<()> {
    for text in [".param w='1 +\n+ 1' ; k=5", ".param w='1 +\n+ 1' $ k=5", "X1 a s w='1 +\n+ 1' // k=5"] {
        refused(&format!("t\n{text}"), Dialect::Ngspice, "line 3", "ngspice 42 does not start a comment inside quotes");
    }
    refused("t\nR1 a b 'x ; y'", Dialect::Ngspice, "line 2", "does not start a comment inside quotes");
    let expected = parse("t\nX1 a s w='1 + 1'", Dialect::Ngspice)?;
    for text in ["X1 a s w='1 + 1' ; it's", "* it's ; a note\nX1 a s w='1 + 1' $ k=5", "X1 a s ; it's\n+ w='1 + 1' // it's"] {
        assert_eq!(parse(&format!("t\n{text}"), Dialect::Ngspice)?, expected);
    }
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
        ")",
        ",",
        "dc",
        "AC",
        "pulse(0 1)",
        "v(a)=1",
        "r=0",
        "4.8.2",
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
        "i1 a 0",
        "V2 a 0 pwl",
        "V3 a 0 sin(0 1",
        ".model",
        ".model nch nmos",
        ".global",
        ".ic",
        ".save",
        ".tran 1n",
        ".options",
        ".dc V1 0",
        ".temp",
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
        "V1 a 0 dc = 5 ac=1,90",
        "V2 a 0 vdd PULSE 0 {v} 1n",
        "V3 a 0 pwl(0,0 1n,1) td=1n r = 0",
        "I1 a b sin ( 0 1 1meg ) m=2",
        "I2 a b exp(0 1 1n)",
        ".model nch.1 nmos (level=54, version = 4.8.2)",
        ".model dio d",
        ".global vdd VSS",
        ".op",
        ".DC V1 0 1 .1 temp 0 1 1",
        ".ac dec 10 1 1meg",
        ".tran 1n 1u uic",
        ".save v( a , b ) @M1[gm] all",
        ".ic V ( x1.a ) = {vdd} v(b)=1",
        ".nodeset v(a)=1",
        ".temp 27",
        ".option reltol = 1e-4 noacct method=gear",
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
