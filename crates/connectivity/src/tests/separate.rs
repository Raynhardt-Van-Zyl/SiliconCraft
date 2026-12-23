//! Cutting diffusion under gates before the nets are traced.

use super::*;
use crate::separate::{LIMITS, Limits};

const GATES: Separation = Separation { conductor: DIFFUSION, by: POLY };

fn separated(design: &Design, view: ViewId) -> Result<Connectivity> {
    extract_separated(&design.database, view, &design.technology, &[GATES])
}

fn own(shape: ShapeId, layer: LayerId) -> PlacedShape {
    PlacedShape { path: vec![], shape, layer }
}

fn refusal<T: std::fmt::Debug>(result: Result<T>) -> String {
    match result {
        Err(refusal) => refusal.to_string(),
        Ok(found) => panic!("expected a refusal, got {found:?}"),
    }
}

/// A transistor without its contacts.
fn transistor<const N: usize>(more: [(LayerId, Rect); N]) -> Result<(Design, ViewId, [ShapeId; 2], [ShapeId; N])> {
    let (mut design, view, both) = flat([(DIFFUSION, rect(0, 0, 300, 240)), (POLY, rect(100, -20, 200, 260))])?;
    let mut ids = [ShapeId(0); N];
    for (id, (layer, rect)) in ids.iter_mut().zip(more) {
        *id = design.add(view, layer, rect)?;
    }
    Ok((design, view, both, ids))
}

#[test]
fn a_gate_leaves_source_and_drain_on_two_nets() -> Result<()> {
    let (design, view, [active, gate], []) = transistor([])?;
    assert_eq!(nets(&design.extract(view)?), [vec![active], vec![gate]]);
    assert!(design.extract(view)?.separations().is_empty());

    let extracted = separated(&design, view)?;
    assert_eq!(nets(&extracted), [vec![active], vec![active], vec![gate]]);
    assert_eq!((extracted.separations(), extracted.covered()), (&[GATES][..], &[][..]));
    assert_eq!(extracted.net_rectangles(0)?, [(DIFFUSION, vec![rect(0, 0, 100, 240)])].into());
    assert_eq!(extracted.net_rectangles(1)?, [(DIFFUSION, vec![rect(200, 0, 300, 240)])].into());
    let net = |x, y| extracted.net_on_square(DIFFUSION, p(x, y));
    assert_eq!((net(99, 0)?, net(100, 0)?, net(200, 0)?), (Some(0), None, Some(1)));
    assert_eq!((net(299, 239)?, net(300, 239)?, net(299, 240)?), (Some(1), None, None));
    assert_eq!(extracted.net_on_square(POLY, p(100, 0))?, Some(2));

    // The whole shape is on both nets, so it has no one net.
    let text = refusal(extracted.net_of(&own(active, DIFFUSION)));
    assert!(text.contains(&format!("shape {} on layer 2 was cut into parts on 2 nets: 0, 1", active.0)), "{text}");
    assert_eq!(extracted.rectangles_of(&own(active, DIFFUSION))?, [rect(0, 0, 100, 240), rect(200, 0, 300, 240)]);
    assert_eq!(extracted.net_of(&own(gate, POLY))?, Some(2));
    Ok(())
}

#[test]
fn a_contact_joins_what_is_left_under_it() -> Result<()> {
    // Over the gate, the diffusion below it is gone. Across the gate's edge, both are there.
    for (cut, joined, dangles) in [(rect(140, 40, 160, 60), vec![POLY, METAL1], false), (rect(90, 40, 110, 60), vec![POLY, DIFFUSION, METAL1], false)]
    {
        let (design, view, [active, gate], [_, metal]) = transistor([(CONTACT, cut), (METAL1, rect(80, 30, 170, 70))])?;
        let extracted = separated(&design, view)?;
        let net = extracted.net_of(&own(metal, METAL1))?;
        assert_eq!(extracted.net_of(&own(gate, POLY))?, net);
        assert_eq!(extracted.net_on_square(DIFFUSION, p(0, 0))? == net, joined.contains(&DIFFUSION));
        assert_ne!(extracted.net_on_square(DIFFUSION, p(200, 0))?, net);
        assert_eq!(!extracted.dangling_cuts().is_empty(), dangles);
        assert!(extracted.net_of(&own(active, DIFFUSION)).is_err());
    }
    Ok(())
}

#[test]
fn parts_joined_again_by_metal_are_one_net_and_two_entries() -> Result<()> {
    let shapes = [(CONTACT, rect(10, 10, 20, 20)), (CONTACT, rect(280, 10, 290, 20)), (METAL1, rect(0, 0, 300, 30))];
    let (design, view, [active, gate], [left, right, metal]) = transistor(shapes)?;
    let extracted = separated(&design, view)?;
    assert_eq!(nets(&extracted), [vec![active, active, left, right, metal], vec![gate]]);
    assert_eq!(extracted.net_of(&own(active, DIFFUSION))?, Some(0));
    assert_eq!(extracted.net_rectangles(0)?[&DIFFUSION], [rect(0, 0, 100, 240), rect(200, 0, 300, 240)]);
    Ok(())
}

#[test]
fn a_conductor_with_nothing_left_is_listed_and_has_no_net() -> Result<()> {
    let (mut design, view, [active, gate], [small, line, last]) =
        transistor([(DIFFUSION, rect(120, 0, 200, 20)), (DIFFUSION, rect(5, 0, 5, 9)), (DIFFUSION, rect(400, 0, 401, 1))])?;
    let extracted = separated(&design, view)?;
    assert_eq!(nets(&extracted), [vec![active], vec![active], vec![gate], vec![last]]);
    assert_eq!(ids(extracted.covered()), [small]);
    for shape in [small, line] {
        assert_eq!(extracted.net_of(&own(shape, DIFFUSION))?, None);
        assert_eq!(extracted.rectangles_of(&own(shape, DIFFUSION))?, []);
    }
    assert_eq!(extracted.net_of(&own(last, DIFFUSION))?, Some(3));
    assert!(refusal(extracted.net_of(&own(small, POLY))).contains("was extracted at the path []"));

    // A label over the gate has no diffusion below it. The boundary still counts.
    design.label(view, DIFFUSION, p(150, 100), "lost")?;
    design.label(view, DIFFUSION, p(100, 100), "left")?;
    let extracted = separated(&design, view)?;
    assert_eq!(extracted.nets()[0].names, ["left"]);
    assert_eq!(
        extracted.unattached_labels().iter().map(|label| (&*label.label.text, label.reason)).collect::<Vec<_>>(),
        [("lost", UnattachedReason::NoConductor)]
    );
    Ok(())
}

#[test]
fn gates_of_other_cells_cut_and_every_placement_is_cut_on_its_own() -> Result<()> {
    let mut design = Design::new()?;
    let (leaf, leaf_view) = design.cell("leaf")?;
    let active = design.add(leaf_view, DIFFUSION, rect(0, 0, 30, 10))?;
    let (_, view) = design.cell("top")?;
    let array = ArraySpec { columns: 3, rows: 1, column_pitch: p(100, 0), row_pitch: p(0, 0) };
    let instance = design.database.place_array_instance(view, leaf, "leaves", at(0, 0), array)?;
    design.add(view, POLY, rect(110, -5, 120, 15))?;
    let extracted = separated(&design, view)?;
    let placed = |column| PlacedShape { path: vec![PathStep { instance, column, row: 0 }], shape: active, layer: DIFFUSION };
    assert_eq!((extracted.net_of(&placed(0))?, extracted.net_of(&placed(2))?), (Some(1), Some(4)));
    assert!(refusal(extracted.net_of(&placed(1))).contains("on 2 nets: 2, 3"));
    assert_eq!(extracted.rectangles_of(&placed(1))?, [rect(100, 0, 110, 10), rect(120, 0, 130, 10)]);
    Ok(())
}

#[test]
fn many_nets_of_one_shape_are_counted_after_the_first_eight() -> Result<()> {
    let mut design = Design::new()?;
    let (_, view) = design.cell("top")?;
    let active = design.add(view, DIFFUSION, rect(0, 0, 200, 10))?;
    for index in 0..10 {
        design.add(view, POLY, rect(20 * index + 5, 0, 20 * index + 10, 10))?;
    }
    let text = refusal(separated(&design, view)?.net_of(&own(active, DIFFUSION)));
    assert!(text.contains("on 11 nets: 0, 1, 2, 3, 4, 5, 6, 7 and 3 more"), "{text}");
    Ok(())
}

#[test]
fn squares_are_told_apart_where_points_are_not() -> Result<()> {
    // Two nets that meet at a corner, a sliver, and both ends of the coordinate range.
    let (lo, hi) = (Coord::MIN, Coord::MAX);
    let shapes = [rect(0, 0, 10, 10), rect(10, 10, 20, 20), rect(30, 0, 31, 9), rect(lo, lo, lo + 1, lo + 1), rect(hi - 1, hi - 1, hi, hi)];
    let (design, view, _) = flat(shapes.map(|rect| (METAL1, rect)))?;
    let extracted = design.extract(view)?;
    assert!(extracted.net_at(METAL1, p(10, 10)).is_err());
    let squares = [(9, 9), (10, 10), (9, 10), (10, 9), (30, 0), (29, 0), (31, 0), (30, 9), (lo, lo), (lo + 1, lo), (hi - 1, hi - 1), (hi, hi)];
    let found: Vec<_> = squares.iter().map(|&(x, y)| extracted.net_on_square(METAL1, p(x, y))).collect::<Result<_>>()?;
    assert_eq!(found, [Some(0), Some(1), None, None, Some(2), None, None, None, Some(3), None, Some(4), None]);
    let text = refusal(extracted.net_on_square(CONTACT, p(0, 0)));
    assert!(text.starts_with("connectivity::Connectivity::net_on_square") && text.contains("no conducting layer 3"), "{text}");
    Ok(())
}

#[test]
fn a_plane_is_cut_over_the_full_coordinate_range() -> Result<()> {
    let (lo, hi) = (Coord::MIN, Coord::MAX);
    let (design, view, _) = flat([(DIFFUSION, rect(lo, lo, hi, hi)), (POLY, rect(-1, lo, 1, hi))])?;
    let extracted = separated(&design, view)?;
    assert_eq!(extracted.net_rectangles(0)?[&DIFFUSION], [rect(lo, lo, -1, hi)]);
    assert_eq!(extracted.net_rectangles(1)?[&DIFFUSION], [rect(1, lo, hi, hi)]);
    Ok(())
}

#[test]
fn separations_that_say_nothing_clear_are_refused() -> Result<()> {
    let (mut design, view, ..) = transistor([])?;
    let with = |design: &Design, conductor, by| {
        refusal(extract_separated(&design.database, view, &design.technology, &[GATES, Separation { conductor, by }]))
    };
    for (conductor, by, expected) in [
        (POLY, POLY, "layer 1 cannot separate layer 1: they are the same layer"),
        (TEXT, POLY, "layer 1 cannot separate layer 7: the separated layer does not conduct"),
        (LayerId(99), POLY, "layer 1 cannot separate layer 99: the separated layer does not conduct"),
        (POLY, TEXT, "layer 7 cannot separate layer 1: the separating layer neither conducts nor holds the cuts"),
        (POLY, LayerId(99), "layer 99 cannot separate layer 1: the separating layer neither"),
    ] {
        let text = with(&design, conductor, by);
        assert!(text.starts_with("connectivity::extract_separated") && text.contains(expected), "{text}");
    }
    design.technology.layers[2].conducting = true;
    assert!(with(&design, CONTACT, POLY).contains("layer 1 cannot separate layer 3: the separated layer also holds the cuts"));
    // A cut may separate, and naming one twice changes nothing.
    let again = extract_separated(&design.database, view, &design.technology, &[Separation { conductor: POLY, by: CONTACT }, GATES, GATES])?;
    assert_eq!(again.separations(), [Separation { conductor: POLY, by: CONTACT }, GATES]);
    Ok(())
}

/// Four active plates on one place in a placed cell, crossed by four gates.
fn crossed() -> Result<(Design, ViewId)> {
    let mut design = Design::new()?;
    let (leaf, leaf_view) = design.cell("leaf")?;
    for _ in 0..4 {
        design.add(leaf_view, DIFFUSION, rect(0, 0, 90, 10))?;
    }
    let (_, view) = design.cell("top")?;
    design.database.place_instance(view, leaf, "leaf", at(0, 0))?;
    for index in 0..4 {
        // The gates overhang by different lengths, which must not count as heights to visit.
        design.add(view, POLY, rect(20 * index + 5, -index - 1, 20 * index + 10, 11 + index))?;
    }
    Ok((design, view))
}

/// The separating shapes are merged first, and that has a limit of its own. The two arrays make a grid with a few more
/// pieces than a merged region may have.
#[test]
fn a_limit_of_the_merged_separating_shapes_names_the_layer() -> Result<()> {
    const LINES: u32 = 2897;
    let length = 100 * i64::from(LINES);
    let (mut design, view, _) = flat([(DIFFUSION, rect(0, 0, 300, 240))])?;
    for (name, line, columns, rows) in [("across", rect(0, 0, length, 50), 1, LINES), ("up", rect(0, 0, 50, length), LINES, 1)] {
        let (cell, lines) = design.cell(name)?;
        design.add(lines, POLY, line)?;
        let array = ArraySpec { columns, rows, column_pitch: p(100, 0), row_pitch: p(0, 100) };
        design.database.place_array_instance(view, cell, name, Transform::default(), array)?;
    }
    assert_eq!(
        refusal(separated(&design, view)),
        format!(
            "connectivity::extract_separated does not support this: the shapes that separate layer {}: the result has more than the limit of 8388608 \
             rectangles",
            DIFFUSION.0
        )
    );
    Ok(())
}

#[test]
fn every_limit_is_checked_at_its_exact_count_and_named() -> Result<()> {
    let (design, view) = crossed()?;
    let run = |limits| trace("connectivity::extract_separated", &design.database, view, &design.technology, &[GATES], limits);
    // 4 plates under 4 gates are 16 overlaps in 1 slab of 5 rectangles each, and leave 20 parts.
    let exact = Limits { pairs: 16, visits: 20, placed: 24, steps: 20 };
    assert_eq!(run(exact)?.nets().len(), 9);
    for (limits, expected) in [
        (Limits { pairs: 15, ..exact }, "at least 16 overlaps with the merged shapes that separate them, more than the limit of 15"),
        (Limits { visits: 19, ..exact }, "takes 20 visits to rectangles, more than the limit of 19"),
        (Limits { placed: 23, ..exact }, "gives at least 24 rectangles and labels, more than the limit of 23"),
        (Limits { steps: 19, ..exact }, "have at least 20 steps, more than the limit of 19"),
    ] {
        let text = refusal(run(limits));
        assert!(text.starts_with("connectivity::extract_separated") && text.contains(expected), "{text}");
    }
    assert_eq!((LIMITS.pairs, LIMITS.visits, LIMITS.placed, LIMITS.steps), (1 << 22, 1 << 31, 1 << 21, 1 << 24));
    Ok(())
}
