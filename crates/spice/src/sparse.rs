//! Sparse linear systems: LU factors, refinement against the separate terms of the matrix, and an
//! estimate of how far rounded input can move the answer.
//!
//! The matrix of a circuit adds conductances of very different size into one entry, which loses the
//! small ones: 1 mohm beside 1 Tohm. So the factors, which need the added entries, only supply
//! corrections. What the answer is tested against is the list of [`Term`]s: one per element, never
//! added up beforehand, in double-double.
//!
//! Written from the textbook descriptions of right-looking elimination with Markowitz's rule and
//! threshold pivoting, of iterative refinement, and of the Hager-Higham estimator of a 1-norm.

use std::collections::btree_map::Entry;
use std::collections::{BTreeMap, BTreeSet};

use siliconcraft_waveform::Complex;

use crate::wide::{Arithmetic, Wide};
use crate::{LIMITS, Refusal, Result};

/// The numbers a matrix can hold: `f64` and [`Complex`]. Sealed.
pub trait Scalar: Arithmetic {}

impl Scalar for f64 {}
impl Scalar for Complex {}

/// The columns that the search for a pivot looks at.
const SEARCHED: usize = 4;
/// A pivot has at least this fraction of the largest magnitude in its column.
const THRESHOLD: f64 = 0.1;
/// How often a solution is corrected before it is refused. Each correction leaves at most half the
/// error, so this many are enough.
const ROUNDS: usize = 40;
/// What one more term can change in a sum in double-double by rounding, relative to the sum of the
/// magnitudes: 2^-102.
const NOISE: f64 = 4.0 * f64::EPSILON * f64::EPSILON;
/// How much rounded input can change one term, relative to its size: 2^-51 covers the rounding of a
/// decimal, of `1/R` and of `2*pi*f*C`.
const ROUNDING: f64 = 2.0 * f64::EPSILON;

/// What counts as 0 in every unit. It is far below anything the numbers of a job can make, and far above
/// the end of the range of `f64`, where a correction has no digits left and never becomes small beside
/// what it corrects. What rounding leaves in a circuit whose source has returned to 0 V gets there.
const NOTHING: f64 = 1e-250;

/// One element current, or one voltage in the equation of a branch:
/// `coefficient * (x[columns[0]] - x[columns[1]] - offset)`, added to equation `rows[0]` and
/// subtracted from equation `rows[1]`. `None` is ground.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Term<T> {
    pub coefficient: T,
    pub rows: [Option<u32>; 2],
    pub columns: [Option<u32>; 2],
    /// Zero, except in a transient step.
    pub offset: Wide<T>,
}

impl<T: Scalar> Term<T> {
    pub(crate) fn across(&self, x: &[Wide<T>]) -> Wide<T> {
        let [plus, minus] = self.columns.map(|column| column.map_or(Wide::ZERO, |column| x[column as usize]));
        plus.minus(minus)
    }

    fn value(&self, x: &[Wide<T>]) -> Wide<T> {
        self.coefficient.times_wide(self.across(x).minus(self.offset))
    }
}

/// A known value on the right side: added to equation `rows[0]`, subtracted from `rows[1]`.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Injection<T> {
    pub rows: [Option<u32>; 2],
    pub value: Wide<T>,
}

/// The equations: for each row, the sum of its terms equals the sum of its injections.
#[derive(Debug, Clone)]
pub(crate) struct System<T> {
    pub size: usize,
    /// The first `nets` unknowns are voltages and the first `nets` equations are Kirchhoff's current
    /// law at a net. The others are the currents and the voltage equations of branches. A system
    /// that is no circuit has `nets == size`.
    pub nets: usize,
    pub terms: Vec<Term<T>>,
    pub injections: Vec<Injection<T>>,
}

/// Why a system has no trusted solution.
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum Failure {
    /// Rounding decides the value of this unknown. `movement` estimates by how much it can move:
    /// `None` when a pivot is lost in rounding or refinement does not converge.
    IllConditioned { unknown: usize, movement: Option<f64> },
    /// The factors need more entries than this limit.
    TooLarge { limit: usize },
}

/// How well a solution fulfils each equation.
struct Balance<T> {
    /// Right side minus left side.
    rest: Vec<T>,
    /// The sum of the magnitudes of the terms and injections.
    currents: Vec<f64>,
    /// The sum of the magnitudes of the products, before the two voltages of a term cancel.
    products: Vec<f64>,
}

impl<T: Scalar> System<T> {
    fn balance(&self, x: &[Wide<T>]) -> Balance<T> {
        let mut rest = vec![Wide::ZERO; self.size];
        let mut currents = vec![0.0; self.size];
        let mut products = vec![0.0; self.size];
        for Injection { rows: [plus, minus], value } in &self.injections {
            let magnitude = value.hi.magnitude();
            for (row, value) in [(plus, *value), (minus, Wide::ZERO.minus(*value))] {
                let Some(row) = row.map(|row| row as usize) else { continue };
                rest[row] = rest[row].plus(value);
                currents[row] += magnitude;
                products[row] += magnitude;
            }
        }
        for term in &self.terms {
            let value = term.value(x);
            let magnitude = value.hi.magnitude();
            let separate = term.columns.iter().flatten().fold(term.offset.hi.magnitude(), |sum, &column| sum + x[column as usize].hi.magnitude());
            let product = term.coefficient.magnitude() * separate;
            let [plus, minus] = term.rows;
            for (row, value) in [(plus, Wide::ZERO.minus(value)), (minus, value)] {
                let Some(row) = row.map(|row| row as usize) else { continue };
                rest[row] = rest[row].plus(value);
                currents[row] += magnitude;
                products[row] += product;
            }
        }
        Balance { rest: rest.into_iter().map(|rest| rest.hi).collect(), currents, products }
    }

    /// How much rounding can change the sum of each equation in double-double.
    fn noise(&self, balance: &Balance<T>) -> Vec<f64> {
        let mut noise = vec![0.0; self.size];
        for row in self.terms.iter().flat_map(|term| term.rows).chain(self.injections.iter().flat_map(|injection| injection.rows)).flatten() {
            noise[row as usize] += NOISE * balance.products[row as usize];
        }
        noise
    }

    /// The unit in which each unknown counts as small: the largest voltage, and the largest sum of
    /// products at a net. The products matter when all currents are 0: two equal sources joined by
    /// a resistor.
    fn scales(&self, x: &[Wide<T>], balance: &Balance<T>) -> [f64; 2] {
        let (nets, branches) = x.split_at(self.nets);
        let volts = nets.iter().map(|x| x.hi.magnitude()).fold(0.0, f64::max);
        let products = balance.products[..self.nets].iter().copied();
        [volts, branches.iter().map(|x| x.hi.magnitude()).chain(products).fold(0.0, f64::max)]
    }
}

impl<T: Scalar> Balance<T> {
    /// Kirchhoff's laws, to 1e-12 of the currents that meet at a net. Where the currents are 0, because
    /// two voltages are equal or no current reaches a net, rounding is all there is: 1e-28 of the largest
    /// sum of products at any net covers it.
    fn worst(&self, nets: usize) -> Option<usize> {
        let largest = |rows: &[f64]| rows.iter().copied().fold(0.0, f64::max);
        let (net_rows, branch_rows) = self.products.split_at(nets);
        let noise = [1e-28 * largest(net_rows), 1e-28 * largest(branch_rows)];
        let limits = self.currents.iter().enumerate().map(|(row, currents)| 1e-12 * currents + noise[usize::from(row >= nets)] + NOTHING);
        // In the total order a NaN without a sign is above every number, so it is found too.
        let excess = self.rest.iter().zip(limits).map(|(rest, limit)| (rest.magnitude() / limit).abs()).enumerate();
        let (row, excess) = excess.max_by(|(_, a), (_, b)| a.total_cmp(b))?;
        let holds = excess <= 1.0;
        (!holds).then_some(row)
    }
}

/// An entry of a matrix during elimination, and what rounding can have changed in it (a running error
/// analysis). The product of two errors counts too: where a pivot is small beside the error of another
/// entry in its column, that product is the largest part, and without it a singular matrix passed.
///
/// The error of each operation is computed, not bounded: most operations with the entries 1 and -1 of a
/// circuit are exact, and a bound would refuse a loop of inductors at a low frequency.
#[derive(Debug, Clone, Copy)]
struct Rounded<T> {
    value: T,
    error: f64,
}

impl<T: Scalar> Rounded<T> {
    const ZERO: Self = Self { value: T::ZERO, error: 0.0 };

    fn plus(self, value: T) -> Self {
        let sum = Wide::sum(self.value, value);
        Self { value: sum.hi, error: self.error + sum.lo.magnitude() }
    }

    /// Subtract a product of two others.
    fn minus_product(self, a: Self, b: Self) -> Self {
        let rest = Wide::new(self.value).minus(a.value.times_wide(Wide::new(b.value)));
        let carried = a.value.magnitude() * b.error + a.error * (b.value.magnitude() + b.error);
        Self { value: rest.hi, error: self.error + carried + rest.lo.magnitude() }
    }

    fn over(self, pivot: Self) -> Self {
        let value = self.value.over(pivot.value);
        let rest = Wide::new(self.value).minus(value.times_wide(Wide::new(pivot.value)));
        Self { value, error: (self.error + value.magnitude() * pivot.error + rest.hi.magnitude()) / (pivot.value.magnitude() - pivot.error) }
    }

    /// Whether at least the first bit is right.
    fn is_known(self) -> bool {
        self.value.is_finite() && 2.0 * self.error < self.value.magnitude()
    }
}

/// One elimination step: the pivot, the multipliers below it and the rest of its row.
#[derive(Debug, Clone)]
struct Step<T> {
    row: u32,
    column: u32,
    pivot: T,
    lower: Vec<(u32, T)>,
    upper: Vec<(u32, T)>,
}

/// The factors of a matrix, as the steps of its elimination.
#[derive(Debug, Clone)]
pub(crate) struct Lu<T> {
    steps: Vec<Step<T>>,
}

impl<T: Scalar> Lu<T> {
    /// Eliminate. Of the [`SEARCHED`] columns with the fewest entries, the pivot is the large enough
    /// entry that can cause the least fill; ties go to the lower column, then the lower row.
    ///
    /// Refused when the largest entry of a column may be nothing but rounding error. Every pivot is then
    /// right to within half of it, and refinement with these factors at least halves an error each
    /// time. Without this test, a section tied to ground by 1e30 ohm would get a voltage made up by
    /// rounding: its corrections are small because the wrong pivot is large.
    pub(crate) fn new(size: usize, terms: &[Term<T>], limit: usize) -> std::result::Result<Self, Failure> {
        let mut columns = vec![BTreeMap::<u32, Rounded<T>>::new(); size];
        for Term { coefficient, rows, columns: [plus, minus], .. } in terms {
            let negative = T::ZERO.minus(*coefficient);
            for (column, values) in [(plus, [*coefficient, negative]), (minus, [negative, *coefficient])] {
                let Some(column) = column else { continue };
                for (row, value) in rows.iter().zip(values) {
                    if let Some(row) = row {
                        let entry = columns[*column as usize].entry(*row).or_insert(Rounded::ZERO);
                        *entry = entry.plus(value);
                    }
                }
            }
        }
        // The columns with an entry in each row. Eliminated columns stay listed; `fill` counts without them.
        let mut rows = vec![Vec::new(); size];
        for (column, entries) in (0u32..).zip(&columns) {
            for &row in entries.keys() {
                rows[row as usize].push(column);
            }
        }
        let mut row_lengths: Vec<usize> = rows.iter().map(Vec::len).collect();
        let mut entries: usize = row_lengths.iter().sum();
        if entries > limit {
            return Err(Failure::TooLarge { limit });
        }
        let mut waiting: BTreeSet<_> = (0u32..).zip(&columns).map(|(column, entries)| (entries.len(), column)).collect();
        let mut eliminated = vec![false; size];
        let mut steps = Vec::with_capacity(size);

        while !waiting.is_empty() {
            let mut best = None;
            for &(length, column) in waiting.iter().take(SEARCHED) {
                let entries = &columns[column as usize];
                let largest = entries.values().filter(|entry| entry.is_known()).map(|entry| entry.value.magnitude()).fold(0.0, f64::max);
                if largest == 0.0 {
                    return Err(Failure::IllConditioned { unknown: column as usize, movement: None });
                }
                for (&row, entry) in entries {
                    if entry.is_known() && entry.value.magnitude() >= THRESHOLD * largest {
                        // At most size^2, and size is far below 2^32.
                        let fill = (row_lengths[row as usize] - 1) as u64 * (length - 1) as u64;
                        let candidate = (fill, column, row);
                        best = Some(best.map_or(candidate, |best: (u64, u32, u32)| best.min(candidate)));
                    }
                }
            }
            // Every searched column has a known largest entry, so there is a candidate.
            let Some((_, column, row)) = best else { break };

            let mut below = std::mem::take(&mut columns[column as usize]);
            waiting.remove(&(below.len(), column));
            eliminated[column as usize] = true;
            let Some(pivot) = below.remove(&row) else { break };
            let lower: Vec<_> = below.into_iter().map(|(row, entry)| (row, entry.over(pivot))).collect();
            for (row, _) in &lower {
                row_lengths[*row as usize] -= 1;
            }
            let mut upper = Vec::new();
            for other in std::mem::take(&mut rows[row as usize]) {
                if eliminated[other as usize] {
                    continue;
                }
                let target = &mut columns[other as usize];
                let length = target.len();
                let Some(value) = target.remove(&row) else { continue };
                for (row, multiplier) in &lower {
                    match target.entry(*row) {
                        Entry::Occupied(mut entry) => {
                            let updated = entry.get().minus_product(*multiplier, value);
                            entry.insert(updated);
                        }
                        Entry::Vacant(entry) => {
                            entry.insert(Rounded::ZERO.minus_product(*multiplier, value));
                            rows[*row as usize].push(other);
                            row_lengths[*row as usize] += 1;
                            entries += 1;
                            if entries > limit {
                                return Err(Failure::TooLarge { limit });
                            }
                        }
                    }
                }
                waiting.remove(&(length, other));
                waiting.insert((target.len(), other));
                upper.push((other, value.value));
            }
            let lower = lower.into_iter().map(|(row, entry)| (row, entry.value)).collect();
            steps.push(Step { row, column, pivot: pivot.value, lower, upper });
        }
        Ok(Self { steps })
    }

    /// The entries of both factors.
    #[cfg(test)]
    pub(crate) fn entries(&self) -> usize {
        self.steps.iter().map(|step| 1 + step.lower.len() + step.upper.len()).sum()
    }

    /// Solve `A x = right`, without a check.
    pub(crate) fn solve(&self, mut right: Vec<T>) -> Vec<T> {
        for step in &self.steps {
            let value = right[step.row as usize];
            for (row, multiplier) in &step.lower {
                right[*row as usize] = right[*row as usize].minus(multiplier.times(value));
            }
        }
        let mut x = vec![T::ZERO; right.len()];
        for step in self.steps.iter().rev() {
            let rest = step.upper.iter().fold(right[step.row as usize], |rest, (column, value)| rest.minus(value.times(x[*column as usize])));
            x[step.column as usize] = rest.over(step.pivot);
        }
        x
    }

    /// Solve `transpose(A) y = right`, without a check.
    fn solve_transposed(&self, mut right: Vec<T>) -> Vec<T> {
        let mut y = vec![T::ZERO; right.len()];
        for step in &self.steps {
            let value = right[step.column as usize].over(step.pivot);
            for (column, entry) in &step.upper {
                right[*column as usize] = right[*column as usize].minus(entry.times(value));
            }
            y[step.row as usize] = value;
        }
        for step in self.steps.iter().rev() {
            let value = step.lower.iter().fold(y[step.row as usize], |rest, (row, multiplier)| rest.minus(multiplier.times(y[*row as usize])));
            y[step.row as usize] = value;
        }
        y
    }
}

/// Solve from a first guess, correcting until two tests hold: the last correction of every unknown
/// was at most 1e-12 of it plus 1e-18 of the largest unknown of its kind, and [`Balance::worst`]
/// finds no equation out of balance. Refused after [`ROUNDS`] corrections.
///
/// An unknown that is 0 for no visible reason, such as the voltages of a circuit whose only current
/// circulates in one loop, never settles in relative terms. For these, what the rounding of the sums in
/// double-double can cause is added to the limit.
pub(crate) fn refine<T: Scalar>(system: &System<T>, factors: &Lu<T>, mut x: Vec<Wide<T>>) -> std::result::Result<Vec<Wide<T>>, Failure> {
    let refuse = |unknown| Err(Failure::IllConditioned { unknown, movement: None });
    let mut balance = system.balance(&x);
    let mut noise = [0.0; 2];
    let mut slowest = 0;
    for round in 0..ROUNDS {
        let correction = factors.solve(balance.rest);
        for (x, correction) in x.iter_mut().zip(&correction) {
            *x = x.plus(Wide::new(*correction));
        }
        if let Some(unknown) = x.iter().position(|x| !x.hi.is_finite() || !x.lo.is_finite()) {
            return refuse(unknown);
        }
        balance = system.balance(&x);
        let scales = system.scales(&x, &balance);
        let unsettled = x.iter().zip(&correction).enumerate().position(|(unknown, (x, correction))| {
            let kind = usize::from(unknown >= system.nets);
            correction.magnitude() > 1e-12 * x.hi.magnitude() + 1e-18 * scales[kind] + noise[kind] + NOTHING
        });
        let unbalanced = balance.worst(system.nets);
        let Some(unknown) = unsettled.or(unbalanced) else { return Ok(x) };
        slowest = unknown;
        // Well-conditioned systems are done by now.
        if round == 3 {
            let rows: Vec<_> = (0u32..).zip(system.noise(&balance)).map(|(row, noise)| ([Some(row), None], noise)).collect();
            noise = [true, false].map(|nets| {
                let limits: Vec<_> = (0..system.size).map(|unknown| if (unknown < system.nets) == nets { ROUNDING } else { 0.0 }).collect();
                largest_movement(factors, &rows, &limits).0
            });
        }
    }
    refuse(slowest)
}

/// Estimate how far each unknown moves when every term and injection changes by [`ROUNDING`] of
/// itself, and refuse if one moves by more than 1e-6 of it plus 1e-12 of the largest of its kind.
///
/// Both ends of an element change together, so a section that is joined to ground only by a large
/// resistor is not refused for the current that circulates in it.
///
/// The same is asked of what the solution leaves out of balance and of the rounding in that test, with
/// 1e-9 of the largest. [`Balance::worst`] allows a rest that is small beside the products at the net
/// where these are largest, but a resistor of 1e-28 ohm there makes that more than all the current at
/// another net.
pub(crate) fn check_sensitivity<T: Scalar>(system: &System<T>, factors: &Lu<T>, x: &[Wide<T>]) -> std::result::Result<(), Failure> {
    if x.is_empty() {
        return Ok(());
    }
    let balance = system.balance(x);
    let [volts, amperes] = system.scales(x, &balance);
    let sources: Vec<_> = system.injections.iter().map(|injection| (injection.rows, injection.value.hi.magnitude())).collect();
    let mut flows: Vec<_> = system.terms.iter().map(|term| (term.rows, term.value(x).hi.magnitude())).chain(sources.iter().copied()).collect();
    let elements = flows.len();
    let rests = system.noise(&balance).into_iter().zip(&balance.rest).map(|(noise, rest)| (noise + rest.magnitude()) / ROUNDING);
    flows.extend((0u32..).zip(rests).map(|(row, rest)| ([Some(row), None], rest)));
    let allowed = |volts: f64, part: f64| -> Vec<f64> {
        let scale = |unknown| if unknown < system.nets { volts } else { amperes };
        x.iter().enumerate().map(|(unknown, x)| 1e-6 * x.hi.magnitude() + part * scale(unknown)).collect()
    };
    let (most, _) = largest_movement(factors, &flows, &allowed(volts, 1e-12));
    if most <= 1.0 && volts > 0.0 {
        return Ok(());
    }
    // Sources that cancel leave small voltages everywhere. Then the unit is the largest voltage they
    // would make if they did not cancel.
    let nets: Vec<_> = (0..system.size).map(|unknown| if unknown < system.nets { ROUNDING } else { 0.0 }).collect();
    let volts = volts.max(largest_movement(factors, &sources, &nets).0);
    let (flows, rests) = flows.split_at(elements);
    let limits = allowed(volts, 1e-12);
    let (most, unknown) = largest_movement(factors, flows, &limits);
    if most.is_nan() || most > 1.0 {
        return Err(Failure::IllConditioned { unknown, movement: Some(most * limits[unknown]).filter(|movement| movement.is_finite()) });
    }
    let (most, unknown) = largest_movement(factors, rests, &allowed(volts, 1e-9));
    if most.is_nan() || most > 1.0 { Err(Failure::IllConditioned { unknown, movement: None }) } else { Ok(()) }
}

/// The largest ratio of an unknown's movement to its limit, and that unknown, when each flow changes
/// by [`ROUNDING`] of itself in the worst combination of signs. A limit of 0, or nearly 0, leaves the
/// unknown out.
///
/// With `E` the rows of the flows, `F` their sizes and `W` the limits, that is the infinity norm of
/// `W^-1 A^-1 E F`: the 1-norm of the transpose, which Hager's method as refined by Higham (1988)
/// estimates from a few solves. The estimate is never too high and rarely more than 3 times too low.
fn largest_movement<T: Scalar>(factors: &Lu<T>, flows: &[([Option<u32>; 2], f64)], limits: &[f64]) -> (f64, usize) {
    const TRIES: usize = 5;
    let size = limits.len();
    let weigh = |values: &mut [T]| {
        for (value, limit) in values.iter_mut().zip(limits) {
            // Below that the quotient could overflow.
            *value = if *limit > NOTHING { value.times(T::real(ROUNDING / limit)) } else { T::ZERO };
        }
    };
    // From a combination of unknowns to the flows, and the 1-norm of the result.
    let forward = |mut unknowns: Vec<T>| -> (f64, Vec<T>) {
        weigh(&mut unknowns);
        let y = factors.solve_transposed(unknowns);
        let at = |row: Option<u32>| row.map_or(T::ZERO, |row| y[row as usize]);
        let moved: Vec<_> = flows.iter().map(|(rows, size)| at(rows[0]).minus(at(rows[1])).times(T::real(*size))).collect();
        (moved.iter().map(|value| value.magnitude()).sum(), moved)
    };
    // The conjugate transpose of that, applied to the signs of the flows.
    let backward = |moved: &[T]| -> Vec<f64> {
        let mut right = vec![T::ZERO; size];
        for ((rows, size), value) in flows.iter().zip(moved) {
            let magnitude = value.magnitude();
            let sign = if magnitude > 0.0 { value.conjugate().times(T::real(size / magnitude)) } else { T::real(*size) };
            for (row, value) in rows.iter().zip([sign, T::ZERO.minus(sign)]) {
                if let Some(row) = row {
                    right[*row as usize] = right[*row as usize].plus(value);
                }
            }
        }
        let mut x = factors.solve(right);
        weigh(&mut x);
        x.iter().map(|value| value.magnitude()).collect()
    };
    let peak = |values: &[f64]| (0..size).fold(0, |best, next| if values[next] > values[best] { next } else { best });

    let (mut most, moved) = forward(vec![T::real(1.0 / size as f64); size]);
    let mut slopes = backward(&moved);
    let mut unknown = peak(&slopes);
    for _ in 0..TRIES {
        let mut single = vec![T::ZERO; size];
        single[unknown] = T::ONE;
        let (movement, moved) = forward(single);
        if movement <= most || movement.is_nan() {
            break;
        }
        most = movement;
        slopes = backward(&moved);
        let next = peak(&slopes);
        if next == unknown {
            break;
        }
        unknown = next;
    }
    // Higham's second vector catches the matrices on which the first search stops too early.
    let alternating = (0..size).map(|index| {
        let size = 1.0 + index as f64 / (size.max(2) - 1) as f64;
        T::real(if index % 2 == 0 { size } else { -size })
    });
    let (movement, moved) = forward(alternating.collect());
    let movement = 2.0 * movement / (3.0 * size as f64);
    if movement > most || !movement.is_finite() {
        return (movement, peak(&backward(&moved)));
    }
    (most, unknown)
}

/// A square sparse matrix.
///
/// It keeps the entries it was built from. Repeated positions add up, but only in the factors:
/// [`Factors::solve`] tests its answer against the separate entries, so that a small one is not
/// lost beside a large one.
#[derive(Debug, Clone)]
pub struct SparseMatrix<T> {
    size: usize,
    terms: Vec<Term<T>>,
}

/// The magnitudes that a matrix or a right side may have, apart from 0. Products of three then stay
/// in the range of `f64`.
const SUPPORTED: std::ops::RangeInclusive<f64> = 1e-90..=1e90;

fn check_magnitude<T: Scalar>(what: &'static str, place: impl Fn() -> String, value: T) -> Result<()> {
    let magnitude = value.magnitude();
    if magnitude == 0.0 || SUPPORTED.contains(&magnitude) {
        return Ok(());
    }
    Err(Refusal::invalid(what, format!("{} is {value:?}: its magnitude is neither 0 nor between 1e-90 and 1e90", place())))
}

impl<T: Scalar> SparseMatrix<T> {
    /// A matrix of `size` rows and columns from (row, column, value) entries in any order.
    ///
    /// Refused: a size of 0, more than 2^23 rows or entries, a position outside the matrix, and a
    /// value that is not finite or whose magnitude is neither 0 nor between 1e-90 and 1e90.
    pub fn from_entries(size: usize, entries: &[(usize, usize, T)]) -> Result<Self> {
        const WHAT: &str = "spice::SparseMatrix::from_entries";
        if size == 0 || size.max(entries.len()) > LIMITS.factor_entries {
            let reason = format!("a matrix of size {size} with {} entries: both must be at most {}", entries.len(), LIMITS.factor_entries);
            return Err(Refusal::invalid(WHAT, if size == 0 { "a matrix needs at least one row".into() } else { reason }));
        }
        let position = |index: usize| u32::try_from(index).ok().filter(|_| index < size);
        let mut terms = Vec::with_capacity(entries.len());
        for &(row, column, value) in entries {
            let (Some(at_row), Some(at_column)) = (position(row), position(column)) else {
                return Err(Refusal::invalid(WHAT, format!("position ({row}, {column}) is outside a matrix of size {size}")));
            };
            check_magnitude(WHAT, || format!("entry ({row}, {column})"), value)?;
            terms.push(Term { coefficient: value, rows: [Some(at_row), None], columns: [Some(at_column), None], offset: Wide::ZERO });
        }
        Ok(Self { size, terms })
    }
}

/// The LU factors of a [`SparseMatrix`], with the entries that a solution is tested against.
#[derive(Debug, Clone)]
pub struct Factors<T> {
    lu: Lu<T>,
    matrix: SparseMatrix<T>,
}

/// Factor a matrix, with row and column orders that keep the factors sparse.
///
/// Refused: a matrix that is singular, exactly or because an entry vanished in rounding, and one
/// whose factors need more than 2^23 entries.
pub fn factor<T: Scalar>(matrix: &SparseMatrix<T>) -> Result<Factors<T>> {
    let lu = Lu::new(matrix.size, &matrix.terms, LIMITS.factor_entries).map_err(|failure| refusal("spice::factor", &failure))?;
    Ok(Factors { lu, matrix: matrix.clone() })
}

impl<T: Scalar> Factors<T> {
    /// Solve for one right side.
    ///
    /// The answer fulfils each equation to 1e-12 of the sum of the magnitudes of its products, and
    /// the last correction of each unknown was at most 1e-12 of it plus 1e-18 of the largest. When
    /// refinement does not get there in 40 rounds, the matrix is too ill-conditioned and the answer
    /// is refused. Whether the entries themselves are known well enough is not judged here.
    pub fn solve(&self, right_side: &[T]) -> Result<Vec<T>> {
        const WHAT: &str = "spice::Factors::solve";
        let size = self.matrix.size;
        if right_side.len() != size {
            return Err(Refusal::invalid(WHAT, format!("the right side has {} values for {size} equations", right_side.len())));
        }
        for (row, value) in right_side.iter().enumerate() {
            check_magnitude(WHAT, || format!("right side value {row}"), *value)?;
        }
        let injections = (0u32..).zip(right_side).map(|(row, value)| Injection { rows: [Some(row), None], value: Wide::new(*value) }).collect();
        let system = System { size, nets: size, terms: self.matrix.terms.clone(), injections };
        let mut x = refine(&system, &self.lu, vec![Wide::ZERO; size]).map_err(|failure| refusal(WHAT, &failure))?;
        // [`Balance::worst`] compares every rest with the largest equation too. The nets of a circuit share
        // a unit, but the equations here may be of very different size, so each has to hold for itself.
        let fails = |balance: &Balance<T>| -> Vec<bool> {
            balance
                .rest
                .iter()
                .zip(&balance.products)
                .map(|(rest, products)| rest.magnitude().is_nan() || rest.magnitude() > 1e-12 * products)
                .collect()
        };
        for _ in 0..ROUNDS {
            let balance = system.balance(&x);
            let mut failing = fails(&balance);
            if !failing.contains(&true) {
                return Ok(x.into_iter().map(|x| x.hi).collect());
            }
            // The rounding elsewhere keeps an unknown that is exactly 0 from getting there. So try 0 for what
            // is negligible in these equations, and in those that fail then. It counts only when every
            // equation holds with it.
            let negligible = 1e-18 * x.iter().map(|x| x.hi.magnitude()).fold(0.0, f64::max);
            let mut cleared = x.clone();
            for _ in 0..4 {
                for term in &self.matrix.terms {
                    if let ([Some(row), _], [Some(column), _]) = (term.rows, term.columns)
                        && failing[row as usize]
                        && cleared[column as usize].hi.magnitude() <= negligible
                    {
                        cleared[column as usize] = Wide::ZERO;
                    }
                }
                failing = fails(&system.balance(&cleared));
                if !failing.contains(&true) {
                    return Ok(cleared.into_iter().map(|x| x.hi).collect());
                }
            }
            for (x, correction) in x.iter_mut().zip(self.lu.solve(balance.rest)) {
                *x = x.plus(Wide::new(correction));
            }
        }
        Err(Refusal::unsupported(WHAT, "the matrix is singular or too ill-conditioned: rounding decides an equation"))
    }
}

fn refusal(what: &'static str, failure: &Failure) -> Refusal {
    match failure {
        Failure::IllConditioned { unknown, .. } => {
            Refusal::unsupported(what, format!("the matrix is singular or too ill-conditioned: rounding decides unknown {unknown}"))
        }
        Failure::TooLarge { limit } => Refusal::unsupported(what, too_large(*limit)),
    }
}

pub(crate) fn too_large(limit: usize) -> String {
    format!("the factors of the matrix need more than {limit} entries")
}

#[cfg(test)]
mod tests;
