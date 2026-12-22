use std::collections::BTreeSet;

use super::*;
use crate::Goal;
use crate::testing::{objective, refusal};

fn offset() -> Vec<Objective> {
    vec![objective("offset", Goal::Minimise, 1.0)]
}

/// Stand-in for a simulation: a value in [0, 1) that depends on the seed alone.
fn draw(seed: u64) -> Result<Vec<f64>> {
    Ok(vec![SplitMix64::new(seed).unit()])
}

#[test]
fn runs_come_back_in_order_with_the_seed_that_produced_them() -> Result<()> {
    let mut received = Vec::new();
    let runs = monte_carlo(&offset(), 1000, 9, &mut |seed| {
        received.push(seed);
        draw(seed)
    })?;
    assert_eq!(runs.iter().map(|run| run.seed).collect::<Vec<_>>(), received);
    assert_eq!(received.iter().collect::<BTreeSet<_>>().len(), 1000);
    for run in &runs {
        assert_eq!(run.objectives, draw(run.seed)?);
    }
    let mean = runs.iter().map(|run| run.objectives[0]).sum::<f64>() / 1000.0;
    assert!((mean - 0.5).abs() < 0.05, "{mean}");

    assert_eq!(monte_carlo(&offset(), 1000, 9, &mut draw)?, runs);
    assert_eq!(monte_carlo(&offset(), 10, 9, &mut draw)?, runs[..10]);
    assert_ne!(monte_carlo(&offset(), 1000, 10, &mut draw)?, runs);
    Ok(())
}

/// Run `i` of seed `s` and run `j` of seed `t` match only if `s - t` is `j - i` steps of the
/// generator's counter, so the smallest distance the counter covers bounds how close they can be.
#[test]
fn nearby_study_seeds_share_no_run_seed() {
    let step = 0x9E37_79B9_7F4A_7C15_u64;
    let closest = (1..=1_u64 << 20).map(|runs| step.wrapping_mul(runs)).map(|gap| gap.min(gap.wrapping_neg())).min();
    assert!(closest > Some(1 << 42), "{closest:?}");
}

#[test]
fn run_counts_outside_the_limits_are_refused_before_any_run() {
    let unused = &mut |_| -> Result<Vec<f64>> { panic!("ran") };
    assert!(refusal(monte_carlo(&offset(), 0, 1, unused)).contains("zero runs"));
    assert!(refusal(monte_carlo(&offset(), (1 << 20) + 1, 1, unused)).contains("1048577 results are more than the limit of 1048576"));
    assert!(refusal(monte_carlo(&offset(), u32::MAX, 1, unused)).contains("more than the limit"));
    let many: Vec<_> = (0..65).map(|index| objective(&index.to_string(), Goal::Minimise, 1.0)).collect();
    assert!(refusal(monte_carlo(&many, 1 << 20, 1, unused)).contains("68157440 numbers, more than the limit of 67108864"));
}

#[test]
fn a_refused_run_stops_the_study_and_names_its_seed() {
    let mut calls = 0;
    let result = monte_carlo(&offset(), 10, 0, &mut |seed| {
        calls += 1;
        if calls == 3 { Err(Refusal::unsupported("simulator", "no convergence")) } else { draw(seed) }
    });
    assert_eq!(result, Err(Refusal::unsupported("simulator", "no convergence (run 3 with seed 487617019471545679)")));
    assert_eq!(calls, 3);
}
