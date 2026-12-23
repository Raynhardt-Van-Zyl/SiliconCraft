//! The ngspice rawfile reader, written from the format's public documentation.

use crate::{Complex, Quantity, Refusal, Result, Signal, Sweep, Values, WaveformSet, excerpt, parse_number};

const WHAT: &str = "waveform::read_ngspice_raw";
const NUMBER_BYTES: usize = 8;

/// Read every plot of an ngspice raw file, ASCII or binary, real or complex.
///
/// A plot is a block of `Key: value` lines, a `Variables:` table and its data. `Values:` data are
/// decimal: each point is its index, counted from 0, and one value per variable, complex values as
/// `re,im`. `Binary:` data start right after that line's newline and hold one 8-byte IEEE 754
/// number per real value and two per complex value, point by point. Binary numbers are read as
/// little-endian: the file does not record its byte order, and ngspice writes the host's.
///
/// Variable 0 becomes the sweep. A plot with a single point has a sweep only if variable 0 is time,
/// frequency or, outside an operating point, a swept source such as `v-sweep` or `v(v-sweep)`.
/// Otherwise every variable is a signal. In a complex plot the sweep must have zero imaginary parts.
/// Subnormal numbers count as zero there: ngspice does not set that part of a frequency, and what is
/// left in memory reads as such a number.
///
/// Counts are checked against the bytes present before memory for the samples is allocated. Refused,
/// with the byte offset:
/// - missing or left-over data, wrong point or variable indices, and malformed numbers;
/// - an ASCII file that ends right after a number, because a cut number still reads as one;
/// - binary data followed by anything but another plot's `Title:` line. A plot with missing numbers
///   would otherwise take the start of the next plot for them;
/// - header fields and flags other than `real`, `complex` and `padded`, since another simulator's
///   extension can change what the numbers mean;
/// - `unpadded` plots, and a `dims=` that does not cover every point. A vector shorter than its plot
///   is filled up with values that are not results, and only `dims=` can show that;
/// - a variable whose `scale=` names a sweep other than variable 0;
/// - header text that is not UTF-8.
///
/// Whitespace between plots and at the end of the file is ignored. NaN and infinities are kept, and
/// so is every `key=value` attribute of a variable, as written.
pub fn read_ngspice_raw(bytes: &[u8]) -> Result<Vec<WaveformSet>> {
    let mut input = Input { bytes, offset: 0 };
    let mut sets = Vec::new();
    let mut after_binary = false;
    loop {
        input.skip_whitespace();
        if input.rest().is_empty() {
            break;
        }
        if after_binary && !input.rest().starts_with(b"Title:") {
            return Err(invalid(input.offset, "expected the \"Title:\" line of another plot: the binary data before it do not match their counts"));
        }
        let (set, binary) = read_plot(&mut input)?;
        sets.push(set);
        after_binary = binary;
    }
    if sets.is_empty() {
        return Err(invalid(0, "the file holds no plot"));
    }
    Ok(sets)
}

fn invalid(offset: usize, reason: impl std::fmt::Display) -> Refusal {
    Refusal::invalid(WHAT, format!("at byte {offset}, {reason}"))
}

fn unsupported(offset: usize, reason: impl std::fmt::Display) -> Refusal {
    Refusal::unsupported(WHAT, format!("at byte {offset}, {reason}"))
}

struct Input<'a> {
    bytes: &'a [u8],
    offset: usize,
}

/// A piece of text and where it starts.
#[derive(Clone, Copy)]
struct Text<'a> {
    offset: usize,
    text: &'a str,
}

impl<'a> Input<'a> {
    fn rest(&self) -> &'a [u8] {
        &self.bytes[self.offset..]
    }

    fn skip_whitespace(&mut self) {
        self.offset += self.rest().iter().take_while(|byte| byte.is_ascii_whitespace()).count();
    }

    /// Take `length` bytes as text.
    fn text(&mut self, length: usize) -> Result<Text<'a>> {
        let offset = self.offset;
        let text = std::str::from_utf8(&self.rest()[..length])
            .map_err(|error| unsupported(offset + error.valid_up_to(), "bytes that are not UTF-8 text"))?;
        self.offset += length;
        Ok(Text { offset, text })
    }

    /// The next line that is not blank, trimmed. Its newline is consumed and nothing after it.
    fn line(&mut self) -> Result<Text<'a>> {
        self.skip_whitespace();
        let rest = self.rest();
        if rest.is_empty() {
            return Err(invalid(self.offset, "the file ends inside a plot header"));
        }
        let newline = rest.iter().position(|&byte| byte == b'\n');
        let line = self.text(newline.unwrap_or(rest.len()))?;
        self.offset += usize::from(newline.is_some());
        Ok(Text { text: line.text.trim_ascii_end(), ..line })
    }

    /// The next word of ASCII data.
    fn word(&mut self) -> Result<Text<'a>> {
        self.skip_whitespace();
        let rest = self.rest();
        let word = self.text(rest.iter().take_while(|byte| !byte.is_ascii_whitespace()).count())?;
        if word.text.is_empty() {
            return Err(invalid(word.offset, "the file ends inside the values"));
        }
        if self.offset == self.bytes.len() {
            return Err(invalid(word.offset, "the file ends without a newline after a number, which may be cut short"));
        }
        Ok(word)
    }
}

impl<'a> Text<'a> {
    fn invalid(&self, reason: impl std::fmt::Display) -> Refusal {
        invalid(self.offset, reason)
    }

    /// Split a `Key: value` line.
    fn field(&self) -> Result<(&'a str, &'a str)> {
        let (key, value) =
            self.text.split_once(':').ok_or_else(|| self.invalid(format_args!("expected a header line, found {}", excerpt(self.text))))?;
        Ok((key, value.trim_ascii()))
    }

    fn set<T>(&self, field: &mut Option<T>, value: T) -> Result<()> {
        if field.replace(value).is_some() {
            return Err(self.invalid(format_args!("the plot header repeats {}", excerpt(self.text))));
        }
        Ok(())
    }

    fn count(&self, value: &str) -> Result<usize> {
        value.parse().map_err(|_| self.invalid(format_args!("{} is not a count", excerpt(value))))
    }

    /// Whether the plot holds complex data.
    fn flags(&self, value: &str) -> Result<bool> {
        let mut complex = None;
        for flag in value.split_ascii_whitespace() {
            match flag {
                "real" => self.set(&mut complex, false)?,
                "complex" => self.set(&mut complex, true)?,
                "padded" => {}
                "unpadded" => return Err(unsupported(self.offset, "an unpadded plot, whose vectors can differ in length")),
                _ => return Err(unsupported(self.offset, format_args!("the flag {}", excerpt(flag)))),
            }
        }
        complex.ok_or_else(|| self.invalid("the flags name neither real nor complex data"))
    }
}

/// The next plot, and whether its data are binary.
fn read_plot(input: &mut Input) -> Result<(WaveformSet, bool)> {
    let (mut title, mut date, mut analysis, mut flags) = (None, None, None, None);
    let (mut variables, mut points) = (None, None);
    let mut commands = Vec::new();
    let (table, first_row) = loop {
        let line = input.line()?;
        let (key, value) = line.field()?;
        match key {
            "Title" => line.set(&mut title, value)?,
            "Date" => line.set(&mut date, value)?,
            "Plotname" => line.set(&mut analysis, value)?,
            "Flags" => line.set(&mut flags, line.flags(value)?)?,
            "No. Variables" => line.set(&mut variables, line.count(value)?)?,
            "No. Points" => line.set(&mut points, line.count(value)?)?,
            "Command" => commands.push(value.to_string()),
            // The documentation shows the first row on this line. ngspice starts a new one.
            "Variables" => break (line, Some(Text { text: value, ..line }).filter(|row| !row.text.is_empty())),
            _ => return Err(unsupported(line.offset, format_args!("the header field {}", excerpt(key)))),
        }
    };
    let missing = |field: &str| table.invalid(format_args!("the plot has no {field:?} line before its variables"));
    let analysis = analysis.ok_or_else(|| missing("Plotname"))?;
    let complex = flags.ok_or_else(|| missing("Flags"))?;
    let points = points.ok_or_else(|| missing("No. Points"))?;
    let count = variables.ok_or_else(|| missing("No. Variables"))?;
    if count == 0 {
        return Err(table.invalid("the plot has no variables"));
    }

    let mut signals = Vec::<Signal>::new();
    let mut row = first_row;
    for index in 0..count {
        let line = match row.take() {
            Some(line) => line,
            None => input.line()?,
        };
        let sweep = signals.first().map(|signal| signal.name.as_str());
        let signal = read_variable(&line, index, points, sweep, complex)?;
        signals.push(signal);
    }

    let line = input.line()?;
    let binary = match line.field()? {
        ("Values", "") => false,
        ("Binary", "") => true,
        _ => return Err(line.invalid(format_args!("expected \"Values:\" or \"Binary:\", found {}", excerpt(line.text)))),
    };
    if binary {
        read_binary(input, points, complex, &mut signals)?;
    } else {
        read_ascii(input, points, &mut signals)?;
    }

    // A voltage's name can be wrapped, as in `v(v-sweep)`. In an operating point that is a node.
    let swept_source = |name: &str| name.trim_end_matches(')').ends_with("-sweep") && analysis != "Operating Point";
    let has_sweep = points != 1
        || signals.first().is_some_and(|first| matches!(first.quantity, Quantity::Time | Quantity::Frequency) || swept_source(&first.name));
    let sweep = if has_sweep { Some(real_sweep(&table, signals.remove(0))?) } else { None };
    let set = WaveformSet {
        title: title.unwrap_or_default().to_string(),
        date: date.unwrap_or_default().to_string(),
        analysis: analysis.to_string(),
        commands,
        sweep,
        signals,
    };
    Ok((set, binary))
}

/// A row of the variable table: its index, name, type and `key=value` attributes.
fn read_variable(line: &Text, index: usize, points: usize, sweep: Option<&str>, complex: bool) -> Result<Signal> {
    let mut words = line.text.split_ascii_whitespace();
    if words.next().and_then(|word| word.parse().ok()) != Some(index) {
        return Err(line.invalid(format_args!("expected variable {index}, found {}", excerpt(line.text))));
    }
    let (Some(name), Some(kind)) = (words.next(), words.next()) else {
        return Err(line.invalid(format_args!("variable {index} needs a name and a type")));
    };
    let mut attributes = Vec::new();
    for word in words {
        let (key, value) =
            word.split_once('=').ok_or_else(|| line.invalid(format_args!("variable {index} has an unexpected word {}", excerpt(word))))?;
        match key {
            "dims" => {
                let size = value.split(',').try_fold(1_usize, |size, dim| size.checked_mul(dim.parse().ok()?));
                if size != Some(points) {
                    return Err(unsupported(line.offset, format_args!("variable {name:?} with {} for {points} points", excerpt(word))));
                }
            }
            "scale" if Some(value) != sweep => {
                return Err(unsupported(line.offset, format_args!("variable {name:?} with its own sweep {}", excerpt(value))));
            }
            _ => {}
        }
        attributes.push(word.to_string());
    }
    let quantity = match kind {
        "time" => Quantity::Time,
        "frequency" => Quantity::Frequency,
        "voltage" => Quantity::Voltage,
        "current" => Quantity::Current,
        other => Quantity::Other(other.to_string()),
    };
    let values = if complex { Values::Complex(Vec::new()) } else { Values::Real(Vec::new()) };
    Ok(Signal { name: name.to_string(), quantity, attributes, values })
}

fn reserve(signals: &mut [Signal], points: usize) {
    for signal in signals {
        match &mut signal.values {
            Values::Real(values) => values.reserve_exact(points),
            Values::Complex(values) => values.reserve_exact(points),
        }
    }
}

fn read_ascii(input: &mut Input, points: usize, signals: &mut [Signal]) -> Result<()> {
    let start = input.offset;
    // Every index and value takes at least one digit and one separator.
    let least = signals.len().checked_add(1).and_then(|words| words.checked_mul(points)).and_then(|words| words.checked_mul(2));
    if least.is_none_or(|least| least > input.rest().len()) {
        return Err(too_short(start, points, signals.len(), input.rest().len()));
    }
    reserve(signals, points);
    for point in 0..points {
        let index = input.word()?;
        if index.text.parse() != Ok(point) {
            return Err(index.invalid(format_args!("expected the index of point {point}, found {}", excerpt(index.text))));
        }
        for signal in &mut *signals {
            let word = input.word()?;
            let malformed = || word.invalid(format_args!("{} is not a value of {:?}", excerpt(word.text), signal.name));
            match &mut signal.values {
                Values::Real(values) => values.push(parse_number(word.text).ok_or_else(malformed)?),
                Values::Complex(values) => {
                    let (re, im) = word.text.split_once(',').ok_or_else(malformed)?;
                    values.push(Complex { re: parse_number(re).ok_or_else(malformed)?, im: parse_number(im).ok_or_else(malformed)? });
                }
            }
        }
    }
    Ok(())
}

fn read_binary(input: &mut Input, points: usize, complex: bool, signals: &mut [Signal]) -> Result<()> {
    let start = input.offset;
    let numbers = points.checked_mul(signals.len()).and_then(|values| values.checked_mul(1 + usize::from(complex)));
    let data = numbers
        .and_then(|numbers| numbers.checked_mul(NUMBER_BYTES))
        .and_then(|length| input.rest().get(..length))
        .ok_or_else(|| too_short(start, points, signals.len(), input.rest().len()))?;
    input.offset += data.len();
    reserve(signals, points);
    let mut numbers = data.as_chunks::<NUMBER_BYTES>().0.iter().map(|&bytes| f64::from_le_bytes(bytes));
    let mut next = || numbers.next().ok_or_else(|| too_short(start, points, 1, data.len()));
    for _ in 0..points {
        for signal in &mut *signals {
            match &mut signal.values {
                Values::Real(values) => values.push(next()?),
                Values::Complex(values) => values.push(Complex { re: next()?, im: next()? }),
            }
        }
    }
    Ok(())
}

fn too_short(offset: usize, points: usize, variables: usize, bytes: usize) -> Refusal {
    invalid(offset, format_args!("the {bytes} bytes left cannot hold {points} points of {variables} variables"))
}

fn real_sweep(table: &Text, signal: Signal) -> Result<Sweep> {
    let Signal { name, quantity, attributes, values } = signal;
    let values = match values {
        Values::Real(values) => values,
        Values::Complex(values) => {
            if let Some(point) = values.iter().position(|value| value.im != 0.0 && !value.im.is_subnormal()) {
                return Err(unsupported(table.offset, format_args!("the sweep {name:?} has an imaginary part at point {point}")));
            }
            values.into_iter().map(|value| value.re).collect()
        }
    };
    Ok(Sweep { name, quantity, attributes, values })
}

#[cfg(test)]
mod tests;
