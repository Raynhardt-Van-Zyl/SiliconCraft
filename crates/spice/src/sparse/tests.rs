use proptest::prelude::*;

use super::*;
use crate::testing::{dense, refused};

fn solve<T: Scalar>(size: usize, entries: &[(usize, usize, T)], right: &[T]) -> Result<Vec<T>> {
    factor(&SparseMatrix::from_entries(size, entries)?)?.solve(right)
}

#[test]
fn repeated_positions_add_up() -> Result<()> {
    assert_eq!(solve(2, &[(0, 1, 2.0), (1, 0, 4.0), (0, 1, 3.0)], &[10.0, 2.0])?, [0.5, 2.0]);
    let i = Complex { re: 0.0, im: 1.0 };
    assert_eq!(solve(1, &[(0, 0, i)], &[Complex::ONE])?, [Complex { re: 0.0, im: -1.0 }]);
    Ok(())
}

/// The sum of the entries loses 0.23 of the smallest one. The answer must not.
#[test]
fn a_small_entry_beside_a_large_one_still_counts() -> Result<()> {
    let entries = [(0, 0, 1e3), (0, 1, -1e3), (1, 0, -1e3), (1, 1, 1e3), (0, 0, 1e-12), (1, 1, 1e-12)];
    let matrix = SparseMatrix::from_entries(2, &entries)?;
    let factors = factor(&matrix)?;
    for x in factors.solve(&[1e-12, 0.0])? {
        assert!((x - 0.5).abs() <= 1e-12, "{x}");
    }
    // What the factors alone give, for contrast.
    let plain = factors.lu.solve(vec![1e-12, 0.0]);
    assert!((plain[0] - 0.5).abs() > 0.005, "{plain:?}");
    Ok(())
}

#[test]
fn singular_matrices_are_refused() {
    let parts = &["singular"];
    refused(solve(1, &[(0, 0, 0.0)], &[1.0]), "Unsupported", parts);
    refused(solve(2, &[(0, 0, 1.0)], &[1.0, 1.0]), "Unsupported", parts);
    refused(solve(2, &[(0, 0, 1.0), (0, 1, 2.0), (1, 0, 2.0), (1, 1, 4.0)], &[1.0, 1.0]), "Unsupported", parts);
    refused(solve(2, &[(0, 0, 1.0), (1, 0, 1.0), (0, 1, 0.0), (1, 1, 0.0)], &[1.0, 1.0]), "Unsupported", parts);
    // The sum of 10 and 1e-15 is off by 0.78e-15, so that pivot is right to within half of it and enough
    // corrections give the answer.
    let pair = |tie: f64| [(0, 0, 10.0), (0, 1, -10.0), (1, 0, -10.0), (1, 1, 10.0), (1, 1, tie)];
    let x = solve(2, &pair(1e-15), &[1e-15, 0.0]).expect("the pivot keeps its first bit");
    assert!((x[1] - 1.0).abs() < 2e-12, "{x:?}");
    for tie in [0.7e-15, 1e-16, 1e-30] {
        refused(solve(2, &pair(tie), &[tie, 0.0]), "Unsupported", parts);
    }
}

proptest! {
    /// The errors that entries bring along are covered in full, also when they are larger than the entries.
    #[test]
    fn the_error_of_an_entry_covers_the_errors_it_is_made_of(
        values in prop::array::uniform3(-100i32..=100), errors in prop::array::uniform3(-200i32..=200),
    ) {
        let [entry, a, b] = std::array::from_fn(|index| Rounded { value: f64::from(values[index]), error: f64::from(errors[index].abs()) });
        let [true_entry, true_a, true_b] = std::array::from_fn(|index| f64::from(values[index] + errors[index]));
        let found = entry.minus_product(a, b);
        prop_assert!((found.value - (true_entry - true_a * true_b)).abs() <= found.error);
        if a.is_known() {
            let found = entry.over(a);
            prop_assert!((found.value - true_entry / true_a).abs() <= found.error * (1.0 + 1e-12));
        }
    }
}

#[test]
fn input_is_checked() {
    let entries = |entries: &[(usize, usize, f64)]| SparseMatrix::from_entries(2, entries);
    refused(SparseMatrix::<f64>::from_entries(0, &[]), "Invalid", &["at least one row"]);
    refused(SparseMatrix::<f64>::from_entries((1 << 23) + 1, &[]), "Invalid", &["8388608"]);
    refused(entries(&[(0, 2, 1.0)]), "Invalid", &["(0, 2)", "outside"]);
    refused(entries(&[(usize::MAX, 0, 1.0)]), "Invalid", &["outside"]);
    for bad in [f64::NAN, f64::INFINITY, 1e91, 1e-91] {
        refused(entries(&[(1, 0, bad)]), "Invalid", &["entry (1, 0)"]);
        refused(solve(1, &[(0, 0, 1.0)], &[bad]), "Invalid", &["right side value 0"]);
        refused(SparseMatrix::from_entries(1, &[(0, 0, Complex { re: 0.0, im: bad })]), "Invalid", &["entry (0, 0)"]);
    }
    refused(solve(2, &[(0, 0, 1.0), (1, 1, 1.0)], &[1.0]), "Invalid", &["1 values for 2 equations"]);
}

#[test]
fn the_fill_is_limited() {
    // The arrow points up: eliminating the first column fills everything. The order avoids that.
    let arrow = |size: usize| -> Vec<(usize, usize, f64)> {
        (0..size).map(|index| (index, index, 4.0)).chain((1..size).flat_map(|index| [(0, index, 1.0), (index, 0, 1.0)])).collect()
    };
    let matrix = SparseMatrix::from_entries(50, &arrow(50)).expect("the matrix is valid");
    let factors = Lu::new(50, &matrix.terms, 1000).expect("there is room");
    assert_eq!(factors.entries(), 50 + 2 * 49, "no entry fills in");
    assert_eq!(Lu::new(50, &matrix.terms, 147).err(), Some(Failure::TooLarge { limit: 147 }));
    // A ring fills in, one entry at a time.
    let ring: Vec<_> = (0..12).flat_map(|index| [(index, index, 4.0), (index, (index + 1) % 12, 1.0), ((index + 1) % 12, index, 1.0)]).collect();
    let matrix = SparseMatrix::from_entries(12, &ring).expect("the matrix is valid");
    let needed = Lu::new(12, &matrix.terms, 1000).expect("there is room").entries();
    assert!(needed > 36 && Lu::new(12, &matrix.terms, needed).is_ok(), "{needed}");
    assert_eq!(Lu::new(12, &matrix.terms, needed - 1).err(), Some(Failure::TooLarge { limit: needed - 1 }));
}

/// A wide row and a wide column must not make every step slow: this takes hours if one does.
#[test]
fn a_star_of_100000_branches_is_quick() -> Result<()> {
    let size = 100_001;
    let entries: Vec<_> =
        (1..size).flat_map(|leaf| [(leaf, leaf, 2.0), (0, leaf, -1.0), (leaf, 0, -1.0), (0, 0, 1.0)]).chain([(0, 0, 1.0)]).collect();
    let mut right = vec![0.0; size];
    right[0] = 50_001.0;
    let x = solve(size, &entries, &right)?;
    assert!((x[0] - 1.0).abs() < 1e-12 && (x[size - 1] - 0.5).abs() < 1e-12, "{} {}", x[0], x[size - 1]);
    Ok(())
}

/// The products of the first equation are smaller than those of the second one by 108 decades. It has
/// to hold all the same: x0 is not 0.
#[test]
fn a_tiny_equation_beside_a_huge_one_is_solved() -> Result<()> {
    let entries = [(0, 0, -8.870888909954163e-30), (1, 1, -1.2079841908659163e53), (1, 0, 1.1929480746724112e-26), (0, 1, -3.7605685375184208e-56)];
    let x = solve(2, &entries, &[0.0, 1.1395299120090878e40])?;
    // From exact fractions.
    for (x, expected) in x.iter().zip([3.998994866650918e-40, -9.43331808996806e-14]) {
        assert!((x / expected - 1.0).abs() < 1e-11, "{x} is not {expected}");
    }
    Ok(())
}

/// The rounding of the other equations keeps an unknown that is exactly 0 from getting there by corrections.
/// The entries of 0 matter: they change the order of the elimination.
#[test]
fn unknowns_that_are_exactly_0_are_solved() -> Result<()> {
    let entries = [(0, 0, 7.6), (0, 1, -4.8), (0, 2, 2.4), (1, 1, 2.8), (1, 2, 0.0), (2, 2, 5.3), (2, 0, -4.8)];
    assert_eq!(solve(3, &entries, &[1.0, 0.0, 0.0])?[1], 0.0);
    let entries = [
        (0, 0, 9.0),
        (0, 1, 4.4),
        (0, 2, -3.6),
        (1, 1, 5.3),
        (1, 3, 1.0),
        (2, 2, 1.5),
        (2, 0, -2.7),
        (2, 1, 2.7),
        (3, 3, 6.1),
        (3, 2, 0.0),
        (4, 4, 1.6),
        (4, 3, -3.2),
    ];
    assert_eq!(solve(5, &entries, &[0.0, 1.0, 0.0, 0.0, 0.0])?[3..], [0.0, 0.0]);
    Ok(())
}

/// Refinement corrects a wrong unknown and wrong factors, and gives up on hopeless ones.
#[test]
fn errors_are_corrected_or_refused() -> Result<()> {
    let entries = |change: f64| [(0, 0, 3.0 * change), (0, 1, 1.0), (1, 0, 1.0), (1, 1, 2.0), (1, 2, 1.0), (2, 1, 1.0), (2, 2, 5.0)];
    let matrix = SparseMatrix::from_entries(3, &entries(1.0))?;
    let injections = (0u32..3).map(|row| Injection { rows: [Some(row), None], value: Wide::new(1.0) }).collect();
    let system = System { size: 3, nets: 3, terms: matrix.terms.clone(), injections };
    let good = factor(&matrix)?;
    let expected = refine(&system, &good.lu, vec![Wide::ZERO; 3]).expect("the system is well-conditioned");
    let same = |x: &[Wide<f64>]| x.iter().zip(&expected).all(|(a, b)| (a.minus(*b)).hi.abs() <= 1e-13);

    let mut spoiled = expected.clone();
    spoiled[1].hi *= 1.0 + 1e-9;
    assert_eq!(system.balance(&spoiled).worst(3), Some(1));
    assert!(same(&refine(&system, &good.lu, spoiled).expect("one more correction is enough")));
    let near = factor(&SparseMatrix::from_entries(3, &entries(1.1))?)?;
    assert!(same(&refine(&system, &near.lu, vec![Wide::ZERO; 3]).expect("the corrections shrink fast enough")));
    let far = factor(&SparseMatrix::from_entries(3, &entries(9.0))?)?;
    let failure = refine(&system, &far.lu, vec![Wide::ZERO; 3]);
    assert_eq!(failure, Err(Failure::IllConditioned { unknown: 0, movement: None }));
    Ok(())
}

#[test]
fn a_nan_is_never_balanced() {
    let balance = Balance { rest: vec![0.0, f64::NAN, -f64::NAN], currents: vec![1.0; 3], products: vec![1.0; 3] };
    assert!(balance.worst(3).is_some());
    let balance = Balance { rest: vec![1e-12, 1e-28], currents: vec![1.0, 0.0], products: vec![1.0, 0.0] };
    assert_eq!(balance.worst(2), None);
    assert_eq!(balance.worst(1), Some(1), "the noise of the nets does not excuse a branch");
    let balance = Balance { rest: vec![1.1e-12, 0.0], currents: vec![1.0, 0.0], products: vec![1.0, 0.0] };
    assert_eq!(balance.worst(2), Some(0));
    let balance = Balance { rest: vec![0.0, 0.0], currents: vec![0.0; 2], products: vec![0.0; 2] };
    assert_eq!(balance.worst(1), None);
}

/// The estimate of the largest movement when each equation has a flow of 1, all limits are 1 and nothing
/// is left out: the largest sum of magnitudes in a row of the inverse.
fn inverse_norm<T: Scalar>(rows: &[[T; 3]; 3]) -> f64 {
    let entries: Vec<_> = (0..9).map(|index| (index / 3, index % 3, rows[index / 3][index % 3])).collect();
    let factors = factor(&SparseMatrix::from_entries(3, &entries).expect("the entries are valid")).expect("the matrix is regular");
    let flows: Vec<_> = (0u32..3).map(|row| ([Some(row), None], 1.0)).collect();
    largest_movement(&factors.lu, &flows, &[1.0; 3]).0 / ROUNDING
}

/// Matrices for which each part of the search is needed.
#[test]
fn the_movement_estimate_finds_hidden_directions() {
    // The gradient of a complex matrix needs the conjugate signs; without them this gives 0.48.
    let c = |re: i32, im: i32| Complex { re: re.into(), im: im.into() };
    let norm = inverse_norm(&[[c(-1, -1), c(-2, 3), c(0, -2)], [c(3, 2), c(0, 2), c(2, 3)], [c(1, 0), c(-2, -2), c(1, 0)]]);
    assert!((norm - 2.018_570_852_481_647_5).abs() < 1e-12, "{norm}");
    // The inverse is 2 beside [[1001, -1000], [-1000, 1001]]. The search starts from equal parts of all
    // unknowns, which cancel there, and stops at the first one. Only the second vector finds 2001.
    let (large, small) = (1001.0 / 2001.0, 1000.0 / 2001.0);
    let norm = inverse_norm(&[[0.5, 0.0, 0.0], [0.0, large, small], [0.0, small, large]]);
    assert!((2001.0 / 3.0..2002.0).contains(&norm), "{norm}");
}

/// Entries at about a third of the places, small whole numbers, and a permuted diagonal so that most
/// matrices are regular although many diagonal entries are 0.
fn matrices() -> impl Strategy<Value = (usize, Vec<(usize, usize, Complex)>)> {
    (1usize..40, any::<u64>()).prop_flat_map(|(size, _)| {
        let entry = (0..size, 0..size, -9i32..=9, -9i32..=9);
        (Just(size), prop::collection::vec(entry, 0..4 * size), Just((0..size).collect::<Vec<_>>()).prop_shuffle()).prop_map(
            |(size, entries, order)| {
                let entries = entries.into_iter().map(|(row, column, re, im)| (row, column, Complex { re: re.into(), im: im.into() }));
                let diagonal = order.into_iter().enumerate().map(|(row, column)| (row, column, Complex { re: 12.0, im: -7.0 }));
                (size, entries.chain(diagonal).collect())
            },
        )
    })
}

/// Entries and right sides from 1e-60 to 1e60, with the diagonal filled.
fn scattered() -> impl Strategy<Value = (usize, Vec<(usize, usize, f64)>, Vec<f64>)> {
    let value = || (-9.0f64..9.0, -60i32..60).prop_map(|(digits, decade)| digits * 10f64.powi(decade));
    (2usize..5).prop_flat_map(move |size| {
        let others = prop::collection::vec((0..size, 0..size, value()), 0..2 * size);
        (others, prop::collection::vec(value(), size), prop::collection::vec(value(), size)).prop_map(move |(others, diagonal, right)| {
            let diagonal = diagonal.into_iter().enumerate().map(|(row, value)| (row, row, value));
            (size, others.into_iter().chain(diagonal).collect(), right)
        })
    })
}

fn table(size: usize, entries: &[(usize, usize, Complex)]) -> Vec<Vec<Complex>> {
    let mut table = vec![vec![Complex::ZERO; size]; size];
    for &(row, column, value) in entries {
        table[row][column] = table[row][column].plus(value);
    }
    table
}

proptest! {
    /// Against dense elimination with full pivoting, for complex matrices and for their real parts.
    #[test]
    fn sparse_solutions_match_dense_ones((size, entries) in matrices()) {
        let right: Vec<_> = (0..size).map(|row| Complex { re: 1.0 + row as f64, im: -1.0 }).collect();
        let real: Vec<_> = entries.iter().map(|&(row, column, value)| (row, column, value.re)).collect();
        let only_real: Vec<_> = real.iter().map(|&(row, column, value)| (row, column, Complex::real(value))).collect();
        let largest = |x: &[Complex]| x.iter().map(|x| x.magnitude()).fold(0.0, f64::max);

        let mut cases = vec![(table(size, &entries), solve(size, &entries, &right))];
        let real_right: Vec<_> = right.iter().map(|value| value.re).collect();
        let real_answer = solve(size, &real, &real_right).map(|x| x.into_iter().map(Complex::real).collect::<Vec<_>>());
        cases.push((table(size, &only_real), real_answer));
        for (index, (table, answer)) in cases.into_iter().enumerate() {
            let right = right.iter().map(|value| if index == 0 { *value } else { Complex::real(value.re) }).collect();
            // A random matrix can be singular; an answer near 1e9 means that it nearly is.
            let Some(expected) = dense(table, right).filter(|x| largest(x) < 1e6) else { continue };
            let answer = answer.expect("a regular matrix must be solved");
            for (x, expected) in answer.iter().zip(&expected) {
                prop_assert!(x.minus(*expected).magnitude() <= 1e-9 * largest(&answer).max(1e-3));
            }
        }
        prop_assert_eq!(solve(size, &entries, &right), solve(size, &entries, &right));
    }

    /// Entries over many decades: every equation of an answer holds to 1e-12 of its own products.
    #[test]
    fn every_equation_of_an_answer_holds((size, entries, right) in scattered()) {
        if let Ok(x) = solve(size, &entries, &right) {
            let mut rest: Vec<_> = right.iter().map(|value| Wide::new(-value)).collect();
            let mut products: Vec<_> = right.iter().map(|value| value.abs()).collect();
            for (row, column, value) in entries {
                let product = value.times_wide(Wide::new(x[column]));
                rest[row] = rest[row].plus(product);
                products[row] += product.hi.abs();
            }
            for (rest, products) in rest.iter().zip(products) {
                prop_assert!(rest.hi.abs() <= 1.001e-12 * products, "{} is left of {products}", rest.hi);
            }
        }
    }

    /// The transposed solve, which only the sensitivity uses.
    #[test]
    fn transposed_solutions_fulfil_the_transposed_equations((size, entries) in matrices()) {
        let matrix = SparseMatrix::from_entries(size, &entries).expect("the entries are valid");
        let right: Vec<_> = (0..size).map(|row| Complex { re: 1.0, im: row as f64 }).collect();
        if let Ok(factors) = factor(&matrix) {
            let y = factors.lu.solve_transposed(right.clone());
            let size = y.iter().map(|y| y.magnitude()).fold(1.0, f64::max);
            let mut rest = right;
            for (row, column, value) in entries {
                rest[column] = rest[column].minus(value.times(y[row]));
            }
            prop_assert!(rest.iter().all(|rest| rest.magnitude() <= 1e-9 * size));
        }
    }

    /// The estimate is never above the largest movement, computed one unknown at a time, and seldom far
    /// below it.
    #[test]
    fn the_movement_estimate_is_a_close_lower_bound((size, entries) in matrices()) {
        let matrix = SparseMatrix::from_entries(size, &entries).expect("the entries are valid");
        if let Ok(factors) = factor(&matrix) {
            let flows: Vec<_> = (0..size as u32).map(|row| ([Some(row), (row > 0).then(|| row - 1)], 1.0 + f64::from(row))).collect();
            let limits: Vec<_> = (0..size).map(|unknown| 1.0 + unknown as f64).collect();
            let mut movements = vec![0.0; size];
            for ([plus, minus], size) in &flows {
                let mut right = vec![Complex::ZERO; movements.len()];
                for (row, sign) in [(plus, *size), (minus, -size)] {
                    if let Some(row) = row {
                        right[*row as usize] = Complex::real(sign);
                    }
                }
                for (movement, x) in movements.iter_mut().zip(factors.lu.solve(right)) {
                    *movement += ROUNDING * x.magnitude();
                }
            }
            let exact = movements.iter().zip(&limits).map(|(movement, limit)| movement / limit).fold(0.0, f64::max);
            let (estimate, unknown) = largest_movement(&factors.lu, &flows, &limits);
            prop_assert!(estimate <= exact * (1.0 + 1e-6) && estimate >= exact / 10.0, "{estimate:e} for {exact:e}");
            prop_assert!(unknown < size);
        }
    }
}
