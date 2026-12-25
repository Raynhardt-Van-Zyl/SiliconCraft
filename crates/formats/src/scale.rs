//! How long one step of a file's grid is, decided without rounding any coordinate.

/// The coarsest grid read has steps of one metre.
const MAX_NANOMETRES: u128 = 1_000_000_000;
/// The finest grid read has steps of one femtometre.
const MAX_STEPS_PER_NANOMETRE: u128 = 1_000_000;

/// Whether a rounded number `above / below` stands for the other fraction: the difference may be 2^-`BITS` of it.
pub(crate) fn is_near<const BITS: u32>((above, below): (u128, u128), (wanted_above, wanted_below): (u128, u128)) -> bool {
    let near = || Some(above.checked_mul(wanted_below)?.abs_diff(wanted_above.checked_mul(below)?) <= wanted_above.checked_mul(below)? >> BITS);
    near().unwrap_or(false)
}

/// Why a length has no whole number of nanometres.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Unfit {
    /// It falls between two of them.
    Fraction,
    /// It is outside the coordinate range.
    TooLarge,
}

/// Nanometres per step of the grid, as a fraction with one side equal to 1.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Scale {
    pub(crate) multiply: i64,
    pub(crate) divide: i64,
}

impl Scale {
    /// A step of about `above / below` nanometres, as the whole number or whole fraction of a nanometre that
    /// `is_same` accepts for it.
    pub(crate) fn of(above: u128, below: u128, is_same: impl Fn((u128, u128), (u128, u128)) -> bool) -> Option<Self> {
        let round = |above: u128, below: u128| above.checked_add(below / 2).and_then(|sum| sum.checked_div(below));
        let whole = round(above, below)?;
        if (1..=MAX_NANOMETRES).contains(&whole) && is_same((above, below), (whole, 1)) {
            return Some(Self { multiply: i64::try_from(whole).ok()?, divide: 1 });
        }
        let parts = round(below, above)?;
        if (2..=MAX_STEPS_PER_NANOMETRE).contains(&parts) && is_same((above, below), (1, parts)) {
            return Some(Self { multiply: 1, divide: i64::try_from(parts).ok()? });
        }
        None
    }

    /// The length of a number of steps in whole nanometres, as a coordinate.
    pub(crate) fn nanometres(self, steps: i128) -> Result<i64, Unfit> {
        i64::try_from(self.exact(steps)?).map_err(|_| Unfit::TooLarge)
    }

    /// The same for a distance, which can be larger than any coordinate.
    pub(crate) fn exact(self, steps: i128) -> Result<i128, Unfit> {
        // At most one of the two factors is not 1, so a product beyond 128 bits is a length beyond 64 bits.
        let scaled = steps.checked_mul(self.multiply.into()).ok_or(Unfit::TooLarge)?;
        let divide = i128::from(self.divide);
        if scaled % divide == 0 { Ok(scaled / divide) } else { Err(Unfit::Fraction) }
    }

    pub(crate) fn is_one(self) -> bool {
        self.multiply == 1 && self.divide == 1
    }
}

impl std::fmt::Display for Scale {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        if self.divide == 1 { write!(f, "{} nm", self.multiply) } else { write!(f, "1/{} nm", self.divide) }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn conversion_never_rounds_or_overflows() {
        let metre = Scale { multiply: 1_000_000_000, divide: 1 };
        assert_eq!(metre.nanometres(i32::MIN.into()), Ok(-2_147_483_648_000_000_000));
        assert_eq!(metre.nanometres(i64::MAX.into()), Err(Unfit::TooLarge));
        assert_eq!([i128::MIN, i128::MAX].map(|steps| metre.nanometres(steps)), [Err(Unfit::TooLarge); 2]);
        assert_eq!(metre.exact(i64::MAX.into()), Ok(i128::from(i64::MAX) * 1_000_000_000));
        let tenth = Scale { multiply: 1, divide: 10 };
        let expected = [Ok(-2), Err(Unfit::Fraction), Ok(0), Err(Unfit::Fraction), Ok(1)];
        assert_eq!([-20, -15, 0, 9, 10].map(|steps| tenth.nanometres(steps)), expected);
        assert_eq!(tenth.nanometres(10 * i128::from(i64::MIN)), Ok(i64::MIN));
        assert_eq!(tenth.nanometres(10 * (i128::from(i64::MAX) + 1)), Err(Unfit::TooLarge));
    }

    #[test]
    fn a_step_is_a_whole_number_or_a_whole_fraction_of_nanometres() {
        let exact = |a: (u128, u128), b: (u128, u128)| a.0 * b.1 == a.1 * b.0;
        let of = |above, below| Scale::of(above, below, exact).map(|scale| (scale.multiply, scale.divide));
        assert_eq!([of(1, 1), of(30, 6), of(2, 7), of(6, 42)], [Some((1, 1)), Some((5, 1)), None, Some((1, 7))]);
        assert_eq!([of(1_000_000_000, 1), of(1_000_000_001, 1)], [Some((1_000_000_000, 1)), None]);
        assert_eq!([of(1, 1_000_000), of(1, 1_000_001)], [Some((1, 1_000_000)), None]);
        assert_eq!([of(0, 1), of(1, 0), of(0, 0), of(u128::MAX, 1), of(1, u128::MAX)], [None; 5]);
    }
}
