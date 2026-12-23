use std::collections::BTreeSet;

use proptest::prelude::*;
use proptest::test_runner::TestCaseResult;
use siliconcraft_geometry::{PathEnd, Rotation, Transform};

use super::*;
use crate::designs::{Builder, Placed, all_placed, at, build, designs, label, lit_by_layer, p, polygon, rect, wire};
use crate::exact::grids;
use crate::grid::TICKS_PER_NM;
use crate::project_styles;

type Pixels = BTreeSet<(u32, u32)>;

fn styles_for(scene: &SceneIndex) -> Result<Vec<LayerStyle>> {
    project_styles(None, &scene.layers().iter().copied().collect())
}

fn canvas(grid: &PixelGrid) -> impl Iterator<Item = (u32, u32)> + use<> {
    let (width, height) = grid.size();
    (0..height).flat_map(move |row| (0..width).map(move |column| (column, row)))
}

fn lit(frame: &Frame, grid: &PixelGrid, layer: u32) -> Pixels {
    canvas(grid).filter(|&(column, row)| frame.is_lit(LayerId(layer), column, row)).collect()
}

fn unfinished(frame: &Frame, grid: &PixelGrid) -> Pixels {
    canvas(grid).filter(|&(column, row)| frame.is_unfinished(column, row)).collect()
}

/// `size` nanometres for a pixel, which is a power of two, with the top left corner of the canvas at a point.
fn grid(size: i128, (left, top): (i128, i128), width: u32, height: u32) -> PixelGrid {
    let mut grid = PixelGrid::at_zoom(40 + 4 * size.ilog2(), width, height);
    assert_eq!(grid.step(), size * TICKS_PER_NM);
    (grid.left, grid.top) = (left * TICKS_PER_NM, top * TICKS_PER_NM);
    grid
}

/// Every placed shape drawn on its own.
struct Model {
    /// The layer of each shape, the pixels it lights, and whether it is drawn approximately.
    shapes: Vec<(LayerId, Pixels, bool)>,
    exact: BTreeMap<LayerId, Pixels>,
    /// The same with a border of a pixel around the canvas, because a lit pixel can be next to one that is off it.
    around: BTreeMap<LayerId, Pixels>,
}

impl Model {
    fn new(all: &[Placed], grid: &PixelGrid) -> Result<Self> {
        let mut wide = PixelGrid { width: grid.width + 2, height: grid.height + 2, ..*grid };
        (wide.left, wide.top) = (grid.left - grid.step(), grid.top + grid.step());
        let mut model = Self { shapes: Vec::new(), exact: BTreeMap::new(), around: BTreeMap::new() };
        for placed in all {
            let around = placed.lit(&wide)?;
            let on_canvas = |&(column, row): &(u32, u32)| (1..=grid.width).contains(&column) && (1..=grid.height).contains(&row);
            let exact: Pixels = around.iter().filter(|pixel| on_canvas(pixel)).map(|(column, row)| (column - 1, row - 1)).collect();
            model.exact.entry(placed.layer).or_default().extend(exact.iter().copied());
            model.around.entry(placed.layer).or_default().extend(around);
            model.shapes.push((placed.layer, exact, placed.is_approximate()?));
        }
        Ok(model)
    }

    /// What a frame promises.
    fn expect(&self, frame: &Frame, grid: &PixelGrid, styles: &[LayerStyle]) -> TestCaseResult {
        let is_visible = |layer: LayerId| styles.iter().any(|style| style.layer == layer && style.visible);
        let sure = frame.is_finished() && frame.counts.merged == 0;
        for (&layer, exact) in &self.exact {
            let lit = lit(frame, grid, layer.0);
            if !is_visible(layer) {
                prop_assert!(lit.is_empty());
                continue;
            }
            for &(column, row) in exact {
                prop_assert!(lit.contains(&(column, row)) || frame.is_unfinished(column, row), "layer {} misses {}, {}", layer.0, column, row);
            }
            for &(column, row) in &lit {
                let near = (column..column + 3).any(|c| (row..row + 3).any(|r| self.around[&layer].contains(&(c, r))));
                prop_assert!(near, "layer {} lights {}, {} next to nothing", layer.0, column, row);
            }
            if sure {
                prop_assert_eq!(&lit, exact);
            }
        }
        if frame.is_finished() {
            let visible = self.shapes.iter().filter(|(layer, pixels, _)| is_visible(*layer) && !pixels.is_empty()).count() as u64;
            let Counts { drawn, merged, covered, .. } = frame.counts;
            prop_assert!(drawn + merged + covered >= visible, "{:?} for {} shapes", frame.counts, visible);
        }
        if sure {
            // Pixels that only approximate shapes light are marked.
            for (layer, pixels, _) in self.shapes.iter().filter(|(layer, _, rough)| *rough && is_visible(*layer)) {
                let exact = |pixel| self.shapes.iter().any(|(other, pixels, rough)| !rough && other == layer && pixels.contains(pixel));
                for pixel in pixels {
                    prop_assert!(frame.is_approximate(*layer, pixel.0, pixel.1) || exact(pixel), "layer {} at {:?}", layer.0, pixel);
                }
            }
        }
        Ok(())
    }
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(400))]

    #[test]
    fn a_frame_keeps_its_promise(cells in designs(), grid in grids(), hidden in prop::option::weighted(0.2, 1u32..4)) {
        let (design, view) = build(&cells)?;
        let all = all_placed(&design, view)?;
        prop_assume!(all.len() < 3_000);
        let scene = SceneIndex::build(&design, view)?;
        let mut styles = styles_for(&scene)?;
        for style in &mut styles {
            style.visible = Some(style.layer.0) != hidden;
        }
        let whole = scene.draw(&grid, &styles, FRAME_STEPS)?;
        prop_assert!(whole.is_finished());
        let model = Model::new(&all, &grid)?;
        model.expect(&whole, &grid, &styles)?;
        // Forgetting which places were drawn changes the work and not the picture.
        let forgetful = scene.draw_within(&grid, &styles, FRAME_STEPS, Limits { ink_bytes: 1 << 20, places: 0 })?;
        model.expect(&forgetful, &grid, &styles)?;
    }

    #[test]
    fn a_frame_that_ran_out_says_where(cells in designs(), grid in grids()) {
        let (design, view) = build(&cells)?;
        let all = all_placed(&design, view)?;
        prop_assume!(all.len() < 300);
        let scene = SceneIndex::build(&design, view)?;
        let styles = styles_for(&scene)?;
        let model = Model::new(&all, &grid)?;
        let needed = scene.draw(&grid, &styles, FRAME_STEPS)?.counts.steps;
        for steps in (0..40).chain([needed / 2, needed.saturating_sub(1), needed + 1]) {
            let frame = scene.draw(&grid, &styles, steps)?;
            model.expect(&frame, &grid, &styles)?;
            prop_assert!(frame.is_finished() || steps <= needed);
        }
    }
}

fn scene(builder: &Builder, view: ViewId) -> Result<(SceneIndex, Vec<LayerStyle>)> {
    let scene = SceneIndex::build(&builder.design, view)?;
    let styles = styles_for(&scene)?;
    Ok((scene, styles))
}

#[test]
fn a_merged_group_lights_the_pixels_of_its_closed_box() -> Result<()> {
    // A box of 2 nm and a line on the border between two pixels, both in a cell that is no larger than a
    // pixel. The line alone belongs to the right one.
    let mut builder = Builder::new()?;
    let (leaf, _) = builder.layout("leaf", &[(1, rect(2, 2, 4, 4)), (1, rect(8, 3, 8, 5))])?;
    let (_, top) = builder.layout("top", &[])?;
    builder.place(top, leaf, at(0, 0))?;
    let (scene, styles) = scene(&builder, top)?;
    let grid = grid(8, (-32, 16), 10, 4);
    let frame = scene.draw(&grid, &styles, FRAME_STEPS)?;
    assert_eq!(frame.counts, Counts { drawn: 0, merged: 2, covered: 0, approximate: 0, steps: frame.counts.steps });
    assert_eq!(lit(&frame, &grid, 1), Pixels::from([(4, 1), (5, 1)]));
    Ok(())
}

#[test]
fn a_label_on_the_edge_of_a_cell_at_the_border_of_the_canvas_is_lit() -> Result<()> {
    let mut builder = Builder::new()?;
    let (leaf, _) = builder.layout("leaf", &[(1, rect(0, 0, 4, 4)), (2, label(8, 2, "right"))])?;
    let (_, top) = builder.layout("top", &[])?;
    builder.place(top, leaf, at(-8, 0))?;
    let (scene, styles) = scene(&builder, top)?;
    // The canvas starts at the label, and the cell touches it with no more than its edge.
    let grid = grid(8, (0, 8), 3, 1);
    let frame = scene.draw(&grid, &styles, FRAME_STEPS)?;
    assert_eq!(lit(&frame, &grid, 2), Pixels::from([(0, 0)]));
    Ok(())
}

#[test]
fn rows_and_columns_of_a_turned_array_are_told_apart() -> Result<()> {
    // Small elements that are dense along one axis and far apart along the other, in each orientation.
    for turns in 0..4 {
        for mirror_x in [false, true] {
            let mut builder = Builder::new()?;
            let (leaf, _) = builder.layout("leaf", &[(1, rect(1, 1, 3, 3))])?;
            let (middle, view) = builder.layout("middle", &[])?;
            builder.array(view, leaf, at(0, 0), (32, 3), p(4, 0), p(0, 64))?;
            let (_, top) = builder.layout("top", &[])?;
            builder.place(top, middle, Transform { mirror_x, rotation: Rotation::from_quarter_turns(turns), offset: p(0, 0) })?;
            let (scene, styles) = scene(&builder, top)?;
            let grid = grid(8, (-160, 160), 40, 40);
            let frame = scene.draw(&grid, &styles, FRAME_STEPS)?;
            let exact = &lit_by_layer(&all_placed(&builder.design, top)?, &grid)?[&LayerId(1)];
            // No element touches the border of a pixel here, so merging changes nothing.
            assert_eq!(&lit(&frame, &grid, 1), exact);
            assert_eq!(frame.counts.merged + frame.counts.covered, 96);
        }
    }
    Ok(())
}

#[test]
fn an_array_with_gaps_of_more_than_a_pixel_keeps_them() -> Result<()> {
    // Elements of less than a pixel, none of which touches the border of a pixel. At a pitch of one pixel they
    // are merged, and beyond that each is drawn on its own.
    for pitch in [8, 16, 24, 32] {
        for (counts, columns, rows) in [((40, 1), p(pitch, 0), p(0, 0)), ((1, 40), p(0, 0), p(0, pitch))] {
            let mut builder = Builder::new()?;
            let (leaf, _) = builder.layout("leaf", &[(1, rect(1, 1, 3, 3))])?;
            let (_, top) = builder.layout("top", &[])?;
            builder.array(top, leaf, at(0, 0), counts, columns, rows)?;
            let (scene, styles) = scene(&builder, top)?;
            let grid = grid(8, (-16, 1_400), 180, 180);
            let frame = scene.draw(&grid, &styles, FRAME_STEPS)?;
            let exact = &lit_by_layer(&all_placed(&builder.design, top)?, &grid)?[&LayerId(1)];
            assert_eq!(&lit(&frame, &grid, 1), exact, "a pitch of {pitch}");
        }
    }
    Ok(())
}

#[test]
fn copies_at_one_point_are_told_apart_by_their_orientation() -> Result<()> {
    // Each of the eight orientations puts the square somewhere else, and all of them have the same offset.
    let mut builder = Builder::new()?;
    let (leaf, _) = builder.layout("leaf", &[(1, rect(100, 30, 120, 50))])?;
    let (middle, view) = builder.layout("middle", &[])?;
    builder.place(view, leaf, at(0, 0))?;
    let (_, top) = builder.layout("top", &[])?;
    for turns in 0..4 {
        for mirror_x in [false, true] {
            builder.place(top, middle, Transform { mirror_x, rotation: Rotation::from_quarter_turns(turns), offset: p(0, 0) })?;
        }
    }
    let (scene, styles) = scene(&builder, top)?;
    let grid = grid(2, (-150, 150), 150, 150);
    let frame = scene.draw(&grid, &styles, FRAME_STEPS)?;
    assert_eq!((frame.counts.drawn, frame.counts.covered), (8, 0));
    assert_eq!(&lit(&frame, &grid, 1), &lit_by_layer(&all_placed(&builder.design, top)?, &grid)?[&LayerId(1)]);
    Ok(())
}

#[test]
fn approximate_shapes_are_drawn_counted_and_marked() -> Result<()> {
    let kinds = [
        polygon(&[(0, 0), (40, 40), (40, 0), (0, 40)]),
        wire(&[(0, 0), (30, 40)], 10, PathEnd::Flush),
        wire(&[(0, 0), (40, 0)], 10, PathEnd::Round),
        wire(&[(0, 0), (40, 0)], 9, PathEnd::Flush),
        wire(&[(0, 0), (40, 0)], 0, PathEnd::Flush),
        wire(&[(0, 0), (40, 0), (40, 2), (80, 2), (80, 4), (0, 4)], 10, PathEnd::Flush),
        wire(&[(20, 20)], 10, PathEnd::Flush),
    ];
    for kind in kinds {
        let mut builder = Builder::new()?;
        let (_, top) = builder.layout("top", &[(1, kind.clone())])?;
        let (scene, styles) = scene(&builder, top)?;
        let grid = PixelGrid::fit(scene.bounds().as_ref(), 40, 40)?;
        let frame = scene.draw(&grid, &styles, FRAME_STEPS)?;
        assert_eq!((frame.counts.drawn, frame.counts.approximate), (1, 1), "{kind:?}");
        let pixels = lit(&frame, &grid, 1);
        assert!(!pixels.is_empty() && pixels.iter().all(|&(column, row)| frame.is_approximate(LayerId(1), column, row)));
        // It is inside the box that the index has for it.
        let bounds = scene.groups.bounds().ok_or(Refusal::overflow("test"))?;
        let inside = grid.touched(&bounds).ok_or(Refusal::overflow("test"))?;
        assert!(pixels.iter().all(|&(c, r)| (inside.columns[0]..=inside.columns[1]).contains(&c) && (inside.rows[0]..=inside.rows[1]).contains(&r)));
    }
    Ok(())
}

/// Steps that a frame of a layout takes on a canvas, fitted, with a limit that makes a stall fail fast.
fn steps(builder: &Builder, view: ViewId, expect_at_most: u64) -> Result<Frame> {
    let (scene, styles) = scene(builder, view)?;
    let grid = PixelGrid::fit(scene.bounds().as_ref(), 1024, 768)?;
    let frame = scene.draw(&grid, &styles, 100_000)?;
    assert!(frame.is_finished() && frame.counts.steps < expect_at_most, "{:?}", frame.counts);
    Ok(frame)
}

#[test]
fn a_dense_array_of_any_size_takes_a_few_steps() -> Result<()> {
    let mut builder = Builder::new()?;
    let (leaf, _) = builder.layout("leaf", &[(1, rect(0, 0, 50, 50))])?;
    let (_, top) = builder.layout("top", &[])?;
    builder.array(top, leaf, at(0, 0), (1_000_000, 1_000_000), p(100, 0), p(0, 100))?;
    let frame = steps(&builder, top, 1_000)?;
    assert_eq!(frame.counts.merged, 1_000_000_000_000);
    Ok(())
}

#[test]
fn work_that_is_not_for_a_pixel_is_counted() -> Result<()> {
    // The same array in a layout of two layers and of 6,400. The others are in a cell beside the canvas, but each
    // group is compared with a set of all of them.
    let used = |layers: u32| -> Result<u64> {
        let mut builder = Builder::new()?;
        let (leaf, _) = builder.layout("leaf", &[(0, rect(0, 0, 30, 30))])?;
        let (others, _) = builder.layout("others", &(1..layers).map(|layer| (layer, rect(0, 0, 30, 30))).collect::<Vec<_>>())?;
        let (_, top) = builder.layout("top", &[])?;
        builder.array(top, leaf, at(0, 0), (30, 30), p(100, 0), p(0, 100))?;
        builder.array(top, others, at(1_000_000, 0), (1, 1), p(0, 0), p(0, 0))?;
        let (scene, styles) = scene(&builder, top)?;
        let grid = PixelGrid::fit(Some(&Rect { min: p(0, 0), max: p(3_000, 3_000) }), 1000, 1000)?;
        let frame = scene.draw(&grid, &styles, FRAME_STEPS)?;
        assert_eq!((frame.is_finished(), frame.counts.drawn), (true, 900));
        Ok(frame.counts.steps)
    };
    let (two, many) = (used(2)?, used(6_400)?);
    // 900 elements are cut out in 899 steps, and 100 words are read for each of those groups.
    assert!(many >= two + 899 * (100 / 32), "{two} and {many}");

    // A wire is worked out again for each placement, although nothing of these is on the canvas.
    let mut builder = Builder::new()?;
    let corner = wire(&[(0, 0), (9_000, 0), (9_000, 9_000)], 4, PathEnd::Flush);
    let (leaf, _) = builder.layout("leaf", &[(1, corner)])?;
    let (_, top) = builder.layout("top", &[])?;
    builder.array(top, leaf, at(0, 0), (30, 30), p(1, 0), p(0, 1))?;
    let (scene, styles) = scene(&builder, top)?;
    let grid = PixelGrid::fit(Some(&Rect { min: p(1_000, 1_000), max: p(2_000, 2_000) }), 100, 100)?;
    let frame = scene.draw(&grid, &styles, FRAME_STEPS)?;
    assert_eq!((frame.is_finished(), frame.counts.drawn), (true, 0));
    assert!(frame.counts.steps >= 900 * (16 + 3 * 2), "{:?}", frame.counts);
    Ok(())
}

#[test]
fn only_what_is_visible_can_be_missing() -> Result<()> {
    let mut builder = Builder::new()?;
    let (leaf, _) = builder.layout("leaf", &[(2, rect(0, 0, 30, 30))])?;
    let (_, top) = builder.layout("top", &[(1, rect(0, 0, 30, 30))])?;
    builder.array(top, leaf, at(50, 0), (2, 1), p(50, 0), p(0, 0))?;
    let (scene, mut styles) = scene(&builder, top)?;
    let grid = PixelGrid::fit(scene.bounds().as_ref(), 200, 100)?;
    // The fewest steps in which the rectangle is drawn leave none for the array.
    let enough = |styles: &[LayerStyle]| -> Result<Option<Frame>> {
        let frames = (0..100).map(|steps| scene.draw(&grid, styles, steps)).collect::<Result<Vec<_>>>()?;
        Ok(frames.into_iter().find(|frame| frame.counts.drawn == 1))
    };
    assert_eq!(enough(&styles)?.map(|frame| frame.is_finished()), Some(false));
    styles[1].visible = false;
    assert_eq!(enough(&styles)?.map(|frame| frame.is_finished()), Some(true), "nothing that is visible is missing");
    Ok(())
}

#[test]
fn elements_on_top_of_each_other_are_drawn_once() -> Result<()> {
    for (columns, rows) in [(p(0, 0), p(0, 0)), (p(7, 0), p(-7, 0))] {
        let mut builder = Builder::new()?;
        // Two squares far apart, so that no element is ever small or covered.
        let (leaf, _) = builder.layout("leaf", &[(1, rect(0, 0, 50, 50)), (1, rect(9_000_000, 9_000_000, 9_000_050, 9_000_050))])?;
        let (_, top) = builder.layout("top", &[])?;
        let count = if columns == p(0, 0) { 1_000_000 } else { 1_000 };
        builder.array(top, leaf, at(0, 0), (count, count), columns, rows)?;
        let (scene, styles) = scene(&builder, top)?;
        let grid = PixelGrid::fit(Some(&Rect { min: p(-100, -100), max: p(400, 400) }), 100, 100)?;
        let frame = scene.draw(&grid, &styles, 1 << 22)?;
        assert!(frame.is_finished(), "{:?}", frame.counts);
        if count == 1_000_000 {
            assert!(frame.counts.steps < 10_000, "{:?}", frame.counts);
        }
    }
    Ok(())
}

#[test]
fn a_thousand_levels_with_two_copies_each_take_few_steps() -> Result<()> {
    let mut builder = Builder::new()?;
    let (mut below, _) = builder.layout("c0", &[(1, rect(0, 0, 50, 50)), (1, rect(5_000, 5_000, 5_050, 5_050))])?;
    let mut top = ViewId(0);
    for level in 1..=1_000 {
        let (cell, view) = builder.layout(&format!("c{level}"), &[])?;
        builder.place(view, below, at(0, 0))?;
        builder.place(view, below, at(0, 0))?;
        (below, top) = (cell, view);
    }
    let frame = steps(&builder, top, 30_000)?;
    assert_eq!(frame.counts.covered, u64::MAX, "2^1000 shapes");
    Ok(())
}

#[test]
fn shapes_behind_a_full_layer_are_passed() -> Result<()> {
    let mut builder = Builder::new()?;
    let (leaf, _) = builder.layout("leaf", &[(1, rect(0, 0, 1_000, 1_000))])?;
    let (_, top) = builder.layout("top", &[(1, rect(-10_000, -10_000, 10_000, 10_000))])?;
    for index in 0..500 {
        builder.array(top, leaf, at(index, 0), (10_000, 10_000), p(0, 1), p(1, 0))?;
    }
    let (scene, styles) = scene(&builder, top)?;
    let grid = PixelGrid::fit(Some(&Rect { min: p(0, 0), max: p(900, 900) }), 1024, 768)?;
    let frame = scene.draw(&grid, &styles, FRAME_STEPS)?;
    assert!(frame.counts.steps < 1_000, "{:?}", frame.counts);
    assert_eq!(frame.counts.drawn, 1);
    Ok(())
}

#[test]
fn a_part_beyond_the_coordinate_range_is_drawn_as_far_as_the_canvas_goes() -> Result<()> {
    let mut builder = Builder::new()?;
    let far = Coord::MAX;
    let (leaf, _) = builder.layout("leaf", &[(1, rect(0, 0, 100, 100))])?;
    let (_, top) = builder.layout("top", &[])?;
    builder.array(top, leaf, at(far - 1_000, 0), (5, 1), p(far / 2, 0), p(0, 0))?;
    let (scene, styles) = scene(&builder, top)?;
    assert!(scene.beyond_range());
    assert_eq!(scene.bounds(), Some(Rect { min: p(far - 1_000, 0), max: p(far, 100) }));
    let grid = PixelGrid::fit(scene.bounds().as_ref(), 100, 100)?;
    let frame = scene.draw(&grid, &styles, FRAME_STEPS)?;
    assert_eq!(frame.counts.drawn, 1);
    // Everything beyond the range.
    let mut builder = Builder::new()?;
    let (leaf, _) = builder.layout("leaf", &[(1, rect(far - 5, 0, far, 100))])?;
    let (_, top) = builder.layout("top", &[])?;
    builder.place(top, leaf, at(1_000, 0))?;
    let scene = SceneIndex::build(&builder.design, top)?;
    assert!(scene.beyond_range() && scene.bounds().is_none());
    Ok(())
}

#[test]
fn layers_beyond_the_memory_for_ink_are_counted() -> Result<()> {
    let mut builder = Builder::new()?;
    let (_, top) = builder.layout("top", &[1, 2, 3, 4].map(|layer| (layer, rect(0, 0, 50, 50))))?;
    let (scene, mut styles) = scene(&builder, top)?;
    let grid = PixelGrid::fit(scene.bounds().as_ref(), 100, 10)?;
    let draw = |styles: &[LayerStyle], masks: u64| scene.draw_within(&grid, styles, FRAME_STEPS, Limits { ink_bytes: masks * 160, places: 9 });
    let frame = draw(&styles, 3)?;
    assert_eq!((frame.layers_left_out, frame.has_ink(LayerId(3)), frame.has_ink(LayerId(4))), (1, true, false));
    // Hidden layers need no memory, and the order decides.
    styles[0].visible = false;
    assert_eq!(draw(&styles, 3)?.layers_left_out, 0);
    styles.reverse();
    let frame = draw(&styles, 2)?;
    assert_eq!((frame.layers_left_out, frame.has_ink(LayerId(4)), frame.has_ink(LayerId(2))), (1, true, false));
    Ok(())
}

#[test]
fn every_used_layer_needs_one_style() -> Result<()> {
    let mut builder = Builder::new()?;
    let (_, top) = builder.layout("top", &[(1, rect(0, 0, 5, 5)), (2, rect(0, 0, 5, 5))])?;
    let (scene, styles) = scene(&builder, top)?;
    let grid = PixelGrid::fit(None, 10, 10)?;
    assert!(matches!(scene.draw(&grid, &styles[..1], 100), Err(Refusal::Invalid { .. })));
    assert!(matches!(scene.draw(&grid, &[styles.clone(), styles].concat(), 100), Err(Refusal::Invalid { .. })));
    Ok(())
}

#[test]
fn an_outline_that_is_cut_off_is_marked() -> Result<()> {
    let mut builder = Builder::new()?;
    let (_, top) = builder.layout("top", &[(1, polygon(&[(0, 0), (100, 0), (0, 100)])), (2, rect(0, 0, 100, 100))])?;
    let (scene, styles) = scene(&builder, top)?;
    let grid = PixelGrid::fit(scene.bounds().as_ref(), 40, 40)?;
    let frame = scene.draw(&grid, &styles, 20)?;
    assert!(!frame.is_finished());
    let exact = lit_by_layer(&all_placed(&builder.design, top)?, &grid)?;
    let marked = unfinished(&frame, &grid);
    assert!(exact[&LayerId(1)].is_subset(&marked) && exact[&LayerId(2)].is_subset(&marked));
    assert!(lit(&frame, &grid, 1).is_subset(&exact[&LayerId(1)]));
    Ok(())
}
