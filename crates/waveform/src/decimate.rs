//! Reduction of long signals for display.

use crate::samples::{check_finite, check_sweep, fraction};
use crate::{Refusal, Result};

const WHAT: &str = "waveform::decimate";
/// The first, last, smallest and largest sample of a bucket.
const PER_BUCKET: usize = 4;

/// A sample kept for display.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct DisplayPoint {
    /// Its index in the full signal.
    pub index: usize,
    /// Its sweep value.
    pub at: f64,
    pub value: f64,
}

/// Choose at most `points` samples that show the shape of a signal, in sweep order.
///
/// A signal that already fits is returned whole. Otherwise the sweep is cut into `points / 4`
/// buckets of equal extent, and each bucket that holds samples keeps its first, last, smallest and
/// largest one. A repeated extreme keeps its first occurrence. So the result has the signal's first
/// and last samples and every bucket's extremes, and the kept samples of a bucket span the values it
/// drops. No spike disappears, and a line between two buckets joins samples that are neighbours in
/// the full signal. (Keeping these four samples is the M4 aggregation of Jugel et al., VLDB 2014.)
///
/// The buckets are equal along `sweep` as given. For a logarithmic axis, pass the logarithm of the
/// frequencies. For complex data, pass the magnitude or phase to be drawn. For a zoomed view, pass
/// the visible part of both slices.
///
/// Refused: fewer than 4 points for a signal that has more samples than that, because they cannot
/// hold both ends and both extremes, slices of different lengths, a sweep that is not strictly
/// monotonic, and NaN or infinite numbers, which have no place on an axis. An empty signal gives an
/// empty result.
pub fn decimate(sweep: &[f64], values: &[f64], points: usize) -> Result<Vec<DisplayPoint>> {
    if sweep.len() != values.len() {
        return Err(Refusal::invalid(WHAT, format!("{} sweep points for {} values", sweep.len(), values.len())));
    }
    let (Some(&first), Some(&last)) = (sweep.first(), sweep.last()) else {
        return Ok(Vec::new());
    };
    check_sweep(WHAT, sweep)?;
    check_finite(WHAT, "the signal", values)?;
    let sample = |index: usize| DisplayPoint { index, at: sweep[index], value: values[index] };
    if values.len() <= points {
        return Ok((0..values.len()).map(sample).collect());
    }
    if points < PER_BUCKET {
        return Err(Refusal::invalid(WHAT, format!("{points} points cannot show both ends and both extremes of {} samples", values.len())));
    }
    let buckets = points / PER_BUCKET;
    // Rounded, but never decreasing along the sweep, so a bucket is a run of consecutive samples.
    let bucket = |index: usize| ((fraction(first, last, sweep[index]) * buckets as f64) as usize).min(buckets - 1);

    let mut kept = Vec::with_capacity(buckets.saturating_mul(PER_BUCKET));
    let mut start = 0;
    while start < values.len() {
        let current = bucket(start);
        let (mut min, mut max, mut end) = (start, start, start);
        while end < values.len() && bucket(end) == current {
            if values[end] < values[min] {
                min = end;
            }
            if values[end] > values[max] {
                max = end;
            }
            end += 1;
        }
        let mut indices = [start, min, max, end - 1];
        indices.sort_unstable();
        for index in indices {
            if kept.last().is_none_or(|last: &DisplayPoint| last.index < index) {
                kept.push(sample(index));
            }
        }
        start = end;
    }
    Ok(kept)
}

#[cfg(test)]
mod tests;
