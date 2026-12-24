//! Functions of all samples of a signal: each value depends on its neighbours or on what came before.

use crate::Complex;
use crate::samples::{fraction, interpolate};

pub(super) trait Sample: Copy + Default {
    /// Combine each part of a number with the same part of another one.
    fn with(self, other: Self, combine: impl Fn(f64, f64) -> f64) -> Self;
}

impl Sample for f64 {
    fn with(self, other: Self, combine: impl Fn(f64, f64) -> f64) -> Self {
        combine(self, other)
    }
}

impl Sample for Complex {
    fn with(self, other: Self, combine: impl Fn(f64, f64) -> f64) -> Self {
        Self { re: combine(self.re, other.re), im: combine(self.im, other.im) }
    }
}

/// Replace values by their derivative over the sweep, which has as many points and at least two.
///
/// Between two samples it is the slope of the straight line. A sample between two lines gets the slope of the parabola
/// through it and its neighbours, which is a mean of the two slopes. Each end has the slope of its one line.
pub(super) fn differentiate<S: Sample>(sweep: &[f64], values: &mut [S]) {
    let mut before: Option<S> = None;
    for index in 0..values.len() {
        let after = match (sweep.get(index..index + 2), values.get(index..index + 2)) {
            (Some(&[from, to]), Some(&[start, end])) => Some(start.with(end, |start, end| slope(from, to, start, end))),
            _ => None,
        };
        values[index] = match (before, after) {
            (Some(before), Some(after)) => {
                let position = fraction(sweep[index - 1], sweep[index + 1], sweep[index]);
                before.with(after, |before, after| interpolate(before, after, position))
            }
            (Some(only), None) | (None, Some(only)) => only,
            (None, None) => S::default().with(S::default(), |_, _| f64::NAN),
        };
        before = after;
    }
}

fn slope(from: f64, to: f64, start: f64, end: f64) -> f64 {
    let span = to - from;
    if span.is_finite() { (end - start) / span } else { f64::NAN }
}

/// Replace values by their integral from the first point of the sweep: the area under the straight lines between them.
pub(super) fn integrate<S: Sample>(sweep: &[f64], values: &mut [S]) {
    let mut sum = S::default();
    let mut previous: Option<(f64, S)> = None;
    for (&at, value) in sweep.iter().zip(values) {
        let sample = *value;
        if let Some((from, start)) = previous {
            let area = start.with(sample, |start, end| (at - from) * (start / 2.0 + end / 2.0));
            sum = sum.with(area, |sum, area| sum + area);
        }
        *value = sum;
        previous = Some((at, sample));
    }
}

/// Add whole turns to phases in degrees, so that none is more than half a turn from the one before.
pub(super) fn unwrap(phases: &mut [f64]) {
    let mut turns = 0.0;
    let mut previous: Option<f64> = None;
    for phase in phases {
        // Both are from -180 to 180, so one turn is always enough.
        let step = *phase - previous.unwrap_or(*phase);
        if step > 180.0 {
            turns -= 1.0;
        } else if step < -180.0 {
            turns += 1.0;
        }
        previous = Some(*phase);
        *phase += 360.0 * turns;
    }
}
