//! Small-signal analysis over frequency.

use std::f64::consts::TAU;

use siliconcraft_waveform::{Complex, Quantity, Sweep, Values, WaveformSet};

use crate::circuit::{Kind, Mna, Stop, Storage};
use crate::dc::{refuse_first, solve_still, structure, unheld};
use crate::structure::{Problem, Role, problems};
use crate::value::{about, check_range};
use crate::wide::Wide;
use crate::{AcStimulus, FrequencyGrid, LIMITS, Limits, Refusal, Result};

const WHAT: &str = "spice::ac";
const GRID: &str = "spice::FrequencyGrid::frequencies";

/// The AC response: a complex amplitude for each signal at each frequency, driven only by the
/// magnitudes and phases in [`Source::ac`](crate::Source::ac).
///
/// The frequencies increase strictly and are not negative. At 0 Hz capacitors are open and inductors
/// are shorts, as at an operating point.
///
/// Refused: no source with a nonzero AC magnitude; the structural errors of an operating point if
/// 0 Hz is among the frequencies; above 0 Hz, nets that only current sources lead to and loops of
/// voltage sources; equations whose answer rounding decides, as at the resonance of an LC circuit
/// without loss; and results of more than 2^26 numbers.
pub fn ac(mna: &Mna, frequencies: &[f64]) -> Result<WaveformSet> {
    check(mna, frequencies, LIMITS.values)?;
    solve(mna, frequencies, &LIMITS)
}

/// How many numbers a result holds: a complex sample counts twice.
pub(crate) fn values_per_frequency(mna: &Mna) -> usize {
    2 * mna.unknowns().len() + 1
}

/// Everything that can be refused before solving.
pub(crate) fn check(mna: &Mna, frequencies: &[f64], values: usize) -> Result<()> {
    if frequencies.is_empty() {
        return Err(Refusal::invalid(WHAT, "there are no frequencies"));
    }
    for frequency in frequencies {
        check_range(WHAT, "a frequency", *frequency)?;
    }
    if frequencies[0] < 0.0 || frequencies.windows(2).any(|pair| pair[0] >= pair[1]) {
        return Err(Refusal::invalid(WHAT, "the frequencies must increase strictly and not be negative"));
    }
    if frequencies.len() > values / values_per_frequency(mna) {
        let reason = format!("{} frequencies of {} signals need more than {values} numbers", frequencies.len(), mna.unknowns().len());
        return Err(Refusal::unsupported(WHAT, reason));
    }
    if mna.sources.iter().all(|source| source.ac.is_none_or(|ac| ac.magnitude == 0.0)) {
        return Err(Refusal::invalid(WHAT, "no source has an AC magnitude, so every result would be 0"));
    }
    let (place, problems) = structure_at(mna, frequencies);
    refuse_first(WHAT, place, problems)
}

/// The structural problems, after the text that says where: those at 0 Hz need not hold at any other
/// frequency.
pub(crate) fn structure_at(mna: &Mna, frequencies: &[f64]) -> (&'static str, Vec<Problem>) {
    let still = if frequencies.first() == Some(&0.0) { structure(mna, &unheld(mna)) } else { Vec::new() };
    if !still.is_empty() || frequencies.last() == Some(&0.0) {
        return ("at 0 Hz: ", still);
    }
    let moving = problems(mna, |_, element| match element.kind {
        Kind::Resistor(_) | Kind::Capacitor(_) | Kind::Inductor(_) => Role::Joint,
        Kind::Voltage => Role::Short,
        Kind::Current => Role::Open,
    });
    ("", moving)
}

pub(crate) fn solve(mna: &Mna, frequencies: &[f64], limits: &Limits) -> Result<WaveformSet> {
    // Not `vec![..; n]`: the copies of an empty list have no room.
    let mut columns: Vec<_> = mna.unknowns().iter().map(|_| Vec::with_capacity(frequencies.len())).collect();
    for &frequency in frequencies {
        let x = solve_at(mna, frequency, limits).map_err(|stop| stop.refusal(WHAT, ""))?;
        for (column, x) in columns.iter_mut().zip(x) {
            // Adding 0 turns -0 into 0.
            column.push(Complex { re: x.hi.re + 0.0, im: x.hi.im + 0.0 });
        }
    }
    let sweep = Sweep { name: "frequency".into(), quantity: Quantity::Frequency, attributes: Vec::new(), values: frequencies.to_vec() };
    Ok(WaveformSet { sweep: Some(sweep), ..mna.waveforms("AC Analysis", columns.into_iter().map(Values::Complex).collect()) })
}

pub(crate) fn solve_at(mna: &Mna, frequency: f64, limits: &Limits) -> std::result::Result<Vec<Wide<Complex>>, Stop> {
    let values = mna.sources.iter().map(|source| source.ac.map_or(Complex::default(), phasor));
    if frequency == 0.0 {
        return solve_still(mna, &unheld(mna), values, Some(frequency), limits);
    }
    let rate = Complex { re: 0.0, im: TAU * frequency };
    let (system, _) = mna.system(Storage::Rate(rate), values.map(Wide::new));
    mna.solve(&system, &[], Some(frequency), limits)
}

/// The phasor of a stimulus. The angle is reduced to within 45 degrees of a multiple of 90, so that
/// those multiples are exact.
fn phasor(stimulus: AcStimulus) -> Complex {
    let AcStimulus { magnitude, phase_degrees } = stimulus;
    let quarters = (phase_degrees / 90.0).round();
    let (sin, cos) = (phase_degrees - 90.0 * quarters).to_radians().sin_cos();
    let (re, im) = match quarters.rem_euclid(4.0) {
        1.0 => (-sin, cos),
        2.0 => (-cos, -sin),
        3.0 => (sin, -cos),
        _ => (cos, sin),
    };
    Complex { re: magnitude * re, im: magnitude * im }
}

impl FrequencyGrid {
    /// The frequencies, strictly increasing. The first is exactly the start and the last exactly the
    /// stop.
    ///
    /// A decade or octave grid steps by the same factor from the start; its last step to the stop can
    /// be shorter. A point closer than 1e-9 of the stop to it is left out. When both ends are equal
    /// there is one point, for which a linear grid needs `points` to be 1.
    ///
    /// Refused: no points, a stop below the start, a negative start, a start of 0 in a decade or
    /// octave grid, and more than 2^26 points.
    pub fn frequencies(&self) -> Result<Vec<f64>> {
        self.frequencies_within(LIMITS.values)
    }

    pub(crate) fn frequencies_within(&self, limit: usize) -> Result<Vec<f64>> {
        let (Self::Decade { points_per_decade: points, start_hz: start, stop_hz: stop }
        | Self::Octave { points_per_octave: points, start_hz: start, stop_hz: stop }
        | Self::Linear { points, start_hz: start, stop_hz: stop }) = *self;
        check_range(GRID, "the start frequency", start)?;
        check_range(GRID, "the stop frequency", stop)?;
        let invalid = |reason: &str| Err(Refusal::invalid(GRID, reason));
        if points == 0 {
            return invalid("a grid needs at least one point");
        }
        if start < 0.0 || stop < start {
            return invalid("a grid runs from a start that is not negative to a stop that is not below it");
        }
        let too_many = |count: f64| Err(Refusal::unsupported(GRID, format!("the grid has {} points, and there is room for {limit}", about(count))));
        let base = match self {
            Self::Decade { .. } => 10.0_f64,
            Self::Octave { .. } => 2.0,
            Self::Linear { .. } => {
                if f64::from(points) > limit as f64 {
                    return too_many(f64::from(points));
                }
                if (points == 1) != (start == stop) {
                    return invalid("a linear grid has one point when its ends are equal, and only then");
                }
                let last = points - 1;
                let inner = (0..last).map(|index| start + (stop - start) * (f64::from(index) / f64::from(last)));
                let grid: Vec<_> = inner.chain([stop]).collect();
                if grid.windows(2).any(|pair| pair[0] >= pair[1]) {
                    return invalid("the points of the grid lie closer together than f64 can tell apart");
                }
                return Ok(grid);
            }
        };
        if start == 0.0 {
            return invalid("a decade or octave grid cannot start at 0 Hz");
        }
        if start == stop {
            return Ok(vec![stop]);
        }
        // A point this close to the stop would look like a rounding error of it.
        let last = stop * (1.0 - 1e-9);
        let count = ((last / start).log(base) * f64::from(points)).ceil() + 1.0;
        if count > limit as f64 {
            return too_many(count);
        }
        let mut grid = Vec::new();
        let mut power = 1.0;
        loop {
            for index in 0..points {
                let frequency = start * power * base.powf(f64::from(index) / f64::from(points));
                if !grid.is_empty() && frequency >= last {
                    grid.push(stop);
                    return Ok(grid);
                }
                grid.push(frequency);
            }
            power *= base;
        }
    }
}

#[cfg(test)]
mod tests;
