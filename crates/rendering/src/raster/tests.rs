use std::collections::BTreeSet;

use proptest::prelude::*;
use siliconcraft_database::{Database, Geometry, ViewKind};
use siliconcraft_geometry::{Path, PathEnd, Polygon, Rotation, Transform};
use siliconcraft_layout::Detail;

use super::*;
use crate::exact::{self, grids};
use crate::{Coord, Rect};

fn p(x: Coord, y: Coord) -> Point {
    Point { x, y }
}

fn polygon(points: &[(Coord, Coord)]) -> Geometry {
    Geometry::Polygon(Polygon { points: points.iter().map(|&(x, y)| p(x, y)).collect() })
}

/// A placement by way of a design that has it.
fn placement(transform: Transform) -> Result<Placement> {
    let mut database = Database::new()?;
    let library = database.create_library("lib")?;
    let leaf = database.create_cell(library, "leaf")?;
    database.add_view(leaf, ViewKind::Layout)?;
    let top = database.create_cell(library, "top")?;
    let view = database.add_view(top, ViewKind::Layout)?;
    let instance = database.place_instance(view, leaf, "x", transform)?;
    Placement::along(&database, view, &[siliconcraft_database::PathStep { instance, column: 0, row: 0 }])
}

type Pixels = BTreeSet<(u32, u32)>;

/// The pixels that a shape lights, whether it was finished, and the steps it took.
fn drawn(grid: &PixelGrid, outline: &Outline<'_>, placement: &Placement, limit: u64) -> Result<(Pixels, bool, u64)> {
    let (mut ink, mut rough, mut budget) = (Mask::new(grid), Mask::new(grid), Budget::new(limit));
    let mut pen = Pen { grid, ink: &mut ink, rough: Some(&mut rough), budget: &mut budget, lit: false };
    let finished = pen.draw(outline, placement)?;
    let lit = pen.lit;
    let (width, height) = grid.size();
    let pixels: Pixels =
        (0..height).flat_map(|row| (0..width).map(move |column| (column, row))).filter(|&(column, row)| ink.get(column, row)).collect();
    assert_eq!(ink, rough);
    assert_eq!(lit, !pixels.is_empty());
    Ok((pixels, finished, budget.used))
}

/// 8 nm for a pixel with the top left corner at (0, 80).
fn eight() -> PixelGrid {
    let mut grid = PixelGrid::at_zoom(52, 12, 10);
    (grid.left, grid.top) = (0, 80 * TICKS_PER_NM);
    grid
}

fn unlimited(grid: &PixelGrid, geometry: &Geometry) -> Result<BTreeSet<(u32, u32)>> {
    Ok(drawn(grid, &Outline::of(geometry)?, &placement(Transform::default())?, u64::MAX)?.0)
}

#[test]
fn a_triangle_lights_the_pixels_it_covers_some_of() -> Result<()> {
    let mut grid = eight();
    grid.top = 16 * TICKS_PER_NM;
    // The sloped side goes through the corner that the first and the last pixel share.
    let lit = unlimited(&grid, &polygon(&[(0, 0), (16, 0), (0, 16)]))?;
    assert_eq!(lit, BTreeSet::from([(0, 0), (0, 1), (1, 1)]));
    Ok(())
}

#[test]
fn a_flat_polygon_lights_the_pixels_it_passes() -> Result<()> {
    let lit = unlimited(&eight(), &polygon(&[(0, 8), (20, 8), (4, 8)]))?;
    assert_eq!(lit, BTreeSet::from([(0, 9), (1, 9), (2, 9)]));
    assert_eq!(unlimited(&eight(), &polygon(&[(9, 9), (9, 9), (9, 9)]))?, BTreeSet::from([(1, 8)]));
    Ok(())
}

#[test]
fn a_shape_across_the_whole_range_is_drawn_exactly() -> Result<()> {
    let (min, max) = (Coord::MIN, Coord::MAX);
    let upper = polygon(&[(min, min), (max, max), (min, max)]);
    let near = PixelGrid::at_zoom(52, 5, 5);
    // The diagonal goes through (0, 0), which is a corner of four pixels.
    let grid = PixelGrid { left: -16 * TICKS_PER_NM, top: 16 * TICKS_PER_NM, ..near };
    let expected: BTreeSet<_> = (0..5).flat_map(|row| (0..5).map(move |column| (column, row))).filter(|(column, row)| column + row < 4).collect();
    assert_eq!(unlimited(&grid, &upper)?, expected);
    // The far corner of the range, where the diagonal ends.
    let grid = PixelGrid { left: (i128::from(max) - 16) * TICKS_PER_NM, top: (i128::from(max) + 1) * TICKS_PER_NM, ..near };
    let rows: Vec<usize> =
        (0..5).map(|row| unlimited(&grid, &upper).map(|lit| lit.iter().filter(|pixel| pixel.1 == row).count())).collect::<Result<_>>()?;
    assert_eq!(rows, [2, 2, 1, 0, 0]);
    // And everything on one pixel.
    let far = PixelGrid::fit(Some(&Rect { min: p(min, min), max: p(max, max) }), 3, 3)?;
    assert_eq!(unlimited(&far, &upper)?, BTreeSet::from([(0, 0), (1, 0), (2, 0), (0, 1), (1, 1), (0, 2)]));
    Ok(())
}

#[test]
fn a_long_outline_takes_steps_for_its_corners_and_rows() -> Result<()> {
    let grid = eight();
    let outside = polygon(&[(0, 800), (8, 800), (4, 900)]);
    let (lit, finished, steps) = drawn(&grid, &Outline::of(&outside)?, &placement(Transform::default())?, 100)?;
    assert_eq!((lit.len(), finished, steps), (0, true, 3));
    let tall = polygon(&[(0, -100), (8, -100), (8, 900), (0, 900)]);
    let (lit, finished, steps) = drawn(&grid, &Outline::of(&tall)?, &placement(Transform::default())?, 1000)?;
    assert_eq!((lit.len(), finished), (10, true));
    assert_eq!(steps, 4 + 10 * (2 * 2 + 1), "two for each of the two edges and one for a word in each row");
    Ok(())
}

fn points(least: usize) -> impl Strategy<Value = Vec<Point>> {
    let side = prop::sample::select(vec![4i64, 12, 40, 100]);
    side.prop_flat_map(move |side| prop::collection::vec((-side..=side, -side..=side).prop_map(|(x, y)| p(x, y)), least..8))
}

fn geometries() -> impl Strategy<Value = Geometry> {
    let end = prop_oneof![
        Just(PathEnd::Flush),
        Just(PathEnd::HalfWidth),
        Just(PathEnd::Round),
        (-3i64..9, -3i64..9).prop_map(|(begin, end)| PathEnd::Extended { begin, end }),
    ];
    prop_oneof![
        points(3).prop_map(|points| Geometry::Polygon(Polygon { points })),
        points(2).prop_map(|points| Geometry::Rect(Rect::from_corners(points[0], points[1]))),
        points(1).prop_map(|points| Geometry::Label { at: points[0], text: "a".into() }),
        (points(1), 0i64..14, end.clone()).prop_map(|(points, width, end)| Geometry::Path(Path { points, width, end })),
        // A wire along the axes with pieces that are longer than its width.
        (points(1), 1i64..5, end).prop_map(|(points, half, end)| {
            let mut at = p(0, 0);
            let points = points.iter().enumerate().map(|(index, point)| {
                let step = |value: i64| value + if value < 0 { -12 } else { 12 };
                if index % 2 == 0 {
                    at.x += step(point.x)
                } else {
                    at.y += step(point.y)
                }
                at
            });
            Geometry::Path(Path { points: std::iter::once(p(0, 0)).chain(points).collect(), width: 2 * half, end })
        }),
    ]
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(512))]

    #[test]
    fn a_shape_lights_exactly_the_pixels_of_its_rule(
        geometry in geometries(), grid in grids(), turns in 0u8..4, mirror_x in any::<bool>(), x in -20i64..20, y in -20i64..20,
    ) {
        let transform = Transform { mirror_x, rotation: Rotation::from_quarter_turns(turns), offset: p(x, y) };
        let outline = Outline::of(&geometry)?;
        let (lit, finished, steps) = drawn(&grid, &outline, &placement(transform)?, u64::MAX)?;
        prop_assert!(finished);
        let place = |point: Point| {
            let x = i128::from(point.x);
            let y = if mirror_x { -i128::from(point.y) } else { point.y.into() };
            let [x, y] = [[x, y], [-y, x], [-x, -y], [y, -x]][turns as usize];
            [x + i128::from(transform.offset.x), y + i128::from(transform.offset.y)]
        };
        prop_assert_eq!(&lit, &exact::lit(&grid, &outline, place));

        // With less to spend it lights a part of the same pixels.
        for limit in [0, steps / 2, steps.saturating_sub(1)] {
            let (part, finished, used) = drawn(&grid, &outline, &placement(transform)?, limit)?;
            prop_assert!(part.is_subset(&lit));
            prop_assert!(!finished || part == lit);
            // It stops after the row in which the budget ran out.
            prop_assert!(used <= limit + 60, "{} steps of {}", used, limit);
        }
    }

    #[test]
    fn a_rectangle_is_the_polygon_of_its_corners(grid in grids(), (a, b) in ((-90i64..90, -90i64..90), (-90i64..90, -90i64..90))) {
        prop_assume!(a.0 != b.0 && a.1 != b.1);
        let corners = polygon(&[a, (b.0, a.1), b, (a.0, b.1)]);
        prop_assert_eq!(Outline::of(&corners)?.detail(), Detail::Exact);
        prop_assert_eq!(unlimited(&grid, &corners)?, unlimited(&grid, &Geometry::Rect(Rect::from_corners(p(a.0, a.1), p(b.0, b.1))))?);
    }
}
