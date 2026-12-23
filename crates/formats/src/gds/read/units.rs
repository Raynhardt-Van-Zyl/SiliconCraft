//! The `UNITS` record: how many nanometres one database unit is, decided without rounding any
//! coordinate.

use super::Record;
use crate::Result;

const NANOMETRES_PER_METRE: u128 = 1_000_000_000;
/// The coarsest database unit read is one metre. Every 32-bit coordinate times this fits in `i64`.
const MAX_NANOMETRES: u128 = 1_000_000_000;
/// The finest database unit read is one femtometre.
const MAX_UNITS_PER_NANOMETRE: u128 = 1_000_000;

/// How far a stated unit may be from the decimal it stands for, as a power of two of its value.
///
/// `Real8` fractions are binary, so 1e-9 and 1e-3 have no exact encoding. Writers round them, often
/// after a few steps of double arithmetic that each add a relative error of at most 2^-53. The
/// tolerance is far above that. It is also harmless: over the whole 32-bit coordinate range it moves
/// a point by at most 2^31 / 2^40, or 1/512 of a database unit. A unit rounded to single precision is
/// off by about 2^-25, which can move a point by whole database units, and is refused.
const TOLERANCE_BITS: u32 = 40;

/// Nanometres per database unit, as a fraction with one side equal to 1.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Scale {
    multiply: i64,
    divide: i64,
}

impl Scale {
    /// The length in whole nanometres, or `None` when it falls between two of them.
    pub(super) fn nanometres(self, database_units: i32) -> Option<i64> {
        let scaled = i64::from(database_units).checked_mul(self.multiply)?;
        (scaled % self.divide == 0).then(|| scaled / self.divide)
    }

    pub(super) fn is_one(self) -> bool {
        self.multiply == 1 && self.divide == 1
    }
}

impl std::fmt::Display for Scale {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        if self.divide == 1 { write!(f, "{} nm", self.multiply) } else { write!(f, "1/{} nm", self.divide) }
    }
}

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
    let user_unit_is_micrometre = in_user_units.is_near(scale.multiply.unsigned_abs().into(), 1000 * u128::from(scale.divide.unsigned_abs()));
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

    /// Whether the number equals `above / below` within the tolerance.
    fn is_near(self, above: u128, below: u128) -> bool {
        let near = || {
            let (left, scale) = self.times(below)?;
            let right = above.checked_mul(scale)?;
            Some(left.abs_diff(right) <= right >> TOLERANCE_BITS)
        };
        near().unwrap_or(false)
    }

    fn nanometres_per_unit(self) -> Option<Scale> {
        let (above, below) = self.times(NANOMETRES_PER_METRE)?;
        let round = |above: u128, below: u128| above.checked_add(below / 2).map(|sum| sum / below);
        let whole = round(above, below)?;
        if (1..=MAX_NANOMETRES).contains(&whole) && self.is_near(whole, NANOMETRES_PER_METRE) {
            return Some(Scale { multiply: i64::try_from(whole).ok()?, divide: 1 });
        }
        let parts = round(below, above)?;
        if (2..=MAX_UNITS_PER_NANOMETRE).contains(&parts) && self.is_near(1, NANOMETRES_PER_METRE * parts) {
            return Some(Scale { multiply: 1, divide: i64::try_from(parts).ok()? });
        }
        None
    }
}

#[cfg(test)]
mod tests;
