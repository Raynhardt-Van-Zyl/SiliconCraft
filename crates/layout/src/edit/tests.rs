use proptest::prelude::*;
use siliconcraft_database::ViewKind;
use siliconcraft_geometry::PathEnd;
use siliconcraft_pdk::{LayerId, PdkLock, Qualification};

use super::*;

const METAL: LayerId = LayerId(1);
const EDGES: [AlignEdge; 6] = [AlignEdge::Left, AlignEdge::Right, AlignEdge::Top, AlignEdge::Bottom, AlignEdge::CentreX, AlignEdge::CentreY];

fn p(x: Coord, y: Coord) -> Point {
    Point { x, y }
}

fn rect(x0: Coord, y0: Coord, x1: Coord, y1: Coord) -> Rect {
    Rect { min: p(x0, y0), max: p(x1, y1) }
}

fn polygon(points: &[(Coord, Coord)]) -> Geometry {
    Geometry::Polygon(Polygon { points: points.iter().map(|&(x, y)| p(x, y)).collect() })
}

fn wire(points: &[(Coord, Coord)], width: Coord, end: PathEnd) -> Geometry {
    Geometry::Path(Path { points: points.iter().map(|&(x, y)| p(x, y)).collect(), width, end })
}

fn label(x: Coord, y: Coord) -> Geometry {
    Geometry::Label { at: p(x, y), text: "tag".into() }
}

/// A layout holding these shapes, with their ids in the same order.
fn layout_of(shapes: impl IntoIterator<Item = Geometry>) -> Result<(Database, ViewId, Vec<ShapeId>)> {
    let mut database = Database::new()?;
    let library = database.create_library("lib")?;
    let cell = database.create_cell(library, "top")?;
    let view = database.add_view(cell, ViewKind::Layout)?;
    let ids = shapes.into_iter().map(|geometry| database.insert_shape(view, METAL, geometry)).collect::<Result<Vec<_>>>()?;
    Ok((database, view, ids))
}

fn technology(grid: Coord) -> Technology {
    Technology {
        name: "test".into(),
        process: "test".into(),
        lock: PdkLock { name: "test".into(), version: "1".into(), sha256: String::new() },
        qualification: Qualification::Experimental,
        grid,
        layers: vec![],
        vias: vec![],
        rules: vec![],
        devices: vec![],
        corners: vec![],
        parasitics: None,
    }
}

/// Which of these shapes are off the grid, by position.
fn off_grid_of(shapes: &[Geometry], grid: Coord) -> Result<Vec<usize>> {
    let (database, view, ids) = layout_of(shapes.iter().cloned())?;
    let found = off_grid(&database, view, &technology(grid))?;
    Ok(ids.iter().enumerate().filter(|(_, id)| found.contains(id)).map(|(index, _)| index).collect())
}

fn reason(refusal: Refusal) -> String {
    match refusal {
        Refusal::Unsupported { reason, .. } | Refusal::Invalid { reason, .. } => reason,
        other => panic!("expected a refusal with a reason, not {other}"),
    }
}

#[test]
fn align_moves_shapes_to_the_selections_edges_and_centres_without_editing() -> Result<()> {
    let (database, view, ids) = layout_of([Geometry::Rect(rect(0, 0, 4, 2)), Geometry::Rect(rect(10, 4, 12, 12))])?;
    let before = database.clone();
    let (a, b) = (ids[0], ids[1]);
    let cases = [
        (AlignEdge::Left, vec![(b, rect(0, 4, 2, 12))]),
        (AlignEdge::Right, vec![(a, rect(8, 0, 12, 2))]),
        (AlignEdge::Top, vec![(a, rect(0, 10, 4, 12))]),
        (AlignEdge::Bottom, vec![(b, rect(10, 0, 12, 8))]),
        (AlignEdge::CentreX, vec![(a, rect(4, 0, 8, 2)), (b, rect(5, 4, 7, 12))]),
        (AlignEdge::CentreY, vec![(a, rect(0, 5, 4, 7)), (b, rect(10, 2, 12, 10))]),
    ];
    for (edge, expected) in cases {
        let expected: Vec<_> = expected.into_iter().map(|(shape, r)| ShapeEdit { shape, geometry: Geometry::Rect(r) }).collect();
        assert_eq!(align(&database, view, &[a, b], edge)?, expected, "{edge:?}");
        assert_eq!(align(&database, view, &[b, a], edge)?, expected, "{edge:?}, selected in the other order");
        assert!(align(&database, view, &[a], edge)?.is_empty(), "one shape is already in place: {edge:?}");
    }
    assert_eq!(database, before);
    Ok(())
}

#[test]
fn align_bounds_paths_by_their_outline_and_labels_by_their_anchor() -> Result<()> {
    let end = PathEnd::Extended { begin: 3, end: 5 };
    // The path's outline spans x 7 to 25 and y 8 to 12. The unselected shape is ignored.
    let shapes = [wire(&[(10, 10), (20, 10)], 4, end), polygon(&[(0, 0), (6, 0), (0, 6)]), label(-2, 40), Geometry::Rect(rect(-90, -90, 90, 90))];
    let (database, view, ids) = layout_of(shapes)?;
    let selection = &ids[..3];
    let edit = |index: usize, geometry| ShapeEdit { shape: ids[index], geometry };
    assert_eq!(
        align(&database, view, selection, AlignEdge::Left)?,
        [edit(0, wire(&[(1, 10), (11, 10)], 4, end)), edit(1, polygon(&[(-2, 0), (4, 0), (-2, 6)]))]
    );
    assert_eq!(align(&database, view, selection, AlignEdge::Right)?, [edit(1, polygon(&[(19, 0), (25, 0), (19, 6)])), edit(2, label(25, 40))]);
    assert_eq!(align(&database, view, selection, AlignEdge::Bottom)?, [edit(0, wire(&[(10, 2), (20, 2)], 4, end)), edit(2, label(-2, 0))]);
    Ok(())
}

#[test]
fn align_refuses_a_bad_selection_and_names_the_shape_that_cannot_move_exactly() -> Result<()> {
    let shapes = [Geometry::Rect(rect(0, 0, 10, 10)), Geometry::Rect(rect(0, 0, 3, 4)), wire(&[(0, 0), (5, 5)], 2, PathEnd::Flush)];
    let (mut database, view, ids) = layout_of(shapes)?;
    let cell = database.view(view)?.cell;
    let schematic = database.add_view(cell, ViewKind::Schematic)?;
    let library = database.cell(cell)?.library;
    let other_cell = database.create_cell(library, "other")?;
    let other_view = database.add_view(other_cell, ViewKind::Layout)?;
    let elsewhere = database.insert_shape(other_view, METAL, Geometry::Rect(rect(0, 0, 1, 1)))?;

    for edge in EDGES {
        for selection in [&[][..], &[ids[0], ids[1], ids[0]], &[ids[0], elsewhere]] {
            assert!(matches!(align(&database, view, selection, edge), Err(Refusal::Invalid { .. })), "{edge:?} {selection:?}");
        }
        assert!(matches!(align(&database, schematic, &ids[..1], edge), Err(Refusal::Invalid { .. })));
        let unsupported = align(&database, view, &ids, edge).map_err(reason);
        assert!(unsupported.is_err_and(|reason| reason.contains(&format!("{:?}", ids[2])) && reason.contains("non-Manhattan")));
    }
    // The 3 nm wide shape cannot share a centre with the 10 nm wide selection.
    let half = align(&database, view, &ids[..2], AlignEdge::CentreX).map_err(reason);
    assert!(half.is_err_and(|reason| reason.contains(&format!("{:?}", ids[1])) && reason.contains("7/2 nm")));
    assert_eq!(align(&database, view, &ids[..2], AlignEdge::CentreY)?, [ShapeEdit { shape: ids[1], geometry: Geometry::Rect(rect(0, 3, 3, 7)) }]);
    Ok(())
}

#[test]
fn snap_moves_every_kind_of_vertex_with_ties_away_from_zero() -> Result<()> {
    let ends = PathEnd::Extended { begin: 5, end: 0 };
    let cases = [
        (Geometry::Rect(rect(-5, 4, 5, 16)), Geometry::Rect(rect(-10, 0, 10, 20))),
        (polygon(&[(1, 1), (21, 1), (21, 9), (1, 9)]), polygon(&[(0, 0), (20, 0), (20, 10), (0, 10)])),
        // A 45-degree corner that still fits, and a slope with no angle to keep.
        (polygon(&[(1, 1), (31, 1), (1, 31)]), polygon(&[(0, 0), (30, 0), (0, 30)])),
        (polygon(&[(1, 1), (31, 2), (4, 58)]), polygon(&[(0, 0), (30, 0), (0, 60)])),
        (wire(&[(1, 1), (49, 1), (49, 52)], 20, PathEnd::HalfWidth), wire(&[(0, 0), (50, 0), (50, 50)], 20, PathEnd::HalfWidth)),
        (label(14, -15), label(10, -20)),
    ];
    for (geometry, expected) in cases {
        assert_eq!(snap(&geometry, 10)?, expected, "{geometry:?}");
        assert_eq!(snap(&expected, 10)?, expected, "snapping again changes nothing");
    }
    // Width and explicit extensions stay as drawn.
    assert_eq!(snap(&wire(&[(1, 1), (49, 1)], 10, ends), 5)?, wire(&[(0, 0), (50, 0)], 10, ends));
    Ok(())
}

#[test]
fn snap_merges_vertices_only_when_something_moves() -> Result<()> {
    // The 2 nm chamfer and the 1 nm jog each land on one grid point.
    let chamfered = polygon(&[(0, 0), (19, 0), (21, 2), (21, 10), (20, 10), (20, 20), (0, 20), (0, 1)]);
    assert_eq!(snap(&chamfered, 10)?, polygon(&[(0, 0), (20, 0), (20, 10), (20, 20), (0, 20)]));
    let jogged = wire(&[(0, 0), (60, 0), (60, 1), (120, 1)], 20, PathEnd::Flush);
    assert_eq!(snap(&jogged, 10)?, wire(&[(0, 0), (60, 0), (120, 0)], 20, PathEnd::Flush));

    let repeated = polygon(&[(0, 0), (20, 0), (20, 0), (20, 20), (0, 20), (0, 0)]);
    assert_eq!(snap(&repeated, 10)?, repeated);
    Ok(())
}

#[test]
fn snap_refuses_a_result_that_is_degenerate_or_changes_shape() {
    let cases = [
        (Geometry::Rect(rect(1, 0, 4, 50)), "no positive width"),
        (Geometry::Rect(rect(0, 1, 50, 4)), "no positive width"),
        (Geometry::Rect(rect(0, 0, 0, 50)), "no positive width"),
        (Geometry::Rect(rect(50, 0, 0, 50)), "no positive width"),
        (polygon(&[]), "degenerate or self-intersecting"),
        (polygon(&[(0, 0), (40, 40), (40, 0), (0, 40)]), "degenerate or self-intersecting"),
        (polygon(&[(1, 1), (3, 1), (3, 3)]), "collapses or touches"),
        // A 2 nm slot closes.
        (polygon(&[(0, 0), (60, 0), (60, 50), (32, 50), (32, 20), (30, 20), (30, 50), (0, 50)]), "collapses or touches"),
        // C crosses the line from A to B when they round apart.
        (polygon(&[(0, 0), (40, 14), (20, 6)]), "inside out"),
        (polygon(&[(0, 0), (14, 0), (28, 14), (0, 14)]), "Diagonal45 polygon becomes Any"),
        (wire(&[(0, 0), (4, 0)], 20, PathEnd::Flush), "two distinct points"),
        (wire(&[], 20, PathEnd::Flush), "two distinct points"),
        // Legs 28 nm apart end up 20 nm apart, one width, which closes the gap between them.
        (wire(&[(0, 6), (80, 6), (80, 34), (0, 34)], 20, PathEnd::Flush), "collapses or reverses"),
        (wire(&[(0, 0), (50, 50)], 20, PathEnd::Flush), "non-Manhattan"),
        (wire(&[(0, 0), (50, 0)], 20, PathEnd::Round), "round ends"),
        (wire(&[(0, 0), (50, 0)], 0, PathEnd::Flush), "zero-width"),
        (wire(&[(0, 0), (50, 0)], -15, PathEnd::Flush), "cannot be negative"),
    ];
    for (geometry, expected) in cases {
        let refusal = snap(&geometry, 10).map_err(reason);
        assert!(refusal.as_ref().is_err_and(|reason| reason.contains(expected)), "{geometry:?}: {refusal:?}");
    }
}

#[test]
fn snap_refuses_a_path_whose_width_or_ends_keep_its_outline_off_the_grid() {
    let line = [(1, 0), (49, 0)];
    for (width, end) in [
        (10, PathEnd::Flush),
        (15, PathEnd::Flush),
        (30, PathEnd::HalfWidth),
        (20, PathEnd::Extended { begin: 0, end: 5 }),
        (20, PathEnd::Extended { begin: 5, end: 0 }),
    ] {
        let refusal = snap(&wire(&line, width, end), 10).map_err(reason);
        assert!(refusal.as_ref().is_err_and(|reason| reason.contains("outline off the 10 nm grid")), "{width} {end:?}: {refusal:?}");
    }
    // The outline of this path starts on the grid. Its centreline does not, and cannot join it.
    assert!(snap(&wire(&[(0, 5), (50, 5)], 10, PathEnd::Flush), 10).is_err());
}

#[test]
fn snap_refuses_to_turn_an_end_extension() -> Result<()> {
    // The 4 nm end leg collapses, so a 40 nm extension along it would swing round to the next leg.
    let (begin_leg, end_leg) = ([(0, 0), (4, 0), (4, 50)], [(4, 50), (4, 0), (0, 0)]);
    let cap = |begin, end| PathEnd::Extended { begin, end };
    for path in [wire(&begin_leg, 20, cap(40, 0)), wire(&end_leg, 20, cap(0, 40))] {
        assert_eq!(path.bounding_box()?, rect(-40, -10, 14, 50));
        let refusal = snap(&path, 10).map_err(reason);
        assert!(refusal.as_ref().is_err_and(|reason| reason.contains("changes direction")), "{path:?}: {refusal:?}");
    }
    // The extension at the other end keeps its leg, and a square cap is the same either way.
    for end in [cap(0, 40), cap(10, 40), PathEnd::HalfWidth] {
        assert_eq!(snap(&wire(&begin_leg, 20, end), 10)?, wire(&[(0, 0), (0, 50)], 20, end));
    }
    // A leg that collapses into one running the same way leaves the extension where it was.
    let jogged = wire(&[(0, 0), (4, 0), (4, 3), (90, 3)], 2, cap(40, 40));
    assert_eq!(snap(&jogged, 1)?, jogged);
    let jogged = wire(&[(0, 0), (4, 0), (4, 3), (90, 3)], 20, cap(40, 40));
    assert_eq!(snap(&jogged, 10)?, wire(&[(0, 0), (90, 0)], 20, cap(40, 40)));
    Ok(())
}

#[test]
fn snap_checks_the_grid_and_the_coordinate_range() -> Result<()> {
    let (lo, hi) = (Coord::MIN, Coord::MAX);
    for geometry in [Geometry::Rect(rect(0, 0, 9, 9)), polygon(&[(0, 0), (9, 0), (0, 9)]), wire(&[(0, 0), (9, 0)], 2, PathEnd::Flush), label(0, 0)] {
        for grid in [0, -5, lo] {
            assert!(matches!(snap(&geometry, grid), Err(Refusal::Invalid { .. })), "{geometry:?} on {grid}");
        }
    }
    let full = [(lo, lo), (hi, lo), (hi, hi), (lo, hi)];
    assert_eq!(snap(&polygon(&full), 1)?, polygon(&full));
    // The nearest multiples of 4 to these limits are MIN itself and MAX + 1.
    for geometry in [Geometry::Rect(rect(lo, lo, hi, hi)), polygon(&full), label(hi, 0), wire(&[(lo, 0), (hi, 0)], 8, PathEnd::Flush)] {
        assert!(matches!(snap(&geometry, 4), Err(Refusal::Overflow { .. })), "{geometry:?}");
    }
    let inside = [(lo, lo), (hi - 2, lo), (hi - 2, hi - 2), (lo, hi - 2)];
    let snapped = [(lo, lo), (hi - 3, lo), (hi - 3, hi - 3), (lo, hi - 3)];
    assert_eq!(snap(&polygon(&inside), 4)?, polygon(&snapped));
    Ok(())
}

#[test]
fn off_grid_lists_shapes_with_a_vertex_or_outline_corner_off_the_grid() -> Result<()> {
    let line = [(0, 0), (50, 0)];
    let on = [
        Geometry::Rect(rect(-10, 0, 20, 5)),
        polygon(&[(0, 0), (5, 0), (15, 20)]),
        wire(&line, 10, PathEnd::HalfWidth),
        wire(&line, 20, PathEnd::Extended { begin: 5, end: 15 }),
        label(1, 1),
    ];
    let off = [
        Geometry::Rect(rect(0, 0, 21, 5)),
        Geometry::Rect(rect(0, 0, 0, 3)),
        polygon(&[(0, 0), (5, 0), (15, 21)]),
        wire(&[(0, 1), (50, 1)], 10, PathEnd::Flush),
        wire(&line, 6, PathEnd::Flush),
        wire(&line, 5, PathEnd::Flush),
        wire(&line, Coord::MAX, PathEnd::Flush),
        wire(&line, 10, PathEnd::Extended { begin: 5, end: 7 }),
        // A straight subdivision is a stored vertex too.
        wire(&[(0, 0), (7, 0), (50, 0)], 10, PathEnd::Flush),
        // One vertex off the grid settles it, although the outline is unsupported.
        wire(&[(0, 0), (51, 51)], 10, PathEnd::Round),
    ];
    let shapes: Vec<_> = on.iter().chain(&off).cloned().collect();
    assert_eq!(off_grid_of(&shapes, 5)?, (on.len()..shapes.len()).collect::<Vec<_>>());
    // Every whole coordinate is on a 1 nm grid, so only the odd widths are left.
    assert_eq!(off_grid_of(&shapes[..shapes.len() - 1], 1)?, [on.len() + 5, on.len() + 6]);

    let (database, view, _) = layout_of(shapes)?;
    let found = off_grid(&database, view, &technology(5))?;
    assert!(found.is_sorted());
    Ok(())
}

#[test]
fn off_grid_lists_an_odd_width_wire_whose_legs_nearly_meet() -> Result<()> {
    // Legs 10 nm apart leave a 1 nm gap at width 9 and would touch at width 10. At any odd width
    // the sides are off the grid, whether or not the legs overlap.
    let hairpin = |width| wire(&[(0, 0), (50, 0), (50, 10), (0, 10)], width, PathEnd::Flush);
    for width in [9, 11, 21] {
        assert_eq!(off_grid_of(&[hairpin(width)], 5)?, [0], "{width}");
    }
    assert!(matches!(off_grid_of(&[hairpin(10)], 5), Err(Refusal::Unsupported { .. })));
    Ok(())
}

#[test]
fn off_grid_refuses_what_it_cannot_check() -> Result<()> {
    let clean = Geometry::Rect(rect(0, 0, 5, 5));
    for (end, points, width, expected) in [
        (PathEnd::Flush, vec![(0, 0), (50, 50)], 10, "non-Manhattan"),
        (PathEnd::Round, vec![(0, 0), (50, 0)], 10, "round ends"),
        (PathEnd::Round, vec![(0, 0), (50, 0)], 5, "round ends"),
        (PathEnd::Flush, vec![(0, 0), (50, 0)], 0, "zero-width"),
        (PathEnd::Flush, vec![(5, 5)], 10, "two distinct points"),
    ] {
        let (database, view, ids) = layout_of([clean.clone(), wire(&points, width, end)])?;
        let refusal = off_grid(&database, view, &technology(5)).map_err(reason);
        assert!(refusal.is_err_and(|reason| reason.contains(expected) && reason.contains(&format!("{:?}", ids[1]))), "{expected}");
    }
    // MAX - 2 is a multiple of 5, but the side of the wire lies beyond the range.
    let edge = wire(&[(0, Coord::MAX - 2), (50, Coord::MAX - 2)], 10, PathEnd::Flush);
    let (database, view, ids) = layout_of([clean, edge])?;
    let named = format!("{:?}: geometry::Path::to_polygon would overflow", ids[1]);
    for refusal in [off_grid(&database, view, &technology(5)).err(), align(&database, view, &ids, AlignEdge::Left).err()] {
        assert!(refusal.map(reason).is_some_and(|reason| reason.contains(&named)));
    }

    let (mut database, view, _) = layout_of([])?;
    for grid in [0, -5] {
        assert!(matches!(off_grid(&database, view, &technology(grid)), Err(Refusal::Invalid { .. })), "even for an empty view");
    }
    let schematic = database.add_view(database.view(view)?.cell, ViewKind::Schematic)?;
    assert!(matches!(off_grid(&database, schematic, &technology(5)), Err(Refusal::Invalid { .. })));
    Ok(())
}

#[test]
fn measure_squared_is_exact_up_to_the_i128_limit() {
    assert_eq!(measure_squared(p(1, 2), p(-2, 6)), Ok(25));
    assert_eq!(measure_squared(p(7, 7), p(7, 7)), Ok(0));
    // 2^126 + (2^63 - 1)^2 fits. 2^126 + 2^126 is one more than i128::MAX.
    let limit = (1i128 << 126) + i128::from(Coord::MAX).pow(2);
    assert_eq!(measure_squared(p(Coord::MIN, Coord::MIN + 1), p(0, 0)), Ok(limit));
    let overflow = Err(Refusal::overflow("layout::measure_squared"));
    assert_eq!(measure_squared(p(Coord::MIN, Coord::MIN), p(0, 0)), overflow);
    assert_eq!(measure_squared(p(Coord::MIN, 0), p(Coord::MAX, 0)), overflow);
}

/// The nearest multiple of `grid`, found by search, with ties away from zero.
fn nearest(value: Coord, grid: Coord) -> Coord {
    let steps = value.abs() / grid + 1;
    (-steps..=steps).map(|k| k * grid).min_by_key(|&multiple| ((value - multiple).abs(), -multiple.abs())).unwrap_or_default()
}

fn any_rect() -> impl Strategy<Value = Rect> {
    prop_oneof![
        (any::<(i64, i64)>(), any::<(i64, i64)>()).prop_map(|(a, b)| Rect::from_corners(p(a.0, a.1), p(b.0, b.1))),
        ((-20i64..20, -20i64..20), (0i64..20, 0i64..20)).prop_map(|((x, y), (w, h))| rect(x, y, x + w, y + h)),
    ]
}

/// A polygon on a base line with one column per (width, height) pair.
fn skyline(x: Coord, base: Coord, columns: &[(Coord, Coord)]) -> Polygon {
    let mut points = vec![];
    let mut left = x;
    for &(width, height) in columns {
        points.extend([p(left, base + height), p(left + width, base + height)]);
        left += width;
    }
    points.extend([p(left, base), p(x, base)]);
    points.reverse();
    Polygon { points }
}

/// The snapped area of a skyline, or none if it pinches: a column with width left must keep a
/// height, and the tops of columns that close up must run one way between their neighbours.
fn snapped_skyline_area(x: Coord, base: Coord, columns: &[(Coord, Coord)], grid: Coord) -> Option<Coord> {
    let floor = nearest(base, grid);
    let mut left = x;
    let mut area = 0;
    let mut run = vec![floor];
    let one_way = |run: &[Coord]| run.is_sorted() || run.iter().rev().is_sorted();
    for &(width, height) in columns {
        let (from, to) = (nearest(left, grid), nearest(left + width, grid));
        let top = nearest(base + height, grid);
        left += width;
        run.push(top);
        if from < to {
            if top <= floor || !one_way(&run) {
                return None;
            }
            area += (to - from) * (top - floor);
            run = vec![top];
        }
    }
    run.push(floor);
    (area > 0 && one_way(&run)).then_some(area)
}

proptest! {
    #[test]
    fn aligned_rectangles_share_the_line_and_keep_their_size(
        rects in prop::collection::vec(any_rect(), 1..6),
        edge in prop::sample::select(EDGES.to_vec()),
    ) {
        let (database, view, ids) = layout_of(rects.iter().copied().map(Geometry::Rect))?;
        let axis = |r: &Rect| match edge {
            AlignEdge::Left | AlignEdge::Right | AlignEdge::CentreX => ((r.min.x, r.max.x), (r.min.y, r.max.y)),
            _ => ((r.min.y, r.max.y), (r.min.x, r.max.x)),
        };
        let low = rects.iter().map(|r| axis(r).0.0).min().unwrap_or_default();
        let high = rects.iter().map(|r| axis(r).0.1).max().unwrap_or_default();
        let centre = i128::from(low) + i128::from(high);
        let sum = |r: &Rect| i128::from(axis(r).0.0) + i128::from(axis(r).0.1);
        let centred = matches!(edge, AlignEdge::CentreX | AlignEdge::CentreY);
        let exact = !centred || rects.iter().all(|r| (sum(r) - centre) % 2 == 0);

        let result = align(&database, view, &ids, edge);
        prop_assert_eq!(result.is_ok(), exact, "{:?}", result);
        if let Ok(edits) = result {
            prop_assert!(edits.is_sorted_by_key(|edit| edit.shape));
            for (id, before) in ids.iter().zip(&rects) {
                let edit = edits.iter().find(|edit| edit.shape == *id);
                let after = match edit.map(|edit| &edit.geometry) {
                    Some(Geometry::Rect(after)) => *after,
                    None => *before,
                    other => return Err(TestCaseError::fail(format!("a rectangle became {other:?}"))),
                };
                prop_assert_eq!(edit.is_some(), after != *before, "an edit that changes nothing");
                let ((from, to), across) = axis(&after);
                let ((old_from, old_to), old_across) = axis(before);
                prop_assert_eq!(across, old_across);
                prop_assert_eq!(i128::from(to) - i128::from(from), i128::from(old_to) - i128::from(old_from));
                match edge {
                    AlignEdge::Left | AlignEdge::Bottom => prop_assert_eq!(from, low),
                    AlignEdge::Right | AlignEdge::Top => prop_assert_eq!(to, high),
                    AlignEdge::CentreX | AlignEdge::CentreY => prop_assert_eq!(sum(&after), centre),
                }
            }
        }
    }

    #[test]
    fn snapped_manhattan_polygons_match_a_column_model(
        x in -30i64..30,
        base in -30i64..30,
        columns in prop::collection::vec((1i64..25, 1i64..40), 1..6),
        grid in 1i64..=10,
    ) {
        let polygon = skyline(x, base, &columns);
        prop_assert!(polygon.is_simple()?);
        let expected = snapped_skyline_area(x, base, &columns, grid);
        match (snap(&Geometry::Polygon(polygon.clone()), grid), expected) {
            (Ok(Geometry::Polygon(snapped)), Some(area)) => {
                prop_assert_eq!(snapped.signed_area2()?, 2 * i128::from(area));
                prop_assert_eq!(snapped.angle_class()?, AngleClass::Manhattan);
                let moved: Vec<_> = polygon.points.iter().map(|point| p(nearest(point.x, grid), nearest(point.y, grid))).collect();
                prop_assert!(snapped.points.iter().all(|point| moved.contains(point)));
                prop_assert!(moved.iter().all(|point| snapped.points.contains(point)));
                prop_assert!(off_grid_of(&[Geometry::Polygon(snapped)], grid)?.is_empty());
            }
            (Err(Refusal::Unsupported { .. }), None) => {}
            (result, expected) => prop_assert!(false, "{result:?}, expected area {expected:?}"),
        }
    }

    #[test]
    fn snapped_triangles_keep_their_winding_and_angle_class(
        corners in prop::collection::vec((-40i64..40, -40i64..40), 3),
        grid in 1i64..=12,
    ) {
        let turn = |t: &[(i64, i64)]| ((t[1].0 - t[0].0) * (t[2].1 - t[0].1) - (t[1].1 - t[0].1) * (t[2].0 - t[0].0)).signum();
        let any_angle = |t: &[(i64, i64)]| (0..3).any(|i| {
            let (dx, dy) = (t[(i + 1) % 3].0 - t[i].0, t[(i + 1) % 3].1 - t[i].1);
            dx != 0 && dy != 0 && dx.abs() != dy.abs()
        });
        let moved: Vec<_> = corners.iter().map(|&(x, y)| (nearest(x, grid), nearest(y, grid))).collect();
        let keeps = turn(&corners) != 0 && turn(&corners) == turn(&moved) && (any_angle(&corners) || !any_angle(&moved));
        let result = snap(&polygon(&corners), grid);
        if keeps {
            prop_assert_eq!(result, Ok(polygon(&moved)));
        } else {
            prop_assert!(result.is_err(), "{:?}", result);
        }
    }

    #[test]
    fn a_path_is_on_grid_only_if_its_centreline_sides_and_ends_are(
        grid in 1i64..=8,
        start in (-40i64..40, -40i64..40),
        steps in prop::collection::vec(1i64..40, 1..6),
        width in 1i64..40,
        ends in (0u8..3, 0i64..20, 0i64..20),
        aligned in any::<(bool, bool, bool)>(),
    ) {
        // Pull each part onto the grid at random, so that every combination turns up.
        let width = if aligned.0 { 2 * grid * width } else { width };
        let part = |value: i64| if aligned.1 { grid * value } else { value };
        let end = match ends.0 {
            0 => PathEnd::Flush,
            1 => PathEnd::HalfWidth,
            _ => PathEnd::Extended { begin: part(ends.1), end: part(ends.2) },
        };
        let place = |value: i64| if aligned.2 { grid * value } else { value };
        let mut points = vec![(place(start.0), place(start.1))];
        for (index, &step) in steps.iter().enumerate() {
            // Legs long enough that the staircase stays clear of itself once snapped.
            let leg = place(step) + grid * (width / grid + 3);
            let (x, y) = points[index];
            points.push(if index % 2 == 0 { (x + leg, y) } else { (x, y + leg) });
        }

        let whole = |value: i64| value % grid == 0;
        let sides = width % 2 == 0 && whole(width / 2);
        let ends = match end {
            PathEnd::Extended { begin, end } => whole(begin) && whole(end),
            _ => true,
        };
        let centreline = points.iter().all(|&(x, y)| whole(x) && whole(y));
        let path = wire(&points, width, end);
        prop_assert_eq!(off_grid_of(std::slice::from_ref(&path), grid)?.is_empty(), centreline && sides && ends);

        let result = snap(&path, grid);
        if sides && ends {
            let moved: Vec<_> = points.iter().map(|&(x, y)| (nearest(x, grid), nearest(y, grid))).collect();
            let expected = wire(&moved, width, end);
            prop_assert_eq!(result, Ok(expected.clone()));
            prop_assert!(off_grid_of(&[expected], grid)?.is_empty());
        } else {
            prop_assert!(result.is_err(), "{:?}", result);
        }
    }

    #[test]
    fn snapping_a_wire_moves_its_bounds_by_at_most_one_grid_step(
        grid in 2i64..=8,
        steps in prop::collection::vec((any::<bool>(), -8i64..30), 1..6),
        half_width in 1i64..=3,
        ends in (0i64..6, 0i64..6),
    ) {
        // Short legs, so that some of them collapse.
        let mut points = vec![(1, 1)];
        for (index, &(horizontal, step)) in steps.iter().enumerate() {
            let (x, y) = points[index];
            points.push(if horizontal { (x + step, y) } else { (x, y + step) });
        }
        let end = PathEnd::Extended { begin: grid * ends.0, end: grid * ends.1 };
        let path = wire(&points, 2 * grid * half_width, end);
        if let (Ok(before), Ok(after)) = (path.bounding_box(), snap(&path, grid)) {
            let after = after.bounding_box()?;
            for (from, to) in [(before.min, after.min), (before.max, after.max)] {
                prop_assert!((to.x - from.x).abs() <= grid && (to.y - from.y).abs() <= grid, "{path:?}: {before:?} to {after:?}");
            }
        }
    }

    #[test]
    fn squared_distance_matches_unsigned_arithmetic(a in any::<(i64, i64)>(), b in any::<(i64, i64)>()) {
        let square = |from: i64, to: i64| u128::from(from.abs_diff(to)).pow(2);
        let expected = square(a.0, b.0).checked_add(square(a.1, b.1)).and_then(|sum| i128::try_from(sum).ok());
        let measured = measure_squared(p(a.0, a.1), p(b.0, b.1));
        prop_assert_eq!(measured.clone().ok(), expected);
        prop_assert_eq!(measured, measure_squared(p(b.0, b.1), p(a.0, a.1)));
    }
}
