//! Writing waveforms as comma-separated values.

use std::collections::HashSet;
use std::fmt::Write;

use crate::samples::{check_finite, check_signal};
use crate::{Refusal, Result, Values, WaveformSet};

const WHAT: &str = "waveform::write_csv";
/// The most values in one text. Each takes at most 25 bytes with its separator.
const MOST_VALUES: usize = 1 << 24;

/// Write a result as comma-separated values (RFC 4180, with a line feed at the end of each line).
///
/// The first line holds the names, the sweep first. Each other line is one point. A complex signal gets two
/// columns, `re(name)` and `im(name)`. A name with a comma, a quote or a line break is quoted. An operating
/// point has no sweep, so it is one line of values. Values are in SI base units, which the text does not name.
///
/// Every number is the shortest decimal that reads back as the same `f64`, so nothing is lost. Refused are a
/// value that is not finite, which programs do not agree how to read, a signal without a value for each point,
/// two signals with one name and a result with more than 16,777,216 values.
pub fn write_csv(set: &WaveformSet) -> Result<String> {
    write_within(set, MOST_VALUES)
}

fn write_within(set: &WaveformSet, limit: usize) -> Result<String> {
    if set.signals.is_empty() {
        return Err(Refusal::invalid(WHAT, "the result has no signals"));
    }
    let points = set.sweep.as_ref().map_or(1, |sweep| sweep.values.len());
    let columns = set.signals.iter().map(|signal| if matches!(signal.values, Values::Real(_)) { 1 } else { 2 }).sum::<usize>();
    let columns = columns + usize::from(set.sweep.is_some());
    if columns.checked_mul(points).is_none_or(|values| values > limit) {
        let reason =
            format!("{points} points of {columns} columns are more than {limit} values; save or derive fewer signals, or simulate fewer points");
        return Err(Refusal::unsupported(WHAT, reason));
    }
    let mut names = HashSet::new();
    let mut header = Vec::with_capacity(columns);
    if let Some(sweep) = &set.sweep {
        check_finite(WHAT, "the sweep", &sweep.values)?;
        names.insert(sweep.name.as_str());
        header.push(field(&sweep.name));
    }
    for signal in &set.signals {
        check_signal(WHAT, signal, points)?;
        if !names.insert(&signal.name) {
            return Err(Refusal::invalid(WHAT, format!("two columns would have the name {:?}", signal.name)));
        }
        match signal.values {
            Values::Real(_) => header.push(field(&signal.name)),
            Values::Complex(_) => header.extend(["re", "im"].map(|part| field(&format!("{part}({})", signal.name)))),
        }
    }
    let mut text = header.join(",");
    text.push('\n');
    let mut row = Vec::with_capacity(columns);
    for point in 0..points {
        row.clear();
        row.extend(set.sweep.as_ref().map(|sweep| sweep.values[point]));
        for signal in &set.signals {
            match &signal.values {
                Values::Real(values) => row.push(values[point]),
                Values::Complex(values) => row.extend([values[point].re, values[point].im]),
            }
        }
        for (column, value) in row.iter().enumerate() {
            let separator = if column == 0 { "" } else { "," };
            // Writing to a string does not fail.
            let _ = write!(text, "{separator}{value:?}");
        }
        text.push('\n');
    }
    Ok(text)
}

/// A name as a field. A space at one of its ends is quoted too, because some programs drop it.
fn field(name: &str) -> String {
    let plain = !name.contains([',', '"', '\n', '\r']) && name.trim() == name && !name.is_empty();
    if plain { name.to_owned() } else { format!("\"{}\"", name.replace('"', "\"\"")) }
}

#[cfg(test)]
mod tests {
    use proptest::prelude::*;

    use super::*;
    use crate::{Complex, Quantity, Signal, Sweep};

    fn signal(name: &str, values: Values) -> Signal {
        Signal { name: name.into(), quantity: Quantity::Voltage, attributes: Vec::new(), values }
    }

    fn set(sweep: Option<&[f64]>, signals: Vec<Signal>) -> WaveformSet {
        let sweep = sweep.map(|values| Sweep { name: "time".into(), quantity: Quantity::Time, attributes: Vec::new(), values: values.to_vec() });
        WaveformSet { sweep, signals, ..WaveformSet::default() }
    }

    fn reason(set: &WaveformSet, limit: usize) -> String {
        write_within(set, limit).expect_err("the text must be refused").to_string()
    }

    #[test]
    fn each_point_is_a_line_and_each_part_a_column() -> Result<()> {
        let result = set(
            Some(&[0.0, 1e-9]),
            vec![
                signal("v(a,b)", Values::Real(vec![1.8, -0.0])),
                signal("say \"x\"", Values::Complex(vec![Complex { re: 1.0, im: -2.5 }, Complex { re: 1e300, im: 5e-324 }])),
            ],
        );
        let expected = "time,\"v(a,b)\",\"re(say \"\"x\"\")\",\"im(say \"\"x\"\")\"\n0.0,1.8,1.0,-2.5\n1e-9,-0.0,1e300,5e-324\n";
        assert_eq!(write_csv(&result)?, expected);
        let operating_point = set(None, vec![signal("v(out)", Values::Real(vec![0.5])), signal(" i(v1)", Values::Real(vec![-1e-6]))]);
        assert_eq!(write_csv(&operating_point)?, "v(out),\" i(v1)\"\n0.5,-1e-6\n");
        // A sweep may go back, or stand still. The text keeps the order of the points.
        assert_eq!(
            write_csv(&set(Some(&[1.0, 1.0, 0.0]), vec![signal("v", Values::Real(vec![1.0, 2.0, 3.0]))]))?,
            "time,v\n1.0,1.0\n1.0,2.0\n0.0,3.0\n"
        );
        Ok(())
    }

    #[test]
    fn what_has_no_exact_text_is_refused() {
        let real = |name: &str, values: &[f64]| signal(name, Values::Real(values.to_vec()));
        for (result, expected) in [
            (set(Some(&[0.0]), Vec::new()), "no signals"),
            (set(Some(&[0.0, f64::NAN]), vec![real("v", &[1.0, 2.0])]), "the sweep is NaN at point 1"),
            (set(Some(&[0.0]), vec![real("v", &[f64::INFINITY])]), "signal \"v\" is inf at point 0"),
            (set(Some(&[0.0]), vec![signal("v", Values::Complex(vec![Complex { re: 0.0, im: f64::NAN }]))]), "not finite at point 0"),
            (set(Some(&[0.0, 1.0]), vec![real("v", &[1.0])]), "has 1 samples for 2 sweep points"),
            (set(None, vec![real("v", &[1.0, 2.0])]), "has 2 samples for 1 sweep points"),
            (set(Some(&[0.0]), vec![real("v", &[1.0]), real("v", &[1.0])]), "two columns would have the name \"v\""),
            (set(Some(&[0.0]), vec![real("time", &[1.0])]), "two columns would have the name \"time\""),
        ] {
            assert!(reason(&result, 100).contains(expected), "{expected}: {}", reason(&result, 100));
        }
    }

    #[test]
    fn the_values_are_counted_before_a_line_is_written() {
        let complex = signal("z", Values::Complex(vec![Complex::default(); 3]));
        let result = set(Some(&[0.0, 1.0, 2.0]), vec![complex, signal("v", Values::Real(vec![0.0; 3]))]);
        assert!(write_within(&result, 12).is_ok());
        assert!(reason(&result, 11).contains("3 points of 4 columns are more than 11 values"));
    }

    proptest! {
        /// Read back by a reader of its own, every number is the same bit for bit.
        #[test]
        fn every_number_reads_back_as_itself(rows in prop::collection::vec((any::<u64>(), any::<u64>(), any::<u64>()), 1..20)) {
            let finite = |bits: u64| Some(f64::from_bits(bits)).filter(|value| value.is_finite()).unwrap_or(0.0);
            let column = |pick: fn(&(u64, u64, u64)) -> u64| rows.iter().map(|row| finite(pick(row))).collect::<Vec<_>>();
            let (times, re, im) = (column(|row| row.0), column(|row| row.1), column(|row| row.2));
            let pairs = re.iter().zip(&im).map(|(&re, &im)| Complex { re, im }).collect();
            let text = write_csv(&set(Some(&times), vec![signal("z", Values::Complex(pairs))])).unwrap();
            let mut lines = text.lines();
            prop_assert_eq!(lines.next(), Some("time,re(z),im(z)"));
            for (index, line) in lines.enumerate() {
                let bits: Vec<u64> = line.split(',').map(|number| number.parse::<f64>().unwrap().to_bits()).collect();
                prop_assert_eq!(bits, vec![times[index].to_bits(), re[index].to_bits(), im[index].to_bits()]);
                prop_assert!(line.len() < 25 * 3);
            }
            prop_assert_eq!(text.lines().count(), rows.len() + 1);
        }
    }
}
