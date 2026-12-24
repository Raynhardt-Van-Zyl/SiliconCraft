//! Checks and interpolation shared by every operation on sampled signals.

use crate::{Quantity, Refusal, Result, Signal, Values, WaveformSet};

/// Which way a strictly monotonic sweep runs. A single point counts as ascending.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Direction {
    Ascending,
    Descending,
}

/// Refuse a sweep that is empty, not finite, or not strictly monotonic: it does not give each
/// sweep value one sample. The first two points set the direction.
pub(crate) fn check_sweep(what: &'static str, sweep: &[f64]) -> Result<Direction> {
    if sweep.is_empty() {
        return Err(Refusal::invalid(what, "the sweep has no points"));
    }
    check_finite(what, "the sweep", sweep)?;
    let direction = if matches!(sweep, [first, second, ..] if first > second) { Direction::Descending } else { Direction::Ascending };
    let breaks = |pair: &[f64]| match direction {
        Direction::Ascending => pair[0] >= pair[1],
        Direction::Descending => pair[0] <= pair[1],
    };
    if let Some(index) = sweep.windows(2).position(breaks) {
        let place = format!("{} follows {} at point {}", sweep[index + 1], sweep[index], index + 1);
        return Err(Refusal::invalid(what, format!("the sweep is not strictly monotonic: {place}, so a sweep value has no single sample")));
    }
    Ok(direction)
}

pub(crate) fn check_finite(what: &'static str, name: &str, values: &[f64]) -> Result<()> {
    match values.iter().position(|value| !value.is_finite()) {
        Some(index) => Err(Refusal::invalid(what, format!("{name} is {} at point {index}", values[index]))),
        None => Ok(()),
    }
}

/// The one signal called `name`, which must have `points` finite samples.
pub(crate) fn find_signal<'a>(what: &'static str, set: &'a WaveformSet, name: &str, points: usize) -> Result<&'a Signal> {
    let mut matches = set.signals.iter().filter(|signal| signal.name == name);
    let signal = matches.next().ok_or_else(|| Refusal::invalid(what, format!("there is no signal {name:?}")))?;
    if matches.next().is_some() {
        return Err(Refusal::invalid(what, format!("more than one signal is called {name:?}")));
    }
    check_signal(what, signal, points)?;
    Ok(signal)
}

pub(crate) fn check_signal(what: &'static str, signal: &Signal, points: usize) -> Result<()> {
    if signal.values.len() != points {
        let reason = format!("signal {:?} has {} samples for {points} sweep points", signal.name, signal.values.len());
        return Err(Refusal::invalid(what, reason));
    }
    let name = format!("signal {:?}", signal.name);
    match &signal.values {
        Values::Real(values) => check_finite(what, &name, values),
        Values::Complex(values) => match values.iter().position(|value| !value.re.is_finite() || !value.im.is_finite()) {
            Some(index) => Err(Refusal::invalid(what, format!("{name} is not finite at point {index}"))),
            None => Ok(()),
        },
    }
}

pub(crate) fn describe(quantity: &Quantity) -> &str {
    match quantity {
        Quantity::Time => "time",
        Quantity::Frequency => "frequency",
        Quantity::Voltage => "voltage",
        Quantity::Current => "current",
        Quantity::Ratio => "ratio",
        Quantity::Decibels => "level",
        Quantity::Phase | Quantity::WrappedPhase => "phase",
        Quantity::Product(_) => "calculated quantity",
        Quantity::Untracked => "a unit without a name",
        Quantity::Other(name) => name,
    }
}

/// How far `at` lies from `from` to `to`, in `0..=1`. The three are finite, `from != to`, and `at`
/// lies between them.
pub(crate) fn fraction(from: f64, to: f64, at: f64) -> f64 {
    let span = to - from;
    // Halving is exact for the huge values whose difference overflows.
    if span.is_finite() { (at - from) / span } else { (at / 2.0 - from / 2.0) / (to / 2.0 - from / 2.0) }
}

/// The point `fraction` of the way from `from` to `to`. Exact at both ends, never outside them,
/// and never decreasing in the direction of `to` as `fraction` grows.
pub(crate) fn interpolate(from: f64, to: f64, fraction: f64) -> f64 {
    if fraction >= 1.0 {
        return to;
    }
    let span = to - from;
    let value = if span.is_finite() { from + span * fraction } else { from * (1.0 - fraction) + to * fraction };
    value.max(from.min(to)).min(from.max(to))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn interpolation_survives_the_whole_finite_range() {
        assert_eq!(fraction(-f64::MAX, f64::MAX, 0.0), 0.5);
        assert_eq!(interpolate(-f64::MAX, f64::MAX, 0.5), 0.0);
        assert_eq!(interpolate(-f64::MAX, f64::MAX, 1.0), f64::MAX);
        assert_eq!(interpolate(0.1, 0.1, 0.3), 0.1);
        assert_eq!(interpolate(-2.0, 0.3, 1.0), 0.3, "-2.0 + (0.3 - -2.0) rounds to less");
        let tiny = f64::from_bits(1);
        assert_eq!(fraction(0.0, tiny, tiny), 1.0);
        assert_eq!(interpolate(1.0, 1.0 + f64::EPSILON, 0.4), 1.0);
    }

    /// The measurements rely on this: a crossing never lies outside its step of the sweep.
    #[test]
    fn interpolation_stays_between_its_ends() {
        let almost_one = 1.0 - f64::EPSILON / 2.0;
        for (from, to) in (-50..50).flat_map(|from| (-50..50).map(move |to| (f64::from(from) / 10.0, f64::from(to) / 10.0))) {
            for fraction in [0.0, 0.3, almost_one, 1.0] {
                let value = interpolate(from, to, fraction);
                assert!((from.min(to)..=from.max(to)).contains(&value), "{value} is not between {from} and {to}");
            }
        }
    }

    #[test]
    fn sweeps_must_be_finite_and_strictly_monotonic() {
        assert_eq!(check_sweep("test", &[3.0]), Ok(Direction::Ascending));
        assert_eq!(check_sweep("test", &[-1.0, 0.0, 2.0]), Ok(Direction::Ascending));
        assert_eq!(check_sweep("test", &[2.0, 0.0, -1.0]), Ok(Direction::Descending));
        for sweep in [&[][..], &[0.0, 0.0], &[0.0, 1.0, 1.0], &[0.0, 1.0, 0.5], &[f64::NAN], &[0.0, f64::INFINITY]] {
            assert!(matches!(check_sweep("test", sweep), Err(Refusal::Invalid { .. })), "{sweep:?}");
        }
        for (sweep, place) in [
            (&[0.0, 1.0, 1.0, 2.0][..], "1 follows 1 at point 2"),
            (&[0.0, 1.0, 2.0, 0.0, 1.0, 2.0], "0 follows 2 at point 3"),
            (&[2.0, 1.0, 1.5], "1.5 follows 1 at point 2"),
            (&[2.0, 1.0, 1.0], "1 follows 1 at point 2"),
            (&[3.0, 3.0], "3 follows 3 at point 1"),
        ] {
            let reason = check_sweep("test", sweep).expect_err("the sweep must be refused").to_string();
            assert!(reason.contains(&format!("the sweep is not strictly monotonic: {place}")), "{sweep:?}: {reason}");
        }
    }
}
