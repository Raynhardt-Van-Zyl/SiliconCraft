use proptest::prelude::*;
use siliconcraft_units::quantity::decimal;

use super::*;

#[track_caller]
fn reads(text: &str, expected: &str) {
    assert_eq!(parse_spice_number(text).as_deref(), Ok(expected), "{text}");
}

#[track_caller]
fn malformed(text: &str) {
    let result = parse_spice_number(text);
    assert!(matches!(result, Err(Refusal::Invalid { .. })), "{text:?} gave {result:?}");
}

#[track_caller]
fn unsupported(text: &str) {
    let result = parse_spice_number(text);
    assert!(matches!(result, Err(Refusal::Unsupported { .. })), "{text:?} gave {result:?}");
}

#[test]
fn scale_factors_ignore_case_and_m_is_milli() {
    for (suffix, expected) in [
        ("t", "1500000000000"),
        ("g", "1500000000"),
        ("meg", "1500000"),
        ("k", "1500"),
        ("", "1.5"),
        ("m", "0.0015"),
        ("mil", "0.0000381"),
        ("u", "0.0000015"),
        ("n", "0.0000000015"),
        ("p", "0.0000000000015"),
        ("f", "0.0000000000000015"),
    ] {
        reads(&format!("1.5{suffix}"), expected);
        reads(&format!("1.5{}", suffix.to_uppercase()), expected);
        reads(&format!("-1.5{suffix}"), &format!("-{expected}"));
    }
    reads("10Meg", "10000000");
    reads("10mEg", "10000000");
}

#[test]
fn equal_values_have_one_spelling() {
    for text in ["1000", "1000.0", "01000", "+1000", "1e3", "1.0E+3", "1k", "0.001meg", "1000000m", "10000e-1", "1000."] {
        reads(text, "1000");
    }
    for text in ["0", "-0", "0.00", "+.0", "0k", "-0mil", "0e5"] {
        reads(text, "0");
    }
    reads(".5", "0.5");
    reads("2mil", "0.0000508");
    reads("1000mil", "0.0254");
    // Layout extractors write areas and perimeters like this.
    reads("1.365e+11p", "0.1365");
    reads("6.5e5u", "0.65");
    reads("1e-3k", "1");
    reads("1e3mil", "0.0254");
    reads("1e3fF", "0.000000000001");
}

#[test]
fn unit_names_are_ignored_and_other_letters_are_refused() {
    for (text, expected) in [
        ("1.5uF", "0.0000015"),
        ("10kohm", "10000"),
        ("10V", "10"),
        ("10Volts", "10"),
        ("60Hz", "60"),
        ("1megohm", "1000000"),
        ("3mA", "0.003"),
        ("5sec", "5"),
        ("1mils", "0.0000254"),
        // SPICE reads these by its suffix rules, whatever the unit was meant to be.
        ("1MHz", "0.001"),
        ("1F", "0.000000000000001"),
        ("2mm", "0.002"),
        ("1e3Hz", "1000"),
    ] {
        reads(text, expected);
    }
    for text in ["1Farad", "10kk", "10x", "10kfoo", "1meter", "1.5u F", "2k2", "10%", "10µ", "10uΩ"] {
        malformed(text);
    }
}

#[test]
fn text_with_two_readings_is_refused() {
    for text in ["10A", "10amps", "1e3a", "1e-12F", "1e0f", "1e-6m", "1E-6M"] {
        unsupported(text);
    }
}

#[test]
fn text_that_is_not_a_number_is_refused() {
    for text in
        ["", " ", " 1", "1 ", "-", "+", ".", "-.", "k", "e3", "1e", "1e+", "1ek", "--1", "+-1", "1.2.3", "1,000", "0x10", "nan", "inf", "{1}", "１"]
    {
        malformed(text);
    }
}

#[test]
fn a_short_text_cannot_give_a_long_or_rounded_result() {
    reads("1e35", &format!("1{}", "0".repeat(35)));
    reads("1e-18", "0.000000000000000001");
    reads("1e-19", "0.0000000000000000001");
    reads("1.6e-19", "0.00000000000000000016");
    reads("1e-36", &format!("0.{}1", "0".repeat(35)));
    reads(&format!("0.{}f", "9".repeat(21)), &format!("0.{}{}", "0".repeat(15), "9".repeat(21)));
    // Zeros in front do not count, so all 36 digits can stand after the point.
    reads(&format!("-.{}", "9".repeat(36)), &format!("-0.{}", "9".repeat(36)));
    // Neither do zeros at the end, however many there are.
    reads(&format!("1.{}", "0".repeat(100_000)), "1");
    reads(&format!("1{}e-99999", "0".repeat(100_000)), "10");
    reads(&format!("{}mil", "9".repeat(33)), "25399999999999999999999999999.9999746");
    for text in [
        "1e36",
        "1e-37",
        "1.1e-36",
        "0.0000000000000000000001f",
        "1e999999999",
        "1e-999999999",
        "1e99999999999999999999",
        "0e99999999999999999999",
        "1e2147483647",
        "1e2147483647t",
        "1e-2147483648u",
        "1e2147483647mil",
    ] {
        unsupported(text);
    }
    unsupported(&"9".repeat(37));
    unsupported(&"9".repeat(100_000));
    unsupported(&format!("{}mil", "9".repeat(100_000)));
    unsupported(&format!("0.{}1", "0".repeat(100_000)));
}

proptest! {
    /// The result times its own power of ten equals the input times its own, in integers.
    #[test]
    fn results_match_integer_arithmetic(
        negative: bool,
        whole in 0_u32..1_000_000,
        fraction in "[0-9]{0,6}",
        (suffix, multiplier, power) in prop::sample::select(vec![
            ("", 1_i128, 0_i32), ("T", 1, 12), ("g", 1, 9), ("Meg", 1, 6), ("K", 1, 3), ("m", 1, -3), ("Mil", 254, -7), ("u", 1, -6),
            ("N", 1, -9), ("p", 1, -12), ("f", 1, -15), ("e-31", 1, -31), ("e-19p", 1, -31), ("e7", 1, 7), ("E-9", 1, -9), ("e+0", 1, 0),
            ("e5P", 1, -7), ("e-2k", 1, 1), ("e+3MIL", 254, -4),
        ]),
        unit in prop::sample::select(vec!["", "Ohm", "V", "hz"]),
    ) {
        let text = format!("{}{whole}.{fraction}{suffix}{unit}", if negative { "-" } else { "" });
        let scaled = format!("{whole}{fraction}").parse::<i128>()? * multiplier * if negative { -1 } else { 1 };
        // The input is `scaled` / 10^`places`.
        let places = i32::try_from(fraction.len())? - power;
        let too_fine = places > 36 && scaled % 10_i128.pow(u32::try_from(places - 36)?) != 0;
        match parse_spice_number(&text) {
            Ok(value) => {
                prop_assert!(!too_fine, "{text} was rounded to {value}");
                prop_assert_eq!(&parse_spice_number(&value)?, &value);
                // Within its limits, siliconcraft-units has the last word on what is canonical.
                let few_places = value.split_once('.').is_none_or(|(_, fraction)| fraction.len() <= 18);
                prop_assert_eq!(decimal(&value), few_places, "{} gave {}", text, value);
                let digits = value.replace('.', "").parse::<i128>()?;
                let value_places = i32::try_from(value.split_once('.').map_or(0, |(_, fraction)| fraction.len()))?;
                let common = places.max(value_places);
                let widen = |number: i128, places: i32| Ok::<_, TestCaseError>(number * 10_i128.pow(u32::try_from(common - places)?));
                prop_assert_eq!(widen(digits, value_places)?, widen(scaled, places)?, "{} gave {}", text, value);
            }
            Err(refusal) => prop_assert!(too_fine, "{text}: {refusal}"),
        }
    }
}
