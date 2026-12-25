//! Exact numbers of any size that a netlist can have.

use std::cmp::Ordering;

use siliconcraft_netlist::parse_spice_number;

/// Numbers are held as limbs of 18 decimal digits, the lowest first.
const LIMB: u128 = 1_000_000_000_000_000_000;
const DIGITS: usize = 18;
/// The limbs of a number: two after the point and two before it. So every decimal of [`parse_spice_number`], with at
/// most 36 digits and at most 36 of them after the point, is one.
const LIMBS: usize = 4;
/// The limbs after the point.
const FRACTION: usize = 2;
/// The limbs of a sum. A product with a multiplier is below 10^72 and has 36 places, so it fits in six. The last one is
/// room for 10^18 of them.
const SUM_LIMBS: usize = LIMBS + FRACTION + 1;

/// An exact number: a multiple of 10^-36 that is below 10^36 either way.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Number {
    /// Never set for 0.
    negative: bool,
    magnitude: [u64; LIMBS],
}

impl Number {
    pub(crate) const ZERO: Self = Self { negative: false, magnitude: [0; LIMBS] };
    pub(crate) const ONE: Self = Self { negative: false, magnitude: [0, 0, 1, 0] };

    /// The number that a canonical decimal of [`parse_spice_number`] is, or nothing if it does not fit. No other text may
    /// be given.
    pub(crate) fn read(decimal: &str) -> Option<Self> {
        let (negative, digits) = decimal.strip_prefix('-').map_or((false, decimal), |digits| (true, digits));
        let (whole, fraction) = digits.split_once('.').unwrap_or((digits, ""));
        const HALF: usize = FRACTION * DIGITS;
        if whole.len() > HALF || fraction.len() > HALF {
            return None;
        }
        let digits = format!("{whole:0>HALF$}{fraction:0<HALF$}");
        let mut magnitude = [0; LIMBS];
        for (limb, end) in magnitude.iter_mut().zip((1..=LIMBS).rev()) {
            *limb = digits.get((end - 1) * DIGITS..end * DIGITS)?.parse().ok()?;
        }
        Some(Self { negative: negative && magnitude != [0; LIMBS], magnitude })
    }

    /// The decimal that [`parse_spice_number`] gives for this number, if it has at most 36 digits.
    pub(crate) fn decimal(self) -> Option<String> {
        let [low, high, ones, more] = self.magnitude;
        let text = format!("{more:018}{ones:018}.{high:018}{low:018}");
        let text = text.trim_start_matches('0').trim_end_matches('0').trim_end_matches('.');
        let (sign, zero) = (if self.negative { "-" } else { "" }, if text.is_empty() || text.starts_with('.') { "0" } else { "" });
        let text = format!("{sign}{zero}{text}");
        (parse_spice_number(&text).as_ref() == Ok(&text)).then_some(text)
    }

    /// A whole number below 10^18, or nothing for any other number.
    pub(crate) fn whole(self) -> Option<u64> {
        match self {
            Self { negative: false, magnitude: [0, 0, ones, 0] } => Some(ones),
            _ => None,
        }
    }

    pub(crate) fn from_whole(value: u64) -> Self {
        let (ones, more) = split(u128::from(value));
        Self { negative: false, magnitude: [0, 0, ones, more as u64] }
    }

    /// The exact quotient, or nothing if it needs more places than a number has or the divisor is 0.
    pub(crate) fn divided_by(self, divisor: u64) -> Option<Self> {
        let divisor = u128::from(divisor);
        let (mut quotient, mut rest) = ([0; LIMBS], 0);
        for (quotient, limb) in quotient.iter_mut().zip(self.magnitude).rev() {
            // The rest is less than the divisor, so this is below 2^64 * 10^18, and the quotient is less than one limb.
            let part = rest * LIMB + u128::from(limb);
            *quotient = part.checked_div(divisor)? as u64;
            rest = part % divisor;
        }
        (rest == 0).then_some(Self { negative: self.negative, magnitude: quotient })
    }

    pub(crate) fn is_positive(self) -> bool {
        self > Self::ZERO
    }

    pub(crate) fn is_whole(self) -> bool {
        self.magnitude[..FRACTION] == [0; FRACTION]
    }

    /// Whether this is within `ppm` millionths of `reference` from it, for a `ppm` below 1,000,000. Both sides of the
    /// inequality are whole multiples of 10^-42 and are compared as they are, so nothing is rounded.
    pub(crate) fn is_within(self, reference: Self, ppm: u32) -> bool {
        if self.negative != reference.negative {
            // The distance is at least that from 0 to `reference`, and the tolerance is less.
            return false;
        }
        let is_below = self.magnitude.iter().rev().lt(reference.magnitude.iter().rev());
        let (low, high) = if is_below { (self, reference) } else { (reference, self) };
        let (distance, allowed) = (times(subtract(high.magnitude, low.magnitude), 1_000_000), times(reference.magnitude, ppm));
        distance.iter().rev().le(allowed.iter().rev())
    }
}

impl Ord for Number {
    fn cmp(&self, other: &Self) -> Ordering {
        let magnitudes = |a: &Self, b: &Self| a.magnitude.iter().rev().cmp(b.magnitude.iter().rev());
        match (self.negative, other.negative) {
            (false, false) => magnitudes(self, other),
            (true, true) => magnitudes(other, self),
            (true, false) => Ordering::Less,
            (false, true) => Ordering::Greater,
        }
    }
}

impl PartialOrd for Number {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

/// The limb that a value leaves, and what is carried to the next.
fn split(value: u128) -> (u64, u128) {
    ((value % LIMB) as u64, value / LIMB)
}

/// `high - low`, which is not negative.
fn subtract<const N: usize>(high: [u64; N], low: [u64; N]) -> [u64; N] {
    let mut borrow = 0;
    let mut difference = [0; N];
    for ((difference, high), low) in difference.iter_mut().zip(high).zip(low) {
        let (limb, carry) = split(LIMB + u128::from(high) - u128::from(low) - borrow);
        (*difference, borrow) = (limb, 1 - carry);
    }
    difference
}

/// The product with a small factor, in one limb more.
fn times(magnitude: [u64; LIMBS], factor: u32) -> [u64; LIMBS + 1] {
    let mut carry = 0;
    let mut product = [0; LIMBS + 1];
    for (place, limb) in product.iter_mut().enumerate() {
        let term = magnitude.get(place).map_or(0, |&limb| u128::from(limb) * u128::from(factor));
        (*limb, carry) = split(term + carry);
    }
    product
}

/// An exact sum of products. It has no limit that a circuit could reach, so the order of the terms does not matter.
#[derive(Debug, Default)]
pub(crate) struct Sum {
    positive: [u64; SUM_LIMBS],
    negative: [u64; SUM_LIMBS],
}

impl Sum {
    /// Add `value` as often as `copies` says, which is whole and positive.
    pub(crate) fn add(&mut self, value: Number, copies: Number) {
        let sum = if value.negative { &mut self.negative } else { &mut self.positive };
        for (shift, &factor) in copies.magnitude[FRACTION..].iter().enumerate() {
            let mut carry = 0;
            for (place, limb) in sum[shift..].iter_mut().enumerate() {
                let term = value.magnitude.get(place).map_or(0, |&limb| u128::from(limb) * u128::from(factor));
                (*limb, carry) = split(u128::from(*limb) + term + carry);
            }
        }
    }

    /// The canonical decimal of the sum, if [`parse_spice_number`] reads it.
    pub(crate) fn decimal(self) -> Option<String> {
        let Self { positive, negative } = self;
        let is_negative = positive.iter().rev().lt(negative.iter().rev());
        let difference = if is_negative { subtract(negative, positive) } else { subtract(positive, negative) };
        let [low, high, ones, more, beyond @ ..] = difference;
        if beyond != [0; SUM_LIMBS - LIMBS] {
            return None;
        }
        Number { negative: is_negative, magnitude: [low, high, ones, more] }.decimal()
    }
}

#[cfg(test)]
mod tests;
