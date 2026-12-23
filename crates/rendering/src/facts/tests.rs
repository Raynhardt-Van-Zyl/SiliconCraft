use siliconcraft_geometry::{Rotation, Transform};

use super::*;
use crate::designs::{Builder, at, label, p, polygon, rect, wire};
use crate::{LayerStyle, PixelGrid, ViewId, project_styles};

/// The facts of the first shape at a point, at 1 nm for a pixel.
fn facts_at(builder: &Builder, view: ViewId, x: Coord, y: Coord) -> Result<ShapeFacts> {
    let scene = SceneIndex::build(&builder.design, view)?;
    let styles: Vec<LayerStyle> = project_styles(None, &scene.layers().iter().copied().collect())?;
    // The point is in the middle of the canvas.
    let grid = PixelGrid::fit(Some(&Rect { min: p(x, y), max: p(x, y) }), 11, 11)?;
    let hits = scene.hits(&grid, &styles, 5, 5)?.hits;
    scene.facts(hits.first().ok_or_else(|| Refusal::invalid("test", "nothing there"))?)
}

#[test]
fn a_placed_wire_is_described_in_both_coordinate_systems() -> Result<()> {
    let mut builder = Builder::new()?;
    let (leaf, leaf_view) = builder.layout("bars", &[(7, wire(&[(0, 0), (100, 0)], 10, PathEnd::Extended { begin: 2, end: 3 }))])?;
    let net = builder.design.create_net(leaf_view, "vdd")?;
    let wire = builder.design.view(leaf_view)?.shapes.keys().next().copied().ok_or(Refusal::overflow("test"))?;
    builder.design.assign_net(leaf_view, wire, Some(net))?;
    let (_, top) =
        builder.layout("top", &[(7, label(1_005, 60, "on it")), (8, label(1_000, 60, "other layer")), (7, label(1_006, 60, "beside it"))])?;
    let turned = Transform { rotation: Rotation::R90, ..at(1_000, 0) };
    builder.array(top, leaf, turned, (4, 1), p(500, 0), p(0, 0))?;
    let facts = facts_at(&builder, top, 1_000, 50)?;
    assert_eq!((facts.kind, facts.layer, facts.library.as_str(), facts.cell.as_str()), (ShapeKind::Wire, LayerId(7), "lib", "bars"));
    assert_eq!(facts.path, "x1[0,0]");
    assert_eq!(facts.bounds, [[995, -2], [1_005, 103]], "its ends are longer");
    assert_eq!((facts.points, facts.own_points), (vec![[1_000, 0], [1_000, 100]], vec![p(0, 0), p(100, 0)]));
    assert_eq!((facts.width, facts.end), (Some(10), Some(PathEnd::Extended { begin: 2, end: 3 })));
    assert_eq!((facts.stored_net.as_deref(), facts.approximate), (Some("vdd"), None));
    assert_eq!((facts.labels_on_it, facts.labels_complete), (Some(vec!["on it".into()]), true));
    Ok(())
}

#[test]
fn an_approximate_shape_gives_its_reason_and_the_bounds_of_its_points() -> Result<()> {
    let mut builder = Builder::new()?;
    let (_, top) = builder.layout("top", &[(1, wire(&[(0, 0), (100, 40)], 10, PathEnd::Flush)), (1, label(50, 20, "a"))])?;
    let facts = facts_at(&builder, top, 25, 10)?;
    assert_eq!((facts.bounds, facts.labels_on_it), ([[0, 0], [100, 40]], None));
    assert_eq!((facts.approximate, facts.path.as_str(), facts.stored_net), (Some("the wire has a sloped piece"), "", None));
    Ok(())
}

#[test]
fn long_lists_are_cut_and_say_so() -> Result<()> {
    let mut builder = Builder::new()?;
    let teeth: Vec<(Coord, Coord)> = (0..50).map(|index| (index * 10, if index % 2 == 0 { 0 } else { 40 })).chain([(490, 100), (0, 100)]).collect();
    let mut shapes = vec![(1, polygon(&teeth))];
    shapes.extend((0..17).map(|index| (1, label(200 + index, 90, &format!("n{index}")))));
    // The same text twice counts once, and a label below the outline is not on it.
    shapes.extend([(1, label(300, 90, "n0")), (1, label(110, 20, "no"))]);
    let (_, top) = builder.layout("top", &shapes)?;
    let facts = facts_at(&builder, top, 60, 90)?;
    assert_eq!((facts.kind, facts.points.len(), facts.points_left_out), (ShapeKind::Polygon, 32, 20));
    let labels = facts.labels_on_it.unwrap_or_default();
    assert_eq!((labels.len(), facts.labels_complete), (16, false));
    assert!(labels.iter().all(|label| label.starts_with('n') && label != "no"));
    Ok(())
}

#[test]
fn a_label_lists_the_other_labels_at_its_point() -> Result<()> {
    let mut builder = Builder::new()?;
    let (_, top) = builder.layout("top", &[(1, label(5, 5, "a")), (1, label(5, 5, "b")), (1, label(6, 5, "c"))])?;
    let facts = facts_at(&builder, top, 5, 5)?;
    assert_eq!((facts.kind, facts.text.as_deref(), facts.labels_on_it), (ShapeKind::Label, Some("a"), Some(vec!["b".into()])));

    // The same label in another placement of its cell is another one.
    let (mark, _) = builder.layout("mark", &[(1, label(0, 0, "vdd"))])?;
    let (_, top) = builder.layout("two", &[])?;
    builder.place(top, mark, at(5, 5))?;
    builder.place(top, mark, at(5, 5))?;
    assert_eq!(facts_at(&builder, top, 5, 5)?.labels_on_it, Some(vec!["vdd".into()]));
    Ok(())
}

#[test]
fn a_long_path_names_its_ends() -> Result<()> {
    let mut builder = Builder::new()?;
    let (mut below, _) = builder.layout("c0", &[(1, rect(0, 0, 10, 10))])?;
    let mut top = ViewId(0);
    for level in 1..=20 {
        let (cell, view) = builder.layout(&format!("c{level}"), &[])?;
        if level == 20 {
            builder.design.place_instance(view, below, "odd/name", at(0, 0)).map(|_| ())?
        } else {
            builder.place(view, below, at(0, 0))?
        }
        (below, top) = (cell, view);
    }
    assert_eq!(facts_at(&builder, top, 5, 5)?.path, "\"odd/name\"/x19/x18/x17/x16/(10 more)/x5/x4/x3/x2/x1");
    Ok(())
}
