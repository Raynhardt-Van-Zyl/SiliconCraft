//! The circuits as input files for ngspice, by its public manual.

use siliconcraft_spice::{FrequencyGrid, Source, SourceValue};

use crate::circuits::{Circuit, Start};

/// What decides the error of a transient in ngspice.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Settings {
    pub method: &'static str,
    /// The longest step is the stop time divided by this.
    pub steps: f64,
    /// All tolerances are multiplied by this.
    pub looser: f64,
}

/// ngspice reads a rise or fall time of 0 as the output step, which is this part of the stop time here.
pub const OUTPUT_STEPS: f64 = 1000.0;

impl Settings {
    /// What the native solver is compared with.
    pub const REFERENCE: Self = Self { method: "trap", steps: 20_000.0, looser: 1.0 };
    /// Twice the step and ten times the tolerances. The method is of second order, so the error of the
    /// reference is about a third of its distance from this run, but for signals that can jump.
    pub const COARSER: Self = Self { steps: 10_000.0, looser: 10.0, ..Self::REFERENCE };
    /// Another formula, whose error is four times as large at the same step.
    pub const GEAR: Self = Self { method: "gear", ..Self::REFERENCE };

    /// By default ngspice allows an error of 1e-14 C in a charge, a hundredth of 1 pF at 1 V.
    fn options(self, tight: bool) -> String {
        let Self { method, looser, .. } = self;
        let tolerances =
            format!(" reltol={:e} vntol={:e} abstol={:e} chgtol={:e} trtol=1", 1e-7 * looser, 1e-9 * looser, 1e-13 * looser, 1e-20 * looser);
        format!(".options method={method} maxord=2{}", if tight { tolerances.as_str() } else { "" })
    }
}

/// A source with its value over time. No DC value is written, because ngspice would take that for the
/// operating point and not the value at time 0.
///
/// A missing period is the stop time, so that a pulse without one is repeated there, and a width of 0 is
/// read as the stop time. So both are written as other numbers.
fn card(source: &Source, stop: f64) -> String {
    let Source { name, plus, minus, value, ac, kind: _ } = source;
    let value = match value {
        SourceValue::Dc(value) => format!("{value:e}"),
        SourceValue::Pulse { initial, pulsed, delay, rise, width, fall, period } => {
            let width = if *width == 0.0 { 1e-12 * stop } else { *width };
            format!("PULSE({initial:e} {pulsed:e} {delay:e} {rise:e} {fall:e} {width:e} {:e})", period.unwrap_or(4.0 * stop))
        }
        SourceValue::PiecewiseLinear(points) => {
            format!("PWL({})", points.iter().map(|(time, value)| format!("{time:e} {value:e}")).collect::<Vec<_>>().join(" "))
        }
        SourceValue::Sine { offset, amplitude, frequency_hz, delay } => format!("SIN({offset:e} {amplitude:e} {frequency_hz:e} {delay:e})"),
    };
    let ac = ac.map(|ac| format!(" AC {:e} {:e}", ac.magnitude, ac.phase_degrees)).unwrap_or_default();
    format!("{name} {plus} {minus} {value}{ac}\n")
}

/// The input file: the lines of the circuit, with the initial values on them, and its sources.
pub fn deck(circuit: &Circuit, settings: Settings) -> String {
    let Circuit { name, elements, sources, start, tight, stop, ac: _, jumping: _ } = circuit;
    let mut text = format!("{name}\n");
    let mut initial = if matches!(start, Start::Elements(_)) { circuit.initial() } else { Vec::new() };
    for line in elements.lines() {
        text.push_str(line);
        if let Some(own) = initial.iter().position(|value| line.split_whitespace().next() == Some(value.element.as_str())) {
            let value = initial.swap_remove(own).value;
            // Without `ic=` it starts at 0.
            if value != 0.0 {
                text.push_str(&format!(" ic={value:e}"));
            }
        }
        text.push('\n');
    }
    assert!(initial.is_empty(), "{name}: the elements of {initial:?} are not on lines of their own");
    text.extend(sources.iter().map(|source| card(source, stop.unwrap_or(1.0))));
    if let Start::Nets(nets) = start {
        text.extend(nets.iter().map(|(_, net, value)| format!(".ic v({net})={value:e}\n")));
    }
    text + &settings.options(*tight) + "\n.end\n"
}

/// The commands that run the operating point and the AC analysis of the loaded circuit.
pub fn still(circuit: &Circuit) -> Vec<String> {
    let grid = circuit.ac.map(|grid| {
        let (kind, points, start_hz, stop_hz) = match grid {
            FrequencyGrid::Decade { points_per_decade, start_hz, stop_hz } => ("dec", points_per_decade, start_hz, stop_hz),
            FrequencyGrid::Octave { points_per_octave, start_hz, stop_hz } => ("oct", points_per_octave, start_hz, stop_hz),
            FrequencyGrid::Linear { points, start_hz, stop_hz } => ("lin", points, start_hz, stop_hz),
        };
        format!("ac {kind} {points} {start_hz:e} {stop_hz:e}")
    });
    circuit.has_operating_point().then(|| "op".to_owned()).into_iter().chain(grid).collect()
}

/// The command that runs the transient analysis of the loaded circuit.
pub fn transient(circuit: &Circuit, settings: Settings) -> Option<String> {
    let uic = if matches!(circuit.start, Start::Elements(_)) { " uic" } else { "" };
    circuit.stop.map(|stop| format!("tran {:e} {stop:e} 0 {:e}{uic}", stop / OUTPUT_STEPS, stop / settings.steps))
}
