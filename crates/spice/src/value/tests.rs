use proptest::prelude::*;

use super::*;
use crate::testing::refused;

#[test]
fn reads_what_layout_extractors_write() -> Result<()> {
    for (text, value) in [
        ("4.7k", 4700.0f64),
        ("1M", 0.001),
        ("1F", 1e-15),
        ("1mil", 25.4e-6),
        ("1.23456f", 1.23456e-15),
        ("1e-19", 1e-19),
        ("-2.5e-20", -2.5e-20),
        ("1.3e-9p", 1.3e-21),
        ("1.2345678e-30", 1.2345678e-30),
        ("1.2345678901234mil", 3.135_802_440_913_436e-5),
        ("0.123456789012345678901ohm", 0.123_456_789_012_345_68),
    ] {
        assert_eq!(read_number(text)?.to_bits(), value.to_bits(), "{text}");
    }
    Ok(())
}

#[test]
fn text_with_two_readings_or_no_number_stays_refused() {
    refused(read_number("10A"), "Unsupported", &["ambiguous"]);
    refused(read_number("1e-12F"), "Unsupported", &["ambiguous"]);
    refused(read_number("1e-99999999999999999999"), "Unsupported", &["out of range"]);
    // MIL is not a power of ten, so nothing rounds it here.
    refused(read_number("1.2345678901234567890123456789012345mil"), "Unsupported", &["out of range"]);
    for text in ["{r}", "nan", "inf", "", "1.5.0", "1e", "1ohm2"] {
        refused(read_number(text), "Invalid", &["not a SPICE number"]);
    }
}

#[test]
fn powers_of_ten_are_read_from_canonical_decimals_only() {
    assert_eq!(["1", "10", "1000000", "0.1", "0.000000000000001"].map(power_of_ten), [Some(0), Some(1), Some(6), Some(-1), Some(-15)]);
    assert_eq!(["0", "2", "11", "0.0254", "0.11", "0.0000254", ""].map(power_of_ten), [None; 7]);
}

#[test]
fn the_range_ends_at_the_stated_magnitudes() {
    for value in [0.0, -0.0, 1e-30, -1e-30, 1e30, -1e30] {
        assert_eq!(check_range("test", "x", value), Ok(()));
    }
    for value in [1e-31, -1e31, f64::MIN_POSITIVE, f64::MAX, f64::INFINITY, f64::NEG_INFINITY, f64::NAN] {
        refused(check_range("test", "x", value), "Invalid", &["x is"]);
    }
    refused(check_positive("test", "x", 0.0), "Invalid", &["above 0"]);
    refused(check_positive("test", "x", -1.0), "Invalid", &["above 0"]);
}

proptest! {
    /// The two ways to read a number agree wherever both can.
    #[test]
    fn both_routes_give_the_same_number(
        sign in "[+-]?", whole in "[0-9]{1,8}", fraction in "(\\.[0-9]{0,8})?", exponent in "([eE][+-]?[0-9]{1,2})?",
        scale in "(t|G|meg|K|m|u|N|p|f)?", unit in "(ohm|farad|V)?",
    ) {
        let text = format!("{sign}{whole}{fraction}{exponent}{scale}{unit}");
        if parse_spice_number(&text).is_ok() {
            let value = read_number(&text).expect("the parser accepts it");
            // The sign of a zero is not kept by a canonical decimal.
            prop_assert_eq!(scaled(&text).map(|value| value + 0.0), Some(value + 0.0), "{}", text);
        }
    }
}
