//! Shapes on a pin or label layer that belongs to a conductor.

use super::*;
use crate::separate::{LIMITS, Limits};

fn uncovered(pin: PlacedShape, bounds: Rect, gap: Point) -> UncoveredPin {
    UncoveredPin { pin, conductor: METAL1, bounds, gap }
}

/// The gap that is reported for one pin over this metal, on either layer. The nets are those of the metal alone.
fn gap(metal: &[Rect], pin: Geometry) -> Result<Option<Point>> {
    let mut gaps = Vec::new();
    for layer in [METAL1_PIN, METAL1_TEXT] {
        let (mut design, view, []) = flat([])?;
        // The pin comes first, so its ID is the lowest.
        let shape = design.database.insert_shape(view, layer, pin.clone())?;
        for &rect in metal {
            design.add(view, METAL1, rect)?;
        }
        let extracted = design.extract(view)?;
        let gap = extracted.uncovered_pins().first().map(|pin| pin.gap);
        let expected: Vec<_> = gap.map(|gap| Ok(uncovered(own(shape, layer), pin.bounding_box()?, gap))).into_iter().collect::<Result<_>>()?;
        assert_eq!(extracted.uncovered_pins(), expected);
        assert_eq!(extracted.status() == Status::Found, gap.is_some());

        design.database.remove_shape(view, shape)?;
        let alone = design.extract(view)?;
        assert_eq!((extracted.nets(), extracted.dangling_cuts()), (alone.nets(), alone.dangling_cuts()));
        assert_eq!(alone.uncovered_pins(), []);
        gaps.push(gap);
    }
    assert_eq!(gaps[0], gaps[1]);
    Ok(gaps[0])
}

fn outline<const N: usize>(points: [(Coord, Coord); N]) -> Geometry {
    Geometry::Polygon(Polygon { points: points.map(|(x, y)| p(x, y)).to_vec() })
}

#[test]
fn a_pin_on_metal_changes_nothing() -> Result<()> {
    let square = rect(0, 0, 10, 10);
    for (metal, pin) in [
        (&[square][..], rect(2, 2, 8, 8)),
        (&[square], square),
        // Across a seam, over an overlap and over four quarters.
        (&[rect(0, 0, 5, 10), rect(5, 0, 10, 10)], square),
        (&[rect(0, 0, 10, 5), rect(0, 5, 10, 10)], square),
        (&[rect(0, 0, 10, 6), rect(0, 4, 10, 10)], square),
        (&[rect(5, 5, 10, 10), rect(0, 5, 5, 10), rect(5, 0, 10, 5), rect(0, 0, 5, 5)], square),
        // Bars of different heights, so that no row is as high as every bar.
        (&[rect(0, 0, 3, 4), rect(0, 4, 3, 10), rect(3, 0, 6, 7), rect(3, 6, 6, 10), rect(6, -5, 20, 1), rect(6, 1, 11, 11)], square),
    ] {
        assert_eq!(gap(metal, Geometry::Rect(pin))?, None, "{metal:?} {pin:?}");
    }
    // A pin with a corner of its own, and a wire.
    let bent = outline([(0, 0), (10, 0), (10, 2), (2, 2), (2, 10), (0, 10)]);
    assert_eq!(gap(&[rect(0, 0, 10, 2), rect(0, 0, 2, 10)], bent)?, None);
    let wire = Geometry::Path(Path { points: vec![p(1, 1), p(1, 9), p(9, 9)], width: 2, end: PathEnd::Flush });
    assert_eq!(gap(&[square], wire)?, None);
    Ok(())
}

#[test]
fn a_pin_off_its_metal_is_reported_with_its_lowest_leftmost_gap() -> Result<()> {
    let square = rect(0, 0, 10, 10);
    for (metal, pin, expected) in [
        (&[square][..], rect(0, 0, 11, 10), p(10, 0)),
        (&[square], rect(0, 0, 10, 11), p(0, 10)),
        (&[square], rect(-1, 0, 10, 10), p(-1, 0)),
        (&[square], rect(0, -1, 10, 10), p(0, -1)),
        // Beside it, apart from it, and with no metal at all.
        (&[square], rect(10, 0, 20, 10), p(10, 0)),
        (&[square], rect(50, 50, 60, 60), p(50, 50)),
        (&[], square, p(0, 0)),
        // Between two that meet at a point, and between two pieces that the pin would join.
        (&[rect(0, 0, 5, 5), rect(5, 5, 10, 10)], rect(4, 4, 6, 6), p(5, 4)),
        (&[square, rect(20, 0, 30, 10)], rect(0, 0, 30, 10), p(10, 0)),
        (&[rect(10, 0, 20, 10)], rect(0, 0, 30, 10), p(0, 0)),
        // A gap 1 nm wide, a notch in the top and a hole.
        (&[rect(0, 0, 5, 10), rect(6, 0, 10, 10)], square, p(5, 0)),
        (&[rect(0, 0, 10, 7), rect(0, 7, 4, 10), rect(6, 7, 10, 10)], square, p(4, 7)),
        (&[rect(0, 0, 10, 3), rect(0, 3, 4, 10), rect(5, 3, 10, 10), rect(4, 4, 5, 10)], square, p(4, 3)),
        // The lower of two gaps, although the other is further to the left.
        (&[rect(0, 0, 9, 5), rect(1, 5, 10, 10)], square, p(9, 0)),
        // Only the tall bar covers the left side. The row has to end where the low bar does.
        (&[rect(0, 0, 5, 10), rect(5, 0, 10, 4), rect(5, 5, 10, 10)], square, p(5, 4)),
        (&[rect(0, 0, 5, 4), rect(0, 5, 5, 10), rect(5, 0, 10, 10)], square, p(0, 4)),
    ] {
        assert_eq!(gap(metal, Geometry::Rect(pin))?, Some(expected), "{metal:?} {pin:?}");
    }
    // The gap can be in any of the rectangles that the pin divides into. Its bounds are those of the whole pin.
    let bent = || outline([(0, 0), (10, 0), (10, 10), (8, 10), (8, 2), (2, 2), (2, 10), (0, 10)]);
    assert_eq!(gap(&[rect(0, 0, 10, 2), rect(0, 0, 2, 10)], bent())?, Some(p(8, 2)));
    assert_eq!(gap(&[rect(0, 0, 10, 2), rect(8, 0, 10, 10)], bent())?, Some(p(0, 2)));
    assert_eq!(gap(&[rect(0, 0, 10, 9)], bent())?, Some(p(0, 9)));
    // What lies in its notch does not cover it.
    assert_eq!(gap(&[rect(2, 2, 8, 10)], bent())?, Some(p(0, 0)));
    Ok(())
}

/// Metal comes from any cell, in the coordinates of the extracted view.
#[test]
fn metal_of_other_cells_covers_a_pin_and_each_occurrence_is_judged() -> Result<()> {
    let mut design = Design::new()?;
    let (leaf, leaf_view) = design.cell("leaf")?;
    let pin = design.add(leaf_view, METAL1_PIN, rect(0, 0, 10, 4))?;
    let (_, view) = design.cell("top")?;
    // Upright, from x = -4 to 0 and from x = 26 to 30.
    let array = ArraySpec { columns: 2, rows: 1, column_pitch: p(30, 0), row_pitch: p(0, 0) };
    let pins = design.database.place_array_instance(view, leaf, "pins", Transform { rotation: Rotation::R90, ..at(0, 0) }, array)?;
    let beside = design.add(view, METAL1_TEXT, rect(100, 0, 101, 1))?;
    let (plate, plate_view) = design.cell("plate")?;
    design.add(plate_view, METAL1, rect(0, 0, 40, 9))?;
    design.database.place_instance(view, plate, "plate", at(-4, 0))?;
    design.add(view, METAL1, rect(-4, 9, 1, 11))?;
    let extracted = design.extract(view)?;
    let placed = PlacedShape { path: vec![PathStep { instance: pins, column: 1, row: 0 }], shape: pin, layer: METAL1_PIN };
    // The shape of the view itself comes first, as everywhere.
    let own = uncovered(own(beside, METAL1_TEXT), rect(100, 0, 101, 1), p(100, 0));
    assert_eq!(extracted.uncovered_pins(), [own, uncovered(placed.clone(), rect(26, 0, 30, 10), p(26, 9))]);
    // It is not a conductor that could be asked for its net.
    assert!(matches!(extracted.net_of(&placed), Err(Refusal::Invalid { reason, .. }) if reason.contains("no conductor or cut")));
    Ok(())
}

/// Every pin rectangle is read as a mark, so it joins no metal and completes no via.
#[test]
fn a_pin_connects_nothing_and_a_cut_does_not_land_on_it() -> Result<()> {
    let shapes = [(METAL1_PIN, rect(0, 0, 30, 10)), (METAL1, rect(0, 0, 10, 10)), (METAL1, rect(20, 0, 30, 10))];
    let (mut design, view, [pin, a, b]) = flat(shapes)?;
    let cut = design.add(view, VIA1, rect(12, 0, 18, 10))?;
    let above = design.add(view, METAL2, rect(12, 0, 18, 10))?;
    let extracted = design.extract(view)?;
    assert_eq!(nets(&extracted), [[a], [b], [above]]);
    assert_eq!(extracted.dangling_cuts(), [DanglingCut { cut: own(cut, VIA1), lands_on: vec![METAL2], joins: vec![] }]);
    assert_eq!(extracted.uncovered_pins(), [uncovered(own(pin, METAL1_PIN), rect(0, 0, 30, 10), p(10, 0))]);
    assert_eq!(extracted.net_at(METAL1, p(15, 5))?, None);
    Ok(())
}

#[test]
fn a_pin_without_area_is_listed_as_such() -> Result<()> {
    let shapes = [(METAL1_PIN, rect(0, 0, 0, 9)), (METAL1, rect(1, 1, 1, 1)), (METAL1_TEXT, rect(50, 0, 60, 0))];
    let (design, view, [pin, metal, text]) = flat(shapes)?;
    let extracted = design.extract(view)?;
    assert_eq!(extracted.without_area(), [own(pin, METAL1_PIN), own(metal, METAL1), own(text, METAL1_TEXT)]);
    assert_eq!(extracted.uncovered_pins(), []);
    assert_eq!(extracted.net_of(&own(pin, METAL1_PIN)), Ok(None));
    Ok(())
}

/// Cutting active under the gate is a way to read the layout, and leaves what is drawn as it is.
#[test]
fn a_pin_on_active_is_covered_where_a_gate_crosses() -> Result<()> {
    let shapes = [(DIFFUSION, rect(0, 0, 300, 240)), (POLY, rect(100, -20, 200, 260)), (METAL1_PIN, rect(90, 100, 210, 140))];
    let (mut design, view, [.., pin]) = flat(shapes)?;
    design.technology.layers[7].conductor = Some(DIFFUSION);
    let outside = design.add(view, METAL1_PIN, rect(290, 0, 310, 20))?;
    let gates = [Separation { conductor: DIFFUSION, by: POLY }];
    let (whole, cut) = (design.extract(view)?, extract_separated(&design.database, view, &design.technology, &gates)?);
    let expected = UncoveredPin { pin: own(outside, METAL1_PIN), conductor: DIFFUSION, bounds: rect(290, 0, 310, 20), gap: p(300, 0) };
    assert_eq!((whole.uncovered_pins(), whole.nets().len()), (&[expected.clone()][..], 2), "shape {} is covered", pin.0);
    assert_eq!((cut.uncovered_pins(), cut.nets().len()), (&[expected][..], 3));
    Ok(())
}

#[test]
fn a_pin_as_large_as_the_plane_is_checked_to_its_last_nanometre() -> Result<()> {
    let (lo, hi) = (Coord::MIN, Coord::MAX);
    let plane = Geometry::Rect(rect(lo, lo, hi, hi));
    assert_eq!(gap(&[rect(lo, lo, hi, hi)], plane.clone())?, None);
    assert_eq!(gap(&[rect(lo, lo, 0, hi), rect(0, lo, hi, 0), rect(-1, -1, hi, hi)], plane.clone())?, None);
    assert_eq!(gap(&[rect(lo, lo, hi - 1, hi)], plane.clone())?, Some(p(hi - 1, lo)));
    assert_eq!(gap(&[rect(lo, lo, hi, hi - 1)], plane.clone())?, Some(p(lo, hi - 1)));
    assert_eq!(gap(&[rect(lo + 1, lo, hi, hi)], plane.clone())?, Some(p(lo, lo)));
    assert_eq!(gap(&[rect(lo, lo, hi, hi - 1), rect(lo, lo, hi - 1, hi)], plane)?, Some(p(hi - 1, hi - 1)));
    Ok(())
}

fn limited(design: &Design, view: ViewId, limits: Limits) -> Result<Connectivity> {
    trace("connectivity::extract", &design.database, view, &design.technology, &[], limits)
}

#[test]
fn lookups_of_all_pins_together_are_limited() -> Result<()> {
    // The result, and the ID of the last pin.
    let run = |metal: &[Rect], pins: &[Rect], most: u64| {
        let (mut design, view, []) = flat([])?;
        let mut last = ShapeId(0);
        for (layer, rects) in [(METAL1, metal), (METAL1_PIN, pins)] {
            for &rect in rects {
                last = design.add(view, layer, rect)?;
            }
        }
        Ok::<_, Refusal>((limited(&design, view, Limits { lookups: most, ..LIMITS }), last.0))
    };
    let quarters = [rect(0, 0, 5, 5), rect(5, 0, 10, 5), rect(0, 5, 5, 10), rect(5, 5, 10, 10)];
    let square = rect(0, 0, 10, 10);
    let expected = |most: u64, pin: u64| {
        format!(
            "connectivity::extract does not support this: checking that every pin lies on its conductor takes more than the limit of {most} lookups, \
             reached at shape {pin} on layer 8"
        )
    };
    for (metal, pins, needed) in [
        (&quarters[..], &[square][..], 4),
        (&[rect(0, 0, 10, 6), rect(0, 4, 10, 10)], &[square], 2),
        (&quarters, &[square, rect(1, 1, 2, 2)], 5),
        // A pin off the metal ends at its gap.
        (&quarters, &[rect(-1, 0, 10, 10), rect(4, 4, 11, 6)], 1 + 3),
        (&[], &[square], 1),
    ] {
        assert!(run(metal, pins, needed)?.0.is_ok(), "{pins:?}");
        let (refused, pin) = run(metal, pins, needed - 1)?;
        assert_eq!(refused.map(|found| found.nets().len()).unwrap_err().to_string(), expected(needed - 1, pin));
    }
    assert!(run(&quarters, &[], 0)?.0.is_ok(), "nothing is looked up without pins");
    Ok(())
}

/// Columns of plates whose seams are all at different heights, under one pin. A plate is looked up once, however many
/// seams there are beside it, so a pin over a large area takes time in proportion to the metal under it.
#[test]
fn a_wide_pin_takes_one_lookup_for_each_plate_under_it() -> Result<()> {
    const COLUMNS: Coord = 8;
    const PLATES: Coord = 4;
    let (mut design, view, []) = flat([])?;
    for (x, row) in (0..COLUMNS).flat_map(|x| (0..PLATES).map(move |row| (x, row))) {
        let seam = |row: Coord| if row == 0 || row == PLATES { row * COLUMNS } else { row * COLUMNS + x };
        design.add(view, METAL1, rect(x, seam(row), x + 1, seam(row + 1)))?;
    }
    let pin = design.add(view, METAL1_PIN, rect(0, 0, COLUMNS, PLATES * COLUMNS))?;
    let plates = (COLUMNS * PLATES) as u64;
    assert_eq!(limited(&design, view, Limits { lookups: plates, ..LIMITS })?.uncovered_pins(), []);
    assert!(limited(&design, view, Limits { lookups: plates - 1, ..LIMITS }).is_err());

    // One nanometre more at the top is the only gap, and is found after all of them.
    design.database.set_shape_geometry(view, pin, Geometry::Rect(rect(0, 0, COLUMNS, PLATES * COLUMNS + 1)))?;
    let taller = limited(&design, view, Limits { lookups: plates + 1, ..LIMITS })?;
    assert_eq!(taller.uncovered_pins().iter().map(|pin| pin.gap).collect::<Vec<_>>(), [p(0, PLATES * COLUMNS)]);
    Ok(())
}

/// A pin counts like a conductor, before anything is placed and again when conductors are cut.
#[test]
fn pins_and_their_paths_count_towards_the_limits() -> Result<()> {
    let mut design = Design::new()?;
    let (leaf, leaf_view) = design.cell("leaf")?;
    // An L of two rectangles, and a label.
    design.database.insert_shape(leaf_view, METAL1_PIN, outline([(0, 0), (9, 0), (9, 1), (1, 1), (1, 9), (0, 9)]))?;
    design.label(leaf_view, METAL1_TEXT, p(0, 0), "a")?;
    let (_, view) = design.cell("top")?;
    let array = ArraySpec { columns: 5, rows: 1, column_pitch: p(10, 0), row_pitch: p(0, 0) };
    design.database.place_array_instance(view, leaf, "pins", Transform::default(), array)?;
    for (layer, bounds) in [(DIFFUSION, rect(0, 0, 30, 10)), (POLY, rect(10, 0, 20, 10))] {
        design.add(view, layer, bounds)?;
    }
    let run = |limits| {
        let gates = [Separation { conductor: DIFFUSION, by: POLY }];
        trace("connectivity::extract_separated", &design.database, view, &design.technology, &gates, limits).map(|found| found.nets().len())
    };
    // 5 pins of 2 rectangles, 5 labels, the gate and the 2 parts of active. A pin and a label each have one step.
    let exact = Limits { placed: 18, steps: 10, ..LIMITS };
    assert_eq!(run(exact)?, 3);
    assert!(run(Limits { placed: 17, ..exact }).unwrap_err().to_string().contains("at least 18 rectangles and labels"));
    assert!(run(Limits { steps: 9, ..exact }).unwrap_err().to_string().contains("at least 10 steps"));
    Ok(())
}

/// 2^16 pins on as many wires, each covered by one of them, and all of them once more on one place.
#[test]
fn many_pins_take_one_lookup_each() -> Result<()> {
    const SIDE: u32 = 1 << 8;
    let mut design = Design::new()?;
    let (leaf, leaf_view) = design.cell("leaf")?;
    design.add(leaf_view, METAL1, rect(0, 0, 40, 1))?;
    design.add(leaf_view, METAL1_PIN, rect(0, 0, 4, 1))?;
    for (name, pitch) in [("apart", 1), ("together", 0)] {
        let (_, view) = design.cell(name)?;
        let array = ArraySpec { columns: SIDE, rows: SIDE, column_pitch: p(50 * pitch, 0), row_pitch: p(0, 2 * pitch) };
        design.database.place_array_instance(view, leaf, name, Transform::default(), array)?;
        let lookups = u64::from(SIDE * SIDE);
        let extracted = limited(&design, view, Limits { lookups, ..LIMITS })?;
        assert_eq!(extracted.uncovered_pins(), []);
        assert!(limited(&design, view, Limits { lookups: lookups - 1, ..LIMITS }).is_err());
    }
    Ok(())
}
