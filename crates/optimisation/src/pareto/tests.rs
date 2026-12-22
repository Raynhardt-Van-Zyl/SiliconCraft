use proptest::prelude::*;

use super::*;
use crate::testing::{objective, refusal, study, variable};
use crate::{Goal, Objective};

fn objectives(goals: &[Goal]) -> Study {
    let objectives: Vec<Objective> = goals.iter().enumerate().map(|(index, &goal)| objective(&format!("o{index}"), goal, 1.0)).collect();
    study(&[], &objectives, 0)
}

fn point(objectives: &[f64]) -> Evaluation {
    Evaluation { values: vec![], objectives: objectives.to_vec() }
}

/// The input positions on the front. Identical evaluations are all kept or all dropped.
fn front(goals: &[Goal], rows: &[&[f64]]) -> Result<Vec<usize>> {
    let evaluations: Vec<_> = rows.iter().map(|row| point(row)).collect();
    let front = pareto_front(&objectives(goals), &evaluations)?;
    let kept: Vec<usize> = (0..rows.len()).filter(|&index| front.contains(&evaluations[index])).collect();
    assert_eq!(kept.iter().map(|&index| evaluations[index].clone()).collect::<Vec<_>>(), front);
    Ok(kept)
}

#[test]
fn trade_offs_survive_in_input_order() -> Result<()> {
    let goals = [Goal::Maximise, Goal::Minimise];
    assert_eq!(front(&goals, &[&[60.0, 3.0], &[40.0, 1.0], &[50.0, 3.0], &[50.0, 2.0], &[40.0, 1.5]])?, [0, 1, 3]);
    assert_eq!(front(&goals, &[])?, [0; 0]);
    assert_eq!(front(&[Goal::Maximise], &[&[1.0], &[3.0], &[2.0], &[3.0]])?, [1, 3]);
    Ok(())
}

#[test]
fn a_target_prefers_the_closer_value_and_ties_on_either_side() -> Result<()> {
    assert_eq!(front(&[Goal::Target(10.0)], &[&[8.0], &[12.0], &[13.0], &[-10.0]])?, [0, 1]);
    assert_eq!(front(&[Goal::Target(10.0), Goal::Minimise], &[&[8.0, 1.0], &[12.0, 2.0], &[10.0, 3.0]])?, [0, 2]);
    Ok(())
}

#[test]
fn values_that_meet_a_limit_are_equal_and_others_prefer_the_closer_one() -> Result<()> {
    let goals = [Goal::AtLeast(60.0), Goal::Minimise];
    // The last evaluation breaks the limit but costs less than any that meets it.
    assert_eq!(front(&goals, &[&[90.0, 5.0], &[60.0, 4.0], &[59.0, 4.0], &[58.0, 5.0], &[20.0, 1.0]])?, [1, 4]);
    assert_eq!(front(&[Goal::AtMost(1.0)], &[&[1.0], &[-5.0], &[1.5]])?, [0, 1]);
    assert_eq!(front(&[Goal::AtMost(1.0)], &[&[3.0], &[2.0]])?, [1]);
    Ok(())
}

#[test]
fn duplicates_are_all_kept_or_all_dropped() -> Result<()> {
    assert_eq!(front(&[Goal::Minimise, Goal::Maximise], &[&[1.0, 1.0], &[2.0, 0.0], &[1.0, 1.0], &[2.0, 0.0]])?, [0, 2]);
    Ok(())
}

/// Maximising turns 0.0 into a distance of -0.0. Ordering those apart would put the dominated
/// evaluation first and keep it.
#[test]
fn zeros_of_either_sign_are_equal() -> Result<()> {
    assert_eq!(front(&[Goal::Maximise, Goal::Minimise], &[&[0.0, 2.0], &[-0.0, 1.0]])?, [1]);
    assert_eq!(front(&[Goal::Maximise, Goal::Minimise], &[&[-0.0, 2.0], &[0.0, 1.0]])?, [1]);
    Ok(())
}

/// The distances to 1e17 round to the same `f64`, but the values are not equally close.
#[test]
fn distances_that_round_to_the_same_number_are_still_told_apart() -> Result<()> {
    for goal in [Goal::Target(1e17), Goal::AtLeast(1e17)] {
        assert_eq!(front(&[goal, Goal::Minimise], &[&[2.0, 5.0], &[1.0, 4.0], &[1.0, 5.0]])?, [0, 1]);
        assert_eq!(front(&[goal], &[&[1.0], &[2.0]])?, [1]);
    }
    assert_eq!(front(&[Goal::AtMost(-1e17)], &[&[2.0], &[1.0]])?, [1]);
    // 1e17 is 1e17 + 1 away from the first value and 1e17 - 1 from the second.
    assert_eq!(front(&[Goal::Target(1e17)], &[&[2e17], &[1.0]])?, [1]);
    assert_eq!(front(&[Goal::Target(f64::MAX)], &[&[1.0], &[2.0]])?, [1]);
    Ok(())
}

#[test]
fn weights_do_not_change_the_front() -> Result<()> {
    let mut goals = objectives(&[Goal::Minimise, Goal::Minimise]);
    goals.objectives[1].weight = 0.0;
    let evaluations = [point(&[1.0, 2.0]), point(&[2.0, 1.0])];
    assert_eq!(pareto_front(&goals, &evaluations)?, evaluations);
    Ok(())
}

#[test]
fn malformed_evaluations_are_refused_by_position() {
    let one = study(&[variable("w", 0.0, 1.0)], &[objective("gain", Goal::Target(-1e308), 1.0)], 0);
    let good = Evaluation { values: vec![0.5], objectives: vec![1.0] };
    let check = |values: &[f64], objectives: &[f64]| {
        refusal(pareto_front(&one, &[good.clone(), Evaluation { values: values.to_vec(), objectives: objectives.to_vec() }]))
    };
    for (message, reason) in [
        (check(&[], &[1.0]), "0 values for 1 variables (evaluation 2)"),
        (check(&[f64::NAN], &[1.0]), "variable \"w\" is NaN, which is not finite (evaluation 2)"),
        (check(&[0.5], &[]), "0 measured values for 1 objectives (evaluation 2)"),
        (check(&[0.5], &[f64::NAN]), "objective \"gain\" measured NaN, which is not finite (evaluation 2)"),
        (check(&[0.5], &[f64::INFINITY]), "objective \"gain\" measured inf, which is not finite (evaluation 2)"),
        (check(&[0.5], &[1e308]), "objective \"gain\" is too far from its goal to compare (evaluation 2)"),
    ] {
        assert!(message.contains(reason), "{message}");
    }
}

/// The slowest case: nothing dominates anything.
#[test]
fn ten_thousand_evaluations_on_the_front_are_all_kept() -> Result<()> {
    let evaluations: Vec<_> = (0..10_000).map(f64::from).map(|x| point(&[x, x * 0.5, 7.0])).collect();
    assert_eq!(pareto_front(&objectives(&[Goal::Minimise, Goal::Maximise, Goal::Minimise]), &evaluations)?, evaluations);
    Ok(())
}

fn goal() -> impl Strategy<Value = Goal> {
    let number = (-2_i8..=2).prop_map(f64::from);
    prop_oneof![
        Just(Goal::Minimise),
        Just(Goal::Maximise),
        number.clone().prop_map(Goal::Target),
        number.clone().prop_map(Goal::AtLeast),
        number.prop_map(Goal::AtMost),
    ]
}

/// Whether `a` is better than `b`, written from the documentation rather than from distances.
fn better(goal: Goal, a: f64, b: f64) -> bool {
    match goal {
        Goal::Minimise => a < b,
        Goal::Maximise => a > b,
        Goal::Target(target) => (a - target).abs() < (b - target).abs(),
        Goal::AtLeast(limit) => b < limit && a > b,
        Goal::AtMost(limit) => b > limit && a < b,
    }
}

/// Integers from -6 * 2^90 to 6 * 2^90 that `f64` holds exactly, although their differences often
/// do not fit.
fn wide_integer() -> impl Strategy<Value = i128> {
    (-6_i128..=6, 0_u32..=90).prop_map(|(digit, shift)| digit << shift)
}

/// The kind of goal, by position in the match of [`exact_distance`], with its target or limit.
type ExactGoal = (u8, i128);

fn exact_distance((kind, number): ExactGoal, value: i128) -> i128 {
    match kind {
        0 => value,
        1 => -value,
        2 => (value - number).abs(),
        3 => (number - value).max(0),
        _ => (value - number).max(0),
    }
}

proptest! {
    /// Small integers make ties and duplicates common.
    #[test]
    fn the_front_matches_a_comparison_of_every_pair(
        (goals, rows) in prop::collection::vec(goal(), 1..5).prop_flat_map(|goals| {
            let row = prop::collection::vec((-4_i8..=4).prop_map(f64::from), goals.len());
            (Just(goals), prop::collection::vec(row, 0..30))
        }),
    ) {
        let study = objectives(&goals);
        let evaluations: Vec<_> = rows.iter().map(|row| point(row)).collect();
        let brute_force = |evaluations: &[Evaluation]| -> Vec<Evaluation> {
            let any = |a: &Evaluation, b: &Evaluation| goals.iter().zip(a.objectives.iter().zip(&b.objectives)).any(|(&goal, (&a, &b))| better(goal, a, b));
            evaluations.iter().filter(|b| !evaluations.iter().any(|a| any(a, b) && !any(b, a))).cloned().collect()
        };
        let front = pareto_front(&study, &evaluations)?;
        prop_assert_eq!(&front, &brute_force(&evaluations));

        let feasible = |evaluation: &Evaluation| goals.iter().zip(&evaluation.objectives).all(|(goal, &value)| goal.accepts(value));
        let only_feasible: Vec<_> = evaluations.iter().filter(|evaluation| feasible(evaluation)).cloned().collect();
        prop_assert_eq!(front.into_iter().filter(feasible).collect::<Vec<_>>(), brute_force(&only_feasible));
    }

    /// Integer distances do not round, so the front must match them at any magnitude.
    #[test]
    fn the_front_matches_exact_integer_distances(
        (goals, rows) in prop::collection::vec((0_u8..5, wide_integer()), 1..4).prop_flat_map(|goals| {
            let row = prop::collection::vec(wide_integer(), goals.len());
            (Just(goals), prop::collection::vec(row, 0..8))
        }),
    ) {
        let study = objectives(&goals.iter().map(|&(kind, number)| match kind {
            0 => Goal::Minimise,
            1 => Goal::Maximise,
            2 => Goal::Target(number as f64),
            3 => Goal::AtLeast(number as f64),
            _ => Goal::AtMost(number as f64),
        }).collect::<Vec<_>>());
        let evaluations: Vec<_> = rows.iter().map(|row| point(&row.iter().map(|&value| value as f64).collect::<Vec<_>>())).collect();
        let distances: Vec<Vec<i128>> = rows.iter().map(|row| goals.iter().zip(row).map(|(&goal, &value)| exact_distance(goal, value)).collect()).collect();
        let dominates = |a: &Vec<i128>, b: &Vec<i128>| a != b && a.iter().zip(b).all(|(a, b)| a <= b);
        let expected: Vec<_> = evaluations.iter().zip(&distances).filter(|(_, b)| !distances.iter().any(|a| dominates(a, b))).map(|(evaluation, _)| evaluation.clone()).collect();
        prop_assert_eq!(pareto_front(&study, &evaluations)?, expected);
    }
}
