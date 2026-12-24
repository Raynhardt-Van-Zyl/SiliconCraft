//! From an expression and a result to a calculation in which every type and unit is known, and that calculation.

use std::collections::HashMap;

use super::arithmetic::{call, complex_operation, is_finite, real, real_operation};
use super::samplewise::{Sample, differentiate, integrate, unwrap};
use crate::expression::{Expression, Function, Operator, Step, WHAT};
use crate::quantity::WATT;
use crate::samples::{check_finite, check_signal, check_sweep, describe};
use crate::{Complex, Quantity, Refusal, Result, Signal, Sweep, Values, WaveformSet};

/// How many names a refusal lists.
const LISTED: usize = 8;

/// The calculation of an expression over one result.
pub(super) struct Plan<'a> {
    expression: &'a Expression,
    sweep: Option<&'a Sweep>,
    points: usize,
    /// Each stage gives an array that later ones use, and the last one gives the result.
    stages: Vec<Stage<'a>>,
    result: Operand,
}

/// Steps that need one sample of their operands at a time, and what then happens to all of their results.
struct Stage<'a> {
    actions: Vec<(Action<'a>, usize)>,
    complex: bool,
    then: Option<(Function, usize)>,
}

#[derive(Clone, Copy)]
enum Action<'a> {
    Number(f64),
    Real(&'a [f64]),
    Complex(&'a [Complex]),
    /// The result of an earlier stage.
    Stage(usize),
    Negate,
    /// With whether it is an operation on complex numbers.
    Binary(Operator, bool),
    Call(Function),
}

/// What is known of a value before it is calculated.
struct Operand {
    /// The first of its actions.
    start: usize,
    complex: bool,
    quantity: Quantity,
    /// The same if the numbers in the expression had no unit: `0.5*v(out)` can be anything, but it looks like a voltage.
    apparent: Quantity,
    /// Its value, if it is a number in the expression.
    number: Option<f64>,
}

/// The unit of a quantity for a refusal.
fn unit_of(quantity: &Quantity) -> String {
    quantity.unit().unwrap_or_else(|| describe(quantity).to_owned())
}

impl<'a> Plan<'a> {
    /// `apparent` has the apparent quantities of signals that have been derived, by name.
    pub(super) fn new(expression: &'a Expression, set: &'a WaveformSet, apparent: &HashMap<&str, Quantity>) -> Result<Self> {
        let points = set.sweep.as_ref().map_or(1, |sweep| sweep.values.len());
        if points == 0 {
            return Err(Refusal::invalid(WHAT, "the sweep has no points"));
        }
        // Even if nothing uses it, because each value belongs to a point of it.
        if let Some(sweep) = &set.sweep {
            check_finite(WHAT, "the sweep", &sweep.values)?;
        }
        // First, because `out-1` can be a signal of a result that has no `out`.
        check_names(expression, set)?;
        let signals = expression.names().iter().map(|name| find(set, name, points)).collect::<Result<Vec<_>>>()?;
        let mut planner = Planner { expression, sweep: set.sweep.as_ref(), actions: Vec::new(), operands: Vec::new(), stages: Vec::new() };
        for placed in expression.steps() {
            planner.add(placed.step, placed.at, &signals, apparent)?;
        }
        let Planner { actions, mut operands, mut stages, .. } = planner;
        let result = operands.pop().ok_or_else(|| Refusal::invalid(WHAT, "the expression is empty"))?;
        stages.push(Stage { actions, complex: result.complex, then: None });
        Ok(Self { expression, sweep: set.sweep.as_ref(), points, stages, result })
    }

    pub(super) fn quantity(&self) -> &Quantity {
        &self.result.quantity
    }

    pub(super) fn apparent(&self) -> &Quantity {
        &self.result.apparent
    }

    pub(super) fn is_complex(&self) -> bool {
        self.result.complex
    }

    /// How many numbers the result has, where a complex number counts as two.
    pub(super) fn numbers(&self) -> usize {
        self.points.saturating_mul(if self.result.complex { 2 } else { 1 })
    }

    /// Calculate the signal and give it a name.
    pub(super) fn signal(&self, name: &str) -> Result<Signal> {
        Ok(Signal { name: name.to_owned(), quantity: self.result.quantity.clone(), attributes: Vec::new(), values: self.run()? })
    }

    fn run(&self) -> Result<Values> {
        let mut arrays: Vec<Values> = Vec::with_capacity(self.stages.len());
        for stage in &self.stages {
            let values = self.run_stage(stage, &arrays)?;
            arrays.push(values);
        }
        arrays.pop().ok_or_else(|| Refusal::invalid(WHAT, "the expression is empty"))
    }

    fn run_stage(&self, stage: &Stage, arrays: &[Values]) -> Result<Values> {
        let mut values = if stage.complex {
            Values::Complex(self.samples(&stage.actions, arrays, |value| value)?)
        } else {
            Values::Real(self.samples(&stage.actions, arrays, |value| value.re)?)
        };
        let (Some((function, at)), Some(sweep)) = (stage.then, self.sweep) else { return Ok(values) };
        let bad = match &mut values {
            Values::Real(values) => {
                if function == Function::UnwrappedPhaseDeg {
                    unwrap(values);
                } else {
                    over_sweep(function, &sweep.values, values);
                }
                values.iter().position(|value| !value.is_finite())
            }
            Values::Complex(values) => {
                over_sweep(function, &sweep.values, values);
                values.iter().position(|value| !is_finite(*value))
            }
        };
        match bad {
            Some(point) => Err(self.not_finite(at, function.name(), point)),
            None => Ok(values),
        }
    }

    /// The values of some actions, one point after the other. So only the results need memory for every point.
    fn samples<S>(&self, actions: &[(Action, usize)], arrays: &[Values], take: impl Fn(Complex) -> S) -> Result<Vec<S>> {
        let mut results = Vec::with_capacity(self.points);
        let mut stack = vec![Complex::default(); actions.len() + 1];
        for point in 0..self.points {
            // The operands of an action are the last ones below `top`, and its result takes their place.
            let mut top = 0;
            for &(action, at) in actions {
                let value = match action {
                    Action::Number(value) => real(value),
                    Action::Real(values) => real(values[point]),
                    Action::Complex(values) => values[point],
                    Action::Stage(index) => match &arrays[index] {
                        Values::Real(values) => real(values[point]),
                        Values::Complex(values) => values[point],
                    },
                    Action::Negate => {
                        top -= 1;
                        Complex { re: -stack[top].re, im: -stack[top].im }
                    }
                    Action::Binary(operator, complex) => {
                        top -= 2;
                        let (a, b) = (stack[top], stack[top + 1]);
                        let value = if complex { complex_operation(operator, a, b) } else { real(real_operation(operator, a.re, b.re)) };
                        if !is_finite(value) {
                            let calculation = format!("{} {} {}", shown(a, complex), operator.symbol(), shown(b, complex));
                            return Err(self.not_finite(at, &calculation, point));
                        }
                        value
                    }
                    Action::Call(function) => {
                        top -= function.arguments();
                        let (a, b) = (stack[top], stack[top + 1]);
                        let value = call(function, a, b);
                        if !is_finite(value) {
                            return Err(self.not_finite(at, &format!("{}({})", function.name(), shown(a, a.im != 0.0)), point));
                        }
                        value
                    }
                };
                stack[top] = value;
                top += 1;
            }
            results.push(take(stack[0]));
        }
        Ok(results)
    }

    fn not_finite(&self, at: usize, calculation: &str, point: usize) -> Refusal {
        let place = self.sweep.map(|sweep| {
            let unit = sweep.quantity.unit().map(|unit| format!(" {unit}")).unwrap_or_default();
            format!(" at point {point}, where {} is {:?}{unit}", crate::excerpt(&sweep.name), sweep.values[point])
        });
        self.expression.refuse(at, format!("{calculation} is not a finite number{}", place.unwrap_or_default()))
    }
}

/// A number as it is written in a refusal.
fn shown(value: Complex, complex: bool) -> String {
    if complex { format!("({:?}{:+?}j)", value.re, value.im) } else { format!("{:?}", value.re) }
}

fn over_sweep<S: Sample>(function: Function, sweep: &[f64], values: &mut [S]) {
    if function == Function::Integ { integrate(sweep, values) } else { differentiate(sweep, values) }
}

/// The values that a name stands for.
enum Named<'a> {
    Signal(&'a Signal),
    Sweep(&'a Sweep),
}

/// The one signal with a name, with a finite sample for every point, or the sweep.
fn find<'a>(set: &'a WaveformSet, name: &str, points: usize) -> Result<Named<'a>> {
    let invalid = |reason: String| Refusal::invalid(WHAT, reason);
    let signals = set.signals.iter().filter(|signal| signal.name == name).map(Named::Signal);
    let mut found = signals.chain(set.sweep.iter().filter(|sweep| sweep.name == name).map(Named::Sweep));
    let first = found.next();
    if found.next().is_some() {
        return Err(invalid(format!("more than one signal is called {}", crate::excerpt(name))));
    }
    match first {
        Some(Named::Signal(signal)) => {
            check_signal(WHAT, signal, points)?;
            Ok(Named::Signal(signal))
        }
        Some(sweep) => Ok(sweep),
        None => Err(invalid(format!("there is no signal {}{}", crate::excerpt(name), alternatives(set, name)))),
    }
}

/// What a name that does not exist may have been meant to be.
fn alternatives(set: &WaveformSet, name: &str) -> String {
    let names = || set.sweep.iter().map(|sweep| &sweep.name).chain(set.signals.iter().map(|signal| &signal.name));
    let similar = |known: &&String| {
        let bare = known.get(1..).and_then(super::within);
        known.eq_ignore_ascii_case(name) || bare.is_some_and(|bare| bare.eq_ignore_ascii_case(name))
    };
    if let Some(similar) = names().find(similar) {
        return format!(". There is {}, and names are compared exactly", crate::excerpt(similar));
    }
    let more = names().count().saturating_sub(LISTED);
    let listed = names().take(LISTED).map(|name| crate::excerpt(name)).collect::<Vec<_>>().join(", ");
    match (listed.is_empty(), more) {
        (true, _) => ": the result has none".to_owned(),
        (false, 0) => format!(", only {listed}"),
        (false, more) => format!(", only {listed} and {more} more"),
    }
}

/// Refuse a text that is the name of a signal and a calculation too.
fn check_names(expression: &Expression, set: &WaveformSet) -> Result<()> {
    let names = set.sweep.iter().map(|sweep| &sweep.name).chain(set.signals.iter().map(|signal| &signal.name));
    for name in names {
        if let Some(at) = expression.mistakable(name) {
            let reason = format!(
                "the result has a signal with the name {}. Write it in single quotes for the signal. For the calculation, put blanks between \
                 its parts, or write a number in another way, such as 1.0 for 1",
                crate::excerpt(name)
            );
            return Err(expression.refuse(at, reason));
        }
    }
    Ok(())
}

/// The apparent quantity of a sum that has `quantity`. As in [`Quantity::plus`], what has no unit takes that of the other.
fn apparent_sum(quantity: &Quantity, left: &Operand, right: &Operand) -> Quantity {
    match (&left.apparent, &right.apparent) {
        _ if !quantity.is_unknown() => quantity.clone(),
        (Quantity::Ratio, other) | (other, Quantity::Ratio) => other.clone(),
        (left, right) if left == right => left.clone(),
        _ => Quantity::unknown(),
    }
}

/// Puts a plan together, one step of the expression after the other.
struct Planner<'a> {
    expression: &'a Expression,
    sweep: Option<&'a Sweep>,
    actions: Vec<(Action<'a>, usize)>,
    operands: Vec<Operand>,
    stages: Vec<Stage<'a>>,
}

impl<'a> Planner<'a> {
    fn add(&mut self, step: Step, at: usize, signals: &[Named<'a>], apparent: &HashMap<&str, Quantity>) -> Result<()> {
        let start = self.actions.len();
        let (action, operand) = match step {
            Step::Number(value) => {
                let (quantity, apparent) = (Quantity::unknown(), Quantity::Ratio);
                (Action::Number(value), Operand { start, complex: false, quantity, apparent, number: Some(value) })
            }
            Step::Name(index) => {
                let (action, complex, quantity) = match signals[index] {
                    Named::Sweep(sweep) => (Action::Real(&sweep.values), false, &sweep.quantity),
                    Named::Signal(signal) => match &signal.values {
                        Values::Real(values) => (Action::Real(values), false, &signal.quantity),
                        Values::Complex(values) => (Action::Complex(values), true, &signal.quantity),
                    },
                };
                let quantity = quantity.settled();
                let apparent = apparent.get(self.expression.names()[index].as_str()).unwrap_or(&quantity).clone();
                (action, Operand { start, complex, quantity, apparent, number: None })
            }
            Step::Negate => {
                let operand = self.operand()?;
                (Action::Negate, Operand { number: operand.number.map(|number| -number), ..operand })
            }
            Step::Binary(operator) => {
                let right = self.operand()?;
                let left = self.operand()?;
                let complex = left.complex || right.complex;
                let (quantity, apparent) = self.binary(operator, at, &left, &right)?;
                (Action::Binary(operator, complex), Operand { start: left.start, complex, quantity, apparent, number: None })
            }
            Step::Call(function) => {
                let second = if function.arguments() == 2 { Some(self.operand()?) } else { None };
                let first = self.operand()?;
                let (complex, quantity) = self.function(function, at, &first, second.as_ref())?;
                let apparent = self.apparent(function, &first, second.as_ref(), &quantity);
                let start = first.start;
                if function.needs_all_samples() {
                    let mut actions = self.actions.split_off(start);
                    if function == Function::UnwrappedPhaseDeg {
                        // For one sample it is the phase that is unwrapped later.
                        actions.push((Action::Call(function), at));
                    }
                    self.stages.push(Stage { actions, complex, then: Some((function, at)) });
                    (Action::Stage(self.stages.len() - 1), Operand { start, complex, quantity, apparent, number: None })
                } else {
                    (Action::Call(function), Operand { start, complex, quantity, apparent, number: None })
                }
            }
        };
        self.actions.push((action, at));
        self.operands.push(operand);
        Ok(())
    }

    /// Reading an expression makes sure that there is one.
    fn operand(&mut self) -> Result<Operand> {
        self.operands.pop().ok_or_else(|| Refusal::invalid(WHAT, "an operator has no operand"))
    }

    /// The quantity of a calculation with two operands, and the apparent one.
    fn binary(&self, operator: Operator, at: usize, left: &Operand, right: &Operand) -> Result<(Quantity, Quantity)> {
        let refuse = |reason: &str| Err(self.expression.refuse(at, reason));
        if !matches!(operator, Operator::Add | Operator::Subtract) {
            self.check_wrapped(at, left)?;
            self.check_wrapped(at, right)?;
        }
        let power = match operator {
            Operator::Add | Operator::Subtract => {
                let quantity = self.sum(at, left, right)?;
                let apparent = apparent_sum(&quantity, left, right);
                return Ok((quantity, apparent));
            }
            Operator::Power if left.complex || right.complex => {
                return refuse("a power needs real numbers. Write abs(x)^2 for the square of a magnitude, and x*x for that of a complex number");
            }
            Operator::Power => return Ok((left.quantity.power(right.number), left.apparent.power(right.number))),
            Operator::Multiply => 1,
            Operator::Divide => -1,
        };
        let apparent = left.apparent.times(&right.apparent, power);
        // A power that is there already can have a complex factor.
        let becomes_a_power = apparent == Quantity::Product(WATT) && ![left, right].iter().any(|operand| operand.apparent == apparent);
        if left.complex && right.complex && becomes_a_power {
            return refuse(
                "the product of a complex voltage and a complex current is not their power. For v and i that is re(v)*re(i) + im(v)*im(i), \
                 or half of it if they are amplitudes",
            );
        }
        Ok((left.quantity.times(&right.quantity, power), apparent))
    }

    /// The apparent quantity of the result of a function that has `quantity`.
    fn apparent(&self, function: Function, first: &Operand, second: Option<&Operand>, quantity: &Quantity) -> Quantity {
        match (function, second, self.sweep) {
            (Function::Min | Function::Max, Some(second), _) => apparent_sum(quantity, first, second),
            (Function::Abs | Function::Re | Function::Im, ..) => first.apparent.clone(),
            (Function::Sqrt, ..) => first.apparent.square_root(),
            (Function::Deriv, _, Some(sweep)) => first.apparent.times(&sweep.quantity, -1),
            (Function::Integ, _, Some(sweep)) => first.apparent.times(&sweep.quantity, 1),
            _ => quantity.clone(),
        }
    }

    fn sum(&self, at: usize, left: &Operand, right: &Operand) -> Result<Quantity> {
        left.quantity.plus(&right.quantity).ok_or_else(|| {
            let (left, right) = (unit_of(&left.quantity), unit_of(&right.quantity));
            self.expression.refuse(at, format!("this puts {left} and {right} together. Multiply one of them by what turns it into the other"))
        })
    }

    /// Whether the result of a function is complex, and its quantity.
    fn function(&self, function: Function, at: usize, first: &Operand, second: Option<&Operand>) -> Result<(bool, Quantity)> {
        let name = function.name();
        let refuse = |reason: String| Err(self.expression.refuse(at, reason));
        let quantity = &first.quantity;
        match function {
            Function::Re | Function::Im | Function::PhaseDeg | Function::UnwrappedPhaseDeg if !first.complex => {
                return refuse(format!("{name} needs complex values, as those of an AC analysis, and these are real"));
            }
            Function::Db10 | Function::Sqrt | Function::Exp | Function::Ln | Function::Log10 | Function::Min | Function::Max
                if first.complex || second.is_some_and(|second| second.complex) =>
            {
                return refuse(format!("{name} needs real values, and these are complex. Take their abs, re or im first"));
            }
            _ => {}
        }
        // For `abs`, `min` and `max` too: they can make the jump so small that it looks like a line.
        self.check_wrapped(at, first)?;
        if let Some(second) = second {
            self.check_wrapped(at, second)?;
        }
        Ok(match (function, second) {
            (Function::Min | Function::Max, Some(second)) => (false, self.sum(at, first, second)?),
            (Function::Abs | Function::Re | Function::Im | Function::Min | Function::Max, _) => (false, quantity.clone()),
            (Function::PhaseDeg, _) => (false, Quantity::WrappedPhase),
            (Function::UnwrappedPhaseDeg, _) => {
                self.ordered_sweep(at, name)?;
                (false, Quantity::Phase)
            }
            (Function::Db10 | Function::Db20, _) => {
                let other = match (function, quantity) {
                    (_, Quantity::Decibels | Quantity::Phase) => return refuse(format!("{name} of a value in {}", unit_of(quantity))),
                    (Function::Db10, Quantity::Voltage | Quantity::Current) => Some("db20"),
                    (Function::Db20, Quantity::Product(WATT)) => Some("db10"),
                    _ => None,
                };
                if let Some(other) = other {
                    return refuse(format!("{name} of a value in {}, for which decibels are {other}", unit_of(quantity)));
                }
                (false, Quantity::Decibels)
            }
            (Function::Sqrt, _) => (false, quantity.square_root()),
            (Function::Exp | Function::Ln | Function::Log10, _) => (false, Quantity::Ratio),
            (Function::Deriv | Function::Integ, _) => {
                let sweep = self.ordered_sweep(at, name)?;
                if function == Function::Deriv && sweep.values.len() < 2 {
                    return refuse("a derivative needs two points of the sweep".to_owned());
                }
                (first.complex, quantity.times(&sweep.quantity, if function == Function::Deriv { -1 } else { 1 }))
            }
        })
    }

    /// The sweep, if each of its values has one sample.
    fn ordered_sweep(&self, at: usize, name: &str) -> Result<&'a Sweep> {
        let sweep = self.sweep.ok_or_else(|| self.expression.refuse(at, format!("{name} needs a sweep, and this result has none")))?;
        check_sweep(WHAT, &sweep.values)?;
        Ok(sweep)
    }

    /// Refuse a phase that jumps by a whole turn where the jump would become a value that means nothing.
    fn check_wrapped(&self, at: usize, operand: &Operand) -> Result<()> {
        if operand.quantity != Quantity::WrappedPhase {
            return Ok(());
        }
        Err(self.expression.refuse(at, "phase_deg jumps by 360 where it passes 180, so only + and - are allowed here. Use unwrapped_phase_deg"))
    }
}
