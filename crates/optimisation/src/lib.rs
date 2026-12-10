//! Design optimisation: parameter sweeps, corners, Monte Carlo and sizing against objectives
//!
//! - Design: DESIGN_SPEC.md §4.3
//! - Milestone: M5
//!
//! **Status: architectural skeleton.** The types below are the proposed design. Every function
//! returns [`Refusal::NotImplemented`] until someone implements it: pick one, read its spec
//! section, and send a PR with tests (CONTRIBUTING.md, "Finding work").
#![allow(unused_variables)] // Stub parameters. Remove once this crate's functions are implemented.

pub use siliconcraft_refusal::{Refusal, Result};

/// What to optimise.
#[derive(Debug, Clone, PartialEq)]
pub enum Goal {
    Minimise,
    Maximise,
    Target(f64),
    AtLeast(f64),
    AtMost(f64),
}

/// A measured objective.
#[derive(Debug, Clone, PartialEq)]
pub struct Objective {
    pub name: String,
    pub goal: Goal,
    pub weight: f64,
}

/// A design variable and its bounds.
#[derive(Debug, Clone, PartialEq)]
pub struct Variable {
    pub name: String,
    pub min: f64,
    pub max: f64,
}

/// An optimisation study.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Study {
    pub variables: Vec<Variable>,
    pub objectives: Vec<Objective>,
    pub max_evaluations: u32,
}

/// One evaluated point.
#[derive(Debug, Clone, PartialEq)]
pub struct Evaluation {
    pub values: Vec<f64>,
    pub objectives: Vec<f64>,
}

/// TODO(M5): Evaluate a full-factorial sweep.
pub fn sweep(study: &Study, steps: u32, evaluate: &mut dyn FnMut(&[f64]) -> Result<Vec<f64>>) -> Result<Vec<Evaluation>> {
    Err(Refusal::not_implemented("optimisation::sweep", "§4.3"))
}

/// TODO(M5): Optimise the study's objectives; deterministic for a given seed.
pub fn optimise(study: &Study, seed: u64, evaluate: &mut dyn FnMut(&[f64]) -> Result<Vec<f64>>) -> Result<Evaluation> {
    Err(Refusal::not_implemented("optimisation::optimise", "§4.3"))
}

/// TODO(M5): Monte Carlo: sample process and mismatch variation and collect objectives.
pub fn monte_carlo(runs: u32, seed: u64, evaluate: &mut dyn FnMut(u64) -> Result<Vec<f64>>) -> Result<Vec<Vec<f64>>> {
    Err(Refusal::not_implemented("optimisation::monte_carlo", "§4.3"))
}

/// TODO(M5): The Pareto front of a set of evaluations.
pub fn pareto_front(study: &Study, evaluations: &[Evaluation]) -> Result<Vec<Evaluation>> {
    Err(Refusal::not_implemented("optimisation::pareto_front", "§4.3"))
}
