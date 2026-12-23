//! Numbers: SPICE text to the nearest `f64`, and the range the solver works in.

use siliconcraft_netlist::parse_spice_number;

use crate::{Refusal, Result};

/// The smallest and the largest magnitude a job or a netlist may give, apart from 0. No product in
/// the solver can then overflow or lose digits to underflow.
const SMALLEST: f64 = 1e-30;
const LARGEST: f64 = 1e30;

/// Refuse NaN, infinities and magnitudes outside 1e-30 to 1e30. Zero is in range.
pub(crate) fn check_range(what: &'static str, field: &str, value: f64) -> Result<()> {
    if value == 0.0 || (SMALLEST..=LARGEST).contains(&value.abs()) {
        return Ok(());
    }
    Err(Refusal::invalid(what, format!("{field} is {value:?}, which is neither 0 nor between 1e-30 and 1e30 in magnitude")))
}

/// As [`check_range`], and the value must be above 0.
pub(crate) fn check_positive(what: &'static str, field: &str, value: f64) -> Result<()> {
    check_range(what, field, value)?;
    if value > 0.0 { Ok(()) } else { Err(Refusal::invalid(what, format!("{field} is {value:?}, but it must be above 0"))) }
}

/// A count that was estimated in `f64`, for a message.
pub(crate) fn about(count: f64) -> String {
    if count < 1e6 { format!("about {count:.0}") } else { format!("about {count:.3e}") }
}

/// The `f64` nearest to a SPICE number, with the syntax and scale factors of [`parse_spice_number`].
///
/// That function gives exact decimals and so refuses more than 36 digits or decimal places, which the
/// range of values here does not need: `1.2345678e-30` has 37. When it refuses a text for its range, the digits
/// are read here and only the scale factor there.
pub(crate) fn read_number(text: &str) -> Result<f64> {
    let refusal = match parse_spice_number(text) {
        Ok(decimal) => match decimal.parse() {
            Ok(value) => return Ok(value),
            Err(_) => Refusal::invalid("spice::build_mna", format!("{text:?} is not a number")),
        },
        Err(refusal) => refusal,
    };
    match &refusal {
        Refusal::Unsupported { .. } => scaled(text).ok_or(refusal),
        _ => Err(refusal),
    }
}

/// Read a text whose syntax is known to be right, if its scale factor is a power of ten. An
/// ambiguous scale factor stays refused, because `parse_spice_number` sees it here as well.
fn scaled(text: &str) -> Option<f64> {
    let end = text.find(|c: char| !(c.is_ascii_digit() || matches!(c, '+' | '-' | '.'))).unwrap_or(text.len());
    let (mantissa, tail) = text.split_at(end);
    let (exponent, suffix) = match tail.strip_prefix(['e', 'E']) {
        Some(rest) => {
            let end = rest.find(|c: char| !(c.is_ascii_digit() || matches!(c, '+' | '-'))).unwrap_or(rest.len());
            (Some(rest[..end].parse::<i64>().ok()?), &rest[end..])
        }
        None => (None, tail),
    };
    // The exponent changes how a suffix is read, so the probe has one if the text does.
    let scale = parse_spice_number(&format!("1{}{suffix}", if exponent.is_some() { "e0" } else { "" })).ok()?;
    let power = exponent.unwrap_or(0).checked_add(power_of_ten(&scale)?)?;
    format!("{mantissa}e{power}").parse().ok()
}

/// The power, for a canonical decimal such as `1000` or `0.001`.
fn power_of_ten(decimal: &str) -> Option<i64> {
    let zeros = |text: &str| text.bytes().all(|digit| digit == b'0');
    let (digits, sign) = match decimal.strip_prefix("0.") {
        Some(fraction) => (fraction.strip_suffix('1').filter(|rest| zeros(rest)).map(|rest| rest.len() + 1)?, -1),
        None => (decimal.strip_prefix('1').filter(|rest| zeros(rest)).map(str::len)?, 1),
    };
    i64::try_from(digits).ok().map(|digits| sign * digits)
}

#[cfg(test)]
mod tests;
