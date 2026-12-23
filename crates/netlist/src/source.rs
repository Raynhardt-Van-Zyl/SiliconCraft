//! Independent sources: `V` and `I` cards.

use std::vec::IntoIter;

use crate::number::Decimal;
use crate::token::{BLANKS, Punctuation, Token, Tokens};
use crate::{DeviceInstance, Dialect, Refusal, Result, brief, folded, locate};

const WHAT: &str = "netlist::parse";

/// What an independent source supplies, in volts or amperes: the rest of a `V` or `I` card after its nets.
///
/// The three parts belong to different analyses, and none replaces another. A simulator uses `dc` for the
/// operating point and for a DC sweep, `ac` for an AC analysis, and `function` for a transient, from time 0
/// on. Without `dc`, the DC value is that of the function at time 0, or 0 if there is no function.
///
/// The card `V1 a 0` has none of them. That is a source of 0 V, which measures a current.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Stimulus {
    pub dc: Option<String>,
    pub ac: Option<AcStimulus>,
    pub function: Option<TimeFunction>,
}

/// The amplitude of a source in an AC analysis. `AC` alone on a card means a magnitude of `1`, and a phase
/// that is not given is `0`. [`parse`](crate::parse) fills them in.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AcStimulus {
    pub magnitude: String,
    /// In degrees.
    pub phase: String,
}

/// The value of a source over time. Times are in seconds, or in 1/seconds and hertz where it says so.
///
/// An argument that is `None` was not given. Its default can depend on the transient analysis, so it is not
/// filled in: `TSTEP` is the step and `TSTOP` the stop time of the `.tran` card. **ngspice 42 takes a `0` that is
/// given as the default too.** An argument can only be left out if all after it are.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TimeFunction {
    /// `PULSE(initial pulsed delay rise fall width period)`: `initial` until `delay`, a line to `pulsed` over
    /// `rise`, `pulsed` for `width`, a line back over `fall`, and again after each `period`.
    Pulse {
        initial: String,
        pulsed: String,
        /// Default 0.
        delay: Option<String>,
        /// Default `TSTEP`.
        rise: Option<String>,
        /// Default `TSTEP`.
        fall: Option<String>,
        /// Default `TSTOP`.
        width: Option<String>,
        /// Default `TSTOP`.
        period: Option<String>,
    },
    /// `SIN(offset amplitude frequency delay damping phase)`: with `t` counted from `delay`,
    /// `offset + amplitude * exp(-t * damping) * sin(2 pi frequency t + phase)`. Before `delay` it has the
    /// value of `t = 0`.
    Sine {
        offset: String,
        amplitude: String,
        /// In hertz. Default `1/TSTOP`.
        frequency: Option<String>,
        /// Default 0.
        delay: Option<String>,
        /// In 1/seconds. Default 0.
        damping: Option<String>,
        /// In degrees. Default 0. Only in ngspice.
        phase: Option<String>,
    },
    /// `EXP(initial pulsed rise_delay rise_constant fall_delay fall_constant)`: `initial` until `rise_delay`,
    /// then towards `pulsed`, and from `fall_delay` on back again, with these time constants.
    Exponential {
        initial: String,
        pulsed: String,
        /// A number above 0. ngspice 42 takes 0 as `TSTEP`, though SPICE documents the default as 0, so a delay
        /// that is left out, 0 or an expression is refused.
        rise_delay: String,
        /// Default `TSTEP`.
        rise_constant: Option<String>,
        /// Default `rise_delay + TSTEP`.
        fall_delay: Option<String>,
        /// Default `TSTEP`.
        fall_constant: Option<String>,
    },
    /// `PWL(time value time value ...) r=repeat_from td=delay`: straight lines through the points. Before the
    /// first point it has the first value, and after the last one the last value.
    PiecewiseLinear {
        /// At least one pair of a time and a value. Whether the times increase is not checked. With one pair and no
        /// `dc`, ngspice 42 does not take the value of the pair for the operating point, but an arbitrary one.
        points: Vec<(String, String)>,
        /// The time of a point from which the function starts again each time it has reached the last point.
        /// `None` or -1 is no repetition. Only for a voltage source, and only in ngspice.
        repeat_from: Option<String>,
        /// Added to all times. Default 0. Only for a voltage source, and only in ngspice.
        delay: Option<String>,
    },
}

/// The arguments of a time function that are given, each with a name for refusals, in the order of the card.
/// It takes a `&TimeFunction` or a `&mut TimeFunction`.
macro_rules! arguments {
    ($function:expr) => {{
        let named = match $function {
            TimeFunction::Pulse { initial, pulsed, delay, rise, fall, width, period } => vec![
                ("initial value", Some(initial)),
                ("pulsed value", Some(pulsed)),
                ("delay", delay.into()),
                ("rise time", rise.into()),
                ("fall time", fall.into()),
                ("pulse width", width.into()),
                ("period", period.into()),
            ],
            TimeFunction::Sine { offset, amplitude, frequency, delay, damping, phase } => vec![
                ("offset", Some(offset)),
                ("amplitude", Some(amplitude)),
                ("frequency", frequency.into()),
                ("delay", delay.into()),
                ("damping", damping.into()),
                ("phase", phase.into()),
            ],
            TimeFunction::Exponential { initial, pulsed, rise_delay, rise_constant, fall_delay, fall_constant } => vec![
                ("initial value", Some(initial)),
                ("pulsed value", Some(pulsed)),
                ("rise delay", Some(rise_delay)),
                ("rise time constant", rise_constant.into()),
                ("fall delay", fall_delay.into()),
                ("fall time constant", fall_constant.into()),
            ],
            TimeFunction::PiecewiseLinear { points, repeat_from, delay } => {
                let points = points.into_iter().flat_map(|(time, value)| [("time of a point", Some(time)), ("value of a point", Some(value))]);
                points.chain([("r", repeat_from.into()), ("td", delay.into())]).collect()
            }
        };
        named.into_iter().filter_map(|(name, text)| Some((name, text?)))
    }};
}

impl Stimulus {
    /// Every value in it, with a name for refusals, in the order of the card.
    pub(crate) fn texts(&self) -> Vec<(&'static str, &String)> {
        let mut texts: Vec<_> = self.dc.iter().map(|text| ("DC value", text)).collect();
        texts.extend(self.ac.iter().flat_map(|ac| [("AC magnitude", &ac.magnitude), ("AC phase", &ac.phase)]));
        texts.extend(self.function.iter().flat_map(|function| arguments!(function)));
        texts
    }

    /// The values that [`texts`](Self::texts) gives, in the same order.
    pub(crate) fn texts_mut(&mut self) -> Vec<&mut String> {
        let mut texts: Vec<_> = self.dc.iter_mut().collect();
        texts.extend(self.ac.iter_mut().flat_map(|ac| [&mut ac.magnitude, &mut ac.phase]));
        texts.extend(self.function.iter_mut().flat_map(|function| arguments!(function).map(|(_, text)| text)));
        texts
    }

    /// The text after the nets, with a blank before each part. A missing argument before one that is given
    /// does not show here, and the text reads back as another function.
    pub(crate) fn render(&self) -> String {
        let mut text = String::new();
        if let Some(dc) = &self.dc {
            text.extend([" DC ", dc]);
        }
        if let Some(AcStimulus { magnitude, phase }) = &self.ac {
            text.extend([" AC ", magnitude, " ", phase]);
        }
        let Some(function) = &self.function else {
            return text;
        };
        let (name, fields) = match function {
            TimeFunction::Pulse { .. } => ("PULSE", 0),
            TimeFunction::Sine { .. } => ("SIN", 0),
            TimeFunction::Exponential { .. } => ("EXP", 0),
            TimeFunction::PiecewiseLinear { repeat_from, delay, .. } => ("PWL", usize::from(repeat_from.is_some()) + usize::from(delay.is_some())),
        };
        let texts: Vec<_> = arguments!(function).collect();
        let (arguments, fields) = texts.split_at(texts.len() - fields);
        // ngspice 42 replaces the name of a parameter only after a blank, or stops at it.
        let starts_with_name = arguments.first().is_some_and(|(_, argument)| argument.starts_with(|c: char| c.is_ascii_alphabetic() || c == '_'));
        text.extend([" ", name, if starts_with_name { "( " } else { "(" }]);
        for (at, (_, argument)) in arguments.iter().enumerate() {
            text.extend([if at == 0 { "" } else { " " }, argument]);
        }
        text.push(')');
        for (name, value) in fields {
            text.extend([" ", name, "=", value]);
        }
        text
    }
}

/// The words on a source card that are no values. Those from `pwr` on are refused by name.
const KEYWORDS: [&str; 18] = [
    "dc", "ac", "pulse", "sin", "exp", "pwl", "pwr", "sffm", "am", "trnoise", "trrandom", "external", "distof1", "distof2", "portnum", "z0", "freq",
    "file",
];
/// How many of them are no values between parentheses either. ngspice takes the others there for parameters.
const KEYWORDS_IN_PARENTHESES: usize = 7;

/// Whether a device has what its element letter says: a stimulus and little else for a source, and none for the rest.
/// Only netlists that no card was read for can be otherwise.
pub(crate) fn is_well_formed(device: &DeviceInstance) -> bool {
    let DeviceInstance { element, value, model, parameters, stimulus, .. } = device;
    if !matches!(element, 'V' | 'I') {
        return stimulus.is_none();
    }
    let has_parameters = parameters.iter().any(|(name, _)| *element == 'V' || !name.eq_ignore_ascii_case("m"));
    stimulus.is_some() && value.is_none() && model.is_none() && !has_parameters
}

/// Read a `V` or `I` card.
pub(crate) fn read_source(element: char, line: &str, dialect: Dialect) -> Result<DeviceInstance> {
    if dialect == Dialect::Cdl {
        let name = brief(line.split(BLANKS).next().unwrap_or_default());
        return Err(Refusal::unsupported(WHAT, format!("{name} would be a V or I source, which is not read in CDL")));
    }
    let mut tokens = Tokens::read(line, Punctuation::Read)?;
    let name = tokens.name(|| "the element has no name".into())?;
    let mut net = || tokens.name(|| format!("{name:?} needs two nets after its name"));
    let terminals = vec![net()?, net()?];
    let mut reader = Reader { element, dialect, tokens, stimulus: Stimulus::default(), parameters: Vec::new() };
    reader.stimulus.dc = reader.value()?;
    while let Some(token) = reader.tokens.next() {
        reader.part(token).map_err(|refusal| locate(refusal, WHAT, &format!("{name:?}")))?;
    }
    let Reader { stimulus, parameters, .. } = reader;
    Ok(DeviceInstance { name, element, terminals, value: None, model: None, parameters, stimulus: Some(stimulus) })
}

struct Reader {
    element: char,
    dialect: Dialect,
    tokens: Tokens,
    stimulus: Stimulus,
    parameters: Vec<(String, String)>,
}

impl Reader {
    fn value(&mut self) -> Result<Option<String>> {
        self.value_among(&KEYWORDS)
    }

    fn value_among(&mut self, keywords: &[&str]) -> Result<Option<String>> {
        self.tokens.value(keywords, self.dialect == Dialect::Ngspice)
    }

    fn required_value(&mut self, field: &str) -> Result<String> {
        self.tokens.required_value(field, &KEYWORDS, self.dialect == Dialect::Ngspice)
    }

    /// Read one part of the card, which starts with `token`.
    fn part(&mut self, token: Token) -> Result<()> {
        let Token::Word(word) = token else {
            return Err(misplaced(&token.into_text()?));
        };
        let key = folded(&word);
        let is_field = self.tokens.peek(0) == Some(&Token::Equals);
        match key.as_str() {
            "dc" => {
                self.tokens.eat(&Token::Equals);
                let value = self.required_value("the DC value")?;
                once(&mut self.stimulus.dc, value, "DC value")
            }
            "ac" => {
                self.tokens.eat(&Token::Equals);
                let ac = self.amplitude()?;
                once(&mut self.stimulus.ac, ac, "AC value")
            }
            "pulse" | "sin" | "exp" | "pwl" if !is_field => {
                let arguments = self.arguments()?;
                let function = self.function(&key, arguments)?;
                once(&mut self.stimulus.function, function, "time function")
            }
            "m" if is_field && self.element == 'I' => {
                self.tokens.eat(&Token::Equals);
                let value = self.required_value("m")?;
                if !self.parameters.is_empty() {
                    return Err(Refusal::invalid(WHAT, "a second m"));
                }
                self.parameters.push((word, value));
                Ok(())
            }
            _ if KEYWORDS.contains(&key.as_str()) => Err(Refusal::unsupported(WHAT, format!("the source function or parameter {word:?}"))),
            _ if is_field => Err(Refusal::unsupported(WHAT, format!("the parameter {word:?} of a source"))),
            _ if self.tokens.peek(0) == Some(&Token::Open) => Err(Refusal::unsupported(WHAT, format!("the source function {word:?}"))),
            _ => Err(misplaced(&word)),
        }
    }

    fn amplitude(&mut self) -> Result<AcStimulus> {
        // ngspice 42 replaces the name of a parameter in the phase, but stops at one in the magnitude.
        let Some(magnitude) = self.tokens.value(&KEYWORDS, false)? else {
            return Ok(AcStimulus { magnitude: "1".into(), phase: "0".into() });
        };
        let phase = if self.tokens.eat(&Token::Comma) { Some(self.required_value("the AC phase")?) } else { self.value()? };
        Ok(AcStimulus { magnitude, phase: phase.unwrap_or_else(|| "0".into()) })
    }

    /// The arguments of a function, which may stand in parentheses. Blanks separate them, or single commas.
    fn arguments(&mut self) -> Result<Vec<String>> {
        let is_open = self.tokens.eat(&Token::Open);
        let keywords = if is_open { &KEYWORDS[..KEYWORDS_IN_PARENTHESES] } else { &KEYWORDS[..] };
        let takes_names = self.dialect == Dialect::Ngspice;
        let mut arguments: Vec<String> = self.value_among(keywords)?.into_iter().collect();
        if !arguments.is_empty() {
            loop {
                if self.tokens.eat(&Token::Comma) {
                    arguments.push(self.tokens.required_value("what follows a comma", keywords, takes_names)?);
                } else if let Some(argument) = self.value_among(keywords)? {
                    arguments.push(argument);
                } else {
                    break;
                }
            }
        }
        if is_open && !self.tokens.eat(&Token::Close) {
            let found = self.tokens.next().map(Token::into_text).transpose()?.map_or("the end of the card".to_owned(), |text| format!("{text:?}"));
            return Err(Refusal::invalid(WHAT, format!("{found} stands where an argument or the closing parenthesis of a time function belongs")));
        }
        Ok(arguments)
    }

    fn function(&mut self, key: &str, arguments: Vec<String>) -> Result<TimeFunction> {
        let count = arguments.len();
        let mut given = arguments.into_iter();
        let (function, form) = match key {
            "pulse" => (pulse(&mut given), "PULSE(initial pulsed delay rise fall width period)"),
            "sin" => (sine(&mut given), "SIN(offset amplitude frequency delay damping phase)"),
            "exp" => (exponential(&mut given), "EXP(initial pulsed rise_delay rise_constant fall_delay fall_constant)"),
            _ => (piecewise_linear(&mut given), "PWL(time value time value ...), and no file"),
        };
        let unsupported = |reason: String| Err(Refusal::unsupported(WHAT, reason));
        let mut function = match function {
            Some(function) if given.next().is_none() => function,
            _ if (key, count) == ("pulse", 8) => {
                return unsupported("the eighth argument of PULSE, which is a number of pulses in ngspice 42 and unknown to SPICE3".into());
            }
            _ => return unsupported(format!("a time function with {count} arguments; expected {form}")),
        };
        match &mut function {
            TimeFunction::Sine { phase: Some(_), .. } if self.dialect != Dialect::Ngspice => {
                return unsupported("the phase of a SIN, which SPICE3 does not have".into());
            }
            TimeFunction::Exponential { rise_delay, .. } if !Decimal::read(rise_delay).is_ok_and(|delay| delay.is_positive()) => {
                return unsupported(format!("the rise delay {rise_delay:?} of EXP: ngspice 42 takes 0 as TSTEP, so it has to be a number above 0"));
            }
            TimeFunction::PiecewiseLinear { repeat_from, delay, .. } => self.repetition(repeat_from, delay)?,
            _ => {}
        }
        Ok(function)
    }

    /// Read `r=` and `td=` after a `PWL`, in either order.
    fn repetition(&mut self, repeat_from: &mut Option<String>, delay: &mut Option<String>) -> Result<()> {
        while let (Some(Token::Word(word)), Some(Token::Equals)) = (self.tokens.peek(0), self.tokens.peek(1)) {
            let (field, target) = match folded(word).as_str() {
                "r" => ("r", &mut *repeat_from),
                "td" => ("td", &mut *delay),
                _ => return Ok(()),
            };
            if self.element != 'V' || self.dialect != Dialect::Ngspice {
                return Err(Refusal::unsupported(WHAT, format!("{field}= after a PWL exists only for a voltage source in ngspice")));
            }
            self.tokens.next();
            self.tokens.next();
            once(target, self.required_value(field)?, field)?;
        }
        Ok(())
    }
}

// Each of these takes the arguments in the order of the card. The result is nothing if one is missing that has no
// default, and arguments that are left over are too many.

fn pulse(given: &mut IntoIter<String>) -> Option<TimeFunction> {
    Some(TimeFunction::Pulse {
        initial: given.next()?,
        pulsed: given.next()?,
        delay: given.next(),
        rise: given.next(),
        fall: given.next(),
        width: given.next(),
        period: given.next(),
    })
}

fn sine(given: &mut IntoIter<String>) -> Option<TimeFunction> {
    Some(TimeFunction::Sine {
        offset: given.next()?,
        amplitude: given.next()?,
        frequency: given.next(),
        delay: given.next(),
        damping: given.next(),
        phase: given.next(),
    })
}

fn exponential(given: &mut IntoIter<String>) -> Option<TimeFunction> {
    Some(TimeFunction::Exponential {
        initial: given.next()?,
        pulsed: given.next()?,
        rise_delay: given.next()?,
        rise_constant: given.next(),
        fall_delay: given.next(),
        fall_constant: given.next(),
    })
}

fn piecewise_linear(given: &mut IntoIter<String>) -> Option<TimeFunction> {
    let mut points = vec![(given.next()?, given.next()?)];
    while let Some(time) = given.next() {
        points.push((time, given.next()?));
    }
    Some(TimeFunction::PiecewiseLinear { points, repeat_from: None, delay: None })
}

fn once<T>(target: &mut Option<T>, value: T, what: &str) -> Result<()> {
    match target.replace(value) {
        None => Ok(()),
        Some(_) => Err(Refusal::invalid(WHAT, format!("a second {what}"))),
    }
}

fn misplaced(text: &str) -> Refusal {
    Refusal::unsupported(WHAT, format!("{text:?} stands where DC, AC or a time function belongs"))
}

#[cfg(test)]
mod tests;
