//! Shapes with edges at any angle.

use std::cell::RefCell;

use proptest::prelude::*;

use super::model::{area, label, placement};
use super::*;
use crate::separate::{LIMITS, Limits};

#[path = "../../../geometry/src/slabs/tests/model.rs"]
mod fractions;
mod model;

use model::check;

const GATES: Separation = Separation { conductor: DIFFUSION, by: POLY };

fn outline(points: &[(Coord, Coord)]) -> Polygon {
    Polygon { points: points.iter().map(|&(x, y)| p(x, y)).collect() }
}

fn sloped(points: &[(Coord, Coord)]) -> Geometry {
    Geometry::Polygon(outline(points))
}

fn block(left: Coord, bottom: Coord, right: Coord, top: Coord) -> Geometry {
    Geometry::Rect(rect(left, bottom, right, top))
}

/// One layout with these shapes, and their IDs.
fn drawn<const N: usize>(shapes: [(LayerId, Geometry); N]) -> Result<(Design, ViewId, [ShapeId; N])> {
    let (mut design, view, []) = flat([])?;
    let mut ids = [ShapeId(0); N];
    for (id, (layer, geometry)) in ids.iter_mut().zip(shapes) {
        *id = design.database.insert_shape(view, layer, geometry)?;
    }
    Ok((design, view, ids))
}

/// A design, its top view, the shapes in it and how they are placed.
type Way<const N: usize> = (Design, ViewId, [PlacedShape; N], Transform);

/// The same shapes in a cell that is placed in each of the eight orientations, and where each placement puts it.
fn placed_eight_ways<const N: usize>(shapes: [(LayerId, Geometry); N]) -> Result<Vec<Way<N>>> {
    let mut placed = Vec::new();
    for way in 0..8 {
        let (mut design, leaf, ids) = drawn(shapes.clone())?;
        let to_top = Transform { mirror_x: way >= 4, rotation: Rotation::from_quarter_turns(way % 4), offset: p(17, -23) };
        let (_, view) = design.cell("above")?;
        let cell = design.database.view(leaf)?.cell;
        let instance = design.database.place_instance(view, cell, "leaf", to_top)?;
        let mut layers = shapes.iter().map(|(layer, _)| *layer);
        let ids = ids.map(|shape| PlacedShape { path: vec![PathStep { instance, column: 0, row: 0 }], shape, layer: layers.next().unwrap() });
        placed.push((design, view, ids, to_top));
    }
    Ok(placed)
}

fn refusal<T: std::fmt::Debug>(result: Result<T>) -> String {
    match result {
        Err(refusal @ Refusal::Unsupported { .. }) => refusal.to_string(),
        other => panic!("expected an unsupported input, got {other:?}"),
    }
}

#[test]
fn sloped_wires_drawn_as_polygons_connect_along_edges_and_not_at_points() -> Result<()> {
    let triangle = || sloped(&[(0, 0), (10, 0), (0, 10)]);
    for (other, connected) in [
        (block(4, 5, 9, 9), true),
        (block(5, 5, 9, 9), false),
        (sloped(&[(12, -2), (12, 4), (6, 4)]), true),
        (sloped(&[(10, 0), (12, -2), (14, 2)]), false),
        // A wire at 45 degrees with one end on the slope, and one that passes it 1 nm away.
        (sloped(&[(3, 7), (7, 3), (20, 16), (16, 20)]), true),
        (sloped(&[(4, 7), (8, 3), (20, 15), (16, 19)]), false),
    ] {
        for (design, view, [a, b], to_top) in placed_eight_ways([(METAL1, triangle()), (METAL1, other.clone())])? {
            let extracted = design.extract(view)?;
            assert_eq!(extracted.nets().len(), if connected { 1 } else { 2 }, "{other:?} {to_top:?}");
            assert_eq!((extracted.net_of(&a)?, extracted.net_of(&b)?), (Some(0), Some(usize::from(!connected))));
        }
    }
    Ok(())
}

/// Slopes far below 1 nm on the whole length of the shapes decide, and are not rounded away.
#[test]
fn a_nanometre_on_a_millimetre_tells_a_contact_from_a_gap() -> Result<()> {
    for (shift, nets) in [(0, 1), (1, 2), (-1, 1)] {
        let flat = sloped(&[(0, 0), (1_000_000, 1), (0, 1)]);
        let below = sloped(&[(shift, 0), (1_000_000 + shift, 0), (1_000_000 + shift, 1)]);
        let (design, view, _) = drawn([(METAL1, flat), (METAL1, below)])?;
        assert_eq!(design.extract(view)?.nets().len(), nets, "{shift}");
    }
    let (lo, hi) = (Coord::MIN, Coord::MAX);
    let half = sloped(&[(lo, lo), (hi, lo), (lo, hi)]);
    let (design, view, _) = drawn([(METAL1, half.clone()), (METAL1, block(-1, -1, 0, 0))])?;
    assert_eq!(design.extract(view)?.nets().len(), 1);
    let (design, view, [whole, _]) = drawn([(METAL1, half), (METAL1, block(0, -1, 1, 0))])?;
    let extracted = design.extract(view)?;
    assert_eq!(extracted.nets().len(), 2);
    assert_eq!((extracted.nets_at(METAL1, p(0, -1))?, extracted.nets_at(METAL1, p(0, 0))?), (vec![0, 1], vec![1]));
    assert_eq!((extracted.net_at(METAL1, p(-5, 2))?, extracted.net_at(METAL1, p(-5, 5))?), (Some(0), None));
    assert_eq!((extracted.net_on_square(METAL1, p(lo, hi))?, extracted.net_on_square(METAL1, p(hi, lo))?), (None, None));
    assert_eq!((extracted.net_on_square(METAL1, p(lo, hi - 1))?, extracted.net_on_square(METAL1, p(-3, 1))?), (Some(0), Some(0)));
    assert_eq!((extracted.bounds_of(&own(whole, METAL1))?, extracted.net_bounds(0)?), (Some(rect(lo, lo, hi, hi)), rect(lo, lo, hi, hi)));
    Ok(())
}

#[test]
fn a_cut_lands_where_it_shares_area_with_a_slope() -> Result<()> {
    let triangle = || sloped(&[(0, 0), (10, 0), (0, 10)]);
    // An octagon from (4, 4) to (7, 7). Its lower left edge goes from (4, 5) to (5, 4), beyond the slope by 1 nm.
    let octagon = |x, y| sloped(&[(x + 1, y), (x + 2, y), (x + 3, y + 1), (x + 3, y + 2), (x + 2, y + 3), (x + 1, y + 3), (x, y + 2), (x, y + 1)]);
    for (cut, lands) in [(block(4, 4, 6, 6), true), (block(5, 5, 7, 7), false), (octagon(4, 4), true), (octagon(5, 4), false), (octagon(1, 1), true)]
    {
        for (design, view, [_, cut, _], to_top) in placed_eight_ways([(METAL1, triangle()), (VIA1, cut), (METAL2, block(0, 0, 9, 9))])? {
            let extracted = design.extract(view)?;
            assert_eq!(extracted.nets().len(), if lands { 1 } else { 2 }, "{cut:?} {to_top:?}");
            let expected = DanglingCut { cut, lands_on: vec![METAL2], joins: vec![] };
            assert_eq!(extracted.dangling_cuts(), if lands { vec![] } else { vec![expected] });
        }
    }
    Ok(())
}

/// Three narrow corners at one point in one quadrant: none of them covers it.
fn wedges() -> [(LayerId, Geometry); 3] {
    [&[(0, 0), (10, 1), (10, 2)], &[(0, 0), (10, 9), (9, 10)], &[(0, 0), (2, 10), (1, 10)]].map(|points| (METAL1, sloped(points)))
}

#[test]
fn any_number_of_nets_can_meet_at_a_point() -> Result<()> {
    let (mut design, view, _) = drawn(wedges())?;
    let label = design.label(view, METAL1, p(0, 0), "a")?;
    let extracted = design.extract(view)?;
    assert_eq!(extracted.nets_at(METAL1, p(0, 0))?, [0, 1, 2]);
    let text = refusal(extracted.net_at(METAL1, p(0, 0)));
    assert!(text.contains("nets 0 and 1 meet at"), "{text}");
    let UnattachedLabel { label: found, reason } = &extracted.unattached_labels()[0];
    assert_eq!((found.placed.shape, *reason), (label, UnattachedReason::BetweenNets([0, 1])));
    assert_eq!((extracted.nets_at(METAL1, p(5, 1))?, extracted.nets_at(METAL1, p(9, 9))?), (vec![0], vec![1]));
    Ok(())
}

#[test]
fn a_label_on_a_sloped_edge_or_corner_is_on_its_net() -> Result<()> {
    let (mut design, view, _) = drawn([(METAL1, sloped(&[(0, 0), (3, 10), (0, 10)]))])?;
    for (at, text) in [(p(1, 3), "beside"), (p(1, 4), "inside"), (p(3, 10), "corner"), (p(0, 7), "edge")] {
        design.label(view, METAL1, at, text)?;
    }
    let extracted = design.extract(view)?;
    assert_eq!(extracted.nets()[0].names, ["corner", "edge", "inside"]);
    let unattached: Vec<_> = extracted.unattached_labels().iter().map(|label| (&*label.label.text, label.reason)).collect();
    assert_eq!(unattached, [("beside", UnattachedReason::NoConductor)]);
    Ok(())
}

/// Two sloped nets can both have area in one unit square without a contact. No answer is better than the other there.
#[test]
fn a_square_with_two_nets_is_refused_by_name() -> Result<()> {
    let shapes = [(METAL1, sloped(&[(0, 0), (3, 0), (3, 1)])), (METAL1, sloped(&[(0, 0), (4, 2), (0, 2)])), (METAL1, block(20, 0, 21, 1))];
    let (design, view, _) = drawn(shapes)?;
    let extracted = design.extract(view)?;
    let text = refusal(extracted.net_on_square(METAL1, p(0, 0)));
    assert!(text.contains("nets 0 and 1 both have area in the unit square at Point { x: 0, y: 0 } on layer 4"), "{text}");
    let nets = [p(2, 0), p(0, 1), p(3, 0), p(20, 0), p(5, 5)].map(|at| extracted.net_on_square(METAL1, at));
    assert_eq!(nets.into_iter().collect::<Result<Vec<_>>>()?, [Some(0), Some(1), None, Some(2), None]);
    Ok(())
}

/// The gap of one pin on `METAL1_PIN`, over these shapes.
fn gap(pin: Geometry, metal: &[Geometry], limits: Limits) -> Result<Option<Point>> {
    let bounds = pin.bounding_box()?;
    let (mut design, view, [pin]) = drawn([(METAL1_PIN, pin)])?;
    for metal in metal {
        design.database.insert_shape(view, METAL1, metal.clone())?;
    }
    let extracted = trace("connectivity::extract", &design.database, view, &design.technology, &[], limits)?;
    Ok(extracted.uncovered_pins().first().map(|found| {
        assert_eq!(*found, UncoveredPin { pin: own(pin, METAL1_PIN), conductor: METAL1, bounds, gap: found.gap });
        found.gap
    }))
}

#[test]
fn a_pin_beside_a_slope_is_reported_with_the_first_square_that_has_a_gap() -> Result<()> {
    let square = || block(0, 0, 10, 10);
    let triangle = |x, y| sloped(&[(0, 0), (x, 0), (0, y)]);
    for (pin, metal, expected) in [
        (square(), vec![triangle(15, 15)], Some(p(9, 5))),
        (square(), vec![triangle(30, 10)], Some(p(9, 6))),
        (square(), vec![triangle(20, 20)], None),
        (square(), vec![triangle(19, 19)], Some(p(9, 9))),
        // Two triangles that leave a splinter between them, and close it.
        (block(0, 0, 10, 5), vec![triangle(10, 5), sloped(&[(0, 0), (10, 0), (10, 10)])], Some(p(2, 3))),
        (block(0, 0, 10, 5), vec![triangle(10, 5), sloped(&[(0, 5), (10, 0), (10, 5)])], None),
        // A sloped pin over rectangles, over a slope and over itself.
        (triangle(10, 10), vec![square()], None),
        (triangle(10, 10), vec![block(0, 0, 10, 4), block(0, 4, 5, 10)], Some(p(5, 4))),
        (triangle(10, 10), vec![block(0, 0, 10, 4), block(0, 4, 6, 10)], None),
        (triangle(10, 10), vec![triangle(9, 10)], Some(p(8, 0))),
        (triangle(10, 10), vec![triangle(10, 10)], None),
        (triangle(10, 10), vec![], Some(p(0, 0))),
        // The gap is in a rectangle of the pin, and the slope is elsewhere on the metal.
        (block(-20, 0, 10, 10), vec![triangle(30, 30)], Some(p(-20, 0))),
        (sloped(&[(0, 0), (20, 0), (30, 10), (0, 10)]), vec![block(0, 0, 25, 10)], Some(p(25, 5))),
    ] {
        assert_eq!(gap(pin.clone(), &metal, LIMITS)?, expected, "{pin:?} {metal:?}");
    }
    Ok(())
}

/// Numbers with 128 bits are enough up to 2^30 nm from the pin at any angle, and everywhere for 45 degrees.
#[test]
fn a_pin_far_from_a_corner_of_its_metal_is_exact_or_refused_by_name() -> Result<()> {
    const FAR: Coord = 1 << 30;
    let square = || block(0, 0, 10, 10);
    let near = [
        sloped(&[(-FAR, -FAR), (FAR, 1 - FAR), (-FAR + 1, FAR)]),
        sloped(&[(FAR, FAR), (-FAR, FAR - 1), (FAR - 1, -FAR)]),
        sloped(&[(-FAR, 1 - FAR), (FAR, FAR - 2), (-FAR, FAR)]),
        sloped(&[(FAR - 1, -FAR), (FAR, FAR), (-FAR, 2 - FAR)]),
    ];
    // The first two leave a splinter along the other diagonal, and the last two cover more than half each.
    assert_eq!(gap(square(), &near[..1], LIMITS)?, Some(p(0, 0)));
    assert_eq!(gap(square(), &near, LIMITS)?, None);
    // What the first two leave of the pin has a corner where their edges meet, and the third edge passes close to it.
    const FARTHER: Coord = 1 << 60;
    let below = |shift: Coord| sloped(&[(FARTHER, -FARTHER), (FARTHER + 1, FARTHER), (-FARTHER, shift - FARTHER)]);
    let far = [below(3), sloped(&[(-FARTHER, -FARTHER), (FARTHER + 3, -FARTHER), (-FARTHER, FARTHER + 4)]), below(9)];
    let text = refusal(gap(square(), &far, LIMITS));
    assert!(text.contains(" on layer 8: the pin is too far from a sloped edge over or under it"), "{text}");

    let (lo, hi) = (Coord::MIN, Coord::MAX);
    let plane = || block(lo, lo, hi, hi);
    let halves = |shift: Coord| [sloped(&[(lo, lo), (hi - shift, lo), (lo, hi - shift)]), sloped(&[(hi, hi), (lo, hi), (hi, lo)])];
    assert_eq!(gap(plane(), &halves(0), LIMITS)?, None);
    assert_eq!(gap(plane(), &halves(1), LIMITS)?, Some(p(hi - 2, lo)));
    assert_eq!(gap(plane(), &halves(0)[..1], LIMITS)?, Some(p(hi - 1, lo)));
    Ok(())
}

/// What a separation of diffusion by poly leaves, in all eight placements.
fn parts(active: &Geometry, gates: [&Geometry; 2]) -> Result<Vec<Rect>> {
    let mut found = Vec::new();
    for (design, view, [active, ..], to_top) in placed_eight_ways([(DIFFUSION, active.clone()), (POLY, gates[0].clone()), (POLY, gates[1].clone())])?
    {
        let extracted = extract_separated(&design.database, view, &design.technology, &[GATES])?;
        let back = to_top.inverse()?;
        let turned = |rect: &Rect| Ok(Rect::from_corners(back.apply(rect.min)?, back.apply(rect.max)?));
        let mut parts = extracted.rectangles_of(&active)?.iter().map(turned).collect::<Result<Vec<_>>>()?;
        parts.sort_unstable_by_key(|rect| (rect.min.x, rect.min.y));
        found.push(parts);
    }
    assert!(found.iter().all(|parts| *parts == found[0]), "{found:?}");
    Ok(found.remove(0))
}

fn active() -> Geometry {
    block(0, 0, 300, 240)
}

/// Upright over active, with a bend to the right that starts at this height.
fn bent_gate(from: Coord) -> Geometry {
    sloped(&[(100, -20), (200, -20), (200, from), (260, from + 60), (160, from + 60), (100, from)])
}

#[test]
fn a_gate_may_bend_beside_active() -> Result<()> {
    let away = block(0, 1000, 1, 1001);
    let both = vec![rect(0, 0, 100, 240), rect(200, 0, 300, 240)];
    assert_eq!(parts(&active(), [&bent_gate(240), &away])?, both);
    assert_eq!(parts(&active(), [&bent_gate(300), &away])?, both);
    let lying = sloped(&[(-20, 100), (320, 100), (400, 180), (400, 280), (320, 200), (-20, 200)]);
    assert_eq!(parts(&active(), [&lying, &away])?, [rect(0, 0, 300, 100), rect(0, 200, 300, 240)]);
    // Two slopes with active between them: the slab covers active from side to side.
    let wide = sloped(&[(-300, -300), (900, -300), (400, 500), (-100, 500)]);
    assert_eq!(parts(&active(), [&wide, &away])?, []);
    // A corner with both slopes in the notch of an L.
    let notched = sloped(&[(0, 0), (300, 0), (300, 100), (100, 100), (100, 300), (0, 300)]);
    let into = sloped(&[(100, 100), (300, 200), (200, 300)]);
    assert_eq!(parts(&notched, [&into, &away])?.iter().map(|rect| rect.area()).sum::<Result<i128>>()?, 300 * 100 + 100 * 200);
    let across = sloped(&[(110, 90), (300, 200), (200, 300)]);
    assert!(refusal(parts(&notched, [&across, &away])).contains("separates layer 2 with a sloped edge"));
    Ok(())
}

#[test]
fn a_bend_over_active_is_refused_with_its_edge() -> Result<()> {
    let shapes = [(METAL1, sloped(&[(0, 0), (9, 0), (0, 9)])), (DIFFUSION, active()), (POLY, bent_gate(239))];
    let (design, view, [_, active, gate]) = drawn(shapes)?;
    let extracted = extract_separated(&design.database, view, &design.technology, &[GATES]);
    let text = refusal(extracted);
    let expected = format!(
        "connectivity::extract_separated does not support this: shape {} on layer 1 in cell \"top\" separates layer 2 with a sloped edge: the edge from \
         (100, 239) to (160, 299) runs through the area from (0, 0) to (300, 240) of shape {} in cell \"top\". Only an edge beside the separated \
         conductor may be sloped",
        gate.0, active.0
    );
    assert_eq!(text, expected);
    // Without the separation there is nothing to cut.
    assert_eq!(design.extract(view)?.nets().len(), 3);
    // A second gate that covers the bend does not help: each shape is judged as it is drawn.
    let hidden = refusal(parts(&super::slopes::active(), [&bent_gate(239), &block(50, 200, 290, 280)]));
    assert!(hidden.contains("with a sloped edge"), "{hidden}");
    Ok(())
}

#[test]
fn a_sloped_conductor_stays_whole_or_is_refused() -> Result<()> {
    let chamfered = || sloped(&[(0, 0), (300, 0), (300, 200), (260, 240), (0, 240)]);
    let run = |gate: Geometry| {
        let (design, view, [active, _]) = drawn([(DIFFUSION, chamfered()), (POLY, gate)])?;
        Ok::<_, Refusal>((extract_separated(&design.database, view, &design.technology, &[GATES]), active))
    };
    // Beside it, and in the corner that was cut off.
    for gate in [block(300, 0, 400, 240), block(280, 220, 400, 400), sloped(&[(300, 200), (400, 300), (260, 240)])] {
        let (extracted, active) = run(gate)?;
        let extracted = extracted?;
        assert_eq!((extracted.nets().len(), extracted.outlines_of(&own(active, DIFFUSION))?.len()), (2, 1));
        assert_eq!(extracted.net_at(DIFFUSION, p(280, 220))?, Some(0));
    }
    for (gate, place) in [
        (block(100, -20, 200, 260), "between (100, 0) and (200, 200)"),
        (block(279, 219, 400, 400), "between (279, 219) and (300, 240)"),
        (sloped(&[(300, 200), (400, 300), (259, 240)]), "between (259, 200) and (300, 240)"),
    ] {
        let (extracted, active) = run(gate)?;
        let text = refusal(extracted);
        let expected = format!("shape {} on layer 2 in cell \"top\" has a sloped edge from (300, 200) to (260, 240)", active.0);
        assert!(text.contains(&expected) && text.contains(place), "{text}");
    }
    Ok(())
}

/// A separation gives the nodes new numbers, and the slopes go with them.
#[test]
fn sloped_shapes_after_a_cut_one_keep_their_geometry() -> Result<()> {
    let (first, second) = (outline(&[(0, 500), (20, 500), (0, 520)]), outline(&[(100, 500), (120, 500), (100, 530)]));
    let polygon = |outline: &Polygon| (METAL1, Geometry::Polygon(outline.clone()));
    let shapes = [polygon(&first), (DIFFUSION, active()), (POLY, block(100, -20, 200, 260)), polygon(&second)];
    let (design, view, [a, .., b]) = drawn(shapes)?;
    let extracted = extract_separated(&design.database, view, &design.technology, &[GATES])?;
    assert_eq!(extracted.nets().len(), 5);
    for (id, outline, net, at) in [(a, first, 0, p(10, 510)), (b, second, 4, p(110, 515))] {
        assert_eq!(extracted.outlines_of(&own(id, METAL1))?, [outline]);
        assert_eq!((extracted.net_at(METAL1, at)?, extracted.net_at(METAL1, p(at.x + 1, at.y))?), (Some(net), None));
        assert_eq!(extracted.net_on_square(METAL1, p(at.x - 10, at.y))?, Some(net));
    }
    Ok(())
}

#[test]
fn a_sloped_wire_is_refused_with_what_to_do() -> Result<()> {
    let wire = |points| Geometry::Path(Path { points, width: 2, end: PathEnd::Flush });
    let (design, view, [_, shape]) = drawn([(METAL1, wire(vec![p(0, 0), p(9, 0)])), (METAL1, wire(vec![p(0, 0), p(9, 0), p(19, 10)]))])?;
    let text = refusal(design.extract(view));
    assert!(text.contains(&format!("shape {} in cell \"top\"", shape.0)) && text.contains("draw it as a polygon"), "{text}");
    // A wire that is refused for something else is not told to change its slope.
    let odd = Geometry::Path(Path { points: vec![p(0, 0), p(9, 0)], width: 3, end: PathEnd::Flush });
    let (design, view, _) = drawn([(METAL1, odd)])?;
    let text = refusal(design.extract(view));
    assert!(text.contains("odd width") && !text.contains("polygon"), "{text}");
    Ok(())
}

/// Every limit at its exact count, and one below it.
#[test]
fn slopes_count_towards_every_limit() -> Result<()> {
    // A chamfered plate is a rectangle and a slab, and a cut lands on two layers.
    let plate = |x: Coord| sloped(&[(x, 0), (x + 10, 0), (x + 10, 6), (x + 6, 10), (x, 10)]);
    let (mut design, leaf, _) = drawn([(METAL1, plate(0)), (VIA1, plate(0)), (METAL2, plate(0)), (METAL1_PIN, plate(0))])?;
    let cell = design.database.view(leaf)?.cell;
    let (_, view) = design.cell("many")?;
    let run = |columns: u32| -> Result<usize> {
        let mut database = design.database.clone();
        let array = ArraySpec { columns, rows: 1, column_pitch: p(20, 0), row_pitch: p(0, 0) };
        database.place_array_instance(view, cell, "all", Transform::default(), array)?;
        Ok(extract(&database, view, &design.technology)?.nets().len())
    };
    // 3 for each conductor and the pin, and 6 for the cut. The refusal comes before anything is placed.
    let text = refusal(run((1 << 21) / 15 + 1));
    assert!(text.contains(&format!("places {} rectangles and labels", 15 * ((1 << 21) / 15 + 1))), "{text}");
    assert_eq!(run(5)?, 5);

    // Two plates with a slope each on both sides of a gate. One slab of the gate is over each.
    let gate = || sloped(&[(100, 0), (200, 0), (300, 100), (100, 100)]);
    let shapes = [(DIFFUSION, block(0, 10, 150, 20)), (DIFFUSION, block(0, 30, 150, 40)), (POLY, gate())];
    let (design, view, _) = drawn(shapes)?;
    let traced = |limits| trace("connectivity::extract_separated", &design.database, view, &design.technology, &[GATES], limits);
    assert_eq!(traced(Limits { pairs: 2, ..LIMITS })?.nets().len(), 3);
    assert!(
        refusal(traced(Limits { pairs: 1, ..LIMITS }))
            .contains("at least 2 overlaps with the merged shapes that separate them, more than the limit of 1")
    );

    // One lookup finds the gap that rectangles leave. One piece lies over it, and both are compared.
    let metal = [sloped(&[(0, 0), (30, 0), (0, 30)])];
    let pin = || block(0, 0, 10, 10);
    let lookups = |most| gap(pin(), &metal, Limits { lookups: most, ..LIMITS });
    let needed = (0..20).find(|&most| lookups(most).is_ok()).unwrap();
    assert_eq!(lookups(needed)?, None);
    let text = refusal(lookups(needed - 1));
    assert!(text.contains(&format!("more than the limit of {} lookups, reached at shape ", needed - 1)), "{text}");
    assert_eq!(needed, 3);
    Ok(())
}

/// Narrow corners at one point do not touch, and each lookup there compares all of them.
#[test]
fn comparisons_that_find_nothing_are_limited() -> Result<()> {
    const WEDGES: Coord = 200;
    let (mut design, view, []) = drawn([])?;
    for step in 0..WEDGES {
        let points = [(0, 0), (1000, 2 * step), (1000, 2 * step + 1)];
        design.database.insert_shape(view, METAL1, sloped(&points))?;
    }
    for _ in 0..WEDGES {
        design.label(view, METAL1, p(0, 0), "a")?;
    }
    let extracted = |fruitless| trace("connectivity::extract", &design.database, view, &design.technology, &[], Limits { fruitless, ..LIMITS });
    // Each wedge meets the box of some others. All labels are at one place, so they take one search.
    let wedges = WEDGES as u64;
    let found = extracted(wedges * wedges)?;
    assert_eq!((found.nets().len(), found.unattached_labels().len()), (WEDGES as usize, WEDGES as usize));
    assert_eq!(found.nets_at(METAL1, p(0, 0))?.len(), WEDGES as usize);
    let text = refusal(extracted(wedges));
    let expected = "finding what touches the sloped shapes takes more than the limit of 200 comparisons that find nothing, reached on layer 4";
    assert!(text.contains(expected), "{text}");
    Ok(())
}

/// A slope drawn as steps of 1 nm covers the same squares, so it lies on the same nets.
#[test]
fn a_slope_and_its_steps_connect_the_same_shapes() -> Result<()> {
    // A wire at 45 degrees, 10 nm wide across, over or beside upright bars.
    let slope = sloped(&[(0, 0), (10, 0), (110, 100), (100, 100)]);
    let steps: Vec<_> = (0..100).map(|y| (METAL1, rect(y, y, y + 11, y + 1))).collect();
    let bars = [(rect(-20, 0, 0, 100), true), (rect(30, 50, 40, 100), false), (rect(30, 39, 40, 100), true), (rect(111, 0, 120, 200), false)];
    for (bar, connected) in bars {
        let (design, view, _) = drawn([(METAL1, slope.clone()), (METAL1, Geometry::Rect(bar))])?;
        let (mut stepped, below, [_]) = flat([(METAL1, bar)])?;
        for &(layer, step) in &steps {
            stepped.add(below, layer, step)?;
        }
        let nets = if bar.max.x == 0 { 2 } else { 2 - usize::from(connected) };
        assert_eq!(design.extract(view)?.nets().len(), nets, "{bar:?}");
        // The lowest step has an edge on the first bar, and the slope has only its corner there.
        assert_eq!(stepped.extract(below)?.nets().len(), 2 - usize::from(connected), "{bar:?}");
    }
    Ok(())
}

/// A polygon that has a sloped edge most of the time.
fn sloped_area() -> impl Strategy<Value = (LayerId, Geometry)> {
    let layer = prop::sample::select(vec![POLY, DIFFUSION, CONTACT, METAL1, METAL1, METAL1, METAL1, VIA1, METAL2, METAL2, METAL1_PIN, METAL1_TEXT]);
    let corner = || (0i64..8, 0i64..8);
    let outline = prop_oneof![
        3 => prop::collection::vec(corner(), 3..=3),
        2 => prop::collection::vec(corner(), 4..=5),
        // A wire at 45 degrees or 27 degrees.
        2 => (corner(), 1i64..5, 1i64..3, any::<bool>()).prop_map(|((x, y), length, width, steep)| {
            let run = if steep { length } else { 2 * length };
            vec![(x, y), (x + run, y + length), (x + run, y + length + width), (x, y + width)]
        }),
        // A plate with one corner or all of them cut off.
        2 => (corner(), 2i64..5, any::<bool>()).prop_map(|((x, y), size, all)| {
            let mut points = vec![(x, y + size), (x, y), (x + size, y), (x + size, y + 1), (x + 1, y + size)];
            if all {
                let (right, top) = (x + size + 1, y + size + 1);
                points = vec![(x + 1, y), (right - 1, y), (right, y + 1), (right, top - 1), (right - 1, top), (x + 1, top), (x, top - 1), (x, y + 1)];
            }
            points
        }),
    ];
    let outline = outline
        .prop_map(|points| outline_of(&points))
        .prop_filter("a simple one", |polygon| polygon.is_simple() == Ok(true) && polygon.signed_area2() != Ok(0));
    (layer, outline).prop_map(|(layer, polygon)| (layer, Geometry::Polygon(polygon)))
}

fn outline_of(points: &[(Coord, Coord)]) -> Polygon {
    outline(points)
}

/// A label with one of two names.
fn named() -> impl Strategy<Value = (LayerId, Geometry)> {
    let letters = |(_, geometry): &(LayerId, Geometry)| matches!(geometry, Geometry::Label { text, .. } if text == "a" || text == "b");
    label().prop_filter("a letter", letters)
}

thread_local! {
    /// How many results with a sloped edge were compared, and how many separations were refused.
    static COMPARED: RefCell<[usize; 2]> = const { RefCell::new([0; 2]) };
}

fn drawn_shape() -> impl Strategy<Value = (LayerId, Geometry)> {
    prop_oneof![4 => sloped_area(), 2 => area(), 2 => named()]
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(1_500))]

    fn random_hierarchies(
        leaf in prop::collection::vec(drawn_shape(), 0..5),
        middle in prop::collection::vec(drawn_shape(), 0..4),
        top in prop::collection::vec(drawn_shape(), 0..14),
        inner in placement(),
        outer in prop::collection::vec((any::<bool>(), placement()), 0..3),
        chosen in prop::sample::subsequence(vec![(DIFFUSION, POLY), (POLY, DIFFUSION), (METAL1, METAL2), (METAL1, VIA1), (METAL2, POLY)], 0..2),
    ) {
        let mut design = Design::new()?;
        let mut cells = Vec::new();
        for (name, shapes) in [("leaf", leaf), ("middle", middle), ("top", top)] {
            let (cell, view) = design.cell(name)?;
            for (layer, geometry) in shapes {
                design.database.insert_shape(view, layer, geometry)?;
            }
            cells.push((cell, view));
        }
        design.database.place_array_instance(cells[1].1, cells[0].0, "inner", inner.0, inner.1)?;
        for (index, (deep, (transform, array))) in outer.into_iter().enumerate() {
            design.database.place_array_instance(cells[2].1, cells[usize::from(deep)].0, &format!("outer{index}"), transform, array)?;
        }
        let separations: Vec<_> = chosen.into_iter().map(|(conductor, by)| Separation { conductor, by }).collect();
        let compared = check(&design, cells[2].1, &separations)?;
        COMPARED.with_borrow_mut(|counts| counts[usize::from(!compared)] += 1);
    }
}

#[test]
fn extraction_matches_whole_outlines_clipped_with_fractions() {
    random_hierarchies();
    let [compared, others] = COMPARED.take();
    assert!(compared > 900 && others > 50, "{compared} results with slopes and {others} others");
}
