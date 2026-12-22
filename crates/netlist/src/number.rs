//! SPICE numbers: decimals with case-insensitive scale factors.

use siliconcraft_units::quantity::Quantity;

use crate::{Refusal, Result, brief};

const WHAT: &str = "netlist::parse_spice_number";

/// Scale factors as a multiplier and a power of ten. `meg` and `mil` come before `m`.
const SCALES: [(&str, u128, i32); 10] =
    [("meg", 1, 6), ("mil", 254, -7), ("t", 1, 12), ("g", 1, 9), ("k", 1, 3), ("m", 1, -3), ("u", 1, -6), ("n", 1, -9), ("p", 1, -12), ("f", 1, -15)];

const UNITS: [&str; 21] = [
    "a", "amp", "amps", "f", "farad", "farads", "h", "henry", "henries", "hz", "m", "ohm", "ohms", "s", "sec", "v", "volt", "volts", "w", "watt",
    "watts",
];

/// Read a SPICE number as an exact canonical decimal, the form `siliconcraft-units` quantities use:
/// plain digits with no exponent, plus sign, leading zeros or trailing fractional zeros.
///
/// The text is a decimal, an exponent, a scale factor and a unit, in that order and in any case.
/// Only the decimal is required.
///
/// - Scale factors: `T` 1e12, `G` 1e9, `MEG` 1e6, `K` 1e3, `MIL` 25.4e-6, `M` 1e-3, `U` 1e-6,
///   `N` 1e-9, `P` 1e-12, `F` 1e-15. So `1MHz` is a thousandth of a hertz, and `1F` is a femto.
/// - The unit is ignored: `1.5uF` is `0.0000015` and `10kohm` is `10000`. SPICE ignores any
///   trailing letters; this accepts only names of units, so `1Farad`, which SPICE reads as a femto,
///   is refused.
/// - An exponent and a scale factor both apply, as layout extractors use them: `1.3e+11p` is
///   `0.13`. `F` or `M` alone after an exponent is refused, because `1e-12F` could mean a femto or
///   a farad and `1e-6M` a milli or a metre.
/// - `A` straight after the number is refused: some SPICE versions read it as atto, others as ampere.
///
/// Nothing is rounded. A value that needs more than 36 digits or 18 fractional places, the limits
/// of `siliconcraft-units`, is refused. So are texts of more than about 120 characters and powers of
/// ten beyond 48 either way, even if the value would fit.
pub fn parse_spice_number(text: &str) -> Result<String> {
    let Number { mantissa, exponent, multiplier, power } = split(text)?;
    let out_of_range = |reason: String| Refusal::unsupported(WHAT, format!("{} is out of range: {reason}", brief(text)));
    let exponent = exponent.parse::<i32>().map_err(|error| out_of_range(error.to_string()))?;
    let power = i64::from(exponent) + i64::from(power);
    let decimal = if multiplier == 1 {
        format!("{mantissa}e{power}")
    } else {
        let (whole, fraction) = mantissa.split_once('.').unwrap_or((mantissa, ""));
        let (sign, whole) = whole.strip_prefix('-').map_or(("", whole), |whole| ("-", whole));
        let digits = format!("{}{fraction}", whole.trim_start_matches('+'));
        let product = digits.parse::<u128>().ok().and_then(|digits| digits.checked_mul(multiplier));
        let product = product.ok_or_else(|| out_of_range("it has too many digits".into()))?;
        format!("{sign}{product}e{}", i128::from(power) - fraction.len() as i128)
    };
    Ok(Quantity::Ratio.parse(&decimal).map_err(out_of_range)?.into_parts().0)
}

/// The parts of a well-formed number.
pub(crate) struct Number<'a> {
    /// The sign and the decimal.
    mantissa: &'a str,
    exponent: &'a str,
    multiplier: u128,
    power: i32,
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
