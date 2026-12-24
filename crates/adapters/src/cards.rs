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

use std::collections::BTreeSet;

pub(crate) use ports::{Text, refuse_misconnected};

use crate::log::quoted;
use crate::ngspice::WHAT;
use crate::{Refusal, Result};

mod nets;
mod ports;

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
const CARDS: [&str; 10] = [".else", ".elseif", ".endif", ".ends", ".global", ".ic", ".if", ".nodeset", ".param", ".temp"];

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
    each_card(text, place, |card| {
        names.extend(check_card(card, role)?);
        Ok(())
    })?;
    each_card_of(text, place, without_comment, |card| {
        refuse_parameter_gnd(card)?;
        nets::refuse_misread(card)
    })?;
    Ok(names)
}

/// As [`check`] for a circuit that this program wrote itself. Nobody can look up a line of it, so the refusal
/// quotes the card.
pub(crate) fn check_written(text: &str, place: &str) -> Result<Vec<String>> {
    let mut names = Vec::new();
    each_card(text.as_bytes(), place, |card| {
        names.extend(check_card(card, Role::Circuit).map_err(|reason| format!("{}: {reason}", quoted(card)))?);
        Ok(())
    })?;
    each_card_of(text.as_bytes(), place, without_comment, nets::refuse_misread)?;
    Ok(names)
}

/// Call a function with every card, its continuation lines joined to it. Comment lines and blank lines are left
/// out, and a line that readers could take for something else is refused. A comment at the end of a line stays, because
/// readers differ in where one starts, and what it hides from one can be a card to another.
fn each_card(text: &[u8], place: &str, each: impl FnMut(&str) -> std::result::Result<(), String>) -> Result<()> {
    each_card_of(text, place, |line| line, each)
}

/// As [`each_card`], with the part of each line that `read` returns.
fn each_card_of(text: &[u8], place: &str, read: impl Fn(&str) -> &str, mut each: impl FnMut(&str) -> std::result::Result<(), String>) -> Result<()> {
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
        if is_comment_hidden(&line) {
            return refuse(
                "ngspice 42 does not start a comment here, because of the quote before it; put a blank before the comment, and if the quote \
                 starts or ends on another line, put the comment on a line of its own",
            );
        }
        // Between a card and its + lines, ngspice 42 skips a line that is a comment behind $ or // as it does one with *.
        if line.starts_with(';') {
            return refuse("it starts with ; and ngspice 42 would lose the lines with + behind it; start the comment with *");
        }
        if line.starts_with('$') || line.starts_with("//") {
            continue;
        }
        let loose = std::mem::replace(&mut loose, line.is_empty());
        if line.is_empty() {
            continue;
        }
        let line = read(&line);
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
        if let Some((start, card)) = card.replace((number, line.to_owned())) {
            each(&card).map_err(|reason| locate(start, reason))?;
        }
    }
    if let Some((start, card)) = card {
        each(&card).map_err(|reason| locate(start, reason))?;
    }
    Ok(())
}

/// A line without the comment at its end, as ngspice 42 reads it. `;` and `//` start one anywhere, and `$` only after a
/// blank or a comma: `n$1` is a name. Where quotes change that, [`each_card_of`] refuses the line.
fn without_comment(line: &str) -> &str {
    let mut before = ' ';
    for (at, character) in line.char_indices() {
        let is_start = match character {
            ';' => true,
            '/' => line[at..].starts_with("//"),
            '$' => matches!(before, ' ' | '\t' | ','),
            _ => false,
        };
        if is_start {
            return &line[..at];
        }
        before = character;
    }
    line
}

/// Whether ngspice 42 reads on where [`without_comment`] ends a line. It looks at each line by itself, and there is no comment
/// for it inside quotes, nor behind a `;` that is attached to a quote. So it sets `k` in `w='2'; k=3`, and also in the line
/// `+ 1' ; k=3` if the quote started on the line above.
fn is_comment_hidden(line: &str) -> bool {
    let before = without_comment(line);
    let is_open = |quote: char| before.matches(quote).count() % 2 == 1;
    before.len() < line.len() && (is_open('\'') || is_open('"') || line[before.len()..].starts_with(';') && before.ends_with(['\'', '"']))
}

/// What a name stands for. Each kind has names of its own.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum Kind {
    Model,
    Subcircuit,
    /// Of a `.param` or `.func` card. A function can be defined with either.
    Parameter,
    /// An option of the simulator that is given a value. `.temp` sets one too.
    Option,
}

impl Kind {
    pub(crate) const fn name(self) -> &'static str {
        match self {
            Self::Model => "the model",
            Self::Subcircuit => "the subcircuit",
            Self::Parameter => "the parameter or function",
            Self::Option => "the option",
        }
    }
}

/// What a text defines outside its subcircuits, in lower case.
#[derive(Debug, Default, PartialEq, Eq)]
pub(crate) struct Definitions {
    /// A binned model has the name without the number of its bin: `nch` for `nch.1`.
    pub(crate) names: BTreeSet<(Kind, String)>,
    /// The nets that are one net in every subcircuit.
    pub(crate) globals: BTreeSet<String>,
    /// The parameters of its subcircuits that place others. ngspice 42 shows them to what is placed there, before
    /// those outside every subcircuit, and so on at every level.
    pub(crate) passed_on: BTreeSet<String>,
    /// Those of the nets that were asked for which its subcircuits have as a port or a net.
    pub(crate) nets: BTreeSet<String>,
}

/// The words on the card of an element or subcircuit that can be nets, and some more: the name of a model, and each
/// word of an expression that can name a voltage. The name that the card starts with is not one of them.
fn possible_nets<'a>(head: &str, rest: &'a str) -> impl Iterator<Item = &'a str> {
    let is_expression = head.starts_with(['b', 'e', 'f', 'g', 'h']);
    // The last word before the first equal sign is the name of a parameter.
    let nets = match rest.split_once('=') {
        Some((nets, _)) if !is_expression => nets.trim_end_matches([' ', '\t', ',']).rsplit_once([' ', '\t', ',']).map_or("", |(nets, _)| nets),
        _ => rest,
    };
    nets.split(move |c: char| c.is_ascii_whitespace() || c == ',' || is_expression && "=(){}'\"*/+-?:<>&|!^".contains(c))
        .map(|word| word.trim_matches(['(', ')', '"']))
}

/// Collect the definitions of a text that [`check`] has accepted: those of one of its `.lib` sections, or
/// all if it has none. Both branches of an `.if` count. `nets` are the nets to look for in its subcircuits.
pub(crate) fn definitions(text: &[u8], section: Option<&str>, nets: &BTreeSet<String>) -> Result<Definitions> {
    let mut found = Definitions::default();
    let mut inside = section.is_none();
    let mut depth = 0_usize;
    // The parameters of the subcircuit that is being read, and whether it places another one.
    let mut parameters = Vec::new();
    let mut places = false;
    each_card_of(text, "the text", without_comment, |card| {
        let card = card.to_ascii_lowercase();
        let (head, rest) = nets::split_head(&card);
        let first = || rest.split_ascii_whitespace().next().unwrap_or_default();
        match head {
            ".lib" => inside = section.is_some_and(|section| first().eq_ignore_ascii_case(section)),
            ".endl" => inside = section.is_none(),
            _ if !inside => {}
            // Inside a subcircuit too, it is about all of them.
            ".global" => found.globals.extend(nets::globals(rest).map(str::to_owned)),
            ".subckt" => {
                let (name, rest) = rest.trim_start().split_once([' ', '\t']).unwrap_or((rest.trim_start(), ""));
                if depth == 0 {
                    found.names.insert((Kind::Subcircuit, name.to_owned()));
                    parameters.clear();
                    places = false;
                }
                parameters.extend(assigned(rest));
                found.nets.extend(possible_nets(head, rest).filter(|word| nets.contains(*word)).map(str::to_owned));
                depth += 1;
            }
            ".ends" => {
                depth = depth.saturating_sub(1);
                if depth == 0 && places {
                    found.passed_on.extend(parameters.drain(..));
                }
            }
            ".param" if depth > 0 => parameters.extend(assigned(rest)),
            _ if depth > 0 => {
                places |= head.starts_with('x');
                if !head.starts_with('.') {
                    found.nets.extend(possible_nets(head, rest).filter(|word| nets.contains(*word)).map(str::to_owned));
                }
            }
            ".model" => {
                let name = first();
                let bin =
                    name.rsplit_once('.').filter(|(base, bin)| !base.is_empty() && !bin.is_empty() && bin.bytes().all(|byte| byte.is_ascii_digit()));
                found.names.insert((Kind::Model, bin.map_or(name, |(base, _)| base).to_owned()));
            }
            ".param" => found.names.extend(assigned(rest).into_iter().map(|name| (Kind::Parameter, name))),
            ".func" => {
                let name = rest.trim_start().split(|c: char| c == '(' || c.is_ascii_whitespace()).next().unwrap_or_default();
                found.names.insert((Kind::Parameter, name.to_owned()));
            }
            ".option" | ".options" => found.names.extend(check_options(rest)?.into_iter().map(|name| (Kind::Option, name))),
            ".temp" => {
                found.names.insert((Kind::Option, "temp".to_owned()));
            }
            _ => {}
        }
        Ok(())
    })?;
    Ok(found)
}

/// The names in front of the equal signs of a `.param` card. `==` and the like are inside an expression, and
/// so is what quotes, braces or parentheses enclose. `f(x)=...` defines `f`.
fn assigned(text: &str) -> Vec<String> {
    let mut names = Vec::new();
    // The text outside expressions since the last equal sign.
    let mut plain = String::new();
    let mut closing = Vec::new();
    let mut characters = text.chars().peekable();
    while let Some(character) = characters.next() {
        if closing.last() == Some(&character) {
            closing.pop();
            continue;
        }
        let close = match character {
            '\'' | '"' => Some(character),
            '{' => Some('}'),
            '(' => Some(')'),
            _ => None,
        };
        // A quote does not nest in a quote.
        if let Some(close) = close.filter(|_| !matches!(closing.last(), Some('\'' | '"'))) {
            closing.push(close);
        } else if closing.is_empty() && character == '=' {
            if characters.next_if_eq(&'=').is_none() && !plain.ends_with(['<', '>', '!']) {
                names.extend(plain.split(|c: char| c.is_ascii_whitespace() || c == ',').rfind(|word| !word.is_empty()).map(str::to_owned));
            }
            plain.clear();
        } else if closing.is_empty() {
            plain.push(character);
        }
    }
    names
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
            refuse_replaced("the model", [name])?;
            let kind = words.flat_map(|word| word.split(SEPARATORS)).find(|field| !field.is_empty()).unwrap_or_default();
            if !MODEL_TYPES.contains(&kind) {
                return Err(format!("the model type {} is not one that this adapter passes on", quoted(kind)));
            }
            if matches!(kind, "r" | "res" | "c" | "l") && name.trim_start_matches(['+', '-']).starts_with(|c: char| c == '.' || c.is_ascii_digit()) {
                let name = quoted(name);
                return Err(format!("ngspice 42 takes the model name {name} on an element for a number, which is its value; start it with a letter"));
            }
        }
        (".option" | ".options", _) => drop(check_options(&card[head.len()..])?),
        (".save", Role::Circuit) => {
            if card.contains(['<', '>', '|', '&', ';', '$']) {
                return Err("a .save card takes only names of signals".to_owned());
            }
            return Ok(saved(&card[head.len()..]));
        }
        (".lib", Role::Models) => {
            return match (words.next(), words.next()) {
                (Some(section), None) if is_plain(section) => Ok(vec![section.to_owned()]),
                _ if without_comment(&card).len() < card.len() => {
                    Err("another reader could take the comment for a file or a section; put it on a line of its own".to_owned())
                }
                _ => Err("it reads another file; pass every file of models by itself".to_owned()),
            };
        }
        (".endl", Role::Models) => {}
        (".subckt", _) => refuse_replaced("the subcircuit", [words.next().unwrap_or_default()])?,
        (".func", _) => refuse_replaced("the function", words.next().unwrap_or_default().split('(').take(1))?,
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

/// Refuse to define `gnd` as anything else than a net. ngspice replaces the word by `0` wherever it stands, so
/// `{2*(gnd)}` is 0 whatever the parameter is, and a resistor with a model `gnd` has a thousandth of an ohm.
fn refuse_replaced<'a>(kind: &str, names: impl IntoIterator<Item = &'a str>) -> std::result::Result<(), String> {
    match names.into_iter().find(|name| *name == "gnd") {
        Some(name) => Err(format!("{kind} {name:?}: ngspice replaces the word gnd by 0, wherever it stands; use another name")),
        None => Ok(()),
    }
}

/// Refuse a parameter with the name `gnd`, on a card without its comments. In a comment, as in `.param w=3 ; gnd = 0`, it is
/// no parameter.
fn refuse_parameter_gnd(card: &str) -> std::result::Result<(), String> {
    match card.split_once([' ', '\t']) {
        Some((head, rest)) if [".param", ".subckt"].iter().any(|name| head.eq_ignore_ascii_case(name)) => {
            refuse_replaced("the parameter", assigned(&rest.to_ascii_lowercase()).iter().map(String::as_str))
        }
        _ => Ok(()),
    }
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

/// Check an `.options` card, which has words and `name=value`, and return the names in it.
fn check_options(text: &str) -> std::result::Result<Vec<String>, String> {
    let mut names = Vec::new();
    // The equal sign stays, as a field of its own.
    let text = text.replace([',', '(', ')'], " ").replace('=', " = ");
    let mut words = text.split_ascii_whitespace().peekable();
    while let Some(name) = words.next() {
        if !OPTIONS.contains(&name) {
            return Err(format!("the option {} is not one that this adapter passes on", quoted(name)));
        }
        names.push(name.to_owned());
        if words.next_if_eq(&"=").is_some() {
            let value = words.next().unwrap_or_default();
            // Of `27-2`, ngspice 42 reads 27.
            let number = value.starts_with(|c: char| c.is_ascii_digit() || "+-.".contains(c)) && nets::number_length(value) == value.len();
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
    Ok(names)
}

#[cfg(test)]
mod tests;
