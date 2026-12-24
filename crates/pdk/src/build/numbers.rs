//! Sizes that a PDK writes as decimal text in micrometres, read without rounding.

use siliconcraft_geometry::Coord;

use super::WHAT;
use crate::{Refusal, Result};

/// A size in micrometres as a whole number of nanometres.
pub(super) fn whole_nm(micrometres: &str) -> Result<Coord> {
    Coord::try_from(scaled(micrometres, 3, "nanometres")?).map_err(|_| Refusal::overflow(WHAT))
}

/// An area in square micrometres as a whole number of square nanometres.
pub(super) fn whole_nm2(square_micrometres: &str) -> Result<i128> {
    scaled(square_micrometres, 6, "square nanometres")
}

/// Times ten to the power of `places`. Digits with at most one point between them are a number, and nothing else is.
fn scaled(text: &str, places: usize, unit: &str) -> Result<i128> {
    let (whole, fraction) = split(text).ok_or_else(|| Refusal::invalid(WHAT, format!("{text:?} is no plain decimal number")))?;
    if fraction.len() > places {
        return Err(Refusal::invalid(WHAT, format!("{text:?} is no whole number of {unit}")));
    }
    // Only digits are left, so the length is the one thing that can be wrong.
    format!("{whole}{fraction:0<places$}").parse().map_err(|_| Refusal::overflow(WHAT))
}

/// The digits before the point without leading zeros, except the last one, and those after it without zeros at the end.
fn split(text: &str) -> Option<(&str, &str)> {
    let digits = |part: &str| !part.is_empty() && part.bytes().all(|byte| byte.is_ascii_digit());
    let (whole, fraction) = text.split_once('.').unwrap_or((text, "0"));
    if !digits(whole) || !digits(fraction) {
        return None;
    }
    let short = whole.trim_start_matches('0');
    Some((if short.is_empty() { "0" } else { short }, fraction.trim_end_matches('0')))
}

/// Whether two texts are the same number, or the same text if they are not numbers.
pub(super) fn same_value(left: &str, right: &str) -> bool {
    match (split(left), split(right)) {
        (Some(left), Some(right)) => left == right,
        _ => left == right,
    }
}

#[cfg(test)]
mod tests {
    use proptest::prelude::*;

    use super::*;

    #[test]
    fn reads_whole_sizes_exactly() {
        for (text, nm) in [("0.12", 120), ("0.005", 5), ("1", 1000), ("0", 0), ("0.00", 0), ("007.5", 7500), ("0.1200000", 120)] {
            assert_eq!(whole_nm(text), Ok(nm), "{text}");
        }
        assert_eq!(whole_nm2("0.0345"), Ok(34_500));
        assert_eq!(whole_nm2("0.000001"), Ok(1));
        assert_eq!(whole_nm("9223372036854775.807"), Ok(Coord::MAX));
    }

    #[test]
    fn refuses_what_is_no_whole_size() {
        for text in ["", "-", "-1", "+1", "1e3", "400 x 400", ".5", "5.", "1.2.3", " 1", "1,5", "No value", "0x1", "\u{0661}"] {
            assert!(matches!(whole_nm(text), Err(Refusal::Invalid { reason, .. }) if reason.contains("no plain decimal")), "{text}");
        }
        assert!(matches!(whole_nm("0.0055"), Err(Refusal::Invalid { reason, .. }) if reason.contains("no whole number of nanometres")));
        assert!(matches!(whole_nm2("0.0000001"), Err(Refusal::Invalid { reason, .. }) if reason.contains("square nanometres")));
        assert_eq!(whole_nm("9223372036854775.808"), Err(Refusal::overflow(WHAT)));
        assert_eq!(whole_nm2(&"9".repeat(60)), Err(Refusal::overflow(WHAT)));
    }

    #[test]
    fn compares_numbers_by_value_and_other_texts_as_they_are() {
        for (left, right, same) in
            [("5.00", "5", true), ("0.50", "0.5", true), ("5", "50", false), ("-", "-", true), ("-", "0", false), ("1e3", "1000", false)]
        {
            assert_eq!(same_value(left, right), same, "{left} {right}");
        }
    }

    proptest! {
        #[test]
        fn every_whole_size_reads_back(nm in 0..=Coord::MAX, zeros in 0_usize..4) {
            let text = format!("{}.{:03}{}", nm / 1000, nm % 1000, "0".repeat(zeros));
            prop_assert_eq!(whole_nm(&text), Ok(nm));
            let area = i128::from(nm);
            prop_assert_eq!(whole_nm2(&format!("{}.{:06}", area / 1_000_000, area % 1_000_000)), Ok(area));
        }
    }
}
