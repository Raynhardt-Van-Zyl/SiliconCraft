//! The operating point, and the state in which a transient starts.

use siliconcraft_waveform::{Values, WaveformSet};

use crate::circuit::{Element, Kind, Mna, Stop, Storage};
use crate::sparse::Scalar;
use crate::structure::{MAX_PROBLEMS, Problem, Role, problems};
use crate::wide::Wide;
use crate::{LIMITS, Limits, Refusal, Result};

const WHAT: &str = "spice::operating_point";

/// The DC operating point: capacitors are open, inductors are shorts and every source has its value
/// at time 0. The result has no sweep and one sample for each signal.
///
/// Refused: a circuit without a source, whose result would be 0 everywhere; no net `0`; nets without
/// a DC path to ground; loops of voltage sources and inductors; and equations whose answer rounding
/// decides. No conductance is ever added to make a circuit solvable.
pub fn operating_point(mna: &Mna) -> Result<WaveformSet> {
    check(mna)?;
    solve(mna, &LIMITS)
}

/// Everything that can be refused before solving.
pub(crate) fn check(mna: &Mna) -> Result<()> {
    if mna.sources.is_empty() {
        return Err(Refusal::invalid(WHAT, "the circuit has no source, so every result would be 0"));
    }
    refuse_first(WHAT, "", structure(mna, &unheld(mna)))
}

pub(crate) fn solve(mna: &Mna, limits: &Limits) -> Result<WaveformSet> {
    let x = start(mna, &unheld(mna), limits).map_err(|stop| stop.refusal(WHAT, ""))?;
    // Adding 0 turns -0 into 0.
    let columns = x.into_iter().map(|x| Values::Real(vec![x.hi + 0.0])).collect();
    Ok(mna.waveforms("Operating Point", columns))
}

/// The state with the sources at time 0. A held capacitor is at its voltage and a held inductor at
/// its current; there is one entry for each element.
pub(crate) fn start(mna: &Mna, held: &[Option<f64>], limits: &Limits) -> std::result::Result<Vec<Wide<f64>>, Stop> {
    let mut x = solve_still(mna, held, mna.driven().map(|(_, source)| source.value.at_start()), None, limits)?;
    x.truncate(mna.unknowns().len());
    Ok(x)
}

/// Solve with every storage element at rest or held.
pub(crate) fn solve_still<T: Scalar>(
    mna: &Mna,
    held: &[Option<f64>],
    values: impl Iterator<Item = T>,
    frequency_hz: Option<f64>,
    limits: &Limits,
) -> std::result::Result<Vec<Wide<T>>, Stop> {
    let (system, _) = mna.system(Storage::Still(held), values.map(Wide::new));
    mna.solve(&system, held, frequency_hz, limits)
}

pub(crate) fn unheld(mna: &Mna) -> Vec<Option<f64>> {
    vec![None; mna.elements.len()]
}

/// The structural problems of an operating point with some storage elements held.
pub(crate) fn structure(mna: &Mna, held: &[Option<f64>]) -> Vec<Problem> {
    problems(mna, |index, element: &Element| match (element.kind, held[index]) {
        (Kind::Resistor(_), _) => Role::Joint,
        (Kind::Voltage, _) | (Kind::Inductor(_), None) | (Kind::Capacitor(_), Some(_)) => Role::Short,
        (Kind::Current, _) | (Kind::Inductor(_), Some(_)) | (Kind::Capacitor(_), None) => Role::Open,
    })
}

/// Refuse with the first problem, after the text of `place`, and the number of the others.
pub(crate) fn refuse_first(what: &'static str, place: &str, problems: Vec<Problem>) -> Result<()> {
    let Some(first) = problems.first() else { return Ok(()) };
    let others = match problems.len() - 1 {
        0 => String::new(),
        others if problems.len() == MAX_PROBLEMS => format!("; diagnose_convergence lists {others} of the others"),
        others => format!("; diagnose_convergence lists {others} more"),
    };
    Err(Refusal::invalid(what, format!("{place}{first}{others}")))
}

#[cfg(test)]
mod tests;
