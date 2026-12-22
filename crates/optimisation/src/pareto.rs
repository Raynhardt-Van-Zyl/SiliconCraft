//! The trade-offs within a set of evaluations.

use std::cmp::Ordering;

use crate::check::{check_measured, check_study};
use crate::{Evaluation, Refusal, Result, Study};

#[cfg(test)]
mod tests;

/// The evaluations that no other evaluation dominates, in input order.
///
/// One evaluation dominates another if it is at least as good in every objective and better in at
/// least one. "Better" follows each objective's [`Goal`](crate::Goal):
/// - `Minimise` and `Maximise` prefer the lower and the higher value;
/// - `Target` prefers the value closer to the target, and the same distance on either side ties;
/// - `AtLeast` and `AtMost` treat every value that meets the limit as equal, and otherwise prefer
///   the value closer to the limit.
///
/// Every objective counts, whatever its weight. Evaluations that tie in every objective do not
/// dominate each other, so duplicates are all kept or all dropped.
///
/// The front can hold evaluations that break a constraint, because they show what relaxing it would
/// gain. An evaluation that meets every constraint can only be dominated by another that does, so
/// filtering the front with [`Goal::accepts`](crate::Goal::accepts) gives the front of the feasible
/// evaluations.
///
/// Refuses evaluations with a wrong number of values or objectives, with a number that is not
/// finite, or with a distance to a target or limit beyond the `f64` range.
///
/// Takes time proportional to evaluations × front size × objectives, besides sorting. Ten thousand
/// evaluations that are all on the front need fifty million comparisons, a fraction of a second. The
/// number of evaluations is not limited, and a million that are all on the front can take hours.
/// Memory is proportional to the input.
pub fn pareto_front(study: &Study, evaluations: &[Evaluation]) -> Result<Vec<Evaluation>> {
    const WHAT: &str = "optimisation::pareto_front";
    check_study(WHAT, study)?;
    let mut distances = Vec::with_capacity(evaluations.len());
    for (index, Evaluation { values, objectives }) in evaluations.iter().enumerate() {
        let context = || format!("evaluation {}", index + 1);
        if values.len() != study.variables.len() {
            let (found, wanted) = (values.len(), study.variables.len());
            return Err(Refusal::invalid(WHAT, format!("{found} values for {wanted} variables ({})", context())));
        }
        if let Some((variable, value)) = study.variables.iter().zip(values).find(|(_, value)| !value.is_finite()) {
            return Err(Refusal::invalid(WHAT, format!("variable {:?} is {value:?}, which is not finite ({})", variable.name, context())));
        }
        check_measured(WHAT, &study.objectives, objectives, context)?;
        let row: Vec<[f64; 2]> = study.objectives.iter().zip(objectives).map(|(objective, &value)| objective.goal.distance(value)).collect();
        if let Some((objective, _)) = study.objectives.iter().zip(&row).find(|(_, distance)| !distance[0].is_finite()) {
            let name = &objective.name;
            return Err(Refusal::unsupported(WHAT, format!("objective {name:?} is too far from its goal to compare ({})", context())));
        }
        distances.push(row);
    }

    // A dominating evaluation sorts before those it dominates. Domination is transitive, so
    // comparing with the front found so far is enough. Zeros of either sign must compare equal
    // here, which rules out `f64::total_cmp`.
    let mut order: Vec<usize> = (0..evaluations.len()).collect();
    order.sort_by(|&a, &b| distances[a].partial_cmp(&distances[b]).unwrap_or(Ordering::Equal));
    let mut front: Vec<usize> = Vec::new();
    for candidate in order {
        if !front.iter().any(|&member| dominates(&distances[member], &distances[candidate])) {
            front.push(candidate);
        }
    }
    front.sort_unstable();
    Ok(front.into_iter().map(|index| evaluations[index].clone()).collect())
}

fn dominates(a: &[[f64; 2]], b: &[[f64; 2]]) -> bool {
    a.iter().zip(b).all(|(a, b)| a <= b) && a != b
}
