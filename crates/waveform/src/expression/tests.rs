use proptest::prelude::*;

use super::*;

fn reason(text: &str) -> String {
    match Expression::parse(text) {
        Err(Refusal::Invalid { what: WHAT, reason } | Refusal::Unsupported { what: WHAT, reason }) => reason,
        other => panic!("{text}: {other:?}"),
    }
}

/// The steps of an expression in the order of the calculation, each as a word.
fn order(text: &str) -> String {
    let expression = Expression::parse(text).unwrap_or_else(|refusal| panic!("{text}: {refusal}"));
    let word = |placed: &Placed| match placed.step {
        Step::Number(value) => format!("{value}"),
        Step::Name(index) => expression.names[index].clone(),
        Step::Negate => "minus".to_owned(),
        Step::Binary(operator) => operator.symbol().to_string(),
        Step::Call(function) => function.name().to_owned(),
    };
    expression.steps.iter().map(word).collect::<Vec<_>>().join(" ")
}

#[test]
fn operators_have_the_order_of_mathematics() {
    for (text, expected) in [
        ("1+2*3", "1 2 3 * +"),
        ("(1+2)*3", "1 2 + 3 *"),
        ("a-b-c", "a b - c -"),
        ("a/b*c/d", "a b / c * d /"),
        ("a*b^2", "a b 2 ^ *"),
        ("2^-1", "2 1 minus ^"),
        ("2^-1*4", "2 1 minus ^ 4 *"),
        ("(-2)^2", "2 minus 2 ^"),
        ("-(2^2)", "2 2 ^ minus"),
        ("(2^3)^2", "2 3 ^ 2 ^"),
        ("2^(3^2)", "2 3 2 ^ ^"),
        ("-a*b", "a minus b *"),
        ("a*-b/c", "a b minus * c /"),
        ("a - -b", "a b minus -"),
        ("--a", "a minus minus"),
        ("1-a^2", "1 a 2 ^ -"),
        ("max(a, min(b,c)+1)*2", "a b c min 1 + max 2 *"),
        (" abs ( ( v(out) ) ) ", "v(out) abs"),
        ("ABS(a)", "a abs"),
        ("2*pi", "2 3.141592653589793 *"),
    ] {
        assert_eq!(order(text), expected, "{text}");
    }
}

/// Programs do not agree on these, so nobody gets one of the answers without a word.
#[test]
fn powers_that_are_read_in_two_ways_are_refused() {
    for (text, place) in [("-2^2", "1 of the expression, \"-2^2\""), ("3*-a^2", "3 of"), ("2^-a^2", "3 of"), ("--a^2", "2 of")] {
        let reason = reason(text);
        assert!(reason.contains(&format!("at character {place}")) && reason.contains("Write -(a^b) or (-a)^b"), "{text}: {reason}");
    }
    assert!(reason("2^3^2").contains("at character 4 of the expression, \"^2\": a power of a power is read in two ways"));
    assert!(reason("2**3").contains("at character 3 of the expression, \"*3\": a power is written with ^"));
}

#[test]
fn a_mistake_is_shown_with_its_place() {
    let operand = "expected a number, a signal, a function or a parenthesis";
    let operator = "expected an operator, such as *, or the end";
    for (text, place, expected) in [
        ("", "at the end of the expression", operand),
        ("  ", "at the end of the expression", operand),
        ("a+", "at the end of the expression", operand),
        ("a+*b", "at character 3 of the expression, \"*b\"", operand),
        ("+a", "at character 1 of", operand),
        ("abs()", "at character 5 of the expression, \")\"", operand),
        ("min(a,)", "at character 7 of", operand),
        ("a b", "at character 3 of the expression, \"b\"", operator),
        ("2(a)", "at character 2 of the expression, \"(a)\"", operator),
        ("(a)(b)", "at character 4 of", operator),
        ("v(a)v(b)", "at character 5 of the expression, \"v(b)\"", operator),
        ("2 'a'", "at character 3 of", operator),
        ("(a", "at character 1 of", "a parenthesis is not closed"),
        ("a*(b+abs(c)", "at character 3 of", "a parenthesis is not closed"),
        ("a)", "at character 2 of", "closes nothing"),
        ("(a,b)", "at character 3 of", "a comma only separates"),
        ("abs(a,b)", "at character 6 of", "a comma only separates"),
        ("min(a,b,c)", "at character 8 of", "a comma only separates"),
        ("a>b", "at character 2 of the expression, \">b\"", "this character has no meaning here"),
        ("a = b", "at character 3 of", "no meaning"),
        ("ä²", "at character 2 of the expression, \"²\"", "no meaning"),
        ("a − b", "at character 3 of", "no meaning"),
        ("\"v(a-b)\"", "at character 1 of", "goes in single quotes"),
        ("'v(a)", "at character 1 of", "a single quote is not closed"),
        ("2*''", "at character 3 of", "no name between the quotes"),
        ("2*v(a", "at character 3 of", "not closed"),
        ("v()", "at character 1 of", "v() has no name in it"),
        ("abs+1", "at character 1 of", "abs is a function and needs its argument, as abs(...)"),
    ] {
        let reason = reason(text);
        assert!(reason.starts_with(place) && reason.contains(expected), "{text}: {reason}");
    }
}

#[test]
fn names_are_those_of_the_simulator() {
    for name in [
        "v(out)",
        "V(OUT)",
        "i(v1)",
        "v(x1.n1)",
        "v(bus[3])",
        "v(a<3>)",
        "v(vdd!)",
        "v(1)",
        "i(@r1[i])",
        "v(@m1[vgs])",
        "@m.x1.m1[id]",
        "@m1[gm]",
        "out",
        "x1.out",
        "time",
        "frequency",
        "v1#branch",
        "v(out)#branch",
        "onoise_spectrum",
        "bus[3]",
        "v",
        "v(ausgäng)",
        "ü",
    ] {
        assert!(is_word(name), "{name}");
        let expression = Expression::parse(&format!("2*{name}/3")).unwrap_or_else(|refusal| panic!("{refusal}"));
        assert_eq!(expression.names(), [name]);
    }
    for name in ["v(net-1)", "v(v-sweep)", "v(a/b)", "v(a,b)", "out-1", "1", "2stage", "a b", "it's", "''", "abs(x)", "v(a(1))", "v(a)-v(b)", "v()"] {
        assert!(!is_word(name), "{name}");
        let quoted = format!("2 * '{}'", name.replace('\'', "''"));
        assert_eq!(Expression::parse(&quoted).unwrap().names(), [name], "{quoted}");
    }
    let twice = Expression::parse("v(a)*V(A)+v(a)+Time").unwrap();
    assert_eq!(twice.names(), ["v(a)", "V(A)", "Time"]);
    assert_eq!(twice.in_lower_case().names(), ["v(a)", "v(a)", "time"]);
}

/// A hyphen or a slash can belong to the name of a net, so `v(a-b)` is never taken for one or the other.
#[test]
fn a_name_that_may_be_a_calculation_is_refused() {
    for (text, expected) in [
        ("v(a-b)", "v(a-b) can be one signal, whose name has a - in it, or a calculation. Write 'v(a-b)', in single quotes, for the signal"),
        ("2*i(x1/r2)", "Write 'i(x1/r2)', in single quotes, for the signal, or i(...) for each signal"),
        ("v(a+b)", "'v(a+b)'"),
        ("v(a*2)", "'v(a*2)'"),
        ("v(a^2)", "'v(a^2)'"),
        ("v(a,b)", "SPICE takes v(a,b) for a difference. Write it as v(...)-v(...)"),
        ("v(abs(a))", "v(...) takes the name of a net and no calculation"),
        ("v( out )", "write the name without blanks, as v(out)"),
        ("v (out)", "write v(...) without a blank before the parenthesis"),
        ("v('a')", "put the whole name in single quotes, as 'v(...)'"),
    ] {
        let reason = reason(text);
        assert!(reason.contains(expected), "{text}: {reason}");
    }
}

#[test]
fn a_function_with_several_meanings_is_refused_with_the_names_to_use() {
    for (text, expected) in [
        ("log(a)", "Write ln(x) or log10(x)"),
        ("dB(a)", "there is no function \"dB\": write db20(x) for voltages, currents and ratios of them, and db10(x) for powers"),
        ("phase(a)", "write phase_deg(x)"),
        ("ph(a)", "unwrapped_phase_deg(x)"),
        ("mag(a)", "write abs(x)"),
        ("real(a)", "write re(x)"),
        ("imag(a)", "write im(x)"),
        ("vdb(out)", "write db20(x)"),
        ("ddt(a)", "write deriv(x)"),
        ("sin(a)", "the functions are abs, re, im, phase_deg, unwrapped_phase_deg, db10, db20, sqrt, exp, ln, log10, min, max, deriv, integ. If"),
        ("out(3)", "put it in single quotes"),
        ("max(v(out))", "max takes two arguments, as max(a, b), and gives one of them for each sample. The max of a signal over the sweep is"),
    ] {
        let reason = reason(text);
        assert!(reason.contains("at character 1 of ") && reason.contains(expected), "{text}: {reason}");
    }
}

#[test]
fn numbers_have_the_scale_factors_of_spice() {
    for (text, expected) in [
        ("0.9", 0.9),
        (".5", 0.5),
        ("5.", 5.0),
        ("1e-9", 1e-9),
        ("1.5E+3", 1500.0),
        ("1k", 1e3),
        ("1K", 1e3),
        ("1meg", 1e6),
        ("1MEG", 1e6),
        ("1m", 1e-3),
        ("900m", 0.9),
        ("1.3u", 1.3e-6),
        ("4.7n", 4.7e-9),
        ("1P", 1e-12),
        ("1f", 1e-15),
        ("2g", 2e9),
        ("3T", 3e12),
        ("0k", 0.0),
        ("0e-999", 0.0),
    ] {
        let expression = Expression::parse(text).unwrap();
        assert_eq!(expression.steps, [Placed { step: Step::Number(expected), at: 0 }], "{text}");
    }
    for (text, expected) in [
        ("1M", "SPICE reads M as a thousandth, and others as a million. Write m or meg"),
        ("1F", "F can be a femto or a farad"),
        ("1mil", "mil can be 25.4e-6 or a thousandth"),
        ("1a", "an atto or an ampere"),
        ("1.8V", "\"1.8V\" is not a number. The scale factors are t, g, meg, k, m, u, n, p, f, and a number has no unit"),
        ("1MHz", "a number has no unit"),
        ("10kohm", "a number has no unit"),
        ("1e3k", "an exponent or a scale factor, and not both"),
        ("2stage", "A name that starts with a digit goes in single quotes"),
        ("1.2.3", "\"1.2.3\" is not a number"),
        ("1e", "is not a number"),
        (".", "expected a digit beside the point"),
        ("1e999", "beyond the range"),
        ("1e-999", "beyond the range"),
    ] {
        let reason = reason(text);
        assert!(reason.contains(expected), "{text}: {reason}");
    }
}

/// `out-1` is a difference here and a signal in some results.
#[test]
fn a_calculation_with_the_name_of_a_signal_is_found() {
    let found = |text: &str, name: &str| Expression::parse(text).unwrap().mistakable(name);
    assert_eq!(found("2*(out-1)", "out-1"), Some(3));
    assert_eq!(found("v(a)/v(b)", "v(a)/v(b)"), Some(0));
    assert_eq!(found("abs(x)+1", "abs(x)"), Some(0));
    assert_eq!(found("a*1", "1"), Some(2));
    assert_eq!(found("2*pi", "pi"), Some(2));
    assert_eq!(found("aa-a-a", "a-a"), Some(3), "a match before it does not start with a word");
    for (text, name) in [
        ("2*(out - 1)", "out-1"),
        ("2*'out-1'", "out-1"),
        ("out-10", "out-1"),
        ("about-1", "out-1"),
        ("a*1.0", "1"),
        ("a*11", "1"),
        ("a-bc", "a-b"),
        ("a-b", "a-b-c"),
        ("'pi'*2", "pi"),
        ("out-1", "out"),
        ("v(a)", "v(a)"),
        ("a-b", ""),
        ("OUT-1", "out-1"),
    ] {
        assert_eq!(found(text, name), None, "{text} and {name}");
    }
    assert_eq!(Expression::parse("2*OUT-1").unwrap().in_lower_case().mistakable("out-1"), Some(2));
}

#[test]
fn long_and_deep_expressions_are_refused_and_not_followed() {
    let nested = |depth: usize| format!("{}a{}", "(".repeat(depth), ")".repeat(depth));
    assert!(Expression::parse(&nested(MOST_NESTED)).is_ok());
    assert!(reason(&nested(MOST_NESTED + 1)).contains("nested more than 64 deep"));
    assert!(reason(&"abs(".repeat(1000)).contains("nested more than 64 deep"));
    // Those that are closed do not count.
    assert!(Expression::parse(&format!("abs(a){}", "+(a)*abs(a)".repeat(MOST_NESTED))).is_ok());
    assert!(reason(&"1+".repeat(MOST_BYTES)).contains("has 8192 bytes, and at most 4096 are read"));
    assert_eq!(Expression::parse(&format!("{}a", "-".repeat(MOST_BYTES - 1))).unwrap().steps.len(), MOST_BYTES);
    assert!(Expression::parse(&format!("1{}", "+1".repeat(2000))).is_ok());
    let four = "deriv(a)+integ(a)+deriv(deriv(a))";
    assert!(Expression::parse(four).is_ok());
    assert!(reason(&format!("{four}+unwrapped_phase_deg(a)")).contains("more than 4 uses of deriv, integ and unwrapped_phase_deg"));
    // Text from elsewhere is cut and its control characters are escaped.
    let refusal = reason(&format!("a \u{1b}[2J{}", "x".repeat(3000)));
    assert!(refusal.len() < 400 && !refusal.contains('\u{1b}'), "{refusal}");
}

/// Pieces that expressions are made of, and a few that they are not.
fn piece() -> impl Strategy<Value = String> {
    let pieces = [
        "v(a)", "v(a-b)", "time", "'x y'", "1.5", "2k", "1M", "pi", "abs(", "min(", "deriv(", "log(", "(", ")", ",", "+", "-", "*", "/", "^", " ",
        "'", "é", ".", "e", "\u{0}", "v(", "#", "[",
    ];
    prop_oneof![4 => prop::sample::select(pieces.to_vec()).prop_map(str::to_owned), 1 => any::<char>().prop_map(String::from)]
}

proptest! {
    #[test]
    fn no_text_makes_the_reader_panic(any in ".*", pieces in prop::collection::vec(piece(), 0..40)) {
        for text in [any, pieces.concat()] {
            if let Ok(expression) = Expression::parse(&text) {
                // Every step leaves one value, and every operand is there.
                let depth = expression.steps.iter().try_fold(0_usize, |depth, placed| match placed.step {
                    Step::Number(_) | Step::Name(_) => Some(depth + 1),
                    Step::Negate => (depth > 0).then_some(depth),
                    Step::Binary(_) => (depth > 1).then(|| depth - 1),
                    Step::Call(function) => (depth >= function.arguments()).then(|| depth + 1 - function.arguments()),
                });
                prop_assert_eq!(depth, Some(1));
                prop_assert!(expression.steps.iter().all(|placed| text.trim().is_char_boundary(placed.at)));
                let _ = expression.mistakable("a-b");
            }
        }
    }

    /// Any name can be written, and what is written means that name only.
    #[test]
    fn every_name_can_be_quoted(name in ".{1,20}") {
        let expression = Expression::parse(&format!("'{}'*2", name.replace('\'', "''"))).unwrap();
        prop_assert_eq!(expression.names(), [name.as_str()]);
        if is_word(&name) && Function::named(&name.to_ascii_lowercase()).is_none() && !name.eq_ignore_ascii_case(PI) {
            let expression = Expression::parse(&format!("{name}*2")).unwrap();
            prop_assert_eq!(expression.names(), [name.as_str()]);
        } else if let Ok(expression) = Expression::parse(&format!("{name}*2")) {
            prop_assert!(expression.names() != [name.as_str()], "{:?} is read as a name without quotes", name);
        }
    }
}
