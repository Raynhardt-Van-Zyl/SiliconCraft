use super::*;
use crate::testing::{ramp, refused, source};

const NS: f64 = 1e-9;

fn pulse(delay: f64, rise: f64, width: f64, fall: f64, period: Option<f64>) -> SourceValue {
    SourceValue::Pulse { initial: 0.5, pulsed: 2.0, delay, rise, width, fall, period }
}

fn timeline(values: &[SourceValue], stop: f64) -> Result<Timeline> {
    let sources: Vec<_> = values.iter().enumerate().map(|(index, value)| source(&format!("V{index}"), "a", "0", value.clone())).collect();
    Timeline::new("test", &sources, stop, 1 << 20)
}

/// The value of one source at a time, looked up as a transient does.
fn at(timeline: &Timeline, source: usize, time: f64) -> f64 {
    let index = timeline.corners.windows(2).position(|pair| (pair[0]..=pair[1]).contains(&time)).expect("the time is in the run");
    let (from, to) = (timeline.corners[index], timeline.corners[index + 1]);
    timeline.pieces(index)[source].at((time - from) / (to - from)).hi
}

#[test]
fn a_pulse_has_its_corners_at_the_computed_times() -> Result<()> {
    let run = timeline(&[pulse(10.0 * NS, NS, 4.0 * NS, NS, Some(20.0 * NS))], 40.0 * NS)?;
    let expected = [0.0, 10.0, 11.0, 15.0, 16.0, 30.0, 31.0, 35.0, 36.0, 40.0];
    assert_eq!(run.corners.len(), expected.len());
    for (corner, expected) in run.corners.iter().zip(expected) {
        assert!((corner / NS - expected).abs() < 1e-12, "{corner} {expected}");
    }
    for (time, value) in
        [(0.0, 0.5), (9.9, 0.5), (10.5, 1.25), (11.0, 2.0), (13.0, 2.0), (15.5, 1.25), (16.0, 0.5), (29.0, 0.5), (31.0, 2.0), (40.0, 0.5)]
    {
        assert!((at(&run, 0, time * NS) - value).abs() < 1e-12, "at {time} ns");
    }
    Ok(())
}

#[test]
fn a_pulse_without_a_period_comes_once() -> Result<()> {
    let run = timeline(&[pulse(0.0, NS, 0.0, NS, None)], 100.0 * NS)?;
    assert_eq!(run.corners, [0.0, NS, 2.0 * NS, 100.0 * NS], "a width of 0 is one corner");
    assert_eq!([0.0, 1.0, 2.0, 50.0].map(|time| at(&run, 0, time * NS)), [0.5, 2.0, 0.5, 0.5]);
    Ok(())
}

/// 1e-9 + 8e-9 + 1e-9 is more than 1e-8 in `f64`.
#[test]
fn parts_may_sum_to_the_period_only_in_rounded_numbers() -> Result<()> {
    let value = pulse(0.0, NS, 8.0 * NS, NS, Some(10.0 * NS));
    const { assert!(NS + 8.0 * NS + NS > 10.0 * NS) };
    assert_eq!(value.check("test", "V1"), Ok(()));
    let run = timeline(&[value], 100.0 * NS)?;
    assert_eq!(run.corners.len(), 31, "{:?}", run.corners);
    assert_eq!(at(&run, 0, run.corners[3]), 0.5);
    refused(pulse(0.0, NS, 8.1 * NS, NS, Some(10.0 * NS)).check("test", "V1"), "Invalid", &["V1", "period"]);
    Ok(())
}

#[test]
fn corners_that_differ_by_rounding_are_one() -> Result<()> {
    let (a, b) = (1e-9 + 2e-9, 3e-9);
    assert_ne!(a, b);
    let line = |time| SourceValue::PiecewiseLinear(vec![(0.0, 0.0), (time, 1.0)]);
    let run = timeline(&[line(a), line(b)], 10.0 * NS)?;
    assert_eq!(run.corners, [0.0, b.min(a), 10.0 * NS]);
    assert_eq!([at(&run, 0, a.min(b)), at(&run, 1, a.min(b))], [1.0, 1.0]);
    // A corner that rounds to just after the stop time is the stop time.
    let run = timeline(&[line(a)], b)?;
    assert!(a > b);
    assert_eq!(run.corners, [0.0, b]);
    assert_eq!(at(&run, 0, b), 1.0);
    Ok(())
}

/// The ramp starts at a corner that is moved onto another one. It must still start at its first value
/// and end at its last.
#[test]
fn a_short_ramp_on_a_merged_corner_has_no_jump() -> Result<()> {
    let stop = 1.0;
    let start = 0.5 * (1.0 + 2.0 * f64::EPSILON);
    let end = 0.5 + 2.0 * CLOSEST;
    let short = SourceValue::PiecewiseLinear(vec![(0.0, 3.0), (start, 3.0), (end, -7.0)]);
    let other = SourceValue::PiecewiseLinear(vec![(0.0, 0.0), (0.5, 1.0)]);
    let run = timeline(&[short, other], stop)?;
    assert_eq!(run.corners, [0.0, 0.5, end, 1.0]);
    let pieces: Vec<_> = (0..3).map(|index| run.pieces(index)[0]).collect();
    assert_eq!(pieces, [Piece::Line { from: 3.0, to: 3.0 }, Piece::Line { from: 3.0, to: -7.0 }, Piece::Line { from: -7.0, to: -7.0 }]);
    Ok(())
}

#[test]
fn ramps_and_gaps_that_time_cannot_resolve_are_refused() {
    let line = |points: &[(f64, f64)]| SourceValue::PiecewiseLinear(points.to_vec());
    refused(timeline(&[line(&[(0.0, 0.0), (1e-12, 1.0)])], 1.0), "Unsupported", &["closer than 2^-36"]);
    refused(timeline(&[line(&[(0.0, 0.0), (1e-15, 1.0)])], 1.0), "Unsupported", &["\"V0\" jumps"]);
    refused(timeline(&[line(&[(0.0, 0.0), (0.5, 1.0)]), line(&[(0.0, 0.0), (0.5 + 1e-12, 1.0)])], 1.0), "Unsupported", &["closer than 2^-36"]);
    // Equal values may stand as close as they like, and what comes after the stop time does not matter.
    assert!(timeline(&[line(&[(0.0, 1.0), (1e-20, 1.0), (0.5, 2.0)])], 1.0).is_ok());
    assert!(timeline(&[line(&[(0.0, 1.0), (2.0, 1.0), (2.0 + 1e-15, 2.0)])], 1.0).is_ok());
}

/// A ramp that the stop time cuts keeps its slope.
#[test]
fn the_stop_time_may_cut_a_ramp() -> Result<()> {
    let run = timeline(&[SourceValue::PiecewiseLinear(vec![(0.0, 0.0), (4.0, 8.0)])], 1.0)?;
    assert_eq!(run.pieces(0), [Piece::Line { from: 0.0, to: 2.0 }]);
    let run = timeline(&[pulse(5.0, 1.0, 1.0, 1.0, None)], 1.0)?;
    assert_eq!(run.pieces(0), [Piece::Line { from: 0.5, to: 0.5 }]);
    Ok(())
}

#[test]
fn a_sine_starts_after_its_delay() -> Result<()> {
    let run = timeline(&[SourceValue::Sine { offset: 1.0, amplitude: 2.0, frequency_hz: 0.25, delay: 1.0 }], 5.0)?;
    assert_eq!(run.corners, [0.0, 1.0, 5.0]);
    for (time, value) in [(0.0, 1.0), (0.7, 1.0), (1.0, 1.0), (2.0, 3.0), (3.0, 1.0), (4.0, -1.0), (5.0, 1.0)] {
        assert!((at(&run, 0, time) - value).abs() < 1e-14, "at {time}");
    }
    // A delay that is moved onto the stop time leaves the offset.
    let late = SourceValue::Sine { offset: 1.0, amplitude: 2.0, frequency_hz: 1.0, delay: 5.0 * (1.0 - f64::EPSILON) };
    assert_eq!(timeline(&[late], 5.0)?.pieces(0), [Piece::Line { from: 1.0, to: 1.0 }]);
    Ok(())
}

/// About a thousand periods add up to less than one step of `f64` at 1e30 s.
#[test]
fn pulses_far_below_the_resolution_of_time_are_refused() {
    let late = |period| pulse(1e30, 1.0, 1.0, 1.0, Some(period));
    refused(timeline(&[late(3.5e12)], 1e30), "Unsupported", &["\"V0\" jumps"]);
    refused(timeline(&[late(3e9)], 1e30), "Unsupported", &["corners", "limit of 1048576"]);
}

#[test]
fn corners_are_counted_before_they_are_listed() {
    // Just above the limit, so that listing them would cost 20 MB and not more.
    refused(timeline(&[pulse(0.0, 0.1 * NS, 0.3 * NS, 0.1 * NS, Some(NS))], 3e-4), "Unsupported", &["1.200e6 corners"]);
    // The smallest limit that is enough, and one less. The count includes one period in excess.
    let sources = [source("V1", "a", "0", pulse(0.0, 1.0, 1.0, 1.0, Some(4.0))), ramp("V2", "a", "0", 1.0, 1.0)];
    assert!(Timeline::new("test", &sources, 7.0, 10).is_ok());
    refused(Timeline::new("test", &sources, 7.0, 9), "Unsupported", &["about 10 corners", "limit of 9"]);
}

#[test]
fn shapes_are_checked() {
    let check = |value: SourceValue| value.check("test", "V1");
    refused(check(pulse(-1.0, 1.0, 1.0, 1.0, None)), "Invalid", &["\"V1\"", "delay"]);
    refused(check(pulse(0.0, 1.0, -1.0, 1.0, None)), "Invalid", &["width"]);
    refused(check(pulse(0.0, 0.0, 1.0, 1.0, None)), "Invalid", &["rise time", "above 0"]);
    refused(check(pulse(0.0, 1.0, 1.0, 0.0, None)), "Invalid", &["fall time", "above 0"]);
    refused(check(pulse(0.0, 1.0, 1.0, 1.0, Some(0.0))), "Invalid", &["period", "above 0"]);
    refused(check(SourceValue::PiecewiseLinear(vec![])), "Invalid", &["first point"]);
    refused(check(SourceValue::PiecewiseLinear(vec![(1.0, 0.0)])), "Invalid", &["first point"]);
    refused(check(SourceValue::PiecewiseLinear(vec![(0.0, 0.0), (1.0, 0.0), (1.0, 1.0)])), "Invalid", &["point 2"]);
    refused(check(SourceValue::Sine { offset: 0.0, amplitude: 1.0, frequency_hz: 0.0, delay: 0.0 }), "Invalid", &["frequency"]);
    refused(check(SourceValue::Sine { offset: 0.0, amplitude: 1.0, frequency_hz: 1.0, delay: -1.0 }), "Invalid", &["delay"]);
}

/// Every number of every shape is checked for its range.
#[test]
fn numbers_out_of_range_are_refused_by_field() {
    for bad in [1e-31, 1e31, f64::NAN, f64::INFINITY] {
        let pulse = |field: usize| {
            let number = |index: usize, good: f64| if index == field { bad } else { good };
            let [initial, pulsed, delay] = [number(0, 0.0), number(1, 1.0), number(2, 0.0)];
            let [rise, width, fall] = [number(3, 1.0), number(4, 1.0), number(5, 1.0)];
            SourceValue::Pulse { initial, pulsed, delay, rise, width, fall, period: Some(number(6, 9.0)) }
        };
        for (field, name) in ["initial value", "pulsed value", "delay", "rise time", "width", "fall time", "period"].iter().enumerate() {
            refused(pulse(field).check("test", "V1"), "Invalid", &[name, "\"V1\""]);
        }
        refused(SourceValue::Dc(bad).check("test", "V1"), "Invalid", &["value"]);
        refused(SourceValue::PiecewiseLinear(vec![(0.0, 0.0), (bad, 1.0)]).check("test", "V1"), "Invalid", &["time of point 1"]);
        refused(SourceValue::PiecewiseLinear(vec![(0.0, bad)]).check("test", "V1"), "Invalid", &["value of point 0"]);
        for (field, name) in ["offset", "amplitude", "frequency", "delay"].iter().enumerate() {
            let number = |index: usize| if index == field { bad } else { 1.0 };
            let sine = SourceValue::Sine { offset: number(0), amplitude: number(1), frequency_hz: number(2), delay: number(3) };
            refused(sine.check("test", "V1"), "Invalid", &[name]);
        }
    }
}
