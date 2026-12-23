//! Exact rectangle decomposition (DESIGN_SPEC.md §7.2).

use crate::polygon::{polygon_edges, simple_corners};
use crate::spans::{MAX_RECTANGLES, Spans, Step, settle};
use crate::{AngleClass, Coord, Polygon, Rect, Refusal, Result};

const WHAT: &str = "geometry::decompose_rectangles";

/// Partition a simple Manhattan polygon into positive-area rectangles with disjoint interiors.
/// Equal horizontal spans in consecutive slabs are joined vertically. Rectangles are returned
/// in increasing bottom coordinate, then increasing left coordinate. Boundary contact between
/// output rectangles is allowed. The input boundary must have no retraced edges or self-contact.
/// The time is O(n log n) for n vertices, besides the boundary check ([`Polygon::is_simple`]).
pub fn decompose_rectangles(polygon: &Polygon) -> Result<Vec<Rect>> {
    if polygon.angle_class()? != AngleClass::Manhattan {
        return Err(Refusal::unsupported(WHAT, "non-Manhattan polygon edges"));
    }
    let corners = simple_corners(WHAT, polygon)?;

    // Going around counter-clockwise, the inside is on the left. So an edge that goes down starts a span,
    // and one that goes up ends it.
    let mut changes: Vec<(Coord, Step)> = Vec::with_capacity(corners.points.len());
    for (a, b) in polygon_edges(&corners) {
        let (bottom, top, side) = match (a.y, b.y) {
            (from, to) if to < from => (to, from, 1),
            (from, to) if from < to => (from, to, -1),
            _ => continue,
        };
        changes.extend([(bottom, (a.x, side)), (top, (a.x, -side))]);
    }
    changes.sort_unstable();

    let mut spans = Spans::new(WHAT, MAX_RECTANGLES);
    let mut steps = Vec::new();
    for level in changes.chunk_by(|a, b| a.0 == b.0) {
        steps.clear();
        steps.extend(level.iter().map(|&(_, step)| step));
        settle(&mut steps);
        spans.change(level[0].0, &steps)?;
    }
    Ok(spans.into_rectangles())
}

#[cfg(test)]
mod tests {
    use proptest::prelude::*;

    use super::*;
    use crate::test_polygons::{manhattan_polygon, scaled};
    use crate::{Point, reference};

    fn p(x: Coord, y: Coord) -> Point {
        Point { x, y }
    }

    fn polygon(vertices: &[(Coord, Coord)]) -> Polygon {
        Polygon { points: vertices.iter().map(|&(x, y)| p(x, y)).collect() }
    }

    fn rect(left: Coord, bottom: Coord, right: Coord, top: Coord) -> Rect {
        Rect { min: p(left, bottom), max: p(right, top) }
    }

    #[test]
    fn a_rectangle_and_an_l_shape_have_exact_parts() -> Result<()> {
        let rectangle = polygon(&[(-3, -2), (4, -2), (4, 5), (-3, 5)]);
        assert_eq!(decompose_rectangles(&rectangle)?, [rect(-3, -2, 4, 5)]);

        let ell = polygon(&[(0, 0), (4, 0), (4, 2), (2, 2), (2, 4), (0, 4)]);
        assert_eq!(decompose_rectangles(&ell)?, [rect(0, 0, 4, 2), rect(0, 2, 2, 4)]);
        Ok(())
    }

    #[test]
    fn all_crossings_at_the_same_height_take_effect_together() -> Result<()> {
        let u = polygon(&[(0, 0), (8, 0), (8, 8), (6, 8), (6, 2), (2, 2), (2, 8), (0, 8)]);
        assert_eq!(decompose_rectangles(&u)?, [rect(0, 0, 8, 2), rect(0, 2, 2, 8), rect(6, 2, 8, 8)]);
        Ok(())
    }

    #[test]
    fn an_unchanged_span_extends_past_events_in_other_spans() -> Result<()> {
        let notched = polygon(&[(0, 0), (8, 0), (8, 8), (6, 8), (6, 2), (4, 2), (4, 8), (0, 8), (0, 5), (2, 5), (2, 3), (0, 3)]);
        assert_eq!(decompose_rectangles(&notched)?, [rect(0, 0, 8, 2), rect(0, 2, 4, 3), rect(6, 2, 8, 8), rect(2, 3, 4, 5), rect(0, 5, 4, 8)]);
        Ok(())
    }

    #[test]
    fn straight_subdivisions_and_repeated_points_leave_the_parts_unchanged() -> Result<()> {
        let original = polygon(&[(0, 0), (8, 0), (8, 8), (6, 8), (6, 2), (2, 2), (2, 8), (0, 8)]);
        // Clockwise, starting on a side, with an explicit closure and a duplicate point.
        let subdivided = polygon(&[(0, 5), (0, 8), (2, 8), (2, 8), (2, 2), (6, 2), (6, 7), (6, 8), (8, 8), (8, 0), (5, 0), (0, 0), (0, 5)]);
        assert_eq!(decompose_rectangles(&original)?, decompose_rectangles(&subdivided)?);
        Ok(())
    }

    #[test]
    fn invalid_boundaries_are_refused_before_events_can_cancel() {
        let cases: &[&[(Coord, Coord)]] = &[
            &[],
            &[(0, 0), (1, 0), (2, 0)],
            &[(0, 0), (3, 0), (3, -2), (3, 0), (6, 0), (6, 6), (0, 6)], // retraced spike
            &[(0, 0), (6, 0), (6, 6), (2, 6), (2, -2), (8, -2), (8, 4), (0, 4)], // orthogonal crossing
            &[(0, 0), (2, 0), (2, 2), (0, 2), (0, 0), (-2, 0), (-2, -2), (0, -2)], // vertex touch
            &[(0, 0), (6, 0), (6, 6), (0, 6), (0, 2), (4, 2), (4, 0), (2, 0), (2, 4), (0, 4)], // overlapping edges
        ];
        for vertices in cases {
            assert!(matches!(decompose_rectangles(&polygon(vertices)), Err(Refusal::Invalid { .. })), "{vertices:?}");
        }
        let diagonal = polygon(&[(0, 0), (4, 0), (0, 4)]);
        assert!(matches!(decompose_rectangles(&diagonal), Err(Refusal::Unsupported { .. })));
    }

    #[test]
    fn a_full_range_concave_polygon_needs_no_area_arithmetic() -> Result<()> {
        let (lo, hi) = (Coord::MIN, Coord::MAX);
        let ell = polygon(&[(lo, lo), (hi, lo), (hi, 0), (0, 0), (0, hi), (lo, hi)]);
        assert!(ell.is_simple()?);
        assert!(matches!(ell.signed_area2(), Err(Refusal::Overflow { .. })));
        assert_eq!(decompose_rectangles(&ell)?, [rect(lo, lo, hi, 0), rect(lo, 0, 0, hi)]);
        Ok(())
    }

    proptest! {
        #[test]
        fn rectangles_are_those_of_visiting_every_crossing(polygon in manhattan_polygon(), scale in prop::sample::select(&[1, i64::MAX / 128][..])) {
            let polygon = scaled(&polygon, scale, scale);
            prop_assert_eq!(decompose_rectangles(&polygon), reference::decompose_rectangles(&polygon));
        }

        #[test]
        fn refusals_are_those_of_visiting_every_crossing(points in prop::collection::vec((-2i64..=2, -2i64..=2), 0..9), manhattan in any::<bool>()) {
            let next = points.iter().cycle().skip(1);
            let corners = points.iter().zip(next).flat_map(|(&(x, y), &(next, _))| [(x, y), (if manhattan { next } else { x }, y)]);
            let polygon = polygon(&corners.collect::<Vec<_>>());
            prop_assert_eq!(decompose_rectangles(&polygon), reference::decompose_rectangles(&polygon));
        }

        #[test]
        fn rectangle_interiors_cover_each_occupied_square_once(columns in prop::collection::vec((1i64..=5, 1i64..=8), 1..8)) {
            let width: Coord = columns.iter().map(|&(width, _)| width).sum();
            let height = columns.iter().map(|&(_, height)| height).max().unwrap_or(0);
            let mut right = width;
            let mut points = vec![p(0, 0), p(right, 0)];
            for &(column_width, column_height) in columns.iter().rev() {
                points.push(p(right, column_height));
                right -= column_width;
                points.push(p(right, column_height));
            }
            let mut shape = Polygon { points };
            let parts = decompose_rectangles(&shape)?;
            let inside_bounds = parts.iter().all(|part| {
                part.min.x >= 0 && part.min.x < part.max.x && part.max.x <= width
                    && part.min.y >= 0 && part.min.y < part.max.y && part.max.y <= height
            });
            prop_assert!(inside_bounds);

            let mut left = 0;
            for &(column_width, column_height) in &columns {
                for x in left..left + column_width {
                    for y in 0..height {
                        // With integer boundaries this counts coverage at the unit-square centre.
                        let count = parts.iter().filter(|part| part.min.x <= x && x < part.max.x && part.min.y <= y && y < part.max.y).count();
                        prop_assert_eq!(count, usize::from(y < column_height));
                    }
                }
                left += column_width;
            }
            let area = parts.iter().try_fold(0, |area, part| part.area().map(|part_area| area + part_area))?;
            let expected_area: i128 = columns.iter().map(|&(width, height)| i128::from(width) * i128::from(height)).sum();
            prop_assert_eq!(area, expected_area);

            shape.points.reverse();
            shape.points.rotate_left(1);
            prop_assert_eq!(decompose_rectangles(&shape)?, parts);
        }
    }
}
