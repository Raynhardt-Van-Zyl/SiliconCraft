use proptest::prelude::*;

use super::*;
use crate::testing::{objective, refusal, study, variable};
use crate::{Goal, Objective};

fn sum() -> Vec<Objective> {
    vec![objective("sum", Goal::Minimise, 1.0)]
}

fn add(values: &[f64]) -> Result<Vec<f64>> {
    Ok(vec![values.iter().sum()])
}

fn unused(_: &[f64]) -> Result<Vec<f64>> {
    panic!("evaluated a point of a refused sweep")
}

/// The values a one-variable sweep takes.
fn values(min: f64, max: f64, steps: u32) -> Result<Vec<f64>> {
    let points = sweep(&study(&[variable("x", min, max)], &sum(), 1000), &[steps], &mut |_| Ok(vec![0.0]))?;
    Ok(points.into_iter().map(|point| point.values[0]).collect())
}

#[test]
fn points_cover_every_combination_with_the_last_variable_fastest() -> Result<()> {
    let three = study(&[variable("a", 0.0, 2.0), variable("fixed", 7.0, 7.0), variable("b", -1.0, 1.0)], &sum(), 6);
    let points = sweep(&three, &[3, 5, 2], &mut add)?;
    let expected = [[0.0, 7.0, -1.0], [0.0, 7.0, 1.0], [1.0, 7.0, -1.0], [1.0, 7.0, 1.0], [2.0, 7.0, -1.0], [2.0, 7.0, 1.0]];
    assert_eq!(points.iter().map(|point| point.values.as_slice()).collect::<Vec<_>>(), expected);
    assert_eq!(points.iter().map(|point| point.objectives[0]).collect::<Vec<_>>(), [6.0, 8.0, 7.0, 9.0, 8.0, 10.0]);
    Ok(())
}

#[test]
fn two_steps_give_the_corners() -> Result<()> {
    let corners = sweep(&study(&[variable("vdd", 1.62, 1.98), variable("t", -40.0, 125.0)], &sum(), 4), &[2, 2], &mut add)?;
    let expected = [[1.62, -40.0], [1.62, 125.0], [1.98, -40.0], [1.98, 125.0]];
    assert_eq!(corners.iter().map(|point| point.values.as_slice()).collect::<Vec<_>>(), expected);
    Ok(())
}

#[test]
fn values_are_evenly_spaced_with_exact_ends() -> Result<()> {
    assert_eq!(values(0.0, 1.0, 11)?, (0..=10).map(|step| f64::from(step) / 10.0).collect::<Vec<_>>());
    assert_eq!(values(-3.0, 3.0, 7)?, [-3.0, -2.0, -1.0, 0.0, 1.0, 2.0, 3.0]);
    // The width rounds to 1, so adding it to the minimum would turn this maximum into 0.
    assert_eq!(values(-1.0, 1e-17, 2)?, [-1.0, 1e-17]);
    Ok(())
}

#[test]
fn bounds_at_the_ends_of_the_number_range_stay_exact_and_finite() -> Result<()> {
    assert_eq!(values(-f64::MAX, f64::MAX, 3)?, [-f64::MAX, 0.0, f64::MAX]);
    let wide = values(-f64::MAX, f64::MAX, 1000)?;
    assert!(wide.windows(2).all(|pair| pair[0] < pair[1]) && wide.iter().all(|value| value.is_finite()));
    // The width is finite here, but not its product with the step count.
    assert_eq!(values(0.0, f64::MAX, 5)?[4], f64::MAX);
    let smallest = f64::from_bits(1);
    assert_eq!(values(0.0, 3.0 * smallest, 4)?, [0.0, smallest, 2.0 * smallest, 3.0 * smallest]);
    assert_eq!(values(smallest, f64::MAX, 2)?, [smallest, f64::MAX]);
    Ok(())
}

#[test]
fn step_counts_that_cannot_include_both_bounds_are_refused() -> Result<()> {
    let pair = study(&[variable("w", 0.0, 1.0), variable("l", 2.0, 2.0)], &sum(), 100);
    assert!(refusal(sweep(&pair, &[0, 1], &mut unused)).contains("variable \"w\" has zero steps"));
    assert!(refusal(sweep(&pair, &[2, 0], &mut unused)).contains("variable \"l\" has zero steps"));
    assert!(refusal(sweep(&pair, &[1, 1], &mut unused)).contains("variable \"w\" needs at least two steps"));
    assert!(refusal(sweep(&pair, &[2], &mut unused)).contains("1 step counts for 2 variables"));
    assert!(refusal(sweep(&study(&[], &sum(), 100), &[], &mut unused)).contains("no variables"));
    for steps in [1, u32::MAX] {
        assert_eq!(sweep(&pair, &[2, steps], &mut add)?.len(), 2);
    }

    let above_one = 1.0 + f64::EPSILON;
    assert_eq!(values(1.0, above_one, 2)?, [1.0, above_one]);
    assert!(refusal(values(1.0, above_one, 3)).contains("variable \"x\" has no 3 different evenly spaced values"));
    Ok(())
}

#[test]
fn too_many_points_are_refused_before_any_evaluation() -> Result<()> {
    let square = |limit| study(&[variable("a", 0.0, 1.0), variable("b", 0.0, 1.0)], &sum(), limit);
    assert_eq!(sweep(&square(12), &[3, 4], &mut add)?.len(), 12);
    assert!(refusal(sweep(&square(11), &[3, 4], &mut unused)).contains("at least 12 evaluations, more than max_evaluations = 11"));
    assert!(refusal(sweep(&square(0), &[2, 2], &mut unused)).contains("max_evaluations = 0"));
    assert!(refusal(sweep(&square(u32::MAX), &[u32::MAX, u32::MAX], &mut unused)).contains("max_evaluations = 4294967295"));
    assert!(refusal(sweep(&square(u32::MAX), &[u32::MAX, 1 << 20], &mut unused)).contains("max_evaluations"));
    assert!(refusal(sweep(&square(u32::MAX), &[1025, 1024], &mut unused)).contains("1049600 results are more than the limit of 1048576"));

    // A million points of 60 values and 5 measurements each.
    let variables: Vec<_> = (0..60).map(|index| variable(&index.to_string(), 0.0, if index < 20 { 1.0 } else { 0.0 })).collect();
    let objectives: Vec<_> = (0..5).map(|index| objective(&index.to_string(), Goal::Minimise, 1.0)).collect();
    let wide = refusal(sweep(&study(&variables, &objectives, u32::MAX), &[2; 60], &mut unused));
    assert!(wide.contains("1048576 results hold 68157440 numbers, more than the limit of 67108864"), "{wide}");

    let variables: Vec<_> = (0..4096).map(|index| variable(&index.to_string(), 0.0, 1.0)).collect();
    assert!(refusal(sweep(&study(&variables, &sum(), u32::MAX), &[u32::MAX; 4096], &mut unused)).contains("max_evaluations"));
    Ok(())
}

#[test]
fn a_refused_evaluation_stops_the_sweep_and_names_the_point() {
    let line = study(&[variable("vdd", 0.0, 1.0)], &sum(), 5);
    let mut calls = 0;
    let result = sweep(&line, &[5], &mut |values| {
        calls += 1;
        if values[0] == 0.5 { Err(Refusal::unsupported("simulator", "no convergence")) } else { add(values) }
    });
    assert_eq!(result, Err(Refusal::unsupported("simulator", "no convergence (evaluation 3 at \"vdd\" = 0.5)")));
    assert_eq!(calls, 3);
}

fn finite() -> impl Strategy<Value = f64> {
    prop_oneof![any::<u64>().prop_map(f64::from_bits).prop_filter("finite", |value| value.is_finite()), -10.0..10.0]
}

proptest! {
    /// Any finite bounds, from subnormal to the largest numbers: fractions never leave the bounds
    /// or change order.
    #[test]
    fn interpolation_is_bounded_and_monotonic(a in finite(), b in finite(), part in 0.0..=1.0, other in 0.0..=1.0) {
        let range = variable("x", a.min(b), a.max(b));
        let [low, high] = [f64::min(part, other), f64::max(part, other)].map(|part| interpolate(&range, part, 1.0));
        prop_assert!(range.min <= low && low <= high && high <= range.max, "{low:?} {high:?}");
        prop_assert_eq!([interpolate(&range, 0.0, 1.0).to_bits(), interpolate(&range, 1.0, 1.0).to_bits()], [range.min.to_bits(), range.max.to_bits()]);
    }

    /// Mixed-radix digits of the point number give the same grid as the nested loops.
    #[test]
    fn points_match_a_mixed_radix_model(steps in prop::collection::vec(1_u32..5, 1..5), limit in 0_u32..300) {
        let variables: Vec<_> = steps.iter().enumerate().map(|(index, &steps)| variable(&index.to_string(), 0.0, f64::from(steps - 1))).collect();
        let grid = study(&variables, &sum(), limit);
        let count: u32 = steps.iter().product();
        let mut calls = 0;
        let result = sweep(&grid, &steps, &mut |values| {
            calls += 1;
            add(values)
        });
        if count > limit {
            prop_assert!(result.is_err());
            prop_assert_eq!(calls, 0);
            return Ok(());
        }
        let points = result?;
        prop_assert_eq!((points.len(), calls), (count as usize, count));
        for (mut number, point) in (0_u32..).zip(&points) {
            let mut expected = vec![0.0; steps.len()];
            for (digit, &radix) in expected.iter_mut().zip(&steps).rev() {
                *digit = f64::from(number % radix);
                number /= radix;
            }
            prop_assert_eq!(&point.values, &expected);
            prop_assert_eq!(&point.objectives, &vec![expected.iter().sum::<f64>()]);
        }
    }
}
