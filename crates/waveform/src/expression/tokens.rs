//! The words of an expression.

use super::function::{Function, instead_of};
use super::{Operator, PI, refuse};
use crate::Result;

#[derive(Debug, Clone, PartialEq)]
pub(super) struct Token {
    pub(super) kind: Kind,
    /// The bytes of the text that it takes.
    pub(super) start: usize,
    pub(super) end: usize,
}

#[derive(Debug, Clone, PartialEq)]
pub(super) enum Kind {
    Number(f64),
    Name(String),
    /// A function with its opening parenthesis.
    Function(Function),
    Open,
    Close,
    Comma,
    Operator(Operator),
}

/// The scale factors of SPICE that have one meaning, with their powers of ten.
const SCALES: [(&str, i32); 9] = [("t", 12), ("g", 9), ("meg", 6), ("k", 3), ("m", -3), ("u", -6), ("n", -9), ("p", -12), ("f", -15)];

pub(super) fn tokens(text: &str) -> Result<Vec<Token>> {
    let mut tokens = Vec::new();
    let mut start = 0;
    while let Some(c) = text[start..].chars().next() {
        if c.is_whitespace() {
            start += c.len_utf8();
            continue;
        }
        let (kind, length) = match c {
            '(' => (Kind::Open, 1),
            ')' => (Kind::Close, 1),
            ',' => (Kind::Comma, 1),
            '+' => (Kind::Operator(Operator::Add), 1),
            '-' => (Kind::Operator(Operator::Subtract), 1),
            '*' => (Kind::Operator(Operator::Multiply), 1),
            '/' => (Kind::Operator(Operator::Divide), 1),
            '^' => (Kind::Operator(Operator::Power), 1),
            '\'' => quoted(text, start)?,
            '0'..='9' | '.' => number(text, start)?,
            _ if starts_word(c) => word(text, start)?,
            '"' => return Err(refuse(text, start, "the name of a signal goes in single quotes")),
            _ => {
                let reason = "this character has no meaning here. The operators are + - * / and ^, and a name with other characters goes in \
                              single quotes";
                return Err(refuse(text, start, reason));
            }
        };
        tokens.push(Token { kind, start, end: start + length });
        start += length;
    }
    Ok(tokens)
}

fn starts_word(c: char) -> bool {
    c.is_alphabetic() || "_@#$".contains(c)
}

/// Whether a character is part of a word, such as `x1.out`, `v1#branch` or `@m1[id]`.
fn continues_word(c: char) -> bool {
    starts_word(c) || c.is_ascii_digit() || ".:[]".contains(c)
}

/// Whether a name can only be read as a name: a word, or a net in `v()` or `i()`.
pub(super) fn is_word(name: &str) -> bool {
    let is_net = |name: &str| !name.contains(is_special) && !name.is_empty();
    let net = name.strip_prefix(['v', 'V', 'i', 'I']).and_then(|net| net.strip_prefix('('));
    match net.and_then(|net| net.split_once(')')) {
        Some((net, rest)) => is_net(net) && (rest.is_empty() || rest.starts_with('#') && rest.chars().all(continues_word)),
        None => name.starts_with(starts_word) && name.chars().all(continues_word),
    }
}

/// Whether a character in the name of a net asks for quotes around the name.
fn is_special(c: char) -> bool {
    c.is_whitespace() || c.is_control() || "+-*/^(),'\"".contains(c)
}

fn quoted(text: &str, start: usize) -> Result<(Kind, usize)> {
    let mut name = String::new();
    let mut end = start + 1;
    while let Some(length) = text[end..].find('\'') {
        name.push_str(&text[end..end + length]);
        end += length + 1;
        if !text[end..].starts_with('\'') {
            if name.is_empty() {
                return Err(refuse(text, start, "there is no name between the quotes"));
            }
            return Ok((Kind::Name(name), end - start));
        }
        name.push('\'');
        end += 1;
    }
    Err(refuse(text, start, "a single quote is not closed"))
}

/// A number with an exponent or one of the scale factors of SPICE. Nothing else may follow it.
fn number(text: &str, start: usize) -> Result<(Kind, usize)> {
    let rest = &text[start..];
    let digits = |from: usize| rest[from..].bytes().take_while(u8::is_ascii_digit).count();
    let mut end = digits(0);
    if rest[end..].starts_with('.') {
        end += 1 + digits(end + 1);
    }
    let mantissa = &rest[..end];
    if !mantissa.contains(|c: char| c.is_ascii_digit()) {
        return Err(refuse(text, start, "expected a digit beside the point"));
    }
    if rest[end..].starts_with(['e', 'E']) {
        let sign = usize::from(rest[end + 1..].starts_with(['+', '-']));
        let exponent = digits(end + 1 + sign);
        if exponent > 0 {
            end += 1 + sign + exponent;
        }
    }
    let has_exponent = end > mantissa.len();
    let suffix = &rest[end..];
    let suffix = &suffix[..suffix.find(|c: char| !continues_word(c)).unwrap_or(suffix.len())];
    let lower = suffix.to_ascii_lowercase();
    let scale = SCALES.iter().find(|(name, _)| *name == lower);
    let whole = &rest[..end + suffix.len()];
    let value = match (suffix, scale) {
        ("", _) => whole.parse(),
        ("M", _) => return Err(refuse(text, start, "SPICE reads M as a thousandth, and others as a million. Write m or meg")),
        ("F", _) => return Err(refuse(text, start, "F can be a femto or a farad. Write f for a femto, and leave units out")),
        (_, Some((_, power))) if !has_exponent => format!("{mantissa}e{power}").parse(),
        (_, Some(_)) => return Err(refuse(text, start, "a number has an exponent or a scale factor, and not both")),
        _ => {
            let reason = match lower.as_str() {
                "mil" => "mil can be 25.4e-6 or a thousandth. Write the number out".to_owned(),
                "a" => "a can be an atto or an ampere. Write e-18, or leave the unit out".to_owned(),
                _ => {
                    let scales = SCALES.map(|(name, _)| name).join(", ");
                    format!(
                        "{whole:?} is not a number. The scale factors are {scales}, and a number has no unit. A name that starts with a digit goes \
                         in single quotes"
                    )
                }
            };
            return Err(refuse(text, start, reason));
        }
    };
    let is_zero = !mantissa.contains(|c: char| matches!(c, '1'..='9'));
    match value {
        Ok(value) if f64::is_finite(value) && (value != 0.0 || is_zero) => Ok((Kind::Number(value), whole.len())),
        _ => Err(refuse(text, start, "this number is beyond the range of a double")),
    }
}

/// A signal, a function or a constant.
fn word(text: &str, start: usize) -> Result<(Kind, usize)> {
    let rest = &text[start..];
    let length = rest.find(|c: char| !continues_word(c)).unwrap_or(rest.len());
    let word = &rest[..length];
    let lower = word.to_ascii_lowercase();
    let is_net = lower == "v" || lower == "i";
    if is_net && rest[length..].starts_with('(') {
        return net(text, start, length + 1);
    }
    let after = rest[length..].trim_start();
    match (Function::named(&lower), after.starts_with('(')) {
        (Some(function), true) => Ok((Kind::Function(function), rest.len() - after.len() + 1)),
        (Some(function), false) => {
            let name = function.name();
            Err(refuse(
                text,
                start,
                format!("{name} is a function and needs its argument, as {name}(...). A signal with this name goes in single quotes"),
            ))
        }
        (None, true) if is_net => Err(refuse(text, start, format!("write {word}(...) without a blank before the parenthesis"))),
        (None, true) => Err(refuse(text, start, format!("there is no function {}: {}", crate::excerpt(word), instead_of(&lower)))),
        (None, false) if lower == PI => Ok((Kind::Number(std::f64::consts::PI), length)),
        (None, false) => Ok((Kind::Name(word.to_owned()), length)),
    }
}

/// `v(net)` or `i(source)`, and what may follow it, as in `v(out)#branch`. `inside` is where the net starts in the rest
/// of the text.
fn net(text: &str, start: usize, inside: usize) -> Result<(Kind, usize)> {
    let rest = &text[start..];
    let Some(length) = rest[inside..].find(')') else {
        return Err(refuse(text, start, "a parenthesis is not closed"));
    };
    let (kind, net) = (&rest[..inside], &rest[inside..inside + length]);
    if let Some(special) = net.chars().find(|c| is_special(*c)) {
        let whole = crate::excerpt(&rest[..inside + length + 1]);
        let whole = whole.trim_matches('"');
        let reason = match special {
            ',' => format!("SPICE takes {whole} for a difference. Write it as {kind}...)-{kind}...), or put a name with a comma in single quotes"),
            '(' => format!("{kind}...) takes the name of a net and no calculation. A name with a parenthesis goes in single quotes"),
            '\'' | '"' => format!("put the whole name in single quotes, as '{kind}...)'"),
            c if c.is_whitespace() || c.is_control() => format!("write the name without blanks, as {kind}out)"),
            c => format!(
                "{whole} can be one signal, whose name has a {c} in it, or a calculation. Write '{whole}', in single quotes, for the signal, \
                 or {kind}...) for each signal of the calculation"
            ),
        };
        return Err(refuse(text, start, reason));
    }
    if net.is_empty() {
        return Err(refuse(text, start, format!("{kind}) has no name in it")));
    }
    let mut end = inside + length + 1;
    if rest[end..].starts_with('#') {
        end += rest[end..].find(|c: char| !continues_word(c)).unwrap_or(rest.len() - end);
    }
    Ok((Kind::Name(rest[..end].to_owned()), end))
}
