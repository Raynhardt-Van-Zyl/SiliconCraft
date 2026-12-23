use proptest::prelude::*;
use siliconcraft_geometry::PathEnd;

use super::*;
use crate::designs::{Builder, build, designs, p, rect, wire};
use crate::exact::grids;
use crate::{FRAME_STEPS, LayerId, PixelGrid, Rect, Result, SceneIndex, ViewId, project_styles};

const RED: [u8; 3] = [240, 16, 16];

fn pixel(picture: &Picture, column: u32, row: u32) -> [u8; 3] {
    let start = 3 * (row as usize * picture.width as usize + column as usize);
    [0, 1, 2].map(|channel| picture.rgb[start + channel])
}

fn scene(builder: &Builder, view: ViewId) -> Result<(SceneIndex, Vec<LayerStyle>)> {
    let scene = SceneIndex::build(&builder.design, view)?;
    let styles = project_styles(None, &scene.layers().iter().copied().collect())?;
    Ok((scene, styles))
}

/// 1 nm for a pixel, with x = column and y = height - row.
fn grid(width: u32, height: u32) -> PixelGrid {
    let mut grid = PixelGrid::at_zoom(40, width, height);
    grid.top = i128::from(height) << 20;
    grid
}

/// The colours of layers one by one and pixel by pixel, straight from the description of [`paint`].
fn slowly(frame: &Frame, styles: &[LayerStyle], theme: Theme, selected: Option<&Mask>) -> Picture {
    let (width, height) = frame.size;
    let mut rgb = Vec::new();
    for (row, column) in (0..height).flat_map(|row| (0..width).map(move |column| (row, column))) {
        let has_dark_neighbour = |mask: &Mask, border: bool| {
            [(0i64, 1i64), (1, 0), (0, -1), (-1, 0)].iter().any(|&(right, down)| {
                let (c, r) = (i64::from(column) + right, i64::from(row) + down);
                let inside = (0..i64::from(width)).contains(&c) && (0..i64::from(height)).contains(&r);
                if inside { !mask.get(c as u32, r as u32) } else { border }
            })
        };
        let mut colour = theme.canvas();
        for ink in &frame.inks {
            let Some(style) = styles.iter().find(|style| style.layer == ink.layer) else { continue };
            if !ink.ink.get(column, row) {
                continue;
            }
            let [r, g, b, alpha] = style.rgba;
            let (c, r2) = (i64::from(column), i64::from(row));
            let alpha = if has_dark_neighbour(&ink.ink, false) {
                let rough = ink.rough.as_ref().is_some_and(|rough| rough.get(column, row));
                if rough && (c + r2) % 4 >= 2 { 128 } else { 255 }
            } else {
                let filled = match style.fill {
                    Fill::Solid => true,
                    Fill::Hatched => (c + r2) % 8 == 0,
                    Fill::CrossHatched => (c + r2) % 8 == 0 || (c - r2) % 8 == 0,
                    Fill::Dotted => c % 4 == 0 && r2 % 4 == 0,
                    Fill::Outline => c % 16 == 8 && r2 % 16 == 8,
                };
                if filled { alpha } else { 0 }
            };
            blend(&mut colour, theme.shade([r, g, b]), alpha);
        }
        if selected.is_some_and(|mask| mask.get(column, row) && has_dark_neighbour(mask, true)) {
            colour = theme.selection();
        }
        if frame.unfinished.as_ref().is_some_and(|mask| mask.get(column, row) && ((column + row) % 16 < 2 || has_dark_neighbour(mask, true))) {
            colour = theme.stripes();
        }
        rgb.extend(colour);
    }
    Picture { width, height, rgb }
}

proptest! {
    #[test]
    fn a_picture_has_the_colours_that_the_description_gives(
        cells in designs(), grid in grids(), steps in prop_oneof![Just(FRAME_STEPS), 0u64..60], light in any::<bool>(), wide in 60u32..140,
        fills in prop::collection::vec(prop::sample::select(vec![Fill::Solid, Fill::Hatched, Fill::CrossHatched, Fill::Dotted, Fill::Outline]), 3),
    ) {
        let (design, view) = build(&cells)?;
        let scene = SceneIndex::build(&design, view)?;
        let mut styles = project_styles(None, &(1..4).map(LayerId).collect())?;
        for (style, fill) in styles.iter_mut().zip(fills) {
            style.fill = fill;
        }
        // Wide enough for several words.
        let grid = PixelGrid { width: wide, ..grid };
        let frame = scene.draw(&grid, &styles, steps)?;
        let hit = scene.hits(&grid, &styles, wide / 2, grid.height / 2)?.hits.into_iter().next();
        let selected = hit.map(|hit| scene.silhouette(&hit, &grid)).transpose()?;
        let theme = if light { Theme::Light } else { Theme::Dark };
        prop_assert!(paint(&frame, &styles, theme, selected.as_ref())? == slowly(&frame, &styles, theme, selected.as_ref()));
    }
}

#[test]
fn a_solid_rectangle_has_a_full_edge_and_a_mixed_inside() -> Result<()> {
    let mut builder = Builder::new()?;
    let (_, top) = builder.layout("top", &[(1, rect(2, 2, 8, 8))])?;
    let (scene, styles) = scene(&builder, top)?;
    assert_eq!(styles[0].rgba[..3], RED);
    let picture = paint(&scene.draw(&grid(10, 10), &styles, FRAME_STEPS)?, &styles, Theme::Dark, None)?;
    assert_eq!((pixel(&picture, 1, 5), pixel(&picture, 2, 5), pixel(&picture, 3, 5)), ([16, 16, 20], [245, 105, 105], [160, 72, 73]));
    // An area that fills the canvas has no edge at its border.
    let inside = PixelGrid::fit(Some(&Rect { min: p(4, 4), max: p(6, 6) }), 9, 9)?;
    let picture = paint(&scene.draw(&inside, &styles, FRAME_STEPS)?, &styles, Theme::Dark, None)?;
    assert_eq!(pixel(&picture, 0, 0), [160, 72, 73]);
    Ok(())
}

#[test]
fn approximate_edges_are_dashed_and_unfinished_parts_striped() -> Result<()> {
    let mut builder = Builder::new()?;
    let (_, top) = builder.layout("top", &[(1, wire(&[(5, 10), (55, 10)], 10, PathEnd::Round))])?;
    let (scene, styles) = scene(&builder, top)?;
    let frame = scene.draw(&grid(60, 20), &styles, FRAME_STEPS)?;
    let picture = paint(&frame, &styles, Theme::Dark, None)?;
    // The upper edge of the wire is in row 5.
    let edge: Vec<[u8; 3]> = (20..28).map(|column| pixel(&picture, column, 5)).collect();
    let (full, faint) = ([245, 105, 105], [131, 61, 63]);
    assert_eq!(edge, [full, faint, faint, full, full, faint, faint, full]);

    let cut = scene.draw(&grid(60, 20), &styles, 0)?;
    for (theme, stripe) in [(Theme::Dark, [255, 200, 0]), (Theme::Light, [176, 64, 0])] {
        let picture = paint(&cut, &styles, theme, None)?;
        assert_eq!((16..20).map(|column| pixel(&picture, column, 0) == stripe).collect::<Vec<_>>(), [false; 4], "above the wire");
        let striped: Vec<bool> = (24..42).map(|column| pixel(&picture, column, 8) == stripe).collect();
        assert_eq!(striped.iter().filter(|&&striped| striped).count(), 4);
        assert!(striped[0] && striped[1] && !striped[2] && striped[16]);
    }
    Ok(())
}

#[test]
fn an_unfinished_part_of_any_size_can_be_seen() -> Result<()> {
    // Parts of 1 to 6 pixels fall between two stripes at some places.
    for (x, side) in (0..16).flat_map(|x| [0, 2, 5].map(|side| (x, side))) {
        let mut builder = Builder::new()?;
        let (_, top) = builder.layout("top", &[(1, rect(x, 10, x + side, 10 + side))])?;
        let (scene, styles) = scene(&builder, top)?;
        let picture = paint(&scene.draw(&grid(30, 30), &styles, 0)?, &styles, Theme::Dark, None)?;
        // The pixel that holds the lower left corner.
        assert_eq!(pixel(&picture, x as u32, 20), Theme::Dark.stripes(), "{side} nm at {x}");
        assert_eq!(pixel(&picture, x as u32 + 8, 20), Theme::Dark.canvas());
    }
    Ok(())
}

#[test]
fn the_layers_below_many_others_change_a_colour_by_at_most_one() -> Result<()> {
    // Forty solid layers, each a little smaller than the one below it, so that every number of them occurs.
    let mut builder = Builder::new()?;
    let shapes: Vec<_> = (0..40).map(|layer| (layer, rect(i64::from(layer) * 2, i64::from(layer) / 2, 100, 40))).collect();
    let (_, top) = builder.layout("top", &shapes)?;
    let (scene, mut styles) = scene(&builder, top)?;
    // Weak colours hide nothing.
    for (index, style) in styles.iter_mut().enumerate().filter(|(index, _)| index % 5 == 4) {
        style.rgba[3] = 20 + index as u8;
    }
    let frame = scene.draw(&grid(100, 40), &styles, FRAME_STEPS)?;
    for theme in [Theme::Dark, Theme::Light] {
        let (fast, slow) = (paint(&frame, &styles, theme, None)?, slowly(&frame, &styles, theme, None));
        for (index, (fast, slow)) in fast.rgb.iter().zip(&slow.rgb).enumerate() {
            assert!(fast.abs_diff(*slow) <= 1, "{fast} and {slow} in byte {index}");
        }
    }
    Ok(())
}

#[test]
fn what_cannot_be_painted_is_refused_and_not_left_out() -> Result<()> {
    let mut builder = Builder::new()?;
    let (_, top) = builder.layout("top", &[(1, rect(0, 0, 5, 5)), (2, rect(0, 0, 5, 5))])?;
    let (scene, styles) = scene(&builder, top)?;
    let frame = scene.draw(&grid(10, 10), &styles, FRAME_STEPS)?;
    let refusal = paint(&frame, &styles[..1], Theme::Dark, None).err().map(|refusal| refusal.to_string()).unwrap_or_default();
    assert!(refusal.contains("no style for layer 2"), "{refusal}");
    let other = Mask::new(&grid(10, 11));
    assert!(matches!(paint(&frame, &styles, Theme::Dark, Some(&other)), Err(Refusal::Invalid { .. })));
    Ok(())
}

#[test]
fn only_the_layers_that_show_are_painted() -> Result<()> {
    let mut builder = Builder::new()?;
    let (_, top) = builder.layout("top", &(0..50).map(|layer| (layer, rect(0, 0, 100, 40))).collect::<Vec<_>>())?;
    let (scene, mut styles) = scene(&builder, top)?;
    let inside = PixelGrid::fit(Some(&Rect { min: p(40, 10), max: p(60, 20) }), 70, 20)?;
    let mut count = |fill: Fill, alpha: u8, row: u32| -> Result<usize> {
        for style in &mut styles {
            (style.fill, style.rgba[3]) = (fill, alpha);
        }
        let frame = scene.draw(&inside, &styles, FRAME_STEPS)?;
        let layers: Vec<Layer<'_>> = frame.inks.iter().zip(&styles).map(|(ink, style)| (ink, style, [0; 3])).collect();
        let mut found = Vec::new();
        strokes(&layers, row, 1, Open::new(6), &mut found);
        Ok(found.len())
    };
    assert_eq!(count(Fill::Solid, 255, 5)?, 1);
    assert_eq!((count(Fill::Solid, 160, 5)?, count(Fill::Solid, 128, 5)?), (8, 8));
    assert_eq!(count(Fill::Solid, 127, 5)?, 50, "a weak colour hides too little");
    assert_eq!((count(Fill::Dotted, 255, 4)?, count(Fill::Dotted, 255, 5)?), (1, 0));
    Ok(())
}

/// The relative luminance of WCAG 2.2.
fn luminance(rgb: [u8; 3]) -> f64 {
    let linear = rgb.map(|channel| {
        let value = f64::from(channel) / 255.0;
        if value <= 0.04045 { value / 12.92 } else { ((value + 0.055) / 1.055).powf(2.4) }
    });
    0.2126 * linear[0] + 0.7152 * linear[1] + 0.0722 * linear[2]
}

#[test]
fn the_first_sixty_layers_stand_out_and_differ_in_both_themes() -> Result<()> {
    let styles = project_styles(None, &(0..60).map(LayerId).collect())?;
    for theme in [Theme::Dark, Theme::Light] {
        let canvas = luminance(theme.canvas());
        let shades: Vec<[u8; 3]> = styles.iter().map(|style| theme.shade([style.rgba[0], style.rgba[1], style.rgba[2]])).collect();
        for (index, &shade) in shades.iter().enumerate() {
            let (bright, dark) = (luminance(shade).max(canvas), luminance(shade).min(canvas));
            assert!((bright + 0.05) / (dark + 0.05) >= 4.0, "{shade:?} on {theme:?}");
            for &other in &shades[..index] {
                let distance: u32 = (0..3).map(|channel| u32::from(shade[channel].abs_diff(other[channel])).pow(2)).sum();
                assert!(distance >= 28 * 28, "{shade:?} and {other:?} on {theme:?}");
            }
        }
    }
    Ok(())
}
