//! Full-factorial sweeps.

use crate::check::{check_has_variables, check_storage, check_study, evaluate_point};
use crate::{Evaluation, Refusal, Result, Study, Variable};

#[cfg(test)]
mod tests;

/// Evaluate every combination of evenly spaced values.
///
/// `steps` has one entry per variable: how many values that variable takes, counting both bounds.
/// Two steps give the bounds alone, so two steps for every variable give the corners. The first
/// value is `min` and the last is `max` exactly, and values in between increase strictly. A
/// variable with `min == max` takes that single value whatever its steps are.
///
/// Points come in the order of nested loops over the variables, with the last variable changing
/// fastest.
///
/// Refused before anything is evaluated:
/// - zero steps, and one step for a variable whose bounds differ;
/// - so many steps that two neighbouring values would round to the same `f64`;
/// - more points than [`Study::max_evaluations`];
/// - more than 2^20 points, or results with more than 2^26 numbers in all.
///
/// An evaluation that is refused or returns a wrong result stops the sweep, and earlier results are
/// dropped.
pub fn sweep(study: &Study, steps: &[u32], evaluate: &mut dyn FnMut(&[f64]) -> Result<Vec<f64>>) -> Result<Vec<Evaluation>> {
    const WHAT: &str = "optimisation::sweep";
    check_study(WHAT, study)?;
    check_has_variables(WHAT, study)?;
    if steps.len() != study.variables.len() {
        return Err(Refusal::invalid(WHAT, format!("{} step counts for {} variables", steps.len(), study.variables.len())));
    }
    for (Variable { name, min, max }, &steps) in study.variables.iter().zip(steps) {
        if steps == 0 {
            return Err(Refusal::invalid(WHAT, format!("variable {name:?} has zero steps")));
        }
        if steps == 1 && min < max {
            return Err(Refusal::invalid(WHAT, format!("variable {name:?} needs at least two steps to include both of its bounds")));
        }
    }
    let mut points = 1;
    for (variable, &steps) in study.variables.iter().zip(steps) {
        // Both factors fit u32, because a larger product is refused at once.
        points *= if variable.min < variable.max { u64::from(steps) } else { 1 };
        if points > u64::from(study.max_evaluations) {
            let limit = study.max_evaluations;
            return Err(Refusal::invalid(WHAT, format!("the sweep needs at least {points} evaluations, more than max_evaluations = {limit}")));
        }
    }
    check_storage(WHAT, points, study.variables.len() + study.objectives.len())?;
    let axes = study.variables.iter().zip(steps).map(|(variable, &steps)| axis(WHAT, variable, steps)).collect::<Result<Vec<_>>>()?;

    let mut evaluations = Vec::new();
    let mut position = vec![0; axes.len()];
    loop {
        let values = axes.iter().zip(&position).map(|(axis, &index)| axis[index]).collect();
        evaluations.push(evaluate_point(WHAT, study, evaluations.len() as u64 + 1, values, evaluate)?);
        let Some(advanced) = (0..axes.len()).rev().find(|&variable| position[variable] + 1 < axes[variable].len()) else {
            return Ok(evaluations);
        };
        position[advanced] += 1;
        position[advanced + 1..].fill(0);
    }
}

/// The values one variable takes.
fn axis(what: &'static str, variable: &Variable, steps: u32) -> Result<Vec<f64>> {
    if variable.min == variable.max {
        return Ok(vec![variable.min]);
    }
    let last = f64::from(steps - 1);
    let values: Vec<f64> = (0..steps).map(|step| interpolate(variable, f64::from(step), last)).collect();
    if values.windows(2).any(|pair| pair[0] >= pair[1]) {
        let Variable { name, min, max } = variable;
        return Err(Refusal::invalid(what, format!("variable {name:?} has no {steps} different evenly spaced values from {min:?} to {max:?}")));
    }
    Ok(values)
}

/// The value `part / whole` of the way from the variable's minimum to its maximum, for
/// `0 <= part <= whole < 2^32` and a positive `whole`.
///
/// The ends are exact. Every operation rounds monotonically, so a larger part never gives a smaller
/// value, and the result stays within the bounds.
pub(crate) fn interpolate(variable: &Variable, part: f64, whole: f64) -> f64 {
    let &Variable { min, max, .. } = variable;
    if part == 0.0 {
        return min;
    }
    if part == whole {
        return max;
    }
    // Bounds near the ends of the f64 range would overflow. Scaling by a power of two avoids that,
    // and only rounds values too small to matter next to such bounds.
    const SHRINK: f64 = 1.0 / (1_u128 << 64) as f64;
    let scale = if ((max - min) * whole).is_finite() { 1.0 } else { SHRINK };
    let value = (min * scale + (max * scale - min * scale) * part / whole) / scale;
    // `f64::clamp` leaves the sign of a zero open.
    if value < min {
        min
    } else if value > max {
        max
    } else {
        value
    }
}
