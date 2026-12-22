use proptest::prelude::*;

use super::*;
use crate::testing::{objective, refusal, study, variable};

const SEEDS: std::ops::Range<u64> = 0..10;

fn minimise() -> Vec<Objective> {
    vec![objective("cost", Goal::Minimise, 1.0)]
}

fn square(x: f64) -> f64 {
    x * x
}

fn unused(_: &[f64]) -> Result<Vec<f64>> {
    panic!("evaluated a point of a refused study")
}

/// Check that every seed finds `expected` to within `tolerance` for each variable.
#[track_caller]
fn assert_finds(study: &Study, expected: &[f64], tolerance: f64, evaluate: fn(&[f64]) -> Vec<f64>) {
    for seed in SEEDS {
        let mut calls = 0;
        let found = optimise(study, seed, &mut |values| {
            calls += 1;
            Ok(evaluate(values))
        })
        .expect("a point");
        assert_eq!((found.evaluations, calls), (study.max_evaluations, study.max_evaluations));
        assert_eq!(found.broken_constraints, [""; 0], "seed {seed}: {found:?}");
        for (value, expected) in found.evaluation.values.iter().zip(expected) {
            assert!((value - expected).abs() <= tolerance, "seed {seed}: {:?} is not near {expected:?}", found.evaluation);
        }
        assert_eq!(found.evaluation.objectives, evaluate(&found.evaluation.values));
    }
}

#[test]
fn finds_a_minimum_inside_the_bounds() {
    let plane = study(&[variable("x", -5.0, 5.0), variable("y", -5.0, 5.0)], &minimise(), 1000);
    assert_finds(&plane, &[0.3, -1.7], 1e-5, |v| vec![square(v[0] - 0.3) + 4.0 * square(v[1] + 1.7)]);
    // Rosenbrock's curved valley.
    let valley = study(&[variable("x", -2.0, 2.0), variable("y", -2.0, 2.0)], &minimise(), 3000);
    assert_finds(&valley, &[1.0, 1.0], 1e-4, |v| vec![100.0 * square(v[1] - v[0] * v[0]) + square(1.0 - v[0])]);
}

#[test]
fn finds_minima_on_the_edge_and_in_the_corner_exactly() {
    let bounds = [variable("x", 0.1, 0.7), variable("y", -1.0, 3.0)];
    // The unbounded minimum lies outside the bounds in x only, then in both.
    assert_finds(&study(&bounds[..1], &minimise(), 300), &[0.1], 0.0, |v| vec![square(v[0] + 1.0)]);
    assert_finds(&study(&bounds, &minimise(), 600), &[0.7, 3.0], 0.0, |v| vec![square(v[0] - 2.0) + square(v[1] - 9.0)]);
    assert_finds(&study(&bounds, &minimise(), 1000), &[0.7, 1.0], 1e-5, |v| vec![square(v[0] - 2.0) + square(v[1] - 1.0)]);
}

/// Two wells, near -1.02 and 0.97. The search must not settle in the shallower one.
#[test]
fn restarts_escape_a_local_minimum() {
    let wells = study(&[variable("x", -2.0, 2.0), variable("y", -2.0, 2.0)], &minimise(), 2000);
    let minimum = -1.024_120;
    assert_finds(&wells, &[minimum, minimum], 1e-4, |v| vec![v.iter().map(|x| square(x * x - 1.0) + 0.2 * x).sum()]);
}

/// A broad basin at 0.2 hides a deeper one at 0.9 that covers a fiftieth of the range, so most
/// populations miss it. Points never agree on variables without effect, and must still restart.
#[test]
fn variables_without_effect_do_not_prevent_restarts() -> Result<()> {
    let variables = ["x", "unused", "idle", "spare"].map(|name| variable(name, 0.0, 1.0));
    let basins = study(&variables, &minimise(), 10_000);
    for seed in SEEDS {
        let found = optimise(&basins, seed, &mut |v| Ok(vec![square(v[0] - 0.2).min(5e3 * square(v[0] - 0.9) - 0.1)]))?;
        assert!((found.evaluation.values[0] - 0.9).abs() < 1e-5, "seed {seed}: {found:?}");
        assert_eq!(found.evaluations, 10_000);
    }
    Ok(())
}

/// Simulators round and iterate, so equal designs rarely measure exactly the same. Points and scores
/// then never agree, however long the search stays in the broad basin.
#[test]
fn noise_in_the_evaluation_does_not_prevent_restarts() -> Result<()> {
    let basins = study(&[variable("x", 0.0, 1.0)], &minimise(), 20_000);
    for noise in [1e-12, 1e-6] {
        for seed in SEEDS {
            let found = optimise(&basins, seed, &mut |v| {
                let exact = square(v[0] - 0.2).min(5e3 * square(v[0] - 0.9) - 0.1);
                Ok(vec![exact + noise * SplitMix64::new(v[0].to_bits()).unit()])
            })?;
            assert!((found.evaluation.values[0] - 0.9).abs() < 1e-4, "noise {noise:?}, seed {seed}: {found:?}");
            assert_eq!(found.evaluations, 20_000);
        }
    }
    Ok(())
}

#[test]
fn maximises_and_hits_targets_by_weight() {
    let line = [variable("x", 0.0, 1.0)];
    let hill = study(&line, &[objective("gain", Goal::Maximise, 1.0)], 500);
    assert_finds(&hill, &[0.25], 1e-5, |v| vec![7.0 - square(v[0] - 0.25)]);
    // Weighted squares w1 x^2 + w2 (x - 1)^2 have their minimum at w2 / (w1 + w2).
    let compromise = study(&line, &[objective("a", Goal::Minimise, 1.0), objective("b", Goal::Minimise, 3.0)], 500);
    assert_finds(&compromise, &[0.75], 1e-5, |v| vec![square(v[0]), square(v[0] - 1.0)]);
    let ratio = study(&line, &[objective("ratio", Goal::Target(0.64), 1.0), objective("unused", Goal::Maximise, 0.0)], 500);
    let found = optimise(&ratio, 3, &mut |v| Ok(vec![square(v[0]), 1e9 * v[0]])).expect("a point");
    assert!((found.evaluation.values[0] - 0.8).abs() < 1e-9, "{found:?}");
}

/// The smallest perimeter of a rectangle of at least unit area is that of the unit square, where
/// the constraint is active. A larger weight on the cost must not buy a violation.
#[test]
fn meets_constraints_before_lowering_the_cost() {
    let sides = [variable("x", 0.0, 10.0), variable("y", 0.0, 10.0)];
    let objectives = [objective("perimeter", Goal::Minimise, 1e6), objective("area", Goal::AtLeast(1.0), 1e-6)];
    assert_finds(&study(&sides, &objectives, 5000), &[1.0, 1.0], 1e-3, |v| vec![2.0 * (v[0] + v[1]), v[0] * v[1]]);
    // The ceiling keeps x at or below 0.5 and the maximum lies on it.
    let ceiling = [objective("speed", Goal::Maximise, 1.0), objective("power", Goal::AtMost(0.25), 1.0)];
    assert_finds(&study(&sides[..1], &ceiling, 1000), &[0.5], 1e-6, |v| vec![v[0], v[0] * v[0]]);
}

#[test]
fn reports_the_constraints_that_no_point_met() -> Result<()> {
    let objectives =
        [objective("power", Goal::Minimise, 1e3), objective("speed", Goal::AtLeast(5.0), 1.0), objective("area", Goal::AtMost(1.0), 1.0)];
    let found = optimise(&study(&[variable("w", 0.0, 1.0)], &objectives, 200), 5, &mut |v| Ok(vec![v[0], v[0], v[0]]))?;
    // The least violation is at the upper bound, although the cost is lowest at the other one.
    assert_eq!(found.evaluation.values, [1.0]);
    assert_eq!(found.broken_constraints, ["speed"]);
    assert_eq!(found.evaluations, 200);
    Ok(())
}

#[test]
fn a_point_that_meets_every_constraint_beats_any_that_breaks_one() {
    let score = |goal, weight, measured: [f64; 2]| {
        score(&[objective("cost", Goal::Minimise, 1e9), objective("limit", goal, weight)], &measured).expect("a finite score")
    };
    // The violation rounds to zero once it is weighted, and still counts.
    for weight in [0.0, 1e-300, 1.0] {
        let barely_broken = score(Goal::AtLeast(1e-300), weight, [-1e200, 0.9e-300]);
        assert!(score(Goal::AtLeast(1e-300), weight, [1e200, 1e-300]) < barely_broken);
        let barely_broken = score(Goal::AtMost(-1e-300), weight, [-1e200, -0.9e-300]);
        assert!(score(Goal::AtMost(-1e-300), weight, [1e200, -1e-300]) < barely_broken);
    }
    assert!(score(Goal::AtLeast(2.0), 1.0, [5.0, 1.0]) < score(Goal::AtLeast(2.0), 1.0, [-5.0, 0.0]));
    assert!(score(Goal::AtLeast(2.0), 1.0, [4.0, 1.0]) < score(Goal::AtLeast(2.0), 1.0, [5.0, 1.0]));
}

#[test]
fn stops_when_no_better_score_exists() -> Result<()> {
    let line = [variable("x", 0.0, 1.0)];
    let specs = [objective("gain", Goal::AtLeast(0.9), 1.0), objective("bias", Goal::Target(2.0), 1.0), objective("info", Goal::Minimise, 0.0)];
    let mut points = Vec::new();
    let found = optimise(&study(&line, &specs, 10_000), 1, &mut |v| {
        points.push(v[0]);
        Ok(vec![v[0], 2.0, v[0]])
    })?;
    assert_eq!(points.iter().position(|&x| x >= 0.9), Some(points.len() - 1));
    assert_eq!((found.evaluations as usize, found.broken_constraints.len()), (points.len(), 0));

    // A weighted preference can always improve, so the whole budget is used.
    let preference = [specs[0].clone(), objective("info", Goal::Minimise, 1.0)];
    assert_eq!(optimise(&study(&line, &preference, 500), 1, &mut |_| Ok(vec![1.0, 0.0]))?.evaluations, 500);
    Ok(())
}

#[test]
fn the_first_of_equally_good_points_is_kept() -> Result<()> {
    let mut points = Vec::new();
    let found = optimise(&study(&[variable("x", 0.0, 1.0)], &minimise(), 50), 1, &mut |v| {
        points.push(v[0]);
        Ok(vec![3.0])
    })?;
    assert_eq!(found.evaluation.values, points[..1]);
    Ok(())
}

#[test]
fn a_study_of_fixed_variables_needs_one_evaluation() -> Result<()> {
    let fixed = study(&[variable("x", 2.0, 2.0), variable("zero", -0.0, 0.0)], &minimise(), 1000);
    let found = optimise(&fixed, 1, &mut |v| Ok(vec![v[0]]))?;
    assert_eq!((found.evaluation.values, found.evaluations), (vec![2.0, 0.0], 1));
    Ok(())
}

#[test]
fn a_fixed_variable_does_not_change_the_search() -> Result<()> {
    let [x, y] = [variable("x", 0.0, 1.0), variable("y", 0.0, 1.0)];
    let two = study(&[x.clone(), y.clone()], &minimise(), 1000);
    let three = study(&[x, variable("fixed", 4.0, 4.0), y], &minimise(), 1000);
    let found = optimise(&two, 8, &mut |v| Ok(vec![square(v[0] - 0.4) + v[1]]))?;
    let with_fixed = optimise(&three, 8, &mut |v| Ok(vec![square(v[0] - 0.4) + v[2]]))?;
    assert_eq!(with_fixed.evaluation.values, [found.evaluation.values[0], 4.0, found.evaluation.values[1]]);
    Ok(())
}

/// The first points take each of as many equal slices of every range once: as many as the budget
/// allows below 8, and never more than 128.
#[test]
fn the_first_points_cover_every_range_evenly() -> Result<()> {
    for (variables, budget, first) in [(1, 5, 5), (3, 8, 8), (40, 5000, 128)] {
        let ranges: Vec<_> = (0..variables).map(|index| variable(&index.to_string(), 0.0, 1.0)).collect();
        let mut points = Vec::new();
        optimise(&study(&ranges, &minimise(), budget), 4, &mut |v| {
            points.push(v.to_vec());
            Ok(vec![v[0]])
        })?;
        for index in 0..variables {
            let mut slices: Vec<_> = points[..first].iter().map(|point| (point[index] * first as f64) as usize).collect();
            slices.sort_unstable();
            assert_eq!(slices, (0..first).collect::<Vec<_>>(), "variable {index} of {variables}");
        }
    }
    Ok(())
}

/// Every measurement differs and none is better than the first, so nothing ever agrees.
#[test]
fn a_population_that_stops_improving_is_given_up_later_with_more_variables() -> Result<()> {
    for free in [1, 3] {
        let ranges: Vec<_> = (0..free).map(|index| variable(&index.to_string(), 0.0, 1.0)).collect();
        let long = study(&ranges, &minimise(), u32::MAX);
        let mut noise = SplitMix64::new(7);
        let mut value = 0.0;
        let evaluate = &mut |_: &[f64]| Ok(vec![std::mem::replace(&mut value, 1.0 + noise.unit())]);
        let mut search =
            Search { study: &long, evaluate, free: (0..free).collect(), budget: u32::MAX, used: 0, random: SplitMix64::new(1), best: None };
        search.evolve(8)?;
        assert_eq!(search.used as usize, 8 * (1 + PATIENCE * free));
    }
    Ok(())
}

/// These bits must be the same on every platform. Changing the search changes them, and with them
/// the result of every stored study.
#[test]
fn a_seed_gives_the_same_bits_everywhere() -> Result<()> {
    let three = study(&[variable("a", -1.0, 2.0), variable("b", 0.1, 0.7), variable("c", -1e300, f64::MAX)], &minimise(), 250);
    let bowl = &mut |v: &[f64]| Ok(vec![square(v[0] - 0.3) + v[0] * v[1] + square(v[2] / 1e300 - 0.7)]);
    let found = optimise(&three, 2026, bowl)?;
    assert_eq!(
        found.evaluation.values.iter().map(|value| value.to_bits()).collect::<Vec<_>>(),
        [4_598_175_239_975_465_328, 4_591_870_180_066_957_722, 18_318_360_957_983_683_996]
    );
    assert_ne!(optimise(&three, 2027, bowl)?, found);
    Ok(())
}

/// When the other candidates agree, their differences are zero and mixing returns the parent.
#[test]
fn no_evaluation_repeats_the_parent() {
    let line = study(&[variable("x", 0.0, 1.0), variable("fixed", 0.0, 0.0)], &minimise(), 100);
    let mut search = Search { study: &line, evaluate: &mut unused, free: vec![0], budget: 100, used: 0, random: SplitMix64::new(1), best: None };
    let population: Vec<_> = (0..MIN_POPULATION).map(|_| Candidate { position: vec![1.0, 0.0], score: Score::default() }).collect();
    for parent in 0..population.len() {
        let trial = search.trial(&population, parent);
        assert!((0.0..1.0).contains(&trial[0]) && trial[1] == 0.0, "{trial:?}");
    }
}

#[test]
fn studies_that_cannot_rank_points_are_refused() {
    let line = [variable("x", 0.0, 1.0)];
    assert!(refusal(optimise(&study(&[], &minimise(), 10), 1, &mut unused)).contains("no variables"));
    assert!(refusal(optimise(&study(&line, &minimise(), 0), 1, &mut unused)).contains("max_evaluations is zero"));
    let weightless = [objective("a", Goal::Minimise, 0.0), objective("b", Goal::Target(1.0), 0.0)];
    assert!(refusal(optimise(&study(&line, &weightless, 10), 1, &mut unused)).contains("weight of zero"));

    // `b` alone overflows, `a` overflows before `b` does with the opposite sign, only the sum of both
    // overflows, and `b` overflows the sum over the constraints.
    let heavy = |a, b| study(&line, &[objective("small", Goal::Minimise, 1.0), objective("a", a, f64::MAX), objective("b", b, f64::MAX)], 10);
    for (goals, measured, name) in [
        (heavy(Goal::Minimise, Goal::Maximise), [1.0, 1.0, 2.0], "b"),
        (heavy(Goal::Minimise, Goal::Maximise), [1.0, 2.0, 2.0], "a"),
        (heavy(Goal::Minimise, Goal::Minimise), [1.0, 0.75, 0.75], "b"),
        (heavy(Goal::Minimise, Goal::AtMost(0.0)), [1.0, 1.0, 2.0], "b"),
    ] {
        let message = refusal(optimise(&goals, 1, &mut |_| Ok(measured.to_vec())));
        let expected = format!("objective {name:?} takes the weighted score beyond the f64 range (evaluation 1 at \"x\" = 0.");
        assert!(message.contains(&expected), "{message}");
    }
}

/// The distance of `info` and `limit` is beyond the `f64` range, but it carries no weight.
#[test]
fn a_weight_of_zero_removes_any_distance_from_the_score() -> Result<()> {
    let line = [variable("x", 0.0, 1.0)];
    let recorded = [objective("cost", Goal::Minimise, 1.0), objective("info", Goal::Target(-1e308), 0.0)];
    let found = optimise(&study(&line, &recorded, 100), 1, &mut |v| Ok(vec![v[0], 1e308]))?;
    assert_eq!((found.evaluation.values, found.evaluations), (vec![0.0], 100));

    let limited = [objective("cost", Goal::Minimise, 1.0), objective("limit", Goal::AtMost(-1e308), 0.0)];
    let found = optimise(&study(&line, &limited, 100), 1, &mut |v| Ok(vec![v[0], 1e308]))?;
    assert_eq!((found.evaluation.values, found.broken_constraints), (vec![0.0], vec!["limit".to_string()]));
    Ok(())
}

#[test]
fn a_refused_evaluation_stops_the_search_and_names_the_point() {
    let mut calls = 0;
    let result = optimise(&study(&[variable("x", 3.0, 4.0)], &minimise(), 50), 1, &mut |_| {
        calls += 1;
        if calls == 20 { Err(Refusal::io("simulator", "netlist.cir: access denied")) } else { Ok(vec![0.0]) }
    });
    let message = refusal(result);
    assert!(message.starts_with("simulator could not read or write a file: netlist.cir: access denied (evaluation 20 at \"x\" = 3."), "{message}");
    assert_eq!(calls, 20);
}

fn goal() -> impl Strategy<Value = Goal> {
    let number = -3.0..3.0;
    prop_oneof![
        Just(Goal::Minimise),
        Just(Goal::Maximise),
        number.clone().prop_map(Goal::Target),
        number.clone().prop_map(Goal::AtLeast),
        number.prop_map(Goal::AtMost),
    ]
}

/// Whether measured values `a` beat `b`, written from the documentation of [`optimise`].
fn beats(objectives: &[Objective], a: &[f64], b: &[f64]) -> bool {
    let sums = |measured: &[f64]| {
        let (mut broken, mut violation, mut cost) = (0, 0.0, 0.0);
        for (objective, &value) in objectives.iter().zip(measured) {
            match objective.goal {
                Goal::Minimise => cost += objective.weight * value,
                Goal::Maximise => cost -= objective.weight * value,
                Goal::Target(target) => cost += objective.weight * (value - target).abs(),
                Goal::AtLeast(limit) if value < limit => (broken, violation) = (1, violation + objective.weight * (limit - value)),
                Goal::AtMost(limit) if value > limit => (broken, violation) = (1, violation + objective.weight * (value - limit)),
                Goal::AtLeast(_) | Goal::AtMost(_) => {}
            }
        }
        (broken, violation, cost)
    };
    let (a, b) = (sums(a), sums(b));
    if a.0 != b.0 { a.0 < b.0 } else { a.1 < b.1 || (a.1 == b.1 && a.2 < b.2) }
}

proptest! {
    #[test]
    fn the_result_is_the_first_best_of_an_exact_reproducible_run(
        bounds in prop::collection::vec((-5.0..5.0, prop_oneof![Just(0.0), 0.0..10.0]), 1..4),
        goals in prop::collection::vec((goal(), 0.1..10.0), 1..4),
        budget in 1_u32..250,
        seed: u64,
    ) {
        let variables: Vec<_> = bounds.iter().enumerate().map(|(index, &(min, width))| variable(&index.to_string(), min, min + width)).collect();
        let objectives: Vec<_> = goals.iter().enumerate().map(|(index, &(goal, weight))| objective(&index.to_string(), goal, weight)).collect();
        let study = study(&variables, &objectives, budget);
        // One bowl per objective, each with its own centre.
        let run = || {
            let mut log = Vec::new();
            let found = optimise(&study, seed, &mut |values| {
                let measured = (0..objectives.len()).map(|index| values.iter().map(|x| square(x - index as f64)).sum::<f64>() - 2.0).collect();
                log.push(Evaluation { values: values.to_vec(), objectives: measured });
                Ok(log[log.len() - 1].objectives.clone())
            });
            (found, log)
        };
        let (found, log) = run();
        prop_assert_eq!(&run(), &(found.clone(), log.clone()));
        let found = found?;

        prop_assert_eq!(found.evaluations as usize, log.len());
        let is_fixed = variables.iter().all(|variable| variable.min == variable.max);
        let can_stop = !goals.iter().any(|(goal, _)| matches!(goal, Goal::Minimise | Goal::Maximise));
        if !is_fixed && !can_stop {
            prop_assert_eq!(found.evaluations, budget);
        }
        let most = if is_fixed { 1 } else { budget };
        prop_assert!(found.evaluations <= most);
        for evaluation in &log {
            for (variable, value) in variables.iter().zip(&evaluation.values) {
                prop_assert!((variable.min..=variable.max).contains(value), "{} is outside {:?}", value, variable);
            }
        }

        let best = log.iter().position(|evaluation| *evaluation == found.evaluation).expect("the best point was evaluated");
        for (index, other) in log.iter().enumerate() {
            prop_assert!(!beats(&objectives, &other.objectives, &log[best].objectives));
            prop_assert!(index >= best || beats(&objectives, &log[best].objectives, &other.objectives));
        }
        let broken = objectives.iter().zip(&log[best].objectives).filter(|(objective, value)| match objective.goal {
            Goal::AtLeast(limit) => **value < limit,
            Goal::AtMost(limit) => **value > limit,
            _ => false,
        });
        prop_assert_eq!(found.broken_constraints, broken.map(|(objective, _)| objective.name.clone()).collect::<Vec<_>>());
    }
}
