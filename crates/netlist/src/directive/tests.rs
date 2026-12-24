use super::*;
use crate::parse;

fn read(card: &str, dialect: Dialect) -> Result<Directive> {
    let (head, rest) = card.split_once(' ').unwrap_or((card, ""));
    Directive::read(&folded(head), rest, dialect)
}

/// Each card, what it means and how it is written, in ngspice and SPICE3.
#[track_caller]
fn reads(card: &str, expected: &Directive, written: &str) {
    for dialect in [Dialect::Ngspice, Dialect::Spice3] {
        assert_eq!(read(card, dialect).as_ref(), Ok(expected), "{card}");
    }
    assert_eq!(expected.render(), written);
    assert_eq!(expected.head(), written.split(' ').next().unwrap());
}

#[track_caller]
fn refused(card: &str, reason: &str) {
    let refusal = read(card, Dialect::Ngspice).expect_err(card).to_string();
    assert!(refusal.contains(reason), "{card:?} gave {refusal}");
}

fn some(text: &str) -> Option<String> {
    Some(text.into())
}

fn pairs(pairs: &[(&str, &str)]) -> Vec<(String, String)> {
    pairs.iter().map(|(name, value)| ((*name).to_owned(), (*value).to_owned())).collect()
}

#[test]
fn analyses_have_their_arguments_in_fields() {
    reads(".op", &Directive::OperatingPoint, ".op");
    let sweep = |source: &str, start: &str, stop: &str, step: &str| Sweep {
        source: source.into(),
        start: start.into(),
        stop: stop.into(),
        step: step.into(),
    };
    let one = sweep("V1", "0", "1.8", "10m");
    reads(".DC V1 0 1.8 10m", &Directive::DcSweep { inner: one.clone(), outer: None }, ".dc V1 0 1.8 10m");
    let two = Directive::DcSweep { inner: one, outer: Some(sweep("temp", "-40", "{t}", "'a b'")) };
    reads(".dc V1 0 1.8 10m temp -40 {t} 'a b'", &two, ".dc V1 0 1.8 10m temp -40 {t} 'a b'");

    for (name, spacing) in [("dec", FrequencySpacing::Decade), ("OCT", FrequencySpacing::Octave), ("lin", FrequencySpacing::Linear)] {
        let ac = Directive::Ac { spacing, points: "10".into(), start: "1".into(), stop: "1meg".into() };
        reads(&format!(".ac {name} 10 1 1meg"), &ac, &format!(".ac {} 10 1 1meg", folded(name)));
    }

    let tran = |start, max_step, use_initial_conditions| Directive::Transient {
        step: "1n".into(),
        stop: "1u".into(),
        start,
        max_step,
        use_initial_conditions,
    };
    reads(".tran 1n 1u", &tran(None, None, false), ".tran 1n 1u");
    reads(".tran 1n 1u UIC", &tran(None, None, true), ".tran 1n 1u uic");
    reads(".tran 1n 1u 0.5u", &tran(some("0.5u"), None, false), ".tran 1n 1u 0.5u");
    reads(".tran 1n 1u 0 {h} uic", &tran(some("0"), some("{h}"), true), ".tran 1n 1u 0 {h} uic");
}

#[test]
fn requests_and_settings_have_their_names_and_values_in_fields() -> Result<()> {
    let save = Directive::Save(["v(a,b)", "all", "@m.x1.m1[gm]", "V1#branch", "i(V1)"].map(str::to_owned).to_vec());
    reads(".save v( a , b ) all @m.x1.m1[gm] V1#branch i( V1)", &save, ".save v(a,b) all @m.x1.m1[gm] V1#branch i(V1)");
    let voltages = pairs(&[("x1.b", "1.5"), ("A", "{vdd}")]);
    reads(".ic V ( x1.b ) = 1.5 v(A)={vdd}", &Directive::InitialConditions(voltages.clone()), ".ic v(x1.b)=1.5 v(A)={vdd}");
    reads(".nodeset V(x1.b)=1.5 v(A)={vdd}", &Directive::NodeSet(voltages), ".nodeset v(x1.b)=1.5 v(A)={vdd}");
    let options = Directive::Options(vec![("reltol".into(), some("1e-4")), ("NOACCT".into(), None), ("method".into(), some("gear"))]);
    reads(".options reltol = 1e-4 NOACCT method=gear", &options, ".options reltol=1e-4 NOACCT method=gear");
    reads(".option reltol=1e-4 NOACCT method=gear", &options, ".options reltol=1e-4 NOACCT method=gear");

    assert_eq!(read(".temp -40", Dialect::Ngspice)?, Directive::Temperature("-40".into()));
    assert!(read(".temp -40", Dialect::Spice3).is_err_and(|refusal| refusal.to_string().contains("SPICE3 has no .temp card")));
    // Only ngspice reads a parameter without braces, and not on every card.
    assert_eq!(read(".ic v(a)=vdd", Dialect::Ngspice)?, Directive::InitialConditions(pairs(&[("a", "vdd")])));
    assert!(
        read(".ic v(a)=vdd", Dialect::Spice3)
            .is_err_and(|refusal| refusal.to_string().contains("\"vdd\" is not a number; put a parameter in braces"))
    );
    Ok(())
}

#[test]
fn cards_that_do_not_fit_are_refused() {
    for (card, reason) in [
        (".op 1", "\"1\" is left over; expected .op with nothing"),
        (".dc", ".dc has no source"),
        (".dc V1 0 1", "the step of .dc should be a number or an expression in braces, and there is nothing"),
        (".dc V1 0 1 .1 V2", "the start of .dc should be"),
        (".dc V1 0 1 1 V2 0 1 1 V3 0 1 1", "\"V3\" is left over; expected .dc with one or two times"),
        (".dc 'a' 0 1 1", "a name belongs"),
        (".dc V1 0 vdd 1", "\"vdd\" is not a number; put a parameter in braces"),
        (".ac dec 10 1 f", "\"f\" is not a number; put a parameter in braces"),
        (".tran 1n t", "\"t\" is not a number; put a parameter in braces"),
        (".tran 1n 1u sweep", "\"sweep\" is not a number; put a parameter in braces"),
        (".temp t", "\"t\" is not a number; put a parameter in braces"),
        (".ac 10 1 1meg", "\"10\" stands where dec, oct or lin belongs"),
        (".ac dec 10 1", "the stop of .ac should be"),
        (".ac dec 10 1 1meg sweep", "\"sweep\" is left over"),
        (".tran 1n", "the stop of .tran should be"),
        (".tran 1n uic", "the stop of .tran should be a number or an expression in braces, and there is \"uic\""),
        (".tran 1n 1u uic 0", "\"0\" is left over"),
        (".tran 1n 1u 0 1n 5", "\"5\" is left over"),
        (".tran 1n 1u sweep=1", "\"sweep\" is left over"),
        (".save", ".save has no signal"),
        (".save v(a", "the signal \"v(a\" is not closed"),
        (".save v(a,b,c)", "the signal \"v(a,b\" is not closed"),
        (".save v()", "\")\" stands where a name belongs"),
        (".save a=b", "\"=\" stands where a name belongs"),
        (".save v(a", "is not closed"),
        (".save v(", ".save ends inside a signal"),
        (".save v(a)-v(b)", "nothing separates the signal \"v(a)\" from the text after it"),
        (".save v(a)v(b)", "nothing separates the signal \"v(a)\" from the text after it"),
        (".save v(a) i (V1)", "a blank before the parenthesis of the signal \"i\""),
        (".save a\t(b)", "a blank before the parenthesis of the signal \"a\""),
        (".ic", ".ic has no v(net)=value"),
        (".ic v(a)", "the card ends where a part of v(net)=value belongs, the only form of .ic that is read"),
        (".ic v(a,b)=1", "\",\" stands where a part of v(net)=value belongs"),
        (".ic i(L1)=1", "\"i\" stands where a part of v(net)=value belongs"),
        (".ic a=1", "\"a\" stands where"),
        (".ic v(a)=", "the voltage of \"a\" in .ic should be"),
        (".nodeset all=1", "\"all\" stands where a part of v(net)=value belongs, the only form of .nodeset"),
        (".temp", "the temperature of .temp should be"),
        (".temp 27 85", "\"85\" is left over; expected .temp with one temperature"),
        (".options", ".options names no option"),
        (".options a.b=1", "the option \"a.b\" is not made of letters, digits and _"),
        (".options reltol=", "the option \"reltol\" has no value after its ="),
        (".options =1", "\"=\" stands where a name belongs"),
        (".options 5", "the option \"5\" is not made of"),
    ] {
        refused(card, reason);
    }
    // ngspice gives a .save card to its command language, which has these.
    for signal in ["a>x", "a<x", "a|x", "a&x", "x$y", "`x`", "v(a>x)", "v(a,`x`)"] {
        refused(&format!(".save {signal}"), "ngspice gives its characters");
    }
    refused(".save $x", "neither a name nor a value");
}

/// Of two settings, ngspice 42 takes the first or the last, depending on the card.
#[test]
fn nothing_is_set_twice() -> Result<()> {
    let twice = |cards: &str, setting: &str| {
        let refusal = parse(&format!("t\n{cards}"), Dialect::Ngspice).expect_err(cards).to_string();
        assert!(refusal.contains("line 3: ") && refusal.contains(&format!("{setting} is set twice")), "{cards:?} gave {refusal}");
    };
    twice(".options reltol=1e-4\n.option RELTOL=1e-5", "the option reltol");
    twice(".temp 27\n.temp 85", "the option temp");
    twice(".options temp=27\n.temp 85", "the option temp");
    twice(".ic v(a)=1\n.ic v(b)=1 v(A)=1", "v(a) in .ic");
    twice("*\n.nodeset v(a)=1 v(a)=1", "v(a) in .nodeset");
    twice(".ic v(0)=1\n.ic v(b)=1 v(GND)=1", "v(0) in .ic");
    let cards = "t\n.ic v(a)=1\n.nodeset v(a)=1\n.op\n.op\n.tran 1n 1u\n.tran 1n 2u\n.save a\n.save a";
    assert_eq!(parse(cards, Dialect::Ngspice)?.directives.len(), 8);
    Ok(())
}

/// The options that a circuit without its options cannot do without.
#[test]
fn only_options_that_are_known_to_be_harmless_pass() -> Result<()> {
    let check = |card: &str, all| refuse_options(&parse(&format!("t\n{card}"), Dialect::Ngspice)?, all, "netlist::flatten");
    assert!(HARMLESS_OPTIONS.is_sorted());
    for card in [".options RelTol=1e-4 noacct method=gear temp=85", ".options parhier=LOCAL", ".temp 85", ".op"] {
        check(card, true)?;
        check(card, false)?;
    }
    for name in ["scale", "scalm", "defw", "defl", "defad", "wnflag", "unheard_of"] {
        let card = format!(".options {name}=1u");
        check(&card, false)?;
        let refusal = check(&card, true).expect_err(name).to_string();
        assert!(refusal.contains(&format!("the option \"{name}\" could change what the values on a device card mean")), "{refusal}");
    }
    for card in [".options parhier=global", ".options parhier"] {
        for all in [true, false] {
            assert!(check(card, all).is_err_and(|refusal| refusal.to_string().contains("makes an outer parameter hide an inner one")), "{card}");
        }
    }
    Ok(())
}
