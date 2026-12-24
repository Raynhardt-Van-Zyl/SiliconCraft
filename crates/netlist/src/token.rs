//! A card as words, expressions and separators.

use std::vec::IntoIter;

use crate::expression::is_identifier;
use crate::{Refusal, Result, folded, number};

const WHAT: &str = "netlist::parse";

/// The characters that separate words.
pub(crate) const BLANKS: [char; 2] = [' ', '\t'];

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Token {
    Word(String),
    /// Text in braces or single quotes, delimiters included.
    Expression(String),
    Equals,
    Open,
    Close,
    Comma,
}

/// Whether parentheses and commas are tokens. Where they are not, a word with one of them is refused.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Punctuation {
    Refused,
    Read,
}

/// The tokens of a card that are not read yet.
#[derive(Debug)]
pub(crate) struct Tokens(IntoIter<Token>);

impl Token {
    pub(crate) fn into_text(self) -> Result<String> {
        match self {
            Self::Word(text) if text == "/" => Err(Refusal::unsupported(WHAT, "a lone / only separates the subcircuit of a CDL instance")),
            Self::Word(text) | Self::Expression(text) => Ok(text),
            Self::Equals => Ok("=".into()),
            Self::Open => Ok("(".into()),
            Self::Close => Ok(")".into()),
            Self::Comma => Ok(",".into()),
        }
    }

    pub(crate) fn into_name(self) -> Result<String> {
        match self {
            Self::Word(_) => self.into_text(),
            Self::Expression(text) => Err(Refusal::invalid(WHAT, format!("the expression {text} stands where a name belongs"))),
            token => Err(Refusal::invalid(WHAT, format!("{:?} stands where a name belongs", token.into_text()?))),
        }
    }

    /// Whether this can only be a value: an expression, or a word that starts as a number does.
    pub(crate) fn is_like_a_value(&self) -> bool {
        match self {
            Self::Word(text) => text.starts_with(|c: char| c.is_ascii_digit() || matches!(c, '+' | '-' | '.')),
            Self::Expression(_) => true,
            _ => false,
        }
    }

    pub(crate) fn into_value(self) -> Result<String> {
        if let Self::Word(text) = &self {
            number::split(text)?;
        }
        self.into_text()
    }

    pub(crate) fn into_model(self) -> Result<String> {
        let model = self.into_name()?;
        if number::split(&model).is_ok() {
            return Err(Refusal::invalid(WHAT, format!("the number {model:?} stands where a model name belongs")));
        }
        if model.eq_ignore_ascii_case("off") {
            return Err(Refusal::unsupported(WHAT, "the OFF flag"));
        }
        Ok(model)
    }
}

impl Tokens {
    pub(crate) fn read(text: &str, punctuation: Punctuation) -> Result<Self> {
        let punctuated = punctuation == Punctuation::Read;
        let ends_word = |c: char| matches!(c, ' ' | '\t' | '=' | '{' | '\'') || (punctuated && matches!(c, '(' | ')' | ','));
        let mut tokens = Vec::new();
        let mut rest = text.trim_start_matches(BLANKS);
        while let Some(first) = rest.chars().next() {
            let separator = match first {
                '=' => Some(Token::Equals),
                '(' if punctuated => Some(Token::Open),
                ')' if punctuated => Some(Token::Close),
                ',' if punctuated => Some(Token::Comma),
                _ => None,
            };
            if let Some(separator) = separator {
                tokens.push(separator);
                rest = rest[1..].trim_start_matches(BLANKS);
                continue;
            }
            let is_expression = matches!(first, '{' | '\'');
            let length = if is_expression { expression_length(rest)? } else { rest.find(ends_word).unwrap_or(rest.len()) };
            let (token, tail) = rest.split_at(length);
            if !token.chars().all(|c| c.is_ascii_graphic() || BLANKS.contains(&c)) {
                return Err(Refusal::unsupported(WHAT, format!("{token:?} is not printable ASCII")));
            }
            tokens.push(if is_expression { Token::Expression(token.to_owned()) } else { read_word(token)? });
            if tail.starts_with(|c: char| matches!(c, '{' | '\'') || !ends_word(c)) {
                return Err(Refusal::unsupported(WHAT, format!("nothing separates {token:?} from the text after it")));
            }
            rest = tail.trim_start_matches(BLANKS);
        }
        Ok(Self(tokens.into_iter()))
    }

    /// The token that is `ahead` tokens after the next one.
    pub(crate) fn peek(&self, ahead: usize) -> Option<&Token> {
        self.0.as_slice().get(ahead)
    }

    /// Whether the next token was `token`, which is then taken.
    pub(crate) fn eat(&mut self, token: &Token) -> bool {
        self.peek(0) == Some(token) && self.next().is_some()
    }

    /// Take the next token as a name. `missing` is the refusal if the card has ended.
    pub(crate) fn name(&mut self, missing: impl FnOnce() -> String) -> Result<String> {
        self.next().ok_or_else(|| Refusal::invalid(WHAT, missing()))?.into_name()
    }

    /// Take the next token if it is a value: a number, an expression, or if `takes_names` the name of a parameter
    /// without delimiters. The words in `keywords` are no values, and neither is a word before `=` or `(`.
    pub(crate) fn value(&mut self, keywords: &[&str], takes_names: bool) -> Result<Option<String>> {
        match self.peek(0) {
            Some(Token::Expression(_)) => {}
            Some(Token::Word(_)) if matches!(self.peek(1), Some(Token::Equals | Token::Open)) => return Ok(None),
            Some(Token::Word(word)) if word.starts_with(|c: char| c.is_ascii_digit() || matches!(c, '+' | '-' | '.')) => {
                number::split(word)?;
            }
            Some(Token::Word(word)) if is_identifier(word) && !keywords.contains(&folded(word).as_str()) => {
                if !takes_names {
                    return Err(Refusal::unsupported(WHAT, format!("{word:?} is not a number; put a parameter in braces")));
                }
            }
            _ => return Ok(None),
        }
        self.next().map(Token::into_text).transpose()
    }

    /// Take the next token as a value, which has to be there. `field` names it in the refusal.
    pub(crate) fn required_value(&mut self, field: &str, keywords: &[&str], takes_names: bool) -> Result<String> {
        if let Some(value) = self.value(keywords, takes_names)? {
            return Ok(value);
        }
        let found = self.next().map(Token::into_text).transpose()?.map_or("nothing".to_owned(), |text| format!("{text:?}"));
        Err(Refusal::invalid(WHAT, format!("{field} should be a number or an expression in braces, and there is {found}")))
    }

    /// Refuse whatever is left. `expected` says what the card takes.
    pub(crate) fn end(&mut self, expected: &str) -> Result<()> {
        match self.next() {
            None => Ok(()),
            Some(token) => Err(Refusal::unsupported(WHAT, format!("{:?} is left over; expected {expected}", token.into_text()?))),
        }
    }
}

impl Iterator for Tokens {
    type Item = Token;

    fn next(&mut self) -> Option<Token> {
        self.0.next()
    }
}

/// A word, unless some tool would read it as something other than a name or a value.
fn read_word(word: &str) -> Result<Token> {
    if word.contains([',', ';', '(', ')', '}', '"']) || word.starts_with(['*', '$']) || word.ends_with(['$', '\\', ':']) {
        return Err(Refusal::unsupported(WHAT, format!("{word:?} is neither a name nor a value")));
    }
    if folded(word).contains("params:") {
        return Err(Refusal::unsupported(WHAT, format!("{word:?}: ngspice 42 takes params: out of a word; write it without that")));
    }
    Ok(Token::Word(word.to_owned()))
}

/// The length of the expression `text` starts with. Quotes and braces do not mix, so there is one
/// way to read it.
fn expression_length(text: &str) -> Result<usize> {
    let quoted = text.starts_with('\'');
    let mut depth = 0_usize;
    for (at, c) in text.char_indices() {
        match c {
            '\'' if quoted && at > 0 => return Ok(at + 1),
            '\'' if quoted => {}
            '{' if !quoted => depth += 1,
            '}' if !quoted => {
                depth -= 1;
                if depth == 0 {
                    return Ok(at + 1);
                }
            }
            '\'' | '"' | '{' | '}' => return Err(Refusal::unsupported(WHAT, format!("{c} inside an expression"))),
            _ => {}
        }
    }
    Err(Refusal::invalid(WHAT, "an expression is not closed"))
}
