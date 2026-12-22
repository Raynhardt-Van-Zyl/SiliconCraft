//! A seeded global search for a good design.

use crate::check::{check_has_variables, check_study, describe_point, evaluate_point};
use crate::random::SplitMix64;
use crate::sweep::interpolate;
use crate::{Evaluation, Goal, Objective, Refusal, Result, Study};

#[cfg(test)]
mod tests;

const WHAT: &str = "optimisation::optimise";
/// The fewest candidates that evolve together. A trial combines up to four different ones.
const MIN_POPULATION: usize = 8;
const MAX_POPULATION: usize = 128;
/// How often a trial takes a coordinate from the mutated point instead of from its parent.
const CROSSOVER: f64 = 0.9;
/// A population this close together, as a fraction of every variable's range, has converged.
const CONVERGED: f64 = 1.0 / (1_u64 << 30) as f64;
/// How many generations per free variable a population may go without a better best score. Numerical
/// noise in the evaluation can keep points and scores from ever agreeing.
const PATIENCE: usize = 20;

/// The best point that [`optimise`] evaluated. A better one may exist.
#[derive(Debug, Clone, PartialEq)]
pub struct BestFound {
    pub evaluation: Evaluation,
    /// The names of the constraints this point breaks, in the study's order. When this is not
    /// empty, no evaluated point met every constraint.
    pub broken_constraints: Vec<String>,
    /// How many evaluations ran.
    pub evaluations: u32,
}

/// Search for values of the design variables that suit the objectives.
///
/// The result is the best point the search evaluated, **not a proven optimum**. Try other seeds or
/// more evaluations to judge how far it can be trusted.
///
/// **How points compare.** A point that meets every constraint (`AtLeast`, `AtMost`) beats every
/// point that breaks one, whatever the weights. Between two points that meet them all, the lower
/// cost wins: the sum of weight × distance over the `Minimise`, `Maximise` and `Target` objectives
/// (see [`Goal`]). Between two points that break some, the lower sum of weight × distance over the
/// constraints wins, then the lower cost. A weight of zero never disables a constraint. It only
/// removes that constraint's guidance towards meeting it. The first of equally good points is kept.
///
/// **How many evaluations run.** Exactly [`Study::max_evaluations`], except that the search stops
/// - after one evaluation if every variable is fixed by equal bounds;
/// - as soon as no better score exists, which can only happen without a weighted `Minimise` or
///   `Maximise` objective: every constraint is met and every weighted target is hit, or missed by so
///   little that weight × distance rounds to zero.
///
/// **How it searches.** Differential evolution (Storn and Price, 1997). It starts from a Latin
/// hypercube of 8 to 128 points, fewer for a small budget. When the points converge, all score the
/// same or stop improving on the best of them, it keeps the best one and starts again elsewhere with
/// what is left of the budget. Points stay within the bounds and can lie exactly on them. The same
/// study and seed always evaluate the same points in the same order. Some points repeat, mostly those
/// on a bound, so a slow evaluation may be worth caching.
///
/// Refuses a study without variables, without evaluations or without an objective that can rank
/// points, and a point whose weighted score exceeds the `f64` range. An evaluation that is refused
/// or returns a wrong result stops the search, and the best point so far is dropped. To search past
/// points that cannot be evaluated, measure success as a constraint, which no failed point meets.
pub fn optimise(study: &Study, seed: u64, evaluate: &mut dyn FnMut(&[f64]) -> Result<Vec<f64>>) -> Result<BestFound> {
    check_study(WHAT, study)?;
    check_has_variables(WHAT, study)?;
    if study.objectives.iter().all(|objective| !objective.goal.is_constraint() && objective.weight == 0.0) {
        return Err(Refusal::invalid(WHAT, "every objective has a weight of zero, so no point is better than another"));
    }
    let free: Vec<usize> = (0..study.variables.len()).filter(|&index| study.variables[index].min < study.variables[index].max).collect();
    let budget = if free.is_empty() { study.max_evaluations.min(1) } else { study.max_evaluations };
    let size = (budget as usize / 20).clamp(MIN_POPULATION, (MIN_POPULATION + 4 * free.len()).min(MAX_POPULATION));
    let mut search = Search { study, evaluate, free, budget, used: 0, random: SplitMix64::new(seed), best: None };
    while !search.is_finished() {
        search.evolve(size)?;
    }
    let Some((evaluation, _)) = search.best else {
        return Err(Refusal::invalid(WHAT, "max_evaluations is zero"));
    };
    let broken_constraints = study
        .objectives
        .iter()
        .zip(&evaluation.objectives)
        .filter(|(objective, value)| !objective.goal.accepts(**value))
        .map(|(objective, _)| objective.name.clone())
        .collect();
    Ok(BestFound { evaluation, broken_constraints, evaluations: search.used })
}

/// How good a point is, lowest first. Fields compare in this order.
#[derive(Debug, Clone, Copy, PartialEq, PartialOrd, Default)]
struct Score {
    breaks_constraint: bool,
    violation: f64,
    cost: f64,
}

/// Fails with the name of the objective that takes a sum beyond the `f64` range.
fn score<'a>(objectives: &'a [Objective], measured: &[f64]) -> std::result::Result<Score, &'a str> {
    let mut score = Score::default();
    for (Objective { name, goal, weight }, &value) in objectives.iter().zip(measured) {
        // A weight of zero removes even a distance beyond the `f64` range.
        let weighted = if *weight == 0.0 { 0.0 } else { weight * goal.distance(value)[0] };
        // Not read from the weighted distance, which can round to zero.
        score.breaks_constraint |= !goal.accepts(value);
        let sum = if goal.is_constraint() { &mut score.violation } else { &mut score.cost };
        *sum += weighted;
        if !sum.is_finite() {
            return Err(name);
        }
    }
    Ok(score)
}

/// A point as fractions of each variable's range, zero for a fixed variable.
struct Candidate {
    position: Vec<f64>,
    score: Score,
}

struct Search<'a> {
    study: &'a Study,
    evaluate: &'a mut dyn FnMut(&[f64]) -> Result<Vec<f64>>,
    /// The variables whose bounds differ.
    free: Vec<usize>,
    budget: u32,
    used: u32,
    random: SplitMix64,
    best: Option<(Evaluation, Score)>,
}

impl Search<'_> {
    fn is_finished(&self) -> bool {
        // Without these goals no cost is below zero, so the default score cannot be beaten.
        let unbounded = |objective: &Objective| matches!(objective.goal, Goal::Minimise | Goal::Maximise) && objective.weight > 0.0;
        let cannot_improve = |(_, score): &(Evaluation, Score)| *score == Score::default() && !self.study.objectives.iter().any(unbounded);
        self.used == self.budget || self.best.as_ref().is_some_and(cannot_improve)
    }

    /// Evolve one population until it converges or stalls, or the search is finished.
    fn evolve(&mut self, size: usize) -> Result<()> {
        let mut population = Vec::new();
        for position in self.latin_hypercube(size.min((self.budget - self.used) as usize)) {
            population.push(self.evaluate(position)?);
            if self.is_finished() {
                return Ok(());
            }
        }
        let mut stalled = 0;
        while stalled < PATIENCE * self.free.len() && !has_converged(&population) {
            let record = population[best_of(&population)].score;
            for index in 0..population.len() {
                let position = self.trial(&population, index);
                let trial = self.evaluate(position)?;
                if trial.score <= population[index].score {
                    population[index] = trial;
                }
                if self.is_finished() {
                    return Ok(());
                }
            }
            stalled = if population[best_of(&population)].score < record { 0 } else { stalled + 1 };
        }
        Ok(())
    }

    fn evaluate(&mut self, position: Vec<f64>) -> Result<Candidate> {
        let values = self.study.variables.iter().zip(&position).map(|(variable, &part)| interpolate(variable, part, 1.0)).collect();
        self.used += 1;
        let number = u64::from(self.used);
        let evaluation = evaluate_point(WHAT, self.study, number, values, self.evaluate)?;
        let score = score(&self.study.objectives, &evaluation.objectives).map_err(|name| {
            let point = describe_point(&self.study.variables, number, &evaluation.values);
            Refusal::unsupported(WHAT, format!("objective {name:?} takes the weighted score beyond the f64 range ({point})"))
        })?;
        if self.best.as_ref().is_none_or(|(_, best)| score < *best) {
            self.best = Some((evaluation, score));
        }
        Ok(Candidate { position, score })
    }

    /// Random points that take each of `count` equal slices of every variable's range once.
    fn latin_hypercube(&mut self, count: usize) -> Vec<Vec<f64>> {
        let mut positions = vec![vec![0.0; self.study.variables.len()]; count];
        for &variable in &self.free {
            let mut slices: Vec<usize> = (0..count).collect();
            for (index, position) in positions.iter_mut().enumerate() {
                slices.swap(index, index + self.random.below(count - index));
                position[variable] = (slices[index] as f64 + self.random.unit()) / count as f64;
            }
        }
        positions
    }

    /// A new point near the best or a random candidate, moved by the difference of two others and
    /// mixed with the candidate it competes with.
    fn trial(&mut self, population: &[Candidate], parent: usize) -> Vec<f64> {
        let mut taken = vec![parent];
        if self.random.below(2) == 0 {
            taken.push(best_of(population));
        } else {
            self.pick(population.len(), &mut taken);
        }
        self.pick(population.len(), &mut taken);
        self.pick(population.len(), &mut taken);
        let [base, plus, minus] = [1, 2, 3].map(|index| &population[taken[index]].position);

        // Shorter steps converge sooner but tend to stall on an active constraint.
        let scale = 0.4 + 0.6 * self.random.unit();
        let forced = self.random.below(self.free.len());
        let mut position = population[parent].position.clone();
        for (index, &variable) in self.free.iter().enumerate() {
            if self.random.unit() < CROSSOVER || index == forced {
                let moved = base[variable] + scale * (plus[variable] - minus[variable]);
                position[variable] = moved.clamp(0.0, 1.0);
            }
        }
        if position == population[parent].position {
            // The parent's result is known, so spend the evaluation elsewhere.
            for &variable in &self.free {
                position[variable] = self.random.unit();
            }
        }
        position
    }

    /// Add a random index below `count` that is not taken yet.
    fn pick(&mut self, count: usize, taken: &mut Vec<usize>) {
        loop {
            let index = self.random.below(count);
            if !taken.contains(&index) {
                taken.push(index);
                return;
            }
        }
    }
}

/// The index of the first candidate that no other one beats.
fn best_of(population: &[Candidate]) -> usize {
    (0..population.len()).fold(0, |best, index| if population[index].score < population[best].score { index } else { best })
}

/// Whether evolving this population further is pointless: its points agree, or its scores do.
/// Scores have to count too, because points never agree on a variable that has no effect.
fn has_converged(population: &[Candidate]) -> bool {
    let agree = |a: &Candidate, b: &Candidate| a.position.iter().zip(&b.position).all(|(a, b)| (a - b).abs() <= CONVERGED);
    population.windows(2).all(|pair| pair[0].score == pair[1].score) || population.windows(2).all(|pair| agree(&pair[0], &pair[1]))
}
