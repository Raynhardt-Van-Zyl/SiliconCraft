use super::*;
use crate::testing::{objective, refusal, study, variable};
use crate::{monte_carlo, optimise, pareto_front, sweep};

/// Every way a study can be wrong, with the item its refusal must name.
fn broken_studies() -> Vec<(Study, &'static str)> {
    let x = variable("x", 0.0, 1.0);
    let gain = objective("gain", Goal::Maximise, 1.0);
    let with_variables = |variables: &[Variable]| study(variables, std::slice::from_ref(&gain), 100);
    let with_objectives = |objectives: &[Objective]| study(std::slice::from_ref(&x), objectives, 100);
    let many = |count: usize| (0..count).map(|index| index.to_string());
    vec![
        (with_variables(&[x.clone(), variable("x", 2.0, 3.0)]), "variable \"x\" is declared twice"),
        (with_variables(&[x.clone(), variable(" ", 0.0, 1.0)]), "variable 2 has no name"),
        (with_variables(&[variable("w", f64::NAN, 1.0)]), "variable \"w\" needs finite bounds"),
        (with_variables(&[variable("w", 0.0, f64::NAN)]), "variable \"w\" needs finite bounds"),
        (with_variables(&[variable("w", f64::NEG_INFINITY, 1.0)]), "variable \"w\" needs finite bounds"),
        (with_variables(&[variable("w", 0.0, f64::INFINITY)]), "variable \"w\" needs finite bounds"),
        (with_variables(&[variable("w", 2.0, 1.0)]), "variable \"w\" has its minimum 2.0 above its maximum 1.0"),
        (with_variables(&many(4097).map(|name| variable(&name, 0.0, 0.0)).collect::<Vec<_>>()), "4097 variables are more than the limit of 4096"),
        (with_objectives(&[]), "there is no objective to measure"),
        (with_objectives(&[gain.clone(), gain.clone()]), "objective \"gain\" is declared twice"),
        (with_objectives(&[objective("", Goal::Minimise, 1.0)]), "objective 1 has no name"),
        (with_objectives(&[objective("p", Goal::Target(f64::NAN), 1.0)]), "objective \"p\" needs a finite target or limit"),
        (with_objectives(&[objective("p", Goal::AtLeast(f64::INFINITY), 1.0)]), "objective \"p\" needs a finite target or limit"),
        (with_objectives(&[objective("p", Goal::AtMost(f64::NEG_INFINITY), 1.0)]), "objective \"p\" needs a finite target or limit"),
        (with_objectives(&[objective("p", Goal::Minimise, -1.0)]), "objective \"p\" needs a finite weight that is not negative"),
        (with_objectives(&[objective("p", Goal::Minimise, f64::NAN)]), "objective \"p\" needs a finite weight"),
        (with_objectives(&[objective("p", Goal::Minimise, f64::INFINITY)]), "objective \"p\" needs a finite weight"),
        (
            with_objectives(&many(4097).map(|name| objective(&name, Goal::Minimise, 1.0)).collect::<Vec<_>>()),
            "4097 objectives are more than the limit of 4096",
        ),
    ]
}

#[test]
fn broken_studies_are_refused_by_name_before_any_evaluation() {
    let unused = &mut |_: &[f64]| -> Result<Vec<f64>> { panic!("evaluated a broken study") };
    for (broken, reason) in broken_studies() {
        let steps = vec![2; broken.variables.len()];
        let refusals = [refusal(sweep(&broken, &steps, unused)), refusal(optimise(&broken, 1, unused)), refusal(pareto_front(&broken, &[]))];
        for message in refusals {
            assert!(message.contains(reason), "{message}");
        }
        if reason.contains("objective") {
            let message = refusal(monte_carlo(&broken.objectives, 1, 1, &mut |_| panic!("evaluated a broken study")));
            assert!(message.contains(reason), "{message}");
        }
    }
}

#[test]
fn limits_are_inclusive_and_nan_meets_none() {
    assert!(Goal::AtLeast(1.0).accepts(1.0) && !Goal::AtLeast(1.0).accepts(0.5) && !Goal::AtLeast(1.0).accepts(f64::NAN));
    assert!(Goal::AtMost(1.0).accepts(1.0) && !Goal::AtMost(1.0).accepts(1.5) && !Goal::AtMost(1.0).accepts(f64::NAN));
    assert!([Goal::Minimise, Goal::Maximise, Goal::Target(1.0)].iter().all(|goal| !goal.is_constraint() && goal.accepts(5.0)));
}

#[test]
fn a_name_may_serve_a_variable_and_an_objective() -> Result<()> {
    let shared = study(&[variable("vdd", 0.0, 1.0)], &[objective("vdd", Goal::Minimise, 0.0)], 1);
    check_study("test", &shared)
}

#[test]
fn stored_results_are_limited_in_count_and_size() -> Result<()> {
    check_storage("test", 1 << 20, 64)?;
    assert!(refusal(check_storage("test", (1 << 20) + 1, 1)).contains("1048577 results are more than the limit of 1048576"));
    assert!(refusal(check_storage("test", 1 << 20, 65)).contains("68157440 numbers, more than the limit of 67108864"));
    Ok(())
}

#[test]
fn a_point_is_described_by_values_that_read_back_exactly() {
    let variables = [variable("w", 0.0, 1.0), variable("l", 0.0, 1.0)];
    let third = 1.0 / 3.0;
    assert_eq!(describe_point(&variables, 7, &[third, 1e-7]), "evaluation 7 at \"w\" = 0.3333333333333333, \"l\" = 1e-7");
    assert_eq!("0.3333333333333333".parse(), Ok(third));

    let many: Vec<_> = (0..20).map(|index| variable(&format!("v{index}"), 0.0, 1.0)).collect();
    let text = describe_point(&many, 1, &[0.5; 20]);
    assert!(text.ends_with("\"v15\" = 0.5 and 4 more variables"), "{text}");
}

#[test]
fn context_is_added_to_every_refusal_that_has_a_reason() {
    let contextual = [
        (Refusal::unsupported("a", "b"), Refusal::unsupported("a", "b (here)")),
        (Refusal::invalid("a", "b"), Refusal::invalid("a", "b (here)")),
        (Refusal::conflict("a", "b"), Refusal::conflict("a", "b (here)")),
        (Refusal::io("a", "b"), Refusal::io("a", "b (here)")),
        (Refusal::overflow("a"), Refusal::overflow("a")),
        (Refusal::not_implemented("a", "§1"), Refusal::not_implemented("a", "§1")),
    ];
    for (before, after) in contextual {
        assert_eq!(with_context(before, "here"), after);
    }
}

#[test]
fn wrong_measurements_are_refused_with_the_point_that_caused_them() {
    let two = study(&[variable("x", 3.0, 3.0)], &[objective("gain", Goal::Maximise, 1.0), objective("power", Goal::Minimise, 1.0)], 5);
    for (measured, reason) in [
        (vec![1.0], "1 measured values for 2 objectives"),
        (vec![1.0; 3], "3 measured values for 2 objectives"),
        (vec![f64::NAN, 1.0], "objective \"gain\" measured NaN"),
        (vec![1.0, f64::INFINITY], "objective \"power\" measured inf"),
        (vec![1.0, f64::NEG_INFINITY], "objective \"power\" measured -inf"),
    ] {
        let evaluate = &mut |_: &[f64]| Ok(measured.clone());
        for message in [refusal(sweep(&two, &[1], evaluate)), refusal(optimise(&two, 1, evaluate))] {
            assert!(message.contains(reason) && message.contains("(evaluation 1 at \"x\" = 3.0)"), "{message}");
        }
        let message = refusal(monte_carlo(&two.objectives, 1, 0, &mut |_| Ok(measured.clone())));
        assert!(message.contains(reason) && message.contains("(run 1 with seed 16294208416658607535)"), "{message}");
    }
}
