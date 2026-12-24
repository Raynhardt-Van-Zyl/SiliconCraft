//! The words on the cards that name nets, as ngspice 42 reads them, and the refusal of what it reads in another way than
//! it is written.
//!
//! ngspice splits each of these cards by rules of its own, and it does not say when a word means nothing to it. This was
//! measured with ngspice 42, with a source in the subcircuit for each name and a net outside for each port:
//!
//! | Card | What ngspice 42 reads | Here |
//! | --- | --- | --- |
//! | `.subckt s a b`, `s (a b)`, `s a, b`, `s a , b`, `s (a),b`, `s "a" b` | the ports `a` and `b` | passes |
//! | the same with tabs, `+` lines, or a comment after `;`, `//`, or `$` behind a blank or comma | the ports `a` and `b` | passes |
//! | `.subckt s a b w = 1 k={2 * w}`, `s a b params: w=1`, `s a b params:w=1,k=2` | two ports and the parameters | passes |
//! | `.subckt s` | no port | passes |
//! | `.subckt s a gnd 0` | a port `a` and two on the ground | passes |
//! | `.subckt s a,b` | one port `a,b` | refused |
//! | `.subckt s a in(0)` | the ports `a`, `in` and `0` | refused |
//! | `.subckt s a b)` | a port `b)` | refused |
//! | `.subckt s (a) (b) (c)`, `s a ((b)) c` | two of the three ports | refused |
//! | `.subckt s(a b)`, `s,a b` | a subcircuit that no instance finds | refused |
//! | `.subckt s a b,w=1`, `s (a b)w=1`, `s (a b)params:w=1` | the port `a`, and no `b` | refused |
//! | `.subckt s a w=1 b`, `s a w=1 gnd`, `s a params: w=1 b` | the port `a`, and no other | refused |
//! | `.subckt s a w=1 + 1`, `w="1 + 1"`, `w={1}*2` | a `w` of 1 | refused |
//! | `.subckt s a w=(1 + 1)`, `X1 p q s w=2,k=3`, `X1 p q,s`, `X1 p q s params w=2` | nothing: it stops with an error that does not name the cause | refused |
//! | `.subckt s a b params : w=1`, `params w=1`, `param: w=1` | more ports, called `params`, `:` and `param:` | refused |
//! | `.subckt s a b * two ports`, `s a / b` | more ports, one of them called `*` or `/` | refused |
//! | `.subckt s 'a' {b}` | two ports that no net inside is connected to | refused |
//! | `.subckt s "gnd"` | a port `gnd` that is not the ground | refused |
//! | `.subckt s a a` | two ports, of which the second is left open | refused |
//! | `.subckt s a k(1)=3`, `s a w=2"k=3` | no parameter, or one that is 0 | refused |
//! | `X1 p,q s`, `X1 (p q) s`, `X1,p q s`, `X1 p a(0) s`, `X1 p q / s` | two nets | passes |
//! | `X1 p (q) s`, `X1 p (q r) s`, `X1 ( p q ) s` | the nets without the brackets | passes |
//! | `X1 p ( q ) s`, `X1 p (q ) s`, `X1 p (q,r) s`, `X1 (p(0)) q s` | a net for the bracket too, so each of the next ones is on the wrong port | refused |
//! | `X1 p (gnd) q s`, `X1 p (gnd q) s` | the same, because ` 0 ` with blanks is put in the place of `gnd` | refused |
//! | `X1(p q) s`, `V1(p 0) 5` | an element `x1(p` or `v1(p` whose first net is the next word | refused |
//! | `V1(p) 0 5`, and the same for `I`, `R`, `C` and `L` | a source `v1(p)` between the nets `0` and `5` | refused |
//! | `X1 'p' q s`, `M1 d g s '0' n` | a net `{p}`, and a net `0.000000000000000e+00` | refused |
//! | `X1 "gnd" q s`, `V1 p "gnd" 5` | a net `gnd` that is not the ground | refused |
//! | `X1 p q s w=1 + 1`, `X1 p q s w=1 k` | a `w` of 1, and nothing else | refused |
//! | `X1 p q s ,w=2`, `(w=2)`, `"w"=2`, `param:w=2`, `w= k=2` | no `w`, or a wrong one | refused |
//! | `X1 p q s params: k=3 params:w=2`, `k={3}params:w=2`, `,params:w=2` | no `w` | refused |
//! | `T1 a 0 b '0' z0=50` | a net `0.000000000000000e+00` | refused |
//! | `.global a b`, `.global a , b`, `.global "a" b` | `a` and `b` are global | passes |
//! | `.global a,b`, `.global a, b`, `.global (a b)` | a net `a,b`, `a,` or `(a` is global | refused |
//! | `.ic v(a)=1,v(b)=2`, `.ic v(a) 1`, and `.nodeset` | all voltages | passes |
//! | `.ic v(a),v(b)=2`, `.ic v(a) v(b)=2`, and `.nodeset` | nothing for `a` | refused |
//! | `.ic v(a)=2 v(b`, `.ic v()=2 v(b)=3` and `.nodeset` | nothing for `b` | refused |
//! | `.model d1 d n=4-2`, `n=4/2`, `n=4 - 2`, `n=4 -2`, `n={1}+1`, `n="1+1"` | an `n` of 4, or of 1 | refused |
//! | `R1 a 0 3-1`, `R1 a 0 1+1`, and the same for `C` and `L` | -1 ohm, and 1 ohm | refused |
//! | `E1 p 0 q 0 {3}-1`, and the same for `F`, `G` and `H` | 3 - v(q), and not twice v(q) | refused |
//! | `E1 p 0 value={v(q)}-1` | v(q) - 1 | passes |
//! | `.ends t` at the end of a subcircuit `s` | the end of the innermost subcircuit, whatever the name is | passes |
//!
//! What ngspice does with several pairs of brackets depends on how many there are and what stands beside them. Some of these
//! cards are read as they are written, such as `.subckt s (a) (b)`, `X1 ((p q)) s` and `X1 p (q, r) s`. They are refused with the
//! others.
//!
//! A bracket in the name of a `V`, `I`, `R`, `C` or `L` can also be meant as part of it: `Rb(1) p 0 100` is a resistor
//! `rb(1)`. It is refused too, because the card does not say which. An `X` with such a name stops ngspice.
//!
//! A comment that ngspice does not see, because of a quote before it, is refused for every card.
//!
//! Other cards that stop ngspice with an error are left to it. The number of nets of an instance is another matter: see
//! [`refuse_misconnected`](super::refuse_misconnected).

use std::collections::HashSet;

use siliconcraft_netlist::is_ground;

use crate::log::quoted;

type Check = std::result::Result<(), String>;

const BLANKS: [char; 2] = [' ', '\t'];
/// What an expression has around it.
const DELIMITERS: [char; 3] = ['\'', '{', '}'];
const OPERATORS: [char; 6] = ['+', '-', '*', '/', '^', '%'];
const EXPRESSION: &str = "ngspice 42 reads an expression there, and not the name in it; write the name without quotes and braces";
/// The most ports of a subcircuit. They are compared with each other, which takes up to 50 bytes for each.
const MAX_PORTS: usize = 1 << 20;

/// The first word of a card, and the rest. ngspice ends the name of an element at a comma as well: `X1,a b s` is `X1 a b s`.
pub(super) fn split_head(card: &str) -> (&str, &str) {
    card.split_at(card.find([' ', '\t', ',']).unwrap_or(card.len()))
}

/// The names on the rest of a card of a subcircuit or an instance, and its parameters. The last word before the first equal
/// sign is the name of a parameter, and `params:` can stand in front of it.
fn split_parameters(rest: &str) -> (&str, &str) {
    let start = match rest.split_once('=') {
        Some((before, _)) => before.trim_end_matches(BLANKS).rfind(BLANKS).map_or(0, |at| at + 1),
        None => rest.len(),
    };
    let (names, parameters) = rest.split_at(start);
    let names = names.trim_end_matches(BLANKS);
    let is_keyword = |before: &&str| before.is_empty() || before.ends_with([' ', '\t', ',', '"', ')']);
    (names.strip_suffix("params:").filter(is_keyword).unwrap_or(names), parameters)
}

/// The names on the rest of a `.subckt` card or an instance that [`refuse_misread`] accepts, in lower case: the subcircuit and
/// its ports, or the nets and the subcircuit.
pub(super) fn names(rest: &str) -> impl Iterator<Item = &str> {
    // A net `a(0)` is called `a(0` here, wherever it stands.
    split_parameters(rest).0.split([' ', '\t', ',', '"']).map(bare).filter(|name| !name.is_empty())
}

/// The nets on the rest of a `.global` card.
pub(super) fn globals(rest: &str) -> impl Iterator<Item = &str> {
    // A separator with blanks around it is a net of its own, and does no harm.
    rest.split([' ', '\t', '"']).filter(|net| !matches!(*net, "" | "," | "(" | ")"))
}

/// A word without the brackets around it.
fn bare(word: &str) -> &str {
    word.trim_start_matches('(').trim_end_matches(')')
}

/// Refuse a card whose nets, or whose parameters behind them, ngspice reads in another way than they are written. `card` has no
/// comments, and [`check_card`](super::check_card) has accepted it. The table above has the cases.
pub(super) fn refuse_misread(card: &str) -> Check {
    refuse_lower(&card.to_ascii_lowercase()).map_err(|reason| format!("{}: {reason}", quoted(card)))
}

fn refuse_lower(card: &str) -> Check {
    let (head, rest) = split_head(card);
    match head.as_bytes().first() {
        Some(b'.') => match head {
            ".subckt" => {
                refuse_names_and_parameters(rest, false)?;
                refuse_second_port(rest, MAX_PORTS)
            }
            ".global" => refuse_global(rest),
            ".ic" | ".nodeset" => refuse_missing_voltage(rest),
            ".model" => next_value(rest).map_or(Ok(()), |(_, values)| refuse_sums(values)),
            _ => Ok(()),
        },
        Some(b'v' | b'i' | b'r' | b'c' | b'l' | b'x') if head.contains(['(', ')']) => refuse_head(head),
        _ if head.matches('(').count() != head.matches(')').count() => refuse_head(head),
        Some(b'x') => refuse_names_and_parameters(rest, true),
        Some(element @ (b'r' | b'c' | b'l')) => {
            refuse_nets(*element, rest)?;
            refuse_sums(behind_two_nets(rest))
        }
        Some(element @ (b'e' | b'f' | b'g' | b'h')) => {
            refuse_nets(*element, rest)?;
            refuse_split_gain(rest)
        }
        Some(element) => refuse_nets(*element, rest),
        None => Ok(()),
    }
}

/// Refuse a net of another element than an instance that ngspice takes for a net of another name.
fn refuse_nets(element: u8, rest: &str) -> Check {
    if rest.contains("\"gnd\"") {
        return Err("\"gnd\": in quotes, ngspice 42 takes it for another net than the ground; write it without them".to_owned());
    }
    // What comes after the nets can be an expression.
    let count = match element {
        b'm' | b'o' | b's' | b't' => 4,
        b'j' | b'q' | b'z' => 3,
        _ => 2,
    };
    let mut nets = rest.split([' ', '\t', ',']).filter(|word| !word.is_empty()).take(count);
    match nets.find(|net| net.contains(DELIMITERS)) {
        Some(net) => Err(format!("{}: {EXPRESSION}", quoted(net))),
        None => Ok(()),
    }
}

/// What stands behind the two nets of a resistor, capacitor or inductor.
fn behind_two_nets(mut rest: &str) -> &str {
    const SEPARATORS: [char; 3] = [' ', '\t', ','];
    let mut left = 2;
    while left > 0 && !rest.is_empty() {
        rest = rest.trim_start_matches(SEPARATORS);
        let (word, after) = rest.split_at(rest.find(SEPARATORS).unwrap_or(rest.len()));
        // A bracket by itself is no net.
        left -= usize::from(!word.trim_matches(['(', ')']).is_empty());
        rest = after;
    }
    rest.trim_start_matches([' ', '\t', ',', ')'])
}

/// Refuse a value such as `1+1` or `4 / 2`, first in a text or behind an equal sign. On a `.model` card, and for a resistor,
/// capacitor or inductor, ngspice 42 takes one of the numbers. Often it says nothing, and otherwise only that it ignores a word.
fn refuse_sums(values: &str) -> Check {
    let mut rest = values.trim_start_matches(BLANKS);
    // Only behind `tc` is `3 -1` two values.
    let mut has_list = false;
    loop {
        let mut length = number_length(rest);
        if length == 0 {
            // ngspice stops at an expression that is not closed. To look for the next value in it would take too long.
            if rest.starts_with(['{', '\'']) {
                return Ok(());
            }
            let name = rest.find([' ', '\t', ',', '=', '(', '"']).unwrap_or(rest.len());
            length = match rest[name..].chars().next() {
                // What is attached to a bracket belongs to the value. ngspice stops at one that is not closed.
                Some('(') => match value_length(rest) {
                    Ok(length) => length,
                    Err(_) => return Ok(()),
                },
                Some('=') => 0,
                _ => name,
            };
        }
        let after = rest[length..].trim_start_matches(BLANKS);
        if length > 0 && after.starts_with(OPERATORS) {
            let operand = after[1..].trim_start_matches(BLANKS);
            let end = operand.find([' ', '\t', ',', '=']).unwrap_or(operand.len());
            let is_attached = length + after.len() == rest.len();
            let is_list = has_list && operand.len() + 1 == after.len();
            // In `n=1 + is=2` there is only a sign too many.
            let is_value = end > 0 && !operand[end..].trim_start_matches(BLANKS).starts_with('=');
            if is_attached || is_value && !is_list {
                let end = rest.len() - operand.len() + end;
                return Err(format!("{}: ngspice 42 reads only one number of this; put all of it in braces", quoted(&rest[..end])));
            }
        }
        match next_value(&rest[length..]) {
            Some((before, next)) => {
                has_list = before.trim_end_matches(BLANKS).ends_with("tc");
                rest = next;
            }
            None => return Ok(()),
        }
    }
}

/// Refuse the gain `{3}-1` of a controlled source, which ngspice 42 takes for the coefficients 3 and -1 of a polynomial. Behind
/// an equal sign it reads the whole expression.
fn refuse_split_gain(rest: &str) -> Check {
    let mut at = 0;
    while let Some(next) = rest[at..].find(['{', '\'', '=']) {
        at += next;
        let Some(length) = enclosed_length(&rest[at..]) else { break };
        let after = &rest[at + length..];
        if after.starts_with(OPERATORS) {
            let end = rest.len() - after.len() + after.find([' ', '\t', ',']).unwrap_or(after.len());
            let reason = "ngspice 42 reads two numbers here, the coefficients of a polynomial; put all of it in braces";
            return Err(format!("{}: {reason}", quoted(&rest[at..end])));
        }
        at += length;
    }
    Ok(())
}

/// The length of the number, or of the expression in braces or quotes, that a text starts with. 0 if there is none.
pub(super) fn number_length(text: &str) -> usize {
    if text.starts_with(['{', '\'']) {
        return enclosed_length(text).unwrap_or(0);
    }
    let is_digit = |c: char| c.is_ascii_digit() || c == '.';
    // ngspice takes double quotes away before it reads the number.
    let unsigned = text.trim_start_matches(['"', '+', '-']);
    let after = unsigned.trim_start_matches(is_digit);
    if after.len() == unsigned.len() {
        return 0;
    }
    let exponent = after.strip_prefix('e').map(|exponent| exponent.strip_prefix(['+', '-']).unwrap_or(exponent));
    let after = exponent.filter(|exponent| exponent.starts_with(|c: char| c.is_ascii_digit())).unwrap_or(after);
    // A unit can follow.
    let after = after.trim_start_matches(is_digit).trim_start_matches(|c: char| c.is_ascii_alphabetic());
    text.len() - after.strip_prefix('"').filter(|_| text.starts_with('"')).unwrap_or(after).len()
}

/// The text before and behind the next equal sign that sets something: not one in an expression, and not that of a comparison.
fn next_value(text: &str) -> Option<(&str, &str)> {
    let mut before = ' ';
    let mut at = 0;
    while let Some(c) = text[at..].chars().next() {
        let after = &text[at + c.len_utf8()..];
        if c == '=' && !matches!(before, '<' | '>' | '!' | '=') && !after.starts_with('=') {
            return Some((&text[..at], after.trim_start_matches(BLANKS)));
        }
        // Without its end, everything behind it is in the expression.
        at += if matches!(c, '{' | '\'' | '"') { enclosed_length(&text[at..])? } else { c.len_utf8() };
        before = c;
    }
    None
}

/// The length of what a text starts with in braces or quotes, with these. It is none if they are not closed, or if there are none.
fn enclosed_length(text: &str) -> Option<usize> {
    let mut depth = 0_usize;
    let end = match text.chars().next()? {
        '{' => text.char_indices().find(|&(_, c)| {
            depth = if c == '{' { depth + 1 } else { depth - usize::from(c == '}') };
            depth == 0
        }),
        quote @ ('\'' | '"') => text.char_indices().skip(1).find(|&(_, c)| c == quote),
        _ => None,
    };
    end.map(|(end, _)| end + 1)
}

fn refuse_head(head: &str) -> Check {
    let advice = "put a blank before the bracket if a net is in it, or leave it out of the name";
    Err(format!("ngspice 42 takes {} for the name of the element; {advice}", quoted(head)))
}

fn refuse_names_and_parameters(rest: &str, is_instance: bool) -> Check {
    let (names, parameters) = split_parameters(rest);
    let first = parameters.split('=').next().unwrap_or_default().trim_end_matches(BLANKS);
    let first = first.strip_prefix("params:").unwrap_or(first);
    if first.trim_start_matches(',').contains([',', '(', ')']) {
        let reason = "ngspice 42 does not take these apart; put a blank before the name of the parameter, and no bracket or comma at it";
        return Err(format!("{}: {reason}", quoted(first)));
    }
    refuse_words(names, is_instance)?;
    // A lone comma behind the subcircuit does no harm.
    let mut from_end = names.rsplit(BLANKS).filter(|word| !word.trim_matches(',').is_empty());
    if let Some(name) =
        from_end.next().filter(|name| is_instance && (name.contains([',', '(', ')', '"']) || name.ends_with(':') || matches!(*name, "/" | "params")))
    {
        let reason = "ngspice 42 takes all of it for the name of the subcircuit; put blanks around the name, and params: behind it if you like";
        return Err(format!("{}: {reason}", quoted(name)));
    }
    let has_keyword = rest[names.len()..rest.len() - parameters.len()].contains("params:");
    refuse_parameters(parameters, is_instance, has_keyword)
}

/// Refuse a word among the names of a subcircuit or an instance that is not one name with separators around it.
fn refuse_words(names: &str, is_instance: bool) -> Check {
    let mut words = names.split(BLANKS).filter(|word| !word.is_empty()).peekable();
    if let Some(name) = words.peek().filter(|name| !is_instance && name.contains([',', '(', ')', '"'])) {
        return Err(format!(
            "{}: ngspice 42 takes all of it for the name of the subcircuit; put a blank between the name and the ports",
            quoted(name)
        ));
    }
    let starts_with_comma = names.trim_start_matches(BLANKS).starts_with(',');
    let mut brackets = Brackets { is_instance, starts_with_comma, open: None, has_pair: false };
    for (at, word) in words.enumerate() {
        let refuse = |reason: &str| Err(format!("{}: {reason}", quoted(word)));
        brackets.read(word, at == 0).or_else(refuse)?;
        if word.contains(DELIMITERS) {
            return refuse(EXPRESSION);
        }
        if word.contains("params:") || !is_instance && (word.ends_with(':') || word == "params") {
            return refuse("ngspice 42 takes it for a name here; write params: once, straight before the first parameter, or leave it out");
        }
        if !is_instance && word == "/" || word.starts_with('*') {
            return refuse("ngspice 42 takes it for a name; leave it out, or start a comment with ;");
        }
        // At the start and the end of what brackets and quotes enclose, a comma is a separator.
        let mut between = word.split(['(', ')', '"']);
        if !is_instance && between.any(|part| part.trim_matches(',').contains(',')) {
            return refuse("ngspice 42 does not split this card at a comma, so this is one port; put a blank behind the comma");
        }
        for part in word.split(',') {
            let name = bare(part);
            let unquoted = name.strip_prefix('"').and_then(|name| name.strip_suffix('"')).unwrap_or(name);
            // ngspice puts 0 in the place of the word before it takes the quotes away.
            if unquoted.contains('"') || name.len() > unquoted.len() && (unquoted == "gnd" || unquoted.contains(['(', ')'])) {
                return refuse("ngspice 42 does not read what is in double quotes as one name; write it without them");
            }
            // On the line of an instance, as on that of a transistor, `a(0)` is a name.
            let is_indexed = is_instance && part.ends_with(')') && unquoted.matches('(').count() == 1 && !unquoted.contains(')');
            if unquoted.contains(['(', ')']) && !is_indexed {
                return refuse("ngspice 42 does not read this as one name; leave the bracket out, or put a blank beside it if it is around several");
            }
        }
    }
    if brackets.open.is_some() { Err("a bracket is not closed; close it, or leave it out".to_owned()) } else { Ok(()) }
}

/// The brackets around names. ngspice takes them for blanks only in some places.
struct Brackets {
    is_instance: bool,
    /// Whether there is a comma before the first net.
    starts_with_comma: bool,
    /// Whether the open bracket is the first thing on the list, if one is open.
    open: Option<bool>,
    has_pair: bool,
}

impl Brackets {
    /// Go on with the next word.
    ///
    /// Which brackets of an instance are read as nets was found by trying every way to write one or more pairs around three
    /// nets, with commas and blanks in every place, also with `gnd` for one of them. A pair at the start of the list does no
    /// harm. Any other one has to be attached to a name on both sides, with no comma behind the first name and none before
    /// the list.
    fn read(&mut self, word: &str, is_first: bool) -> std::result::Result<(), &'static str> {
        const IS_NET: &str = "ngspice 42 takes this bracket for a net; leave it out";
        for (at, bracket) in word.match_indices(['(', ')']) {
            let before = word[..at].chars().next_back();
            if bracket == ")" {
                let Some(is_at_start) = self.open.take() else {
                    return Err("this bracket has no partner; leave it out");
                };
                self.has_pair = true;
                if self.is_instance && !is_at_start && matches!(before, None | Some(',' | '(')) {
                    return Err(IS_NET);
                }
                continue;
            }
            if self.open.is_some() || self.has_pair && !self.is_instance {
                return Err("ngspice 42 loses names in more than one pair of brackets; leave the brackets out");
            }
            let is_at_start = is_first && at == 0;
            if self.is_instance && !is_at_start {
                let inside = &word[at + 1..];
                let (name, after) = inside.split_at(inside.find([',', '(', ')', '"']).unwrap_or(inside.len()));
                // In `a(0,1)` the bracket is no net. That is refused for the comma.
                let is_index = !matches!(before, None | Some(',' | ')' | '"'));
                // ngspice puts a 0 with blanks around it in the place of `gnd`.
                if self.starts_with_comma || matches!(name, "" | "gnd") || !is_index && !matches!(after.chars().next(), None | Some(')')) {
                    return Err(IS_NET);
                }
            }
            self.open = Some(is_at_start);
        }
        Ok(())
    }
}

fn refuse_second_port(rest: &str, limit: usize) -> Check {
    let mut names = names(rest);
    if names.next().is_none() {
        return Err("the subcircuit has no name".to_owned());
    }
    let mut seen = HashSet::new();
    // Two ports on the ground are no fault: that is one net everywhere.
    for port in names.filter(|port| !is_ground(port)) {
        if !seen.insert(port) {
            return Err(format!("the port {} stands twice, and ngspice 42 leaves the second one open; give it another name", quoted(port)));
        }
        if seen.len() > limit {
            return Err(format!("the subcircuit has more than {limit} ports"));
        }
    }
    Ok(())
}

/// Refuse a word among the parameters that belongs to none of them, and a parameter that ngspice does not set. `has_keyword` says
/// whether a `params:` stands before them.
fn refuse_parameters(parameters: &str, is_instance: bool, mut has_keyword: bool) -> Check {
    let mut previous = "";
    let mut rest = parameters;
    loop {
        let text = rest.trim_start_matches([' ', '\t', ',']);
        let is_joined = is_instance && rest[..rest.len() - text.len()].ends_with(',');
        if text.is_empty() {
            return Ok(());
        }
        if let Some(after) = text.strip_prefix("params:") {
            // On an instance, ngspice takes only the first one off the name of the parameter that it is attached to, and none that
            // is attached to the value before it.
            let is_repeated = has_keyword || !previous.is_empty() && text.len() == rest.len();
            if is_instance && (is_joined || is_repeated && !after.is_empty() && !after.starts_with(BLANKS)) {
                let reason = "ngspice 42 does not set the parameter behind it; write params: once, with a blank before it";
                return Err(format!("{}: {reason}", quoted("params:")));
            }
            has_keyword = true;
            rest = after;
            continue;
        }
        let (name, after) = text.split_at(text.find([' ', '\t', ',', '=']).unwrap_or(text.len()));
        let Some(value) = after.trim_start_matches(BLANKS).strip_prefix('=') else {
            let reason = "ngspice 42 ignores it. Ports and nets stand before the first parameter, a value with blanks stands in braces, and a comment starts with ;";
            return Err(format!("{} behind the parameter {}: {reason}", quoted(name), quoted(previous)));
        };
        let unquoted = name.strip_prefix('"').and_then(|name| name.strip_suffix('"')).filter(|_| !is_instance).unwrap_or(name);
        if is_joined || name.is_empty() || name.contains(DELIMITERS) || unquoted.contains(['"', '(', ')']) || is_instance && name.contains(':') {
            let reason = "ngspice 42 does not set this parameter; write its name alone, with a blank before it";
            return Err(format!("{}: {reason}", quoted(name)));
        }
        let value = value.trim_start_matches(BLANKS);
        let refuse = |reason: &str| format!("the parameter {} {reason}", quoted(name));
        let end = value_length(value).map_err(refuse)?;
        previous = name;
        rest = &value[end..];
        if is_instance && rest.starts_with(',') {
            return Err(refuse("has a comma attached to its value, at which ngspice 42 does not split this card; put a blank there"));
        }
        if !is_instance && !value.starts_with(DELIMITERS) && value[..end].contains(BLANKS) {
            return Err(refuse("has a value with blanks, which ngspice 42 does not keep together on this card; put it in braces"));
        }
    }
}

/// How long the value is that a text starts with, as ngspice reads it.
fn value_length(text: &str) -> std::result::Result<usize, &'static str> {
    match text.chars().next() {
        None | Some('=' | ',') => return Err("has no value"),
        Some('{' | '\'' | '"') => {}
        Some(_) => {
            let mut depth = 0_usize;
            let end = text.find(|c: char| {
                depth = if c == '(' { depth + 1 } else { depth.saturating_sub(usize::from(c == ')')) };
                c == '"' || depth == 0 && [' ', '\t', ','].contains(&c)
            });
            let value = &text[..end.unwrap_or(text.len())];
            // In `w= k=2` the value of `w` is missing, and in `w=2== k=2` a part of it.
            let is_comparison = |at: usize| value[..at].ends_with(['=', '<', '>', '!']) || value[at + 1..].starts_with('=');
            let is_whole = !value.ends_with('=') && value.match_indices('=').all(|(at, _)| is_comparison(at));
            return if is_whole { Ok(value.len()) } else { Err("has no value") };
        }
    }
    // Whatever is attached to the closing brace or quote is not part of the value.
    let length = enclosed_length(text).ok_or("has a value that is not closed")?;
    if text.starts_with('"') && text[..length].contains([' ', '\t', ',']) {
        return Err("has a value in double quotes, of which ngspice 42 reads only the start; put it in braces");
    }
    Ok(length)
}

fn refuse_global(rest: &str) -> Check {
    for net in globals(rest) {
        if net.contains([',', '(', ')', '=']) || net.contains(DELIMITERS) {
            let reason = "ngspice 42 splits a .global card only at blanks, and makes no net global that is written like this; put blanks between \
                 the names, and nothing else";
            return Err(format!("{}: {reason}", quoted(net)));
        }
    }
    Ok(())
}

/// Refuse a `v(net)` that has no value. ngspice goes on with the next one.
fn refuse_missing_voltage(voltages: &str) -> Check {
    let is_name = |c: char| c.is_ascii_alphanumeric() || c == '_';
    let mut rest = voltages;
    while let Some((before, after)) = rest.split_once('(') {
        rest = after;
        // `dev(x)` is a function.
        if !before.trim_end_matches(BLANKS).strip_suffix('v').is_some_and(|before| !before.ends_with(is_name)) {
            continue;
        }
        let Some((net, after)) = after.split_once(')') else {
            return Err("a bracket is not closed; write v(net)=value for each net".to_owned());
        };
        // The net can be in quotes, with or without the `v`.
        let value = after.trim_start_matches([' ', '\t', '"']);
        if net.trim_matches(BLANKS).is_empty() {
            return Err("v() has no net, and ngspice 42 takes the next word for one; write v(net)=value for each net".to_owned());
        }
        let is_next = value.strip_prefix('v').is_some_and(|value| value.trim_start_matches(BLANKS).starts_with('('));
        if value.is_empty() || value.starts_with(',') || is_next {
            return Err(format!("v({}) has no value, and ngspice 42 goes on without it; write v(net)=value for each net", crate::log::shown(net)));
        }
        rest = after;
    }
    Ok(())
}

#[cfg(test)]
mod tests;
