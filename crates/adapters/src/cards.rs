//! Checks SPICE text before ngspice reads it.
//!
//! ngspice does more with a circuit file than simulate it. `.control` blocks and `*#` lines hold
//! commands of its control language, which has `shell` and `write`. `.include` reads any file.
//! Code models (`A` devices) can start a program, load a library and read files. Numerical models
//! (`numd`, `nbjt` and `numos`) write files wherever their `output` statement says. A circuit from
//! somebody else may not do any of that on this computer.
//!
//! The check is a list of what may stand in the text, not of what may not: a card that this file
//! does not name is refused, so what ngspice adds in a later version is refused as well.

use crate::log::quoted;
use crate::ngspice::WHAT;
use crate::{Refusal, Result};

/// Where a text stands in the input of ngspice.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Role {
    /// The main file, with the circuit and its sources.
    Circuit,
    /// A file of models, which may be divided into `.lib` sections.
    Models,
}

/// Elements whose definition is in the card itself, in a `.model` or in a `.subckt`. Not here: `A`
/// (code models), `N` (compiled Verilog-A), and `U`, `P` and `Y`, which differ between simulators.
const ELEMENTS: &[u8] = b"bcdefghijklmoqrstvwxz";

/// Cards that need no check of their own.
const CARDS: [&str; 12] = [".else", ".elseif", ".endif", ".ends", ".func", ".global", ".ic", ".if", ".nodeset", ".param", ".subckt", ".temp"];

/// The model types of the elements above that are built into ngspice and only calculate. Code models
/// have types of their own, such as `d_process`, and so have numerical models.
const MODEL_TYPES: [&str; 17] = ["c", "csw", "d", "l", "ltra", "njf", "nmf", "nmos", "npn", "pjf", "pmf", "pmos", "pnp", "r", "res", "sw", "vdmos"];

/// Simulator options that set a tolerance, a limit, a method or a default. Not here: options that
/// end a run early (`autostop`), add a second result (`keepopinfo`) or only change the log.
const OPTIONS: [&str; 45] = [
    "abstol",
    "badmos3",
    "chgtol",
    "convabsstep",
    "convstep",
    "cshunt",
    "defad",
    "defas",
    "defl",
    "defnrd",
    "defnrs",
    "defw",
    "gmin",
    "gminsteps",
    "gshunt",
    "interp",
    "itl1",
    "itl2",
    "itl3",
    "itl4",
    "itl5",
    "itl6",
    "klu",
    "maxord",
    "method",
    "minbreak",
    "newtrunc",
    "noopiter",
    "pivrel",
    "pivtol",
    "ramptime",
    "reltol",
    "rshunt",
    "savecurrents",
    "scale",
    "seed",
    "sparse",
    "srcsteps",
    "temp",
    "tnom",
    "trtol",
    "trytocompact",
    "vntol",
    "warn",
    "xmu",
];

/// The words that an option may have for its value: methods of integration, and a random seed.
const OPTION_VALUES: [&str; 4] = ["gear", "random", "trap", "trapezoidal"];

/// What ends a field of a card besides a blank, by the manual of ngspice.
const SEPARATORS: [char; 4] = [',', '=', '(', ')'];

/// Check every card of `text` and return the names in it, in lower case: those of the `.lib` sections
/// in a file of models, and those of the signals that the `.save` cards of a circuit ask for. `place`
/// names the text in refusals.
pub(crate) fn check(text: &[u8], role: Role, place: &str) -> Result<Vec<String>> {
    let mut names = Vec::new();
    // The card being read and the line it starts on.
    let mut card: Option<(usize, String)> = None;
    // Whether a line that starts with + could belong to a blank line or a *# line before it.
    let mut loose = false;
    let locate = |line: usize, reason: String| Refusal::unsupported(WHAT, format!("line {line} of {place}: {reason}"));
    for (number, line) in (1..).zip(text.split(|&byte| byte == b'\n')) {
        let refuse = |reason: &str| Err(locate(number, reason.to_owned()));
        let line = line.strip_suffix(b"\r").unwrap_or(line);
        // Another reader could take one of them for the end of the line or of the file.
        if line.iter().any(|byte| byte.is_ascii_control() && *byte != b'\t') {
            return refuse("it has a control character");
        }
        let line = line.trim_ascii();
        if let Some(comment) = line.strip_prefix(b"*") {
            if comment.starts_with(b"#") && comment.iter().any(|byte| byte.is_ascii_alphanumeric() || !byte.is_ascii()) {
                return refuse("a line that starts with *# is a command, which could run any program");
            }
            if comment.to_ascii_lowercase().starts_with(b"ng_script") {
                return refuse("*ng_script turns the file into commands, which could run any program");
            }
            loose |= comment.starts_with(b"#");
            continue;
        }
        if !line.is_ascii() {
            return refuse("it has characters other than ASCII outside a comment");
        }
        let line = String::from_utf8_lossy(line);
        if line.contains('`') {
            return refuse("it has a backquote, which stands for the output of a program in commands");
        }
        if line.ends_with('\\') {
            return refuse("it ends with a backslash, which not every simulator reads as a continued line; start the next line with +");
        }
        let loose = std::mem::replace(&mut loose, line.is_empty());
        if line.is_empty() {
            continue;
        }
        if let Some(rest) = line.strip_prefix('+') {
            // A reader that joins it to the line above would see a card or a command of its own.
            if loose || rest.trim_start().starts_with('#') {
                return refuse("it continues a blank line or a comment");
            }
            let Some((_, card)) = &mut card else {
                return refuse("it continues a card, but there is none before it");
            };
            card.push(' ');
            card.push_str(rest);
            continue;
        }
        if let Some((start, card)) = card.replace((number, line.into_owned())) {
            names.extend(check_card(&card, role).map_err(|reason| locate(start, reason))?);
        }
    }
    if let Some((start, card)) = card {
        names.extend(check_card(&card, role).map_err(|reason| locate(start, reason))?);
    }
    Ok(names)
}

/// Check one card with its continuation lines joined. Returns its names, as [`check`] does.
fn check_card(card: &str, role: Role) -> std::result::Result<Vec<String>, String> {
    let card = card.to_ascii_lowercase();
    let mut words = card.split_ascii_whitespace();
    let head = words.next().unwrap_or_default();
    if !head.starts_with('.') {
        return match head.bytes().next() {
            Some(element) if ELEMENTS.contains(&element) => Ok(Vec::new()),
            Some(b'a') => Err(format!("{} is a code model, which can run programs and read files", quoted(head))),
            _ => Err(format!("{} is not an element that this adapter passes on", quoted(head))),
        };
    }
    match (head, role) {
        (".model", _) => {
            let name = words.next().unwrap_or_default();
            if !is_plain(name) {
                return Err(format!("the model name {} has characters that could hide the type of the model", quoted(name)));
            }
            let kind = words.flat_map(|word| word.split(SEPARATORS)).find(|field| !field.is_empty()).unwrap_or_default();
            if !MODEL_TYPES.contains(&kind) {
                return Err(format!("the model type {} is not one that this adapter passes on", quoted(kind)));
            }
        }
        (".option" | ".options", _) => check_options(&card[head.len()..])?,
        (".save", Role::Circuit) => {
            if card.contains(['<', '>', '|', '&', ';', '$']) {
                return Err("a .save card takes only names of signals".to_owned());
            }
            return Ok(saved(&card[head.len()..]));
        }
        (".lib", Role::Models) => {
            return match (words.next(), words.next()) {
                (Some(section), None) if is_plain(section) => Ok(vec![section.to_owned()]),
                _ => Err("it reads another file; pass every file of models by itself".to_owned()),
            };
        }
        (".endl", Role::Models) => {}
        (".include" | ".inc" | ".lib", _) => {
            return Err("it reads another file; pass every file of models by itself".to_owned());
        }
        (".control" | ".endc", _) => return Err("a control block can run any program and write any file".to_owned()),
        (".op" | ".dc" | ".ac" | ".tran" | ".noise" | ".tf" | ".sens" | ".pz" | ".disto" | ".sp" | ".pss", _) => {
            return Err(format!("{head} is an analysis; a run has one, which is passed by itself"));
        }
        (".end", _) => return Err(".end would cut off the cards after it".to_owned()),
        (card, _) if CARDS.contains(&card) => {}
        _ => return Err(format!("{} is not a card that this adapter passes on", quoted(head))),
    }
    Ok(Vec::new())
}

/// The signals that a `.save` card asks for, as ngspice names them in a raw file: `v(node)`,
/// `i(source)`, or the word as it stands. The current of a source can also be written `source#branch`.
fn saved(text: &str) -> Vec<String> {
    let text = text.replace(['"', ','], " ").replace('(', " ( ").replace(')', " ) ");
    let mut names: Vec<String> = Vec::new();
    let mut function = None;
    for word in text.split_ascii_whitespace() {
        match (word, &function, word.strip_suffix("#branch")) {
            ("(", _, _) => function = names.pop(),
            (")", _, _) => function = None,
            (_, _, Some(source)) => names.push(format!("i({source})")),
            (_, Some(function), None) => names.push(format!("{function}({word})")),
            (_, None, None) => names.push(word.to_owned()),
        }
    }
    names
}

/// Whether a word is a name that every reader takes for one field. Quotes, braces, separators and the
/// characters that start a comment at the end of a line would let another reader see less of the word,
/// or more than one field.
fn is_plain(word: &str) -> bool {
    !word.is_empty() && word.bytes().all(|byte| byte.is_ascii_alphanumeric() || b"_.-+:#".contains(&byte))
}

/// Check the names in an `.options` card: words, or `name=value`.
fn check_options(text: &str) -> std::result::Result<(), String> {
    // The equal sign stays, as a field of its own.
    let text = text.replace([',', '(', ')'], " ").replace('=', " = ");
    let mut words = text.split_ascii_whitespace().peekable();
    while let Some(name) = words.next() {
        if !OPTIONS.contains(&name) {
            return Err(format!("the option {} is not one that this adapter passes on", quoted(name)));
        }
        if words.next_if_eq(&"=").is_some() {
            let value = words.next().unwrap_or_default();
            let number = value.starts_with(|c: char| c.is_ascii_digit() || "+-.".contains(c))
                && value.bytes().all(|byte| byte.is_ascii_alphanumeric() || b"+-.".contains(&byte));
            let expression = [('{', '}'), ('\'', '\'')].iter().any(|&(open, close)| {
                value.strip_prefix(open).and_then(|rest| rest.strip_suffix(close)).is_some_and(|inside| !inside.contains([open, close]))
            });
            // ngspice reads the word after an option without a value as another option.
            if !number && !expression && !OPTION_VALUES.contains(&value) {
                let value = quoted(value);
                return Err(format!("the value {value} of the option {name:?} is neither a number nor an expression that this adapter passes on"));
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests;
