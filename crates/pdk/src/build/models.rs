//! What the simulation models of a PDK say about its transistors: the terminals and parameters of their subcircuits, and the
//! sizes for which the comments call the model valid.

use super::numbers::whole_nm;
use super::{Sizes, WHAT};
use crate::{Refusal, Result};

/// Terminals in the order that a package needs.
pub(super) const TERMINALS: [&str; 4] = ["d", "g", "s", "b"];
/// The parameters that lvs uses, and the value that the model has to take for one that is left out.
pub(super) const PARAMETERS: [(&str, Option<&str>); 4] = [("w", None), ("l", None), ("ng", Some("1")), ("m", Some("1"))];

/// Refuse a library whose subcircuit `name` has other terminals, or lacks a parameter that a layout gives.
pub(super) fn check_subcircuit(text: &str, name: &str) -> Result<()> {
    let refuse = |reason: String| Err(Refusal::invalid(WHAT, reason));
    let mut found = None;
    let mut lines = text.lines().peekable();
    while let Some(line) = lines.next() {
        let mut words = line.split_whitespace();
        if !words.next().is_some_and(|word| word.eq_ignore_ascii_case(".subckt")) || !words.next().is_some_and(|word| word.eq_ignore_ascii_case(name))
        {
            continue;
        }
        let mut header: Vec<_> = words.collect();
        while let Some(more) = lines.next_if(|line| line.starts_with('+')) {
            header.extend(more.trim_start_matches('+').split_whitespace());
        }
        if found.replace(header).is_some() {
            return refuse(format!("two subcircuits {name}"));
        }
    }
    let Some(header) = found else {
        return refuse(format!("no subcircuit {name}"));
    };
    let parameters = header.iter().position(|word| word.contains('=')).unwrap_or(header.len());
    let (terminals, parameters) = header.split_at(parameters);
    if terminals != TERMINALS {
        return refuse(format!("the terminals of {name} are {}, not {}", terminals.join(" "), TERMINALS.join(" ")));
    }
    for (parameter, default) in PARAMETERS {
        let values: Vec<_> =
            parameters.iter().filter_map(|word| word.split_once('=')).filter(|(key, _)| *key == parameter).map(|(_, value)| value).collect();
        match (values.as_slice(), default) {
            ([value], Some(default)) if *value != default => {
                return refuse(format!("{name} takes {parameter}={value} if a netlist gives none, not {default}"));
            }
            ([_], _) => {}
            (values, _) => return refuse(format!("{name} has the parameter {parameter} {} times instead of once", values.len())),
        }
    }
    Ok(())
}

/// The range of `dimension`, `L` or `W`, in the comment `Valid range for model:`. `of` is the word after the range, or empty.
pub(super) fn valid_range(text: &str, dimension: &str, of: &str) -> Result<Sizes> {
    const MARK: &str = "Valid range for model:";
    let mut comments =
        text.lines().map(|line| line.strip_prefix('*').map(str::trim)).skip_while(|line| !line.is_some_and(|line| line.starts_with(MARK)));
    let first = comments.next().flatten().and_then(|line| line.strip_prefix(MARK));
    let mut found = Vec::new();
    let mut lines = 0_usize;
    for line in std::iter::once(first).chain(comments.by_ref()) {
        let Some((this, sizes, word)) = line.and_then(range_line) else {
            break;
        };
        lines += 1;
        if this == dimension && word == of {
            found.push(sizes);
        }
    }
    let name = if of.is_empty() { dimension.to_owned() } else { format!("{dimension} of {of}") };
    if lines == 0 || comments.any(|line| line.is_some_and(|line| line.starts_with(MARK))) {
        return Err(Refusal::invalid(WHAT, format!("a single comment \"{MARK}\" with ranges below it is expected")));
    }
    let &[(least, most)] = found.as_slice() else {
        return Err(Refusal::invalid(WHAT, format!("{} ranges for {name} instead of one", found.len())));
    };
    let sizes = (whole_nm(least)?, whole_nm(most)?);
    if sizes.0 <= 0 || sizes.0 > sizes.1 {
        return Err(Refusal::invalid(WHAT, format!("the range {least} to {most} for {name}")));
    }
    Ok(sizes)
}

/// `L = (0.2 - 5)um n`: the dimension, the two sizes and the word after them.
fn range_line(line: &str) -> Option<(&str, (&str, &str), &str)> {
    let (dimension, rest) = line.trim().split_once(" = (")?;
    let (range, word) = rest.split_once(")um")?;
    let (least, most) = range.split_once(" - ")?;
    matches!(dimension, "L" | "W").then_some((dimension, (least, most), word.trim()))
}

#[cfg(test)]
mod tests {
    use super::*;

    const LIBRARY: &str = "* .subckt nfet a b\n.SUBCKT other d g s b w=1\n.ends\n.subckt nfet d g s b\n+ w=1u l=2u ng=1\n+ m=1 as=0\n.ends\n";
    const RANGES: &str =
        "* Models\n* Valid range for model:   L = (0.2 - 10)um   n\n*      L = (0.3 - 9)um p\n* W = (0.15 - 8)um\n*\n* L = (1 - 2)um\n";

    fn reason<T: std::fmt::Debug>(result: Result<T>) -> String {
        match result {
            Err(Refusal::Invalid { reason, .. }) => reason,
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn a_subcircuit_needs_the_known_terminals_and_parameters() {
        assert_eq!(check_subcircuit(LIBRARY, "nfet"), Ok(()));
        for (from, to, expected) in [
            ("nfet d g s b", "nfet s g d b", "the terminals of nfet are s g d b, not d g s b"),
            ("nfet d g s b", "nfet d g s b x", "d g s b x"),
            ("nfet d g s b", "nfets d g s b", "no subcircuit nfet"),
            ("ng=1", "nf=1", "the parameter ng 0 times"),
            ("ng=1", "ng=2", "takes ng=2 if a netlist gives none, not 1"),
            ("as=0", "m=1", "the parameter m 2 times"),
            ("+ m=1", "m=1", "the parameter m 0 times"),
            (".SUBCKT other", ".SUBCKT NFET", "two subcircuits nfet"),
        ] {
            assert!(LIBRARY.contains(from), "{from}");
            let found = reason(check_subcircuit(&LIBRARY.replace(from, to), "nfet"));
            assert!(found.contains(expected), "{to}: {found}");
        }
    }

    #[test]
    fn a_range_is_read_from_its_comment() {
        assert_eq!(valid_range(RANGES, "L", "n"), Ok((200, 10_000)));
        assert_eq!(valid_range(RANGES, "L", "p"), Ok((300, 9000)));
        assert_eq!(valid_range(RANGES, "W", ""), Ok((150, 8000)));
        for (dimension, of, from, to, expected) in [
            ("L", "", "", "", "0 ranges for L instead of one"),
            ("W", "", "W = (0.15 - 8)um", "W: 0.15 to 8 um", "0 ranges for W"),
            ("W", "", "W = (0.15 - 8)um", "W = (8 - 0.15)um", "the range 8 to 0.15"),
            ("W", "", "W = (0.15 - 8)um", "W = (0 - 8)um", "the range 0 to 8"),
            ("W", "", "W = (0.15 - 8)um", "W = (0.1501 - 8)um", "no whole number of nanometres"),
            ("L", "n", "L = (0.3 - 9)um p", "L = (0.3 - 9)um n", "2 ranges for L of n"),
            ("L", "n", "Valid range", "Range", "a single comment"),
            ("L", "n", "* L = (1 - 2)um", "* Valid range for model: L = (1 - 2)um", "a single comment"),
        ] {
            let found = reason(valid_range(&RANGES.replace(from, to), dimension, of));
            assert!(found.contains(expected), "{to}: {found}");
        }
    }
}
