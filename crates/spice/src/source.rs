//! The values of independent sources over time, and the times at which their slope changes.

use std::f64::consts::TAU;

use crate::value::{about, check_positive, check_range};
use crate::wide::{Arithmetic, Wide};
use crate::{Refusal, Result, Source, SourceValue};

/// Two corners closer than this fraction of the stop time are one: their distance is rounding.
const SAME: f64 = 1.0 / (1u64 << 48) as f64;
/// Two corners further apart than that, but closer than this fraction of the stop time, are refused:
/// `f64` times could not place the steps between them to better than about 1e-5 of their length.
const CLOSEST: f64 = 1.0 / (1u64 << 36) as f64;

impl SourceValue {
    /// Check the numbers and the shape.
    pub(crate) fn check(&self, what: &'static str, source: &str) -> Result<()> {
        let range = |field: &str, value| check_range(what, &format!("the {field} of {source:?}"), value);
        let positive = |field: &str, value| check_positive(what, &format!("the {field} of {source:?}"), value);
        let invalid = |reason: &str| Err(Refusal::invalid(what, format!("source {source:?}: {reason}")));
        match self {
            Self::Dc(value) => range("value", *value),
            Self::Pulse { initial, pulsed, delay, rise, width, fall, period } => {
                range("initial value", *initial)?;
                range("pulsed value", *pulsed)?;
                range("delay", *delay)?;
                range("width", *width)?;
                if *delay < 0.0 || *width < 0.0 {
                    return invalid("a pulse needs a delay and a width that are not negative");
                }
                positive("rise time", *rise)?;
                positive("fall time", *fall)?;
                if let Some(period) = period {
                    positive("period", *period)?;
                    if rise + width + fall > period * (1.0 + SAME) {
                        return invalid("the rise, width and fall of a pulse are longer than its period");
                    }
                }
                Ok(())
            }
            Self::PiecewiseLinear(points) => {
                for (index, (time, value)) in points.iter().enumerate() {
                    range(&format!("time of point {index}"), *time)?;
                    range(&format!("value of point {index}"), *value)?;
                }
                if points.first().is_none_or(|(time, _)| *time != 0.0) {
                    return invalid("the first point must be at time 0");
                }
                if let Some(index) = points.windows(2).position(|pair| pair[1].0 <= pair[0].0) {
                    return invalid(&format!("the time of point {} is not after that of the point before it", index + 1));
                }
                Ok(())
            }
            Self::Sine { offset, amplitude, frequency_hz, delay } => {
                range("offset", *offset)?;
                range("amplitude", *amplitude)?;
                positive("frequency", *frequency_hz)?;
                range("delay", *delay)?;
                if *delay < 0.0 { invalid("the delay is negative") } else { Ok(()) }
            }
        }
    }

    /// The value at time 0, which is also the DC value.
    pub(crate) fn at_start(&self) -> f64 {
        match self {
            Self::Dc(value) => *value,
            Self::Pulse { initial, .. } => *initial,
            Self::PiecewiseLinear(points) => points.first().map_or(0.0, |(_, value)| *value),
            Self::Sine { offset, .. } => *offset,
        }
    }

    /// How many corners it has up to `stop`, or a few more.
    fn corner_count(&self, stop: f64) -> f64 {
        match self {
            Self::Dc(_) => 0.0,
            Self::Pulse { delay, period, .. } => 4.0 * pulses(*delay, *period, stop),
            Self::PiecewiseLinear(points) => points.partition_point(|(time, _)| *time <= stop) as f64,
            Self::Sine { .. } => 1.0,
        }
    }

    /// The corners in time order with the value at each, up to the first one after `stop`.
    fn corners(&self, stop: f64) -> Vec<(f64, f64)> {
        match self {
            Self::Dc(_) => Vec::new(),
            Self::Pulse { initial, pulsed, delay, rise, width, fall, period } => {
                let parts = [(0.0, *initial), (*rise, *pulsed), (rise + width, *pulsed), (rise + width + fall, *initial)];
                let mut corners = Vec::new();
                // One pulse more than start before the stop time, for the first corner after it. The count
                // is below the limit on corners.
                for cycle in 0..=pulses(*delay, *period, stop) as u32 {
                    // Each corner directly from the cycle number: a running sum would drift.
                    let start = period.map_or(*delay, |period| delay + f64::from(cycle) * period);
                    if cycle == 0 || period.is_some() {
                        corners.extend(parts.map(|(offset, value)| (start + offset, value)));
                    }
                }
                let end = corners.partition_point(|(time, _)| *time <= stop) + 1;
                corners.truncate(end);
                corners
            }
            Self::PiecewiseLinear(points) => points[..(points.partition_point(|(time, _)| *time <= stop) + 1).min(points.len())].to_vec(),
            Self::Sine { offset, delay, .. } => vec![(*delay, *offset)],
        }
    }
}

/// How many pulses start up to `stop`, and at least 1.
fn pulses(delay: f64, period: Option<f64>, stop: f64) -> f64 {
    period.map_or(1.0, |period| ((stop - delay) / period).floor().max(0.0) + 1.0)
}

/// The sources of one transient run, on a common list of corners.
#[derive(Debug, Clone)]
pub(crate) struct Timeline {
    /// 0, the corners and the stop time, strictly increasing.
    pub corners: Vec<f64>,
    drives: Vec<Drive>,
}

#[derive(Debug, Clone, PartialEq)]
enum Drive {
    /// Straight lines through (time, value) points. The first and last values hold outside them.
    Lines(Vec<(f64, f64)>),
    Sine {
        offset: f64,
        amplitude: f64,
        frequency_hz: f64,
        delay: f64,
    },
}

/// One source between two neighbouring corners.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) enum Piece {
    Line {
        from: f64,
        to: f64,
    },
    /// `cycles` is the part of a cycle gone at the first corner, and `per_piece` how many follow.
    Sine {
        from: f64,
        to: f64,
        amplitude: f64,
        cycles: f64,
        per_piece: f64,
    },
}

impl Piece {
    /// The value at a fraction of the way between the corners. It is the first value plus the change
    /// from there in double-double: a step right after a corner is so short that the rounding of the
    /// value to `f64` would drive a visible current into a capacitor.
    pub(crate) fn at(&self, fraction: f64) -> Wide<f64> {
        match *self {
            Self::Line { to, .. } | Self::Sine { to, .. } if fraction >= 1.0 => Wide::new(to),
            Self::Line { from, to } => Wide::new(from).plus(fraction.times_wide(Wide::sum(to, -from))),
            Self::Sine { from, amplitude, cycles, per_piece, .. } => {
                // sin(a + 2 b) - sin(a) = 2 cos(a + b) sin(b)
                let half = 0.5 * per_piece * fraction;
                let half = TAU * (half - half.floor());
                Wide::sum(from, 2.0 * amplitude * (TAU * cycles + half).cos() * half.sin())
            }
        }
    }
}

impl Timeline {
    /// Merge the corners of all sources, counting them before any is listed.
    pub(crate) fn new(what: &'static str, sources: &[Source], stop: f64, limit: usize) -> Result<Self> {
        // A corner just after the stop time by rounding belongs to the stop time.
        let last = stop * (1.0 + SAME);
        let count: f64 = sources.iter().map(|source| source.value.corner_count(last)).sum();
        if count > limit as f64 {
            let reason = format!("the sources have {} corners up to {stop:?} s, more than the limit of {limit}", about(count));
            return Err(Refusal::unsupported(what, reason));
        }
        let clamp = |time: f64| if time <= last { time.min(stop) } else { time };
        let lists: Vec<_> = sources.iter().map(|source| source.value.corners(last)).collect();
        let mut times: Vec<_> = lists.iter().flatten().map(|(time, _)| clamp(*time)).filter(|time| *time <= stop).chain([0.0, stop]).collect();
        times.sort_by(f64::total_cmp);

        // The first time of each cluster, and the corner that stands for it.
        let mut firsts = vec![0.0];
        let mut corners = vec![0.0];
        for time in times {
            let index = firsts.len() - 1;
            if time <= firsts[index] + SAME * stop {
                if time == stop {
                    corners[index] = stop;
                }
            } else {
                firsts.push(time);
                corners.push(time);
            }
        }
        if let Some(pair) = corners.windows(2).find(|pair| pair[1] - pair[0] < CLOSEST * stop) {
            let reason = format!("the source corners at {:?} s and {:?} s are closer than 2^-36 of the stop time {stop:?} s", pair[0], pair[1]);
            return Err(Refusal::unsupported(what, reason));
        }

        let merged = |time: f64| if time > stop { time } else { corners[firsts.partition_point(|first| *first <= time) - 1] };
        let mut drives = Vec::with_capacity(sources.len());
        for (source, list) in sources.iter().zip(lists) {
            if let SourceValue::Sine { offset, amplitude, frequency_hz, delay } = source.value {
                drives.push(Drive::Sine { offset, amplitude, frequency_hz, delay: merged(clamp(delay)) });
                continue;
            }
            let mut points = vec![(0.0, source.value.at_start())];
            for (time, value) in list {
                let time = merged(clamp(time));
                match points.last() {
                    Some(&(before, same)) if time <= before => {
                        if value != same {
                            let reason =
                                format!("source {:?} jumps at {time:?} s: a ramp is shorter than 2^-36 of the stop time {stop:?} s", source.name);
                            return Err(Refusal::unsupported(what, reason));
                        }
                    }
                    _ => points.push((time, value)),
                }
            }
            drives.push(Drive::Lines(points));
        }
        Ok(Self { corners, drives })
    }

    /// Each source between `corners[index]` and the corner after it.
    pub(crate) fn pieces(&self, index: usize) -> Vec<Piece> {
        let (from, to) = (self.corners[index], self.corners[index + 1]);
        self.drives.iter().map(|drive| drive.piece(from, to)).collect()
    }
}

impl Drive {
    fn piece(&self, from: f64, to: f64) -> Piece {
        match self {
            Self::Lines(points) => {
                let next = points.partition_point(|(time, _)| *time <= from);
                let start = points[next.max(1) - 1];
                let Some(&end) = points.get(next) else { return Piece::Line { from: start.1, to: start.1 } };
                let value = |time: f64| match time {
                    time if time >= end.0 => end.1,
                    time => start.1 + (end.1 - start.1) * ((time - start.0) / (end.0 - start.0)),
                };
                Piece::Line { from: value(from), to: value(to) }
            }
            Self::Sine { offset, delay, .. } if to <= *delay => Piece::Line { from: *offset, to: *offset },
            Self::Sine { offset, amplitude, frequency_hz, delay } => {
                // The delay is a corner, so it is not inside the piece. Two pieces give the same value at
                // the corner between them.
                let part = |time: f64| {
                    let cycles = frequency_hz * (time - delay);
                    cycles - cycles.floor()
                };
                let value = |time: f64| offset + amplitude * (TAU * part(time)).sin();
                Piece::Sine { from: value(from), to: value(to), amplitude: *amplitude, cycles: part(from), per_piece: frequency_hz * (to - from) }
            }
        }
    }
}

#[cfg(test)]
mod tests;
