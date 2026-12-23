//! Repeated evaluation with reproducible seeds.

use crate::check::{check_measured, check_objectives, check_storage, with_context};
use crate::random::SplitMix64;
use crate::{Objective, Refusal, Result};

#[cfg(test)]
mod tests;

/// One Monte Carlo run.
#[derive(Debug, Clone, PartialEq)]
pub struct Run {
    /// The seed this run received. Evaluating with it again repeats the run on its own.
    pub seed: u64,
    /// One measured value per objective, in the order they were declared.
    pub objectives: Vec<f64>,
}

/// Evaluate `runs` times, each with its own seed, and return the results in run order.
///
/// This function only hands out seeds. **Drawing process and mismatch variation from the PDK's
/// distributions is the caller's job:** the closure must derive every random quantity of a run from
/// the seed it receives. The goals and weights of `objectives` do not affect the result.
///
/// Run seeds depend on `seed` and the run's position, so a longer study starts with the same runs as
/// a shorter one. Seeds within a study all differ. Two studies share no run seed if their `seed`s
/// are different and less than 2^42 apart, so consecutive numbers are safe choices.
///
/// Refused before anything is evaluated: zero runs, more than 2^20 runs, and results with more than
/// 2^26 numbers in all. An evaluation that is refused or returns a wrong result stops the study, and
/// earlier results are dropped.
pub fn monte_carlo(objectives: &[Objective], runs: u32, seed: u64, evaluate: &mut dyn FnMut(u64) -> Result<Vec<f64>>) -> Result<Vec<Run>> {
    const WHAT: &str = "optimisation::monte_carlo";
    check_objectives(WHAT, objectives)?;
    if runs == 0 {
        return Err(Refusal::invalid(WHAT, "zero runs give no result"));
    }
    check_storage(WHAT, u64::from(runs), objectives.len())?;
    let mut seeds = SplitMix64::new(seed);
    (1..=runs)
        .map(|run| {
            let seed = seeds.next();
            let context = || format!("run {run} with seed {seed}");
            let measured = evaluate(seed).map_err(|refusal| with_context(refusal, &context()))?;
            check_measured(WHAT, objectives, &measured, context)?;
            Ok(Run { seed, objectives: measured })
        })
        .collect()
}
