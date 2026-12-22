//! Circuits for the tests, and an independent model of them: dense equations stamped from the text of
//! the circuit, elimination with full pivoting, and Kirchhoff's laws on the values of a result.

use siliconcraft_netlist::{Dialect, Netlist, parse};
use siliconcraft_waveform::{Complex, Values, WaveformSet};

use crate::wide::Arithmetic;
use crate::{AcStimulus, Mna, Refusal, Source, SourceKind, SourceValue, build_mna};

/// A flat circuit. Its text has one element per line, as in `R1 a b 1e3`, with plain numbers.
#[derive(Debug, Clone)]
pub(crate) struct Bench {
    pub text: String,
    pub sources: Vec<Source>,
}

pub(crate) fn netlist(text: &str) -> Netlist {
    parse(&format!("a test\n{text}\n"), Dialect::Spice3).expect("the test netlist must parse")
}

pub(crate) fn bench(text: &str, sources: &[Source]) -> Bench {
    Bench { text: text.into(), sources: sources.to_vec() }
}

/// A source with a DC value. The name decides its kind.
pub(crate) fn dc(name: &str, plus: &str, minus: &str, value: f64) -> Source {
    source(name, plus, minus, SourceValue::Dc(value))
}

pub(crate) fn source(name: &str, plus: &str, minus: &str, value: SourceValue) -> Source {
    let kind = if name.starts_with(['V', 'v']) { SourceKind::Voltage } else { SourceKind::Current };
    Source { name: name.into(), kind, plus: plus.into(), minus: minus.into(), value, ac: None }
}

/// A source for AC analyses.
pub(crate) fn wave(name: &str, plus: &str, minus: &str, magnitude: f64, phase_degrees: f64) -> Source {
    Source { ac: Some(AcStimulus { magnitude, phase_degrees }), ..dc(name, plus, minus, 0.0) }
}

/// From 0 at time 0 to `value` at `time`, then constant.
pub(crate) fn ramp(name: &str, plus: &str, minus: &str, time: f64, value: f64) -> Source {
    source(name, plus, minus, SourceValue::PiecewiseLinear(vec![(0.0, 0.0), (time, value)]))
}

/// The samples of a real signal.
pub(crate) fn real<'a>(set: &'a WaveformSet, name: &str) -> &'a [f64] {
    match &set.signals.iter().find(|signal| signal.name == name).unwrap_or_else(|| panic!("no signal {name}")).values {
        Values::Real(values) => values,
        Values::Complex(_) => panic!("{name} is complex"),
    }
}

pub(crate) fn complex<'a>(set: &'a WaveformSet, name: &str) -> &'a [Complex] {
    match &set.signals.iter().find(|signal| signal.name == name).unwrap_or_else(|| panic!("no signal {name}")).values {
        Values::Complex(values) => values,
        Values::Real(_) => panic!("{name} is real"),
    }
}

pub(crate) fn sweep(set: &WaveformSet) -> &[f64] {
    &set.sweep.as_ref().expect("the result must have a sweep").values
}

#[track_caller]
pub(crate) fn close(actual: f64, expected: f64, tolerance: f64) {
    assert!((actual - expected).abs() <= tolerance, "{actual:?} is not within {tolerance:e} of {expected:?}");
}

/// The text of a refusal, which must be `Unsupported` or `Invalid` as `variant` says.
#[track_caller]
pub(crate) fn refused<T: std::fmt::Debug>(result: crate::Result<T>, variant: &str, parts: &[&str]) {
    let refusal = result.expect_err("this must be refused");
    let found = match &refusal {
        Refusal::Unsupported { .. } => "Unsupported",
        Refusal::Invalid { .. } => "Invalid",
        Refusal::NotImplemented { .. } => "NotImplemented",
        _ => "other",
    };
    let text = refusal.to_string();
    assert_eq!(found, variant, "{text}");
    for part in parts {
        assert!(text.contains(part), "{part:?} is missing in: {text}");
    }
}

/// One element as the text gives it.
pub(crate) struct Part {
    pub name: String,
    pub letter: char,
    pub ends: [String; 2],
    pub value: f64,
}

impl Bench {
    pub(crate) fn mna(&self) -> Mna {
        build_mna(&netlist(&self.text), None, &self.sources).expect("the circuit must be accepted")
    }

    /// The elements, read here and not by the netlist crate.
    pub(crate) fn parts(&self) -> Vec<Part> {
        self.text
            .lines()
            .map(|line| {
                let words: Vec<_> = line.split_whitespace().collect();
                let [name, plus, minus, value] = words[..] else { panic!("{line:?} is not an element of a test circuit") };
                let value = value.parse().expect("test circuits have plain numbers");
                Part { name: name.into(), letter: name.chars().next().unwrap_or(' '), ends: [plus.into(), minus.into()], value }
            })
            .collect()
    }

    /// The equations of the circuit at an angular frequency, 0 for DC. `values` holds one amplitude for
    /// each source. The rows and columns are in the order of `unknowns`.
    pub(crate) fn equations(&self, unknowns: &[String], omega: f64, values: &[Complex]) -> (Vec<Vec<Complex>>, Vec<Complex>) {
        let mut matrix = vec![vec![Complex::ZERO; unknowns.len()]; unknowns.len()];
        let mut right = vec![Complex::ZERO; unknowns.len()];
        let position = |name: String| unknowns.iter().position(|unknown| *unknown == name);
        let net = |net: &String| position(format!("v({})", net.to_lowercase()));
        let mut add = |row: Option<usize>, column: Option<usize>, value: Complex| {
            if let (Some(row), Some(column)) = (row, column) {
                matrix[row][column] = matrix[row][column].plus(value);
            }
        };
        let minus_one = Complex::real(-1.0);
        for part in self.parts() {
            let [a, b] = [&part.ends[0], &part.ends[1]].map(net);
            if part.letter == 'L' {
                let branch = position(format!("i({})", part.name.to_lowercase()));
                add(a, branch, Complex::ONE);
                add(b, branch, minus_one);
                add(branch, a, Complex::ONE);
                add(branch, b, minus_one);
                add(branch, branch, Complex { re: 0.0, im: -omega * part.value });
                continue;
            }
            let admittance = if part.letter == 'R' { Complex::real(1.0 / part.value) } else { Complex { re: 0.0, im: omega * part.value } };
            let negative = Complex::ZERO.minus(admittance);
            for (row, column, value) in [(a, a, admittance), (b, b, admittance), (a, b, negative), (b, a, negative)] {
                add(row, column, value);
            }
        }
        for (source, value) in self.sources.iter().zip(values) {
            let [a, b] = [&source.plus, &source.minus].map(net);
            match source.kind {
                SourceKind::Voltage => {
                    let branch = position(format!("i({})", source.name.to_lowercase()));
                    add(a, branch, Complex::ONE);
                    add(b, branch, minus_one);
                    add(branch, a, Complex::ONE);
                    add(branch, b, minus_one);
                    right[branch.expect("a voltage source has a current")] = *value;
                }
                SourceKind::Current => {
                    for (net, value) in [(a, Complex::ZERO.minus(*value)), (b, *value)] {
                        if let Some(net) = net {
                            right[net] = right[net].plus(value);
                        }
                    }
                }
            }
        }
        (matrix, right)
    }

    /// Check a result at one point: at each net and for each branch, recomputed from the rounded values,
    /// the sum is 0 within 1e-12 of its currents plus 2^-52 of its products. A net that no current reaches
    /// has only rounding, up to 1e-28 of the largest products of its kind.
    #[track_caller]
    pub(crate) fn assert_kirchhoff(&self, unknowns: &[String], omega: f64, values: &[Complex], x: &[Complex]) {
        let mut rows = vec![(Complex::ZERO, 0.0, 0.0); unknowns.len()];
        let mut add = |row: Option<usize>, current: Complex, product: f64| {
            if let Some(row) = row {
                let (sum, currents, products) = &mut rows[row];
                *sum = sum.plus(current);
                *currents += current.magnitude();
                *products += product;
            }
        };
        let position = |name: String| unknowns.iter().position(|unknown| *unknown == name);
        let net = |net: &String| position(format!("v({})", net.to_lowercase()));
        let at = |unknown: Option<usize>| unknown.map_or(Complex::ZERO, |unknown| x[unknown]);
        let negative = |value: Complex| Complex::ZERO.minus(value);
        let parts = self.parts();
        for part in &parts {
            let ends = [&part.ends[0], &part.ends[1]].map(net);
            let [a, b] = ends.map(at);
            let (current, product) = match part.letter {
                'L' => {
                    let branch = position(format!("i({})", part.name.to_lowercase()));
                    let drop = at(branch).times(Complex { re: 0.0, im: omega * part.value });
                    add(branch, a.minus(b), a.magnitude() + b.magnitude());
                    add(branch, negative(drop), drop.magnitude());
                    (at(branch), at(branch).magnitude())
                }
                letter => {
                    let admittance = if letter == 'R' { Complex::real(1.0 / part.value) } else { Complex { re: 0.0, im: omega * part.value } };
                    (a.minus(b).times(admittance), admittance.magnitude() * (a.magnitude() + b.magnitude()))
                }
            };
            add(ends[0], current, product);
            add(ends[1], negative(current), product);
        }
        for (source, value) in self.sources.iter().zip(values) {
            let ends = [&source.plus, &source.minus].map(net);
            let [a, b] = ends.map(at);
            let current = match source.kind {
                SourceKind::Voltage => {
                    let branch = position(format!("i({})", source.name.to_lowercase()));
                    add(branch, a.minus(b), a.magnitude() + b.magnitude());
                    add(branch, negative(*value), value.magnitude());
                    at(branch)
                }
                SourceKind::Current => *value,
            };
            add(ends[0], current, current.magnitude());
            add(ends[1], negative(current), current.magnitude());
        }
        let largest = |kind: char| {
            rows.iter().zip(unknowns).filter(|(_, name)| name.starts_with(kind)).map(|((.., products), _)| *products).fold(0.0, f64::max)
        };
        let noise = [1e-28 * largest('v'), 1e-28 * largest('i')];
        for ((sum, currents, products), name) in rows.iter().zip(unknowns) {
            // Each of the additions here can round too.
            let limit = 1e-12 * currents + 4.0 * f64::EPSILON * products + noise[usize::from(name.starts_with('i'))] + 1e-250;
            assert!(sum.magnitude() <= limit, "the equation of {name} is off by {:e}, more than {limit:e}", sum.magnitude());
        }
    }
}

/// Solve by Gaussian elimination with full pivoting. `None` when the matrix is singular in `f64`.
pub(crate) fn dense(mut matrix: Vec<Vec<Complex>>, mut right: Vec<Complex>) -> Option<Vec<Complex>> {
    let size = right.len();
    let mut order: Vec<_> = (0..size).collect();
    for step in 0..size {
        let places = (step..size).flat_map(|row| (step..size).map(move |column| (row, column)));
        let (row, column) = places.max_by(|a, b| matrix[a.0][a.1].magnitude().total_cmp(&matrix[b.0][b.1].magnitude()))?;
        if matrix[row][column].magnitude() == 0.0 {
            return None;
        }
        matrix.swap(step, row);
        right.swap(step, row);
        order.swap(step, column);
        for row in &mut matrix {
            row.swap(step, column);
        }
        for row in step + 1..size {
            let factor = matrix[row][step].over(matrix[step][step]);
            for column in step..size {
                matrix[row][column] = matrix[row][column].minus(factor.times(matrix[step][column]));
            }
            right[row] = right[row].minus(factor.times(right[step]));
        }
    }
    let mut x = vec![Complex::ZERO; size];
    for step in (0..size).rev() {
        let rest = (step + 1..size).fold(right[step], |rest, column| rest.minus(matrix[step][column].times(x[order[column]])));
        x[order[step]] = rest.over(matrix[step][step]);
    }
    Some(x)
}
