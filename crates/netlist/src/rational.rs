//! Exact fractions of bounded size, for parameter arithmetic.

use siliconcraft_units::quantity::Quantity;

use crate::number::parse_spice_number;
use crate::{Refusal, Result};

const WHAT: &str = "netlist::resolve_parameters";

/// A fraction in lowest terms. Both parts are below 2^127 either side of zero, so a value takes 32
/// bytes whatever expression made it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Rational {
    numerator: i128,
    /// Always positive.
    denominator: i128,
}

impl Rational {
    pub(crate) const ONE: Self = Self { numerator: 1, denominator: 1 };

    /// The value of a SPICE number, within the limits of [`parse_spice_number`].
    pub(crate) fn read(text: &str) -> Result<Self> {
        let decimal = parse_spice_number(text)?;
        let (whole, fraction) = decimal.split_once('.').unwrap_or((&decimal, ""));
        // At most 36 digits, of which at most 18 are fractional.
        let numerator = format!("{whole}{fraction}").parse().ok();
        let denominator = u32::try_from(fraction.len()).ok().and_then(|places| 10_i128.checked_pow(places));
        numerator.zip(denominator).and_then(|(numerator, denominator)| Self::reduced(numerator, denominator)).ok_or_else(too_large)
    }

    /// `numerator / denominator` in lowest terms, for a positive denominator.
    fn reduced(numerator: i128, denominator: i128) -> Option<Self> {
        let divisor = common_divisor(numerator.checked_abs()?, denominator);
        Some(Self { numerator: numerator / divisor, denominator: denominator / divisor })
    }

    pub(crate) fn negated(self) -> Self {
        Self { numerator: -self.numerator, ..self }
    }

    pub(crate) fn plus(self, other: Self) -> Result<Self> {
        let divisor = common_divisor(self.denominator, other.denominator);
        let (mine, theirs) = (other.denominator / divisor, self.denominator / divisor);
        let sum = || {
            let numerator = self.numerator.checked_mul(mine)?.checked_add(other.numerator.checked_mul(theirs)?)?;
            Self::reduced(numerator, self.denominator.checked_mul(mine)?)
        };
        sum().ok_or_else(too_large)
    }

    pub(crate) fn times(self, other: Self) -> Result<Self> {
        let product = || {
            // Cancelling first means that a product is refused only when it does not fit itself.
            let left = Self::reduced(self.numerator, other.denominator)?;
            let right = Self::reduced(other.numerator, self.denominator)?;
            Self::reduced(left.numerator.checked_mul(right.numerator)?, left.denominator.checked_mul(right.denominator)?)
        };
        product().ok_or_else(too_large)
    }

    pub(crate) fn divided_by(self, other: Self) -> Result<Self> {
        if other.numerator == 0 {
            return Err(Refusal::invalid(WHAT, "a division by zero"));
        }
        self.times(Self { numerator: other.denominator * other.numerator.signum(), denominator: other.numerator.abs() })
    }

    /// This value to a whole power, by repeated squaring: a result that does not fit is refused
    /// after at most seven squarings, however large the exponent is.
    pub(crate) fn power(self, exponent: Self) -> Result<Self> {
        if exponent.denominator != 1 {
            return Err(Refusal::unsupported(WHAT, "a power that is not a whole number, whose result is seldom exact"));
        }
        if self.numerator == 0 && exponent.numerator == 0 {
            return Err(Refusal::unsupported(WHAT, "zero to the power zero"));
        }
        if self.numerator < 0 && exponent.numerator % 2 != 0 {
            return Err(Refusal::unsupported(WHAT, "an odd power of a negative number, because some simulators drop the sign; use *"));
        }
        let mut square = if exponent.numerator < 0 { Self::ONE.divided_by(self)? } else { self };
        let mut left = exponent.numerator.unsigned_abs();
        let mut result = Self::ONE;
        loop {
            if left % 2 == 1 {
                result = result.times(square)?;
            }
            left /= 2;
            if left == 0 {
                return Ok(result);
            }
            square = square.times(square)?;
        }
    }

    pub(crate) fn is_positive_integer(self) -> bool {
        self.numerator > 0 && self.denominator == 1
    }

    /// The canonical decimal of `siliconcraft-units`, or a refusal when there is none. Nothing is rounded.
    pub(crate) fn decimal(self) -> Result<String> {
        let Self { numerator, denominator } = self;
        let mut places = 0;
        let mut scale = 1_i128;
        while scale % denominator != 0 {
            if places == 18 {
                let mut rest = denominator;
                for prime in [2, 5] {
                    while rest % prime == 0 {
                        rest /= prime;
                    }
                }
                let reason = if rest == 1 { "needs more than 18 fractional places" } else { "has no finite decimal" };
                return Err(Refusal::unsupported(WHAT, format!("the result {numerator}/{denominator} {reason}, and is not rounded")));
            }
            places += 1;
            scale *= 10;
        }
        let digits = numerator.checked_mul(scale / denominator);
        let decimal = digits.and_then(|digits| Quantity::Ratio.parse(&format!("{digits}e-{places}")).ok());
        let decimal = decimal.ok_or_else(|| Refusal::unsupported(WHAT, "the result needs more than 36 digits, and is not rounded"))?;
        Ok(decimal.into_parts().0)
    }
}

/// The greatest common divisor of a number that is not negative and a positive one.
fn common_divisor(mut a: i128, mut b: i128) -> i128 {
    while b != 0 {
        (a, b) = (b, a % b);
    }
    a
}

fn too_large() -> Refusal {
    Refusal::unsupported(WHAT, "a step needs a numerator or denominator of 2^127 or more")
}
