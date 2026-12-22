//! Names in SPEF spelling, where a backslash takes away the role a character has.

use crate::{Header, Refusal, Result};

const WHAT: &str = "pex::read_spef";

/// The longest name, in bytes. A file can refer to one name a million times, and each time costs work
/// in proportion to the length.
pub(crate) const MAX_LENGTH: usize = 4096;

/// The characters that can divide hierarchy or delimit a pin.
pub(crate) const DIVIDERS: [char; 4] = ['.', '/', ':', '|'];

/// The bus delimiters, before and after the index or only before it.
pub(crate) const BUS_DELIMITERS: [&str; 10] = ["[]", "{}", "()", "<>", "[", "{", "(", "<", ":", "."];

/// Why the characters that a header gives a role do not go together, if they do not.
pub(crate) fn role_problem(header: &Header) -> Option<String> {
    let bus = &header.bus_delimiters;
    if let Some(role) = [header.divider, header.delimiter].into_iter().find(|role| !DIVIDERS.contains(role)) {
        return Some(format!("{role:?} is not a divider or delimiter that SPEF has: . / : |"));
    }
    if !BUS_DELIMITERS.contains(&bus.as_str()) {
        return Some(format!("{bus:?} is not a pair of bus delimiters or an opening one"));
    }
    if bus.contains([header.divider, header.delimiter]) {
        return Some(format!("the bus delimiter {bus:?} is the divider or the pin delimiter too, so a name could be read in two ways"));
    }
    None
}

/// The one spelling this crate keeps for a name: a backslash stands before each character that is not
/// a letter, a digit or `_` and has no role. Without a role a character can only mean itself, so a
/// backslash that a file leaves out is added.
pub(crate) fn canonical(text: &str, header: &Header) -> Result<String> {
    let invalid = |reason: &str| Err(Refusal::invalid(WHAT, format!("the name {text:?} {reason}")));
    if text.is_empty() {
        return Err(Refusal::invalid(WHAT, "a name is empty"));
    }
    let too_long = |length| Err(Refusal::unsupported(WHAT, format!("a name of {length} bytes; the limit is {MAX_LENGTH}")));
    if text.len() > MAX_LENGTH {
        return too_long(text.len());
    }
    let mut name = String::with_capacity(text.len());
    let mut divided = false;
    let mut characters = text.chars();
    while let Some(c) = characters.next() {
        if divided && c == header.divider {
            return invalid("has two dividers in a row");
        }
        divided = c == header.divider;
        if divided || c.is_ascii_alphanumeric() || c == '_' || header.bus_delimiters.contains(c) {
            name.push(c);
        } else if c == header.delimiter {
            return invalid("has the pin delimiter in it without a backslash");
        } else {
            let literal = if c == '\\' { characters.next().unwrap_or(' ') } else { c };
            if !literal.is_ascii_punctuation() || literal == '_' {
                return invalid(if c == '\\' { "has a backslash that is not before a special character" } else { "is not printable ASCII" });
            }
            name.extend(['\\', literal]);
        }
    }
    if name.len() > MAX_LENGTH { too_long(name.len()) } else { Ok(name) }
}

/// Split at each `mark` that has no backslash before it.
fn split(text: &str, mark: char) -> Vec<&str> {
    let mut parts = Vec::new();
    let mut start = 0;
    let mut characters = text.char_indices();
    while let Some((at, c)) = characters.next() {
        if c == '\\' {
            characters.next();
        } else if c == mark {
            parts.push(&text[start..at]);
            start = at + c.len_utf8();
        }
    }
    parts.push(&text[start..]);
    parts
}

/// What stands before and after the last delimiter, if there is one.
pub(crate) fn split_last(text: &str, delimiter: char) -> Option<(&str, &str)> {
    let last = split(text, delimiter).pop()?;
    let rest = text.len() - last.len();
    (rest > 0).then(|| (&text[..rest - delimiter.len_utf8()], last))
}

/// The levels of hierarchy in a name, without backslashes.
pub(crate) fn levels(name: &str, divider: char) -> Vec<String> {
    let unescape = |level: &str| {
        let mut characters = level.chars();
        std::iter::from_fn(|| characters.next().and_then(|c| if c == '\\' { characters.next() } else { Some(c) })).collect()
    };
    split(name, divider).into_iter().map(unescape).collect()
}

/// A whole number as SPEF writes an index: digits, with no zero before them.
pub(crate) fn index(text: &str) -> Option<u64> {
    let digits = text.bytes().all(|byte| byte.is_ascii_digit()) && (text == "0" || !text.starts_with('0'));
    digits.then(|| text.parse().ok()).flatten()
}

#[cfg(test)]
mod tests;
