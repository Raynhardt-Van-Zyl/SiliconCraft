use std::cmp::Reverse;
use std::collections::BTreeSet;

use proptest::prelude::*;
use siliconcraft_geometry::PathEnd;

use super::*;
use crate::designs::{Builder, all_placed, at, build, designs, label, p, polygon, rect, wire};
use crate::exact::grids;
use crate::{Rect, project_styles};

fn index(builder: &Builder, view: ViewId) -> Result<(SceneIndex, Vec<LayerStyle>)> {
    let scene = SceneIndex::build(&builder.design, view)?;
    let styles = project_styles(None, &scene.layers().iter().copied().collect())?;
    Ok((scene, styles))
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(300))]

    #[test]
    fn hits_are_those_of_every_placed_shape_in_order(
        cells in designs(), grid in grids(), (x, y) in (0u32..25, 0u32..25), order in Just(vec![1u32, 2, 3]).prop_shuffle(),
        locked in prop::option::weighted(0.3, 1u32..4),
    ) {
        let (design, view) = build(&cells)?;
        let all = all_placed(&design, view)?;
        prop_assume!(all.len() < 900);
        let scene = SceneIndex::build(&design, view)?;
        let mut styles = project_styles(None, &order.iter().map(|&layer| LayerId(layer)).collect())?;
        styles.sort_by_key(|style| order.iter().position(|&layer| layer == style.layer.0));
        for style in &mut styles {
            style.selectable = Some(style.layer.0) != locked;
        }
        let (column, row) = (x % grid.width, y % grid.height);
        let window = grid.window(column, row, REACH);
        let mut expected = Vec::new();
        for placed in all.iter().filter(|placed| Some(placed.layer.0) != locked) {
            let near = placed.lit(&window)?.iter().map(|&(c, r)| c.abs_diff(REACH).max(r.abs_diff(REACH))).min();
            if let Some(distance) = near {
                let place = order.iter().position(|&layer| layer == placed.layer.0);
                expected.push((distance as u8, Reverse(place), placed.path.clone(), placed.shape));
            }
        }
        expected.sort();
        let found = scene.hits(&grid, &styles, column, row)?;
        prop_assert!(found.complete);
        let hits: Vec<_> = found.hits.iter().map(|hit| (hit.distance, Reverse(order.iter().position(|&layer| layer == hit.layer.0)), hit.path.clone(), hit.shape)).collect();
        prop_assert_eq!(hits, expected);

        // Whatever is lit can be selected, and the outline of a hit is where it was found.
        let frame = scene.draw(&grid, &styles, u64::MAX)?;
        if styles.iter().any(|style| style.selectable && frame.is_lit(style.layer, column, row)) {
            prop_assert!(found.hits.first().is_some_and(|hit| hit.distance <= 1));
        }
        for hit in &found.hits {
            let placed = all.iter().find(|placed| placed.shape == hit.shape && placed.path == hit.path);
            let mask = scene.silhouette(hit, &grid)?;
            let lit: BTreeSet<(u32, u32)> =
                (0..grid.height).flat_map(|row| (0..grid.width).map(move |column| (column, row))).filter(|&(column, row)| mask.get(column, row)).collect();
            prop_assert_eq!(Some(lit), placed.map(|placed| placed.lit(&grid)).transpose()?);
        }
    }
}

#[test]
fn a_search_that_ends_early_still_has_the_topmost_layer_first() -> Result<()> {
    let mut builder = Builder::new()?;
    let (leaf, _) = builder.layout("leaf", &[(1, rect(0, 0, 100, 100)), (2, rect(0, 0, 100, 100))])?;
    let (_, top) = builder.layout("top", &[(3, rect(0, 0, 100, 100))])?;
    builder.array(top, leaf, at(0, 0), (1_000_000, 1_000_000), p(0, 0), p(0, 0))?;
    let (scene, styles) = index(&builder, top)?;
    let grid = PixelGrid::fit(scene.bounds().as_ref(), 50, 50)?;
    let found = scene.hits(&grid, &styles, 25, 25)?;
    assert_eq!((found.hits.len(), found.complete, found.hits[0].layer), (1_000, false, LayerId(3)));
    assert_eq!(found.hits[1].layer, LayerId(2));
    let few = Search { hits: 5, ..SEARCH };
    assert_eq!(scene.hits_within(&grid, &styles, 25, 25, few)?.hits.len(), 5);
    let short = scene.hits_within(&grid, &styles, 25, 25, Search { path_steps: 3, ..SEARCH })?;
    assert_eq!((short.hits.len(), short.complete), (4, false), "one shape of the layout itself, and three below");
    let tired = scene.hits_within(&grid, &styles, 25, 25, Search { steps: 4, ..SEARCH })?;
    assert!(!tired.complete && tired.hits.len() <= 1);
    Ok(())
}

#[test]
fn every_kind_of_shape_can_be_hit() -> Result<()> {
    let mut builder = Builder::new()?;
    let shapes = [
        (1, rect(0, 0, 10, 10)),
        (1, rect(20, 0, 20, 10)),
        (1, polygon(&[(40, 0), (50, 0), (40, 10)])),
        (1, wire(&[(60, 5), (75, 5)], 4, PathEnd::Round)),
        (1, label(90, 5, "a")),
    ];
    let (_, top) = builder.layout("top", &shapes)?;
    let (scene, styles) = index(&builder, top)?;
    // One nanometre for a pixel, with x = column and y = 20 - row.
    let mut grid = PixelGrid::at_zoom(40, 100, 30);
    grid.top = 20 << 20;
    let distance = |column, row| -> Result<Vec<u8>> { Ok(scene.hits(&grid, &styles, column, row)?.hits.iter().map(|hit| hit.distance).collect()) };
    assert_eq!(distance(5, 15)?, [0]);
    assert_eq!((distance(12, 15)?, distance(13, 15)?), (vec![3], vec![]), "column 9 is the last one it covers");
    assert_eq!((distance(20, 15)?, distance(23, 15)?, distance(17, 15)?), (vec![0], vec![3], vec![3]));
    assert_eq!((distance(48, 12)?, distance(49, 10)?), (vec![3], vec![]), "from the sloped side, not from the box");
    assert_eq!((distance(58, 15)?, distance(90, 15)?), (vec![0], vec![0]));
    assert!(matches!(scene.hits(&grid, &styles, 100, 0), Err(Refusal::Invalid { .. })));
    Ok(())
}

#[test]
fn a_shape_off_the_canvas_has_no_silhouette() -> Result<()> {
    let mut builder = Builder::new()?;
    let (leaf, _) = builder.layout("leaf", &[(1, polygon(&[(0, 0), (50, 0), (0, 50)]))])?;
    let (_, top) = builder.layout("top", &[])?;
    let far = i64::MAX / 2;
    builder.array(top, leaf, at(0, 0), (1_000_000_000, 1), p(far, 0), p(0, 0))?;
    let (scene, styles) = index(&builder, top)?;
    let grid = PixelGrid::fit(Some(&Rect { min: p(0, 0), max: p(50, 50) }), 50, 50)?;
    let mut hit = scene.hits(&grid, &styles, 20, 35)?.hits.remove(0);
    assert!(scene.silhouette(&hit, &grid)?.count() > 100);
    hit.path[0].column = 999_999_999;
    assert_eq!(scene.silhouette(&hit, &grid)?.count(), 0);
    Ok(())
}
