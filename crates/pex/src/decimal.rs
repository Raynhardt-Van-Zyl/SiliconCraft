//! Exact decimals: the numbers in a file, the units that scale them, and their sums.

use siliconcraft_units::quantity;

use crate::{Refusal, Result, Scale, Unit};

const WHAT: &str = "pex::read_spef";

/// Powers of ten further from zero than this are refused, so that a short text such as `1e999999999`
/// cannot make a long one.
const MAX_POWER: i64 = 100;

/// The places after the point that a canonical decimal can have.
const PLACES: i64 = 18;

/// `digits` times ten to the `power`. The last digit is not zero, so each number has one form. Zero
/// has no sign and power 0.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Decimal {
    negative: bool,
    digits: u128,
    power: i64,
}

impl Decimal {
    pub(crate) fn new(negative: bool, mut digits: u128, mut power: i64) -> Self {
        if digits == 0 {
            return Self { negative: false, digits, power: 0 };
        }
        while digits.is_multiple_of(10) {
            digits /= 10;
            power += 1;
        }
        Self { negative, digits, power }
    }

    /// Read a sign, a decimal and an exponent, of which only the decimal is required.
    pub(crate) fn parse(text: &str) -> Result<Self> {
        let malformed = || Refusal::invalid(WHAT, format!("{text:?} is not a number"));
        let (mantissa, exponent) = text.split_once(['e', 'E']).unwrap_or((text, "0"));
        let unsigned = mantissa.strip_prefix(['+', '-']).unwrap_or(mantissa);
        let (whole, fraction) = unsigned.split_once('.').unwrap_or((unsigned, ""));
        let exponent_digits = exponent.strip_prefix(['+', '-']).unwrap_or(exponent);
        let numeric = |text: &str| text.bytes().all(|byte| byte.is_ascii_digit());
        if whole.len() + fraction.len() == 0 || exponent_digits.is_empty() || ![whole, fraction, exponent_digits].into_iter().all(numeric) {
            return Err(malformed());
        }

        let fraction = fraction.trim_end_matches('0');
        // The zeros at the end go into the power, because a small unit makes a value of 36 digits longer.
        let significant = if fraction.is_empty() { whole.trim_end_matches('0') } else { whole };
        let digits =
            significant.bytes().chain(fraction.bytes()).try_fold(0_u128, |digits, byte| digits.checked_mul(10)?.checked_add(u128::from(byte - b'0')));
        let shift = i64::try_from(whole.len() - significant.len()).ok().zip(i64::try_from(fraction.len()).ok()).map(|(zeros, places)| zeros - places);
        let power = exponent.parse::<i32>().ok().zip(shift).and_then(|(exponent, shift)| shift.checked_add(exponent.into()));
        match digits.zip(power) {
            Some((digits, power)) => Ok(Self::new(mantissa.starts_with('-'), digits, power)),
            None => Err(Refusal::unsupported(WHAT, format!("{text:?} has too many digits, or its exponent is too large"))),
        }
    }

    /// The value of a canonical decimal, and of no other text.
    pub(crate) fn canonical(text: &str) -> Result<Self> {
        if !quantity::decimal(text) {
            let reason = format!("{text:?} is not a canonical decimal, such as 0.25, with at most 36 digits and 18 of them after the point");
            return Err(Refusal::invalid(WHAT, reason));
        }
        Self::parse(text)
    }

    pub(crate) fn is_positive(self) -> bool {
        !self.negative && self.digits > 0
    }

    fn times(self, other: Self) -> Option<Self> {
        Some(Self::new(self.negative != other.negative, self.digits.checked_mul(other.digits)?, self.power.checked_add(other.power)?))
    }

    /// The exact quotient, if it has a finite number of digits and they fit.
    fn over(self, other: Self) -> Option<Self> {
        if other.digits == 0 {
            return None;
        }
        let (mut digits, mut power) = (self.digits, self.power.checked_sub(other.power)?);
        while !digits.is_multiple_of(other.digits) {
            digits = digits.checked_mul(10)?;
            power -= 1;
        }
        Some(Self::new(self.negative != other.negative, digits / other.digits, power))
    }

    /// The number in digits, without an exponent.
    fn plain(self) -> Option<String> {
        let places = usize::try_from(self.power.checked_neg()?.max(0)).ok()?;
        let zeros = usize::try_from(self.power.max(0)).ok()?;
        if self.power.abs() > MAX_POWER {
            return None;
        }
        let digits = format!("{:0>width$}{}", self.digits, "0".repeat(zeros), width = places + 1);
        let (whole, fraction) = digits.split_at(digits.len() - places);
        let (sign, point) = (if self.negative { "-" } else { "" }, if places > 0 { "." } else { "" });
        Some(format!("{sign}{whole}{point}{fraction}"))
    }

    /// The canonical decimal, unless it needs more digits than one can have.
    pub(crate) fn stored(self) -> Option<String> {
        self.plain().filter(|text| quantity::decimal(text))
    }
}

/// The canonical decimal for a number that has no unit.
pub(crate) fn unscaled(text: &str) -> Result<String> {
    let reason = || format!("{text:?} needs more than 36 digits, or 18 after the point, and is not rounded");
    Decimal::parse(text)?.stored().ok_or_else(|| Refusal::unsupported(WHAT, reason()))
}

impl Unit {
    /// The header statement a unit belongs to, its spelling there, and its size as a power of ten in
    /// the units of [`Parasitics`](crate::Parasitics).
    pub(crate) fn describe(self) -> (&'static str, &'static str, i64) {
        match self {
            Self::Nanosecond => ("*T_UNIT", "NS", 3),
            Self::Picosecond => ("*T_UNIT", "PS", 0),
            Self::Picofarad => ("*C_UNIT", "PF", 3),
            Self::Femtofarad => ("*C_UNIT", "FF", 0),
            Self::Ohm => ("*R_UNIT", "OHM", 0),
            Self::Kiloohm => ("*R_UNIT", "KOHM", 3),
            Self::Henry => ("*L_UNIT", "HENRY", 0),
            Self::Millihenry => ("*L_UNIT", "MH", -3),
            Self::Microhenry => ("*L_UNIT", "UH", -6),
        }
    }

    pub(crate) const ALL: [Self; 9] = [
        Self::Nanosecond,
        Self::Picosecond,
        Self::Picofarad,
        Self::Femtofarad,
        Self::Ohm,
        Self::Kiloohm,
        Self::Henry,
        Self::Millihenry,
        Self::Microhenry,
    ];
}

impl Scale {
    fn factor(&self) -> Result<Decimal> {
        let multiplier = Decimal::canonical(&self.multiplier)?;
        if !multiplier.is_positive() {
            return Err(Refusal::invalid(WHAT, format!("the unit multiplier {:?} is not positive", self.multiplier)));
        }
        let (_, _, power) = self.unit.describe();
        Ok(Decimal { power: multiplier.power + power, ..multiplier })
    }

    pub(crate) fn check(&self) -> Result<()> {
        self.factor().map(|_| ())
    }

    /// The canonical decimal for a number in a file.
    pub(crate) fn apply(&self, text: &str) -> Result<String> {
        Decimal::parse(text)?.times(self.factor()?).and_then(Decimal::stored).ok_or_else(|| {
            let (_, unit, _) = self.unit.describe();
            let reason = format!("{text:?} times {} {unit} needs more than 36 digits, or 18 after the point, and is not rounded", self.multiplier);
            Refusal::unsupported(WHAT, reason)
        })
    }

    /// The number to put in a file, so that [`apply`](Self::apply) returns `value`.
    pub(crate) fn remove(&self, value: &str) -> Result<String> {
        Decimal::canonical(value)?.over(self.factor()?).and_then(Decimal::plain).ok_or_else(|| {
            let (_, unit, _) = self.unit.describe();
            Refusal::unsupported(WHAT, format!("{value:?} has no exact decimal in units of {} {unit}", self.multiplier))
        })
    }
}

/// The exact sum of canonical decimals.
pub(crate) fn sum<'a>(values: impl Iterator<Item = &'a str>, what: &'static str) -> Result<String> {
    // Every canonical decimal is a whole number of these quanta.
    let mut quanta = 0_i128;
    for value in values {
        let Decimal { negative, digits, power } = Decimal::canonical(value).map_err(|refusal| crate::locate(refusal, what, "a capacitor"))?;
        let scale = u32::try_from(power + PLACES).ok().and_then(|places| 10_u128.checked_pow(places));
        let size = scale.and_then(|scale| digits.checked_mul(scale)).and_then(|size| i128::try_from(size).ok());
        let term = size.map(|size| if negative { -size } else { size });
        quanta = term.and_then(|term| quanta.checked_add(term)).ok_or(Refusal::overflow(what))?;
    }
    Decimal::new(quanta < 0, quanta.unsigned_abs(), -PLACES).stored().ok_or(Refusal::overflow(what))
}

#[cfg(test)]
mod tests;
