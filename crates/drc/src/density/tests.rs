use proptest::prelude::*;

use super::*;
use crate::test_cells::*;

fn starts(found: &[DensityWindow]) -> Vec<(Coord, Coord)> {
    found.iter().map(|found| (found.window.min.x, found.window.min.y)).collect()
}

#[test]
fn windows_step_through_the_extent_and_one_more_reaches_the_far_side() -> Result<()> {
    let nothing = Region::default();
    // Every window of an empty layer is below one percent.
    let found = check_density(&nothing, &rect(0, 0, 110, 50), 50, 40, 1, 100)?;
    assert_eq!(starts(&found), [(0, 0), (40, 0), (60, 0)]);
    assert!(found.iter().all(|found| found.covered_nm2 == 0 && found.window.max.x == found.window.min.x + 50 && found.window.max.y == 50));
    assert_eq!(starts(&check_density(&nothing, &rect(0, 0, 50, 130), 50, 40, 1, 100)?), [(0, 0), (0, 40), (0, 80)]);
    assert_eq!(starts(&check_density(&nothing, &rect(-7, 3, 53, 63), 50, 50, 1, 100)?), [(-7, 3), (3, 3), (-7, 13), (3, 13)]);
    Ok(())
}

#[test]
fn a_density_equal_to_a_limit_passes() -> Result<()> {
    let extent = rect(0, 0, 50, 50);
    let half = region(&[rect(0, 0, 50, 25)])?;
    assert_eq!(check_density(&half, &extent, 50, 50, 50, 50)?, []);
    let window = |covered_nm2| [DensityWindow { window: extent, covered_nm2 }];
    assert_eq!(check_density(&half, &extent, 50, 50, 51, 100)?, window(1250));
    assert_eq!(check_density(&half, &extent, 50, 50, 0, 49)?, window(1250));
    // 7 percent of a 5 by 5 window is 1.75 nm^2, so 1 is too little and 2 is too much.
    let small = rect(0, 0, 5, 5);
    let cover = |cells| region(&[rect(0, 0, cells, 1)]);
    assert_eq!(check_density(&cover(1)?, &small, 5, 5, 7, 100)?.len(), 1);
    assert_eq!(check_density(&cover(2)?, &small, 5, 5, 7, 100)?.len(), 0);
    assert_eq!(check_density(&cover(1)?, &small, 5, 5, 0, 7)?.len(), 0);
    assert_eq!(check_density(&cover(2)?, &small, 5, 5, 0, 7)?.len(), 1);
    Ok(())
}

#[test]
fn area_outside_the_extent_is_ignored() -> Result<()> {
    let around = minus(&[rect(-100, -100, 200, 200)], &[rect(0, 0, 50, 50)])?;
    assert_eq!(check_density(&around, &rect(0, 0, 50, 50), 20, 10, 0, 0)?, []);
    // Shapes just past the extent, where the last windows are not at a whole step.
    let past = region(&[rect(55, 0, 60, 50), rect(0, 55, 50, 60)])?;
    let found = check_density(&past, &rect(0, 0, 50, 50), 20, 20, 1, 100)?;
    assert_eq!(found.iter().map(|found| found.covered_nm2).collect::<Vec<_>>(), [0; 9]);
    let everything = region(&[rect(-100, -100, 200, 200)])?;
    assert_eq!(check_density(&everything, &rect(0, 0, 50, 50), 20, 10, 100, 100)?, []);
    Ok(())
}

#[test]
fn the_full_coordinate_range_is_exact() -> Result<()> {
    let (lo, hi) = (Coord::MIN, Coord::MAX);
    let everything = region(&[rect(lo, lo, hi, hi)])?;
    let extent = rect(lo, lo, hi, hi);
    assert_eq!(check_density(&everything, &extent, hi, hi, 100, 100)?, []);
    let found = check_density(&everything, &extent, hi, hi, 0, 99)?;
    assert_eq!(starts(&found), [(lo, lo), (-1, lo), (0, lo), (lo, -1), (-1, -1), (0, -1), (lo, 0), (-1, 0), (0, 0)]);
    assert!(found.iter().all(|found| found.covered_nm2 == i128::from(hi) * i128::from(hi)));
    Ok(())
}

#[test]
fn senseless_or_oversized_requests_are_refused() -> Result<()> {
    let square = region(&[rect(0, 0, 50, 50)])?;
    let extent = rect(0, 0, 100, 100);
    let check = |extent, window, step, min, max| check_density(&square, &extent, window, step, min, max);
    for refused in [
        check(extent, 0, 1, 0, 50),
        check(extent, -5, -5, 0, 50),
        check(extent, 10, 0, 0, 50),
        check(extent, 10, -1, 0, 50),
        check(extent, 10, 11, 0, 50),
        check(extent, 101, 10, 0, 50),
        check(rect(0, 0, 100, 9), 10, 10, 0, 50),
        check(rect(100, 0, 0, 100), 10, 10, 0, 50),
        check(extent, 10, 10, 51, 50),
        check(extent, 10, 10, 50, 101),
    ] {
        assert!(matches!(refused, Err(Refusal::Invalid { what: WHAT, .. })), "{refused:?}");
    }
    let unsupported = |refused: Result<Vec<DensityWindow>>, parts: [&str; 2]| {
        assert!(matches!(&refused, Err(Refusal::Unsupported { reason, .. }) if parts.iter().all(|part| reason.contains(part))), "{refused:?}");
    };
    // 1024 by 1024 windows are allowed, one more row is not.
    assert_eq!(check(rect(0, 0, 1024, 1024), 1, 1, 0, 100)?, []);
    unsupported(check(rect(0, 0, 1024, 1025), 1, 1, 0, 100), ["1049600 windows", "1048576"]);
    let (lo, hi) = (Coord::MIN, Coord::MAX);
    unsupported(check(rect(lo, lo, hi, hi), 1, 1, 0, 100), ["windows", "1048576"]);
    // Few windows and few rectangles that overlap too often: 1001 by 1001 windows, each over 100 rectangles.
    let stripes = region(&(0..1100).map(|i| rect(0, 2 * i, 2200, 2 * i + 1)).collect::<Vec<_>>())?;
    unsupported(check_density(&stripes, &rect(0, 0, 1200, 1200), 200, 1, 0, 100), ["overlap the windows", "67108864"]);
    Ok(())
}

proptest! {
    #[test]
    fn covered_area_matches_a_count_of_cells(solid in cells(), window in 1..=SIDE, step in 1..=SIDE, limits in (0..=100u8, 0..=100u8), low in (-2..2i64, -2..2i64)) {
        let step = step.min(window);
        let (min, max) = (limits.0.min(limits.1), limits.0.max(limits.1));
        let extent = rect(low.0, low.1, SIDE + 1, SIDE + 2);
        let found = check_density(&region_of(&solid)?, &extent, window, step, min, max)?;
        let starts = |low: Coord, high: Coord| {
            let mut starts: Vec<_> = (low..=high - window).filter(|start| (start - low) % step == 0).collect();
            if starts.last() != Some(&(high - window)) {
                starts.push(high - window);
            }
            starts
        };
        let mut expected = Vec::new();
        for y in starts(low.1, SIDE + 2) {
            for x in starts(low.0, SIDE + 1) {
                let window = rect(x, y, x + window, y + window);
                let covered = solid.intersection(&block(window)).count() as i128;
                let percent = 100 * covered;
                let area = i128::from(window.max.x - x) * i128::from(window.max.y - y);
                if percent < i128::from(min) * area || percent > i128::from(max) * area {
                    expected.push(DensityWindow { window, covered_nm2: covered });
                }
            }
        }
        prop_assert_eq!(found, expected);
    }
}
