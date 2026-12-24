//! Boundaries with sloped edges that touch themselves.

use proptest::prelude::*;

use super::*;
use crate::encode_gds;

type Points = Vec<(i64, i64)>;

fn closed(points: &[(i64, i64)], scale: i64) -> Vec<(i32, i32)> {
    let coordinate = |value: i64| i32::try_from(value * scale).unwrap();
    points.iter().chain(points.first()).map(|&(x, y)| (coordinate(x), coordinate(y))).collect()
}

/// Twice the area that a contour encloses, counter-clockwise.
fn doubled_area(points: &[(i64, i64)]) -> i128 {
    let next = points.iter().cycle().skip(1);
    points.iter().zip(next).map(|(&(ax, ay), &(bx, by))| i128::from(ax) * i128::from(by) - i128::from(ay) * i128::from(bx)).sum()
}

/// The points of imported shapes, which all have to be simple counter-clockwise polygons.
fn polygons(shapes: &[(LayerId, Geometry)]) -> Result<Vec<Points>> {
    shapes
        .iter()
        .map(|(layer, geometry)| {
            let Geometry::Polygon(polygon) = geometry else {
                return Err(Refusal::invalid("test", format!("expected a polygon, not {geometry:?}")));
            };
            assert!(polygon.is_simple()? && polygon.signed_area2()? > 0 && *layer == METAL, "{polygon:?}");
            Ok(polygon.points.iter().map(|point| (point.x, point.y)).collect())
        })
        .collect()
}

fn import(units: &[u8; 16], points: &[(i32, i32)]) -> Result<(Vec<Points>, ImportReport)> {
    let (shapes, report) = import_elements(units, &boundary(points))?;
    Ok((polygons(&shapes)?, report))
}

/// How often a contour winds around the point that is `step` small steps away from the corner `(x, y)`.
///
/// There are 10,007 steps to a nanometre, and one goes 1 to the right and 121 up, wrapping around within
/// the square nanometre. A line between whole nanometres that are less than 80 apart then never goes
/// through the point: 121 times its run minus its rise would have to be a multiple of 10,007, which is a
/// prime number.
fn winding(contour: &[(i64, i64)], (x, y): (i64, i64), step: i64) -> i64 {
    const STEPS: i64 = 10_007;
    let (x, y) = (x * STEPS + step % STEPS, y * STEPS + 121 * step % STEPS);
    let next = contour.iter().cycle().skip(1);
    let edges = contour.iter().zip(next).map(|(&(ax, ay), &(bx, by))| ((ax * STEPS, ay * STEPS), (bx * STEPS, by * STEPS)));
    edges
        .filter(|&((_, from), (_, to))| (from > y) != (to > y))
        .map(|((ax, ay), (bx, by))| {
            let side = i128::from(bx - ax) * i128::from(y - ay) - i128::from(by - ay) * i128::from(x - ax);
            assert_ne!(side, 0);
            let direction = (by - ay).signum();
            if side.signum() == i128::from(direction) { direction } else { 0 }
        })
        .sum()
}

/// Points in every square nanometre around some contours.
fn samples(contour: &[(i64, i64)]) -> impl Iterator<Item = ((i64, i64), i64)> {
    let (mut low, mut high) = ((0, 0), (0, 0));
    for &(x, y) in contour {
        low = (low.0.min(x), low.1.min(y));
        high = (high.0.max(x), high.1.max(y));
    }
    (low.0..high.0).flat_map(move |x| (low.1..high.1).map(move |y| (x, y))).flat_map(|corner| [97, 1_999, 5_003, 7_919].map(|step| (corner, step)))
}

#[test]
fn a_ring_with_a_cut_line_becomes_two_polygons() -> Result<()> {
    // A ring that reaches its hole along a sloped cut line, in both directions.
    let mut ring = vec![(0, 0), (30, 0), (15, 30), (15, 20), (20, 10), (10, 10), (15, 20), (15, 30)];
    let expected = [vec![(0, 0), (30, 0), (20, 10), (10, 10), (15, 20), (15, 30)], vec![(30, 0), (15, 30), (15, 20), (20, 10)]];
    for _ in 0..2 {
        let (shapes, report) = import(&CONVENTIONAL_UNITS, &closed(&ring, 1))?;
        assert_eq!(shapes, expected);
        assert_eq!(shapes.iter().map(|shape| doubled_area(shape)).sum::<i128>(), 900 - 100);
        let warning = "BOUNDARY elements with sloped edges that touch themselves and became simple polygons, with the same area: 1, \
                       first at byte 102 in structure \"BOX$?\"";
        assert_eq!(report.warnings, [warning]);
        assert!(report.unsupported.is_empty());
        ring.reverse();
    }

    // The same with repeated points, a spike and a second hole that touches the first one.
    let messy = [
        (0, 0),
        (0, 0),
        (30, 0),
        (37, -9),
        (30, 0),
        (15, 30),
        (15, 20),
        (20, 10),
        (22, 3),
        (18, 3),
        (20, 10),
        (10, 10),
        (15, 20),
        (15, 20),
        (15, 30),
    ];
    let (shapes, report) = import(&CONVENTIONAL_UNITS, &closed(&messy, 1))?;
    assert_eq!(shapes.iter().map(|shape| doubled_area(shape)).sum::<i128>(), 900 - 100 - 28);
    assert!((2..=3).contains(&shapes.len()), "{shapes:?}");
    assert_eq!(report.warnings.len(), 2, "{:?}", report.warnings);
    Ok(())
}

#[test]
fn parts_that_only_share_a_point_are_separate_polygons() -> Result<()> {
    let (shapes, _) = import(&CONVENTIONAL_UNITS, &[(0, 0), (6, 0), (3, 4), (6, 8), (0, 8), (3, 4), (0, 0)])?;
    assert_eq!(shapes, [vec![(0, 0), (6, 0), (3, 4)], vec![(3, 4), (6, 8), (0, 8)]]);
    Ok(())
}

/// A square with its corners cut off, counter-clockwise from the lower left.
fn octagon(reach: i64, chamfer: i64) -> Points {
    let cut = reach - chamfer;
    vec![(-cut, -reach), (cut, -reach), (reach, -cut), (reach, cut), (cut, reach), (-cut, reach), (-reach, cut), (-reach, -cut)]
}

/// One boundary around the area between two outlines with as many points each. It is drawn in sectors,
/// with a cut line between any two of them.
fn ring_in_sectors(outer: &[(i64, i64)], hole: &[(i64, i64)], cuts: &[usize]) -> Points {
    let count = outer.len();
    let mut points = Vec::new();
    for ends in cuts.windows(2) {
        points.push(outer[cuts[0] % count]);
        points.extend((ends[0]..=ends[1]).map(|index| outer[index % count]));
        points.extend((ends[0]..=ends[1]).rev().map(|index| hole[index % count]));
        points.push(outer[ends[0] % count]);
    }
    points
}

#[test]
fn a_chamfered_seal_ring_keeps_its_area_at_every_scale() -> Result<()> {
    // The outside reaches the limits of the format, or 2^31 - 1 metres.
    const LARGEST: i64 = i32::MAX as i64;
    let (metre, five_nm) = (units("3e4189374bc6a7f0 4110000000000000"), units(FIVE_NM));
    for (units, unit) in [(CONVENTIONAL_UNITS, 1), (five_nm, 5), (metre, 1_000_000_000)] {
        for (reach, width, chamfer) in [(LARGEST, 9, 40), (LARGEST, 1_000_000, 70_000_000), (2_000, 100, 400)] {
            let (outer, hole) = (octagon(reach, chamfer), octagon(reach - width, chamfer));
            let expected = doubled_area(&outer) - doubled_area(&hole);
            let mut results = Vec::new();
            for cuts in [vec![0, 8], vec![5, 13], vec![0, 4, 8], vec![1, 2, 5, 9], (0..=8).collect()] {
                let mut points = ring_in_sectors(&outer, &hole, &cuts);
                assert_eq!(doubled_area(&points), expected);
                for _ in 0..2 {
                    results.push(import(&units, &closed(&points, 1))?.0);
                    points.reverse();
                }
            }
            let area: i128 = results[0].iter().map(|shape| doubled_area(shape)).sum();
            assert_eq!(area, expected * unit * unit);
            assert_eq!(results[0].len(), 2);
            assert!(results.iter().all(|shapes| *shapes == results[0]), "the cut lines and the direction change nothing");
        }
    }
    Ok(())
}

#[test]
fn what_programs_fill_differently_is_refused_by_name_and_place() -> Result<()> {
    let cases: [(&[(i64, i64)], &str); 6] = [
        (&[(0, 0), (3, 3), (0, 3), (3, 0)], "the contour crosses itself, where its line from (0, 0) to (3, 3) meets its line from (3, 0) to (0, 3)"),
        (&[(0, 0), (9, 0), (3, 9), (0, 0), (4, 1), (2, 3)], "the contour winds more than once around an area beside its line from (0, 0) to (2, 3)"),
        (&[(0, 0), (6, 0), (3, 4), (0, 8), (6, 8), (3, 4)], "the contour winds the other way than around the rest"),
        // A ring whose hole runs the same way as the outside is filled in the middle, once or twice.
        (&[(0, 0), (30, 0), (15, 30), (15, 20), (10, 10), (20, 10), (15, 20), (15, 30)], "the contour winds more than once around an area"),
        (&[(0, 0), (0, 9), (6, 0), (0, 0), (0, 9), (6, 0)], "the contour winds more than once around an area"),
        (&[(0, 0), (4, 1), (2, 3), (4, 1), (0, 0), (-3, 5)], "BOUNDARY encloses no area"),
    ];
    for (points, reason) in cases {
        let mut stream = header(&CONVENTIONAL_UNITS);
        stream.extend(boundary(&closed(points, 1)));
        // The boundary starts at byte 102 and its XY record at byte 118.
        invalid(&complete(stream), "at byte 118, BOUNDARY ")?;
        let mut stream = header(&CONVENTIONAL_UNITS);
        stream.extend(boundary(&closed(points, 1)));
        invalid(&complete(stream), reason)?;
    }
    Ok(())
}

/// The points in a refusal are not the numbers in the file unless its unit is a nanometre.
#[test]
fn a_refusal_gives_the_unit_of_its_points() -> Result<()> {
    let crossing = boundary(&closed(&[(0, 0), (3, 3), (0, 3), (3, 0)], 1));
    let twice = boundary(&closed(&[(0, 0), (9, 0), (3, 9), (0, 0), (4, 1), (2, 3)], 1));
    for (element, reason) in [
        (crossing, "its line from (0, 0) to (15, 15) meets its line from (15, 0) to (0, 15), in nanometres"),
        (twice, "an area beside its line from (0, 0) to (10, 15), in nanometres"),
    ] {
        let mut stream = header(&units(FIVE_NM));
        stream.extend(element);
        invalid(&complete(stream), reason)?;
    }
    Ok(())
}

/// The shapes of one structure after an export and another import.
fn exported_again(points: &[(i32, i32)]) -> Result<Vec<Points>> {
    let (mut database, library) = destination()?;
    let mut stream = header(&CONVENTIONAL_UNITS);
    stream.extend(boundary(points));
    let report = read_gds(complete(stream).as_slice(), &mut database, library, &mapping())?;
    let options = GdsOptions {
        library_name: "LAB".into(),
        top_cells: report.cells,
        db_units_per_user_unit: 1000,
        layer_map: BTreeMap::from([(METAL, METAL_PAIR)]),
        limits: GdsLimits::Release6,
    };
    let bytes = encode_gds(&database, &options)?;
    let (mut again, library) = destination()?;
    let report = read_gds(bytes.as_slice(), &mut again, library, &mapping())?;
    assert!(report.warnings.is_empty(), "{:?}", report.warnings);
    let shapes: Vec<_> = layout(&again, report.cells[0])?.shapes.values().map(|shape| (shape.layer, shape.geometry.clone())).collect();
    polygons(&shapes)
}

/// An outline around the origin: twelve directions in the order of their angle, with a length each.
fn star(lengths: &[i64]) -> Points {
    const DIRECTIONS: [(i64, i64); 12] = [(3, 0), (3, 1), (2, 2), (1, 3), (0, 3), (-1, 3), (-2, 2), (-3, 1), (-3, -1), (-2, -3), (1, -3), (3, -2)];
    DIRECTIONS.iter().zip(lengths).map(|(&(x, y), &length)| (x * length, y * length)).collect()
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(512))]

    /// Rings with cut lines anywhere, repeated points and spikes. There can be an island in the hole, with
    /// a hole of its own. The shapes have to cover just what the ring does, before and after an export.
    #[test]
    fn rings_with_cut_lines_cover_just_the_ring(
        lengths in prop::collection::vec(1i64..=6, 12),
        // How much shorter the outline of each hole and island is than the one around it, which it can touch.
        steps in prop::collection::vec(prop::collection::vec(0i64..=2, 12), 1..4),
        cuts in prop::collection::vec(any::<(prop::sample::Index, prop::sample::Index)>(), 3),
        extras in prop::collection::vec((any::<prop::sample::Index>(), -20i64..20, -20i64..20), 0..3),
        reverse in any::<bool>(),
    ) {
        let mut contour = star(&lengths);
        let contours = steps.iter().scan(lengths, |lengths, steps| {
            lengths.iter_mut().zip(steps).for_each(|(length, step)| *length = (*length - step).max(1));
            Some(star(lengths))
        });
        for (index, (mut other, (from, to))) in contours.zip(&cuts).enumerate() {
            if index % 2 == 0 {
                other.reverse();
            }
            let start = to.index(other.len());
            other.rotate_left(start);
            let from = from.index(contour.len());
            let ends = [other[0], contour[from]];
            contour.splice(from + 1..from + 1, other.into_iter().chain(ends));
        }
        let expected = doubled_area(&contour);
        for (at, x, y) in extras {
            // A line to anywhere and back.
            let at = at.index(contour.len());
            contour.splice(at + 1..at + 1, [(x, y), contour[at]]);
        }
        prop_assert_eq!(doubled_area(&contour), expected);
        if reverse {
            contour.reverse();
        }

        if expected == 0 {
            // The hole is as large as the outline around it.
            prop_assert!(import(&CONVENTIONAL_UNITS, &closed(&contour, 1)).is_err());
            return Ok(());
        }
        let (shapes, _) = import(&CONVENTIONAL_UNITS, &closed(&contour, 1))?;
        prop_assert_eq!(shapes.iter().map(|shape| doubled_area(shape)).sum::<i128>(), expected);
        prop_assert!(shapes.iter().flatten().all(|point| contour.contains(point)));
        for (corner, step) in samples(&contour) {
            let covered: i64 = shapes.iter().map(|shape| winding(shape, corner, step)).sum();
            prop_assert_eq!(covered, winding(&contour, corner, step).abs(), "at {:?} and {}", corner, step);
        }
        prop_assert_eq!(exported_again(&closed(&contour, 1))?, shapes);
    }

    /// Random points give every kind of contact. What is imported has to cover what the contour winds
    /// around, and that may not be twice or in both directions.
    #[test]
    fn random_contours_are_covered_or_refused(points in prop::collection::vec((0i64..5, 0i64..5), 3..8), scale in 1i64..3) {
        let points: Points = points.into_iter().map(|(x, y)| (x * scale, y * scale + x)).collect();
        let windings: Vec<_> = samples(&points).map(|(corner, step)| (corner, step, winding(&points, corner, step))).collect();
        let once = |direction: i64| windings.iter().all(|&(_, _, turns)| turns == 0 || turns == direction);
        let mut stream = header(&CONVENTIONAL_UNITS);
        stream.extend(boundary(&closed(&points, 1)));
        let (mut database, library) = destination()?;
        match read_gds(complete(stream).as_slice(), &mut database, library, &mapping()) {
            Ok(report) => {
                prop_assert!(once(1) || once(-1));
                let shapes = layout(&database, report.cells[0])?.shapes.values();
                let shapes: Vec<Points> = shapes
                    .map(|shape| match &shape.geometry {
                        Geometry::Rect(rect) => rect.to_polygon(),
                        Geometry::Polygon(polygon) => Ok(polygon.clone()),
                        other => Err(Refusal::invalid("test", format!("{other:?}"))),
                    })
                    .map(|polygon| Ok(polygon?.points.iter().map(|point| (point.x, point.y)).collect()))
                    .collect::<Result<_>>()?;
                prop_assert_eq!(shapes.iter().map(|shape| doubled_area(shape)).sum::<i128>(), doubled_area(&points).abs());
                for (corner, step, turns) in windings {
                    prop_assert_eq!(shapes.iter().map(|shape| winding(shape, corner, step)).sum::<i64>(), turns.abs());
                }
            }
            Err(refusal) => prop_assert!(refusal.to_string().contains("at byte 118, BOUNDARY "), "{}", refusal),
        }
    }
}
