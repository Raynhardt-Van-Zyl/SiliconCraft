use std::collections::BTreeSet;

use proptest::prelude::*;
use proptest::test_runner::TestCaseResult;

use super::*;
use crate::{Point, reference};

mod effort;
mod equivalence;

fn p(x: Coord, y: Coord) -> Point {
    Point { x, y }
}

fn rect(left: Coord, bottom: Coord, right: Coord, top: Coord) -> Rect {
    Rect { min: p(left, bottom), max: p(right, top) }
}

fn polygon(points: &[(Coord, Coord)]) -> Polygon {
    Polygon { points: points.iter().map(|&(x, y)| p(x, y)).collect() }
}

fn one(left: Coord, bottom: Coord, right: Coord, top: Coord) -> Result<Region> {
    Region::from_rectangles(vec![rect(left, bottom, right, top)])
}

#[test]
fn overlapping_and_touching_inputs_merge_regardless_of_winding_or_order() -> Result<()> {
    let mut reverse = rect(2, 0, 6, 3).to_polygon()?;
    reverse.points.reverse();
    let mut input = vec![rect(0, 3, 8, 4).to_polygon()?, reverse, rect(6, 0, 8, 3).to_polygon()?, rect(0, 0, 4, 3).to_polygon()?];
    input.push(rect(1, 1, 2, 2).to_polygon()?);
    input.push(input[1].clone());

    let merged = Region::from_polygons(input.clone())?;
    assert_eq!(merged.rectangles(), &[rect(0, 0, 8, 4)]);
    assert_eq!(merged.area()?, 32);
    assert_eq!(merged.bounding_box()?, rect(0, 0, 8, 4));
    input.reverse();
    assert_eq!(Region::from_polygons(input)?, merged);
    Ok(())
}

#[test]
fn exact_booleans_produce_canonical_rectangles() -> Result<()> {
    let a = one(0, 0, 4, 4)?;
    let b = one(2, 2, 6, 6)?;
    let combined = union(&a, &b)?;
    assert_eq!(combined.rectangles(), &[rect(0, 0, 4, 2), rect(0, 2, 6, 4), rect(2, 4, 6, 6)]);
    assert_eq!(combined.area()?, 28);
    assert_eq!(combined.bounding_box()?, rect(0, 0, 6, 6));
    assert_eq!(intersection(&a, &b)?.rectangles(), &[rect(2, 2, 4, 4)]);
    assert_eq!(difference(&a, &b)?.rectangles(), &[rect(0, 0, 4, 2), rect(0, 2, 2, 4)]);
    assert_eq!(difference(&b, &a)?.rectangles(), &[rect(4, 2, 6, 4), rect(2, 4, 6, 6)]);
    assert_eq!(xor(&a, &b)?.rectangles(), &[rect(0, 0, 4, 2), rect(0, 2, 2, 4), rect(4, 2, 6, 4), rect(2, 4, 6, 6)]);
    assert_eq!(union(&b, &a)?, combined);
    assert_eq!(intersection(&b, &a)?, intersection(&a, &b)?);
    assert_eq!(xor(&b, &a)?, xor(&a, &b)?);
    Ok(())
}

#[test]
fn subtracting_an_interior_region_preserves_the_hole() -> Result<()> {
    let outer = one(0, 0, 8, 8)?;
    let inner = one(2, 2, 6, 6)?;
    let ring = difference(&outer, &inner)?;
    assert_eq!(ring.rectangles(), &[rect(0, 0, 8, 2), rect(0, 2, 2, 6), rect(6, 2, 8, 6), rect(0, 6, 8, 8)]);
    assert_eq!(ring.area()?, 48);
    assert_eq!(ring.bounding_box()?, outer.bounding_box()?);
    assert_eq!(xor(&outer, &inner)?, ring);
    assert!(intersection(&ring, &inner)?.is_empty());
    assert_eq!(union(&ring, &inner)?, outer);

    let pieces = ring.without_holes()?;
    assert_eq!(pieces.len(), 4);
    for (piece, rect) in pieces.iter().zip(ring.rectangles()) {
        assert!(piece.is_simple()?);
        assert_eq!(piece.points.len(), 4);
        assert_eq!(piece.signed_area2()?, 2 * rect.area()?);
    }
    assert_eq!(Region::from_polygons(pieces)?, ring);
    Ok(())
}

/// Crossing wires leave a piece in every gap between them, so the result has far more rectangles than
/// the input. The sweep refuses it at the limit and not after it has made them all.
#[test]
fn a_result_of_more_rectangles_than_the_limit_is_refused() -> Result<()> {
    let count = 20;
    let across: Vec<_> = (0..count).map(|row| rect(0, 4 * row, 4 * count, 4 * row + 2)).collect();
    let up: Vec<_> = (0..count).map(|column| rect(4 * column, 0, 4 * column + 2, 4 * count)).collect();
    // Every wire across is one piece, and each of the gaps above them has a piece of every wire up.
    let pieces = 20 + 20 * 20;
    let both = [across.clone(), up.clone()].concat();
    let merged = |limit: usize| merge("test", limit, both.clone()).map(|region| region.rectangles);
    let either = |limit: usize| combine("test", limit, &across, &up, |left, right| left || right);
    assert_eq!(merged(pieces)?.len(), pieces);
    assert_eq!(either(pieces)?, merged(pieces)?);
    for limit in [0, 1, pieces - 1] {
        let refusal = Err(Refusal::unsupported("test", format!("the result has more than the limit of {limit} rectangles")));
        assert_eq!((merged(limit), either(limit)), (refusal.clone(), refusal));
    }
    assert_eq!(combine("test", 0, &across, &up, |_, _| false)?, []);
    assert_eq!(union(&Region::from_rectangles(across.clone())?, &Region::from_rectangles(up.clone())?)?.rectangles, either(pieces)?);
    Ok(())
}

#[test]
fn edge_and_corner_contact_have_no_intersection_area() -> Result<()> {
    let original = one(0, 0, 2, 2)?;
    let across_x = one(2, 0, 4, 2)?;
    let across_y = one(0, 2, 2, 4)?;
    let across_corner = one(2, 2, 4, 4)?;
    for other in [&across_x, &across_y, &across_corner] {
        assert!(intersection(&original, other)?.is_empty());
        assert_eq!(difference(&original, other)?, original);
        assert_eq!(xor(&original, other)?, union(&original, other)?);
    }
    assert_eq!(union(&original, &across_x)?.rectangles(), &[rect(0, 0, 4, 2)]);
    assert_eq!(union(&original, &across_y)?.rectangles(), &[rect(0, 0, 2, 4)]);
    assert_eq!(union(&original, &across_corner)?.rectangles(), &[rect(0, 0, 2, 2), rect(2, 2, 4, 4)]);
    Ok(())
}

#[test]
fn empty_regions_and_covered_inputs_have_set_identities() -> Result<()> {
    let empty = Region::default();
    let a = one(-4, -3, 2, 1)?;
    assert_eq!(Region::from_polygons(Vec::new())?, empty);
    assert_eq!(Region::from_rectangles(vec![rect(0, 0, 0, 4), rect(-1, 2, 9, 2)])?, empty);
    assert_eq!(empty.area()?, 0);
    assert!(empty.without_holes()?.is_empty());
    assert!(matches!(empty.bounding_box(), Err(Refusal::Invalid { .. })));
    assert_eq!(union(&a, &empty)?, a);
    assert_eq!(intersection(&a, &empty)?, empty);
    assert_eq!(difference(&a, &empty)?, a);
    assert_eq!(difference(&empty, &a)?, empty);
    assert_eq!(xor(&empty, &a)?, a);
    assert_eq!(union(&a, &a)?, a);
    assert_eq!(intersection(&a, &a)?, a);
    assert_eq!(difference(&a, &a)?, empty);
    assert_eq!(xor(&a, &a)?, empty);
    Ok(())
}

#[test]
fn invalid_boundaries_and_non_manhattan_edges_are_refused() -> Result<()> {
    for bad in [rect(2, 0, 1, 1), rect(0, 2, 1, 1)] {
        assert!(matches!(Region::from_rectangles(vec![rect(0, 0, 1, 1), bad]), Err(Refusal::Invalid { .. })));
    }
    let good = rect(0, 0, 1, 1).to_polygon()?;
    let retraced = polygon(&[(0, 0), (3, 0), (3, -2), (3, 0), (6, 0), (6, 6), (0, 6)]);
    let touching = polygon(&[(0, 0), (2, 0), (2, 2), (0, 2), (0, 0), (-2, 0), (-2, -2), (0, -2)]);
    for bad in [Polygon::default(), polygon(&[(0, 0), (1, 0), (2, 0)]), retraced, touching] {
        assert!(matches!(Region::from_polygons(vec![good.clone(), bad]), Err(Refusal::Invalid { .. })));
    }
    let angled = polygon(&[(0, 0), (6, 0), (0, 4)]);
    assert!(matches!(Region::from_polygons(vec![good, angled]), Err(Refusal::Unsupported { .. })));
    Ok(())
}

#[test]
fn full_range_geometry_works_even_when_measurement_overflows() -> Result<()> {
    let (lo, hi) = (Coord::MIN, Coord::MAX);
    let whole = one(lo, lo, hi, hi)?;
    assert_eq!(whole.bounding_box()?, rect(lo, lo, hi, hi));
    assert!(matches!(whole.area(), Err(Refusal::Overflow { .. })));
    assert_eq!(Region::from_polygons(whole.without_holes()?)?, whole);

    let clipping_strip = one(lo, -1, hi, 1)?;
    let punched = difference(&whole, &clipping_strip)?;
    assert_eq!(punched.rectangles(), &[rect(lo, lo, hi, -1), rect(lo, 1, hi, hi)]);
    assert_eq!(intersection(&whole, &clipping_strip)?, clipping_strip);
    assert_eq!(clipping_strip.area()?, 2 * (i128::from(hi) - i128::from(lo)));
    assert_eq!(union(&punched, &clipping_strip)?, whole);
    Ok(())
}

#[test]
fn summing_representable_parts_can_overflow_the_total_area() -> Result<()> {
    let (lo, hi) = (Coord::MIN, Coord::MAX);
    let height = (1i64 << 62) + 1;
    let bottom = rect(lo, lo, hi, lo + height);
    let top = rect(lo, 0, hi, height);
    assert!(bottom.area().is_ok());
    assert!(top.area().is_ok());
    let region = Region::from_rectangles(vec![top, bottom])?;
    assert_eq!(region.rectangles(), &[bottom, top]);
    assert_eq!(region.area(), Err(Refusal::overflow("geometry::Region::area")));
    Ok(())
}

#[test]
fn islands_join_along_edges_and_separate_at_points() -> Result<()> {
    // A ring, a square inside its hole touching one inner corner, and an L sharing part of an edge.
    let ring = difference(&one(0, 0, 8, 8)?, &one(2, 2, 6, 6)?)?;
    let inner = one(2, 2, 3, 3)?;
    assert_eq!(union(&ring, &inner)?.islands().len(), 1, "the inner square shares edges with the ring");
    let floating = one(3, 3, 5, 5)?;
    assert_eq!(union(&ring, &floating)?.islands(), [ring.clone(), floating]);

    let corner = one(8, 8, 9, 9)?;
    assert_eq!(union(&ring, &corner)?.islands(), [ring.clone(), corner]);
    let shifted = union(&one(0, 0, 4, 2)?, &one(3, 2, 7, 4)?)?;
    assert_eq!(shifted.islands(), std::slice::from_ref(&shifted));
    let diagonal = Region::from_rectangles(vec![rect(0, 0, 4, 2), rect(4, 2, 7, 4)])?;
    assert_eq!(diagonal.islands(), [one(0, 0, 4, 2)?, one(4, 2, 7, 4)?]);
    assert!(Region::default().islands().is_empty());
    Ok(())
}

#[test]
fn islands_span_the_full_coordinate_range() -> Result<()> {
    let (lo, hi) = (Coord::MIN, Coord::MAX);
    let halves = Region::from_rectangles(vec![rect(lo, lo, 0, 0), rect(0, 0, hi, hi)])?;
    assert_eq!(halves.islands(), [one(lo, lo, 0, 0)?, one(0, 0, hi, hi)?]);
    let joined = Region::from_rectangles(vec![rect(lo, lo, 1, 0), rect(0, 0, hi, hi)])?;
    assert_eq!(joined.islands(), std::slice::from_ref(&joined));
    Ok(())
}

/// The contacts of a region, as `contacts` gives them.
fn contacts_of(region: &Region) -> Vec<(usize, usize, u64)> {
    let mut found = Vec::new();
    region.contacts(|lower, upper, length| found.push((lower, upper, length)));
    found
}

#[test]
fn contacts_are_the_shared_edges_with_their_length() -> Result<()> {
    // The ring has the pieces [0, 0, 8, 2], [0, 2, 2, 6], [6, 2, 8, 6] and [0, 6, 8, 8].
    let ring = difference(&one(0, 0, 8, 8)?, &one(2, 2, 6, 6)?)?;
    assert_eq!(contacts_of(&ring), [(0, 1, 2), (0, 2, 2), (1, 3, 2), (2, 3, 2)]);
    // A slab that is staggered by 3 shares 1 of its 4.
    let shifted = union(&one(0, 0, 4, 2)?, &one(3, 2, 7, 4)?)?;
    assert_eq!(contacts_of(&shifted), [(0, 1, 1)]);
    // One below two, and two below one.
    let comb = Region::from_rectangles(vec![rect(0, 0, 9, 2), rect(0, 2, 3, 4), rect(5, 2, 9, 5)])?;
    assert_eq!(contacts_of(&comb), [(0, 1, 3), (0, 2, 4)]);
    // A corner is no edge, and neither is a gap.
    for apart in [rect(4, 2, 7, 4), rect(0, 3, 4, 5), rect(5, 0, 7, 2)] {
        assert_eq!(contacts_of(&Region::from_rectangles(vec![rect(0, 0, 4, 2), apart])?), []);
    }
    let (lo, hi) = (Coord::MIN, Coord::MAX);
    let steps = Region::from_rectangles(vec![rect(lo, lo, hi, 0), rect(lo, 0, hi - 1, hi)])?;
    assert_eq!(contacts_of(&steps), [(0, 1, u64::MAX - 1)]);
    Ok(())
}

type Cell = (Coord, Coord);

#[derive(Debug)]
struct ModelShape {
    polygon: Polygon,
    cells: BTreeSet<Cell>,
}

fn generated_shapes() -> impl Strategy<Value = Vec<ModelShape>> {
    let shape = (-5i64..=5, -5i64..=5, 1i64..=7, 1i64..=7, any::<bool>(), any::<bool>()).prop_map(|(x, y, width, height, notch, reverse)| {
        let (right, top) = (x + width, y + height);
        let (split_x, split_y) = (x + width / 2, y + height / 2);
        let notch = notch && width > 1 && height > 1;
        let mut points = vec![p(x, y), p(right, y)];
        if notch {
            points.extend([p(right, split_y), p(split_x, split_y), p(split_x, top)]);
        } else {
            points.push(p(right, top));
        }
        points.push(p(x, top));
        if reverse {
            points.reverse();
        }
        let mut cells = BTreeSet::new();
        for cell_x in x..right {
            for cell_y in y..top {
                if !notch || cell_x < split_x || cell_y < split_y {
                    cells.insert((cell_x, cell_y));
                }
            }
        }
        ModelShape { polygon: Polygon { points }, cells }
    });
    prop::collection::vec(shape, 0..8)
}

/// Compare coverage at independently generated unit-square centres. Integral coordinates ensure
/// every positive-area overlap or omission covers at least one such centre.
fn expect_cells(region: &Region, expected: &BTreeSet<Cell>) -> TestCaseResult {
    let mut covered = BTreeSet::new();
    for part in region.rectangles() {
        prop_assert!(-5 <= part.min.x && part.min.x < part.max.x && part.max.x <= 12);
        prop_assert!(-5 <= part.min.y && part.min.y < part.max.y && part.max.y <= 12);
        for x in part.min.x..part.max.x {
            for y in part.min.y..part.max.y {
                prop_assert!(covered.insert((x, y)), "overlapping pieces cover a cell twice");
            }
        }
    }
    prop_assert_eq!(&covered, expected);
    prop_assert_eq!(region.area()?, expected.len() as i128);

    // Different input partitions of the same occupied space must produce identical pieces.
    let tiles = expected.iter().map(|&(x, y)| rect(x, y, x + 1, y + 1)).collect();
    prop_assert_eq!(region, &Region::from_rectangles(tiles)?);
    Ok(())
}

/// Edge-connected components of the occupied unit squares, found by flood fill.
fn cell_components(cells: &BTreeSet<Cell>) -> BTreeSet<BTreeSet<Cell>> {
    let mut remaining = cells.clone();
    let mut components = BTreeSet::new();
    while let Some(start) = remaining.pop_first() {
        let mut component = BTreeSet::from([start]);
        let mut pending = vec![start];
        while let Some((x, y)) = pending.pop() {
            for next in [(x - 1, y), (x + 1, y), (x, y - 1), (x, y + 1)] {
                if remaining.remove(&next) {
                    component.insert(next);
                    pending.push(next);
                }
            }
        }
        components.insert(component);
    }
    components
}

proptest! {
    #[test]
    fn islands_match_an_independent_flood_fill(added in generated_shapes(), removed in generated_shapes()) {
        let region = |shapes: &[ModelShape]| Region::from_polygons(shapes.iter().map(|shape| shape.polygon.clone()).collect());
        let cells = |shapes: Vec<ModelShape>| shapes.into_iter().flat_map(|shape| shape.cells).collect::<BTreeSet<_>>();
        let islands = difference(&region(&added)?, &region(&removed)?)?.islands();
        let mut expected = cell_components(&cells(added).difference(&cells(removed)).copied().collect());
        prop_assert_eq!(islands.len(), expected.len());
        prop_assert!(islands.is_sorted_by_key(|island| island.rectangles().first().map(|first| (first.min.y, first.min.x))));
        for island in &islands {
            let first = island.rectangles().first().map(|first| (first.min.x, first.min.y));
            let component = expected.iter().find(|component| first.is_some_and(|cell| component.contains(&cell))).cloned().unwrap_or_default();
            expect_cells(island, &component)?;
            expected.remove(&component);
        }
        prop_assert!(expected.is_empty());
    }

    /// The outline is counted in unit edges between a covered and an uncovered cell, which knows nothing of rectangles.
    #[test]
    fn contacts_leave_the_outline_of_the_covered_cells(added in generated_shapes(), removed in generated_shapes()) {
        let region = |shapes: &[ModelShape]| Region::from_polygons(shapes.iter().map(|shape| shape.polygon.clone()).collect());
        let cells = |shapes: Vec<ModelShape>| shapes.into_iter().flat_map(|shape| shape.cells).collect::<BTreeSet<_>>();
        let region = difference(&region(&added)?, &region(&removed)?)?;
        let covered: BTreeSet<Cell> = cells(added).difference(&cells(removed)).copied().collect();
        let beside = |&(x, y): &Cell| [(x - 1, y), (x + 1, y), (x, y - 1), (x, y + 1)];
        let outline = covered.iter().flat_map(beside).filter(|cell| !covered.contains(cell)).count();

        let pieces = region.rectangles();
        let mut total: u64 = pieces.iter().map(|piece| 2 * (piece.min.x.abs_diff(piece.max.x) + piece.min.y.abs_diff(piece.max.y))).sum();
        let mut pairs = BTreeSet::new();
        for (lower, upper, length) in contacts_of(&region) {
            let (a, b) = (&pieces[lower], &pieces[upper]);
            prop_assert_eq!(a.max.y, b.min.y);
            prop_assert_eq!(length, (a.min.x.max(b.min.x)..a.max.x.min(b.max.x)).count() as u64);
            prop_assert!(length > 0 && pairs.insert((lower, upper)));
            total -= 2 * length;
        }
        prop_assert_eq!(total, outline as u64);
    }

    #[test]
    fn boolean_pieces_match_independent_cell_sets(left in generated_shapes(), right in generated_shapes()) {
        let a = Region::from_polygons(left.iter().map(|shape| shape.polygon.clone()).collect())?;
        let b = Region::from_polygons(right.iter().map(|shape| shape.polygon.clone()).collect())?;
        let a_cells: BTreeSet<_> = left.into_iter().flat_map(|shape| shape.cells).collect();
        let b_cells: BTreeSet<_> = right.into_iter().flat_map(|shape| shape.cells).collect();
        expect_cells(&a, &a_cells)?;
        expect_cells(&b, &b_cells)?;
        expect_cells(&union(&a, &b)?, &a_cells.union(&b_cells).copied().collect())?;
        expect_cells(&intersection(&a, &b)?, &a_cells.intersection(&b_cells).copied().collect())?;
        expect_cells(&difference(&a, &b)?, &a_cells.difference(&b_cells).copied().collect())?;
        expect_cells(&xor(&a, &b)?, &a_cells.symmetric_difference(&b_cells).copied().collect())?;
    }
}
