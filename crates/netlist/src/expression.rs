//! Parameter expressions: text to a list of steps, and the steps to a value.
//!
//! The crate documentation has the grammar.

use crate::rational::Rational;
use crate::scope::{Meaning, Names, Symbol, found_number};
use crate::{Refusal, Result, brief, number};

const WHAT: &str = "netlist::resolve_parameters";

/// How deep parentheses and braces may nest. It bounds the recursion of the reader, and evaluation has none.
const MAX_NESTING: usize = 100;

/// Operators that some simulator has and this grammar does not, longest first.
const REFUSED: [&str; 20] = ["&&", "||", "==", "!=", "<>", "<=", ">=", "<<", ">>", "^", "%", "\\", "<", ">", "&", "|", "?", ":", "!", "~"];

/// The steps that compute an expression, each from the results of earlier ones. The last step gives
/// the value. A list cannot overflow the stack, as a tree would for `1+1+1+...`.
#[derive(Debug, Clone)]
pub(crate) struct Expression {
    steps: Vec<Step>,
}

#[derive(Debug, Clone, Copy)]
enum Step {
    Number(Rational),
    /// A number with the scale factor `MIL`, taken as 25.4e-6.
    Mil(Rational),
    Name(Symbol),
    /// A value after signs, with whether they negate it. `+kind` is a calculation too, so a word is refused there.
    Signed(bool, usize),
    Binary(Operator, usize, usize),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Operator {
    Add,
    Subtract,
    Multiply,
    Divide,
    Power,
}

/// Whether text without delimiters reads as an expression rather than as a word.
pub(crate) fn is_like_an_expression(text: &str) -> bool {
    text.starts_with(|c: char| c.is_ascii_digit() || matches!(c, '.' | '{' | '\''))
        || text.contains(['+', '-', '*', '/', '^', '%', '?', '<', '>', '&', '|', '(', ')'])
}

/// Whether `name` can be written in an expression: letters, digits and `_`, with no digit first.
pub(crate) fn is_identifier(name: &str) -> bool {
    name.starts_with(|c: char| c.is_ascii_alphabetic() || c == '_') && name.chars().all(is_identifier_character)
}

fn is_identifier_character(c: char) -> bool {
    c.is_ascii_alphanumeric() || c == '_'
}

impl Expression {
    /// Read an expression in braces, in single quotes or without delimiters.
    pub(crate) fn read(text: &str, names: Names<'_>) -> Result<Self> {
        let (at, end) = match text.strip_prefix('\'') {
            None => (0, text.len()),
            Some(rest) if rest.ends_with('\'') => (1, text.len() - 1),
            Some(_) => return Err(Refusal::invalid(WHAT, "a single quote is not closed")),
        };
        // Braces group like parentheses, so those around the whole text need no rule of their own.
        let mut reader = Reader { text: &text[..end], at, nesting: 0, names, steps: Vec::new() };
        reader.sum()?;
        match reader.peek() {
            None => Ok(Self { steps: reader.steps }),
            Some(_) => Err(reader.unexpected("nothing more")),
        }
    }

    /// The parameter, if this is only the name of one. The value of any other expression is a number.
    pub(crate) fn name(&self) -> Option<Symbol> {
        if let [Step::Name(symbol)] = self.steps[..] { Some(symbol) } else { None }
    }

    /// How many steps there are to evaluate.
    pub(crate) fn steps(&self) -> usize {
        if self.has_mil() { 2 * self.steps.len() } else { self.steps.len() }
    }

    fn has_mil(&self) -> bool {
        self.steps.iter().any(|step| matches!(step, Step::Mil(_)))
    }

    pub(crate) fn symbols(&self) -> impl Iterator<Item = Symbol> {
        self.steps.iter().filter_map(|step| if let Step::Name(symbol) = step { Some(*symbol) } else { None })
    }

    /// The value, given what each name means. An expression that is one name means what the name
    /// means, which may be a word. `refuse` makes the error for a fault in this expression, as
    /// opposed to one that a name already had. A value that depends on what `MIL` means is refused.
    pub(crate) fn evaluate<'a, E>(
        &self,
        find: impl Fn(Symbol) -> std::result::Result<Meaning<'a>, E>,
        refuse: impl Fn(Refusal) -> E,
    ) -> std::result::Result<Meaning<'a>, E> {
        if let Some(symbol) = self.name() {
            return find(symbol);
        }
        let meaning = self.calculate(&find, &refuse, Rational::ONE)?;
        let (true, Meaning::Number(number)) = (self.has_mil(), meaning) else { return Ok(meaning) };
        match self.calculate(&find, &refuse, Rational::MILLI_IN_MIL) {
            Ok(Meaning::Number(other)) if other == number => Ok(meaning),
            Ok(Meaning::Number(other)) => Err(refuse(mil_is_ambiguous(&number.shown(), &other.shown()))),
            _ => Err(refuse(mil_is_ambiguous(&number.shown(), "none"))),
        }
    }

    /// The value of a calculation. `mil` is what the scale factor `MIL` means, in units of 25.4e-6.
    fn calculate<'a, E>(
        &self,
        find: &impl Fn(Symbol) -> std::result::Result<Meaning<'a>, E>,
        refuse: &impl Fn(Refusal) -> E,
        mil: Rational,
    ) -> std::result::Result<Meaning<'a>, E> {
        let mut results: Vec<Rational> = Vec::with_capacity(self.steps.len());
        for step in &self.steps {
            let result = match *step {
                Step::Number(number) => Ok(number),
                Step::Mil(number) => number.times(mil),
                Step::Name(symbol) => match find(symbol)? {
                    Meaning::Varies => return Ok(Meaning::Varies),
                    meaning => found_number(meaning),
                },
                Step::Signed(negative, operand) => Ok(if negative { results[operand].negated() } else { results[operand] }),
                Step::Binary(operator, left, right) => {
                    let (left, right) = (results[left], results[right]);
                    match operator {
                        Operator::Add => left.plus(right),
                        Operator::Subtract => left.plus(right.negated()),
                        Operator::Multiply => left.times(right),
                        Operator::Divide => left.divided_by(right),
                        Operator::Power => left.power(right),
                    }
                }
            };
            results.push(result.map_err(refuse)?);
        }
        results.last().copied().map(Meaning::Number).ok_or_else(|| refuse(Refusal::invalid(WHAT, "it is empty")))
    }
}

/// The refusal for a value that is one thing where `MIL` is 25.4e-6, and another where it is a thousandth.
pub(crate) fn mil_is_ambiguous(here: &str, there: &str) -> Refusal {
    let reason = "MIL is 25.4e-6 to some simulators, and a thousandth to ngspice 42 in a parameter or an expression";
    Refusal::unsupported(WHAT, format!("{reason}, so the value is {here} or {there}; write the number without MIL"))
}

/// Reads by recursive descent, one method for each rule of the grammar. Each returns the step that
/// holds its result.
struct Reader<'t> {
    text: &'t str,
    /// The position of the next character, in bytes.
    at: usize,
    nesting: usize,
    names: Names<'t>,
    steps: Vec<Step>,
}

impl<'t> Reader<'t> {
    fn sum(&mut self) -> Result<usize> {
        let mut left = self.product()?;
        while let Some(operator @ (Operator::Add | Operator::Subtract)) = self.operator()? {
            self.at += 1;
            let right = self.product()?;
            left = self.push(Step::Binary(operator, left, right));
        }
        Ok(left)
    }

    fn product(&mut self) -> Result<usize> {
        let mut left = self.signed()?;
        while let Some(operator @ (Operator::Multiply | Operator::Divide)) = self.operator()? {
            self.at += 1;
            let right = self.signed()?;
            left = self.push(Step::Binary(operator, left, right));
        }
        Ok(left)
    }

    fn signed(&mut self) -> Result<usize> {
        let (minuses, base) = (self.signs(), self.atom()?);
        if self.operator()? != Some(Operator::Power) {
            return Ok(self.with_signs(minuses, base));
        }
        if minuses.is_some_and(|minuses| minuses > 0) {
            return Err(self.ambiguous("a minus sign before a power, which some simulators apply first and others last"));
        }
        self.at += 2;
        let (minuses, exponent) = (self.signs(), self.atom()?);
        if self.operator()? == Some(Operator::Power) {
            return Err(self.ambiguous("a power of a power, which some simulators read from the left and others from the right"));
        }
        let exponent = self.with_signs(minuses, exponent);
        Ok(self.push(Step::Binary(Operator::Power, base, exponent)))
    }

    /// Skip signs. Returns how many of them are minus signs, or nothing if there are no signs.
    fn signs(&mut self) -> Option<usize> {
        let mut minuses = None;
        while let Some(sign @ ('+' | '-')) = self.peek() {
            self.at += 1;
            minuses = Some(minuses.unwrap_or(0) + usize::from(sign == '-'));
        }
        minuses
    }

    fn atom(&mut self) -> Result<usize> {
        match self.peek() {
            Some(open @ ('(' | '{')) => {
                if self.nesting == MAX_NESTING {
                    return Err(Refusal::unsupported(WHAT, format!("more than {MAX_NESTING} parentheses and braces inside each other")));
                }
                self.nesting += 1;
                self.at += 1;
                let inner = self.sum()?;
                let close = if open == '(' { ')' } else { '}' };
                if self.peek() != Some(close) {
                    return Err(self.unexpected(&format!("{close:?}")));
                }
                self.at += 1;
                self.nesting -= 1;
                Ok(inner)
            }
            Some(c) if c.is_ascii_digit() || c == '.' => {
                let text = self.take(number_length(self.rest()));
                let number = Rational::read(text)?;
                let is_mil = number::split(text)?.is_mil();
                Ok(self.push(if is_mil { Step::Mil(number) } else { Step::Number(number) }))
            }
            Some(c) if is_identifier_character(c) => {
                let start = self.at;
                let rest = self.rest();
                let name = self.take(rest.find(|c| !is_identifier_character(c)).unwrap_or(rest.len()));
                if self.peek() == Some('(') {
                    let reason = format!("the function {} at character {}", brief(name), start + 1);
                    return Err(Refusal::unsupported(WHAT, reason));
                }
                let symbol = self.names.find(name).ok_or_else(|| {
                    let reason = "is not defined: this circuit has no such parameter, no .param outside the subcircuits defines it, and included files are not read";
                    Refusal::invalid(WHAT, format!("{} at character {} {reason}", brief(name), start + 1))
                })?;
                Ok(self.push(Step::Name(symbol)))
            }
            _ => Err(self.unexpected("a number, a name or a parenthesis")),
        }
    }

    /// The next operator, without moving past it. There is none at the end or before a closing
    /// parenthesis.
    fn operator(&mut self) -> Result<Option<Operator>> {
        Ok(Some(match self.peek() {
            None | Some(')' | '}') => return Ok(None),
            Some('+') => Operator::Add,
            Some('-') => Operator::Subtract,
            Some('*') if self.rest().starts_with("**") => Operator::Power,
            Some('*') => Operator::Multiply,
            Some('/') => Operator::Divide,
            Some(_) => return Err(self.unexpected("an operator")),
        }))
    }

    fn peek(&mut self) -> Option<char> {
        self.at = self.text.len() - self.rest().trim_start_matches(crate::token::BLANKS).len();
        self.rest().chars().next()
    }

    fn rest(&self) -> &'t str {
        &self.text[self.at..]
    }

    fn take(&mut self, length: usize) -> &'t str {
        let taken = &self.text[self.at..self.at + length];
        self.at += length;
        taken
    }

    fn push(&mut self, step: Step) -> usize {
        self.steps.push(step);
        self.steps.len() - 1
    }

    fn with_signs(&mut self, minuses: Option<usize>, operand: usize) -> usize {
        minuses.map_or(operand, |minuses| self.push(Step::Signed(minuses % 2 == 1, operand)))
    }

    fn ambiguous(&self, construct: &str) -> Refusal {
        Refusal::unsupported(WHAT, format!("{construct}, before character {}; add parentheses", self.at + 1))
    }

    /// The refusal for the text at the current position, where `expected` belongs.
    fn unexpected(&self, expected: &str) -> Refusal {
        let place = self.at + 1;
        let Some(found) = self.rest().chars().next() else {
            return Refusal::invalid(WHAT, format!("it ends where {expected} belongs"));
        };
        match REFUSED.iter().find(|operator| self.rest().starts_with(**operator)) {
            Some(&"^") => {
                let reason = "is a power in some simulators and an exclusive or in others; write ** for a power";
                Refusal::unsupported(WHAT, format!("the operator ^ at character {place} {reason}"))
            }
            Some(operator) => Refusal::unsupported(WHAT, format!("the operator {operator} at character {place}")),
            None => Refusal::invalid(WHAT, format!("{found:?} at character {place} stands where {expected} belongs")),
        }
    }
}

/// The length of the number `text` starts with, including the letters after it. A sign belongs to
/// it only in an exponent, so `2e-3` is one number and `2-3` is not.
fn number_length(text: &str) -> usize {
    let decimal = text.find(|c: char| !c.is_ascii_digit() && c != '.').unwrap_or(text.len());
    let mut end = decimal;
    if let Some(exponent) = text[decimal..].strip_prefix(['e', 'E']) {
        let digits = exponent.strip_prefix(['+', '-']).unwrap_or(exponent);
        if digits.starts_with(|c: char| c.is_ascii_digit()) {
            end = text.len() - digits.len();
        }
    }
    let rest = &text[end..];
    end + rest.find(|c| !is_identifier_character(c) && c != '.').unwrap_or(rest.len())
}

#[cfg(test)]
mod tests;
