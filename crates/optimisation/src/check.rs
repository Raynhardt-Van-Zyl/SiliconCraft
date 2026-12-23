//! Checks on studies and on what an evaluation returns.

use std::collections::BTreeSet;

use crate::{Evaluation, Goal, Objective, Refusal, Result, Study, Variable};

#[cfg(test)]
mod tests;

/// The most variables, and the most objectives, one study may have.
const MAX_ITEMS: usize = 4096;
/// The most results one call may hold, which keeps their memory below about 1 GiB together with
/// [`MAX_NUMBERS`].
const MAX_RESULTS: u64 = 1 << 20;
/// The most numbers one call may hold in its results.
const MAX_NUMBERS: u64 = 1 << 26;
/// The most variables a refusal lists for one point.
const LISTED_VARIABLES: usize = 16;

pub(crate) fn check_study(what: &'static str, study: &Study) -> Result<()> {
    check_names(what, "variable", study.variables.iter().map(|variable| &variable.name))?;
    for Variable { name, min, max } in &study.variables {
        if !min.is_finite() || !max.is_finite() {
            return Err(Refusal::invalid(what, format!("variable {name:?} needs finite bounds, not {min:?} to {max:?}")));
        }
        if min > max {
            return Err(Refusal::invalid(what, format!("variable {name:?} has its minimum {min:?} above its maximum {max:?}")));
        }
    }
    check_objectives(what, &study.objectives)
}

pub(crate) fn check_objectives(what: &'static str, objectives: &[Objective]) -> Result<()> {
    if objectives.is_empty() {
        return Err(Refusal::invalid(what, "there is no objective to measure"));
    }
    check_names(what, "objective", objectives.iter().map(|objective| &objective.name))?;
    for Objective { name, goal, weight } in objectives {
        if let Goal::Target(number) | Goal::AtLeast(number) | Goal::AtMost(number) = goal
            && !number.is_finite()
        {
            return Err(Refusal::invalid(what, format!("objective {name:?} needs a finite target or limit, not {number:?}")));
        }
        if !weight.is_finite() || *weight < 0.0 {
            return Err(Refusal::invalid(what, format!("objective {name:?} needs a finite weight that is not negative, not {weight:?}")));
        }
    }
    Ok(())
}

pub(crate) fn check_has_variables(what: &'static str, study: &Study) -> Result<()> {
    if study.variables.is_empty() {
        return Err(Refusal::invalid(what, "the study has no variables"));
    }
    Ok(())
}

fn check_names<'a>(what: &'static str, kind: &str, names: impl ExactSizeIterator<Item = &'a String>) -> Result<()> {
    if names.len() > MAX_ITEMS {
        return Err(Refusal::unsupported(what, format!("{} {kind}s are more than the limit of {MAX_ITEMS}", names.len())));
    }
    let mut seen = BTreeSet::new();
    for (index, name) in names.enumerate() {
        if name.trim().is_empty() {
            return Err(Refusal::invalid(what, format!("{kind} {} has no name", index + 1)));
        }
        if !seen.insert(name) {
            return Err(Refusal::invalid(what, format!("{kind} {name:?} is declared twice")));
        }
    }
    Ok(())
}

/// Refuse results that would not fit in memory, before producing any of them.
pub(crate) fn check_storage(what: &'static str, results: u64, numbers_each: usize) -> Result<()> {
    if results > MAX_RESULTS {
        return Err(Refusal::unsupported(what, format!("{results} results are more than the limit of {MAX_RESULTS}")));
    }
    let numbers = results * numbers_each as u64;
    if numbers > MAX_NUMBERS {
        return Err(Refusal::unsupported(what, format!("{results} results hold {numbers} numbers, more than the limit of {MAX_NUMBERS}")));
    }
    Ok(())
}

/// Refuse measured values unless there is one finite value per objective.
pub(crate) fn check_measured(what: &'static str, objectives: &[Objective], measured: &[f64], context: impl Fn() -> String) -> Result<()> {
    if measured.len() != objectives.len() {
        let (found, wanted) = (measured.len(), objectives.len());
        return Err(Refusal::invalid(what, format!("{found} measured values for {wanted} objectives ({})", context())));
    }
    match objectives.iter().zip(measured).find(|(_, value)| !value.is_finite()) {
        Some((Objective { name, .. }, value)) => {
            Err(Refusal::invalid(what, format!("objective {name:?} measured {value:?}, which is not finite ({})", context())))
        }
        None => Ok(()),
    }
}

/// Evaluate one point. `number` counts evaluations from one.
pub(crate) fn evaluate_point(
    what: &'static str,
    study: &Study,
    number: u64,
    values: Vec<f64>,
    evaluate: &mut dyn FnMut(&[f64]) -> Result<Vec<f64>>,
) -> Result<Evaluation> {
    let context = || describe_point(&study.variables, number, &values);
    let objectives = evaluate(&values).map_err(|refusal| with_context(refusal, &context()))?;
    check_measured(what, &study.objectives, &objectives, context)?;
    Ok(Evaluation { values, objectives })
}

/// Name a point by its evaluation number and by values that read back as the same `f64`s.
pub(crate) fn describe_point(variables: &[Variable], number: u64, values: &[f64]) -> String {
    let mut text = format!("evaluation {number}");
    for (index, (variable, value)) in variables.iter().zip(values).take(LISTED_VARIABLES).enumerate() {
        let separator = if index == 0 { " at" } else { "," };
        text.push_str(&format!("{separator} {:?} = {value:?}", variable.name));
    }
    if variables.len() > LISTED_VARIABLES {
        text.push_str(&format!(" and {} more variables", variables.len() - LISTED_VARIABLES));
    }
    text
}

/// Add where a refusal happened to its reason. A refusal without a reason passes unchanged.
pub(crate) fn with_context(mut refusal: Refusal, context: &str) -> Refusal {
    if let Refusal::Unsupported { reason, .. } | Refusal::Invalid { reason, .. } | Refusal::Conflict { reason, .. } | Refusal::Io { reason, .. } =
        &mut refusal
    {
        reason.push_str(&format!(" ({context})"));
    }
    refusal
}
