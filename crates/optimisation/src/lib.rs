//! Design optimisation: parameter sweeps, corners, Monte Carlo and sizing against objectives.
//!
//! - Design: DESIGN_SPEC.md §4.3 and §11.2
//! - Milestone: M5
//!
//! The caller passes the evaluation as a closure, for example one simulator run. This crate only
//! chooses the points or seeds, checks what comes back and compares it. The same input gives the
//! same result on every platform where `f64` follows IEEE 754, provided the closure does too: only
//! addition, subtraction, multiplication, division and comparison decide what is evaluated next.
//!
//! **Status: implemented.** Variables are continuous and vary on a linear scale. For a
//! logarithmic, integer or gridded variable, convert the value inside the closure. Evaluations run
//! one after another.

mod check;
mod monte_carlo;
mod pareto;
mod random;
mod search;
mod sweep;
#[cfg(test)]
mod testing;

pub use monte_carlo::{Run, monte_carlo};
pub use pareto::pareto_front;
pub use search::{BestFound, optimise};
pub use siliconcraft_refusal::{Refusal, Result};
pub use sweep::sweep;

/// What is wanted of a measured value.
///
/// Each goal defines a distance that is better when lower. [`optimise`] adds up weighted distances,
/// each rounded to `f64`. [`pareto_front`] compares them one by one without rounding.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Goal {
    /// The distance is the value.
    Minimise,
    /// The distance is the negated value.
    Maximise,
    /// The distance is how far the value is from this one, on either side.
    Target(f64),
    /// A constraint. The distance is the shortfall below this limit, and zero from the limit up.
    AtLeast(f64),
    /// A constraint. The distance is the excess above this limit, and zero up to the limit.
    AtMost(f64),
}

impl Goal {
    /// Whether this goal is a limit that a design must meet, rather than a preference.
    pub fn is_constraint(self) -> bool {
        matches!(self, Self::AtLeast(_) | Self::AtMost(_))
    }

    /// Whether `value` meets this constraint. Goals that are not constraints accept every value.
    /// NaN meets no constraint.
    pub fn accepts(self, value: f64) -> bool {
        match self {
            Self::AtLeast(limit) => value >= limit,
            Self::AtMost(limit) => value <= limit,
            Self::Minimise | Self::Maximise | Self::Target(_) => true,
        }
    }

    /// The distance of a finite value, rounded to `f64`, and what the rounding left out. The two add
    /// up to the exact distance, so comparing the pairs in order compares exact distances. The first
    /// is infinite when the value is too far from the goal's number.
    fn distance(self, value: f64) -> [f64; 2] {
        match self {
            Self::Minimise => [value, 0.0],
            Self::Maximise => [-value, 0.0],
            Self::Target(target) if value < target => subtract(target, value),
            Self::Target(target) => subtract(value, target),
            Self::AtLeast(_) | Self::AtMost(_) if self.accepts(value) => [0.0, 0.0],
            Self::AtLeast(limit) => subtract(limit, value),
            Self::AtMost(limit) => subtract(value, limit),
        }
    }
}

/// `a - b` rounded to `f64`, and the exact rounding error if that is finite (Dekker's Fast2Sum,
/// which needs the operand of larger magnitude first).
fn subtract(a: f64, b: f64) -> [f64; 2] {
    let (large, small) = if a.abs() >= b.abs() { (a, -b) } else { (-b, a) };
    let sum = large + small;
    [sum, small - (sum - large)]
}

/// A measured objective.
#[derive(Debug, Clone, PartialEq)]
pub struct Objective {
    /// Unique among the objectives.
    pub name: String,
    pub goal: Goal,
    /// How much one unit of distance counts in [`optimise`]. It also carries the scale: to compare
    /// hertz with watts, give each a weight of one over the change that matters equally. Finite and
    /// not negative.
    pub weight: f64,
}

/// A design variable and its bounds. Both bounds are allowed values. Equal bounds fix the variable.
#[derive(Debug, Clone, PartialEq)]
pub struct Variable {
    /// Unique among the variables.
    pub name: String,
    pub min: f64,
    pub max: f64,
}

/// An optimisation study. It may have at most 4096 variables and 4096 objectives.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Study {
    pub variables: Vec<Variable>,
    pub objectives: Vec<Objective>,
    /// The most evaluations [`sweep`] or [`optimise`] may run.
    pub max_evaluations: u32,
}

/// One evaluated point.
#[derive(Debug, Clone, PartialEq)]
pub struct Evaluation {
    /// One value per variable, in the study's order.
    pub values: Vec<f64>,
    /// One measured value per objective, in the study's order.
    pub objectives: Vec<f64>,
}
