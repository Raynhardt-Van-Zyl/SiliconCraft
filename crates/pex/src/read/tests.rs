use proptest::prelude::*;
use proptest::sample::select;

use super::*;

pub(crate) const HEADER_TEXT: &str = r#"*SPEF "IEEE 1481-1999"
*DESIGN "buf"
*DATE "Fri Mar  6 2026"
*VENDOR "Nobody"
*PROGRAM "by hand"
*VERSION "0.1"
*DESIGN_FLOW "PIN_CAP NONE" "NAME_SCOPE LOCAL"
*DIVIDER /
*DELIMITER :
*BUS_DELIMITER [ ]
*T_UNIT 1 NS
*C_UNIT 1 PF
*R_UNIT 1 KOHM
*L_UNIT 1 HENRY
"#;

/// Every section and attribute that is read. The body starts on line 15.
const BODY: &str = r#"
// A comment, and /* a marker inside it.
*NAME_MAP
*1 top/in
*2 bus[3] /* a comment
over two lines */
*3 u1/M\-1
*40 VDD

*POWER_NETS *40 vcc
*GROUND_NETS vss
gnd2
*PORTS
*1 I
*2 B *C 1.50 -2 *L 0.002 *S 0.1 0.2 0.25 0.75 *D BUFX2

*D_NET *1 0.0105 *V 90	// a tab
*CONN
*P *1 I *D pad
*I *3:G I *C 3 4 *L 1.23434e-05
*I u2:*40 O *S 0 1
*N *1:2 *C 5 6
*CAP
1 *1:2 0.01
12 *3:G bus[3]:7 0.001
*RES
1 *1 top/in:2 0.0125
2 *1:2 *3:G 1e-3
*END
*D_NET bus[3] 1
*CONN
*P bus[3] B
*CAP
9 bus[3]:7 *3:G 0.001
*END
"#;

pub(crate) fn spef(body: &str) -> String {
    format!("{HEADER_TEXT}{body}")
}

fn port(name: &str) -> Node {
    Node::Port(name.into())
}

fn pin(instance: &str, pin: &str) -> Node {
    Node::Pin { instance: instance.into(), pin: pin.into() }
}

fn internal(net: &str, index: u64) -> Node {
    Node::Internal { net: net.into(), index }
}

fn at(x: &str, y: &str) -> Coordinates {
    Coordinates { x: x.into(), y: y.into() }
}

/// What [`BODY`] says, after its units and name map.
pub(crate) fn everything() -> Parasitics {
    let scale = |unit| Scale { multiplier: "1".into(), unit };
    let header = Header {
        standard: "IEEE 1481-1999".into(),
        design: "buf".into(),
        date: "Fri Mar  6 2026".into(),
        vendor: "Nobody".into(),
        program: "by hand".into(),
        program_version: "0.1".into(),
        design_flow: vec!["PIN_CAP NONE".into(), "NAME_SCOPE LOCAL".into()],
        divider: '/',
        delimiter: ':',
        bus_delimiters: "[]".into(),
        time: scale(Unit::Nanosecond),
        capacitance: scale(Unit::Picofarad),
        resistance: scale(Unit::Kiloohm),
        inductance: scale(Unit::Henry),
    };
    let slew = |rise: &str, fall: &str, thresholds| Some(Slew { rise: rise.into(), fall: fall.into(), thresholds });
    let full = Attributes {
        coordinates: Some(at("1.5", "-2")),
        load: Some("2".into()),
        slew: slew("100", "200", Some(("0.25".into(), "0.75".into()))),
        cell: Some("BUFX2".into()),
    };
    let gate = Attributes { coordinates: Some(at("3", "4")), load: Some("0.0123434".into()), ..Attributes::default() };
    let connection = |node, direction, attributes| Connection { node, direction, attributes };
    let capacitor = |id, node, to, value: &str| Capacitor { id, node, to, value: value.into() };
    let resistor = |id, a, b, value: &str| Resistor { id, a, b, value: value.into() };
    Parasitics {
        header,
        power_nets: vec!["VDD".into(), "vcc".into()],
        ground_nets: vec!["vss".into(), "gnd2".into()],
        ports: vec![
            Port { name: "top/in".into(), direction: Direction::Input, attributes: Attributes::default() },
            Port { name: "bus[3]".into(), direction: Direction::Bidirectional, attributes: full },
        ],
        nets: vec![
            NetParasitics {
                net: "top/in".into(),
                total_capacitance: "10.5".into(),
                routing_confidence: Some(90),
                connections: vec![
                    connection(port("top/in"), Direction::Input, Attributes { cell: Some("pad".into()), ..Attributes::default() }),
                    connection(pin(r"u1/M\-1", "G"), Direction::Input, gate),
                    connection(pin("u2", "VDD"), Direction::Output, Attributes { slew: slew("0", "1000", None), ..Attributes::default() }),
                ],
                locations: vec![(2, at("5", "6"))],
                capacitors: vec![
                    capacitor(1, internal("top/in", 2), None, "10"),
                    capacitor(12, pin(r"u1/M\-1", "G"), Some(internal("bus[3]", 7)), "1"),
                ],
                resistors: vec![
                    resistor(1, port("top/in"), internal("top/in", 2), "12.5"),
                    resistor(2, internal("top/in", 2), pin(r"u1/M\-1", "G"), "1"),
                ],
            },
            NetParasitics {
                net: "bus[3]".into(),
                total_capacitance: "1000".into(),
                routing_confidence: None,
                connections: vec![connection(port("bus[3]"), Direction::Bidirectional, Attributes::default())],
                locations: Vec::new(),
                capacitors: vec![capacitor(9, internal("bus[3]", 7), Some(pin(r"u1/M\-1", "G")), "1")],
                resistors: Vec::new(),
            },
        ],
    }
}

#[test]
fn every_section_is_read() -> Result<()> {
    assert_eq!(read_spef(&spef(BODY))?, everything());
    // Line ends, a byte order mark and the case of an exponent do not matter.
    let windows = format!("\u{feff}{}", spef(BODY).replace('\n', "\r\n").replace("e-05", "E-5"));
    assert_eq!(read_spef(&windows)?, everything());
    Ok(())
}

/// The stated total and the sum of the capacitors are two facts, and a file can have both.
#[test]
fn a_total_that_differs_from_the_capacitors_is_kept() -> Result<()> {
    let nets = read_spef(&spef(BODY))?.nets;
    assert_eq!((nets[0].total_capacitance.as_str(), nets[0].listed_capacitance()?.as_str()), ("10.5", "11"));
    assert_eq!((nets[1].total_capacitance.as_str(), nets[1].listed_capacitance()?.as_str()), ("1000", "1"));
    Ok(())
}

#[test]
fn the_design_flow_can_take_several_lines() -> Result<()> {
    let text = spef("*D_NET a 0\n*END").replace("\" \"NAME", "\"\n\n\"NAME");
    assert_eq!(read_spef(&text)?.header.design_flow, ["PIN_CAP NONE", "NAME_SCOPE LOCAL"]);
    Ok(())
}

#[track_caller]
fn refused(text: &str, line: usize, reason: &str) {
    let refusal = read_spef(text).expect_err(reason).to_string();
    let place = format!("line {line}: ");
    assert!(refusal.starts_with("pex::read_spef ") && refusal.contains(&place) && refusal.contains(reason), "{line} {reason:?} gave {refusal}");
}

/// Statements this crate has no place for. Each refusal names the line, and none is skipped.
#[test]
fn unsupported_statements_are_refused_with_their_line() {
    let net = "*D_NET n 1\n*CONN\n*I a:Z O\n*I b:A I\n*CAP\n1 a:Z 1\n*RES\n1 a:Z b:A 1\n*END\n";
    assert!(read_spef(&spef(net)).is_ok());
    for statement in
        ["*R_NET n 1", "*D_PNET n 1", "*R_PNET n 1", "*DEFINE a b", "*PDEFINE a b", "*PHYSICAL_PORTS", "*VARIATION_PARAMETERS", "*ports", "*"]
    {
        let keyword = statement.split(' ').next().unwrap();
        refused(&spef(&format!("{statement}\n{net}")), 15, &format!("the statement {keyword}"));
        refused(&spef(&format!("{net}{statement}\n")), 24, &format!("the statement {keyword}"));
    }
    refused(&spef(&net.replace("*END", "*INDUC\n1 a:Z b:A 1\n*END")), 23, "the statement *INDUC");
    // Corners and sensitivities.
    refused(&spef(&net.replace("n 1\n", "n 1:2:3\n")), 15, "a value for each corner");
    refused(&spef(&net.replace("1 a:Z 1\n", "1 a:Z 1:2:3\n")), 20, "a value for each corner");
    refused(&spef(&net.replace("b:A 1\n", "b:A 1:2:3\n")), 22, "a value for each corner");
    refused(&spef(&net.replace("b:A I", "b:A I *L 1:2:3")), 18, "a value for each corner");
    refused(&spef(&net.replace("1 a:Z 1\n", "1 a:Z 1 *SC 1:0.1\n")), 20, "*SC on a capacitor or resistor");
    refused(&spef(&net.replace("b:A 1\n", "b:A 1 *SC 1:0.1\n")), 22, "*SC on a capacitor or resistor");
    refused(&spef(&net.replace("b:A I", "b:A I *K 1")), 18, "the attribute *K");
    refused(&spef(&net.replace("*D_NET n", "*D_NET \"n\"")), 15, "should not be in double quotes");
}

/// A body, the line that is at fault, and the reason.
#[test]
fn broken_files_are_refused_with_their_line() {
    let net = |inside: &str| format!("*D_NET n 1\n{inside}\n*END");
    let connected = |inside: &str| net(&format!("*CONN\n*I a:Z O\n*I b:A I\n{inside}"));
    for (body, line, reason) in [
        ("*D_NET n 1".into(), 15, "has no *END"),
        ("*D_NET n 1\n*D_NET m 1\n*END".into(), 16, "has no *END"),
        ("*D_NET n 1\n*PORTS\n*END".into(), 16, "repeated or late"),
        ("*PORTS\n*NAME_MAP".into(), 16, "repeated or late"),
        ("*PORTS\n*PORTS".into(), 16, "repeated or late"),
        ("*NAME_MAP *1 a".into(), 15, "each entry has its own line"),
        ("a b".into(), 15, "belongs to no section"),
        ("*END".into(), 15, "not in the section it belongs to"),
        ("*CAP".into(), 15, "not in the section it belongs to"),
        ("*I a:Z O".into(), 15, "not in the section it belongs to"),
        ("/* open\n*D_NET n 1\n*END".into(), 15, "no */"),
        // Some programs end a line there, and then the comment does not cover the capacitor.
        (net("*CAP\n1 n:1 1 // a\r2 n:1 1"), 17, "a carriage return in the middle of a line"),
        (net("*CAP\n1 n:1\r1"), 17, "a carriage return in the middle of a line"),
        (net("*CAP\n*CAP"), 17, "repeated or late"),
        (net("*RES\n*CAP"), 17, "repeated or late"),
        (net("*CAP\n*CONN"), 17, "repeated or late"),
        (net("*CAP\n*P a I"), 17, "not in the section it belongs to"),
        (net("1 n:1 1"), 16, "belongs to no section"),
        ("*D_NET n".into(), 15, "*D_NET takes"),
        ("*D_NET n x".into(), 15, "\"x\" is not a number"),
        ("*D_NET n 1 *V x".into(), 15, "\"x\" is not a routing confidence"),
        ("*D_NET n 1 *V".into(), 15, "*D_NET takes"),
        ("*D_NET n 1e-40".into(), 15, "is not rounded"),
        ("*D_NET n 1 *END".into(), 15, "*D_NET takes"),
        (net("*END"), 17, "not in the section it belongs to"),
        ("*D_NET n 1\n*END\n*D_NET n 1\n*END".into(), 17, "two *D_NET sections"),
        ("*PORTS\na".into(), 16, "I, O or B"),
        ("*PORTS\na X".into(), 16, "I, O or B"),
        ("*PORTS\nu:a I".into(), 16, "the pin delimiter in it"),
        ("*PORTS\na I *C 1".into(), 16, "*C has 1 values"),
        ("*PORTS\na I *S 1 2 3".into(), 16, "*S has 3 values"),
        ("*PORTS\na I *L 1 *L 1".into(), 16, "given twice"),
        ("*PORTS\na I 5".into(), 16, "\"5\" has no keyword"),
        ("*PORTS\na I *D *9".into(), 16, "*9 is not in the name map"),
        (net("*CONN\n*P a:Z I"), 17, "*P takes a port, not \"a:Z\""),
        (net("*CONN\n*I a I"), 17, "*I takes an instance and its pin"),
        (net("*CONN\n*I a:Z"), 17, "I, O or B"),
        (net("*CONN\n*I :Z I"), 17, "a name is empty"),
        (net("*CONN\n*I a: I"), 17, "a name is empty"),
        (net("*CONN\n*I a:b:Z I"), 17, "the pin delimiter in it"),
        (net("*CONN\n*N n:1"), 17, "*N takes a node and its coordinates"),
        (net("*CONN\n*N n:1 *C 1 2 *L 3"), 17, "*N takes a node and its coordinates"),
        (net("*CONN\n*N m:1 *C 1 2"), 17, "not a node of the net \"n\""),
        (net("*CONN\n*N a:Z *C 1 2"), 17, "*N takes a net and the number"),
        (connected("*I a:Z O"), 19, "in *CONN twice"),
        (format!("{}\n*D_NET m 1\n*CONN\n*P q I\n*I b:A I\n*END", connected("")), 24, "in *CONN twice"),
        (connected("*CAP\n1 a:Z"), 20, "the line has 2 words"),
        (connected("*CAP\n1 a:Z b:A c:A 1"), 20, "the line has 5 words"),
        (connected("*CAP\nx a:Z 1"), 20, "\"x\" is not the number of a capacitor"),
        (connected("*CAP\n1 a:Z b:A"), 20, "\"b:A\" is not a number"),
        (connected("*CAP\n1 a:Y 1"), 20, "\"a:Y\" is neither a node of this net"),
        (connected("*CAP\n1 c:Z m:1 1"), 20, "\"c:Z\" is neither a node of this net"),
        (connected("*CAP\n1 p 1"), 20, "\"p\" is neither a node of this net"),
        (connected("*RES\n1 a:Z 1"), 20, "the line has 3 words"),
        (connected("*RES\n1 a:Z m:1 1"), 20, "\"m:1\" is neither a node of this net"),
        (connected("*RES\n1 a:Z n:01 1"), 20, "\"n:01\" is neither a node of this net"),
        (connected("*RES\n1 a:Z n:1 1//x"), 20, "inside a word"),
        (connected("*RES\n1 a:Z n:1 1/*x"), 20, "inside a word"),
        (connected("*RES\n1 a:Z \"n:1 1"), 20, "not closed"),
        (connected("*RES\n1 a:Z n:1 é"), 20, "is not a number"),
    ] {
        refused(&spef(&body), line, reason);
    }
}

#[test]
fn name_map_problems_are_refused() {
    for (map, line, reason) in [
        ("*1 a\n*1 a", 17, "*1 is in the name map twice"),
        ("*1 a\n*2 *1", 17, "which is not a name"),
        ("*1 a\n*2 *1/b", 17, "which is not a name"),
        ("*01 a", 16, "\"*01\" is not an index"),
        ("*99999999999999999999 a", 16, "\"*99999999999999999999\" is not an index"),
        ("1 a", 16, "\"1\" is not an index"),
        ("*1", 16, "an entry of the name map"),
        ("*1 a b", 16, "an entry of the name map"),
        ("*1 a:b", 16, "the pin delimiter in it"),
        ("*1 \"a\"", 16, "should not be in double quotes"),
        ("*1 a\n*D_NET *2 1\n*END", 17, "*2 is not in the name map"),
        ("*1 a\n*D_NET *1/b 1\n*END", 17, "\"*1/b\" is not an index"),
        ("*1 a\n*D_NET *1 1\n*CAP\n1 *7:1 1\n*END", 19, "*7 is not in the name map"),
        ("*1 a\n*D_NET *1 1\n*CONN\n*I *1:*7 I\n*END", 19, "*7 is not in the name map"),
    ] {
        refused(&spef(&format!("*NAME_MAP\n{map}")), line, reason);
    }
}

#[test]
fn headers_are_complete_and_in_order() {
    let last = HEADER_TEXT.lines().count();
    for (number, statement) in (1..).zip(HEADER_TEXT.lines()) {
        let without: String = HEADER_TEXT.lines().filter(|line| *line != statement).map(|line| format!("{line}\n")).collect();
        let keyword = statement.split(' ').next().unwrap();
        refused(&format!("{without}*D_NET n 1\n*END"), number, &format!("{keyword} belongs here"));
        if number < last {
            refused(&HEADER_TEXT.replace(statement, &format!("{statement}\n{statement}")), number + 1, "belongs here");
        }
    }
    for (from, to, line, reason) in [
        ("\"buf\"", "buf", 2, "should be in double quotes"),
        ("\"buf\"", "\"buf\" \"b\"", 2, "takes one text"),
        ("\"buf\"", "\"a\"b\"", 2, "no blank after a closing double quote"),
        ("\"buf\"", "\"a\u{7}\"", 2, "control character"),
        ("\"PIN_CAP NONE\" \"NAME_SCOPE LOCAL\"", "", 7, "*DESIGN_FLOW takes"),
        ("DIVIDER /", "DIVIDER -", 8, "takes one of . / : |"),
        ("DIVIDER /", "DIVIDER //", 8, "takes one of . / : |"),
        ("DELIMITER [ ]", "DELIMITER ]", 10, "takes one of []"),
        ("DELIMITER [ ]", "DELIMITER :", 10, "read in two ways"),
        ("DELIMITER [ ]", "DELIMITER \"[ ]\"", 10, "\"[ ]\" should not be in double quotes"),
        ("1 NS", "\"1\" NS", 11, "\"1\" should not be in double quotes"),
        ("1 NS", "1 ns", 11, "*T_UNIT takes a number and one of NS PS"),
        ("1 PF", "PF", 12, "*C_UNIT takes a number and one of PF FF"),
        ("1 PF", "1 OHM", 12, "*C_UNIT takes a number and one of PF FF"),
        ("1 PF", "0 PF", 12, "is not positive"),
        ("1 KOHM", "-1 KOHM", 13, "is not positive"),
        ("1 HENRY", "x HENRY", 14, "\"x\" is not a number"),
    ] {
        refused(&spef("").replace(from, to), line, reason);
    }
    for (text, reason) in [("", "ends before *SPEF"), ("*SPEF \"\"\n", "ends before *DESIGN"), (HEADER_TEXT, "no *D_NET section")] {
        let refusal = read_spef(text).expect_err(reason).to_string();
        assert!(refusal.contains(reason), "{refusal}");
    }
}

/// `r1:1` is a node of net `r1`, or pin 1 of a resistor `r1` if the file connects one anywhere.
#[test]
fn a_numbered_pin_is_told_from_a_node_by_its_connection() -> Result<()> {
    let body = "*D_NET a 1\n*CAP\n1 a:1 r1:2 1\n2 a:1 r2:2 1\n*END\n*D_NET b 1\n*CONN\n*I r1:2 B\n*I r1:03 B\n*CAP\n1 r1:2 a:1 1\n2 r1:03 1\n*END\n";
    let nets = read_spef(&spef(body))?.nets;
    assert_eq!(nets[0].capacitors[0].to, Some(pin("r1", "2")));
    assert_eq!(nets[0].capacitors[1].to, Some(internal("r2", 2)));
    assert_eq!(nets[1].capacitors[0].node, pin("r1", "2"));
    assert_eq!(nets[1].capacitors[1].node, pin("r1", "03"));
    refused(&spef(&format!("{body}*D_NET r1 1\n*END")), 22, "also a node of the net with the same name");
    Ok(())
}

/// With one character in both roles, the last one starts the pin.
#[test]
fn the_divider_and_the_delimiter_can_be_the_same() -> Result<()> {
    let text = spef("*NAME_MAP\n*1 p/q\n*D_NET x/n 1\n*CONN\n*P *1 I\n*I u/v/A I\n*RES\n1 x/n/4 u/v/A 1\n2 *1 x/n/4 1\n*END")
        .replace("DELIMITER :", "DELIMITER /");
    let net = &read_spef(&text)?.nets[0];
    assert_eq!((&*net.net, &net.connections[0].node, &net.connections[1].node), ("x/n", &port("p/q"), &pin("u/v", "A")));
    assert_eq!((&net.resistors[0].a, &net.resistors[1].a), (&internal("x/n", 4), &port("p/q")));
    Ok(())
}

/// The file is 3 MB. With a copy of the name for each reference the result would take more than 800 MB.
#[test]
fn a_long_name_is_held_once() -> Result<()> {
    let name = "n".repeat(4096);
    let count: u64 = 100_000;
    let elements: String = (1..=count).map(|id| format!("{id} *1:{id} *1:{} 1\n", id + 1)).collect();
    let parasitics = read_spef(&spef(&format!("*NAME_MAP\n*1 {name}\n*D_NET *1 1\n*RES\n{elements}*END")))?;
    let net = &parasitics.nets[0];
    assert_eq!(net.resistors.len() as u64, count);
    for resistor in &net.resistors {
        for node in [&resistor.a, &resistor.b] {
            assert!(matches!(node, Node::Internal { net: owner, .. } if Name::ptr_eq(owner, &net.net)), "{}", resistor.id);
        }
    }
    refused(&spef(&format!("*NAME_MAP\n*1 {name}n")), 16, "a name of 4097 bytes");

    // A name that is written out each time is held once too.
    let net = &read_spef(&spef("*D_NET n 1\n*RES\n1 n:1 n:2 1\n*END"))?.nets[0];
    assert!(matches!(&net.resistors[0].b, Node::Internal { net: owner, .. } if Name::ptr_eq(owner, &net.net)));
    Ok(())
}

#[test]
fn a_large_name_map_is_read_and_its_indices_are_checked() -> Result<()> {
    let count = 100_000;
    let map: String = (1..=count).map(|index| format!("*{index} u{}/n\n", index % 7)).collect();
    let text = |index: usize| spef(&format!("*NAME_MAP\n{map}*{} last\n*D_NET *{index} 1\n*END", u64::MAX));
    assert_eq!(&*read_spef(&text(count))?.nets[0].net, format!("u{}/n", count % 7));
    refused(&text(count + 1), 17 + count, "*100001 is not in the name map");
    Ok(())
}

proptest! {
    /// Text made of SPEF fragments is read or refused, and never makes the reader panic.
    #[test]
    fn any_text_is_read_or_refused(words in prop::collection::vec(select(vec![
        "\n", "\n", "\n", " ", " ", " ", "*D_NET ", "*CONN\n", "*CAP\n", "*RES\n", "*END\n", "*NAME_MAP\n", "*PORTS\n", "*POWER_NETS ", "*P ", "*I ",
        "*N ", "*C ", "*L ", "*S ", "*D ", "*V ", "*1 ", "*1", "*2 ", "*", "a ", "a", "a:1 ", "a:Z ", ":", "/", "//", "/*", "*/", "\\", "\"", "1 ",
        "1", "0.5 ", "1:2:3 ", "I ", "O ", "e", "-", "é", "\u{0}", "\r",
    ]), 0..60), headed: bool) {
        let body = words.concat();
        let result = read_spef(&if headed { spef(&body) } else { body });
        prop_assert!(matches!(result, Ok(_) | Err(Refusal::Invalid { what: WHAT, .. } | Refusal::Unsupported { what: WHAT, .. })), "{result:?}");
    }
}
