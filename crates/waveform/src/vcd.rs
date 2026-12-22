//! The four-state value change dump reader, written from IEEE 1364.

use std::collections::HashMap;
use std::collections::hash_map::Entry;

use crate::{Refusal, Result, excerpt, parse_number};

const WHAT: &str = "waveform::read_vcd";
const DECLARATIONS: [&str; 8] = ["$comment", "$date", "$enddefinitions", "$scope", "$timescale", "$upscope", "$var", "$version"];

/// A digital simulation: the design's named variables and every recorded change of their values.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct DigitalSet {
    /// Every `$date` text, in file order.
    pub dates: Vec<String>,
    /// Every `$version` text, in file order.
    pub versions: Vec<String>,
    /// Every `$comment` text, in file order.
    pub comments: Vec<String>,
    /// Femtoseconds in one unit of time. `None` when the file declares no `$timescale`.
    pub timescale_fs: Option<u64>,
    /// Every `$scope`, in file order. A scope comes after the one that holds it.
    pub scopes: Vec<Scope>,
    /// Every `$var`, in file order.
    pub variables: Vec<Variable>,
    /// The value histories. Variables declared with the same identifier code share one.
    pub traces: Vec<Trace>,
    /// Periods in which the simulator recorded nothing.
    pub gaps: Vec<DumpGap>,
    /// The last time marker, up to which the recorded values hold. `None` when there is none.
    pub end: Option<u64>,
}

impl DigitalSet {
    /// The names of the scopes that hold `variable`, outermost first.
    pub fn scope_path(&self, variable: &Variable) -> Vec<&str> {
        let mut path = Vec::new();
        let mut next = variable.scope;
        while let Some((index, scope)) = next.and_then(|index| Some((index, self.scopes.get(index)?))) {
            path.push(scope.name.as_str());
            // An outer scope comes first, so the walk ends whatever the caller put in the fields.
            next = scope.parent.filter(|&parent| parent < index);
        }
        path.reverse();
        path
    }
}

/// A level of the design hierarchy. A hierarchy is stored as links, not as full paths, so its
/// memory grows with the number of scopes and not with their depth.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Scope {
    pub kind: ScopeKind,
    pub name: String,
    /// An index into [`DigitalSet::scopes`]. `None` at the top.
    pub parent: Option<usize>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ScopeKind {
    Begin,
    Fork,
    Function,
    Module,
    Task,
}

/// A declared name.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Variable {
    /// An index into [`DigitalSet::scopes`]. `None` for a variable outside every scope.
    pub scope: Option<usize>,
    /// The name as written. Brackets attached to the name stay part of it.
    pub name: String,
    pub kind: VariableKind,
    /// The declared size in bits. It carries no meaning for a real variable.
    pub size: u32,
    /// The bit-select or part-select written after the name.
    pub range: Option<BitRange>,
    /// An index into [`DigitalSet::traces`].
    pub trace: usize,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VariableKind {
    Event,
    Integer,
    Parameter,
    Real,
    Realtime,
    Reg,
    Supply0,
    Supply1,
    Time,
    Tri,
    Triand,
    Trior,
    Trireg,
    Tri0,
    Tri1,
    Wand,
    Wire,
    Wor,
}

/// The bits `[msb:lsb]` of a vector. A bit-select `[n]` has both ends at `n`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BitRange {
    pub msb: i64,
    pub lsb: i64,
}

/// A period between `$dumpoff` and `$dumpon`. `$dumpoff` records logic values as `x`. A real
/// variable has no such state, so its value in a gap says nothing.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DumpGap {
    pub from: u64,
    /// `None` when recording never resumed.
    pub until: Option<u64>,
}

/// One bit of a four-state value.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Logic {
    Zero,
    One,
    /// Unknown.
    X,
    /// High impedance.
    Z,
}

impl Logic {
    fn parse(symbol: u8) -> Option<Self> {
        match symbol {
            b'0' => Some(Self::Zero),
            b'1' => Some(Self::One),
            b'x' | b'X' => Some(Self::X),
            b'z' | b'Z' => Some(Self::Z),
            _ => None,
        }
    }

    /// The state that fills the positions left of this one when it is a value's leftmost digit.
    const fn extension(self) -> Self {
        match self {
            Self::Zero | Self::One => Self::Zero,
            Self::X => Self::X,
            Self::Z => Self::Z,
        }
    }
}

/// The changes recorded for one identifier code, in file order. A code can change more than once
/// at the same time, and a change can repeat the value before it, as an event's triggers do.
#[derive(Debug, Clone, PartialEq)]
pub struct Trace {
    times: Vec<u64>,
    values: Recorded,
}

#[derive(Debug, Clone, PartialEq)]
enum Recorded {
    /// The digits of all changes, one after the other, and where each change ends. Digits that
    /// left extension restores are not stored.
    Logic {
        width: u32,
        digits: Vec<Logic>,
        ends: Vec<usize>,
    },
    Real(Vec<f64>),
}

/// The value of a signal after a change.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum TraceValue<'a> {
    Logic(LogicValue<'a>),
    Real(f64),
}

/// A four-state vector. A scalar is a vector of width 1.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LogicValue<'a> {
    width: u32,
    digits: &'a [Logic],
}

impl LogicValue<'_> {
    pub const fn width(&self) -> u32 {
        self.width
    }

    /// Every bit, most significant first, with the digits the file left out filled in: `0` before
    /// a leading `0` or `1`, and otherwise the leading `x` or `z` itself.
    ///
    /// These are [`width`](Self::width) states, and a file of a few bytes can declare 2^32 - 1 of
    /// them. Check the width before collecting them.
    pub fn states(&self) -> impl Iterator<Item = Logic> {
        let fill = self.digits.first().map_or(Logic::X, |leading| leading.extension());
        let missing = (self.width as usize).saturating_sub(self.digits.len());
        std::iter::repeat_n(fill, missing).chain(self.digits.iter().copied())
    }
}

impl Trace {
    fn new(real: bool, width: u32) -> Self {
        let values = if real { Recorded::Real(Vec::new()) } else { Recorded::Logic { width, digits: Vec::new(), ends: Vec::new() } };
        Self { times: Vec::new(), values }
    }

    /// The time of every change, never decreasing.
    pub fn times(&self) -> &[u64] {
        &self.times
    }

    /// The value after the change at `index`.
    pub fn value(&self, index: usize) -> Option<TraceValue<'_>> {
        match &self.values {
            Recorded::Logic { width, digits, ends } => {
                let end = *ends.get(index)?;
                let start = if index == 0 { 0 } else { *ends.get(index - 1)? };
                Some(TraceValue::Logic(LogicValue { width: *width, digits: digits.get(start..end)? }))
            }
            Recorded::Real(values) => values.get(index).copied().map(TraceValue::Real),
        }
    }

    /// The value at `time`, after every change at that time. `None` before the first change.
    ///
    /// A trace does not know when recording paused or stopped: see [`DigitalSet::gaps`] and
    /// [`DigitalSet::end`].
    pub fn at(&self, time: u64) -> Option<TraceValue<'_>> {
        self.value(self.times.partition_point(|&changed| changed <= time).checked_sub(1)?)
    }

    /// Record a logic value from its digits, or say why it does not fit this signal.
    fn push_logic(&mut self, time: u64, text: &str) -> std::result::Result<(), String> {
        let Recorded::Logic { width, digits, ends } = &mut self.values else {
            return Err("a logic value for a real variable".into());
        };
        if text.is_empty() {
            return Err("a vector value without digits".into());
        }
        if text.len() > *width as usize {
            return Err(format!("{} digits for a variable of {width} bits", text.len()));
        }
        let kept = digits.len();
        for symbol in text.bytes() {
            let Some(state) = Logic::parse(symbol) else {
                return Err(format!("the value {}, which is not made of 0, 1, x and z", excerpt(text)));
            };
            // A leading digit that extension puts back is redundant, so equal values are stored alike.
            if let [leading] = digits[kept..]
                && state.extension() == leading
            {
                digits.pop();
            }
            digits.push(state);
        }
        ends.push(digits.len());
        self.times.push(time);
        Ok(())
    }

    fn push_real(&mut self, time: u64, text: &str) -> std::result::Result<(), String> {
        let Recorded::Real(values) = &mut self.values else {
            return Err("a real value for a logic variable".into());
        };
        values.push(parse_number(text).ok_or_else(|| format!("the malformed real number {}", excerpt(text)))?);
        self.times.push(time);
        Ok(())
    }
}

/// Read an IEEE 1364 four-state value change dump.
///
/// Keeps every declaration and change. Several names for one identifier code share a
/// [`Trace`]. Vector values with fewer digits than bits are extended on the left when read back,
/// so a change takes memory for the digits written and not for the declared width. Changes before
/// the first time marker are at time 0, where simulation starts. The file need not close its last
/// scopes.
///
/// Two faults cannot be told from a sound dump. One that was cut off at the end of a line reads as
/// a shorter simulation, because the format has no end marker: compare [`DigitalSet::end`] with the
/// time the run should have reached. And a `$comment` may hold anything, so one without its `$end`
/// runs on to the next `$end`. What it took in is in [`DigitalSet::comments`].
///
/// Refused, with the line number:
/// - decreasing times, and times of 2^64 or more;
/// - undeclared identifier codes, and codes declared again with another size or as real and logic;
/// - values that do not fit their variable: too many digits, or real for logic and the reverse;
/// - a part-select whose length is not the declared size;
/// - changes while dumping is off, time markers inside a `$dump...` section, and sections or
///   declarations without an `$end`. That includes a `$date` or `$version` that runs into the next
///   declaration, and a text whose last word has `$end` stuck to it;
/// - a file that ends right after a time or an identifier code. Either still reads as a valid one
///   when it is cut short;
/// - keywords, scope types and variable types outside the standard, such as extended dumps.
pub fn read_vcd(text: &str) -> Result<DigitalSet> {
    let mut input = Input { text, offset: 0, line: 1 };
    let mut set = DigitalSet::default();
    let codes = read_declarations(&mut input, &mut set)?;
    read_changes(&mut input, &codes, &mut set)?;
    Ok(set)
}

struct Input<'a> {
    text: &'a str,
    offset: usize,
    line: usize,
}

/// A word between whitespace, and the line it is on.
#[derive(Clone, Copy)]
struct Word<'a> {
    text: &'a str,
    line: usize,
}

fn invalid(line: usize, reason: impl std::fmt::Display) -> Refusal {
    Refusal::invalid(WHAT, format!("line {line}: {reason}"))
}

fn unsupported(line: usize, reason: impl std::fmt::Display) -> Refusal {
    Refusal::unsupported(WHAT, format!("line {line}: {reason}"))
}

impl<'a> Input<'a> {
    fn word(&mut self) -> Option<Word<'a>> {
        let rest = &self.text[self.offset..];
        let start = rest.trim_ascii_start();
        let skipped = &rest[..rest.len() - start.len()];
        self.line += skipped.bytes().filter(|&byte| byte == b'\n').count();
        let text = &start[..start.find(|c: char| c.is_ascii_whitespace()).unwrap_or(start.len())];
        self.offset += skipped.len() + text.len();
        (!text.is_empty()).then_some(Word { text, line: self.line })
    }

    /// The text from here up to the `$end` that closes `command`.
    fn body(&mut self, command: &Word) -> Result<&'a str> {
        let start = self.offset;
        while let Some(word) = self.word() {
            if word.text == "$end" {
                return Ok(self.text[start..self.offset - word.text.len()].trim_ascii());
            }
        }
        Err(invalid(command.line, format_args!("{} has no $end", command.text)))
    }

    /// The text of `$date`, `$version` or `$comment`. Without an `$end` of its own it would take in
    /// what follows it, up to the next one.
    fn free_text(&mut self, command: &Word) -> Result<String> {
        let text = self.body(command)?;
        let strays = |word: &&str| word.ends_with("$end") || command.text != "$comment" && DECLARATIONS.contains(word);
        if let Some(word) = text.split_ascii_whitespace().find(strays) {
            let reason = format_args!("the text of {} runs into {}: its $end is missing or not a word of its own", command.text, excerpt(word));
            return Err(invalid(command.line, reason));
        }
        Ok(text.to_string())
    }

    /// Refuse a word that ends the file: it may be cut short.
    fn whole(&self, word: &Word) -> Result<()> {
        if self.offset == self.text.len() {
            return Err(invalid(word.line, format_args!("the file ends without a newline after {}, which may be cut short", excerpt(word.text))));
        }
        Ok(())
    }
}

fn decimal<T: std::str::FromStr>(text: &str) -> Option<T> {
    text.bytes().all(|byte| byte.is_ascii_digit()).then(|| text.parse().ok())?
}

fn read_declarations<'a>(input: &mut Input<'a>, set: &mut DigitalSet) -> Result<HashMap<&'a str, usize>> {
    let mut codes = HashMap::new();
    let mut scope: Option<usize> = None;
    loop {
        let command = input.word().ok_or_else(|| invalid(input.line, "the file ends before $enddefinitions"))?;
        match command.text {
            "$comment" => set.comments.push(input.free_text(&command)?),
            "$date" => set.dates.push(input.free_text(&command)?),
            "$version" => set.versions.push(input.free_text(&command)?),
            "$timescale" => {
                let body = input.body(&command)?;
                let step = timescale(body).ok_or_else(|| invalid(command.line, format_args!("{} is not a timescale", excerpt(body))))?;
                if set.timescale_fs.replace(step).is_some() {
                    return Err(invalid(command.line, "a second $timescale"));
                }
            }
            "$scope" => {
                let body = input.body(&command)?;
                let words: Vec<_> = body.split_ascii_whitespace().collect();
                let [kind, name] = words[..] else {
                    return Err(invalid(command.line, "$scope needs a type and one name"));
                };
                let kind = scope_kind(kind).ok_or_else(|| unsupported(command.line, format_args!("the scope type {}", excerpt(kind))))?;
                set.scopes.push(Scope { kind, name: name.to_string(), parent: scope });
                scope = Some(set.scopes.len() - 1);
            }
            "$upscope" => {
                empty_body(input, &command)?;
                let current = scope.and_then(|index| set.scopes.get(index));
                scope = current.ok_or_else(|| invalid(command.line, "$upscope outside every scope"))?.parent;
            }
            "$var" => {
                let body = input.body(&command)?;
                let (code, mut variable) = variable(command.line, body)?;
                let real = matches!(variable.kind, VariableKind::Real | VariableKind::Realtime);
                variable.scope = scope;
                variable.trace = match codes.entry(code) {
                    Entry::Vacant(entry) => {
                        set.traces.push(Trace::new(real, variable.size));
                        *entry.insert(set.traces.len() - 1)
                    }
                    Entry::Occupied(entry) => *entry.get(),
                };
                let matches = match set.traces.get(variable.trace).map(|trace| &trace.values) {
                    Some(Recorded::Logic { width, .. }) => !real && *width == variable.size,
                    Some(Recorded::Real(_)) => real,
                    None => false,
                };
                if !matches {
                    let reason = format_args!("the identifier code {} is declared again with another size or type", excerpt(code)).to_string();
                    return Err(invalid(command.line, reason));
                }
                set.variables.push(variable);
            }
            "$enddefinitions" => {
                empty_body(input, &command)?;
                return Ok(codes);
            }
            other if other.starts_with('$') => return Err(unsupported(command.line, format_args!("the declaration {}", excerpt(other)))),
            other => return Err(invalid(command.line, format_args!("expected a declaration, found {}", excerpt(other)))),
        }
    }
}

fn empty_body(input: &mut Input, command: &Word) -> Result<()> {
    if input.body(command)?.is_empty() { Ok(()) } else { Err(invalid(command.line, format_args!("unexpected text in {}", command.text))) }
}

/// The step in femtoseconds: 1, 10 or 100 of a unit.
fn timescale(body: &str) -> Option<u64> {
    let digits = body.bytes().take_while(u8::is_ascii_digit).count();
    let (number, unit) = body.split_at(digits);
    let number = match number {
        "1" => 1,
        "10" => 10,
        "100" => 100,
        _ => return None,
    };
    let unit = match unit.trim_ascii_start() {
        "s" => 1_000_000_000_000_000,
        "ms" => 1_000_000_000_000,
        "us" => 1_000_000_000,
        "ns" => 1_000_000,
        "ps" => 1_000,
        "fs" => 1,
        _ => return None,
    };
    Some(number * unit)
}

fn scope_kind(name: &str) -> Option<ScopeKind> {
    Some(match name {
        "begin" => ScopeKind::Begin,
        "fork" => ScopeKind::Fork,
        "function" => ScopeKind::Function,
        "module" => ScopeKind::Module,
        "task" => ScopeKind::Task,
        _ => return None,
    })
}

fn variable_kind(name: &str) -> Option<VariableKind> {
    Some(match name {
        "event" => VariableKind::Event,
        "integer" => VariableKind::Integer,
        "parameter" => VariableKind::Parameter,
        "real" => VariableKind::Real,
        "realtime" => VariableKind::Realtime,
        "reg" => VariableKind::Reg,
        "supply0" => VariableKind::Supply0,
        "supply1" => VariableKind::Supply1,
        "time" => VariableKind::Time,
        "tri" => VariableKind::Tri,
        "triand" => VariableKind::Triand,
        "trior" => VariableKind::Trior,
        "trireg" => VariableKind::Trireg,
        "tri0" => VariableKind::Tri0,
        "tri1" => VariableKind::Tri1,
        "wand" => VariableKind::Wand,
        "wire" => VariableKind::Wire,
        "wor" => VariableKind::Wor,
        _ => return None,
    })
}

/// The identifier code and variable of a `$var` body. The caller sets the scope and trace.
fn variable(line: usize, body: &str) -> Result<(&str, Variable)> {
    let mut words = body.split_ascii_whitespace();
    let (Some(kind), Some(size), Some(code), Some(name)) = (words.next(), words.next(), words.next(), words.next()) else {
        return Err(invalid(line, "$var needs a type, a size, an identifier code and a name"));
    };
    let kind = variable_kind(kind).ok_or_else(|| unsupported(line, format_args!("the variable type {}", excerpt(kind))))?;
    let size = decimal::<u32>(size)
        .filter(|&size| size > 0)
        .ok_or_else(|| invalid(line, format_args!("the size {} is not from 1 to {}", excerpt(size), u32::MAX)))?;
    if !code.bytes().all(|byte| byte.is_ascii_graphic()) {
        return Err(invalid(line, format_args!("the identifier code {} is not printable ASCII", excerpt(code))));
    }
    let select = words.collect::<Vec<_>>().join(" ");
    let range = if select.is_empty() {
        None
    } else {
        let range = bit_range(&select).ok_or_else(|| invalid(line, format_args!("{} is not a bit-select or part-select", excerpt(&select))))?;
        if range.msb.abs_diff(range.lsb) != u64::from(size) - 1 {
            return Err(invalid(line, format_args!("the select {} does not have the declared {size} bits", excerpt(&select))));
        }
        Some(range)
    };
    Ok((code, Variable { scope: None, name: name.to_string(), kind, size, range, trace: 0 }))
}

fn bit_range(select: &str) -> Option<BitRange> {
    let inner = select.strip_prefix('[')?.strip_suffix(']')?;
    let (msb, lsb) = inner.split_once(':').unwrap_or((inner, inner));
    Some(BitRange { msb: msb.trim_ascii().parse().ok()?, lsb: lsb.trim_ascii().parse().ok()? })
}

fn read_changes<'a>(input: &mut Input<'a>, codes: &HashMap<&'a str, usize>, set: &mut DigitalSet) -> Result<()> {
    let mut time = 0;
    // The open `$dump...` section, and when dumping was turned off.
    let mut section: Option<Word> = None;
    let mut off_since: Option<u64> = None;
    while let Some(word) = input.word() {
        let mut symbols = word.text.chars();
        let symbol = symbols.next();
        let rest = symbols.as_str();
        match (symbol, word.text) {
            (_, "$end") => {
                if section.take().is_none() {
                    return Err(invalid(word.line, "$end closes nothing"));
                }
            }
            (Some('$' | '#'), text) if section.is_some() => {
                let open = section.map_or("", |section| section.text);
                return Err(invalid(word.line, format_args!("{} inside {open}, which has no $end yet", excerpt(text))));
            }
            (_, "$comment") => set.comments.push(input.free_text(&word)?),
            (_, "$dumpvars" | "$dumpall") => section = Some(word),
            (_, "$dumpoff") => {
                off_since.get_or_insert(time);
                section = Some(word);
            }
            (_, "$dumpon") => {
                set.gaps.extend(off_since.take().map(|from| DumpGap { from, until: Some(time) }));
                section = Some(word);
            }
            (Some('$'), text) => return Err(unsupported(word.line, format_args!("the simulation keyword {}", excerpt(text)))),
            (Some('#'), text) => {
                input.whole(&word)?;
                let next = decimal(rest).ok_or_else(|| invalid(word.line, format_args!("{} is not a time below 2^64", excerpt(text))))?;
                if next < time {
                    return Err(invalid(word.line, format_args!("time {next} comes after time {time}")));
                }
                time = next;
                set.end = Some(time);
            }
            (symbol, text) => {
                let vector = matches!(symbol, Some('b' | 'B' | 'r' | 'R'));
                let (value, code) = if vector {
                    let code = input.word().ok_or_else(|| invalid(word.line, format_args!("the value {} has no identifier code", excerpt(text))))?;
                    (rest, code)
                } else if matches!(symbol, Some('0' | '1' | 'x' | 'X' | 'z' | 'Z')) {
                    (&text[..text.len() - rest.len()], Word { text: rest, ..word })
                } else {
                    return Err(invalid(word.line, format_args!("expected a value change, found {}", excerpt(text))));
                };
                input.whole(&code)?;
                if off_since.is_some() && section.is_none_or(|section| section.text != "$dumpoff") {
                    return Err(invalid(word.line, "a value change while dumping is off"));
                }
                let trace = codes
                    .get(code.text)
                    .and_then(|&index| set.traces.get_mut(index))
                    .ok_or_else(|| invalid(code.line, format_args!("the identifier code {} is not declared", excerpt(code.text))))?;
                if !vector && matches!(trace.values, Recorded::Logic { width: 2.., .. }) {
                    return Err(invalid(word.line, "a scalar change for a vector variable"));
                }
                let recorded = if matches!(symbol, Some('r' | 'R')) { trace.push_real(time, value) } else { trace.push_logic(time, value) };
                recorded.map_err(|reason| invalid(word.line, reason))?;
            }
        }
    }
    if let Some(section) = section {
        return Err(invalid(section.line, format_args!("{} has no $end", section.text)));
    }
    set.gaps.extend(off_since.map(|from| DumpGap { from, until: None }));
    Ok(())
}

#[cfg(test)]
mod tests;
