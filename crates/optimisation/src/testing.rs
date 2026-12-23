//! Short constructors for tests.

use std::fmt::Debug;

use crate::{Goal, Objective, Result, Study, Variable};

pub(crate) fn variable(name: &str, min: f64, max: f64) -> Variable {
    Variable { name: name.into(), min, max }
}

pub(crate) fn objective(name: &str, goal: Goal, weight: f64) -> Objective {
    Objective { name: name.into(), goal, weight }
}

pub(crate) fn study(variables: &[Variable], objectives: &[Objective], max_evaluations: u32) -> Study {
    Study { variables: variables.to_vec(), objectives: objectives.to_vec(), max_evaluations }
}

pub(crate) fn refusal<T: Debug>(result: Result<T>) -> String {
    result.expect_err("a refusal").to_string()
}
