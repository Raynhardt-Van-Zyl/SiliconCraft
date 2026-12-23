use proptest::prelude::*;

use super::*;

/// The exact value of a double-double of whole numbers.
fn exact(value: Wide<f64>) -> i128 {
    value.hi as i128 + value.lo as i128
}

/// A whole number of up to 53 bits, small and large ones alike.
fn whole() -> impl Strategy<Value = i64> {
    (-(1i64 << 53)..=1 << 53, 0u32..53).prop_map(|(value, shift)| value >> shift)
}

/// A double-double of whole numbers of up to 93 bits, and its exact value.
fn wide_whole() -> impl Strategy<Value = (Wide<f64>, i128)> {
    (whole(), whole()).prop_map(|(high, low)| {
        let value = i128::from(high) * (1 << 40) + i128::from(low >> 14);
        let hi = value as f64;
        (Wide { hi, lo: (value - hi as i128) as f64 }, value)
    })
}

proptest! {
    #[test]
    fn sums_and_products_of_two_numbers_are_exact(a in whole(), b in whole()) {
        prop_assert_eq!(exact(Wide::sum(a as f64, b as f64)), i128::from(a) + i128::from(b));
        prop_assert_eq!(exact(product(a as f64, b as f64)), i128::from(a) * i128::from(b));
    }

    /// Relative to the result, also when nearly everything cancels.
    #[test]
    fn sums_keep_31_digits_under_cancellation((a, exact_a) in wide_whole(), (b, exact_b) in wide_whole(), near in -9i64..=9) {
        for (b, exact_b) in [(b, exact_b), (Wide::ZERO.minus(a).plus(Wide::new(near as f64)), i128::from(near) - exact_a)] {
            let sum = exact_a + exact_b;
            prop_assert!((exact(a.plus(b)) - sum).abs() <= sum.abs() >> 103);
            let difference = exact_a - exact_b;
            prop_assert!((exact(a.minus(b)) - difference).abs() <= difference.abs() >> 103);
        }
    }

    #[test]
    fn products_with_a_double_double_keep_31_digits(factor in -(1i64 << 30)..1 << 30, (b, exact_b) in wide_whole()) {
        let product = i128::from(factor) * exact_b;
        prop_assert!((exact((factor as f64).times_wide(b)) - product).abs() <= product.abs() >> 102);
    }

    #[test]
    fn complex_numbers_follow_the_real_and_imaginary_parts(a in whole(), b in whole(), c in whole(), d in whole()) {
        let [a, b, c, d] = [a, b, c, d].map(|value| value >> 27);
        let (left, right) = (Complex { re: a as f64, im: b as f64 }, Complex { re: c as f64, im: d as f64 });
        let expected = Complex { re: (a * c - b * d) as f64, im: (a * d + b * c) as f64 };
        prop_assert_eq!(left.times(right), expected);
        let wide = left.times_wide(Wide::new(right));
        prop_assert_eq!((wide.hi, wide.lo), (expected, Complex::ZERO));
        if right != Complex::ZERO {
            prop_assert!(expected.over(right).minus(left).magnitude() <= 1e-14 * left.magnitude());
        }
    }
}

#[test]
fn division_survives_large_and_small_parts() {
    let large = Complex { re: 1e200, im: 1e200 };
    assert_eq!(large.over(large), Complex::ONE);
    let turned = Complex { re: 1e-200, im: 3e200 };
    assert_eq!(turned.over(turned), Complex::ONE);
}
