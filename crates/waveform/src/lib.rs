//! Waveforms: simulator output readers, measurements, derived signals and run comparison
//!
//! - Design: DESIGN_SPEC.md §4.3, §10.2 and §12.2
//! - Milestone: M3
//! - Reuse: Nothing ported. The readers are written from the public ngspice rawfile documentation and IEEE 1364, never from a simulator's source (AGENTS.md).
//!
//! **Status: partly implemented.** Working, with tests: the ngspice rawfile reader
//! ([`read_ngspice_raw`]), the four-state VCD reader ([`read_vcd`]), measurements ([`measure`]),
//! run comparison ([`compare`]), display decimation ([`decimate`]) and comma-separated values
//! ([`write_csv`]). [`read_fst`] and [`derive()`] still return [`Refusal::NotImplemented`].
//!
//! Analog results ([`WaveformSet`]) are samples over one shared sweep. Digital results
//! ([`DigitalSet`]) are changes of state, each signal at its own integer times. The two are
//! separate types because `x`, `z` and vectors have no honest value in an `f64`.
//!
//! Values are `f64`, as simulators write them. Between two samples a waveform is the straight line
//! joining them, and nothing is extrapolated. The readers keep a NaN or an infinity that the file
//! records. [`measure`], [`compare`], [`decimate`] and [`write_csv`] refuse them.
#![allow(unused_variables)] // Parameters of remaining stubs.

pub use siliconcraft_refusal::{Refusal, Result};

mod compare;
mod csv;
mod decimate;
mod measure;
mod raw;
mod samples;
mod vcd;

pub use compare::{Difference, Run, Tolerance, compare};
pub use csv::write_csv;
pub use decimate::{DisplayPoint, decimate};
pub use measure::{Crossing, Edge, Measurement, measure};
pub use raw::read_ngspice_raw;
pub use vcd::{BitRange, DigitalSet, DumpGap, Logic, LogicValue, Scope, ScopeKind, Trace, TraceValue, Variable, VariableKind, read_vcd};

/// What a signal measures, as its simulator declares it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Quantity {
    Time,
    Frequency,
    Voltage,
    Current,
    /// Any other type name, unchanged, such as ngspice's `notype` or `impedance`.
    Other(String),
}

impl Quantity {
    /// The SI unit, when the quantity settles it.
    pub const fn unit(&self) -> Option<&'static str> {
        match self {
            Self::Time => Some("s"),
            Self::Frequency => Some("Hz"),
            Self::Voltage => Some("V"),
            Self::Current => Some("A"),
            Self::Other(_) => None,
        }
    }
}

/// A complex sample, such as a phasor from an AC analysis.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Complex {
    pub re: f64,
    pub im: f64,
}

/// The samples of one signal.
#[derive(Debug, Clone, PartialEq)]
pub enum Values {
    Real(Vec<f64>),
    Complex(Vec<Complex>),
}

impl Values {
    pub fn len(&self) -> usize {
        match self {
            Self::Real(values) => values.len(),
            Self::Complex(values) => values.len(),
        }
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
}

/// One signal, with a sample for every sweep point.
#[derive(Debug, Clone, PartialEq)]
pub struct Signal {
    pub name: String,
    pub quantity: Quantity,
    /// Display hints the file attaches to the signal, as written, such as `grid=3`.
    pub attributes: Vec<String>,
    pub values: Values,
}

/// The variable an analysis steps through: time, frequency or a swept source.
#[derive(Debug, Clone, PartialEq)]
pub struct Sweep {
    pub name: String,
    pub quantity: Quantity,
    /// Display hints, as in [`Signal::attributes`].
    pub attributes: Vec<String>,
    pub values: Vec<f64>,
}

/// The output of one analysis: a sweep and the signals over it.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct WaveformSet {
    /// The circuit's title. Empty when the source gives none.
    pub title: String,
    /// The run's date, as written. Empty when the source gives none.
    pub date: String,
    /// The analysis, as the simulator names it, such as `Transient Analysis`.
    pub analysis: String,
    /// The simulator's `Command:` lines, in order.
    pub commands: Vec<String>,
    /// `None` for a result without a sweep, such as an operating point. Every signal then holds
    /// one sample.
    pub sweep: Option<Sweep>,
    pub signals: Vec<Signal>,
}

/// TODO(M3): Read an FST file.
pub fn read_fst(bytes: &[u8]) -> Result<DigitalSet> {
    Err(Refusal::not_implemented("waveform::read_fst", "§4.3"))
}

/// TODO(M3): A derived signal from an expression such as `v(out)/v(in)`.
pub fn derive(set: &WaveformSet, expression: &str) -> Result<Signal> {
    Err(Refusal::not_implemented("waveform::derive", "§4.3"))
}

/// A decimal number as simulators print it, rounded to the nearest `f64`. `None` for a malformed
/// number and for one beyond the finite range, which would otherwise read as an infinity.
fn parse_number(text: &str) -> Option<f64> {
    let value: f64 = text.parse().ok()?;
    (!value.is_infinite() || !text.contains(|c: char| c.is_ascii_digit())).then_some(value)
}

/// The start of some input text, quoted for a refusal.
fn excerpt(text: &str) -> String {
    const SHOWN: usize = 40;
    let start: String = text.chars().take(SHOWN).collect();
    if start.len() < text.len() { format!("{start:?}...") } else { format!("{start:?}") }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn numbers_never_overflow_into_an_infinity() {
        assert_eq!(parse_number("-1.25e-3"), Some(-0.00125));
        assert_eq!(parse_number("inf"), Some(f64::INFINITY));
        assert_eq!(parse_number("-inf"), Some(f64::NEG_INFINITY));
        assert!(parse_number("-nan").is_some_and(f64::is_nan));
        for malformed in ["1e999", "-1e999", "", "1.5V", "1,5", "0x10", "1.#INF", "1 2"] {
            assert_eq!(parse_number(malformed), None, "{malformed:?}");
        }
    }

    #[test]
    fn units_belong_to_their_quantities() {
        let units = [Quantity::Time, Quantity::Frequency, Quantity::Voltage, Quantity::Current, Quantity::Other("notype".into())];
        assert_eq!(units.map(|quantity| quantity.unit()), [Some("s"), Some("Hz"), Some("V"), Some("A"), None]);
    }

    #[test]
    fn remaining_stubs_refuse() {
        assert!(matches!(read_fst(&[]), Err(Refusal::NotImplemented { .. })));
        assert!(matches!(derive(&WaveformSet::default(), "v(out)"), Err(Refusal::NotImplemented { .. })));
    }
}
