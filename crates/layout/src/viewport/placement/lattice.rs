//! Exact feasibility of a parallel array block within a closed offset window.

use super::{EquivalentIndices, IndexBlock, IndexRange, WidePoint, WideRect};

#[derive(Debug, Clone, Copy)]
pub(in crate::viewport) struct CollinearWindow {
    column_step: i128,
    row_step: i128,
    min: i128,
    max: i128,
}

impl CollinearWindow {
    /// Call with at least one nonzero pitch and bounds already clipped to the offset envelope.
    pub(super) fn new(column: WidePoint, row: WidePoint, bounds: WideRect) -> Option<Self> {
        let direction = if column == [0; 2] { row } else { column };
        let divisor = gcd(direction[0].abs(), direction[1].abs());
        let direction = direction.map(|component| component / divisor);
        let axis = usize::from(direction[0] == 0);
        // The direction is primitive, so any collinear integer vector is an integer multiple.
        let (column_step, row_step) = (column[axis] / direction[axis], row[axis] / direction[axis]);

        let (mut min, mut max) = (i128::MIN, i128::MAX);
        for (axis, step) in direction.into_iter().enumerate() {
            if step == 0 {
                if bounds.min[axis] > 0 || bounds.max[axis] < 0 {
                    return None;
                }
                continue;
            }
            let (lo, hi, divisor) = if step > 0 { (bounds.min[axis], bounds.max[axis], step) } else { (-bounds.max[axis], -bounds.min[axis], -step) };
            min = min.max(ceil_div(lo, divisor));
            max = max.min(hi.div_euclid(divisor));
        }
        // Each integer in the normalized interval corresponds to one lattice offset.
        let spacing = gcd(column_step.abs(), row_step.abs());
        let min = ceil_div(min, spacing);
        let max = max.div_euclid(spacing);
        (min <= max).then_some(Self { column_step: column_step / spacing, row_step: row_step / spacing, min, max })
    }

    /// Find disjoint index blocks holding one representative of each offset when both pitches
    /// move and the array is large enough for repeated offsets.
    pub(super) fn representatives(self, block: IndexBlock) -> Option<([IndexBlock; 2], EquivalentIndices)> {
        let a = u32::try_from(self.column_step.abs()).ok()?;
        let b = u32::try_from(self.row_step.abs()).ok()?;
        let row_span = block.rows.last - block.rows.first;
        if a == 0 || b == 0 || a > row_span || b > block.columns.last - block.columns.first {
            return None;
        }

        // After reversing negative pitches, equal offsets differ by a multiple of (b, -a),
        // because a and b are coprime. The minimum column has no predecessor at (c-b, r+a).
        // Take the first b columns and, beside them, the final a rows of the remaining columns.
        let reverse_columns = self.column_step < 0;
        let reverse_rows = self.row_step < 0;
        let [leading, trailing_columns] = block.columns.split_prefix(b, reverse_columns);
        let [_, trailing_rows] = block.rows.split_prefix(row_span - a + 1, reverse_rows);
        let representatives = [IndexBlock { columns: leading, ..block }, IndexBlock { columns: trailing_columns, rows: trailing_rows }];
        let column_step = if reverse_columns { -i64::from(b) } else { i64::from(b) };
        let row_step = if reverse_rows { i64::from(a) } else { -i64::from(a) };
        Some((representatives, EquivalentIndices { block, column_step, row_step }))
    }

    pub(super) fn intersects(self, block: IndexBlock) -> bool {
        // Start at the block's minimum displacement, reversing any negative pitch.
        let start = |range: IndexRange, step: i128| i128::from(if step < 0 { range.last } else { range.first }) * step;
        let base = start(block.columns, self.column_step) + start(block.rows, self.row_step);
        let (min, max) = (self.min - base, self.max - base);
        let (a, b) = (self.column_step.abs(), self.row_step.abs());
        let columns = i128::from(block.columns.last - block.columns.first) + 1;
        let rows = i128::from(block.rows.last - block.rows.first) + 1;
        let last = a * (columns - 1) + b * (rows - 1);
        if min > last || max < 0 {
            return false;
        }
        if min <= 0 || max >= last {
            return true;
        }
        pairs_at_most(max, a, b, columns, rows) > pairs_at_most(min - 1, a, b, columns, rows)
    }
}

fn gcd(mut a: i128, mut b: i128) -> i128 {
    while b != 0 {
        (a, b) = (b, a % b);
    }
    a
}

pub(super) fn ceil_div(value: i128, divisor: i128) -> i128 {
    value.div_euclid(divisor) + i128::from(value.rem_euclid(divisor) != 0)
}

/// Count `(x, y)` in the finite block with `a*x + b*y <= limit`. Inputs are nonnegative,
/// with at least one positive step. Each count is bounded by the product of two u32 lengths.
fn pairs_at_most(limit: i128, a: i128, b: i128, columns: i128, rows: i128) -> i128 {
    if a == 0 {
        return columns * (limit / b + 1).min(rows);
    }
    if b == 0 {
        return rows * (limit / a + 1).min(columns);
    }
    let nonempty = (limit / a + 1).min(columns);
    let full = ((limit - b * (rows - 1)).div_euclid(a) + 1).clamp(0, nonempty);
    let partial = nonempty - full;
    // Visit the partial columns in reverse so the numerator increases from a nonnegative base.
    let base = limit - a * (nonempty - 1);
    full * rows + partial + floor_sum(partial, b, a, base)
}

/// Sum `floor((step * i + base) / divisor)` for `0 <= i < count` by Euclidean reduction.
/// The count never increases, and the largest reduced product is bounded by a u32 length
/// times an i64 pitch magnitude. The factored-out nonnegative terms are bounded by the sum.
fn floor_sum(mut count: i128, mut divisor: i128, mut step: i128, mut base: i128) -> i128 {
    let mut sum = 0;
    loop {
        sum += count * (count - 1) / 2 * (step / divisor) + count * (base / divisor);
        step %= divisor;
        base %= divisor;
        let next = step * count + base;
        if next < divisor {
            return sum;
        }
        (count, base) = (next / divisor, next % divisor);
        std::mem::swap(&mut step, &mut divisor);
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;

    use proptest::prelude::*;
    use siliconcraft_database::ArraySpec;
    use siliconcraft_geometry::Point;

    use super::*;

    fn indices(block: IndexBlock) -> impl Iterator<Item = (u32, u32)> {
        (block.columns.first..=block.columns.last).flat_map(move |column| (block.rows.first..=block.rows.last).map(move |row| (column, row)))
    }

    proptest! {
        #[test]
        fn block_pruning_matches_enumerated_parallel_offsets(
            (dx, dy) in (-9i64..=9, -9i64..=9),
            (column_first, column_count, column_step) in (0u32..12, 1u32..9, -12i64..=12),
            (row_first, row_count, row_step) in (0u32..12, 1u32..9, -12i64..=12),
            (x, y, width, height) in (-500i128..=500, -500i128..=500, 0i128..=100, 0i128..=100),
        ) {
            let block = IndexBlock {
                columns: IndexRange { first: column_first, last: column_first + column_count - 1 },
                rows: IndexRange { first: row_first, last: row_first + row_count - 1 },
            };
            let array = ArraySpec {
                columns: block.columns.last + 1,
                rows: block.rows.last + 1,
                column_pitch: Point { x: column_step * dx, y: column_step * dy },
                row_pitch: Point { x: row_step * dx, y: row_step * dy },
            };
            let offset = |(column, row)| {
                let offset = i128::from(column_step) * i128::from(column) + i128::from(row_step) * i128::from(row);
                [i128::from(dx) * offset, i128::from(dy) * offset]
            };
            let bounds = WideRect { min: [x, y], max: [x + width, y + height] };
            let expected = indices(block).map(offset).any(|[x_at, y_at]| (x..=x + width).contains(&x_at) && (y..=y + height).contains(&y_at));
            prop_assert_eq!(block.restrict(array, bounds).is_some_and(|(block, window)| window.intersects(block, array)), expected);

            let Some((_, full)) = block.restrict(array, block.envelope(array)) else {
                return Err(TestCaseError::fail("the offset envelope must be feasible"));
            };
            if let Some((representatives, equivalents)) = full.representatives(block) {
                let mut distinct = BTreeSet::new();
                let mut expanded = BTreeSet::new();
                for representative in representatives.into_iter().flat_map(indices) {
                    prop_assert!(distinct.insert(offset(representative)));
                    let mut next = Some(representative);
                    while let Some(index) = next {
                        prop_assert_eq!(offset(index), offset(representative));
                        prop_assert!(expanded.insert(index));
                        next = equivalents.next(index);
                    }
                }
                prop_assert_eq!(expanded, indices(block).collect::<BTreeSet<_>>());
            } else if array.column_pitch != Point::default() && array.row_pitch != Point::default() {
                prop_assert_eq!(indices(block).map(offset).collect::<BTreeSet<_>>().len(), indices(block).count());
            }
        }

        #[test]
        fn finite_count_matches_direct_index_pairs(
            (a, b, limit) in (0i128..500, 0i128..500, 0i128..12_000),
            (columns, rows) in (1i128..=20, 1i128..=20),
        ) {
            prop_assume!(a > 0 || b > 0);
            let expected = (0..columns).flat_map(|x| (0..rows).map(move |y| a * x + b * y)).filter(|&offset| offset <= limit).count() as i128;
            prop_assert_eq!(pairs_at_most(limit, a, b, columns, rows), expected);
        }
    }
}
