use std::cmp::Ordering;

use proptest::prelude::*;

use super::*;

fn read(text: &str) -> Number {
    Number::read(&parse_spice_number(text).unwrap()).unwrap()
}

#[test]
fn every_spice_number_is_a_number_and_reads_back() {
    let nines = "9".repeat(36);
    for text in ["0", "1", "-1", "1.5", "1.2345f", "1e-36", "-1e-36", "1e35", &nines, &format!("-0.{nines}"), "123456789012345678.876543210987654321"]
    {
        let decimal = parse_spice_number(text).unwrap();
        assert_eq!(read(text).decimal(), Some(decimal), "{text}");
    }
    assert_eq!(read("-0"), Number::ZERO);
    assert_eq!(read("1meg"), read("1000k"));
    assert_eq!((read("1"), read("1e35").is_whole(), read("1e-36").is_whole()), (Number::ONE, true, false));
    for text in ["", "x", "1e5", "+1", "1.é", &"1".repeat(37), &format!("0.{}1", "0".repeat(36))] {
        assert!(Number::read(text).is_none_or(|number| number == Number::ZERO && text.is_empty()), "{text:?}");
    }
}

#[test]
fn numbers_are_in_order() {
    let nines = "9".repeat(36);
    let minus = format!("-{nines}");
    let sorted = [&minus, "-1e35", "-1.5", "-1", "-1e-36", "0", "1e-36", "2e-36", "1e-18", "1f", "1", "1e18", "1e35", &nines].map(read);
    for (at, a) in sorted.iter().enumerate() {
        for (other, b) in sorted.iter().enumerate() {
            assert_eq!(a.cmp(b), at.cmp(&other), "{a:?} and {b:?}");
        }
        assert_eq!(a.is_positive(), at > 5);
    }
}

/// At the limits by hand. The largest numbers have no room to spare, and the smallest difference still counts.
#[test]
fn a_tolerance_is_exact_for_any_two_numbers() {
    let nines = "9".repeat(36);
    let minus = format!("-{nines}");
    for (layout, schematic, ppm, within) in [
        ("1.2345f", "1.2345f", 0, true),
        ("1.2345f", "1.23451f", 0, false),
        ("1.2345f", "1.23451f", 8, false),
        ("1.2345f", "1.23451f", 9, true),
        // 1 ppm of 2e-36 is less than any difference that numbers can have.
        ("1e-36", "2e-36", 499_999, false),
        ("1e-36", "2e-36", 500_000, true),
        ("1e-36", "2e-36", 1, false),
        ("1e-36", "0", 999_999, false),
        ("0", "0", 0, true),
        ("0", "1e-36", 999_999, false),
        ("1e-36", "1e35", 999_999, false),
        ("1e35", "1e-36", 999_999, false),
        ("-1e-36", "1e-36", 999_999, false),
        (&nines, &minus, 999_999, false),
        (&minus, &nines, 999_999, false),
        (&nines, &nines, 0, true),
        ("99999900000000000000000000000000000", "1e35", 1, true),
        ("99999899999999999999999999999999999", "1e35", 1, false),
        ("100000100000000000000000000000000000", "1e35", 1, true),
        ("100000100000000000000000000000000001", "1e35", 1, false),
        ("1050", "1k", 50_000, true),
        ("1050.00000000000000000000000000000001", "1k", 50_000, false),
        ("949.999999999999999999999999999999999", "1k", 50_000, false),
        ("-1050", "-1k", 50_000, true),
    ] {
        assert_eq!(read(layout).is_within(read(schematic), ppm), within, "{layout} and {schematic} within {ppm} ppm");
    }
}

#[test]
fn sums_are_exact_or_none() {
    let sum = |terms: &[(&str, &str)]| {
        let mut sum = Sum::default();
        terms.iter().for_each(|(value, copies)| sum.add(read(value), read(copies)));
        sum.decimal()
    };
    let nines = "9".repeat(36);
    assert_eq!(sum(&[]).as_deref(), Some("0"));
    assert_eq!(sum(&[("1.2345f", "1"), ("1.2345f", "3")]).as_deref(), Some("0.000000000000004938"));
    assert_eq!(sum(&[("1e-36", "1e35")]).as_deref(), Some("0.1"));
    assert_eq!(sum(&[("0.5", "1"), ("-0.75", "1")]).as_deref(), Some("-0.25"));
    assert_eq!(sum(&[(&nines, "1"), ("1", "1")]), None);
    assert_eq!(sum(&[("1e35", "1"), ("0.5", "1")]), None);
    // Only the whole sum counts, whatever comes on the way there.
    assert_eq!(sum(&[("1e35", "1"), ("0.5", "2")]).as_deref(), Some("100000000000000000000000000000000001"));
    assert_eq!(sum(&[(&nines, &nines), ("2", "1"), (&format!("-{nines}"), &nines)]).as_deref(), Some("2"));
    // 10^35 copies of a number with 36 digits, a thousand times.
    let mut large = Sum::default();
    (0..1000).for_each(|_| large.add(read(&nines), read("1e35")));
    (0..1000).for_each(|_| large.add(read(&format!("-{nines}")), read("1e35")));
    assert_eq!(large.decimal().as_deref(), Some("0"));
}

#[test]
fn a_quotient_is_exact_or_none() {
    let divided = |value: &str, divisor: u64| read(value).divided_by(divisor).and_then(Number::decimal);
    assert_eq!(divided("1.48u", 2).as_deref(), Some("0.00000074"));
    assert_eq!(divided("-3", 8).as_deref(), Some("-0.375"));
    assert_eq!(divided("0", 7).as_deref(), Some("0"));
    assert_eq!(divided("1e35", 1).as_deref(), Some("100000000000000000000000000000000000"));
    assert_eq!(divided("36893488147419103230", u64::MAX).as_deref(), Some("2"));
    assert_eq!(divided("1e-36", 1).as_deref(), Some("0.000000000000000000000000000000000001"));
    for (value, divisor) in [("1u", 3), ("1e-36", 2), ("1", u64::MAX), ("1", 0), ("0", 0)] {
        assert_eq!(divided(value, divisor), None, "{value} by {divisor}");
    }
    let whole = |value: &str| read(value).whole();
    assert_eq!((whole("2"), whole("0"), whole("999999999999999999")), (Some(2), Some(0), Some(999_999_999_999_999_999)));
    for value in ["1e18", "-1", "1.5", "1e-36"] {
        assert_eq!(whole(value), None, "{value}");
    }
    assert_eq!(Number::from_whole(u64::MAX).decimal(), Some(u64::MAX.to_string()));
}

/// The oracle: decimal digits, the lowest first, and school arithmetic with them.
type Digits = Vec<u32>;

/// `value` times 10^`power`, as a multiple of 10^-36.
fn digits(value: u64, power: usize) -> Digits {
    let digits = std::iter::repeat_n(0, power).chain(value.to_string().bytes().rev().map(|digit| u32::from(digit - b'0')).collect::<Vec<_>>());
    let mut digits: Digits = digits.collect();
    digits.resize(130, 0);
    digits
}

fn carried(mut digits: Vec<i64>) -> Digits {
    let mut carry = 0;
    for digit in &mut digits {
        let value = *digit + carry;
        (*digit, carry) = (value.rem_euclid(10), value.div_euclid(10));
    }
    assert_eq!(carry, 0);
    digits.into_iter().map(|digit| digit as u32).collect()
}

fn compared(a: &Digits, b: &Digits) -> Ordering {
    a.iter().rev().cmp(b.iter().rev())
}

fn scaled(a: &Digits, factor: i64) -> Digits {
    carried(a.iter().map(|&digit| i64::from(digit) * factor).collect())
}

/// `a` plus or minus `b`, which gives nothing negative.
fn combined(a: &Digits, b: &Digits, sign: i64) -> Digits {
    carried(a.iter().zip(b).map(|(&a, &b)| i64::from(a) + sign * i64::from(b)).collect())
}

/// A sign, up to 16 digits, and how many of the 72 places of a number are below them.
type Parts = (bool, u64, usize);

fn parts() -> impl Strategy<Value = Parts> {
    // Small numbers are close to each other often enough to be near the limit of a tolerance.
    let value = prop_oneof![0_u64..30, 9_990_000..10_010_000_u64, 0..10_u64.pow(16)];
    (any::<bool>(), value, prop_oneof![Just(0_usize), Just(20), 0_usize..57])
}

fn text((negative, value, power): Parts) -> String {
    format!("{}{value}e{}", if negative { "-" } else { "" }, power as i32 - 36)
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(4000))]

    #[test]
    fn comparisons_agree_with_school_arithmetic(a in parts(), b in parts(), ppm in prop_oneof![0_u32..10, 0..1_000_000_u32]) {
        let (left, right) = (read(&text(a)), read(&text(b)));
        let (x, y) = (digits(a.1, a.2), digits(b.1, b.2));
        let is_same_side = a.0 == b.0 || a.1 == 0 || b.1 == 0;
        let distance = match (is_same_side, compared(&x, &y)) {
            (false, _) => combined(&x, &y, 1),
            (true, Ordering::Less) => combined(&y, &x, -1),
            (true, _) => combined(&x, &y, -1),
        };
        let within = compared(&scaled(&distance, 1_000_000), &scaled(&y, i64::from(ppm))) != Ordering::Greater;
        prop_assert_eq!(left.is_within(right, ppm), within);
        prop_assert_eq!(left == right, distance.iter().all(|digit| *digit == 0));
        let order = match (a.0 && a.1 > 0, b.0 && b.1 > 0) {
            (false, false) => compared(&x, &y),
            (true, true) => compared(&y, &x),
            (true, false) => Ordering::Less,
            (false, true) => Ordering::Greater,
        };
        prop_assert_eq!(left.cmp(&right), order);
    }

    /// Long division of the digits gives the same quotient, or a rest where there is none.
    #[test]
    fn quotients_agree_with_school_arithmetic(a in parts(), divisor in prop_oneof![1_u64..50, 1..1_000_000_000_000_u64]) {
        let mut rest = 0_u128;
        let mut quotient = digits(a.1, a.2);
        for digit in quotient.iter_mut().rev() {
            let part = rest * 10 + u128::from(*digit);
            (*digit, rest) = ((part / u128::from(divisor)) as u32, part % u128::from(divisor));
        }
        match read(&text(a)).divided_by(divisor) {
            None => prop_assert!(rest != 0),
            Some(found) => {
                let mut sum = Sum::default();
                sum.add(found, Number::from_whole(divisor));
                prop_assert_eq!((rest, sum.decimal()), (0, read(&text(a)).decimal()));
                let shown: String = quotient.iter().rev().map(u32::to_string).collect();
                let (whole, fraction) = shown.split_at(shown.len() - 36);
                let expected = parse_spice_number(&format!("{}{whole}.{fraction}", if a.0 { "-" } else { "" })).ok();
                prop_assert_eq!(found.decimal(), expected);
            }
        }
    }

    /// A sum in any order is the sum of the digits, or there is none if those need more than 36 digits.
    #[test]
    fn sums_agree_with_school_arithmetic(terms in prop::collection::vec((parts(), 1_u32..1000), 1..6), rotation in any::<prop::sample::Index>()) {
        let mut totals = [digits(0, 0), digits(0, 0)];
        for ((negative, value, power), copies) in &terms {
            let total = &mut totals[usize::from(*negative)];
            *total = combined(total, &scaled(&digits(*value, *power), i64::from(*copies)), 1);
        }
        let is_negative = compared(&totals[0], &totals[1]) == Ordering::Less;
        let difference = if is_negative { combined(&totals[1], &totals[0], -1) } else { combined(&totals[0], &totals[1], -1) };
        let shown: String = difference.iter().rev().map(u32::to_string).collect();
        let (whole, fraction) = shown.split_at(shown.len() - 36);
        let expected = parse_spice_number(&format!("{}{whole}.{fraction}", if is_negative { "-" } else { "" })).ok();

        let sum = |terms: &[(Parts, u32)]| {
            let mut sum = Sum::default();
            terms.iter().for_each(|(parts, copies)| sum.add(read(&text(*parts)), read(&copies.to_string())));
            sum.decimal()
        };
        prop_assert_eq!(sum(&terms), expected.clone());
        let mut rotated = terms.clone();
        rotated.rotate_left(rotation.index(terms.len()));
        prop_assert_eq!(sum(&rotated), expected);
    }
}
