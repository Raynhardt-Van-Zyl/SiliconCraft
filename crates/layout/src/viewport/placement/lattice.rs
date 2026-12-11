//! Exact feasibility of a parallel array block within a closed offset window.

use super::{IndexBlock, IndexRange, WidePoint, WideRect};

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
        (min <= max).then_some(Self { column_step, row_step, min, max })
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
    use proptest::prelude::*;
    use siliconcraft_database::ArraySpec;
    use siliconcraft_geometry::Point;

    use super::*;

    proptest! {
        #[test]
        fn block_pruning_matches_enumerated_parallel_offsets(
            (dx, dy) in (-9i64..=9, -9i64..=9),
            (column_first, column_count, column_step) in (0u32..12, 1u32..9, -40i64..=40),
            (row_first, row_count, row_step) in (0u32..12, 1u32..9, -40i64..=40),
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
            let bounds = WideRect { min: [x, y], max: [x + width, y + height] };
            let expected = (block.columns.first..=block.columns.last).any(|column| {
                (block.rows.first..=block.rows.last).any(|row| {
                    let offset = i128::from(column_step) * i128::from(column) + i128::from(row_step) * i128::from(row);
                    let (x_at, y_at) = (i128::from(dx) * offset, i128::from(dy) * offset);
                    (x..=x + width).contains(&x_at) && (y..=y + height).contains(&y_at)
                })
            });
            prop_assert_eq!(block.restrict(array, bounds).is_some_and(|(block, window)| window.intersects(block, array)), expected);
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
