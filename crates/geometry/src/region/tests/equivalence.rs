//! The merge and the booleans against the implementation that looks at every crossing in every slab.

use proptest::sample::select;

use super::*;

/// Positions that keep the order of 0 to 16 and include the ends of the coordinate range.
const FAR: [Coord; 17] = [
    Coord::MIN,
    Coord::MIN + 1,
    Coord::MIN + 2,
    Coord::MIN / 2,
    -1_000_000_007,
    -3,
    -2,
    -1,
    0,
    1,
    2,
    3,
    1 << 40,
    Coord::MAX / 2 + 1,
    Coord::MAX - 2,
    Coord::MAX - 1,
    Coord::MAX,
];

/// Rectangles on a small grid, so that they overlap, touch, repeat and share heights a lot. Wide and
/// tall ones are as likely as small ones, and some have no area.
fn crowded(most: usize) -> impl Strategy<Value = Vec<Rect>> {
    let near = |position: i64, length: i64| (position, (position + length).min(16));
    let span = prop_oneof![
        (0i64..=16, 0i64..=16).prop_map(|(a, b)| (a.min(b), a.max(b))),
        (0i64..16, 1i64..=3).prop_map(move |(position, length)| near(position, length)),
        (0i64..=2, 14i64..=16),
    ];
    let shape = (span.clone(), span).prop_map(|((left, right), (bottom, top))| rect(left, bottom, right, top));
    // Some of the shapes come again, in another place of the order.
    (prop::collection::vec(shape, 0..most), prop::collection::vec(any::<prop::sample::Index>(), 0..4), any::<bool>()).prop_map(
        |(mut shapes, again, far)| {
            if !shapes.is_empty() {
                let copies: Vec<_> = again.iter().map(|index| *index.get(&shapes)).collect();
                shapes.splice(0..0, copies);
            }
            if far {
                for shape in &mut shapes {
                    *shape = rect(at(shape.min.x), at(shape.min.y), at(shape.max.x), at(shape.max.y));
                }
            }
            shapes
        },
    )
}

fn at(position: Coord) -> Coord {
    FAR[position as usize]
}

fn with_area(shapes: &[Rect]) -> Vec<Rect> {
    shapes.iter().copied().filter(|shape| shape.min.x < shape.max.x && shape.min.y < shape.max.y).collect()
}

type Select = fn(bool, bool) -> bool;
const OPERATIONS: [Select; 6] = [|a, b| a || b, |a, b| a && b, |a, b| a && !b, |a, b| a ^ b, |a, b| b && !a, |a, _| a];

proptest! {
    #![proptest_config(ProptestConfig::with_cases(2_000))]

    #[test]
    fn merging_gives_what_visiting_every_crossing_gives(shapes in crowded(40)) {
        let expected = reference::sweep("test", usize::MAX, &with_area(&shapes), &[], |covered, _| covered)?;
        prop_assert_eq!(Region::from_rectangles(shapes)?.rectangles, expected);
    }

    #[test]
    fn booleans_give_what_visiting_every_crossing_gives(left in crowded(24), right in crowded(24)) {
        let (left, right) = (with_area(&left), with_area(&right));
        let (a, b) = (Region::from_rectangles(left.clone())?, Region::from_rectangles(right.clone())?);
        for operation in OPERATIONS {
            let expected = reference::sweep("test", usize::MAX, &left, &right, operation)?;
            prop_assert_eq!(&combine("test", usize::MAX, &a.rectangles, &b.rectangles, operation)?, &expected);
        }
        // The results are regions as well, with parts that meet at corners and share heights.
        let (either, one) = (union(&a, &b)?, xor(&a, &b)?);
        for (a, b) in [(&either, &one), (&one, &a), (&b, &one), (&one, &one)] {
            for operation in OPERATIONS {
                let expected = reference::sweep("test", usize::MAX, &a.rectangles, &b.rectangles, operation)?;
                prop_assert_eq!(&combine("test", usize::MAX, &a.rectangles, &b.rectangles, operation)?, &expected);
            }
        }
    }

    #[test]
    fn the_limit_refuses_the_same_results(shapes in crowded(16), more in crowded(16), limit in 0usize..24, operation in select(&OPERATIONS[..])) {
        let shapes = with_area(&shapes);
        let expected = reference::sweep("test", limit, &shapes, &[], |covered, _| covered);
        prop_assert_eq!(merge("test", limit, shapes.clone()).map(|region| region.rectangles), expected);
        let (a, b) = (Region::from_rectangles(shapes)?, Region::from_rectangles(with_area(&more))?);
        let expected = reference::sweep("test", limit, &a.rectangles, &b.rectangles, operation);
        prop_assert_eq!(combine("test", limit, &a.rectangles, &b.rectangles, operation), expected);
    }

    #[test]
    fn coverage_changes_match_a_count_for_every_cell(
        cells in 1usize..20,
        actions in prop::collection::vec((any::<(prop::sample::Index, prop::sample::Index)>(), any::<prop::sample::Index>(), 0u8..5), 1..60),
    ) {
        let mut coverage = Coverage::new(cells);
        let mut counts = vec![0; cells];
        let mut laid = Vec::new();
        for ((a, b), which, action) in actions {
            let covered: Vec<_> = counts.iter().map(|&count| count > 0).collect();
            // Lifting is less likely than laying, so that many intervals lie on top of each other.
            let changed = if action < 2 && !laid.is_empty() {
                let (from, to) = laid.swap_remove(which.index(laid.len()));
                counts[from..to].iter_mut().for_each(|count| *count -= 1);
                coverage.lift(from, to).to_vec()
            } else {
                let (from, to) = (a.index(cells), b.index(cells));
                let (from, to) = (from.min(to), from.max(to) + 1);
                counts[from..to].iter_mut().for_each(|count| *count += 1);
                laid.push((from, to));
                coverage.lay(from, to).to_vec()
            };
            prop_assert!(changed.windows(2).all(|pair| pair[0].1 < pair[1].0), "{changed:?} is in order without contacts");
            let listed: Vec<_> = (0..cells).map(|cell| changed.iter().any(|&(from, to)| from <= cell && cell < to)).collect();
            let expected: Vec<_> = counts.iter().zip(covered).map(|(&count, before)| (count > 0) != before).collect();
            prop_assert_eq!(listed, expected);
        }
    }
}
