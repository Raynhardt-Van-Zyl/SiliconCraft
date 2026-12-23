use proptest::prelude::*;

use super::*;

#[test]
fn micrometres_become_whole_nanometres() {
    let cases = [
        ("0.19", 190),
        (".5", 500),
        ("-.005", -5),
        ("+1.", 1000),
        ("1e-3", 1),
        ("1.5E+1", 15000),
        ("0.1000000000000000000000", 100),
        ("-0", 0),
        ("-0.000", 0),
        ("0e99999999999", 0),
        ("0.0e-99999999999", 0),
        ("007", 7000),
        ("1000e-6", 1),
        ("0.00000000000000000001e20", 1000),
        ("9223372036854775.807", i64::MAX),
        ("-9223372036854775.808", i64::MIN),
        ("9223372036854775807e-3", i64::MAX),
        ("100000000000000000000000000000000000000000000e-44", 1000),
    ];
    for (word, expected) in cases {
        assert_eq!(nanometres(word), Ok(expected), "{word}");
    }
}

#[test]
fn what_is_not_a_whole_number_of_nanometres_is_refused() {
    let whole = ["0.0005", "1e-4", "0.1250000000000000001", "0.0000000000000000001", "1e-99999999999999999999", "9223372036854775.8071"];
    let large =
        ["9223372036854775.808", "-9223372036854775.809", "1e30", "1e99999999999999999999", "10000000000000000", "99999999999999999999999999"];
    let words = [
        "", ".", "-", "+", "+.", "1e", "e5", "1e+", "0x10", "nan", "inf", "1_000", "1,5", "1.2.3", "--1", "+-1", "1e1.5", "1e5e5", "0e", "\u{661}",
        "*",
    ];
    for (refused, fault) in [(&whole[..], Fault::NotWhole), (&large, Fault::TooLarge), (&words, Fault::NotANumber)] {
        for word in refused {
            assert_eq!(nanometres(word), Err(fault), "{word:?}");
            assert_eq!(is_number(word), fault != Fault::NotANumber);
        }
    }
}

#[test]
fn nanometres_are_written_without_zeros_at_the_end() {
    let cases = [
        (0, "0"),
        (190, "0.19"),
        (-5, "-0.005"),
        (1000, "1"),
        (-1500, "-1.5"),
        (10_010, "10.01"),
        (i128::from(i64::MAX), "9223372036854775.807"),
        (i128::from(i64::MIN), "-9223372036854775.808"),
    ];
    for (value, expected) in cases {
        assert_eq!(Micrometres(value).to_string(), expected);
    }
}

/// A slow second way to the same answer. Write the number out as a string of digits, move the point by the
/// exponent and three more places, and look at what is on both sides of it.
fn by_moving_the_point(negative: bool, whole: &str, fraction: &str, exponent: i32) -> Result<i64, Fault> {
    let (mut before, mut after) = (whole.to_owned(), fraction.to_owned());
    for _ in 0..(exponent + 3).max(0) {
        before.push(if after.is_empty() { '0' } else { after.remove(0) });
    }
    for _ in 0..(-exponent - 3).max(0) {
        after.insert(0, before.pop().unwrap_or('0'));
    }
    if after.contains(|digit| digit != '0') {
        return Err(Fault::NotWhole);
    }
    let digits = before.trim_start_matches('0');
    let sign = if negative { "-" } else { "" };
    if digits.is_empty() { Ok(0) } else { format!("{sign}{digits}").parse().map_err(|_| Fault::TooLarge) }
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(2048))]

    #[test]
    fn every_number_is_what_moving_the_point_gives(
        sign in prop::sample::select(vec!["", "+", "-"]),
        whole in "[0-9]{0,22}|0{0,3}[0-9]{0,2}0{0,20}",
        fraction in "[0-9]{0,22}|[0-9]{0,3}0{0,20}",
        exponent in prop::option::of(-25i32..25),
        big in any::<bool>(),
    ) {
        prop_assume!(!whole.is_empty() || !fraction.is_empty());
        let point = if fraction.is_empty() { "" } else { "." };
        let power = exponent.map(|exponent| format!("{}{exponent}", if big { "E" } else { "e" })).unwrap_or_default();
        let word = format!("{sign}{whole}{point}{fraction}{power}");
        prop_assert_eq!(nanometres(&word), by_moving_the_point(sign == "-", &whole, &fraction, exponent.unwrap_or(0)), "{}", word);
    }

    #[test]
    fn written_numbers_read_back(value in prop_oneof![any::<i64>(), -3000i64..3000]) {
        prop_assert_eq!(nanometres(&Micrometres(value.into()).to_string()), Ok(value));
    }

    #[test]
    fn any_word_is_a_number_or_not(word in "[-+0-9.eE]{0,8}|\\PC{0,6}") {
        let _ = nanometres(&word);
    }
}
