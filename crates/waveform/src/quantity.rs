//! What a signal measures, and the units that calculations give.

use std::fmt;

/// What a signal measures, as its simulator declares it or as its calculation gives it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Quantity {
    Time,
    Frequency,
    Voltage,
    Current,
    /// Something divided by something with the same unit, such as a gain: a number without a unit.
    Ratio,
    /// A level in decibels, relative to 1 in the SI unit of what it was calculated from.
    Decibels,
    /// A phase in degrees that goes on beyond 180.
    Phase,
    /// A phase in degrees from -180 to 180. Where it passes one of them it jumps to the other, so there is no line
    /// between the two samples.
    WrappedPhase,
    /// A unit that none of the others has, such as the watt.
    Product(Unit),
    /// A unit of a calculation that is no product of whole powers, such as that of the root of a voltage.
    Untracked,
    /// Any other type name, unchanged, such as ngspice's `notype` or `capacitance`. `notype` says that the unit is not
    /// known. A product with a number has it too, because the number may have a unit that nobody wrote down.
    Other(String),
}

/// A product of powers of the volt, the ampere, the second and the hertz.
///
/// The hertz is not taken for `1/s`: a voltage divided by a frequency is in `V/Hz`, and no factor of two pi gets lost in
/// a unit that looks right.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Unit {
    /// Of the units in [`BASES`].
    pub(crate) powers: [i8; 4],
}

const BASES: [&str; 4] = ["V", "A", "s", "Hz"];
const VOLT: Unit = Unit { powers: [1, 0, 0, 0] };
const AMPERE: Unit = Unit { powers: [0, 1, 0, 0] };
const SECOND: Unit = Unit { powers: [0, 0, 1, 0] };
const HERTZ: Unit = Unit { powers: [0, 0, 0, 1] };
const ONE: Unit = Unit { powers: [0; 4] };
pub(crate) const WATT: Unit = Unit { powers: [1, 1, 0, 0] };
const OHM: Unit = Unit { powers: [1, -1, 0, 0] };
const SIEMENS: Unit = Unit { powers: [-1, 1, 0, 0] };
const NAMED: [(Unit, &str); 7] = [
    (WATT, "W"),
    (OHM, "ohm"),
    (SIEMENS, "S"),
    (Unit { powers: [1, 1, 1, 0] }, "J"),
    (Unit { powers: [0, 1, 1, 0] }, "C"),
    (Unit { powers: [-1, 1, 1, 0] }, "F"),
    (Unit { powers: [1, -1, 1, 0] }, "H"),
];
/// The type that ngspice gives to a vector of which it does not know the unit.
const UNKNOWN: &str = "notype";

impl Quantity {
    /// The SI unit, when the quantity settles it. A [`Self::Ratio`] has none.
    pub fn unit(&self) -> Option<String> {
        match self {
            Self::Decibels => Some("dB".to_owned()),
            Self::Phase | Self::WrappedPhase => Some("deg".to_owned()),
            Self::Ratio | Self::Untracked => None,
            _ => self.product().map(|unit| unit.to_string()),
        }
    }

    /// The quantity of a calculation that does not settle its unit.
    pub(crate) fn unknown() -> Self {
        Self::Other(UNKNOWN.to_owned())
    }

    pub(crate) fn is_unknown(&self) -> bool {
        matches!(self, Self::Other(name) if name == UNKNOWN)
    }

    /// The unit as a product, if it is one.
    pub(crate) fn product(&self) -> Option<Unit> {
        match self {
            Self::Time => Some(SECOND),
            Self::Frequency => Some(HERTZ),
            Self::Voltage => Some(VOLT),
            Self::Current => Some(AMPERE),
            Self::Ratio => Some(ONE),
            Self::Product(unit) => Some(*unit),
            // The types that ngspice 42 gives to device parameters such as @r1[p] and @m1[gm].
            Self::Other(name) => match name.as_str() {
                "power" => Some(WATT),
                "admittance" => Some(SIEMENS),
                "impedance" => Some(OHM),
                _ => None,
            },
            Self::Decibels | Self::Phase | Self::WrappedPhase | Self::Untracked => None,
        }
    }

    /// The one quantity with this unit.
    fn of(unit: Unit) -> Self {
        match unit {
            SECOND => Self::Time,
            HERTZ => Self::Frequency,
            VOLT => Self::Voltage,
            AMPERE => Self::Current,
            ONE => Self::Ratio,
            _ => Self::Product(unit),
        }
    }

    /// Without the two ways to write one unit.
    pub(crate) fn settled(&self) -> Self {
        self.product().map_or_else(|| self.clone(), Self::of)
    }

    /// The quantity of a sum or a difference, or nothing if the two have no sum. What has no known unit is taken to
    /// have that of the other, as the number in `v(out) - 0.5`.
    pub(crate) fn plus(&self, other: &Self) -> Option<Self> {
        match (self, other) {
            _ if self == other || other.is_unknown() => Some(self.clone()),
            _ if self.is_unknown() => Some(other.clone()),
            (Self::Phase, Self::WrappedPhase) | (Self::WrappedPhase, Self::Phase) => Some(Self::WrappedPhase),
            _ => None,
        }
    }

    /// The quantity of a product with a power of another one.
    pub(crate) fn times(&self, other: &Self, power: i8) -> Self {
        if self.is_unknown() || other.is_unknown() {
            return Self::unknown();
        }
        let unit = self.product().zip(other.product()).and_then(|(unit, other)| unit.times(other, power));
        unit.map_or(Self::Untracked, Self::of)
    }

    /// The quantity of a power. `exponent` is there if it is a number in the expression.
    pub(crate) fn power(&self, exponent: Option<f64>) -> Self {
        let Some(exponent) = exponent.filter(|_| *self != Self::Ratio) else {
            return if *self == Self::Ratio || self.is_unknown() { self.clone() } else { Self::Untracked };
        };
        if exponent == 0.5 {
            return self.square_root();
        }
        let whole = Some(exponent as i8).filter(|whole| f64::from(*whole) == exponent);
        whole.map_or_else(|| self.power(None), |whole| Self::Ratio.times(self, whole))
    }

    pub(crate) fn square_root(&self) -> Self {
        let halved = self.product().filter(|unit| unit.powers.iter().all(|power| power % 2 == 0));
        halved.map_or_else(|| self.power(None), |unit| Self::of(Unit { powers: unit.powers.map(|power| power / 2) }))
    }
}

impl Unit {
    /// `self * other^power`, if its powers are small enough.
    fn times(self, other: Self, power: i8) -> Option<Self> {
        let mut powers = self.powers;
        for (own, other) in powers.iter_mut().zip(other.powers) {
            *own = other.checked_mul(power).and_then(|other| own.checked_add(other))?;
        }
        Some(Self { powers })
    }
}

/// The name of the unit, such as `W`, or the powers in it, such as `V/s`, `A^2` or `A/(V Hz)`.
impl fmt::Display for Unit {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if let Some((_, name)) = NAMED.iter().find(|(unit, _)| unit == self) {
            return f.write_str(name);
        }
        let factors = |sign: i16| {
            let powers = BASES.iter().zip(self.powers).map(|(base, power)| (base, i16::from(power) * sign));
            let factors = powers.filter(|(_, power)| *power > 0);
            factors.map(|(base, power)| if power == 1 { (*base).to_owned() } else { format!("{base}^{power}") }).collect::<Vec<_>>()
        };
        let (above, below) = (factors(1), factors(-1));
        let above = if above.is_empty() { "1".to_owned() } else { above.join(" ") };
        match &below[..] {
            [] => write!(f, "{above}"),
            [one] => write!(f, "{above}/{one}"),
            several => write!(f, "{above}/({})", several.join(" ")),
        }
    }
}

#[cfg(test)]
mod tests;
