//! Expressions over signals: text to a list of steps. The crate documentation has the language.

use std::fmt;

use crate::{Refusal, Result, excerpt};

mod function;
mod tokens;

pub(crate) use function::Function;
use tokens::{Kind, Token, is_word, tokens};

pub(crate) const WHAT: &str = "waveform::derive";
/// The longest expression, in bytes. It bounds the number of steps for each sample.
const MOST_BYTES: usize = 4096;
/// How deep parentheses may be nested, those of functions included.
const MOST_NESTED: usize = 64;
/// How many functions may need all samples of their argument at once. Each has an array of the length of the sweep.
const MOST_ARRAYS: usize = 4;

/// An expression over the signals of a result, such as `v(out)/v(in)`. The crate documentation has the language.
#[derive(Debug, Clone, PartialEq)]
pub struct Expression {
    text: String,
    tokens: Vec<Token>,
    names: Vec<String>,
    steps: Vec<Placed>,
    in_lower_case: bool,
}

/// A step, and where in the text it comes from.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct Placed {
    pub(crate) step: Step,
    pub(crate) at: usize,
}

/// A step of a calculation. It takes its operands from the end of a list of values, and puts its result there. So an
/// expression with thousands of operators needs no recursion.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) enum Step {
    Number(f64),
    /// The signal with the name at this index.
    Name(usize),
    Negate,
    Binary(Operator),
    Call(Function),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Operator {
    Add,
    Subtract,
    Multiply,
    Divide,
    Power,
}

impl Operator {
    pub(crate) fn symbol(self) -> char {
        match self {
            Self::Add => '+',
            Self::Subtract => '-',
            Self::Multiply => '*',
            Self::Divide => '/',
            Self::Power => '^',
        }
    }

    fn binding(self) -> u8 {
        match self {
            Self::Add | Self::Subtract => 1,
            Self::Multiply | Self::Divide => 2,
            Self::Power => 4,
        }
    }
}

/// How strong a minus in front of an operand binds.
const MINUS_BINDING: u8 = 3;

impl Expression {
    /// Read an expression. Everything that can be wrong without a result at hand is refused here, with the place in the
    /// text.
    pub fn parse(text: &str) -> Result<Self> {
        let text = text.trim();
        if text.len() > MOST_BYTES {
            return Err(Refusal::unsupported(WHAT, format!("the expression has {} bytes, and at most {MOST_BYTES} are read", text.len())));
        }
        let tokens = tokens(text)?;
        let mut reader = Reader { text, names: Vec::new(), steps: Vec::new(), pending: Vec::new(), nested: 0, arrays: 0 };
        let mut wants_operand = true;
        for token in &tokens {
            wants_operand = reader.take(token, wants_operand)?;
        }
        if wants_operand {
            return Err(refuse(text, text.len(), OPERAND));
        }
        reader.finish()?;
        let Reader { names, steps, .. } = reader;
        Ok(Self { text: text.to_owned(), tokens, names, steps, in_lower_case: false })
    }

    /// The same expression with the names of its signals in lower case, which is how ngspice writes every name. Names
    /// are compared exactly, so `V(OUT)` is no signal of ngspice without this.
    pub fn in_lower_case(mut self) -> Self {
        self.names.iter_mut().for_each(|name| name.make_ascii_lowercase());
        self.in_lower_case = true;
        self
    }

    /// The text, as it was given but for blanks around it.
    pub fn text(&self) -> &str {
        &self.text
    }

    /// The names of the signals and of the sweep that the expression uses.
    pub fn names(&self) -> &[String] {
        &self.names
    }

    pub(crate) fn steps(&self) -> &[Placed] {
        &self.steps
    }

    /// Where the text has a name of a result that it does not use as a name: `out-1` is a calculation here, but it can be
    /// a signal too. A name that can only be a name is none of these.
    pub(crate) fn mistakable(&self, name: &str) -> Option<usize> {
        if name.is_empty() || (is_word(name) && !name.eq_ignore_ascii_case(PI)) {
            return None;
        }
        // This keeps every place in the text where it is.
        let lower = self.in_lower_case.then(|| self.text.to_ascii_lowercase());
        let text = lower.as_deref().unwrap_or(&self.text);
        self.tokens.iter().enumerate().find_map(|(first, token)| {
            // A result can have a hundred thousand names, so what costs little comes first. The tokens are in order.
            let end = text[token.start..].starts_with(name).then_some(token.start + name.len())?;
            let last = self.tokens[first..].binary_search_by_key(&end, |token| token.end).ok()?;
            (last > 0 || matches!(token.kind, Kind::Number(_))).then_some(token.start)
        })
    }

    /// A refusal about a place in the text.
    pub(crate) fn refuse(&self, at: usize, reason: impl fmt::Display) -> Refusal {
        refuse(&self.text, at, reason)
    }
}

impl fmt::Display for Expression {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.text)
    }
}

/// The one constant with a name.
const PI: &str = "pi";
const OPERAND: &str = "expected a number, a signal, a function or a parenthesis";

fn refuse(text: &str, at: usize, reason: impl fmt::Display) -> Refusal {
    let place = match &text[at..] {
        "" => "at the end of the expression".to_owned(),
        rest => format!("at character {} of the expression, {}", text[..at].chars().count() + 1, excerpt(rest)),
    };
    Refusal::invalid(WHAT, format!("{place}: {reason}"))
}

/// What waits for its last operand or for its closing parenthesis.
enum Pending {
    Group,
    Call { function: Function, arguments: usize },
    Minus,
    Binary(Operator),
}

/// Puts the operators behind their operands, in the order of the calculation.
struct Reader<'a> {
    text: &'a str,
    names: Vec<String>,
    steps: Vec<Placed>,
    pending: Vec<(Pending, usize)>,
    /// The open parentheses.
    nested: usize,
    arrays: usize,
}

impl Reader<'_> {
    fn refuse(&self, at: usize, reason: impl fmt::Display) -> Refusal {
        refuse(self.text, at, reason)
    }

    /// Take a token where an operand has to come, or an operator. Returns whether an operand has to come next.
    fn take(&mut self, token: &Token, wants_operand: bool) -> Result<bool> {
        let at = token.start;
        match (&token.kind, wants_operand) {
            (Kind::Number(value), true) => self.steps.push(Placed { step: Step::Number(*value), at }),
            (Kind::Name(name), true) => {
                let known = self.names.iter().position(|known| known == name);
                let index = known.unwrap_or(self.names.len());
                if known.is_none() {
                    self.names.push(name.clone());
                }
                self.steps.push(Placed { step: Step::Name(index), at });
            }
            (Kind::Function(function), true) => {
                self.arrays += usize::from(function.needs_all_samples());
                if self.arrays > MOST_ARRAYS {
                    let reason =
                        format!("more than {MOST_ARRAYS} uses of deriv, integ and unwrapped_phase_deg. Derive a part of it as its own signal");
                    return Err(self.refuse(at, reason));
                }
                self.open(Pending::Call { function: *function, arguments: 1 }, at)?;
                return Ok(true);
            }
            (Kind::Open, true) => {
                self.open(Pending::Group, at)?;
                return Ok(true);
            }
            (Kind::Operator(Operator::Subtract), true) => {
                self.pending.push((Pending::Minus, at));
                return Ok(true);
            }
            (Kind::Operator(Operator::Multiply), true) if self.text[..at].ends_with('*') => {
                return Err(self.refuse(at, "a power is written with ^"));
            }
            (_, true) => return Err(self.refuse(at, OPERAND)),
            (Kind::Operator(operator), false) => {
                self.operator(*operator, at)?;
                return Ok(true);
            }
            (Kind::Comma, false) => {
                self.comma(at)?;
                return Ok(true);
            }
            (Kind::Close, false) => self.close(at)?,
            (_, false) => return Err(self.refuse(at, "expected an operator, such as *, or the end")),
        }
        Ok(false)
    }

    fn open(&mut self, pending: Pending, at: usize) -> Result<()> {
        self.nested += 1;
        if self.nested > MOST_NESTED {
            return Err(self.refuse(at, format!("parentheses are nested more than {MOST_NESTED} deep")));
        }
        self.pending.push((pending, at));
        Ok(())
    }

    fn operator(&mut self, operator: Operator, at: usize) -> Result<()> {
        if operator == Operator::Power {
            match self.pending.last() {
                Some(&(Pending::Minus, minus)) => {
                    let reason = "a minus in front of a power is read in two ways. Write -(a^b) or (-a)^b";
                    return Err(self.refuse(minus, reason));
                }
                Some((Pending::Binary(Operator::Power), _)) => {
                    return Err(self.refuse(at, "a power of a power is read in two ways. Write (a^b)^c or a^(b^c)"));
                }
                _ => {}
            }
        }
        self.settle(operator.binding());
        self.pending.push((Pending::Binary(operator), at));
        Ok(())
    }

    /// Finish the operators that bind at least as strong as `binding`, up to the last open parenthesis.
    fn settle(&mut self, binding: u8) {
        while let Some((pending, at)) = self.pending.pop() {
            let step = match pending {
                Pending::Minus if MINUS_BINDING >= binding => Step::Negate,
                Pending::Binary(operator) if operator.binding() >= binding => Step::Binary(operator),
                _ => {
                    self.pending.push((pending, at));
                    return;
                }
            };
            self.steps.push(Placed { step, at });
        }
    }

    fn comma(&mut self, at: usize) -> Result<()> {
        self.settle(0);
        match self.pending.last_mut() {
            Some((Pending::Call { function, arguments }, _)) if *arguments < function.arguments() => {
                *arguments += 1;
                Ok(())
            }
            _ => Err(self.refuse(at, "a comma only separates the two arguments of min and of max")),
        }
    }

    fn close(&mut self, at: usize) -> Result<()> {
        self.settle(0);
        self.nested = self.nested.saturating_sub(1);
        match self.pending.pop() {
            Some((Pending::Call { function, arguments }, start)) => {
                if arguments < function.arguments() {
                    let name = function.name();
                    let reason = format!(
                        "{name} takes two arguments, as {name}(a, b), and gives one of them for each sample. The {name} of a signal over \
                         the sweep is a measurement"
                    );
                    return Err(self.refuse(start, reason));
                }
                self.steps.push(Placed { step: Step::Call(function), at: start });
                Ok(())
            }
            Some((Pending::Group, _)) => Ok(()),
            _ => Err(self.refuse(at, "this parenthesis closes nothing")),
        }
    }

    fn finish(&mut self) -> Result<()> {
        self.settle(0);
        match self.pending.pop() {
            Some((_, at)) => Err(self.refuse(at, "a parenthesis is not closed")),
            None => Ok(()),
        }
    }
}

#[cfg(test)]
mod tests;
