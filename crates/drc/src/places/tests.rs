use super::*;
use crate::test_cells::*;
use crate::{check_area, check_crossing_spacing, check_density, check_enclosure_where_met, check_spacing, check_width};

/// Bars 1 nm wide, 50 in a row. Each breaks a larger width in one strip.
fn bars(count: Coord) -> Result<Region> {
    region(&(0..count).map(|i| rect(20 * (i % 50), 30 * (i / 50), 20 * (i % 50) + 1, 30 * (i / 50) + 10)).collect::<Vec<_>>())
}

#[test]
fn a_rule_lists_as_many_markers_as_the_limit_and_says_when_there_are_more() -> Result<()> {
    let full = check_width(&bars(MAX_MARKERS as Coord)?, 5)?;
    assert_eq!((full.places.len(), full.truncated), (MAX_MARKERS, false));
    let more = bars(MAX_MARKERS as Coord + 1)?;
    let cut = check_width(&more, 5)?;
    assert_eq!((cut.places.len(), cut.truncated), (MAX_MARKERS, true));
    assert!(cut.places.iter().all(|place| place.fault == Fault::Distance { dx: 1, dy: 0 } && place.markers.len() == 1));
    assert_eq!(check_width(&more, 5)?, cut);
    Ok(())
}

#[test]
fn a_marker_found_along_both_axes_counts_once_towards_the_limit() -> Result<()> {
    // Each square is too narrow in x and in y, and both strips are the square itself.
    let squares =
        |count: Coord| region(&(0..count).map(|i| rect(20 * (i % 100), 20 * (i / 100), 20 * (i % 100) + 5, 20 * (i / 100) + 5)).collect::<Vec<_>>());
    for count in [MAX_MARKERS / 2 + 1, MAX_MARKERS] {
        let found = check_width(&squares(count as Coord)?, 6)?;
        assert_eq!((found.places.len(), found.truncated), (count, false));
    }
    let more = check_width(&squares(MAX_MARKERS as Coord + 1)?, 6)?;
    assert_eq!((more.places.len(), more.truncated), (MAX_MARKERS, true));
    Ok(())
}

#[test]
fn a_truncated_check_always_lists_a_place() -> Result<()> {
    for cap in [0, 1] {
        let cut = crate::facing::width(&bars(2)?, 5, cap)?;
        assert_eq!(cut, Findings { places: vec![gap(1, 0, &[rect(0, 0, 1, 10)])], truncated: true });
    }
    assert!(!crate::facing::width(&bars(2)?, 5, 2)?.truncated);
    Ok(())
}

/// A staircase of bars that is too narrow everywhere is one place. The necks that join its strips are found
/// last, so a list that is cut short shows more places than there are.
#[test]
fn a_truncated_check_may_list_one_place_in_parts() -> Result<()> {
    let stairs = region(&(0..4).map(|i| rect(43 * i, 6 * i, 43 * i + 50, 6 * i + 10)).collect::<Vec<_>>())?;
    let places = |cap| crate::facing::width(&stairs, 11, cap).map(|found| (found.places.len(), found.truncated));
    assert_eq!(places(7)?, (1, false));
    assert_eq!(places(4)?, (4, true));
    Ok(())
}

#[test]
fn places_join_markers_that_share_an_edge_but_not_those_that_meet_at_a_point() -> Result<()> {
    let distance = |dx, dy| Fault::Distance { dx, dy };
    let found = vec![
        (distance(5, 0), rect(10, 0, 15, 5)),
        (distance(0, 5), rect(5, 0, 10, 5)),
        // The same marker again with another distance: the smaller one counts.
        (distance(3, 3), rect(5, 0, 10, 5)),
        (distance(4, 0), rect(15, 5, 19, 9)),
        // Another kind of fault in the same area is a place of its own.
        (Fault::Outside, rect(5, 0, 15, 5)),
        (distance(9, 0), rect(0, 100, 9, 110)),
        (distance(8, 1), rect(5, 105, 13, 106)),
    ];
    let mut backwards = found.clone();
    backwards.reverse();
    let places = |found: Vec<(Fault, Rect)>| {
        let mut search = Search::new("test", 6);
        let outcome = found.into_iter().try_for_each(|(fault, marker)| search.found(fault, marker));
        search.finish(outcome)
    };
    let expected = vec![
        gap(3, 3, &[rect(5, 0, 10, 5), rect(10, 0, 15, 5)]),
        fault(Fault::Outside, &[rect(5, 0, 15, 5)]),
        gap(4, 0, &[rect(15, 5, 19, 9)]),
        gap(8, 1, &[rect(0, 100, 9, 110), rect(5, 105, 13, 106)]),
    ];
    let expected = Findings { places: expected, truncated: false };
    assert_eq!(places(found)?, expected);
    assert_eq!(places(backwards)?, expected);
    Ok(())
}

#[test]
fn markers_without_width_are_widened_inside_the_coordinate_range() {
    let (lo, hi) = (Coord::MIN, Coord::MAX);
    let mut search = Search::new("test", 9);
    for marker in [rect(5, 0, 5, 9), rect(lo, 7, lo, 7), rect(hi, hi, hi, hi), rect(0, 0, 1, 1)] {
        assert!(search.found(Fault::Ends, marker).is_ok());
    }
    let markers: Vec<_> = search.found.values().map(|&(_, marker)| marker).collect();
    assert_eq!(markers, [rect(0, 0, 1, 1), rect(4, 0, 6, 9), rect(lo, 6, lo + 1, 8), rect(hi - 1, hi - 1, hi, hi)]);
}

#[test]
fn work_above_the_limits_is_refused_with_the_count_and_the_limit() -> Result<()> {
    let mut search = Search::new("test", 1);
    assert_eq!(search.step(MAX_STEPS), Ok(()));
    let refused = search.step(1);
    assert!(matches!(&refused, Err(Refusal::Unsupported { what: "test", reason }) if reason.contains("1073741824")), "{refused:?}");

    let dots = |count: usize| {
        region(&(0..count as Coord).map(|i| rect(2 * (i % 1024), 2 * (i / 1024), 2 * (i % 1024) + 1, 2 * (i / 1024) + 1)).collect::<Vec<_>>())
    };
    let half = dots(MAX_RECTANGLES / 2 + 1)?;
    assert_eq!(refuse_above_limit("test", &[&half]), Ok(()));
    // Both layers of a check count.
    for (refused, check) in [
        (check_spacing(&half, Some(&half), 0), "drc::check_spacing"),
        (check_crossing_spacing(&half, &half, 0), "drc::check_crossing_spacing"),
        (check_enclosure_where_met(&half, &half, 0), "drc::check_enclosure_where_met"),
    ] {
        let explained = |reason: &str| reason.contains("1048578 rectangles") && reason.contains("1048576");
        assert!(matches!(&refused, Err(Refusal::Unsupported { what, reason }) if *what == check && explained(reason)), "{refused:?}");
    }
    // One layer above the limit. The area check has no such limit.
    let more = dots(MAX_RECTANGLES + 1)?;
    let refused = check_density(&more, &rect(0, 0, 9, 9), 9, 9, 0, 100);
    assert!(
        matches!(&refused, Err(Refusal::Unsupported { what: "drc::check_density", reason }) if reason.contains("1048577 rectangles")),
        "{refused:?}"
    );
    assert_eq!(check_area(&more, 1)?, []);
    Ok(())
}
