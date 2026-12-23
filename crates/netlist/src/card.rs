//! One card: a statement on one logical line. [`Card::read`] and [`Card::render`] are inverses for
//! every card that `read` accepts.

use std::collections::HashSet;

use crate::expression::is_identifier;
use crate::{DeviceInstance, Dialect, Refusal, Result, Subcircuit, SubcircuitInstance, folded, number};

const WHAT: &str = "netlist::parse";

/// The characters that separate words.
pub(crate) const BLANKS: [char; 2] = [' ', '\t'];

/// A statement this crate reads.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Card {
    Include(String),
    /// Definitions of parameters, at least one.
    Param(Vec<(String, String)>),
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
            return match head.to_ascii_lowercase().as_str() {
                ".include" => read_include(rest),
                ".param" => read_param(rest),
                ".subckt" => read_subckt(rest),
                ".ends" => read_ends(rest),
                ".end" if rest.is_empty() => Ok(Self::End),
                ".end" => Err(Refusal::invalid(WHAT, ".end has nothing after it")),
                _ => Err(Refusal::unsupported(WHAT, format!("the control card {head:?}"))),
            };
        }
        match head.chars().next().map(|c| c.to_ascii_uppercase()) {
            Some(element @ ('M' | 'Q' | 'R' | 'C' | 'D' | 'L')) => read_device(element, line, dialect).map(Self::Device),
            Some('X') => read_instance(line, dialect).map(Self::Instance),
            _ => Err(Refusal::unsupported(WHAT, format!("{head:?} is not an M, Q, R, C, D, L or X element"))),
        }
    }

    /// The card as one line. `read` returns an equal card, or the card cannot be written.
    pub(crate) fn render(&self, dialect: Dialect) -> String {
        let mut words: Vec<&str> = Vec::new();
        let mut parameters: &[(String, String)] = &[];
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
        let mut line = words.join(" ");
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
/// to, such as the net `0`, is still a name.
pub fn is_name(text: &str) -> bool {
    comment_markers(text).next().is_none() && text != "/" && matches!(tokens(text).as_deref(), Ok([Token::Word(word)]) if word == text)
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

fn read_subckt(rest: &str) -> Result<Card> {
    let Fields { positional, parameters } = Fields::read(rest)?;
    let mut names = positional.into_iter().map(Token::into_name);
    let name = names.next().ok_or_else(|| Refusal::invalid(WHAT, ".subckt has no name"))??;
    let ports = names.collect::<Result<Vec<_>>>()?;
    let mut seen = HashSet::new();
    for port in &ports {
        if port == "0" {
            return Err(Refusal::invalid(WHAT, format!("subcircuit {name:?} has port 0, which is always ground")));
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
    Ok(DeviceInstance { name, element, terminals, value, model, parameters })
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
        let mut tokens = tokens(text)?.into_iter().peekable();
        while let Some(token) = tokens.next() {
            if tokens.next_if_eq(&Token::Equals).is_some() {
                let name = token.into_name()?;
                if !name.starts_with(|c: char| c.is_ascii_alphabetic() || c == '_') {
                    return Err(Refusal::invalid(WHAT, format!("the parameter name {name:?} does not start with a letter")));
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

#[derive(Debug, PartialEq, Eq)]
enum Token {
    Word(String),
    /// Text in braces or single quotes, delimiters included.
    Expression(String),
    Equals,
}

impl Token {
    fn into_text(self) -> Result<String> {
        match self {
            Self::Word(text) if text == "/" => Err(Refusal::unsupported(WHAT, "a lone / only separates the subcircuit of a CDL instance")),
            Self::Word(text) | Self::Expression(text) => Ok(text),
            Self::Equals => Ok("=".into()),
        }
    }

    fn into_name(self) -> Result<String> {
        match self {
            Self::Expression(text) => Err(Refusal::invalid(WHAT, format!("the expression {text} stands where a name belongs"))),
            token => token.into_text(),
        }
    }

    /// Whether this can only be a value: an expression, or a word that starts as a number does.
    fn is_like_a_value(&self) -> bool {
        match self {
            Self::Word(text) => text.starts_with(|c: char| c.is_ascii_digit() || matches!(c, '+' | '-' | '.')),
            Self::Expression(_) => true,
            Self::Equals => false,
        }
    }

    fn into_value(self) -> Result<String> {
        if let Self::Word(text) = &self {
            number::split(text)?;
        }
        self.into_text()
    }

    fn into_model(self) -> Result<String> {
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

fn tokens(text: &str) -> Result<Vec<Token>> {
    let mut tokens = Vec::new();
    let mut rest = text.trim_start_matches(BLANKS);
    while let Some(first) = rest.chars().next() {
        let length = match first {
            '=' => 1,
            '{' | '\'' => expression_length(rest)?,
            _ => rest.find([' ', '\t', '=', '{', '\'']).unwrap_or(rest.len()),
        };
        let (token, tail) = rest.split_at(length);
        if !token.chars().all(|c| c.is_ascii_graphic() || BLANKS.contains(&c)) {
            return Err(Refusal::unsupported(WHAT, format!("{token:?} is not printable ASCII")));
        }
        tokens.push(match first {
            '=' => Token::Equals,
            '{' | '\'' => Token::Expression(token.to_owned()),
            _ => read_word(token)?,
        });
        if first != '=' && !tail.is_empty() && !tail.starts_with([' ', '\t', '=']) {
            return Err(Refusal::unsupported(WHAT, format!("nothing separates {token:?} from the text after it")));
        }
        rest = tail.trim_start_matches(BLANKS);
    }
    Ok(tokens)
}

/// A word, unless some tool would read it as something other than a name or a value.
fn read_word(word: &str) -> Result<Token> {
    if word.contains([',', ';', '(', ')', '}', '"']) || word.starts_with(['*', '$']) || word.ends_with(['$', '\\', ':']) {
        return Err(Refusal::unsupported(WHAT, format!("{word:?} is neither a name nor a value")));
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

#[cfg(test)]
mod tests;
