//! Device models: `.model` cards.

use std::collections::HashSet;

use crate::token::{Punctuation, Token, Tokens};
use crate::{Dialect, Refusal, Result, folded};

const WHAT: &str = "netlist::parse";

/// A `.model` card: `.model name kind(parameter=value ...)`.
///
/// Which parameters a kind of model has, and what they mean, is up to the simulator. This crate only keeps them.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Model {
    /// The name that devices use. A binned model is several cards, `nch.1`, `nch.2` and so on, and its devices use
    /// `nch`.
    pub name: String,
    /// The type of device, such as `nmos`, `npn`, `d` or `r`.
    pub kind: String,
    /// In the order of the card. A value is a number, an expression or a word, such as `4.8.2` for `version`.
    pub parameters: Vec<(String, String)>,
}

/// The kinds of model that only describe a device, first those of SPICE3 and then those that ngspice adds.
/// The code models of ngspice have kinds of their own and can start programs and read files. Its numerical
/// models write files.
const KINDS: [&str; 18] = ["r", "c", "sw", "csw", "urc", "ltra", "d", "npn", "pnp", "njf", "pjf", "nmos", "pmos", "nmf", "pmf", "l", "res", "vdmos"];
const SPICE3_KINDS: usize = 15;

impl Model {
    /// Read the rest of a card after `.model`. Parentheses around the parameters are optional, and commas may
    /// separate them.
    pub(crate) fn read(rest: &str, dialect: Dialect) -> Result<Self> {
        let mut tokens = Tokens::read(rest, Punctuation::Read)?;
        let missing = |what: &str| Refusal::invalid(WHAT, format!("the .model card has no {what}"));
        let name = tokens.next().ok_or_else(|| missing("name"))?.into_model()?;
        let kind = tokens.name(|| format!("the model {name:?} has no kind, such as nmos"))?;
        let kinds = if dialect == Dialect::Ngspice { &KINDS[..] } else { &KINDS[..SPICE3_KINDS] };
        if !kinds.contains(&folded(&kind).as_str()) {
            let reason = "is not a kind that is read; code models and numerical models can run programs and write files";
            return Err(Refusal::unsupported(WHAT, format!("{kind:?}, the kind of the model {name:?}, {reason}")));
        }
        let is_open = tokens.eat(&Token::Open);
        let mut parameters: Vec<(String, String)> = Vec::new();
        let mut seen = HashSet::new();
        while tokens.peek(0).is_some() && !(is_open && tokens.peek(0) == Some(&Token::Close)) {
            if !parameters.is_empty() {
                tokens.eat(&Token::Comma);
            }
            let parameter = tokens.name(|| format!("a comma ends the model {name:?}"))?;
            if !parameter.starts_with(|c: char| c.is_ascii_alphabetic() || c == '_') || !tokens.eat(&Token::Equals) {
                return Err(Refusal::unsupported(WHAT, format!("{parameter:?} stands where a parameter=value of the model {name:?} belongs")));
            }
            let value = match tokens.next() {
                Some(value @ (Token::Word(_) | Token::Expression(_))) => value.into_text()?,
                _ => return Err(Refusal::invalid(WHAT, format!("the parameter {parameter:?} of the model {name:?} has no value"))),
            };
            if !seen.insert(folded(&parameter)) {
                return Err(Refusal::invalid(WHAT, format!("the parameter {parameter:?} of the model {name:?} is given twice")));
            }
            parameters.push((parameter, value));
        }
        if is_open && !tokens.eat(&Token::Close) {
            return Err(Refusal::invalid(WHAT, format!("the parenthesis of the model {name:?} is not closed")));
        }
        tokens.end("nothing after the parameters of a model")?;
        Ok(Self { name, kind, parameters })
    }
}

/// The name by which devices use the model `name`, if that looks like one bin of several: `nch` for `nch.12`.
pub(crate) fn bin_of(name: &str) -> Option<&str> {
    name.rsplit_once('.')
        .filter(|(base, bin)| !base.is_empty() && !bin.is_empty() && bin.bytes().all(|byte| byte.is_ascii_digit()))
        .map(|(base, _)| base)
}

#[cfg(test)]
mod tests;
