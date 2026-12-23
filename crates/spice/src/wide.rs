//! Sums and products in double-double: about 32 digits, held as the sum of two `f64`.
//!
//! The error-free transformations are those of Dekker (1971) and Knuth (TAOCP volume 2, 4.2.2).
//! They hold for magnitudes between about 1e-275 and 1e299, and they depend on the order of the
//! operations: none may be fused or regrouped.

use siliconcraft_waveform::Complex;

/// `hi + lo`, where `lo` is at most the rounding error of `hi`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Wide<T> {
    pub hi: T,
    pub lo: T,
}

impl<T: Arithmetic> Wide<T> {
    pub const ZERO: Self = Self { hi: T::ZERO, lo: T::ZERO };

    pub const fn new(value: T) -> Self {
        Self { hi: value, lo: T::ZERO }
    }

    /// The exact sum of two numbers, by Knuth's method, which needs no ordering of the two.
    pub fn sum(a: T, b: T) -> Self {
        let hi = a.plus(b);
        let from_b = hi.minus(a);
        let lo = a.minus(hi.minus(from_b)).plus(b.minus(from_b));
        Self { hi, lo }
    }

    /// The exact sum when `a` is the larger in magnitude or its exponent is.
    fn ordered_sum(a: T, b: T) -> Self {
        let hi = a.plus(b);
        Self { hi, lo: b.minus(hi.minus(a)) }
    }

    pub fn plus(self, other: Self) -> Self {
        let high = Self::sum(self.hi, other.hi);
        let low = Self::sum(self.lo, other.lo);
        let partial = Self::ordered_sum(high.hi, high.lo.plus(low.hi));
        Self::ordered_sum(partial.hi, partial.lo.plus(low.lo))
    }

    pub fn minus(self, other: Self) -> Self {
        self.plus(Self { hi: T::ZERO.minus(other.hi), lo: T::ZERO.minus(other.lo) })
    }
}

/// `a * b` exactly, by Dekker's method. `f64::mul_add` would do it in one step, but is slow on
/// processors without that instruction.
fn product(a: f64, b: f64) -> Wide<f64> {
    /// 2^27 + 1: splits 53 bits into two halves whose products are exact.
    const SPLIT: f64 = 134_217_729.0;
    let halves = |value: f64| {
        let scaled = SPLIT * value;
        let high = scaled - (scaled - value);
        (high, value - high)
    };
    let hi = a * b;
    let ((a_high, a_low), (b_high, b_low)) = (halves(a), halves(b));
    let lo = ((a_high * b_high - hi) + a_high * b_low + a_low * b_high) + a_low * b_low;
    Wide { hi, lo }
}

/// What the solver needs of a number. Written as methods because `Complex` has no operators.
pub trait Arithmetic: Copy + std::fmt::Debug + PartialEq {
    const ZERO: Self;
    const ONE: Self;
    fn real(value: f64) -> Self;
    fn plus(self, other: Self) -> Self;
    fn minus(self, other: Self) -> Self;
    fn times(self, other: Self) -> Self;
    fn over(self, other: Self) -> Self;
    fn conjugate(self) -> Self;
    fn magnitude(self) -> f64;
    fn is_finite(self) -> bool;
    /// The product with a double-double, to about 31 digits.
    fn times_wide(self, other: Wide<Self>) -> Wide<Self>;
}

impl Arithmetic for f64 {
    const ZERO: Self = 0.0;
    const ONE: Self = 1.0;

    fn real(value: f64) -> Self {
        value
    }

    fn plus(self, other: Self) -> Self {
        self + other
    }

    fn minus(self, other: Self) -> Self {
        self - other
    }

    fn times(self, other: Self) -> Self {
        self * other
    }

    fn over(self, other: Self) -> Self {
        self / other
    }

    fn conjugate(self) -> Self {
        self
    }

    fn magnitude(self) -> f64 {
        self.abs()
    }

    fn is_finite(self) -> bool {
        Self::is_finite(self)
    }

    fn times_wide(self, other: Wide<Self>) -> Wide<Self> {
        let high = product(self, other.hi);
        Wide::ordered_sum(high.hi, high.lo + self * other.lo)
    }
}

impl Arithmetic for Complex {
    const ZERO: Self = Self { re: 0.0, im: 0.0 };
    const ONE: Self = Self { re: 1.0, im: 0.0 };

    fn real(value: f64) -> Self {
        Self { re: value, im: 0.0 }
    }

    fn plus(self, other: Self) -> Self {
        Self { re: self.re + other.re, im: self.im + other.im }
    }

    fn minus(self, other: Self) -> Self {
        Self { re: self.re - other.re, im: self.im - other.im }
    }

    fn times(self, other: Self) -> Self {
        Self { re: self.re * other.re - self.im * other.im, im: self.re * other.im + self.im * other.re }
    }

    /// Smith's method (1962), which does not square the divisor and so cannot overflow early.
    fn over(self, other: Self) -> Self {
        if other.re.abs() >= other.im.abs() {
            let ratio = other.im / other.re;
            let divisor = other.re + other.im * ratio;
            Self { re: (self.re + self.im * ratio) / divisor, im: (self.im - self.re * ratio) / divisor }
        } else {
            let ratio = other.re / other.im;
            let divisor = other.re * ratio + other.im;
            Self { re: (self.re * ratio + self.im) / divisor, im: (self.im * ratio - self.re) / divisor }
        }
    }

    fn conjugate(self) -> Self {
        Self { re: self.re, im: -self.im }
    }

    fn magnitude(self) -> f64 {
        self.re.hypot(self.im)
    }

    fn is_finite(self) -> bool {
        self.re.is_finite() && self.im.is_finite()
    }

    fn times_wide(self, other: Wide<Self>) -> Wide<Self> {
        let re = Wide { hi: other.hi.re, lo: other.lo.re };
        let im = Wide { hi: other.hi.im, lo: other.lo.im };
        let real = self.re.times_wide(re).minus(self.im.times_wide(im));
        let imaginary = self.re.times_wide(im).plus(self.im.times_wide(re));
        Wide { hi: Self { re: real.hi, im: imaginary.hi }, lo: Self { re: real.lo, im: imaginary.lo } }
    }
}

#[cfg(test)]
mod tests;
