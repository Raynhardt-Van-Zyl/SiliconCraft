//! Calculations with real and complex numbers. What has no value gives a NaN or an infinity, which the caller refuses.

use crate::Complex;
use crate::expression::{Function, Operator};

pub(super) fn real(value: f64) -> Complex {
    Complex { re: value, im: 0.0 }
}

pub(super) fn is_finite(value: Complex) -> bool {
    value.re.is_finite() && value.im.is_finite()
}

pub(super) fn real_operation(operator: Operator, a: f64, b: f64) -> f64 {
    match operator {
        Operator::Add => a + b,
        Operator::Subtract => a - b,
        Operator::Multiply => a * b,
        Operator::Divide => a / b,
        Operator::Power => a.powf(b),
    }
}

pub(super) fn complex_operation(operator: Operator, a: Complex, b: Complex) -> Complex {
    match operator {
        Operator::Add => Complex { re: a.re + b.re, im: a.im + b.im },
        Operator::Subtract => Complex { re: a.re - b.re, im: a.im - b.im },
        Operator::Multiply => Complex { re: a.re * b.re - a.im * b.im, im: a.re * b.im + a.im * b.re },
        Operator::Divide => divide(a, b),
        // The plan refuses powers of complex numbers.
        Operator::Power => real(f64::NAN),
    }
}

/// `a / b` by the textbook formula, on numbers that are brought near 1 first: the square of the denominator would leave
/// the range long before the quotient does.
fn divide(a: Complex, b: Complex) -> Complex {
    if b.im == 0.0 {
        return Complex { re: a.re / b.re, im: a.im / b.re };
    }
    let ((a, exponent_a), (b, exponent_b)) = (near_one(a), near_one(b));
    let square = b.re * b.re + b.im * b.im;
    let quotient = Complex { re: (a.re * b.re + a.im * b.im) / square, im: (a.im * b.re - a.re * b.im) / square };
    scaled(quotient, exponent_a - exponent_b)
}

/// A number times a power of two, and the power that undoes it. This is exact unless a part is far smaller than the other.
fn near_one(value: Complex) -> (Complex, i32) {
    let largest = value.re.abs().max(value.im.abs());
    if largest == 0.0 {
        return (value, 0);
    }
    let exponent = largest.log2().floor() as i32;
    (scaled(value, -exponent), exponent)
}

fn scaled(value: Complex, exponent: i32) -> Complex {
    // One power of two has a range of 2^-1022 to 2^1023, so a larger step is taken in parts.
    const STEP: i32 = 1000;
    let power = |exponent: i32| f64::from_bits(((1023 + i64::from(exponent)) as u64) << 52);
    let mut left = exponent;
    let mut value = value;
    while left != 0 {
        let step = left.clamp(-STEP, STEP);
        value = Complex { re: value.re * power(step), im: value.im * power(step) };
        left -= step;
    }
    value
}

/// The value of a function of one sample, or two for `min` and `max`. `b` is ignored by the others.
pub(super) fn call(function: Function, a: Complex, b: Complex) -> Complex {
    // The plan gives real numbers to every function that needs them, so their other part is zero.
    let result = match function {
        Function::Abs => magnitude(a),
        Function::Re => a.re,
        Function::Im => a.im,
        Function::PhaseDeg | Function::UnwrappedPhaseDeg => phase_deg(a),
        Function::Db10 => 10.0 * a.re.log10(),
        Function::Db20 => 20.0 * magnitude(a).log10(),
        Function::Sqrt => a.re.sqrt(),
        Function::Exp => a.re.exp(),
        Function::Ln => a.re.ln(),
        Function::Log10 => a.re.log10(),
        Function::Min => a.re.min(b.re),
        Function::Max => a.re.max(b.re),
        // These need more than one sample.
        Function::Deriv | Function::Integ => f64::NAN,
    };
    real(result)
}

/// Does not overflow unless the magnitude itself does.
fn magnitude(value: Complex) -> f64 {
    value.re.hypot(value.im)
}

fn phase_deg(value: Complex) -> f64 {
    if value.re == 0.0 && value.im == 0.0 {
        return f64::NAN;
    }
    // Adding zero turns -0 into 0, which has the phase 0 and not -0. What is just below the negative axis rounds to -180,
    // which is 180.
    let degrees = (value.im + 0.0).atan2(value.re).to_degrees();
    if degrees <= -180.0 { 180.0 } else { degrees }
}
