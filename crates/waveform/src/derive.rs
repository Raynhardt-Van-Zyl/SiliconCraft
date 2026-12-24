//! Signals calculated from the signals of a result.

use std::collections::HashSet;
use std::fmt;

use crate::expression::{Expression, Function, WHAT};
use crate::{Refusal, Result, Signal, Values, WaveformSet};

mod arithmetic;
mod plan;
mod samplewise;

/// The most values of all signals that one list of derivations adds, where a complex number counts as two. That is 128 MiB
/// and as many as a file of comma-separated values holds.
const MOST_VALUES: usize = 1 << 24;
/// The longest name of a derived signal.
const LONGEST_NAME: usize = 64;
/// What an expression or a measurement reads in another way.
const RESERVED: [&str; 5] = ["pi", "v", "i", "time", "frequency"];

/// Calculate a signal from the signals of a result, such as `v(out)/v(in)`. Its name is the text of the expression.
///
/// The crate documentation has the language, the units and what is refused. The result has one value for each point of the
/// sweep and is complex if one of its parts is.
pub fn derive(set: &WaveformSet, expression: &str) -> Result<Signal> {
    Expression::parse(expression)?.derive(set)
}

impl Expression {
    /// Calculate the expression for each point of a result, as [`derive()`] does.
    ///
    /// Besides the result this takes the memory of one array of the length of the sweep for each use of `deriv`, `integ` and
    /// `unwrapped_phase_deg`, of which an expression can have four.
    pub fn derive(&self, set: &WaveformSet) -> Result<Signal> {
        let plan = plan::Plan::new(self, set)?;
        let quantity = plan.quantity().clone();
        Ok(Signal { name: self.text().to_owned(), quantity, attributes: Vec::new(), values: plan.run()? })
    }
}

/// A signal to derive, with a name of its own: `gain = v(out)/v(in)`.
#[derive(Debug, Clone, PartialEq)]
pub struct Derivation {
    name: String,
    expression: Expression,
}

impl Derivation {
    /// Read a name, `=` and an expression.
    ///
    /// The name has at most 64 letters, digits and `_`, and starts with a letter. A function cannot give its name away,
    /// and `pi`, `v`, `i`, `time` and `frequency` have a meaning of their own.
    pub fn parse(text: &str) -> Result<Self> {
        let invalid = |reason: String| Refusal::invalid(WHAT, reason);
        let (name, expression) =
            text.split_once('=').ok_or_else(|| invalid("expected a name, = and an expression, as in gain = v(out)/v(in)".to_owned()))?;
        let name = name.trim();
        let is_identifier = name.starts_with(|c: char| c.is_ascii_alphabetic()) && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_');
        if !is_identifier || name.len() > LONGEST_NAME {
            let reason = format!(
                "{} cannot be the name of a derived signal. It has at most {LONGEST_NAME} letters, digits and _, and starts with a letter",
                crate::excerpt(name)
            );
            return Err(invalid(reason));
        }
        let lower = name.to_ascii_lowercase();
        if Function::named(&lower).is_some() || RESERVED.contains(&lower.as_str()) {
            return Err(invalid(format!("{name:?} has a meaning of its own, so it cannot be the name of a derived signal")));
        }
        Ok(Self { name: name.to_owned(), expression: Expression::parse(expression)? })
    }

    pub fn name(&self) -> &str {
        &self.name
    }

    pub fn expression(&self) -> &Expression {
        &self.expression
    }

    /// The same with its name and those of the signals in lower case, as [`Expression::in_lower_case`] does.
    pub fn in_lower_case(self) -> Self {
        Self { name: self.name.to_ascii_lowercase(), expression: self.expression.in_lower_case() }
    }
}

impl fmt::Display for Derivation {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{} = {}", self.name, self.expression)
    }
}

/// Refuse a list of derivations that no result can satisfy: a name that is given twice, or a signal that is used before it
/// is derived.
pub fn check_derivations(derivations: &[Derivation]) -> Result<()> {
    let mut known = HashSet::new();
    let all: HashSet<&str> = derivations.iter().map(Derivation::name).collect();
    for derivation in derivations {
        let name = derivation.name();
        if known.contains(name) {
            return Err(Refusal::invalid(WHAT, format!("two derived signals have the name {name:?}")));
        }
        let early = derivation.expression.names().iter().find(|used| all.contains(used.as_str()) && !known.contains(used.as_str()));
        if let Some(used) = early {
            let reason = if used == name {
                format!("{name:?} is calculated from itself")
            } else {
                format!("{name:?} uses {used:?}, which is derived after it. Put {used:?} first")
            };
            return Err(Refusal::invalid(WHAT, reason));
        }
        known.insert(name);
    }
    Ok(())
}

/// Derive signals and put them behind the others of the result. A later one can use an earlier one by its name.
///
/// The answer has an entry for each derivation. What is refused is left out, and so is what uses it. A derived signal
/// never takes the place of another one: a name that the result has is refused, and so is `out` if it has `v(out)` or
/// `i(out)`, because SPICE knows a net without the `v()` too. Together the derived signals hold 2^24 numbers at most.
pub fn add_derived(set: &mut WaveformSet, derivations: &[Derivation]) -> Vec<Result<()>> {
    let mut room = MOST_VALUES;
    let mut failed: HashSet<&str> = HashSet::new();
    let mut answers = Vec::with_capacity(derivations.len());
    for derivation in derivations {
        let answer = derive_named(set, derivation, &failed, room);
        if answer.is_err() {
            failed.insert(derivation.name());
        }
        answers.push(answer.map(|signal| {
            room -= numbers(&signal);
            set.signals.push(signal);
        }));
    }
    answers
}

/// How many numbers a signal holds.
fn numbers(signal: &Signal) -> usize {
    let each = if matches!(signal.values, Values::Real(_)) { 1 } else { 2 };
    signal.values.len().saturating_mul(each)
}

fn derive_named(set: &WaveformSet, derivation: &Derivation, failed: &HashSet<&str>, room: usize) -> Result<Signal> {
    let name = derivation.name();
    let taken = |known: &str| known == name || ["v", "i"].iter().any(|kind| known.strip_prefix(kind).and_then(within) == Some(name));
    let mut names = set.sweep.iter().map(|sweep| &sweep.name).chain(set.signals.iter().map(|signal| &signal.name));
    if let Some(known) = names.find(|known| taken(known)) {
        return Err(Refusal::invalid(WHAT, format!("the result has {known:?}, so the name {name:?} could mean that. Choose another name")));
    }
    if let Some(used) = derivation.expression.names().iter().find(|used| failed.contains(used.as_str())) {
        return Err(Refusal::invalid(WHAT, format!("it uses {used:?}, which could not be derived")));
    }
    let signal = Signal { name: name.to_owned(), ..derivation.expression.derive(set)? };
    if numbers(&signal) > room {
        return Err(Refusal::unsupported(WHAT, format!("the derived signals hold more than {MOST_VALUES} numbers. Derive fewer of them")));
    }
    Ok(signal)
}

/// What is in the parentheses around a text.
fn within(text: &str) -> Option<&str> {
    text.strip_prefix('(')?.strip_suffix(')')
}

#[cfg(test)]
mod tests;
