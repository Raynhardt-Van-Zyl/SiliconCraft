//! Decimal micrometres to and from whole nanometres, without rounding.

use std::fmt;

/// The most digits of an `i64`.
const MAX_DIGITS: i64 = 19;
/// An exponent beyond this size stays at it. No number is long enough to bring it back into range.
const MAX_EXPONENT: i64 = 1_000_000;

/// Why a word is not a length.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Fault {
    NotANumber,
    NotWhole,
    TooLarge,
}

impl fmt::Display for Fault {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::NotANumber => "is not a number",
            Self::NotWhole => "is not a whole number of nanometres",
            Self::TooLarge => "is too large for a coordinate in nanometres",
        })
    }
}

/// A decimal number of micrometres in nanometres.
///
/// The number is an optional sign, digits with an optional point, and an optional exponent. It is read digit
/// by digit, so it can have any number of digits and is never rounded.
pub(super) fn nanometres(word: &str) -> Result<i64, Fault> {
    let (negative, word) = signed(word);
    let (mantissa, exponent) = match word.split_once(['e', 'E']) {
        Some((mantissa, exponent)) => (mantissa, exponent_of(exponent)?),
        None => (word, 0),
    };
    let (whole, fraction) = mantissa.split_once('.').unwrap_or((mantissa, ""));
    if whole.is_empty() && fraction.is_empty() {
        return Err(Fault::NotANumber);
    }
    // The significant digits, from the first that is not a zero to the last that is not one.
    let (mut value, mut count, mut zeros) = (0i128, 0i64, 0i64);
    for digit in whole.bytes().chain(fraction.bytes()) {
        match digit {
            b'0' if count == 0 => {}
            b'0' => zeros += 1,
            b'1'..=b'9' => {
                count += zeros + 1;
                if count <= MAX_DIGITS {
                    value = value * power_of_ten(zeros + 1) + i128::from(digit - b'0');
                }
                zeros = 0;
            }
            _ => return Err(Fault::NotANumber),
        }
    }
    if count == 0 {
        return Ok(0);
    }
    let fraction = i64::try_from(fraction.len()).map_err(|_| Fault::NotWhole)?;
    let power = 3 - fraction + exponent + zeros;
    if power < 0 {
        return Err(Fault::NotWhole);
    }
    if count + power > MAX_DIGITS {
        return Err(Fault::TooLarge);
    }
    let value = value * power_of_ten(power);
    i64::try_from(if negative { -value } else { value }).map_err(|_| Fault::TooLarge)
}

/// Whether a word is a number at all, for values that are counted and not kept.
pub(super) fn is_number(word: &str) -> bool {
    nanometres(word) != Err(Fault::NotANumber)
}

/// Whether the number is negative, and the word without its sign.
fn signed(word: &str) -> (bool, &str) {
    match word.strip_prefix('-') {
        Some(rest) => (true, rest),
        None => (false, word.strip_prefix('+').unwrap_or(word)),
    }
}

fn exponent_of(word: &str) -> Result<i64, Fault> {
    let (negative, digits) = signed(word);
    if digits.is_empty() || !digits.bytes().all(|byte| byte.is_ascii_digit()) {
        return Err(Fault::NotANumber);
    }
    let size = digits.bytes().fold(0, |size, digit| (10 * size + i64::from(digit - b'0')).min(MAX_EXPONENT));
    Ok(if negative { -size } else { size })
}

/// Only for powers up to [`MAX_DIGITS`], which fit.
fn power_of_ten(power: i64) -> i128 {
    (0..power).fold(1, |product, _| 10 * product)
}

/// Nanometres written as micrometres, without zeros at the end: 190 is `0.19`.
pub(super) struct Micrometres(pub(super) i128);

impl fmt::Display for Micrometres {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let size = self.0.unsigned_abs();
        let (whole, rest) = (size / 1000, size % 1000);
        if self.0 < 0 {
            f.write_str("-")?;
        }
        match rest {
            0 => write!(f, "{whole}"),
            _ if rest % 100 == 0 => write!(f, "{whole}.{}", rest / 100),
            _ if rest % 10 == 0 => write!(f, "{whole}.{:02}", rest / 10),
            _ => write!(f, "{whole}.{rest:03}"),
        }
    }
}

#[cfg(test)]
mod tests;
