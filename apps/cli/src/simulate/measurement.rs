//! The text of a measurement on the command line.

use siliconcraft_engine::{Crossing, Edge, Measurement, Result, WaveformSet, is_ground, measure, parse_spice_number};

use super::{Derived, invalid};
use crate::nets::{listing, quoted};

/// What a measurement can say, for the help and for refusals.
pub(super) const FORMS: &str = "  value <signal> at <x>       the value at a point of the sweep, on a line between its neighbours
  value <signal>              the value in an operating point (.op)
  min <signal>                the smallest sample
  max <signal>                the largest sample
  average <signal>            the mean over the sweep
  cross <signal> <rising|falling> <level> [after <x>]
                              the first point of the sweep where the signal passes the level
  delay <signal> <rising|falling> <level> to <signal> <rising|falling> <level> [after <t>]
                              the time from the first crossing to the second one (.tran)
  rise <signal>               the time of the first rise from 10% to 90% of the signal's range (.tran)
  bandwidth <signal>          the frequency where a low-pass response has lost 3 dB (.ac)
";

/// A measurement as it was asked for, and what it means.
#[derive(Debug, Clone, PartialEq)]
pub struct AskedMeasurement {
    /// The words that were given, with one blank between them.
    pub text: String,
    pub measurement: Measurement,
}

/// A value, and the unit if the measured signals settle it, or the reason why there is none.
pub(super) type Measured = std::result::Result<(f64, Option<String>), String>;

impl AskedMeasurement {
    pub(super) fn parse(text: &str) -> Result<Self> {
        let words: Vec<&str> = text.split_whitespace().collect();
        let measurement =
            read(&words)?.ok_or_else(|| invalid(format!("--measure {} is none of these forms:\n{}", quoted(text), FORMS.trim_end())))?;
        Ok(Self { text: words.join(" "), measurement })
    }

    /// `derived` are the signals that were asked for. Those that there are have been put into the result.
    pub(super) fn take(&self, waveforms: &WaveformSet, derived: &[Derived]) -> Measured {
        for name in signals(&self.measurement) {
            if derived.iter().any(|(derivation, answer)| derivation.name() == name && answer.is_err()) {
                return Err(format!("{} could not be derived", quoted(name)));
            }
            if !waveforms.signals.iter().any(|signal| signal.name == *name) {
                if name.strip_prefix("v(").and_then(|name| name.strip_suffix(')')).is_some_and(is_ground) {
                    return Err(format!("{} is the ground, which is 0 V and has no signal", quoted(name)));
                }
                let known = listing(waveforms.signals.iter().map(|signal| quoted(&signal.name)));
                return Err(format!("the result has no signal {}, only {known}", quoted(name)));
            }
        }
        match measure(waveforms, &self.measurement) {
            Ok(value) => Ok((value, self.measurement.unit(waveforms))),
            Err(refusal) => Err(super::reason_of(refusal)),
        }
    }
}

fn signals(measurement: &Measurement) -> Vec<&String> {
    match measurement {
        Measurement::Value { signal }
        | Measurement::ValueAt { signal, .. }
        | Measurement::Min { signal }
        | Measurement::Max { signal }
        | Measurement::Average { signal }
        | Measurement::RiseTime { signal, .. }
        | Measurement::Bandwidth3Db { signal } => vec![signal],
        Measurement::Crossing { crossing, .. } => vec![&crossing.signal],
        Measurement::Delay { from, to, .. } => vec![&from.signal, &to.signal],
    }
}

/// The measurement, or nothing if the words have none of the forms.
fn read(words: &[&str]) -> Result<Option<Measurement>> {
    // ngspice writes every name in lower case.
    let signal = |name: &str| name.to_ascii_lowercase();
    Ok(Some(match words {
        ["value", name] => Measurement::Value { signal: signal(name) },
        ["value", name, "at", at] => Measurement::ValueAt { signal: signal(name), at: number(at)? },
        ["min", name] => Measurement::Min { signal: signal(name) },
        ["max", name] => Measurement::Max { signal: signal(name) },
        ["average", name] => Measurement::Average { signal: signal(name) },
        ["rise", name] => Measurement::RiseTime { signal: signal(name), low_fraction: 0.1, high_fraction: 0.9 },
        ["bandwidth", name] => Measurement::Bandwidth3Db { signal: signal(name) },
        ["cross", name, edge, level, after @ ..] => {
            let (Some(crossing), Some(after)) = (crossing(name, edge, level)?, start(after)?) else { return Ok(None) };
            Measurement::Crossing { crossing, after }
        }
        ["delay", from, from_edge, from_level, "to", to, to_edge, to_level, after @ ..] => {
            let ends = (crossing(from, from_edge, from_level)?, crossing(to, to_edge, to_level)?, start(after)?);
            let (Some(from), Some(to), Some(after)) = ends else { return Ok(None) };
            Measurement::Delay { from, to, after }
        }
        _ => return Ok(None),
    }))
}

fn crossing(name: &str, edge: &str, level: &str) -> Result<Option<Crossing>> {
    let edge = match edge {
        "rising" => Edge::Rising,
        "falling" => Edge::Falling,
        _ => return Ok(None),
    };
    Ok(Some(Crossing { signal: name.to_ascii_lowercase(), level: number(level)?, edge }))
}

/// Where to look for a crossing from. The outer value is nothing if the words are something else.
fn start(words: &[&str]) -> Result<Option<Option<f64>>> {
    match words {
        [] => Ok(Some(None)),
        ["after", at] => number(at).map(|at| Some(Some(at))),
        _ => Ok(None),
    }
}

/// A SPICE number, such as `0.9`, `900m` or `1e-9`, as the nearest `f64`.
fn number(text: &str) -> Result<f64> {
    let exact = parse_spice_number(text).map_err(|refusal| invalid(format!("--measure: {}", super::reason_of(refusal))))?;
    exact.parse().ok().filter(|value: &f64| value.is_finite()).ok_or_else(|| invalid(format!("--measure: {} is out of range", quoted(text))))
}

/// A value with every digit that it has, and its unit.
pub(super) fn exact(value: f64, unit: Option<&str>) -> String {
    match unit {
        Some(unit) => format!("{value:?} {unit}"),
        None => format!("{value:?}"),
    }
}
