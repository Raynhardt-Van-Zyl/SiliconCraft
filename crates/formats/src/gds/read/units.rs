//! The `UNITS` record: how many nanometres one database unit is, decided without rounding any
//! coordinate.

use super::Record;
use crate::Result;
use crate::scale::{Scale, is_near};

const NANOMETRES_PER_METRE: u128 = 1_000_000_000;

/// How far a stated unit may be from the decimal it stands for, as a power of two of its value.
///
/// `Real8` fractions are binary, so 1e-9 and 1e-3 have no exact encoding. Writers round them, often
/// after a few steps of double arithmetic that each add a relative error of at most 2^-53. The
/// tolerance is far above that. It is also harmless: over the whole 32-bit coordinate range it moves
/// a point by at most 2^31 / 2^40, or 1/512 of a database unit. A unit rounded to single precision is
/// off by about 2^-25, which can move a point by whole database units, and is refused.
const TOLERANCE_BITS: u32 = 40;

/// What a `UNITS` record says about the coordinates that follow it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Units {
    pub(super) scale: Scale,
    /// Whether the user unit, which only affects how a program displays numbers, is a micrometre.
    pub(super) user_unit_is_micrometre: bool,
}

/// Read the size of a database unit in user units and in metres. Only the second one places geometry.
pub(super) fn read_units(record: &Record) -> Result<Units> {
    let payload = record.fixed::<16>()?;
    let mut values = [Real { mantissa: 0, shift: 0 }; 2];
    for (value, &bytes) in values.iter_mut().zip(payload.as_chunks::<8>().0) {
        *value = Real::positive(bytes).ok_or_else(|| record.invalid("UNITS must contain positive, normalized Real8 values"))?;
    }
    let [in_user_units, in_metres] = values;
    let scale = in_metres.nanometres_per_unit().ok_or_else(|| {
        record.unsupported(format_args!(
            "UNITS other than a database unit of a whole number of nanometres (1 to 1000000000) or a whole fraction of one (1/2 to 1/1000000); \
             this one is about {:e} m",
            in_metres.rounded()
        ))
    })?;
    // One micrometre is 1000 nm, so a database unit of N nm is N/1000 user units.
    let wanted = (scale.multiply.unsigned_abs().into(), 1000 * u128::from(scale.divide.unsigned_abs()));
    let user_unit_is_micrometre = in_user_units.times(1).is_some_and(|value| is_near::<TOLERANCE_BITS>(value, wanted));
    Ok(Units { scale, user_unit_is_micrometre })
}

/// The positive number `mantissa * 2^shift`.
#[derive(Clone, Copy)]
struct Real {
    mantissa: u64,
    shift: i32,
}

impl Real {
    fn positive(bytes: [u8; 8]) -> Option<Self> {
        if bytes[0] & 0x80 != 0 || bytes[1] & 0xf0 == 0 {
            return None;
        }
        Some(Self { mantissa: u64::from_be_bytes(bytes) & 0x00ff_ffff_ffff_ffff, shift: 4 * (i32::from(bytes[0]) - 64) - 56 })
    }

    /// The nearest `f64`, for a refusal to show. It decides nothing.
    fn rounded(self) -> f64 {
        self.mantissa as f64 * 2f64.powi(self.shift)
    }

    /// `self * factor` as an integer fraction with a power of two below it, when both sides fit.
    fn times(self, factor: u128) -> Option<(u128, u128)> {
        let below = 1u128.checked_shl(self.shift.checked_neg().and_then(|bits| u32::try_from(bits).ok())?)?;
        Some((u128::from(self.mantissa).checked_mul(factor)?, below))
    }

    fn nanometres_per_unit(self) -> Option<Scale> {
        let (above, below) = self.times(NANOMETRES_PER_METRE)?;
        Scale::of(above, below, is_near::<TOLERANCE_BITS>)
    }
}

#[cfg(test)]
mod tests;
