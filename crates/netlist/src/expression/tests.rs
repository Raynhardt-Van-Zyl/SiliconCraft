use std::cmp::Ordering;

use proptest::prelude::*;

use crate::{Dialect, Netlist, Refusal, Result, parse, resolve_parameters};

/// The value of an expression that may use `wn`, `two`, `less` and `zero`.
fn evaluate(text: &str) -> Result<String> {
    let known = [("wn", "1.5u"), ("two", "2"), ("less", "{0-3}"), ("zero", "0"), ("_a1", "7"), ("result", text)];
    let parameters = known.map(|(name, value)| (name.to_owned(), value.to_owned())).to_vec();
    let resolved = resolve_parameters(&Netlist { parameters, ..Netlist::default() })?;
    Ok(resolved.parameters[5].1.clone())
}

#[track_caller]
fn gives(cases: &[(&str, &str)]) {
    for (text, expected) in cases {
        assert_eq!(evaluate(text).as_deref(), Ok(*expected), "{text}");
    }
}

#[track_caller]
fn refused(cases: &[(&str, &str)]) {
    for (text, reason) in cases {
        let refusal = evaluate(text).expect_err(text).to_string();
        assert!(refusal.contains("the parameter \"result\" in the main circuit: ") && refusal.contains(reason), "{text:?} gave {refusal}");
    }
}

#[test]
fn precedence_and_associativity_are_those_of_the_grammar() {
    gives(&[
        ("{1+2*3}", "7"),
        ("{(1+2)*3}", "9"),
        ("{10-4-3}", "3"),
        ("{10-(4-3)}", "9"),
        ("{100/10/5}", "2"),
        ("{100/10*5}", "50"),
        ("{100/(10*5)}", "2"),
        ("{2*3**2}", "18"),
        ("{12/2**2}", "3"),
        ("{1-2**2}", "-3"),
        ("{(2**3)**2}", "64"),
        ("{2**(3**2)}", "512"),
        ("{-2*3}", "-6"),
        ("{2*-3}", "-6"),
        ("{2--3}", "5"),
        ("{2+-3}", "-1"),
        ("{-+-two}", "2"),
        ("{(-3)**2}", "9"),
        ("{-(3**2)}", "-9"),
        ("{12/-two*3}", "-18"),
        ("{2**-two*8}", "2"),
    ]);
}

#[test]
fn numbers_take_scale_factors_and_a_minus_ends_them() {
    gives(&[
        ("{2u}", "0.000002"),
        ("{2*1.5MEG}", "3000000"),
        ("{1m+1M}", "0.002"),
        ("{2e-3}", "0.002"),
        ("{2-3}", "-1"),
        ("{1e3-2}", "998"),
        ("{1E+2+1}", "101"),
        ("{1k-1}", "999"),
        ("{.5+5.}", "5.5"),
        ("{1.3e+11p}", "0.13"),
        ("{10kohm/2}", "5000"),
    ]);
    refused(&[
        ("{10A}", "\"10A\" is ambiguous"),
        ("{1e-12F}", "ambiguous"),
        ("{2wn}", "\"2wn\" is not a SPICE number"),
        ("{1.2.3}", "\"1.2.3\" is not a SPICE number"),
        ("{1e+wn}", "\"1e\" is not a SPICE number"),
        ("{0x10}", "\"0x10\" is not a SPICE number"),
        ("{.}", "no digits"),
        ("{1e-40*1}", "out of range"),
    ]);
}

#[test]
fn text_reads_the_same_with_any_delimiters() {
    gives(&[
        ("{2*wn}", "0.000003"),
        ("'2*WN'", "0.000003"),
        ("2*Wn", "0.000003"),
        ("{ 2\t* { wn } }", "0.000003"),
        ("{((wn))*2}", "0.000003"),
        ("wn", "0.0000015"),
        ("-wn", "-0.0000015"),
        ("{_A1}", "7"),
        ("{two}", "2"),
    ]);
    // A plain number keeps its spelling.
    gives(&[("1.50U", "1.50U"), ("-0", "-0"), ("1e-40", "1e-40")]);
}

#[test]
fn results_are_exact_or_refused() {
    gives(&[
        ("{0.1+0.2}", "0.3"),
        ("{1/3*3}", "1"),
        ("{wn/3}", "0.0000005"),
        ("{wn/7*2/3*21}", "0.000003"),
        ("{1/8}", "0.125"),
        ("{1/2**18}", "0.000003814697265625"),
        ("{1u*1p}", "0.000000000000000001"),
        ("{1.6e-19*2}", "0.00000000000000000032"),
        ("{1/2**36}", "0.000000000014551915228366851806640625"),
        ("{0*less}", "0"),
        ("{10**35}", &format!("1{}", "0".repeat(35))),
    ]);
    refused(&[
        ("{1/3}", "\"{1/3}\": the result 1/3 has no finite decimal, and is not rounded"),
        ("{-1/7}", "the result -1/7 has no finite decimal"),
        ("{1/2**37}", "needs more than 36 fractional places"),
        ("{1u*1p*1u*1p/10}", "needs more than 36 fractional places"),
        ("{10**36}", "more than 36 digits"),
        ("{1e20+1e-18}", "more than 36 digits"),
        ("{1/zero}", "a division by zero"),
        ("{1/(two-2)}", "a division by zero"),
    ]);
}

#[test]
fn powers_are_whole_and_unambiguous() {
    gives(&[
        ("{2**10}", "1024"),
        ("{2 ** 0}", "1"),
        ("{less**0}", "1"),
        ("{zero**3}", "0"),
        ("{10**-18}", "0.000000000000000001"),
        ("{(1/4)**-2}", "16"),
        ("{less**2}", "9"),
        ("{less**-2*9}", "1"),
        ("{1**1e30}", "1"),
        ("{(0-1)**1e30}", "1"),
        ("{zero**1e30}", "0"),
    ]);
    refused(&[
        ("{4**0.5}", "not a whole number"),
        ("{2**(1/3)}", "not a whole number"),
        ("{zero**zero}", "zero to the power zero"),
        ("{zero**-1}", "a division by zero"),
        ("{less**3}", "an odd power of a negative number"),
        ("{less**-1}", "an odd power of a negative number"),
        ("{-2**2}", "a minus sign before a power"),
        ("{3*-two**2}", "a minus sign before a power"),
        ("{2**3**2}", "a power of a power"),
        ("{2**1e30}", "2^127"),
        ("{0.5**1e30}", "2^127"),
    ]);
}

/// Each part of a fraction stays below 2^127, and nothing wraps on the way there.
#[test]
fn numbers_are_bounded_at_every_step() {
    gives(&[
        ("{2**126/2**125}", "2"),
        ("{(2**126-1+2**126)/(2**126-1+2**126)}", "1"),
        ("{1/2**126*2**126}", "1"),
        ("{2**100*(1/2**100)}", "1"),
        // These fit only if common factors go before the numbers are multiplied.
        ("{2**100*(3**20/2**100)}", "3486784401"),
        ("{3**20/2**100*2**100}", "3486784401"),
        ("{(1/2**100+1/2**100)*2**99}", "1"),
        ("{(0-2**126-(2**126-1))/(2**126-1+2**126)}", "-1"),
    ]);
    refused(&[
        ("{2**127}", "2^127"),
        ("{(2**126-1+2**126)+1}", "2^127"),
        ("{0-(2**126-1)-2**126-1}", "2^127"),
        ("{2**64*2**63}", "2^127"),
        ("{1e30*1e30/1e30}", "2^127"),
        ("{(0-2**64)*2**63}", "2^127"),
        ("{1/2**64/2**63}", "2^127"),
        ("{1/3**60+1/2**60}", "2^127"),
    ]);
}

#[test]
fn operators_and_functions_of_other_dialects_are_refused_by_name_and_place() {
    refused(&[
        ("{sqrt(2)}", "\"{sqrt(2)}\": the function \"sqrt\" at character 2"),
        ("{2*max (wn, 1)}", "the function \"max\" at character 4"),
        ("{two ? 1 : 2}", "the operator ? at character 6"),
        ("{two==2}", "the operator == at character 5"),
        ("{two<=2}", "the operator <= at character 5"),
        ("{two<2}", "the operator < at character 5"),
        ("{two&&2}", "the operator && at character 5"),
        ("{!two}", "the operator ! at character 2"),
        ("{two%2}", "the operator % at character 5"),
        ("{two\\2}", "the operator \\ at character 5"),
        ("{two^2}", "a power in some simulators and an exclusive or in others"),
        ("'two^2'", "the operator ^ at character 5"),
        ("two?1:2", "the operator ? at character 4"),
    ]);
}

#[test]
fn text_that_is_not_an_expression_is_refused_with_its_place() {
    refused(&[
        ("{}", "'}' at character 2 stands where a number, a name or a parenthesis belongs"),
        ("''", "it ends where a number"),
        ("", "it ends where a number"),
        ("{1+}", "'}' at character 4"),
        ("{*2}", "'*' at character 2"),
        ("{2***2}", "'*' at character 5"),
        ("{2* *2}", "'*' at character 5"),
        ("{2//2}", "'/' at character 4"),
        ("{1 2}", "'2' at character 4 stands where an operator belongs"),
        ("{two wn}", "'w' at character 6"),
        ("{2(3)}", "'(' at character 3"),
        ("{two.wn}", "'.' at character 5"),
        ("{two$}", "'$' at character 5"),
        ("{(1}", "'}' at character 4 stands where ')' belongs"),
        ("(1}", "'}' at character 3 stands where ')' belongs"),
        ("{1", "it ends where '}' belongs"),
        ("1)", "')' at character 2 stands where nothing more belongs"),
        ("{1}2}", "'2' at character 4"),
        ("'1", "a single quote is not closed"),
        ("'", "a single quote is not closed"),
        ("{1é}", "'é' at character 3"),
        ("a.b", "\"a\" at character 1 is not defined"),
        ("{2*wnn}", "\"wnn\" at character 4 is not defined"),
        ("nan", "\"nan\" at character 1 is not defined"),
        ("temper", "\"temper\" at character 1 is not defined"),
    ]);
}

/// Text decides how much work and memory there is, not nesting or the numbers in it.
#[test]
fn hostile_expressions_do_not_exhaust_the_stack() -> Result<()> {
    let nested = |depth: usize| format!("{}1{}", "(".repeat(depth), ")".repeat(depth));
    assert_eq!(evaluate(&nested(100))?, "1");
    assert_eq!(evaluate(&format!("{}{}", nested(100), "+(1)".repeat(1000)))?, "1001");
    refused(&[(&nested(101), "more than 100 parentheses"), (&"(".repeat(1_000_000), "more than 100 parentheses")]);
    // The braces around the whole count too.
    assert_eq!(evaluate(&format!("{{{}}}", nested(99)))?, "1");
    refused(&[(&format!("{{{}}}", nested(100)), "more than 100 parentheses and braces"), (&"{".repeat(1_000_000), "more than 100 parentheses")]);
    assert_eq!(evaluate(&format!("0{}", "+1".repeat(200_000)))?, "200000");
    assert_eq!(evaluate(&format!("1{}", "*(1)".repeat(200_000)))?, "1");
    assert_eq!(evaluate(&format!("{}1", "-".repeat(200_001)))?, "-1");
    refused(&[("{9**99**99}", "a power of a power"), ("{(9**99)**99}", "2^127"), ("{1e99999999999*1}", "out of range")]);
    // A refusal quotes only the start of a long text.
    let long = evaluate(&format!("{}!", "1+".repeat(100_000))).expect_err("refused").to_string();
    assert!(long.len() < 300, "{long}");
    Ok(())
}

/// An unsigned integer of any size, as decimal digits with the lowest first and no zero last.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Big(Vec<u8>);

impl Big {
    fn new(digits: impl Iterator<Item = u8>) -> Self {
        let mut digits: Vec<u8> = digits.collect();
        while digits.last() == Some(&0) {
            digits.pop();
        }
        Self(digits)
    }

    /// Turn sums of digits into digits.
    fn carried(sums: Vec<u32>) -> Self {
        let mut carry = 0;
        let digits = sums.into_iter().chain([0; 10]).map(|sum| {
            carry += sum;
            let digit = carry % 10;
            carry /= 10;
            u8::try_from(digit).unwrap()
        });
        Self::new(digits.collect::<Vec<_>>().into_iter())
    }

    fn plus(&self, other: &Self) -> Self {
        let digit = |number: &Self, at: usize| u32::from(number.0.get(at).copied().unwrap_or(0));
        Self::carried((0..self.0.len().max(other.0.len())).map(|at| digit(self, at) + digit(other, at)).collect())
    }

    /// The difference, for `other` not above `self`.
    fn minus(&self, other: &Self) -> Self {
        let mut borrow = 0;
        Self::new((0..self.0.len()).map(|at| {
            let digit = 10 + self.0[at] - borrow - other.0.get(at).copied().unwrap_or(0);
            borrow = u8::from(digit < 10);
            digit % 10
        }))
    }

    fn times(&self, other: &Self) -> Self {
        let mut sums = vec![0; self.0.len() + other.0.len()];
        for (at, a) in self.0.iter().enumerate() {
            for (beside, b) in other.0.iter().enumerate() {
                sums[at + beside] += u32::from(*a) * u32::from(*b);
            }
        }
        Self::carried(sums)
    }

    fn compare(&self, other: &Self) -> Ordering {
        self.0.len().cmp(&other.0.len()).then_with(|| self.0.iter().rev().cmp(other.0.iter().rev()))
    }

    /// The quotient by long division, if nothing is left over.
    fn divided_exactly_by(&self, other: &Self) -> Option<Self> {
        let mut rest = Self(Vec::new());
        let mut quotient = Vec::new();
        for digit in self.0.iter().rev() {
            rest = Self::new([*digit].into_iter().chain(rest.0));
            let mut count = 0;
            while rest.compare(other) != Ordering::Less {
                rest = rest.minus(other);
                count += 1;
            }
            quotient.push(count);
        }
        rest.0.is_empty().then(|| Self::new(quotient.into_iter().rev()))
    }
}

/// A fraction that is never reduced, with the most digits that any step to it had.
#[derive(Debug, Clone)]
struct Fraction {
    negative: bool,
    above: Big,
    below: Big,
    widest: usize,
}

impl Fraction {
    fn new(negative: bool, above: Big, below: Big, widest: usize) -> Self {
        let widest = widest.max(above.0.len()).max(below.0.len());
        Self { negative, above, below, widest }
    }

    fn plus(&self, other: &Self, negate: bool) -> Self {
        let (a, b) = (self.above.times(&other.below), other.above.times(&self.below));
        let negate = other.negative != negate;
        let (negative, above) = match (self.negative == negate, a.compare(&b)) {
            (true, _) => (self.negative, a.plus(&b)),
            (false, Ordering::Less) => (negate, b.minus(&a)),
            (false, _) => (self.negative, a.minus(&b)),
        };
        // The largest sum on the way, which the difference of two large products can hide.
        let widest = self.widest.max(other.widest).max(a.0.len()).max(b.0.len());
        Self::new(negative, above, self.below.times(&other.below), widest)
    }

    fn times(&self, other: &Self) -> Self {
        let widest = self.widest.max(other.widest);
        Self::new(self.negative != other.negative, self.above.times(&other.above), self.below.times(&other.below), widest)
    }

    fn inverse(&self) -> Option<Self> {
        (!self.above.0.is_empty()).then(|| Self { above: self.below.clone(), below: self.above.clone(), ..self.clone() })
    }

    /// The canonical decimal, if it has at most 36 digits and 36 places.
    fn decimal(&self) -> Option<String> {
        let scaled = Big::new([0; 36].into_iter().chain(self.above.0.iter().copied())).divided_exactly_by(&self.below)?;
        let digits: String = scaled.0.iter().rev().map(|digit| char::from(b'0' + digit)).collect();
        let digits = format!("{digits:0>37}");
        let (whole, fraction) = digits.split_at(digits.len() - 36);
        let fraction = fraction.trim_end_matches('0');
        let sign = if self.negative && !self.above.0.is_empty() { "-" } else { "" };
        let point = if fraction.is_empty() { "" } else { "." };
        let significant = format!("{whole}{fraction}").trim_start_matches('0').len();
        (significant <= 36).then(|| format!("{sign}{whole}{point}{fraction}"))
    }
}

/// An expression that the tests write as text and work out themselves.
#[derive(Debug, Clone)]
enum Tree {
    /// A decimal: its text, and its digits over a power of ten.
    Number(String, u32, usize),
    Negate(Box<Tree>),
    Binary(&'static str, Box<Tree>, Box<Tree>),
}

impl Tree {
    /// The text with the fewest parentheses the grammar needs. `rank` is that of the rule the text
    /// stands in: 0 for a sum, 1 for a product, 2 for a signed value and 3 for an atom.
    fn text(&self, rank: usize, blank: &str) -> String {
        let (own, text) = match self {
            Self::Number(text, ..) => (3, text.clone()),
            Self::Negate(inner) => {
                let inner_rank = if matches!(**inner, Self::Negate(_)) { 2 } else { 3 };
                (2, format!("-{blank}{}", inner.text(inner_rank, blank)))
            }
            Self::Binary(operator, left, right) => {
                let (own, left_rank, right_rank) = match *operator {
                    "+" | "-" => (0, 0, 1),
                    "*" | "/" => (1, 1, 2),
                    _ => (2, 3, if matches!(**right, Self::Negate(_)) { 2 } else { 3 }),
                };
                (own, format!("{}{blank}{operator}{blank}{}", left.text(left_rank, blank), right.text(right_rank, blank)))
            }
        };
        if own < rank { format!("({text})") } else { text }
    }

    /// The value, or nothing where the crate documentation says that there is none.
    fn value(&self) -> Option<Fraction> {
        match self {
            Self::Number(_, digits, places) => {
                let above = Big::new(digits.to_string().bytes().rev().map(|digit| digit - b'0'));
                Some(Fraction::new(false, above, Big::new([0].repeat(*places).into_iter().chain([1])), 0))
            }
            Self::Negate(inner) => inner.value().map(|value| Fraction { negative: !value.negative, ..value }),
            Self::Binary("**", base, exponent) => {
                let (negative, exponent) = match &**exponent {
                    Self::Negate(inner) => (true, inner),
                    _ => (false, exponent),
                };
                let Self::Number(_, exponent, _) = **exponent else { return None };
                let base = base.value()?;
                let is_zero = base.above.0.is_empty();
                if (is_zero && exponent == 0) || (base.negative && !is_zero && exponent % 2 == 1) {
                    return None;
                }
                let base = if negative && exponent > 0 { base.inverse()? } else { base };
                let one = Fraction::new(false, Big(vec![1]), Big(vec![1]), base.widest);
                Some((0..exponent).fold(one, |power, _| power.times(&base)))
            }
            Self::Binary(operator, left, right) => {
                let (left, right) = (left.value()?, right.value()?);
                match *operator {
                    "+" => Some(left.plus(&right, false)),
                    "-" => Some(left.plus(&right, true)),
                    "*" => Some(left.times(&right)),
                    _ => Some(left.times(&right.inverse()?)),
                }
            }
        }
    }
}

fn trees() -> impl Strategy<Value = Tree> {
    let scale = prop::sample::select(vec![("", 0), ("k", -3), ("m", 3), ("U", 6), ("e1", -1), ("e-2", 2)]);
    let number = (0_u32..1000, 0_usize..3, scale).prop_map(|(digits, places, (suffix, shift))| {
        let text = format!("{digits:0>width$}", width = places + 1);
        let (whole, fraction) = text.split_at(text.len() - places);
        let point = if places == 0 { "" } else { "." };
        // The value is digits / 10^(places + shift), and a negative power goes into the digits.
        let power = i32::try_from(places).unwrap() + shift;
        let raised = digits * 10_u32.pow(u32::try_from(-power).unwrap_or(0));
        Tree::Number(format!("{whole}{point}{fraction}{suffix}"), raised, usize::try_from(power).unwrap_or(0))
    });
    let exponent = (any::<bool>(), 0_u32..5).prop_map(|(negative, exponent)| {
        let number = Tree::Number(exponent.to_string(), exponent, 0);
        if negative { Tree::Negate(number.into()) } else { number }
    });
    number.prop_recursive(4, 24, 2, move |inner| {
        let operator = prop::sample::select(vec!["+", "-", "*", "/"]);
        prop_oneof![
            6 => (operator, inner.clone(), inner.clone()).prop_map(|(operator, a, b)| Tree::Binary(operator, a.into(), b.into())),
            1 => (inner.clone(), exponent.clone()).prop_map(|(base, exponent)| Tree::Binary("**", base.into(), exponent.into())),
            1 => inner.prop_map(|inner| Tree::Negate(inner.into())),
        ]
    })
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(2000))]

    /// Every result is the exact one, and every refusal has its reason in the numbers.
    #[test]
    fn results_match_arithmetic_on_unbounded_fractions(tree in trees(), blank in prop::sample::select(vec!["", " ", "\t "])) {
        let text = format!("{{{}}}", tree.text(0, blank));
        let expected = tree.value();
        match evaluate(&text) {
            Ok(found) => prop_assert_eq!(Some(found), expected.and_then(|value| value.decimal()), "{}", text),
            Err(Refusal::Unsupported { reason, .. }) if reason.contains("2^127") => {
                // 10^38 is below 2^127, and the steps never use larger numbers than unreduced fractions do.
                prop_assert!(expected.is_none_or(|value| value.widest > 38), "{} gave {}", text, reason);
            }
            Err(refusal) => {
                let found = expected.and_then(|value| value.decimal());
                prop_assert!(found.is_none(), "{} is {:?}, but gave {}", text, found, refusal);
            }
        }
    }

    /// Any text at all comes to a number, keeps its spelling or is refused.
    #[test]
    fn any_text_is_evaluated_or_refused(text in "[0-9a-z+*/(){}' .^-]{0,24}|\\PC{0,12}") {
        if let Ok(value) = evaluate(&text) {
            prop_assert!(crate::number::split(&value).is_ok(), "{text:?} gave {value:?}");
        }
    }
}

/// Through the text of a netlist, where each card limits what an expression can hold.
#[test]
fn param_cards_define_parameters_for_each_other() -> Result<()> {
    let text = "t\n.param wp={2*wn} wn=1.5u\n.PARAM l = 'lmin*1.5'\n+ lmin=0.1u\n";
    let resolved = resolve_parameters(&parse(text, Dialect::Ngspice)?)?;
    let expected = [("wp", "0.000003"), ("wn", "1.5u"), ("l", "0.00000015"), ("lmin", "0.1u")];
    assert_eq!(resolved.parameters, expected.map(|(name, value)| (name.to_owned(), value.to_owned())));
    Ok(())
}
