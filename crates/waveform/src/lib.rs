//! Waveforms: simulator output readers, measurements, derived signals and run comparison
//!
//! - Design: DESIGN_SPEC.md §4.3, §10.2 and §12.2
//! - Milestone: M3
//! - Reuse: Nothing ported. The readers are written from the public ngspice rawfile documentation and IEEE 1364, never from a simulator's source (AGENTS.md).
//!
//! **Status: partly implemented.** Working, with tests: the ngspice rawfile reader
//! ([`read_ngspice_raw`]), the four-state VCD reader ([`read_vcd`]), measurements ([`measure`]), signals
//! calculated from others ([`derive()`]), run comparison ([`compare`]), display decimation ([`decimate`]) and
//! comma-separated values ([`write_csv`]). [`read_fst`] still returns [`Refusal::NotImplemented`].
//!
//! Analog results ([`WaveformSet`]) are samples over one shared sweep. Digital results
//! ([`DigitalSet`]) are changes of state, each signal at its own integer times. The two are
//! separate types because `x`, `z` and vectors have no honest value in an `f64`.
//!
//! Values are `f64`, as simulators write them. Between two samples a waveform is the straight line
//! joining them, and nothing is extrapolated. The readers keep a NaN or an infinity that the file
//! records. [`measure`], [`derive()`], [`compare`], [`decimate`] and [`write_csv`] refuse them.
//!
//! # Derived signals
//!
//! [`derive()`] calculates a signal from an expression such as `v(out)/v(in)`, one value for each sample.
//! [`Derivation`] gives it a name, and [`add_derived`] puts it beside the others, so that it can be measured and written
//! like them.
//!
//! ```text
//! expression = term { ("+" | "-") term }
//! term       = factor { ("*" | "/") factor }
//! factor     = { "-" } operand | operand "^" { "-" } operand
//! operand    = number | name | "pi" | function "(" expression [ "," expression ] ")" | "(" expression ")"
//! number     = decimal [ "e" [ "+" | "-" ] digits | scale ]
//! scale      = "t" | "g" | "meg" | "k" | "m" | "u" | "n" | "p" | "f"
//! name       = word | "v(" net ")" | "i(" source ")" | "'" any text "'"
//! ```
//!
//! **Order.** Powers come before `*` and `/`, and those before `+` and `-`. Operators of one kind go from left to right, so
//! `a/b*c` is `(a/b)*c`. `2^-1` is a half. `-2^2` and `2^3^2` are refused, because programs do not agree on them.
//!
//! **Numbers** have the scale factors of SPICE. Two of them are refused as capitals: `M`, a thousandth in SPICE and a million
//! elsewhere, and `F`, a femto or a farad. A number has no unit, so `1.8V` is refused too.
//!
//! **Names** are compared exactly, as in [`measure`]. A word has letters, digits and `_ . : # @ $ [ ]`, and does not start with
//! a digit: `out`, `time`, `x1.n1`, `v1#branch`, `@m1[id]`. In `v()` and `i()` a name can have anything but blanks, quotes,
//! parentheses, commas and `+ - * / ^`. Any other name goes in single quotes, and `''` is a quote in it: `'v(net-1)'`, or
//! `'v(v-sweep)'`, which is what ngspice calls the voltage that `.dc` sweeps. Without them `v(net-1)` is refused: it is a net
//! or a difference. `out-1` is a difference, and refused if the result has a signal of that name. So a text never means
//! another signal than the one it shows. `v(a,b)` is refused as well, with `v(a)-v(b)` for it.
//!
//! **Functions.** Those marked with a star need all samples of their argument, and an expression can have four of them.
//!
//! | Function | Value |
//! | --- | --- |
//! | `abs(x)` | The magnitude of a real or complex number. It overflows only if the result does. |
//! | `re(z)`, `im(z)` | The two parts of a complex number. |
//! | `phase_deg(z)` | The phase in degrees, above -180 and up to 180. It jumps by 360 where it passes 180, so it can only be added to, subtracted and negated. |
//! | `unwrapped_phase_deg(z)` * | The phase without these jumps. It starts as `phase_deg` does, and each value is within 180 degrees of the one before. If the phase turns further than that between two samples, as after a long delay in a coarse sweep, whole turns are missing. |
//! | `db20(x)` | `20*log10(abs(x))`, for voltages, currents and their ratios. |
//! | `db10(x)` | `10*log10(x)`, for powers. |
//! | `sqrt(x)`, `exp(x)`, `ln(x)`, `log10(x)` | Of real numbers. The root of a negative one is refused. |
//! | `min(a, b)`, `max(a, b)` | The smaller or larger of two real numbers at each sample. The extremes of a signal over the sweep are measurements. |
//! | `deriv(x)` * | The derivative over the sweep. At a sample it is the slope of the parabola through it and its two neighbours, which lies between the slopes of the two lines that meet there. At both ends it is the slope of the line. |
//! | `integ(x)` * | The integral from the first point of the sweep, which is the area under the straight lines. |
//!
//! `log`, `db` and `phase` have more than one meaning, so they are refused with the names to use.
//!
//! **Values.** A real number becomes complex where it meets a complex one. A power needs real numbers. A calculation without a
//! finite result is refused with its place, the numbers in it and the point of the sweep: a division by zero, the logarithm
//! of zero, the phase of zero, which has none, or an overflow. `0^0` is 1.
//!
//! **Units.** V, A, s and Hz are multiplied and divided, so `v(out)/v(in)` has no unit and `v(vdd)*i(vdd)` is in W. A sum
//! of different units is refused. A number says nothing about its unit: in `v(out) - 0.5` it is in volts, but in
//! `i(vdd)*1.8` it can be a voltage or a factor. So a product or a quotient with a number has the [`Quantity`] of
//! ngspice's `notype`, and no unit is shown. None is shown either for what is no product of whole powers, such as
//! `sqrt(v(out))`, which is [`Quantity::Untracked`]. Two of those are not told apart, so a sum of the roots of a voltage and
//! of a current is not refused. `exp`, `ln` and `log10` take the number in the SI unit and give a
//! number. In an AC analysis the product of a voltage and a current is refused, with a number as a factor too, because it is
//! not their power. A factor in an earlier derivation of the same list is seen too, but not one in a signal that was in the
//! result before.
//!
//! **Between the samples** a derived signal is a straight line like any other, and that is not the calculation on the lines
//! of its operands. In the middle of a step the line of a product `a*b` is off by a quarter of the step of `a` times the step of
//! `b`. The line of a quotient `q = a/b` is off by at most a quarter of the step of `q` times the step of `b`, divided by the
//! smaller of the two values of `b`. A smaller step of the sweep makes both smaller with its square. This is not so where `b`
//! passes zero between two samples: the quotient goes to infinity there, and the line crosses levels that it never has. A
//! minimum or a maximum is that of the samples.
//!
//! **Limits.** An expression has at most 4096 bytes and 64 parentheses in each other.
#![allow(unused_variables)] // Parameters of remaining stubs.

pub use siliconcraft_refusal::{Refusal, Result};

mod compare;
mod csv;
mod decimate;
mod derive;
mod expression;
mod measure;
mod quantity;
mod raw;
mod samples;
mod vcd;

pub use compare::{Difference, Run, Tolerance, compare};
pub use csv::write_csv;
pub use decimate::{DisplayPoint, decimate};
pub use derive::{Derivation, add_derived, check_derivations, check_for_analysis, derive};
pub use expression::Expression;
pub use measure::{Crossing, Edge, Measurement, measure};
pub use quantity::{Quantity, Unit};
pub use raw::read_ngspice_raw;
pub use vcd::{BitRange, DigitalSet, DumpGap, Logic, LogicValue, Scope, ScopeKind, Trace, TraceValue, Variable, VariableKind, read_vcd};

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
    fn remaining_stubs_refuse() {
        assert!(matches!(read_fst(&[]), Err(Refusal::NotImplemented { .. })));
    }
}
