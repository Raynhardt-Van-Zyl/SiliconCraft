//! Finding the net of a placed shape, the geometry of a net, and what the names could show.

use siliconcraft_geometry::Region;

use super::*;

fn own(shape: ShapeId, layer: LayerId) -> PlacedShape {
    PlacedShape { path: vec![], shape, layer }
}

fn assert_invalid<T: std::fmt::Debug>(result: Result<T>, expected: &[&str]) {
    let Err(Refusal::Invalid { reason, .. }) = &result else { panic!("expected a refusal, got {result:?}") };
    assert!(expected.iter().all(|&part| reason.contains(part)), "{expected:?} is not all in {reason:?}");
}

#[test]
fn a_placed_shape_leads_to_its_net_and_its_rectangles_in_top_coordinates() -> Result<()> {
    let mut design = Design::new()?;
    let (leaf, leaf_view) = design.cell("leaf")?;
    let ell = Polygon { points: [(0, 0), (4, 0), (4, 1), (1, 1), (1, 3), (0, 3)].map(|(x, y)| p(x, y)).to_vec() };
    let ell = design.database.insert_shape(leaf_view, METAL1, Geometry::Polygon(ell))?;
    let (_, view) = design.cell("top")?;
    let array = ArraySpec { columns: 3, rows: 2, column_pitch: p(20, 0), row_pitch: p(0, 10) };
    let turned = Transform { rotation: Rotation::R90, ..at(100, 0) };
    let instance = design.database.place_array_instance(view, leaf, "ells", turned, array)?;
    let strap = design.add(view, METAL1, rect(99, 0, 160, 1))?;
    let extracted = design.extract(view)?;

    let placed = |column, row| PlacedShape { path: vec![PathStep { instance, column, row }], shape: ell, layer: METAL1 };
    assert_eq!(extracted.net_of(&own(strap, METAL1))?, Some(0));
    for column in 0..3 {
        assert_eq!(extracted.net_of(&placed(column, 0))?, Some(0), "the strap crosses the lower row");
        assert_eq!(extracted.net_of(&placed(column, 1))?, Some(1 + column as usize), "the upper row stands alone");
        // The turned L has its long side upright, to the left of its origin.
        let (x, y) = (100 + 20 * Coord::from(column), 10);
        let expected = vec![rect(x - 1, y, x, y + 4), rect(x - 3, y, x - 1, y + 1)];
        let rectangles = extracted.rectangles_of(&placed(column, 1))?.to_vec();
        assert_eq!(Region::from_rectangles(rectangles)?, Region::from_rectangles(expected)?);
    }
    for (column, row) in [(3, 0), (0, 2)] {
        assert_invalid(extracted.net_of(&placed(column, row)), &[&format!("ID {} on layer 4", ell.0), "column: "]);
    }
    assert_invalid(extracted.rectangles_of(&own(ell, METAL1)), &["was extracted at the path []"]);
    assert_invalid(extracted.net_of(&own(strap, METAL2)), &["layer 6"]);
    Ok(())
}

#[test]
fn shapes_that_connect_nothing_are_told_apart_from_shapes_that_were_not_read() -> Result<()> {
    let shapes = [
        (VIA1, rect(50, 50, 51, 51)), // covers nothing
        (METAL1, rect(0, 0, 4, 4)),
        (VIA1, rect(1, 1, 2, 2)), // covers one layer
        (METAL1, rect(9, 0, 9, 4)),
        (TEXT, rect(0, 0, 4, 4)),
        (VIA1, rect(3, 1, 8, 2)),
        (METAL2, rect(6, 0, 9, 4)),
    ];
    let (mut design, view, [stray, bottom, single, line, drawing, cut, top]) = flat(shapes)?;
    let label = design.label(view, METAL1, p(1, 1), "a")?;
    let extracted = design.extract(view)?;
    let net_of = |shape, layer| extracted.net_of(&own(shape, layer));
    assert_eq!([net_of(bottom, METAL1)?, net_of(cut, VIA1)?, net_of(top, METAL2)?], [Some(0); 3]);
    assert_eq!([net_of(stray, VIA1)?, net_of(single, VIA1)?, net_of(line, METAL1)?], [None; 3]);
    assert_eq!(extracted.rectangles_of(&own(stray, VIA1))?, [rect(50, 50, 51, 51)]);
    assert_eq!(extracted.rectangles_of(&own(single, VIA1))?, [rect(1, 1, 2, 2)]);
    assert!(extracted.rectangles_of(&own(line, METAL1))?.is_empty());
    for (shape, layer) in [(drawing, TEXT), (label, METAL1)] {
        assert_invalid(net_of(shape, layer), &["no conductor or cut", &format!("ID {}", shape.0)]);
    }
    Ok(())
}

#[test]
fn the_geometry_of_a_net_has_every_layer_and_nothing_of_other_nets() -> Result<()> {
    let shapes = [
        (METAL1, rect(0, 0, 10, 2)),
        (METAL2, rect(20, 20, 22, 22)), // another net
        (METAL1, rect(8, 0, 14, 2)),
        (VIA1, rect(1, 0, 2, 1)),
        (METAL2, rect(0, 0, 3, 9)),
        (VIA1, rect(2, 0, 3, 1)),
        (VIA1, rect(20, 20, 21, 21)), // on no net
    ];
    let (design, view, _) = flat(shapes)?;
    let extracted = design.extract(view)?;
    let expected = [
        (VIA1, vec![rect(1, 0, 2, 1), rect(2, 0, 3, 1)], vec![rect(1, 0, 3, 1)]),
        (METAL1, vec![rect(0, 0, 10, 2), rect(8, 0, 14, 2)], vec![rect(0, 0, 14, 2)]),
        (METAL2, vec![rect(0, 0, 3, 9)], vec![rect(0, 0, 3, 9)]),
    ];
    let rectangles = expected.iter().map(|(layer, drawn, _)| (*layer, drawn.clone())).collect::<BTreeMap<_, _>>();
    assert_eq!(extracted.net_rectangles(0)?, rectangles);
    let merged = extracted.net_regions(0)?;
    assert_eq!(merged.keys().copied().collect::<Vec<_>>(), [METAL1, VIA1, METAL2]);
    for (layer, _, pieces) in expected {
        assert_eq!(merged[&layer].rectangles(), pieces);
    }
    assert_eq!(extracted.net_rectangles(1)?, BTreeMap::from([(METAL2, vec![rect(20, 20, 22, 22)])]));
    assert_invalid(extracted.net_rectangles(2), &["there is no net 2: the view has 2"]);
    assert_invalid(extracted.net_regions(usize::MAX), &["there is no net"]);
    Ok(())
}

#[test]
fn a_net_as_large_as_the_plane_has_exact_geometry() -> Result<()> {
    let (lo, hi) = (Coord::MIN, Coord::MAX);
    let (design, view, _) = flat([(METAL1, rect(lo, lo, 0, hi)), (METAL1, rect(0, hi - 1, hi, hi))])?;
    let merged = design.extract(view)?.net_regions(0)?;
    assert_eq!(merged[&METAL1].rectangles(), [rect(lo, lo, 0, hi - 1), rect(lo, hi - 1, hi, hi)]);
    Ok(())
}

#[test]
fn a_net_that_could_merge_into_too_many_rectangles_is_refused_and_keeps_its_own() -> Result<()> {
    // Tall wires on a strap, and a comb of small teeth on the last wire that gives them many heights.
    // Merged it stays small, so that a missing limit only costs time.
    const WIRES: u32 = 2_048;
    let comb = |teeth: u32, layers: &[LayerId]| -> Result<Connectivity> {
        let mut design = Design::new()?;
        let height = 2 * Coord::from(teeth);
        let ((wire, wire_view), (tooth, tooth_view), (_, view)) = (design.cell("wire")?, design.cell("tooth")?, design.cell("top")?);
        let last = 2 * Coord::from(WIRES) - 1;
        for &layer in layers {
            design.add(wire_view, layer, rect(0, 0, 1, height))?;
            design.add(tooth_view, layer, rect(0, 0, 1, 1))?;
            design.add(view, layer, rect(0, -1, last, 0))?;
        }
        let row = |columns, rows| ArraySpec { columns, rows, column_pitch: p(2, 0), row_pitch: p(0, 2) };
        design.add(view, VIA1, rect(0, -1, 1, 0))?;
        design.database.place_array_instance(view, wire, "wires", Transform::default(), row(WIRES, 1))?;
        design.database.place_array_instance(view, tooth, "teeth", at(last, 1), row(1, teeth))?;
        design.extract(view)
    };
    // The strap crosses one slab, each tooth one and each wire all but the lowest.
    let costly = comb(4_096, &[METAL1])?;
    let refusal = costly.net_regions(0);
    let expected = "merging net 0 could give up to 16781313 rectangles, more than the limit of 16777216";
    assert!(matches!(&refusal, Err(Refusal::Unsupported { reason, .. }) if reason.contains(expected)), "{refusal:?}");
    assert_eq!(costly.net_rectangles(0)?[&METAL1].len(), 1 + 2_048 + 4_096);

    // Half the teeth on each of two layers and the cuts that join them. The limit is for the whole call.
    let refusal = comb(2_048, &[METAL1, METAL2])?.net_regions(0);
    assert!(matches!(&refusal, Err(Refusal::Unsupported { reason, .. }) if reason.contains("up to 16781315 rectangles")), "{refusal:?}");

    let merged = comb(8, &[METAL1])?.net_regions(0)?;
    assert_eq!(merged[&METAL1].area()?, i128::from(2 * WIRES - 1) + i128::from(WIRES) * 16 + 8);
    Ok(())
}

#[test]
fn the_status_says_when_the_labels_could_not_show_a_short_or_an_open() -> Result<()> {
    let wires = [(METAL1, rect(0, 0, 4, 4)), (METAL1, rect(10, 0, 14, 4))];
    let coverage = |names, repeated| NameCoverage { names, repeated };
    // Labels by their place on the wires, and what they show.
    type Labels = &'static [(Coord, &'static str)];
    let cases: [(Labels, NameCoverage, Status); 10] = [
        (&[], coverage(0, 0), Status::NotChecked),
        (&[(0, "a")], coverage(1, 0), Status::NotChecked),
        // Labels on one spot are always on one net.
        (&[(0, "a"), (0, "a")], coverage(1, 0), Status::NotChecked),
        (&[(0, "a"), (10, "b")], coverage(2, 0), Status::NothingFound),
        (&[(0, "a"), (0, "a"), (10, "b")], coverage(2, 0), Status::NothingFound),
        (&[(0, "a"), (1, "a")], coverage(1, 1), Status::NothingFound),
        (&[(0, "a"), (1, "a"), (10, "b")], coverage(2, 1), Status::NothingFound),
        (&[(0, "a"), (1, "b")], coverage(2, 0), Status::Found),
        (&[(0, "a"), (10, "a")], coverage(1, 1), Status::Found),
        (&[(6, "a")], coverage(0, 0), Status::Found),
    ];
    for (labels, names, status) in cases {
        let (mut design, view, _) = flat(wires)?;
        for &(x, text) in labels {
            design.label(view, METAL1, p(x, 0), text)?;
        }
        let extracted = design.extract(view)?;
        assert_eq!((extracted.coverage(), extracted.status()), (names, status), "{labels:?}");
    }
    // One point on two layers is two places.
    let (mut design, view, _) = flat([(METAL1, rect(0, 0, 4, 4)), (VIA1, rect(1, 1, 2, 2)), (METAL2, rect(0, 0, 4, 4))])?;
    design.label(view, METAL1, p(0, 0), "a")?;
    design.label(view, METAL2, p(0, 0), "a")?;
    let extracted = design.extract(view)?;
    assert_eq!((extracted.coverage(), extracted.status()), (coverage(1, 1), Status::NothingFound));
    // Every other loose end counts too.
    for loose in [(VIA1, rect(1, 1, 2, 2)), (METAL1, rect(20, 0, 20, 4)), (METAL1_PIN, rect(20, 0, 24, 4))] {
        let (mut design, view, _) = flat([wires[0], wires[1], loose])?;
        design.label(view, METAL1, p(0, 0), "a")?;
        design.label(view, METAL1, p(10, 0), "b")?;
        let extracted = design.extract(view)?;
        assert_eq!((extracted.status(), extracted.loose_ends().count()), (Status::Found, 1), "{loose:?}");
    }
    Ok(())
}

#[test]
fn names_inside_placed_cells_do_not_count_as_checked() -> Result<()> {
    let mut design = Design::new()?;
    let (leaf, leaf_view) = design.cell("leaf")?;
    design.add(leaf_view, METAL1, rect(0, 0, 4, 4))?;
    for (x, name) in [(1, "a"), (1, "b"), (2, "b")] {
        design.label(leaf_view, METAL1, p(x, 1), name)?;
    }
    let (_, view) = design.cell("top")?;
    design.database.place_instance(view, leaf, "leaf", Transform::default())?;
    let extracted = design.extract(view)?;
    assert_eq!((extracted.coverage(), extracted.status()), (NameCoverage { names: 0, repeated: 0 }, Status::NotChecked));
    let own = design.extract(leaf_view)?;
    assert_eq!((own.coverage(), own.status()), (NameCoverage { names: 2, repeated: 1 }, Status::Found));
    Ok(())
}
