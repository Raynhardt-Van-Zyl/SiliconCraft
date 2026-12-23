use proptest::prelude::*;
use siliconcraft_geometry::{Polygon, segments_intersect};

use super::*;

const WHAT: &str = "test";

fn ring(points: &[(i64, i64)]) -> Vec<Point> {
    points.iter().map(|&(x, y)| Point { x, y }).collect()
}

fn rect(x_min: i64, y_min: i64, x_max: i64, y_max: i64) -> Rect {
    Rect { min: Point { x: x_min, y: y_min }, max: Point { x: x_max, y: y_max } }
}

fn doubled_area(points: &[Point]) -> Result<i128> {
    Polygon { points: points.to_vec() }.signed_area2()
}

fn is_simple(points: &[Point]) -> Result<bool> {
    Polygon { points: points.to_vec() }.is_simple()
}

/// Whether a ring that encloses an area, without repeated points, is a simple polygon: its edges meet
/// only at the vertex two neighbours share.
///
/// Neighbours need no test of their own. Where one doubles back over the other, the shorter of the two
/// ends on the longer one, and the next edge starts there. So this is a second way to get the kernel's
/// answer. It compares the pairs of edges whose bounds overlap.
fn is_simple_by_pruning(points: &[Point]) -> Result<bool> {
    let count = points.len();
    if count < 3 {
        return Ok(false);
    }
    let edge = |index: usize| (points[index], points[(index + 1) % count]);
    let mut by_left: Vec<usize> = (0..count).collect();
    by_left.sort_unstable_by_key(|&index| {
        let (a, b) = edge(index);
        a.x.min(b.x)
    });
    let mut open: Vec<usize> = Vec::new();
    for index in by_left {
        let (a, b) = edge(index);
        let (left, bottom, top) = (a.x.min(b.x), a.y.min(b.y), a.y.max(b.y));
        open.retain(|&other| {
            let (c, d) = edge(other);
            c.x.max(d.x) >= left
        });
        for &other in &open {
            let (c, d) = edge(other);
            let neighbours = (index + 1) % count == other || (other + 1) % count == index;
            if !neighbours && c.y.max(d.y) >= bottom && c.y.min(d.y) <= top && segments_intersect((a, b), (c, d))? {
                return Ok(false);
            }
        }
        open.push(index);
    }
    Ok(true)
}

#[test]
fn cleaning_drops_repeats_and_spikes_and_keeps_straight_points() -> Result<()> {
    let plain = ring(&[(0, 0), (4, 0), (8, 0), (8, 6), (0, 6)]);
    assert_eq!(cleaned(WHAT, &plain)?, plain, "a point along a straight edge stays");

    let repeated = ring(&[(0, 0), (0, 0), (4, 0), (8, 0), (8, 0), (8, 0), (8, 6), (0, 6), (0, 0)]);
    assert_eq!(cleaned(WHAT, &repeated)?, plain);
    // A spike on the bottom edge, one in two steps on the right, and a sloped one at the top left.
    let spiky = ring(&[(0, 0), (4, 0), (4, -3), (4, 0), (8, 0), (8, 6), (11, 6), (14, 6), (8, 6), (0, 6), (-2, 9), (-4, 12), (0, 6)]);
    assert_eq!(cleaned(WHAT, &spiky)?, plain);
    // Spikes whose tip is the first or the last point.
    assert_eq!(cleaned(WHAT, &ring(&[(-5, 0), (8, 0), (8, 6), (0, 6), (0, 0)]))?, ring(&[(8, 0), (8, 6), (0, 6), (0, 0)]));
    assert_eq!(cleaned(WHAT, &ring(&[(0, 0), (8, 0), (8, 6), (0, 6), (0, -5)]))?, ring(&[(0, 0), (8, 0), (8, 6), (0, 6)]));
    Ok(())
}

#[test]
fn cleaning_reduces_a_ring_without_area_to_fewer_than_three_points() -> Result<()> {
    for flat in [&[(3, 3); 4][..], &[(0, 0), (5, 0)], &[(0, 0), (5, 5), (2, 2)], &[(0, 0), (1, 0), (2, 0), (3, 0)], &[(0, 0), (4, 0), (4, 4), (4, 0)]]
    {
        let cleaned = cleaned(WHAT, &ring(flat))?;
        assert!(cleaned.len() < 3, "{flat:?} left {cleaned:?}");
        assert!(!is_simple(&cleaned)?);
    }
    Ok(())
}

#[test]
fn coordinates_beyond_exact_products_are_refused() {
    let far = ring(&[(i64::MIN, i64::MIN), (i64::MAX, i64::MAX), (i64::MIN, i64::MAX)]);
    assert_eq!(cleaned(WHAT, &far), Err(Refusal::overflow(WHAT)));
}

/// A square ring drawn as one walk: along the outside, in over a cut line, around the hole and back.
fn keyhole() -> Vec<Point> {
    ring(&[(0, 0), (10, 0), (10, 5), (7, 5), (7, 3), (3, 3), (3, 7), (7, 7), (7, 5), (10, 5), (10, 10), (0, 10)])
}

#[test]
fn a_hole_reached_by_a_cut_line_becomes_the_rectangles_around_it() -> Result<()> {
    let expected = [rect(0, 0, 10, 3), rect(0, 3, 3, 7), rect(7, 3, 10, 7), rect(0, 7, 10, 10)];
    let mut walk = keyhole();
    assert!(!is_simple(&cleaned(WHAT, &walk)?)?);
    assert_eq!(rectangles(&walk).as_deref(), Some(&expected[..]));
    assert_eq!(doubled_area(&walk)?, 2 * (100 - 16));
    walk.reverse();
    assert_eq!(rectangles(&walk).as_deref(), Some(&expected[..]), "the direction of the walk does not matter");
    Ok(())
}

#[test]
fn contacts_at_a_point_are_covered_once() -> Result<()> {
    // Two squares in one walk that share the corner (4, 4).
    let corner = ring(&[(0, 0), (4, 0), (4, 4), (8, 4), (8, 8), (4, 8), (4, 4), (0, 4)]);
    assert!(!is_simple(&cleaned(WHAT, &corner)?)?);
    assert_eq!(rectangles(&corner), Some(vec![rect(0, 0, 4, 4), rect(4, 4, 8, 8)]));
    Ok(())
}

#[test]
fn areas_that_fill_rules_disagree_on_have_no_rectangles() {
    // The middle is enclosed twice.
    assert_eq!(rectangles(&ring(&[(0, 0), (4, 0), (4, 4), (1, 4), (1, -1), (3, -1), (3, 3), (0, 3)])), None);
    // A figure of eight: one loop runs counter-clockwise and the other clockwise.
    assert_eq!(rectangles(&ring(&[(0, 0), (4, 0), (4, 8), (8, 8), (8, 4), (0, 4)])), None);
}

#[test]
fn rectangles_come_by_increasing_bottom_then_left() {
    // A base with a tall arm on the left and a short one on the right, which ends first.
    let arms = ring(&[(0, 0), (9, 0), (9, 5), (7, 5), (7, 2), (3, 2), (3, 8), (0, 8)]);
    assert_eq!(rectangles(&arms), Some(vec![rect(0, 0, 9, 2), rect(0, 2, 3, 8), rect(7, 2, 9, 5)]));
}

#[test]
fn rectangle_count_stays_linear_for_a_comb() -> Result<()> {
    // Every tooth has its own height, so a cut at every height through every tooth would give
    // half a million pieces.
    let teeth = 1000;
    let mut walk = vec![(0, 0), (4 * teeth, 0), (4 * teeth, 1)];
    for tooth in (0..teeth).rev() {
        let (left, right, top) = (4 * tooth + 1, 4 * tooth + 3, 10 + tooth);
        walk.extend([(right, 1), (right, top), (left, top), (left, 1)]);
    }
    walk.push((0, 1));
    let walk = ring(&walk);
    assert!(is_simple(&cleaned(WHAT, &walk)?)?);
    let pieces = rectangles(&walk).ok_or_else(|| Refusal::invalid(WHAT, "the comb is simple"))?;
    assert_eq!(pieces.len(), 1 + teeth as usize);
    Ok(())
}

/// Looking at all open edges at every level made one polygon take more than half a second, and a file can have
/// thousands of them.
#[test]
fn every_edge_is_looked_at_only_where_it_starts_and_ends() -> Result<()> {
    // Each of these spikes ends at a level of its own, with all the longer ones beside it. The first two points
    // make the ring touch itself.
    let spikes = 2000;
    let mut walk = vec![(-1, 0), (0, 0)];
    for spike in 0..spikes {
        let (left, top) = (2 * spike, 10 + spike);
        walk.extend([(left, top), (left + 1, top), (left + 1, 1), (left + 2, 1)]);
    }
    walk.extend([(2 * spikes, 0), (0, 0), (0, -1), (-1, -1)]);
    let walk = ring(&walk);
    assert!(!is_simple(&cleaned(WHAT, &walk)?)?);
    let mut looks = 0;
    let pieces = sweep(&walk, &mut looks).ok_or_else(|| Refusal::invalid(WHAT, "nothing is covered twice"))?;
    assert_eq!(pieces.len(), 2 + spikes as usize);
    assert_eq!(pieces.iter().map(|r| i128::from(r.max.x - r.min.x) * i128::from(r.max.y - r.min.y)).sum::<i128>() * 2, doubled_area(&walk)?.abs());
    let edges = walk.len() / 2;
    assert!(looks <= 2 * edges, "{looks} looks for {edges} vertical edges");
    Ok(())
}

/// How often the ring winds around the centre of the unit cell at `(x, y)`, by a ray to the right.
fn winding(points: &[Point], x: i64, y: i64) -> i64 {
    points
        .iter()
        .zip(points.iter().cycle().skip(1))
        .filter(|(a, b)| a.x == b.x && a.x > x && a.y.min(b.y) <= y && y < a.y.max(b.y))
        .map(|(a, b)| if b.y > a.y { 1 } else { -1 })
        .sum()
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(512))]

    /// The geometry kernel says of every ring that encloses an area what the pruned test says, with and
    /// without cleaning first. An import relies on the one and an export on the other.
    #[test]
    fn simplicity_is_what_pruned_pairs_of_edges_say(points in prop::collection::vec((0i64..7, 0i64..7), 3..9)) {
        let points = ring(&points);
        let tidy = cleaned(WHAT, &points)?;
        prop_assert_eq!(is_simple(&tidy)?, is_simple_by_pruning(&tidy)?);
        let mut distinct = points.clone();
        distinct.dedup();
        if distinct.first() != distinct.last() && doubled_area(&distinct)? != 0 {
            prop_assert_eq!(is_simple(&distinct)?, is_simple_by_pruning(&distinct)?);
        }
        prop_assert_eq!(doubled_area(&tidy)?, doubled_area(&points)?);
        prop_assert_eq!(cleaned(WHAT, &tidy)?, tidy.clone(), "cleaning twice changes nothing");
        if is_simple(&points)? {
            prop_assert!(is_simple(&tidy)?);
        }
    }

    /// Cell by cell, the rectangles cover what the ring winds around once, and exist only when no
    /// cell is wound around twice or against the others.
    #[test]
    fn rectangles_cover_exactly_the_cells_wound_around_once(steps in prop::collection::vec((0i64..6, 0i64..6), 2..8)) {
        // Every step turns the corner between two random points, which keeps the ring axis-parallel.
        let mut walk = Vec::new();
        for (index, &(x, y)) in steps.iter().enumerate() {
            let (next_x, _) = steps[(index + 1) % steps.len()];
            walk.extend([(x, y), (next_x, y)]);
        }
        let walk = ring(&walk);
        prop_assert!(is_manhattan(&walk));
        let cells: Vec<_> = (0..6).flat_map(|x| (0..6).map(move |y| (x, y))).map(|(x, y)| (x, y, winding(&walk, x, y))).collect();
        let once = |sign: i64| cells.iter().all(|&(_, _, turns)| turns == 0 || turns == sign);
        let pieces = rectangles(&walk);
        prop_assert_eq!(pieces.is_some(), once(1) || once(-1));
        if let Some(pieces) = pieces {
            for (x, y, turns) in cells {
                let covered = pieces.iter().filter(|r| r.min.x <= x && x < r.max.x && r.min.y <= y && y < r.max.y).count();
                prop_assert_eq!(covered as i64, turns.abs());
            }
        }
    }
}
