//! Analyses, and the settings and requests that go with them.

use crate::expression::is_identifier;
use crate::token::{BLANKS, Punctuation, Token, Tokens};
use crate::{Dialect, Netlist, Refusal, Result, brief, folded, net_key};

const WHAT: &str = "netlist::parse";

/// A card outside every subcircuit that describes no part of the circuit, but what to do with it.
///
/// Values are texts, as in the rest of a netlist. `TSTEP` and `TSTOP` in the documentation of a source are `step`
/// and `stop` of the [`Transient`](Self::Transient).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Directive {
    /// `.op`
    OperatingPoint,
    /// `.dc source start stop step`, once or twice on the card. `inner` runs in full for each value of `outer`.
    DcSweep { inner: Sweep, outer: Option<Sweep> },
    /// `.ac dec|oct|lin points start stop`, with frequencies in hertz.
    Ac {
        spacing: FrequencySpacing,
        /// For each decade or octave, or in all if the spacing is linear.
        points: String,
        start: String,
        stop: String,
    },
    /// `.tran step stop start max_step uic`, with times in seconds.
    Transient {
        /// The interval for output, which is not the time step of the simulator.
        step: String,
        stop: String,
        /// When output starts. The analysis starts at 0 all the same. Default 0.
        start: Option<String>,
        /// The longest time step. The default is the simulator's.
        max_step: Option<String>,
        /// `uic`: start from the initial conditions, without an operating point.
        use_initial_conditions: bool,
    },
    /// `.save`: the signals to keep, such as `v(out)`, `i(V1)`, `@M1[gm]` or `all`, without the blanks inside them.
    Save(Vec<String>),
    /// `.ic v(net)=value ...`: nets and their voltages at the start of a transient.
    InitialConditions(Vec<(String, String)>),
    /// `.nodeset v(net)=value ...`: nets and the voltages from which to look for the operating point.
    NodeSet(Vec<(String, String)>),
    /// `.temp`, in degrees Celsius.
    Temperature(String),
    /// `.options`: names with their values, if they have one. SPICE and its descendants have several hundred, and
    /// this crate knows the meaning of few. A value is an expression only in braces or quotes, and otherwise a text.
    Options(Vec<(String, Option<String>)>),
}

/// What a DC sweep steps, and over which values.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Sweep {
    /// A `V` or `I` source. ngspice also takes a resistor, or `temp` for the temperature.
    pub source: String,
    pub start: String,
    pub stop: String,
    pub step: String,
}

/// How the frequencies of an AC analysis are spread.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FrequencySpacing {
    Decade,
    Octave,
    Linear,
}

/// The cards that [`Directive::read`] reads.
pub(crate) const CARDS: [&str; 10] = [".op", ".dc", ".ac", ".tran", ".save", ".ic", ".nodeset", ".temp", ".option", ".options"];

const SPACINGS: [(&str, FrequencySpacing); 3] =
    [("dec", FrequencySpacing::Decade), ("oct", FrequencySpacing::Octave), ("lin", FrequencySpacing::Linear)];

/// Options that leave alone what the values on device cards mean. `scale` and `defl` do not, and there may be
/// others in some simulator, so [`refuse_options`] works with a list of those that are known to be harmless.
const HARMLESS_OPTIONS: [&str; 56] = [
    "abstol",
    "acct",
    "autostop",
    "brief",
    "chgtol",
    "convabsstep",
    "convstep",
    "cshunt",
    "gmin",
    "gminsteps",
    "gshunt",
    "ingold",
    "interp",
    "itl1",
    "itl2",
    "itl3",
    "itl4",
    "itl5",
    "itl6",
    "keepopinfo",
    "klu",
    "limpts",
    "list",
    "maxord",
    "measdgt",
    "method",
    "minbreak",
    "newtrunc",
    "noacct",
    "node",
    "noinit",
    "nomod",
    "noopac",
    "noopiter",
    "nopage",
    "numdgt",
    "opts",
    "pivrel",
    "pivtol",
    "post",
    "probe",
    "ramptime",
    "reltol",
    "rshunt",
    "runlvl",
    "savecurrents",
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

impl Directive {
    /// Read the rest of a card after `head`, which is one of [`CARDS`] in lower case.
    pub(crate) fn read(head: &str, rest: &str, dialect: Dialect) -> Result<Self> {
        let punctuation = if matches!(head, ".save" | ".ic" | ".nodeset") { Punctuation::Read } else { Punctuation::Refused };
        let mut tokens = Tokens::read(rest, punctuation)?;
        let missing = |what: &str| Refusal::invalid(WHAT, format!("{head} has no {what}"));
        // ngspice replaces the name of a parameter without braces in `.ic` and `.nodeset`, but not in these cards.
        let value = |tokens: &mut Tokens, field: &str| tokens.required_value(&format!("the {field} of {head}"), &["uic"], false);
        let (directive, form) = match head {
            ".op" => (Self::OperatingPoint, "nothing"),
            ".dc" => {
                let sweep = |tokens: &mut Tokens| {
                    let source = tokens.name(|| ".dc has no source".into())?;
                    Ok::<_, Refusal>(Sweep { source, start: value(tokens, "start")?, stop: value(tokens, "stop")?, step: value(tokens, "step")? })
                };
                let inner = sweep(&mut tokens)?;
                let outer = if tokens.peek(0).is_some() { Some(sweep(&mut tokens)?) } else { None };
                (Self::DcSweep { inner, outer }, "one or two times source start stop step")
            }
            ".ac" => {
                let name = tokens.name(|| ".ac has no spacing".into())?;
                let Some(&(_, spacing)) = SPACINGS.iter().find(|(spacing, _)| name.eq_ignore_ascii_case(spacing)) else {
                    return Err(Refusal::invalid(WHAT, format!("{name:?} stands where dec, oct or lin belongs")));
                };
                let (points, start) = (value(&mut tokens, "number of points")?, value(&mut tokens, "start")?);
                (Self::Ac { spacing, points, start, stop: value(&mut tokens, "stop")? }, "dec|oct|lin points start stop")
            }
            ".tran" => {
                let (step, stop) = (value(&mut tokens, "step")?, value(&mut tokens, "stop")?);
                let mut optional = || tokens.value(&["uic"], false);
                let (start, max_step) = (optional()?, optional()?);
                let use_initial_conditions = matches!(tokens.peek(0), Some(Token::Word(word)) if word.eq_ignore_ascii_case("uic"));
                if use_initial_conditions {
                    tokens.next();
                }
                (Self::Transient { step, stop, start, max_step, use_initial_conditions }, "step stop [start [max_step]] [uic]")
            }
            ".save" => {
                refuse_loose_signals(rest)?;
                let mut signals = Vec::new();
                while tokens.peek(0).is_some() {
                    signals.push(read_signal(&mut tokens)?);
                }
                if signals.is_empty() {
                    return Err(missing("signal"));
                }
                (Self::Save(signals), "signals")
            }
            ".ic" | ".nodeset" => {
                let mut voltages = Vec::new();
                while tokens.peek(0).is_some() {
                    voltages.push(read_voltage(&mut tokens, head, dialect == Dialect::Ngspice)?);
                }
                if voltages.is_empty() {
                    return Err(missing("v(net)=value"));
                }
                (if head == ".ic" { Self::InitialConditions(voltages) } else { Self::NodeSet(voltages) }, "v(net)=value")
            }
            ".temp" if dialect != Dialect::Ngspice => {
                return Err(Refusal::unsupported(WHAT, "SPICE3 has no .temp card; use .options temp="));
            }
            // SPICE2 runs every analysis at each temperature of a list, and ngspice takes one.
            ".temp" => (Self::Temperature(value(&mut tokens, "temperature")?), "one temperature"),
            _ => (read_options(&mut tokens)?, "options"),
        };
        tokens.end(&format!("{head} with {form}"))?;
        Ok(directive)
    }

    /// The card. It may read back as something else, or not at all, if a text in it is no word or value.
    pub(crate) fn render(&self) -> String {
        let voltages = |head: &str, voltages: &[(String, String)]| {
            voltages.iter().fold(head.to_owned(), |mut line, (net, value)| {
                line.extend([" v(", net, ")=", value]);
                line
            })
        };
        let words: Vec<&str> = match self {
            Self::OperatingPoint => vec![".op"],
            Self::DcSweep { inner, outer } => {
                let sweeps = [Some(inner), outer.as_ref()].into_iter().flatten();
                let words = sweeps.flat_map(|Sweep { source, start, stop, step }| [source, start, stop, step]);
                [".dc"].into_iter().chain(words.map(String::as_str)).collect()
            }
            Self::Ac { spacing, points, start, stop } => {
                let spacing = SPACINGS.iter().find(|(_, found)| found == spacing).map_or("", |(name, _)| name);
                vec![".ac", spacing, points, start, stop]
            }
            Self::Transient { step, stop, start, max_step, use_initial_conditions } => {
                let optional = start.iter().chain(max_step).map(String::as_str).chain(use_initial_conditions.then_some("uic"));
                [".tran", step, stop].into_iter().chain(optional).collect()
            }
            Self::Save(signals) => [".save"].into_iter().chain(signals.iter().map(String::as_str)).collect(),
            Self::InitialConditions(nets) => return voltages(".ic", nets),
            Self::NodeSet(nets) => return voltages(".nodeset", nets),
            Self::Temperature(value) => vec![".temp", value],
            Self::Options(options) => {
                return options.iter().fold(".options".to_owned(), |mut line, (name, value)| {
                    line.extend([" ", name]);
                    line.extend(value.iter().flat_map(|value| ["=", value]));
                    line
                });
            }
        };
        words.join(" ")
    }

    /// The name of the card, for refusals.
    pub(crate) fn head(&self) -> &'static str {
        match self {
            Self::OperatingPoint => ".op",
            Self::DcSweep { .. } => ".dc",
            Self::Ac { .. } => ".ac",
            Self::Transient { .. } => ".tran",
            Self::Save(_) => ".save",
            Self::InitialConditions(_) => ".ic",
            Self::NodeSet(_) => ".nodeset",
            Self::Temperature(_) => ".temp",
            Self::Options(_) => ".options",
        }
    }

    /// The nets to which the card gives a voltage, with their values.
    pub(crate) fn voltages(&self) -> &[(String, String)] {
        match self {
            Self::InitialConditions(voltages) | Self::NodeSet(voltages) => voltages,
            _ => &[],
        }
    }

    /// What only one card of a netlist may set, in the form in which names are compared.
    pub(crate) fn settings(&self) -> Vec<String> {
        match self {
            Self::InitialConditions(_) | Self::NodeSet(_) => {
                self.voltages().iter().map(|(net, _)| format!("v({}) in {}", net_key(net), self.head())).collect()
            }
            // The same setting has two spellings.
            Self::Temperature(_) => vec!["the option temp".into()],
            Self::Options(options) => options.iter().map(|(name, _)| format!("the option {}", folded(name))).collect(),
            _ => Vec::new(),
        }
    }
}

/// The values of a directive that are numbers, with names for refusals. It takes a `&Directive` or a
/// `&mut Directive`. The value of an option is a number only if it is in delimiters: ngspice takes `method=gear` as it
/// is, even if there is a parameter `gear`.
macro_rules! values {
    ($directive:expr) => {{
        let mut texts = Vec::new();
        match $directive {
            Directive::OperatingPoint | Directive::Save(_) => {}
            Directive::DcSweep { inner, outer } => {
                for Sweep { start, stop, step, .. } in [Some(inner), outer.into()].into_iter().flatten() {
                    texts.extend([("start", start), ("stop", stop), ("step", step)]);
                }
            }
            Directive::Ac { points, start, stop, .. } => texts.extend([("number of points", points), ("start", start), ("stop", stop)]),
            Directive::Transient { step, stop, start, max_step, .. } => {
                texts.extend([("step", step), ("stop", stop)]);
                texts.extend(start.into_iter().map(|start| ("start", start)));
                texts.extend(max_step.into_iter().map(|max_step| ("longest step", max_step)));
            }
            Directive::InitialConditions(nets) | Directive::NodeSet(nets) => {
                texts.extend(nets.into_iter().map(|(net, value)| (net.as_str(), value)));
            }
            Directive::Temperature(value) => texts.push(("temperature", value)),
            Directive::Options(options) => {
                let values = options.into_iter().flat_map(|(name, value)| value.into_iter().map(|value| (name.as_str(), value)));
                texts.extend(values.filter(|(_, value)| value.starts_with(['{', '\''])));
            }
        }
        texts
    }};
}

impl Directive {
    pub(crate) fn texts(&self) -> Vec<(&str, &String)> {
        values!(self)
    }

    /// The values that [`texts`](Self::texts) gives, in the same order.
    pub(crate) fn texts_mut(&mut self) -> Vec<&mut String> {
        let texts: Vec<(&str, &mut String)> = values!(self);
        texts.into_iter().map(|(_, text)| text).collect()
    }
}

/// Read `v(net)=value`.
fn read_voltage(tokens: &mut Tokens, head: &str, takes_names: bool) -> Result<(String, String)> {
    let expect = |tokens: &mut Tokens, is_expected: &dyn Fn(&Token) -> bool| {
        let found = tokens.next();
        if found.as_ref().is_some_and(is_expected) {
            return Ok(());
        }
        let found = found.map(Token::into_text).transpose()?.map_or("the card ends".to_owned(), |text| format!("{text:?} stands"));
        Err(Refusal::unsupported(WHAT, format!("{found} where a part of v(net)=value belongs, the only form of {head} that is read")))
    };
    expect(tokens, &|token| matches!(token, Token::Word(word) if word.eq_ignore_ascii_case("v")))?;
    expect(tokens, &|token| *token == Token::Open)?;
    let net = tokens.name(|| format!("{head} has v( without a net"))?;
    expect(tokens, &|token| *token == Token::Close)?;
    expect(tokens, &|token| *token == Token::Equals)?;
    let value = tokens.required_value(&format!("the voltage of {net:?} in {head}"), &[], takes_names)?;
    Ok((net, value))
}

/// Refuse blanks and other text around the parentheses of signals that the tokens do not show. ngspice 42 takes
/// `v(a)-v(b)` for one signal, which does not exist, and `v (a)` for two.
fn refuse_loose_signals(text: &str) -> Result<()> {
    for (at, c) in text.char_indices().filter(|(_, c)| matches!(c, '(' | ')')) {
        let (before, after) = (&text[..at], &text[at + 1..]);
        let word = |text: &str| brief(text.trim_end_matches(BLANKS).rsplit(BLANKS).next().unwrap_or_default());
        if c == '(' && before.ends_with(BLANKS) {
            return Err(Refusal::unsupported(WHAT, format!("a blank before the parenthesis of the signal {}", word(before))));
        }
        if c == ')' && !after.is_empty() && !after.starts_with(BLANKS) {
            return Err(Refusal::unsupported(WHAT, format!("nothing separates the signal {} from the text after it", word(&text[..=at]))));
        }
    }
    Ok(())
}

/// Read a signal such as `v(a, b)`, `@M1[gm]` or `all` without the blanks in it.
fn read_signal(tokens: &mut Tokens) -> Result<String> {
    // ngspice hands the card to its command language, where these write to a file, run a program or stand
    // for a variable.
    let name = |tokens: &mut Tokens| {
        let name = tokens.name(|| ".save ends inside a signal".into())?;
        if name.contains(['<', '>', '|', '&', '$', '`']) {
            return Err(Refusal::unsupported(WHAT, format!("the signal {}: ngspice gives its characters < > | & $ ` a meaning", brief(&name))));
        }
        Ok(name)
    };
    let mut signal = name(tokens)?;
    if tokens.eat(&Token::Open) {
        signal.extend(["(", &name(tokens)?]);
        if tokens.eat(&Token::Comma) {
            signal.extend([",", &name(tokens)?]);
        }
        if !tokens.eat(&Token::Close) {
            return Err(Refusal::invalid(WHAT, format!("the signal {} is not closed", brief(&signal))));
        }
        signal.push(')');
    }
    Ok(signal)
}

fn read_options(tokens: &mut Tokens) -> Result<Directive> {
    let mut options = Vec::new();
    while let Some(token) = tokens.next() {
        let name = token.into_name()?;
        if !is_identifier(&name) {
            return Err(Refusal::invalid(WHAT, format!("the option {name:?} is not made of letters, digits and _")));
        }
        let value = if tokens.eat(&Token::Equals) {
            match tokens.next() {
                None | Some(Token::Equals) => return Err(Refusal::invalid(WHAT, format!("the option {name:?} has no value after its ="))),
                Some(value) => Some(value.into_text()?),
            }
        } else {
            None
        };
        options.push((name, value));
    }
    if options.is_empty() {
        return Err(Refusal::invalid(WHAT, ".options names no option"));
    }
    Ok(Directive::Options(options))
}

/// Refuse options that could change what the values in a netlist mean. A flattened circuit has no place for
/// them, so for one `all` of them count. Otherwise it is only the option that decides which parameter a name means.
pub(crate) fn refuse_options(netlist: &Netlist, all: bool, what: &'static str) -> Result<()> {
    for directive in &netlist.directives {
        let Directive::Options(options) = directive else {
            continue;
        };
        for (name, value) in options {
            if name.eq_ignore_ascii_case("parhier") {
                if value.as_ref().is_none_or(|value| !value.eq_ignore_ascii_case("local")) {
                    let reason = "makes an outer parameter hide an inner one, unless its value is local; here an inner one hides an outer one";
                    return Err(Refusal::unsupported(what, format!("the option parhier {reason}")));
                }
            } else if all && !HARMLESS_OPTIONS.contains(&folded(name).as_str()) {
                let reason = "could change what the values on a device card mean, and the flattened circuit has no place for it";
                return Err(Refusal::unsupported(what, format!("the option {} {reason}; apply it to the netlist and remove it", brief(name))));
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests;
