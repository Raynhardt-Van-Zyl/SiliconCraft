//! One card: a statement on one logical line. [`Card::read`] and [`Card::render`] are inverses for
//! every card that `read` accepts.

use std::collections::HashSet;

use crate::expression::is_identifier;
use crate::source::read_source;
use crate::token::{BLANKS, Punctuation, Token, Tokens};
use crate::{DeviceInstance, Dialect, Directive, Model, Refusal, Result, Subcircuit, SubcircuitInstance, directive, folded};

const WHAT: &str = "netlist::parse";

/// A statement this crate reads.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Card {
    Include(String),
    /// Definitions of parameters, at least one.
    Param(Vec<(String, String)>),
    /// Nets, at least one.
    Global(Vec<String>),
    Model(Model),
    Directive(Directive),
    /// The start of a definition, with no devices or instances.
    Subckt(Subcircuit),
    Ends(Option<String>),
    End,
    Device(DeviceInstance),
    Instance(SubcircuitInstance),
}

impl Card {
    /// Read a logical line: no line breaks, continuations joined and comments removed.
    pub(crate) fn read(line: &str, dialect: Dialect) -> Result<Self> {
        if let Some(c) = line.chars().find(|c| c.is_control() && *c != '\t') {
            return Err(Refusal::invalid(WHAT, format!("the line has a control character, {c:?}")));
        }
        if comment_markers(line).next().is_some() {
            let reason = "';', '//' and '$' before a blank start a comment only in ngspice netlists, and only after a blank";
            return Err(Refusal::unsupported(WHAT, reason));
        }
        let line = line.trim_matches(BLANKS);
        let (head, rest) = line.split_once(BLANKS).unwrap_or((line, ""));
        if head.starts_with('.') {
            let head = folded(head);
            let is_directive = directive::CARDS.contains(&head.as_str());
            if dialect == Dialect::Cdl && (is_directive || matches!(head.as_str(), ".global" | ".model")) {
                return Err(Refusal::unsupported(WHAT, format!("the card {head:?} is not read in CDL")));
            }
            return match head.as_str() {
                _ if is_directive => Directive::read(&head, rest, dialect).map(Self::Directive),
                ".global" => read_global(rest, dialect),
                ".model" => Model::read(rest, dialect).map(Self::Model),
                ".include" => read_include(rest),
                ".param" => read_param(rest),
                ".subckt" => read_subckt(rest),
                ".ends" => read_ends(rest),
                ".end" if rest.is_empty() => Ok(Self::End),
                ".end" => Err(Refusal::invalid(WHAT, ".end has nothing after it")),
                ".control" | ".endc" => Err(Refusal::unsupported(WHAT, "a .control block, whose commands can run any program and write any file")),
                _ => Err(Refusal::unsupported(WHAT, format!("the control card {head:?}"))),
            };
        }
        match head.chars().next().map(|c| c.to_ascii_uppercase()) {
            Some(element @ ('M' | 'Q' | 'R' | 'C' | 'D' | 'L')) => read_device(element, line, dialect).map(Self::Device),
            Some(element @ ('V' | 'I')) => read_source(element, line, dialect).map(Self::Device),
            Some('X') => read_instance(line, dialect).map(Self::Instance),
            _ => Err(Refusal::unsupported(WHAT, format!("{head:?} is not an M, Q, R, C, D, L, V, I or X element"))),
        }
    }

    /// The card as one line. `read` returns an equal card, or the card cannot be written.
    pub(crate) fn render(&self, dialect: Dialect) -> String {
        let mut words: Vec<&str> = Vec::new();
        let mut parameters: &[(String, String)] = &[];
        let mut suffix = String::new();
        match self {
            Self::Include(path) => {
                let quote = match path {
                    path if path.contains('"') => "'",
                    path if path.is_empty() || path.contains(BLANKS) || path.contains('\'') => "\"",
                    _ => "",
                };
                return format!(".include {quote}{path}{quote}");
            }
            Self::Param(definitions) => {
                words.push(".param");
                parameters = definitions;
            }
            Self::Global(nets) => {
                words.push(".global");
                words.extend(nets.iter().map(String::as_str));
            }
            Self::Model(Model { name, kind, parameters: given }) => {
                words.extend([".model", name, kind]);
                parameters = given;
            }
            Self::Directive(directive) => return directive.render(),
            Self::Subckt(circuit) => {
                words.extend([".subckt", &circuit.name]);
                words.extend(circuit.ports.iter().map(String::as_str));
                parameters = &circuit.parameters;
            }
            Self::Ends(name) => {
                words.push(".ends");
                words.extend(name.as_deref());
            }
            Self::End => words.push(".end"),
            Self::Device(device) => {
                words.push(&device.name);
                words.extend(device.terminals.iter().map(String::as_str));
                let (value, model) = (device.value.as_deref(), device.model.as_deref());
                words.extend(if is_passive(device.element) { [value, model] } else { [model, value] }.into_iter().flatten());
                if let Some(stimulus) = &device.stimulus {
                    suffix = stimulus.render();
                }
                parameters = &device.parameters;
            }
            Self::Instance(instance) => {
                words.push(&instance.name);
                words.extend(instance.connections.iter().map(String::as_str));
                if dialect == Dialect::Cdl {
                    words.push("/");
                }
                words.push(&instance.subcircuit);
                parameters = &instance.parameters;
            }
        }
        let mut line = words.join(" ") + &suffix;
        for (name, value) in parameters {
            line.extend([" ", name.as_str(), "=", value.as_str()]);
        }
        line
    }
}

/// Where a comment marker stands in a line, whether or not it starts a comment there.
pub(crate) fn comment_markers(line: &str) -> impl Iterator<Item = usize> {
    line.char_indices().map(|(at, _)| at).filter(|&at| {
        let rest = &line[at..];
        rest.starts_with(';') || rest.starts_with("//") || rest.strip_prefix('$').is_some_and(|rest| rest.is_empty() || rest.starts_with(BLANKS))
    })
}

/// Whether `text` can stand in a netlist as the name of a net, device or subcircuit, by the rules under
/// "Names" in the [crate documentation](crate). A name that is taken, or that a circuit gives a meaning
/// to, such as the net `0`, is still a name. [`is_ground`](crate::is_ground) tells those of the ground.
pub fn is_name(text: &str) -> bool {
    comment_markers(text).next().is_none() && text != "/" && is_word(text)
}

fn is_word(text: &str) -> bool {
    let is_whole = |token: Token| matches!(token, Token::Word(word) if word == text);
    Tokens::read(text, Punctuation::Refused).is_ok_and(|mut tokens| tokens.next().is_some_and(is_whole) && tokens.next().is_none())
}

/// Elements whose value comes before their model.
pub(crate) fn is_passive(element: char) -> bool {
    matches!(element, 'R' | 'C' | 'L')
}

fn read_include(rest: &str) -> Result<Card> {
    let rest = rest.trim_matches(BLANKS);
    let path = match rest.chars().next() {
        Some(quote @ ('"' | '\'')) => rest[1..].strip_suffix(quote).filter(|path| !path.contains(quote)),
        _ => Some(rest).filter(|path| !path.contains([' ', '\t', '"', '\''])),
    };
    match path {
        Some(path) if !path.is_empty() => Ok(Card::Include(path.to_owned())),
        _ => Err(Refusal::invalid(WHAT, ".include takes one path, in quotes if it has blanks")),
    }
}

fn read_param(rest: &str) -> Result<Card> {
    let Fields { positional, parameters } = Fields::read(rest)?;
    if !positional.is_empty() || parameters.is_empty() {
        return Err(Refusal::invalid(WHAT, ".param takes name=value definitions"));
    }
    match parameters.iter().find(|(name, _)| !is_identifier(name)) {
        Some((name, _)) => Err(Refusal::unsupported(WHAT, format!("the parameter name {name:?} is not made of letters, digits and _"))),
        None => Ok(Card::Param(parameters)),
    }
}

fn read_global(rest: &str, dialect: Dialect) -> Result<Card> {
    if dialect == Dialect::Spice3 {
        return Err(Refusal::unsupported(WHAT, "SPICE3 has no .global card, and takes the nets of that name in each subcircuit for different ones"));
    }
    let nets = Tokens::read(rest, Punctuation::Refused)?.map(Token::into_name).collect::<Result<Vec<_>>>()?;
    if nets.is_empty() { Err(Refusal::invalid(WHAT, ".global names no net")) } else { Ok(Card::Global(nets)) }
}

fn read_subckt(rest: &str) -> Result<Card> {
    let Fields { positional, parameters } = Fields::read(rest)?;
    let mut names = positional.into_iter().map(Token::into_name);
    let name = names.next().ok_or_else(|| Refusal::invalid(WHAT, ".subckt has no name"))??;
    let ports = names.collect::<Result<Vec<_>>>()?;
    let mut seen = HashSet::new();
    for port in &ports {
        if port == "0" {
            let reason = "which is always ground: ngspice 42 ignores what an instance connects there; use a port with another name";
            return Err(Refusal::invalid(WHAT, format!("subcircuit {name:?} has port 0, {reason}")));
        }
        if !seen.insert(folded(port)) {
            return Err(Refusal::invalid(WHAT, format!("subcircuit {name:?} has port {port:?} twice")));
        }
    }
    Ok(Card::Subckt(Subcircuit { name, ports, parameters, ..Subcircuit::default() }))
}

fn read_ends(rest: &str) -> Result<Card> {
    let Fields { positional, parameters } = Fields::read(rest)?;
    let mut names = positional.into_iter().map(Token::into_name);
    let name = names.next().transpose()?;
    if names.next().is_some() || !parameters.is_empty() {
        return Err(Refusal::invalid(WHAT, ".ends takes at most the name of its subcircuit"));
    }
    Ok(Card::Ends(name))
}

fn read_device(element: char, line: &str, dialect: Dialect) -> Result<DeviceInstance> {
    let Fields { positional, parameters } = Fields::read(line)?;
    let mut fields = positional.into_iter();
    let name = fields.next().ok_or_else(|| Refusal::invalid(WHAT, "the element has no name"))?.into_name()?;
    let mut fields: Vec<_> = fields.collect();

    // What follows the terminals, by how many fields there are and whether a value can be told
    // from a name. `form` is the whole card, for the refusal.
    let last_is_value = fields.last().is_some_and(Token::is_like_a_value);
    let (terminals, form) = match element {
        'M' => ((fields.len() == 5).then_some(4), "drain gate source bulk model"),
        'D' => (matches!(fields.len(), 3 | 4).then_some(2), "anode cathode model [area]"),
        'Q' => {
            let terminals = match fields.len() {
                4 => Some(3),
                5 => Some(if last_is_value { 3 } else { 4 }),
                6 => Some(4),
                _ => None,
            };
            (terminals, "collector base emitter [substrate] model [area]")
        }
        _ => (matches!(fields.len(), 2..=4).then_some(2), "net net [value] [model]"),
    };
    let Some(terminals) = terminals else {
        let reason = format!("{name:?} has {} fields after its name; expected {form}, then name=value parameters", fields.len());
        return Err(Refusal::unsupported(WHAT, reason));
    };
    let mut tail = fields.split_off(terminals).into_iter();
    let (value, model) = if is_passive(element) {
        let first = tail.next();
        match tail.next() {
            Some(model) => (first, Some(model)),
            None if last_is_value => (first, None),
            None => (None, first),
        }
    } else {
        let model = tail.next();
        (tail.next(), model)
    };
    if value.is_none() && model.is_none() && parameters.is_empty() {
        return Err(Refusal::invalid(WHAT, format!("{name:?} has no value, model or parameters")));
    }
    if value.is_some() && !is_passive(element) && dialect == Dialect::Cdl {
        return Err(Refusal::unsupported(
            WHAT,
            format!("{name:?} has a number after its model, which CDL tools read differently; name the parameter"),
        ));
    }
    let terminals = fields.into_iter().map(Token::into_name).collect::<Result<_>>()?;
    let (value, model) = (value.map(Token::into_value).transpose()?, model.map(Token::into_model).transpose()?);
    Ok(DeviceInstance { name, element, terminals, value, model, parameters, stimulus: None })
}

fn read_instance(line: &str, dialect: Dialect) -> Result<SubcircuitInstance> {
    let Fields { mut positional, parameters } = Fields::read(line)?;
    let subcircuit = positional.pop();
    if dialect == Dialect::Cdl && positional.last() == Some(&Token::Word("/".into())) {
        positional.pop();
    }
    let mut names = positional.into_iter().map(Token::into_name);
    let (Some(name), Some(subcircuit)) = (names.next(), subcircuit) else {
        return Err(Refusal::invalid(WHAT, "the instance does not name a subcircuit"));
    };
    Ok(SubcircuitInstance { name: name?, connections: names.collect::<Result<_>>()?, subcircuit: subcircuit.into_name()?, parameters })
}

/// The fields of a card: words and expressions by position, then `name=value` parameters.
struct Fields {
    positional: Vec<Token>,
    parameters: Vec<(String, String)>,
}

impl Fields {
    fn read(text: &str) -> Result<Self> {
        let mut fields = Self { positional: Vec::new(), parameters: Vec::new() };
        let mut names = HashSet::new();
        let mut tokens = Tokens::read(text, Punctuation::Refused)?;
        while let Some(token) = tokens.next() {
            if tokens.eat(&Token::Equals) {
                let name = token.into_name()?;
                if !name.starts_with(|c: char| c.is_ascii_alphabetic() || c == '_') {
                    return Err(Refusal::invalid(WHAT, format!("the parameter name {name:?} does not start with a letter")));
                }
                // ngspice reads `params:w=1` as `w=1`, and drops `param:w=1` on an instance.
                if name.contains(':') {
                    return Err(Refusal::unsupported(WHAT, format!("the parameter name {name:?} has a colon; write it without what is before that")));
                }
                let Some(value) = tokens.next().filter(|value| *value != Token::Equals) else {
                    return Err(Refusal::invalid(WHAT, format!("the parameter {name:?} has no value")));
                };
                if !names.insert(folded(&name)) {
                    return Err(Refusal::invalid(WHAT, format!("the parameter {name:?} is given twice")));
                }
                fields.parameters.push((name, value.into_text()?));
            } else if token == Token::Equals {
                return Err(Refusal::invalid(WHAT, "an = has no parameter name before it"));
            } else if fields.parameters.is_empty() {
                fields.positional.push(token);
            } else {
                return Err(Refusal::unsupported(WHAT, format!("{:?} comes after a parameter and has no name=", token.into_text()?)));
            }
        }
        Ok(fields)
    }
}

#[cfg(test)]
mod tests;
