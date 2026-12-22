use proptest::prelude::*;

use super::*;

fn scale(multiplier: &str, unit: Unit) -> Scale {
    Scale { multiplier: multiplier.into(), unit }
}

#[test]
fn units_are_applied_exactly() -> Result<()> {
    for (multiplier, unit, text, value) in [
        ("1", Unit::Picofarad, "1.23434e-05", "0.0123434"),
        ("1", Unit::Femtofarad, "0.10", "0.1"),
        ("1.5", Unit::Picofarad, "0.0002", "0.3"),
        ("10", Unit::Kiloohm, ".5", "5000"),
        ("1", Unit::Ohm, "+007.", "7"),
        ("0.001", Unit::Nanosecond, "1E3", "1000"),
        ("1", Unit::Ohm, "-0.0", "0"),
        ("1", Unit::Ohm, "-2.50", "-2.5"),
        ("1", Unit::Ohm, "123456789012345678901234567890123456", "123456789012345678901234567890123456"),
        ("1", Unit::Ohm, "0.000000000000000001", "0.000000000000000001"),
        ("1", Unit::Picofarad, "1e-21", "0.000000000000000001"),
    ] {
        assert_eq!(scale(multiplier, unit).apply(text)?, value, "{text}");
    }
    Ok(())
}

/// A capacitance that a double holds as 0.30000000000000004 stays 0.3.
#[test]
fn values_are_not_floating_point() -> Result<()> {
    assert_eq!(scale("0.1", Unit::Femtofarad).apply("3")?, "0.3");
    assert_eq!(sum(["0.1", "0.2"].into_iter(), "sum")?, "0.3");
    Ok(())
}

#[test]
fn what_is_not_a_number_is_invalid_and_what_does_not_fit_is_unsupported() {
    for text in ["", ".", "-", "+-1", "1e", "1e+", "e5", "1.2.3", "1,5", "0x10", "nan", "inf", "1 ", "1_0", "１", "1f", "*5", "1e5.0", "--1"] {
        assert!(matches!(Decimal::parse(text), Err(Refusal::Invalid { .. })), "{text:?}");
    }
    let ohm = scale("1", Unit::Ohm);
    let long = "9".repeat(1_000_000);
    for text in ["1e-19", "1e36", "1e999999999", "1e-999999999", "1e99999999999999999999", "1234567890123456789012345678901234567", &long] {
        assert!(matches!(ohm.apply(text), Err(Refusal::Unsupported { .. })), "{}", &text[..text.len().min(50)]);
    }
    assert_eq!(ohm.apply(&format!("1.{}", "0".repeat(1_000_000))).as_deref(), Ok("1"));
    assert_eq!(ohm.apply("0e-2147483648").as_deref(), Ok("0"));
}

/// Only the digits that say something count, wherever the zeros at the end stand.
#[test]
fn a_round_number_can_be_longer_than_its_digits() -> Result<()> {
    let small = scale("0.000000000000000001", Unit::Ohm);
    let text = small.remove("5000000000000000000000")?;
    assert_eq!(text, format!("5{}", "0".repeat(39)));
    assert_eq!(small.apply(&text)?, "5000000000000000000000");
    assert_eq!(scale("1", Unit::Ohm).apply(&format!("-12{}e-50", "0".repeat(50)))?, "-12");
    Ok(())
}

#[test]
fn unit_multipliers_are_positive_canonical_decimals() {
    for multiplier in ["0", "-1", "1.0", "01", "", "x", "1e3"] {
        assert!(matches!(scale(multiplier, Unit::Ohm).check(), Err(Refusal::Invalid { .. })), "{multiplier:?}");
    }
}

#[test]
fn a_value_without_a_finite_decimal_in_the_unit_is_refused() -> Result<()> {
    let thirds = scale("3", Unit::Femtofarad);
    assert_eq!(thirds.remove("1.5")?, "0.5");
    assert!(matches!(thirds.remove("1"), Err(Refusal::Unsupported { .. })));
    assert!(matches!(thirds.remove("1.50"), Err(Refusal::Invalid { .. })));
    // More places than a canonical decimal has, which a file can hold.
    assert_eq!(scale("1", Unit::Picofarad).remove("0.000000000000000001")?, "0.000000000000000000001");
    Ok(())
}

#[test]
fn sums_are_exact_or_refused() -> Result<()> {
    assert_eq!(sum(std::iter::empty(), "sum")?, "0");
    assert_eq!(sum(["1", "-1.5", "0.000000000000000001"].into_iter(), "sum")?, "-0.499999999999999999");
    let most = "170000000000000000000";
    assert_eq!(sum([most].into_iter(), "sum")?, most);
    assert_eq!(sum([most, most].into_iter(), "sum"), Err(Refusal::overflow("sum")));
    assert_eq!(sum(["100000000000000000000000000000000000"].into_iter(), "sum"), Err(Refusal::overflow("sum")));
    assert!(matches!(sum(["1.0"].into_iter(), "sum"), Err(Refusal::Invalid { what: "sum", .. })));
    Ok(())
}

/// `number` / 10^`places` in digits, made without [`Decimal`].
fn fixed(number: i64, places: usize) -> String {
    let digits = format!("{:0>width$}", number.unsigned_abs(), width = places + 1);
    let (whole, fraction) = digits.split_at(digits.len() - places);
    let sign = if number < 0 { "-" } else { "" };
    format!("{sign}{whole}.{fraction}")
}

/// The canonical form of text from [`fixed`].
fn trimmed(text: &str) -> String {
    text.trim_end_matches('0').trim_end_matches('.').to_owned()
}

proptest! {
    /// Multiplying by the unit is the same as moving the point and multiplying integers.
    #[test]
    fn scaling_agrees_with_integers(number in any::<i32>(), places in 0_usize..12, multiplier in 1_i64..5000, shift in 0_usize..4) {
        let unit = scale(&trimmed(&fixed(multiplier, shift)), Unit::Picofarad);
        let expected = trimmed(&fixed(i64::from(number) * multiplier * 1000, places + shift));
        let expected = if number == 0 { "0" } else { &expected };
        prop_assert_eq!(unit.apply(&fixed(number.into(), places))?, expected);
        prop_assert_eq!(unit.apply(&format!("{number}e-{places}"))?, expected);
    }

    #[test]
    fn a_written_number_reads_back(
        digits in any::<u128>(), places in 0_usize..=18, negative: bool, multiplier in 1_i64..1000, shift in 0_usize..=18, pico: bool
    ) {
        let digits = digits % 10_u128.pow(36);
        let value = Decimal::new(negative, digits, -(places as i64)).stored();
        prop_assume!(value.is_some());
        let value = value.unwrap_or_default();
        let unit = scale(&trimmed(&fixed(multiplier, shift)), if pico { Unit::Picofarad } else { Unit::Femtofarad });
        match unit.remove(&value) {
            Ok(text) => prop_assert_eq!(unit.apply(&text)?, value),
            Err(refusal) => prop_assert!(multiplier > 1 && matches!(refusal, Refusal::Unsupported { .. }), "{refusal}"),
        }
    }

    #[test]
    fn sums_agree_with_integers(numbers in prop::collection::vec(any::<i32>(), 0..20), places in 0_usize..10) {
        let values: Vec<_> = numbers.iter().map(|&number| unscaled(&fixed(number.into(), places))).collect::<Result<_>>()?;
        let expected = unscaled(&fixed(numbers.into_iter().map(i64::from).sum(), places))?;
        prop_assert_eq!(sum(values.iter().map(String::as_str), "sum")?, expected);
    }
}
