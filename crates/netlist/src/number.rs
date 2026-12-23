//! SPICE numbers: decimals with case-insensitive scale factors.

use crate::{Refusal, Result, brief};

const WHAT: &str = "netlist::parse_spice_number";

/// The multiplier of the scale factor `mil`, which no other one has.
const MIL: u128 = 254;

/// Scale factors as a multiplier and a power of ten. `meg` and `mil` come before `m`.
const SCALES: [(&str, u128, i32); 10] =
    [("meg", 1, 6), ("mil", MIL, -7), ("t", 1, 12), ("g", 1, 9), ("k", 1, 3), ("m", 1, -3), ("u", 1, -6), ("n", 1, -9), ("p", 1, -12), ("f", 1, -15)];

const UNITS: [&str; 21] = [
    "a", "amp", "amps", "f", "farad", "farads", "h", "henry", "henries", "hz", "m", "ohm", "ohms", "s", "sec", "v", "volt", "volts", "w", "watt",
    "watts",
];

/// The most digits that a decimal has, zeros in front not counted.
pub(crate) const MAX_DIGITS: u32 = 36;
/// The most digits that a decimal has after the point.
pub(crate) const MAX_PLACES: u32 = 36;

/// Read a SPICE number as an exact canonical decimal: plain digits with no exponent, plus sign, leading zeros or
/// trailing fractional zeros.
///
/// The text is a decimal, an exponent, a scale factor and a unit, in that order and in any case.
/// Only the decimal is required.
///
/// - Scale factors: `T` 1e12, `G` 1e9, `MEG` 1e6, `K` 1e3, `MIL` 25.4e-6, `M` 1e-3, `U` 1e-6,
///   `N` 1e-9, `P` 1e-12, `F` 1e-15. So `1MHz` is a thousandth of a hertz, and `1F` is a femto.
/// - The unit is ignored: `1.5uF` is `0.0000015` and `10kohm` is `10000`. SPICE ignores any
///   trailing letters; this accepts only names of units, so `1Farad`, which SPICE reads as a femto,
///   is refused.
/// - `MIL` is 25.4e-6 here and wherever ngspice 42 reads a plain number on a device, a model or a directive. In a
///   parameter and in an expression it is a thousandth there, so [`flatten`](crate::flatten()) and
///   [`resolve_parameters`](crate::resolve_parameters) refuse it in those.
/// - An exponent and a scale factor both apply, as layout extractors use them: `1.3e+11p` is
///   `0.13`. `F` or `M` alone after an exponent is refused, because `1e-12F` could mean a femto or
///   a farad and `1e-6M` a milli or a metre.
/// - `A` straight after the number is refused: some SPICE versions read it as atto, others as ampere.
///
/// Nothing is rounded. A value that needs more than 36 digits, zeros in front not counted, or more than 36
/// fractional places is refused. So the smallest value above 0 is 1e-36, and `0.0123434f` is
/// `0.0000000000000000123434`.
///
/// This is the form of the quantities in `siliconcraft-units`, but those have at most 18 fractional places.
/// `siliconcraft_units::quantity::decimal` tells whether a result is one of them.
pub fn parse_spice_number(text: &str) -> Result<String> {
    Decimal::read(text).map(Decimal::text)
}

/// An exact decimal: `digits` divided by ten to the `places`. No number has two forms.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Decimal {
    negative: bool,
    /// Below 10^[`MAX_DIGITS`]. A multiple of ten only if `places` is 0.
    digits: u128,
    /// At most [`MAX_PLACES`].
    places: u32,
}

impl Decimal {
    /// Read a SPICE number, as [`parse_spice_number`] does.
    pub(crate) fn read(text: &str) -> Result<Self> {
        let Number { mantissa, exponent, multiplier, power } = split(text)?;
        let out_of_range = |reason: &str| Refusal::unsupported(WHAT, format!("{} is out of range: {reason}", brief(text)));
        let exponent = exponent.parse::<i32>().map_err(|error| out_of_range(&error.to_string()))?;
        let (negative, mantissa) = match mantissa.strip_prefix('-') {
            Some(mantissa) => (true, mantissa),
            None => (false, mantissa.strip_prefix('+').unwrap_or(mantissa)),
        };
        let fraction = mantissa.split_once('.').map_or(0, |(_, fraction)| fraction.len());

        // Zeros count only once a digit follows them, so that a long tail of them does no harm.
        let mut digits = Some(0_u128);
        let mut zeros = 0_u32;
        for digit in mantissa.bytes().filter(|byte| *byte != b'.').map(|byte| u128::from(byte - b'0')) {
            if digit == 0 {
                zeros = zeros.saturating_add(1);
            } else {
                let shifted = |digits: u128| if digits == 0 { Some(0) } else { digits.checked_mul(10_u128.checked_pow(zeros.checked_add(1)?)?) };
                digits = digits.and_then(shifted).and_then(|digits| digits.checked_add(digit));
                zeros = 0;
            }
        }
        let digits = digits.and_then(|digits| digits.checked_mul(multiplier));
        // The length of a text fits an i64, and so do these sums.
        let power = i64::from(exponent) + i64::from(power) + i64::from(zeros) - fraction as i64;
        digits.and_then(|digits| Self::new(negative, digits, power)).ok_or_else(|| {
            out_of_range(&format!("it needs more than {MAX_DIGITS} digits, or more than {MAX_PLACES} after the point, and is not rounded"))
        })
    }

    /// `digits` times ten to the `power`, if it is within the limits.
    pub(crate) fn new(negative: bool, mut digits: u128, mut power: i64) -> Option<Self> {
        if digits == 0 {
            return Some(Self { negative: false, digits, places: 0 });
        }
        while digits.is_multiple_of(10) {
            digits /= 10;
            power += 1;
        }
        if power > 0 {
            digits = digits.checked_mul(10_u128.checked_pow(u32::try_from(power).ok()?)?)?;
            power = 0;
        }
        let places = u32::try_from(-power).ok().filter(|places| *places <= MAX_PLACES)?;
        (digits < 10_u128.pow(MAX_DIGITS)).then_some(Self { negative, digits, places })
    }

    pub(crate) fn is_positive(self) -> bool {
        !self.negative && self.digits > 0
    }

    /// The numerator and the denominator of a fraction, which may have a common divisor.
    pub(crate) fn fraction(self) -> (i128, i128) {
        // Both are at most 10^36, which is below 2^127.
        let digits = self.digits as i128;
        (if self.negative { -digits } else { digits }, 10_i128.pow(self.places))
    }

    pub(crate) fn text(self) -> String {
        let places = self.places as usize;
        let digits = format!("{:0>width$}", self.digits, width = places + 1);
        let (whole, fraction) = digits.split_at(digits.len() - places);
        let (sign, point) = (if self.negative { "-" } else { "" }, if places > 0 { "." } else { "" });
        format!("{sign}{whole}{point}{fraction}")
    }
}

/// The parts of a well-formed number.
pub(crate) struct Number<'a> {
    /// The sign and the decimal.
    mantissa: &'a str,
    exponent: &'a str,
    multiplier: u128,
    power: i32,
}

impl Number<'_> {
    /// Whether the value depends on what `MIL` means: 25.4e-6, or a thousandth as in the expressions of ngspice 42.
    pub(crate) fn is_mil(&self) -> bool {
        self.multiplier == MIL && self.mantissa.contains(|c: char| matches!(c, '1'..='9'))
    }
}

/// Check the syntax of a number without checking its range.
pub(crate) fn split(text: &str) -> Result<Number<'_>> {
    let digits = |text: &str| text.bytes().take_while(u8::is_ascii_digit).count();
    let malformed = |reason: &str| Refusal::invalid(WHAT, format!("{} is not a SPICE number: {reason}", brief(text)));

    let sign = usize::from(text.starts_with(['+', '-']));
    let whole = digits(&text[sign..]);
    let mut end = sign + whole;
    let mut fraction = 0;
    if text[end..].starts_with('.') {
        fraction = digits(&text[end + 1..]);
        end += 1 + fraction;
    }
    if whole + fraction == 0 {
        return Err(malformed("it has no digits"));
    }
    let (mantissa, mut rest) = text.split_at(end);

    let mut exponent = None;
    if let Some(tail) = rest.strip_prefix(['e', 'E']) {
        let sign = usize::from(tail.starts_with(['+', '-']));
        let count = digits(&tail[sign..]);
        if count == 0 {
            return Err(malformed("the exponent has no digits"));
        }
        let (value, tail) = tail.split_at(sign + count);
        exponent = Some(value);
        rest = tail;
    }

    let suffix = rest.to_ascii_lowercase();
    let scale = SCALES.iter().find_map(|&(name, multiplier, power)| suffix.strip_prefix(name).map(|unit| (unit, multiplier, power)));
    if scale.is_none() && suffix.starts_with('a') {
        return Err(Refusal::unsupported(WHAT, format!("{} is ambiguous: SPICE versions read the A as atto or as ampere", brief(text))));
    }
    if exponent.is_some() && scale.is_some() && UNITS.contains(&suffix.as_str()) {
        return Err(Refusal::unsupported(WHAT, format!("{} is ambiguous: {suffix:?} could be a scale factor or a unit", brief(text))));
    }
    let (unit, multiplier, power) = scale.unwrap_or((&suffix, 1, 0));
    if !unit.is_empty() && !UNITS.contains(&unit) {
        return Err(malformed(&format!("{} is not a unit it can ignore", brief(unit))));
    }
    Ok(Number { mantissa, exponent: exponent.unwrap_or("0"), multiplier, power })
}

#[cfg(test)]
mod tests;
