//! Wires (DESIGN_SPEC.md §7).

use crate::arith::{add, coord, delta};
use crate::polygon::rotate_to_lowest_vertex;
use crate::{Path, PathEnd, Point, Polygon, Rect, Refusal, Result};

const OUTLINE: &str = "geometry::Path::to_polygon";
const STRIPS: &str = "geometry::Path::to_strips";

/// An axis-aligned unit vector, widened for multiplying offsets in nanometres.
type Direction = (i128, i128);

/// Remove repeated points and straight subdivisions before calculating corners.
fn centreline(what: &'static str, input: &[Point]) -> Result<(Vec<Point>, Vec<Direction>)> {
    let too_short = || Refusal::invalid(what, "a path outline needs at least two distinct points");
    let Some((&first, rest)) = input.split_first() else {
        return Err(too_short());
    };
    let mut points = vec![first];
    let mut directions = Vec::new();
    let mut last = first;
    for &point in rest {
        if point == last {
            continue;
        }
        let (dx, dy) = delta(last, point);
        if dx != 0 && dy != 0 {
            return Err(Refusal::unsupported(what, format!("non-Manhattan segment from {last:?} to {point:?}")));
        }
        let direction = (dx.signum(), dy.signum());
        match directions.last().copied() {
            Some(previous) if previous == direction => {
                points.pop();
            }
            Some(previous) if previous == (-direction.0, -direction.1) => {
                return Err(Refusal::unsupported(what, format!("the centreline reverses direction at {last:?}")));
            }
            _ => directions.push(direction),
        }
        points.push(point);
        last = point;
    }
    if directions.is_empty() {
        return Err(too_short());
    }
    Ok((points, directions))
}

/// The `[left, right]` vertices of a cap or corner. Products and sums here combine at most two
/// widened coordinate-sized offsets with one coordinate, so they fit in `i128`.
fn offset_pair(
    what: &'static str,
    at: Point,
    (shift_x, shift_y): (i128, i128),
    (normal_x, normal_y): (i128, i128),
    half_width: i128,
) -> Result<[Point; 2]> {
    let x = i128::from(at.x) + shift_x;
    let y = i128::from(at.y) + shift_y;
    let left = (normal_x * half_width, normal_y * half_width);
    Ok([Point { x: coord(what, x + left.0)?, y: coord(what, y + left.1)? }, Point { x: coord(what, x - left.0)?, y: coord(what, y - left.1)? }])
}

/// One rectangle for each straight piece, with the square at each of its bends. A piece shorter than the
/// inside of its bends needs is refused.
fn swept_strips(what: &'static str, sides: &[[Point; 2]], directions: &[Direction]) -> Result<Vec<Rect>> {
    let mut strips = Vec::with_capacity(directions.len());
    for (index, (segment, &(dx, dy))) in sides.windows(2).zip(directions).enumerate() {
        let [left_start, right_start] = segment[0];
        let [left_end, right_end] = segment[1];
        for (from, to) in [(left_start, left_end), (right_start, right_end)] {
            let (x, y) = delta(from, to);
            if x * dx + y * dy <= 0 {
                return Err(Refusal::unsupported(what, format!("the offset edge at segment {index} collapses or reverses")));
            }
        }
        strips.push(Rect::from_corners(left_start, left_end).union(&Rect::from_corners(right_start, right_end))?);
    }
    Ok(strips)
}

/// Neighbouring strips share the square at their bend. All other strips must be disjoint,
/// including their boundaries: a contact can pinch the outline or create a hole.
fn refuse_contacts(strips: &[Rect]) -> Result<()> {
    for (i, strip) in strips.iter().enumerate() {
        for (j, other) in strips.iter().enumerate().skip(i + 2) {
            if strip.intersects(other)? {
                return Err(Refusal::unsupported(OUTLINE, format!("nonadjacent swept segments {i} and {j} touch or overlap")));
            }
        }
    }
    Ok(())
}

impl Path {
    /// The centreline length in nanometres. Non-Manhattan segments are refused until lengths are
    /// defined for them (a diagonal's length is irrational).
    pub fn length(&self) -> Result<i64> {
        const WHAT: &str = "geometry::Path::length";
        let mut total = 0i128;
        for pair in self.points.windows(2) {
            let (dx, dy) = delta(pair[0], pair[1]);
            if dx != 0 && dy != 0 {
                return Err(Refusal::unsupported(WHAT, format!("non-Manhattan segment from {:?} to {:?}", pair[0], pair[1])));
            }
            total = add(WHAT, total, dx.abs() + dy.abs())?;
        }
        coord(WHAT, total)
    }

    /// A canonical outline for an open Manhattan centreline with a positive even width, square
    /// corners, and flush, half-width or nonnegative explicit end extensions. Contacts between
    /// nonadjacent swept segments and collapsed or reversed offset edges are refused. Contact
    /// checking takes quadratic time in the number of segments. [`Self::to_strips`] allows contacts.
    pub fn to_polygon(&self) -> Result<Polygon> {
        let (sides, directions) = self.sweep(OUTLINE, false)?;
        refuse_contacts(&swept_strips(OUTLINE, &sides, &directions)?)?;
        // Adjacent strips overlap at their bend, and every other pair is disjoint. The two sides
        // and caps therefore bound one simple contour. All its joins are right angles, and this
        // traversal keeps the wire interior on the left.
        let mut points: Vec<Point> = sides.iter().map(|side| side[1]).chain(sides.iter().rev().map(|side| side[0])).collect();
        rotate_to_lowest_vertex(&mut points);
        Ok(Polygon { points })
    }

    /// The rectangles whose union is the wire: one for each straight piece, lengthened by half the width
    /// at each bend, in the order of the centreline.
    ///
    /// Refuses what [`Self::to_polygon`] refuses, with two exceptions. A wire may touch or cross itself, and
    /// its centreline may end where it starts. The two ends are then drawn as they are elsewhere, so flush
    /// ends that meet at a right angle leave a notch. Takes linear time.
    pub fn to_strips(&self) -> Result<Vec<Rect>> {
        let (sides, directions) = self.sweep(STRIPS, true)?;
        swept_strips(STRIPS, &sides, &directions)
    }

    /// The `[left, right]` vertices of the start cap, each bend and the end cap, with the direction of each
    /// straight piece between them.
    fn sweep(&self, what: &'static str, closed_allowed: bool) -> Result<(Vec<[Point; 2]>, Vec<Direction>)> {
        if self.width < 0 {
            return Err(Refusal::invalid(what, "the path width cannot be negative"));
        }
        if self.width == 0 {
            return Err(Refusal::unsupported(what, "a zero-width path has no polygonal area"));
        }
        if self.width % 2 != 0 {
            return Err(Refusal::unsupported(what, "an odd width places the outline between integer nanometres"));
        }
        let half_width = i128::from(self.width / 2);
        let (begin, end) = match self.end {
            PathEnd::Flush => (0, 0),
            PathEnd::HalfWidth => (half_width, half_width),
            PathEnd::Extended { begin, end } if begin >= 0 && end >= 0 => (i128::from(begin), i128::from(end)),
            PathEnd::Extended { .. } => return Err(Refusal::unsupported(what, "negative end extensions")),
            PathEnd::Round => return Err(Refusal::unsupported(what, "round ends")),
        };
        let (points, directions) = centreline(what, &self.points)?;
        if !closed_allowed && points.first() == points.last() {
            return Err(Refusal::unsupported(what, "closed centrelines"));
        }
        // There is at least one direction, and one point at each end of the centreline.
        let first = directions[0];
        let last = directions[directions.len() - 1];
        let left_normal = |(dx, dy): Direction| (-dy, dx);
        let mut sides = Vec::with_capacity(points.len());
        sides.push(offset_pair(what, points[0], (-begin * first.0, -begin * first.1), left_normal(first), half_width)?);
        for (&point, turn) in points[1..].iter().zip(directions.windows(2)) {
            // The two perpendicular normals sum to the offset of their line intersection.
            let incoming = left_normal(turn[0]);
            let outgoing = left_normal(turn[1]);
            let corner = (incoming.0 + outgoing.0, incoming.1 + outgoing.1);
            sides.push(offset_pair(what, point, (0, 0), corner, half_width)?);
        }
        sides.push(offset_pair(what, points[points.len() - 1], (end * last.0, end * last.1), left_normal(last), half_width)?);
        Ok((sides, directions))
    }
}

#[cfg(test)]
mod tests {
    use proptest::prelude::*;

    use super::*;
    use crate::{AngleClass, Region, Rotation, Transform, decompose_rectangles};

    fn p(x: i64, y: i64) -> Point {
        Point { x, y }
    }

    fn wire(points: &[(i64, i64)], width: i64, end: PathEnd) -> Path {
        Path { points: points.iter().map(|&(x, y)| p(x, y)).collect(), width, end }
    }

    fn path(points: &[(i64, i64)]) -> Path {
        wire(points, 100, PathEnd::Flush)
    }

    #[test]
    fn manhattan_length() {
        assert_eq!(path(&[(0, 0), (500, 0), (500, -300), (-100, -300)]).length(), Ok(1400));
        assert_eq!(path(&[(7, 7)]).length(), Ok(0));
        assert_eq!(path(&[]).length(), Ok(0));
    }

    #[test]
    fn diagonals_and_overflow_are_refused() {
        assert!(matches!(path(&[(0, 0), (3, 4)]).length(), Err(Refusal::Unsupported { .. })));
        assert_eq!(path(&[(i64::MIN, 0), (i64::MAX, 0)]).length(), Err(Refusal::overflow("geometry::Path::length")));
    }

    #[test]
    fn a_right_angle_has_one_inner_and_one_outer_corner() -> Result<()> {
        let outline = wire(&[(0, 0), (10, 0), (10, 8)], 4, PathEnd::Flush).to_polygon()?;
        assert_eq!(outline.points, [p(0, -2), p(12, -2), p(12, 8), p(8, 8), p(8, 2), p(0, 2)]);
        assert_eq!(outline.signed_area2()?, 2 * 72);
        Ok(())
    }

    #[test]
    fn caps_extend_only_along_their_own_segment() -> Result<()> {
        for (cap, begin, end) in [(PathEnd::Flush, 0, 0), (PathEnd::HalfWidth, 2, 2), (PathEnd::Extended { begin: 3, end: 5 }, 3, 5)] {
            let outline = wire(&[(0, 0), (10, 0), (10, 8)], 4, cap).to_polygon()?;
            assert_eq!(outline.bounding_box()?, Rect::from_corners(p(-begin, -2), p(12, 8 + end)));
            assert_eq!(outline.signed_area2()?, 2 * 4 * i128::from(18 + begin + end));
        }
        Ok(())
    }

    #[test]
    fn repeat_points_and_straight_subdivisions_leave_the_outline_unchanged() -> Result<()> {
        let subdivided = wire(&[(0, 0), (0, 0), (6, 0), (10, 0), (10, 0), (10, 4), (10, 8), (10, 8)], 4, PathEnd::Flush);
        let direct = wire(&[(0, 0), (10, 0), (10, 8)], 4, PathEnd::Flush);
        assert_eq!(subdivided.to_polygon()?, direct.to_polygon()?);
        Ok(())
    }

    #[test]
    fn invalid_dimensions_and_unhandled_end_styles_are_refused() {
        for points in [&[][..], &[(0, 0)], &[(0, 0), (0, 0)]] {
            assert!(matches!(wire(points, 4, PathEnd::Flush).to_polygon(), Err(Refusal::Invalid { .. })));
        }
        let line = [(0, 0), (10, 0)];
        assert!(matches!(wire(&line, -2, PathEnd::Flush).to_polygon(), Err(Refusal::Invalid { .. })));
        for (width, end) in [(0, PathEnd::Flush), (3, PathEnd::Flush), (4, PathEnd::Round), (4, PathEnd::Extended { begin: -1, end: 0 })] {
            assert!(matches!(wire(&line, width, end).to_polygon(), Err(Refusal::Unsupported { .. })));
        }
    }

    #[test]
    fn complex_centrelines_and_collapsing_inner_edges_are_refused() {
        let cases: &[&[(i64, i64)]] = &[
            &[(0, 0), (10, 10)],                               // diagonal
            &[(0, 0), (10, 0), (6, 0)],                        // retrace
            &[(0, 0), (10, 0), (10, 10), (0, 10), (0, 0)],     // closure
            &[(0, 0), (20, 0), (20, 20), (10, 20), (10, -10)], // crossing
            &[(0, 0), (20, 0), (20, 20), (10, 20), (10, 0)],   // endpoint on an earlier segment
            &[(0, 0), (2, 0), (2, 10)],                        // inner edge shrinks to zero
            &[(0, 0), (1, 0), (1, 10)],                        // inner edge reverses
        ];
        for points in cases {
            assert!(matches!(wire(points, 4, PathEnd::Flush).to_polygon(), Err(Refusal::Unsupported { .. })), "{points:?}");
        }
    }

    #[test]
    fn nonadjacent_strips_need_clearance_even_at_their_caps() {
        let returning = |x, y, end| wire(&[(0, 0), (20, 0), (20, 20), (x, 20), (x, y)], 4, end);
        assert!(returning(-3, 2, PathEnd::Flush).to_polygon().is_ok());
        assert!(returning(-2, 5, PathEnd::Flush).to_polygon().is_ok());
        let contacts = [
            returning(-2, 2, PathEnd::Flush),                         // point contact
            returning(-2, 1, PathEnd::Flush),                         // edge contact
            returning(-1, 1, PathEnd::Flush),                         // area overlap
            returning(-2, 5, PathEnd::Extended { begin: 0, end: 3 }), // cap creates contact
        ];
        for wire in contacts {
            assert!(matches!(wire.to_polygon(), Err(Refusal::Unsupported { reason, .. }) if reason.contains("nonadjacent")), "{wire:?}");
        }
    }

    #[test]
    fn outline_coordinates_use_the_full_range_and_never_wrap() -> Result<()> {
        let spanning = wire(&[(i64::MIN, 0), (i64::MAX, 0)], 2, PathEnd::Flush);
        assert_eq!(spanning.to_polygon()?.bounding_box()?, Rect::from_corners(p(i64::MIN, -1), p(i64::MAX, 1)));
        let lateral_overflow = wire(&[(i64::MAX, 0), (i64::MAX, 10)], 2, PathEnd::Flush);
        let cap_overflow = wire(&[(i64::MIN, 0), (0, 0)], 2, PathEnd::HalfWidth);
        assert_eq!(lateral_overflow.to_polygon(), Err(Refusal::overflow(OUTLINE)));
        assert_eq!(cap_overflow.to_polygon(), Err(Refusal::overflow(OUTLINE)));
        let wide = Path { width: i64::MAX - 1, ..spanning };
        assert_eq!(wide.to_polygon()?.bounding_box()?, Rect::from_corners(p(i64::MIN, -wide.width / 2), p(i64::MAX, wide.width / 2)));
        Ok(())
    }

    fn covered(rects: &[Rect]) -> Result<Region> {
        Region::from_rectangles(rects.to_vec())
    }

    #[test]
    fn strips_have_the_square_of_each_bend() -> Result<()> {
        let bent = wire(&[(0, 0), (10, 0), (10, 8)], 4, PathEnd::Flush).to_strips()?;
        assert_eq!(bent, [Rect::from_corners(p(0, -2), p(12, 2)), Rect::from_corners(p(8, -2), p(12, 8))]);
        assert_eq!(covered(&bent)?.area()?, 72);
        let straight = wire(&[(0, 0), (4, 0), (4, 0), (10, 0)], 4, PathEnd::HalfWidth).to_strips()?;
        assert_eq!(straight, [Rect::from_corners(p(-2, -2), p(12, 2))]);
        Ok(())
    }

    #[test]
    fn strips_allow_contacts_and_closed_centrelines_and_refuse_the_rest() -> Result<()> {
        // A ring with flush ends has no square at the point where it starts and ends.
        let ring = [(0, 0), (20, 0), (20, 20), (0, 20), (0, 0)];
        assert_eq!(covered(&wire(&ring, 4, PathEnd::Flush).to_strips()?)?.area()?, 24 * 24 - 16 * 16 - 4);
        assert_eq!(covered(&wire(&ring, 4, PathEnd::HalfWidth).to_strips()?)?.area()?, 24 * 24 - 16 * 16);
        let crossing = wire(&[(0, 0), (20, 0), (20, 20), (10, 20), (10, -10)], 4, PathEnd::Flush);
        assert_eq!(crossing.to_strips()?.len(), 4);
        // A step smaller than the width: the pieces on both sides of it overlap.
        assert_eq!(
            covered(&wire(&[(0, 0), (10, 0), (10, 1), (20, 1)], 4, PathEnd::Flush).to_strips()?)?.bounding_box()?,
            Rect::from_corners(p(0, -2), p(20, 3))
        );

        for (points, width, end) in [
            (&[(0, 0), (1, 0), (1, 10)][..], 4, PathEnd::Flush),
            (&[(0, 0), (2, 0), (2, 10)], 4, PathEnd::Flush),
            (&[(0, 0), (10, 0), (6, 0)], 4, PathEnd::Flush),
            (&[(0, 0), (10, 10)], 4, PathEnd::Flush),
            (&[(0, 0), (10, 0)], 3, PathEnd::Flush),
            (&[(0, 0), (10, 0)], 0, PathEnd::Flush),
            (&[(0, 0), (10, 0)], 4, PathEnd::Round),
            (&[(0, 0), (10, 0)], 4, PathEnd::Extended { begin: 0, end: -1 }),
        ] {
            assert!(matches!(wire(points, width, end).to_strips(), Err(Refusal::Unsupported { what: STRIPS, .. })), "{points:?} {width} {end:?}");
        }
        assert!(matches!(wire(&[(0, 0)], 4, PathEnd::Flush).to_strips(), Err(Refusal::Invalid { .. })));
        assert_eq!(wire(&[(i64::MAX, 0), (i64::MAX, 10)], 2, PathEnd::Flush).to_strips(), Err(Refusal::overflow(STRIPS)));
        Ok(())
    }

    #[test]
    fn strips_of_a_long_wire_take_linear_time() -> Result<()> {
        // A staircase that crosses itself nowhere, with 100,000 points. Checking each pair of pieces would take minutes.
        let points = (0..100_000).map(|i| p((i + 1) / 2 * 10, i / 2 * 10)).collect();
        let wire = Path { points, width: 4, end: PathEnd::Flush };
        assert_eq!(wire.to_strips()?.len(), 99_999);
        Ok(())
    }

    #[test]
    fn a_bend_can_span_both_coordinate_axes() -> Result<()> {
        let (min, max) = (i64::MIN, i64::MAX);
        let wire = wire(&[(min, min + 1), (max - 1, min + 1), (max - 1, max)], 2, PathEnd::Flush);
        let outline = wire.to_polygon()?;
        assert_eq!(outline.points, [p(min, min), p(max, min), p(max, max), p(max - 2, max), p(max - 2, min + 2), p(min, min + 2)]);
        assert_eq!(outline.bounding_box()?, Rect::from_corners(p(min, min), p(max, max)));
        Ok(())
    }

    proptest! {
        #[test]
        fn outlines_preserve_area_and_follow_manhattan_transforms(
            half_width in 1i64..=32,
            lengths in prop::collection::vec(1i64..=100, 1..8),
            begin in 0i64..=64,
            end in 0i64..=64,
            rotation in 0u8..4,
            mirror_x in any::<bool>(),
            x in -1000i64..=1000,
            y in -1000i64..=1000,
        ) {
            let width = 2 * half_width;
            // Alternating positive axes with legs longer than the width give separated bends.
            let mut point = p(0, 0);
            let mut points = vec![point];
            let mut length = 0i64;
            for (index, extra) in lengths.into_iter().enumerate() {
                let leg = extra + width;
                if index % 2 == 0 {
                    point.x += leg;
                } else {
                    point.y += leg;
                }
                points.push(point);
                length += leg;
            }
            let wire = Path { points, width, end: PathEnd::Extended { begin, end } };
            let outline = wire.to_polygon()?;
            prop_assert_eq!(outline.signed_area2()?, 2 * i128::from(width) * i128::from(length + begin + end));
            prop_assert_eq!(outline.angle_class()?, AngleClass::Manhattan);
            prop_assert!(outline.is_simple()?);

            let reversed = Path { points: wire.points.iter().rev().copied().collect(), end: PathEnd::Extended { begin: end, end: begin }, ..wire };
            prop_assert_eq!(reversed.to_polygon()?, outline.clone());

            let transform = Transform { rotation: Rotation::from_quarter_turns(rotation), mirror_x, offset: p(x, y) };
            let placed = Path { points: wire.points.iter().map(|&point| transform.apply(point)).collect::<Result<Vec<_>>>()?, ..wire };
            prop_assert_eq!(placed.to_polygon()?, outline.transformed(&transform)?.normalized()?);
        }

        #[test]
        fn accepted_paths_with_mixed_turns_have_simple_outlines(
            half_width in 1i64..=8,
            legs in prop::collection::vec((any::<bool>(), 1i64..=50), 2..10),
        ) {
            let mut point = p(0, 0);
            let mut points = vec![point];
            for (index, &(positive, length)) in legs.iter().enumerate() {
                let offset = if positive { length } else { -length };
                if index % 2 == 0 {
                    point.x += offset;
                } else {
                    point.y += offset;
                }
                points.push(point);
            }
            let wire = Path { points, width: 2 * half_width, end: PathEnd::Flush };
            match wire.to_polygon() {
                Ok(outline) => {
                    prop_assert!(outline.is_simple()?);
                    prop_assert_eq!(outline.signed_area2()?, 2 * i128::from(wire.width) * i128::from(wire.length()?));
                    prop_assert_eq!(covered(&wire.to_strips()?)?, covered(&decompose_rectangles(&outline)?)?);
                }
                Err(Refusal::Unsupported { .. }) => {}
                Err(error) => prop_assert!(false, "unexpected refusal: {error}"),
            }
        }
    }
}
