use super::*;

fn read(line: &str) -> Result<Card> {
    Card::read(line, Dialect::Ngspice)
}

#[track_caller]
fn device(line: &str, nets: &str, value: Option<&str>, model: Option<&str>) {
    let Ok(Card::Device(device)) = read(line) else {
        panic!("{line:?} gave {:?}", read(line));
    };
    assert_eq!(device.terminals.join(" "), nets, "{line}");
    assert_eq!((device.value.as_deref(), device.model.as_deref()), (value, model), "{line}");
}

#[track_caller]
fn refused(line: &str, dialect: Dialect, reason: &str) {
    let refusal = Card::read(line, dialect).expect_err(line);
    assert!(refusal.to_string().contains(reason), "{line:?} gave {refusal}");
}

#[test]
fn each_element_takes_its_own_fields() {
    device("M1 d g s b nch", "d g s b", None, Some("nch"));
    device("Q1 c b e npn", "c b e", None, Some("npn"));
    device("Q1 c b e npn 2", "c b e", Some("2"), Some("npn"));
    device("Q1 c b e sub npn", "c b e sub", None, Some("npn"));
    device("Q1 c b e 0 npn 1.5", "c b e 0", Some("1.5"), Some("npn"));
    device("D1 a k 1N4148", "a k", None, Some("1N4148"));
    device("D1 a k dio {n*2}", "a k", Some("{n*2}"), Some("dio"));
    device("R1 a b 10k", "a b", Some("10k"), None);
    device("R1 a b rpoly w=1u", "a b", None, Some("rpoly"));
    device("R1 a b 10k rpoly", "a b", Some("10k"), Some("rpoly"));
    device("C1 a b 'x * 2'", "a b", Some("'x * 2'"), None);
    device("L1 a b -.5n", "a b", Some("-.5n"), None);
    device("R1 a b r=10k", "a b", None, None);
}

/// A card that fits no form, or could be read two ways, is refused with the reason.
#[test]
fn device_cards_that_do_not_fit_are_refused() {
    let ngspice = Dialect::Ngspice;
    refused("M1 d g s nch", ngspice, "expected drain gate source bulk model");
    refused("M1 d g s b nch off", ngspice, "has 6 fields");
    refused("Q1 c b e", ngspice, "expected collector base emitter");
    refused("Q1 c b e npn OFF", ngspice, "OFF flag");
    refused("Q1 c b e npn 10A", ngspice, "ambiguous");
    refused("Q1 c b e s t npn", ngspice, "not a SPICE number");
    refused("D1 a k dio off", ngspice, "not a SPICE number");
    refused("D1 a k 5", ngspice, "a model name belongs");
    refused("R1 a b", ngspice, "no value, model or parameters");
    refused("R1 a b 2k2", ngspice, "not a SPICE number");
    refused("R1 a b rpoly 10k", ngspice, "not a SPICE number");
    refused("R1 a b 10k 5", ngspice, "a model name belongs");
    refused("C1 a b poly 1 2", ngspice, "has 5 fields");
    refused("R1 {a} b 10k", ngspice, "a name belongs");
    refused("M1", ngspice, "has 0 fields");
    refused("M1=5", ngspice, "no name");
    refused("E1 a 0 b 0 5", ngspice, "\"E1\" is not an M, Q, R, C, D, L, V, I or X element");
    refused("Q1 c b e npn 2", Dialect::Cdl, "CDL tools read differently");
    refused("D1 a k dio 1p", Dialect::Cdl, "CDL tools read differently");
}

#[test]
fn parameters_keep_their_text() {
    let Ok(Card::Device(device)) = read("M1 d g s b nch W = 1.50U l={ 2 * {lmin} }\tm='a+b' nf=2 _x=-1") else { panic!() };
    let expected = [("W", "1.50U"), ("l", "{ 2 * {lmin} }"), ("m", "'a+b'"), ("nf", "2"), ("_x", "-1")];
    assert_eq!(device.parameters, expected.map(|(name, value)| (name.to_owned(), value.to_owned())));

    let ngspice = Dialect::Ngspice;
    refused("M1 d g s b nch w=", ngspice, "\"w\" has no value");
    refused("M1 d g s b nch w==1", ngspice, "\"w\" has no value");
    refused(".subckt =1", ngspice, "no parameter name");
    refused("M1 d g s b nch =1", ngspice, "has 4 fields");
    refused("M1 d g s b nch w=1 off", ngspice, "\"off\" comes after a parameter");
    refused("M1 d g s b nch w=1 W=2", ngspice, "\"W\" is given twice");
    refused("M1 d g s b nch 2=1", ngspice, "does not start with a letter");
    for line in ["X1 a b s param:w=2", ".subckt s a b w=1 lib:k=2"] {
        refused(line, ngspice, "has a colon");
    }
    for line in [
        ".subckt s a b params:w=1",
        "X1 a b s params:w=2",
        ".subckt s a b w=1 PARAMS:k=2",
        // ngspice 42 connects nothing to these.
        ".subckt s a params:b",
        "X1 a xParams:b s",
    ] {
        refused(line, ngspice, "ngspice 42 takes params: out of a word");
    }
    refused("M1 d g s b nch w={a", ngspice, "not closed");
    refused("M1 d g s b nch w='a", ngspice, "not closed");
    refused("M1 d g s b nch w={'a'}", ngspice, "inside an expression");
    refused("M1 d g s b nch w='{a}'", ngspice, "inside an expression");
    refused("M1 d g s b nch w={a}b", ngspice, "nothing separates");
    refused("M1 d g s b nch w=a{b}", ngspice, "nothing separates");
    refused("M1 d g s b nch w=\"a\"", ngspice, "neither a name nor a value");
    refused("M1 d g s b nch ic=1,2,3", ngspice, "neither a name nor a value");
}

/// Text that another tool gives a meaning of its own cannot pass as a name.
#[test]
fn words_with_a_special_meaning_are_refused() {
    for dialect in [Dialect::Spice3, Dialect::Ngspice, Dialect::Cdl] {
        for word in ["(a", "a)", "a,b", "}", "*a", "$a", "$[nch]", "a\\", "params:", "é", "a\u{a0}b"] {
            refused(&format!("X1 a {word} inv"), dialect, "");
        }
        for text in ["a;b", "a//b", "a$ b", "a $", "; a"] {
            refused(&format!("X1 {text}"), dialect, "start a comment");
        }
        refused("X1 a\u{b}b inv", dialect, "control character");
        refused("X1 a inv w$=1", dialect, "\"w$\"");
        for word in ["a*b", "a$b", "a/b", "/a", "a.b", "a[1]", "a<1>", "vdd!", "+in", "in-", "a:b", "#1", "\\a"] {
            assert!(Card::read(&format!("X1 a {word} inv"), dialect).is_ok(), "{word}");
        }
    }
}

#[test]
fn a_slash_separates_the_subcircuit_only_in_cdl() {
    let expected = Card::Instance(SubcircuitInstance {
        name: "X1".into(),
        subcircuit: "inv".into(),
        connections: vec!["a".into(), "b".into()],
        parameters: vec![("m".into(), "2".into())],
    });
    assert_eq!(read("X1 a b inv m=2").as_ref(), Ok(&expected));
    assert_eq!(Card::read("X1 a b inv m=2", Dialect::Cdl).as_ref(), Ok(&expected));
    assert_eq!(Card::read("X1 a b / inv m=2", Dialect::Cdl).as_ref(), Ok(&expected));
    assert_eq!(expected.render(Dialect::Cdl), "X1 a b / inv m=2");
    assert_eq!(expected.render(Dialect::Spice3), "X1 a b inv m=2");

    refused("X1 a b / inv", Dialect::Ngspice, "lone /");
    refused("X1 a / b inv", Dialect::Cdl, "lone /");
    refused("X1 a b /", Dialect::Cdl, "lone /");
    refused(".subckt inv a / y", Dialect::Cdl, "lone /");
    refused("X1", Dialect::Cdl, "does not name a subcircuit");
    refused("X1 m=2", Dialect::Ngspice, "does not name a subcircuit");
}

#[test]
fn control_cards_take_only_their_own_fields() {
    for (line, path) in [
        (".include models/a.sp", "models/a.sp"),
        (".INCLUDE \"my models/a.sp\"", "my models/a.sp"),
        (".include 'é.sp'", "é.sp"),
        (".include '\"'", "\""),
        (".include $PDK/a.sp", "$PDK/a.sp"),
        (".include C:\\pdk\\a=1.sp", "C:\\pdk\\a=1.sp"),
    ] {
        assert_eq!(read(line), Ok(Card::Include(path.into())), "{line}");
    }
    for line in [".include", ".include \"\"", ".include \"", ".include a b", ".include \"a\" b", ".include \"a", ".include a\"b"] {
        refused(line, Dialect::Ngspice, "takes one path");
    }
    assert_eq!(read(".Ends INV"), Ok(Card::Ends(Some("INV".into()))));
    assert_eq!(read(".ends"), Ok(Card::Ends(None)));
    refused(".ends inv 2", Dialect::Ngspice, "at most the name");
    refused(".end inv", Dialect::Ngspice, "nothing after it");
    refused(".subckt", Dialect::Ngspice, "has no name");
    refused(".subckt inv a A", Dialect::Ngspice, "\"A\" twice");
    refused(".subckt inv a 0", Dialect::Ngspice, "always ground");
    refused(".subckt inv gnd a GND", Dialect::Ngspice, "\"GND\" twice");
    let definitions = vec![("w".to_owned(), "1u".to_owned()), ("L_2".to_owned(), "{ w*2 }".to_owned())];
    assert_eq!(read(".PARAM w = 1u L_2={ w*2 }"), Ok(Card::Param(definitions)));
    for line in [".param", ".param w", ".param w w=1"] {
        refused(line, Dialect::Ngspice, ".param takes name=value definitions");
    }
    refused(".param w=1 l", Dialect::Ngspice, "comes after a parameter");
    refused(".param w=1 W=2", Dialect::Ngspice, "given twice");
    refused(".param w=a + b", Dialect::Ngspice, "comes after a parameter");
    refused(".param f(x)={x}", Dialect::Ngspice, "neither a name nor a value");
    refused(".param a.b=1", Dialect::Ngspice, "not made of letters");
    refused(".param a-b=1", Dialect::Ngspice, "not made of letters");
    for line in [".params w=1", ".lib a tt", ".inc a", ".trans 1n 1u", ".optionss scale=1u", ".title x", "."] {
        refused(line, Dialect::Ngspice, "the control card");
    }
}

#[test]
fn a_name_is_what_a_netlist_reads_back_as_one() {
    use crate::{Netlist, is_name, parse, write};

    for name in ["out", "VDD!", "0", "_net3", "a/b", "/top/n", "X1.n<3>", "d[3]", "n#1", "+", "5v", "a$b", "a\\b", ".end", "a:b", "a*"] {
        assert!(is_name(name), "{name:?}");
    }
    // Text that is a word to nobody, or that starts a comment, a value or another word somewhere.
    let marks = [",", ";", "=", "(", ")", "{", "}", "'", "\"", "//"].map(|mark| format!("a{mark}b"));
    let whole = ["", " ", "a b", "a\tb", " a", "a ", "*a", "$a", "a$", "a\\", "a:", "Params:a", "/", "{a}", "'a'", "n\u{e9}t", "a\nb", "a\0"];
    for text in marks.iter().map(String::as_str).chain(whole) {
        assert!(!is_name(text), "{text:?}");
        let instance = SubcircuitInstance { name: "X1".into(), subcircuit: "s".into(), connections: vec![text.into()], parameters: vec![] };
        let netlist = Netlist { instances: vec![instance], ..Netlist::default() };
        assert!([Dialect::Spice3, Dialect::Ngspice, Dialect::Cdl].iter().all(|&dialect| write(&netlist, dialect).is_err()), "{text:?}");
    }
    // Every short text of these characters: a name is what every dialect reads back.
    let characters: Vec<char> = "a0$/*:;\\ =+.".chars().collect();
    let words =
        |shorter: Vec<String>| -> Vec<String> { shorter.iter().flat_map(|text| characters.iter().map(move |&c| format!("{text}{c}"))).collect() };
    let one = words(vec![String::new()]);
    let two = words(one.clone());
    for text in one.into_iter().chain(two.clone()).chain(words(two)) {
        let kept = |dialect| {
            // CDL has no title line.
            let title = if dialect == Dialect::Cdl { "" } else { "title\n" };
            let read = parse(&format!("{title}X1 {text} n s\n"), dialect);
            read.is_ok_and(|netlist| netlist.instances.iter().any(|instance| instance.connections == [text.as_str(), "n"]))
        };
        assert_eq!(is_name(&text), [Dialect::Spice3, Dialect::Ngspice, Dialect::Cdl].into_iter().all(kept), "{text:?}");
    }
}
