use std::collections::BTreeSet;

use proptest::prelude::*;

use super::super::{difference, intersection, union};
use super::*;

const SQUARE: CornerStyle = CornerStyle::Square;

fn rect(left: Coord, bottom: Coord, right: Coord, top: Coord) -> Rect {
    Rect { min: Point { x: left, y: bottom }, max: Point { x: right, y: top } }
}

fn region(rectangles: &[Rect]) -> Result<Region> {
    Region::from_rectangles(rectangles.to_vec())
}

/// Size the rectangles, and check that exchanging x and y exchanges the answer.
fn sized(rectangles: &[Rect], delta: Coord) -> Result<Vec<Rect>> {
    let result = size(&region(rectangles)?, delta, SQUARE)?;
    let turned = size(&region(&transposed(rectangles))?, delta, SQUARE)?;
    assert_eq!(region(&transposed(turned.rectangles()))?, result);
    Ok(result.rectangles().to_vec())
}

#[test]
fn every_side_moves_by_delta() -> Result<()> {
    assert_eq!(sized(&[rect(0, 0, 10, 4)], 3)?, [rect(-3, -3, 13, 7)]);
    assert_eq!(sized(&[rect(0, 0, 10, 8)], -3)?, [rect(3, 3, 7, 5)]);
    let ell = [rect(0, 0, 10, 4), rect(0, 4, 4, 10)];
    assert_eq!(sized(&ell, 1)?, [rect(-1, -1, 11, 5), rect(-1, 5, 5, 11)]);
    assert_eq!(sized(&ell, -1)?, [rect(1, 1, 9, 3), rect(1, 3, 3, 9)]);
    assert_eq!(sized(&ell, 0)?, ell);
    Ok(())
}

#[test]
fn a_gap_of_twice_delta_closes_and_a_wider_one_stays_open() -> Result<()> {
    let left = rect(0, 0, 4, 4);
    assert_eq!(sized(&[left, rect(10, 0, 14, 4)], 3)?, [rect(-3, -3, 17, 7)]);
    assert_eq!(sized(&[left, rect(11, 0, 15, 4)], 3)?, [rect(-3, -3, 7, 7), rect(8, -3, 18, 7)]);
    // Corner to corner, the grown squares touch at one point.
    assert_eq!(sized(&[left, rect(10, 10, 14, 14)], 3)?, [rect(-3, -3, 7, 7), rect(7, 7, 17, 17)]);

    // A frame around a 6 x 20 hole.
    let hole = rect(4, 4, 10, 24);
    let frame = difference(&region(&[rect(0, 0, 14, 28)])?, &region(&[hole])?)?;
    assert_eq!(size(&frame, 3, SQUARE)?, region(&[rect(-3, -3, 17, 31)])?);
    assert_eq!(size(&frame, 2, SQUARE)?, difference(&region(&[rect(-2, -2, 16, 30)])?, &region(&[rect(6, 6, 8, 22)])?)?);
    Ok(())
}

#[test]
fn a_part_of_twice_delta_vanishes_and_a_wider_one_leaves_a_sliver() -> Result<()> {
    assert_eq!(sized(&[rect(0, 0, 6, 100)], -3)?, []);
    assert_eq!(sized(&[rect(0, 0, 7, 100)], -3)?, [rect(3, 3, 4, 97)]);
    // A bar exactly 6 wide between two pads vanishes and leaves the pads apart.
    let pads = [rect(0, 0, 10, 10), rect(20, 0, 30, 10)];
    assert_eq!(sized(&[pads[0], rect(10, 2, 20, 8), pads[1]], -3)?, [rect(3, 3, 7, 7), rect(23, 3, 27, 7)]);
    // Squares that overlap in a 2 x 2 corner are only joined by a neck of width 2.
    assert_eq!(sized(&[rect(0, 0, 10, 10), rect(8, 8, 18, 18)], -1)?, [rect(1, 1, 9, 9), rect(9, 9, 17, 17)]);
    // Squares that touch at a corner have no neck at all.
    assert_eq!(sized(&[rect(0, 0, 4, 4), rect(4, 4, 8, 8)], -1)?, [rect(1, 1, 3, 3), rect(5, 5, 7, 7)]);
    Ok(())
}

#[test]
fn sloped_and_curved_corners_are_refused_with_the_reason() -> Result<()> {
    let square = region(&[rect(0, 0, 4, 4)])?;
    for (corners, word) in [(CornerStyle::Octagonal, "45-degree"), (CornerStyle::Round, "curved")] {
        for delta in [-1, 0, 1] {
            let refusal = size(&square, delta, corners);
            assert!(matches!(&refusal, Err(Refusal::Unsupported { what: WHAT, reason }) if reason.contains(word)), "{refusal:?}");
        }
    }
    Ok(())
}

#[test]
fn growing_past_the_coordinate_range_is_refused() -> Result<()> {
    let (lo, hi) = (Coord::MIN, Coord::MAX);
    assert_eq!(sized(&[rect(lo + 5, lo + 5, hi - 5, hi - 5)], 5)?, [rect(lo, lo, hi, hi)]);
    assert_eq!(sized(&[rect(-1, -1, 0, 0)], hi)?, [rect(lo, lo, hi, hi)]);
    for edge in [rect(lo + 4, 0, 9, 9), rect(0, lo + 4, 9, 9), rect(0, 0, hi - 4, 9), rect(0, 0, 9, hi - 4)] {
        assert!(sized(&[edge], 4).is_ok(), "{edge:?}");
        // A second island far from the limit does not hide the overflow.
        assert_eq!(size(&region(&[edge, rect(100, 100, 101, 101)])?, 5, SQUARE), Err(Refusal::overflow(WHAT)), "{edge:?}");
    }
    assert_eq!(sized(&[], hi)?, []);
    Ok(())
}

#[test]
fn shrinking_is_exact_at_the_coordinate_limits() -> Result<()> {
    let (lo, hi) = (Coord::MIN, Coord::MAX);
    let whole = rect(lo, lo, hi, hi);
    assert_eq!(sized(&[whole], -1)?, [rect(lo + 1, lo + 1, hi - 1, hi - 1)]);
    // The whole range is 2^64 - 1 wide, which is one more than twice the largest coordinate.
    assert_eq!(sized(&[whole], -hi)?, [rect(-1, -1, 0, 0)]);
    assert_eq!(sized(&[whole], lo)?, []);
    assert_eq!(sized(&[rect(lo, lo, lo + 3, hi)], -1)?, [rect(lo + 1, lo + 1, lo + 2, hi - 1)]);
    Ok(())
}

/// Thousands of islands that all overlap once grown still give one rectangle.
#[test]
fn many_islands_merge_into_one() -> Result<()> {
    let contacts: Vec<_> = (0..60).flat_map(|x| (0..60).map(move |y| rect(x * 10, y * 10, x * 10 + 4 + x % 3, y * 10 + 4 + y % 3))).collect();
    assert_eq!(size(&region(&contacts)?, 1_000_000, SQUARE)?.rectangles().len(), 1);
    assert_eq!(size(&region(&contacts)?, 3, SQUARE)?.rectangles().len(), 1);
    assert_eq!(size(&region(&contacts)?, 1, SQUARE)?.rectangles().len(), 3_600);
    Ok(())
}

type Cell = (Coord, Coord);

fn rectangles() -> impl Strategy<Value = Vec<Rect>> {
    prop::collection::vec((0i64..16, 0i64..16, 1i64..=9, 1i64..=9), 0..12)
        .prop_map(|parts| parts.into_iter().map(|(x, y, width, height)| rect(x, y, x + width, y + height)).collect())
}

fn cells(region: &Region) -> BTreeSet<Cell> {
    region.rectangles().iter().flat_map(|part| (part.min.x..part.max.x).flat_map(move |x| (part.min.y..part.max.y).map(move |y| (x, y)))).collect()
}

/// The unit cells whose centres are within `delta` of `cell` along both axes.
fn around((x, y): Cell, delta: Coord) -> impl Iterator<Item = Cell> {
    (x - delta..=x + delta).flat_map(move |x| (y - delta..=y + delta).map(move |y| (x, y)))
}

fn contains(outer: &Region, inner: &Region) -> Result<bool> {
    Ok(difference(inner, outer)?.is_empty())
}

proptest! {
    #[test]
    fn sizing_matches_an_independent_cell_model(parts in rectangles(), delta in 0i64..=5) {
        let original = region(&parts)?;
        let covered: BTreeSet<Cell> =
            (0..25).flat_map(|x| (0..25).map(move |y| (x, y))).filter(|&(x, y)| parts.iter().any(|part| part.min.x <= x && x < part.max.x && part.min.y <= y && y < part.max.y)).collect();
        let grown = size(&original, delta, SQUARE)?;
        prop_assert_eq!(cells(&grown), covered.iter().flat_map(|&cell| around(cell, delta)).collect::<BTreeSet<_>>());
        let shrunk = size(&original, -delta, SQUARE)?;
        let left = covered.iter().copied().filter(|&cell| around(cell, delta).all(|cell| covered.contains(&cell)));
        prop_assert_eq!(cells(&shrunk), left.collect::<BTreeSet<_>>());
        // Both results are canonical regions.
        prop_assert_eq!(&region(grown.rectangles())?, &grown);
        prop_assert_eq!(&region(shrunk.rectangles())?, &shrunk);
    }

    #[test]
    fn sizing_identities(parts in rectangles(), more in rectangles(), a in 0i64..=4, b in 0i64..=4) {
        let original = region(&parts)?;
        let sized = |region: &Region, delta| size(region, delta, SQUARE);
        // Growing in two steps is growing once, and the same for shrinking.
        prop_assert_eq!(sized(&sized(&original, a)?, b)?, sized(&original, a + b)?);
        prop_assert_eq!(sized(&sized(&original, -a)?, -b)?, sized(&original, -a - b)?);
        // Closing never loses area, and opening never adds any.
        prop_assert!(contains(&sized(&sized(&original, a)?, -a)?, &original)?);
        prop_assert!(contains(&original, &sized(&sized(&original, -a)?, a)?)?);
        // A larger delta or a larger region gives a larger result.
        prop_assert!(contains(&sized(&original, a.max(b))?, &sized(&original, a.min(b))?)?);
        let larger = union(&original, &region(&more)?)?;
        for delta in [a, -a] {
            prop_assert!(contains(&sized(&larger, delta)?, &sized(&original, delta)?)?);
        }
        // Growing distributes over union, and shrinking over intersection.
        prop_assert_eq!(sized(&larger, a)?, union(&sized(&original, a)?, &sized(&region(&more)?, a)?)?);
        let shared = intersection(&original, &region(&more)?)?;
        prop_assert_eq!(sized(&shared, -a)?, intersection(&sized(&original, -a)?, &sized(&region(&more)?, -a)?)?);
        // Shrinking is the complement of growing the complement, seen inside a frame.
        let frame = region(&[rect(-20, -20, 45, 45)])?;
        prop_assert_eq!(sized(&original, -a)?, difference(&region(&[rect(-9, -9, 34, 34)])?, &sized(&difference(&frame, &original)?, a)?)?);
    }

    #[test]
    fn sizing_moves_with_the_region(parts in rectangles(), delta in -5i64..=5, high_x in any::<bool>(), high_y in any::<bool>()) {
        // The far corner of every grown shape touches a coordinate limit at most.
        let offset = |high| if high { Coord::MAX - 30 } else { Coord::MIN + 5 };
        let (dx, dy) = (offset(high_x), offset(high_y));
        let moved = |rectangles: &[Rect]| region(&rectangles.iter().map(|r| rect(r.min.x + dx, r.min.y + dy, r.max.x + dx, r.max.y + dy)).collect::<Vec<_>>());
        let here = size(&region(&parts)?, delta, SQUARE)?;
        prop_assert_eq!(size(&moved(&parts)?, delta, SQUARE)?, moved(here.rectangles())?);
    }
}
