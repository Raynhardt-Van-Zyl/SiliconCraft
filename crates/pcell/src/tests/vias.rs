//! Via and contact arrays.

use proptest::prelude::*;
use siliconcraft_geometry::Coord;

use super::checker::faults;
use super::deck::*;
use super::{TestResult, invalid, on_layer, rect, rectangles, unsupported};
use crate::{MAX_SHAPES, Refusal, via_array};

/// The page's technology with the rules that the via between the metals needs.
fn metal_deck() -> siliconcraft_pdk::Technology {
    let mut technology = page_deck();
    technology.rules.retain(|rule| !rule.id.starts_with("M1."));
    technology.rules.extend([
        rule("M1.width", width(METAL1, 30)),
        rule("M2.width", width(METAL2, 40)),
        rule("via1.in_metal1", enclosure(VIA1, METAL1, 5)),
        rule("via1.in_metal2", extension(METAL2, VIA1, 10)),
    ]);
    technology
}

#[test]
fn the_cuts_fill_the_area_and_the_pads_cover_it() -> TestResult {
    let technology = metal_deck();
    let area = rect(0, 0, 100, 50);
    let cell = via_array(&technology, "via12", area)?;
    let cuts = [rect(10, 15, 30, 35), rect(40, 15, 60, 35), rect(70, 15, 90, 35)];
    let expected: Vec<_> = [(METAL1, area)].into_iter().chain(cuts.map(|cut| (VIA1, cut))).chain([(METAL2, area)]).collect();
    assert_eq!(rectangles(&cell), expected);
    assert!(cell.pins.is_empty(), "the package names no terminal for a via");
    // Not enough room for a fourth cut: 15 is left on the right.
    assert_eq!(on_layer(&via_array(&technology, "via12", rect(0, 0, 105, 50))?, VIA1), cuts);
    assert_eq!(on_layer(&via_array(&technology, "via12", rect(-20, 5, 20, 45))?, VIA1), [rect(-10, 15, 10, 35)]);
    let reason = invalid(via_array(&technology, "via12", rect(0, 0, 35, 40)));
    assert!(reason.contains("needs an area of 40 by 40 nm, not 35 by 40 nm"), "{reason}");
    for area in [rect(0, 0, 0, 100), rect(0, 100, 100, 0)] {
        assert!(invalid(via_array(&technology, "via12", area)).contains("positive width and height"));
    }
    assert!(invalid(via_array(&technology, "via12", rect(0, 0, 100, 52))).contains("5 nm manufacturing grid"));
    Ok(())
}

#[test]
fn an_array_of_the_transistors_contact_needs_no_more_rules() -> TestResult {
    let technology = page_deck();
    let cell = via_array(&technology, "active_contact", rect(0, 0, 300, 150))?;
    assert_eq!(on_layer(&cell, CONTACT), [rect(70, 50, 120, 100), rect(180, 50, 230, 100)]);
    assert_eq!(faults(&technology, &rectangles(&cell)), Vec::<String>::new());
    let reason = unsupported(via_array(&technology, "via12", rect(0, 0, 100, 100)));
    for missing in ["min_width of \"metal2\"", "min_enclosure of \"via1\" (ID 12) in \"metal1\"", "min_enclosure of \"via1\" (ID 12) in \"metal2\""] {
        assert!(reason.contains(missing), "{reason}");
    }
    // Pads as small as the contact allows break the minimum area of metal.
    let reason = unsupported(via_array(&technology, "active_contact", rect(0, 0, 100, 100)));
    assert!(reason.contains("rule \"M1.area\"") && reason.contains("10000 nm^2"), "{reason}");
    Ok(())
}

#[test]
fn the_cut_spacing_of_the_via_counts_beside_the_declared_rules() -> TestResult {
    let mut technology = metal_deck();
    technology.vias[2].cut_spacing = 12;
    let cuts = |technology: &_| via_array(technology, "via12", rect(0, 0, 100, 40)).map(|cell| on_layer(&cell, VIA1));
    assert_eq!(cuts(&technology)?, [rect(20, 10, 40, 30), rect(55, 10, 75, 30)], "12 nm is drawn as 15 nm");
    technology.rules.push(rule("via1.space", spacing(VIA1, VIA1, 5)));
    assert_eq!(cuts(&technology)?.len(), 2, "a smaller declared rule changes nothing");
    technology.rules.push(rule("via1.wide_space", spacing(VIA1, VIA1, 50)));
    assert_eq!(cuts(&technology)?.len(), 1);

    technology.vias[2].cut_size = 52;
    let reason = unsupported(cuts(&technology));
    assert!(reason.contains("\"via12\"") && reason.contains("52 nm") && reason.contains("5 nm manufacturing grid"), "{reason}");
    let mut technology = metal_deck();
    technology.vias[2].cut_spacing = 0;
    assert!(unsupported(cuts(&technology)).contains("the package declares 0 for the spacing of cuts on \"via1\""));
    Ok(())
}

#[test]
fn vias_between_the_same_layers_are_chosen_by_name() -> TestResult {
    let mut technology = metal_deck();
    technology.vias.push(via("via12_large", [METAL1, VIA1, METAL2], 40, 20));
    assert_eq!(technology.via_between(METAL1, METAL2)?.len(), 2);
    let area = rect(0, 0, 120, 60);
    assert_eq!(on_layer(&via_array(&technology, "via12", area)?, VIA1).len(), 3);
    assert_eq!(on_layer(&via_array(&technology, "via12_large", area)?, VIA1), [rect(10, 10, 50, 50), rect(70, 10, 110, 50)]);
    assert!(invalid(via_array(&technology, "via", area)).contains("unknown via \"via\""));
    Ok(())
}

/// The shapes just below the limit and just above it. Both would fit in memory without the limit.
#[test]
fn arrays_above_the_shape_limit_are_refused_with_their_count() -> TestResult {
    let technology = metal_deck();
    let array = |columns: Coord, rows: Coord| via_array(&technology, "via12", rect(0, 0, columns * 30 + 10, rows * 30 + 10));
    assert_eq!(array(128, 127)?.shapes.len(), MAX_SHAPES - 126);
    let reason = unsupported(array(128, 128));
    assert!(reason.contains("16386 rectangles, more than the limit of 16384"), "{reason}");
    Ok(())
}

#[test]
fn an_area_at_either_end_of_the_coordinate_range_works() -> TestResult {
    let mut technology = metal_deck();
    technology.grid = 1;
    let (low, high) = (i64::MIN, i64::MAX);
    assert_eq!(on_layer(&via_array(&technology, "via12", rect(low, low, low + 40, low + 40))?, VIA1), [rect(low + 10, low + 10, low + 30, low + 30)]);
    let cell = via_array(&technology, "via12", rect(high - 40, high - 40, high, high))?;
    assert_eq!(on_layer(&cell, VIA1), [rect(high - 30, high - 30, high - 10, high - 10)]);
    Ok(())
}

/// The most cuts that fit in a row, by trying every position on the grid from the left.
fn most(length: Coord, margin: Coord, size: Coord, gap: Coord, grid: Coord) -> usize {
    let ends = (0..=length / grid).map(|step| step * grid);
    let mut best = vec![0; (length / grid + 1) as usize];
    for end in ends {
        let index = (end / grid) as usize;
        let before = if index == 0 { 0 } else { best[index - 1] };
        let start = end - size;
        let with =
            if start >= margin && end <= length - margin { 1 + if start - gap >= 0 { best[((start - gap) / grid) as usize] } else { 0 } } else { 0 };
        best[index] = before.max(with);
    }
    best[(length / grid) as usize]
}

proptest! {
    #[test]
    fn no_other_arrangement_in_the_rows_holds_more_cuts(
        grid in 1..6_i64, size in 1..8_i64, gap in 1..30_i64, margins in (0..30_i64, 0..30_i64), steps in (1..60_i64, 1..60_i64), corner in (-50..50_i64, -50..50_i64)
    ) {
        let mut technology = metal_deck();
        technology.grid = grid;
        technology.vias[2] = via("via12", [METAL1, VIA1, METAL2], size * grid, gap);
        technology.rules = vec![
            rule("a", width(METAL1, 1)),
            rule("b", width(METAL2, 1)),
            rule("c", enclosure(VIA1, METAL1, margins.0)),
            rule("d", extension(METAL2, VIA1, margins.1)),
        ];
        let up = |value: Coord| (value + grid - 1) / grid * grid;
        let count = |steps: Coord| most(steps * grid, up(margins.0.max(margins.1)), size * grid, up(gap), grid);
        let (x, y) = (corner.0 * grid, corner.1 * grid);
        let cell = via_array(&technology, "via12", rect(x, y, x + steps.0 * grid, y + steps.1 * grid));
        match cell {
            Ok(cell) => {
                prop_assert_eq!(on_layer(&cell, VIA1).len(), count(steps.0) * count(steps.1));
                prop_assert_eq!(faults(&technology, &rectangles(&cell)), Vec::<String>::new());
            }
            Err(refusal) => {
                prop_assert!(matches!(refusal, Refusal::Invalid { .. }), "{}", refusal);
                prop_assert_eq!(count(steps.0) * count(steps.1), 0);
            }
        }
    }
}
