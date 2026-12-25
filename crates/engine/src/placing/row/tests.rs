use proptest::prelude::*;

use super::*;

fn rect(x0: i64, y0: i64, x1: i64, y1: i64) -> Rect {
    Rect { min: Point { x: x0, y: y0 }, max: Point { x: x1, y: y1 } }
}

#[test]
fn a_row_begins_at_the_origin_or_right_of_the_layout() -> Result<()> {
    let nmos = rect(-170, -250, 270, 670);
    let offset = |transform: Transform| (transform.offset.x, transform.offset.y);
    let mut row = Row::behind(None, 120, 5);
    assert_eq!(offset(row.place(&nmos)?), (170, 250));
    // The first one ends at 440, so the next begins at 560.
    assert_eq!(offset(row.place(&rect(-240, -320, 100, 500))?), (800, 320));

    // Off the grid, both sides go up.
    let mut row = Row::behind(Some(rect(-1000, -303, 1001, 50)), 120, 5);
    assert_eq!(offset(row.place(&nmos)?), (1295, -50));

    let refused = |row: &mut Row, bounds: &Rect| matches!(row.place(bounds), Err(Refusal::Overflow { .. }));
    assert!(refused(&mut Row::behind(Some(rect(0, 0, i64::MAX - 100, 5)), 120, 5), &nmos));
    // The whole range of coordinates is one cell, and there is no room beside it.
    let mut row = Row::behind(None, 120, 5);
    assert!(refused(&mut row, &rect(i64::MIN, i64::MIN, i64::MAX, i64::MAX)));
    assert!(matches!(Row::behind(None, 120, 0).place(&nmos), Err(Refusal::Invalid { .. })));
    Ok(())
}

proptest! {
    #[test]
    fn cells_of_a_row_are_on_the_grid_and_never_closer_than_asked(
        drawn in prop::option::of((-500_i64..500, -500_i64..500)),
        distance in 1_i64..300,
        grid in 1_i64..12,
        cells in prop::collection::vec((-300_i64..300, -300_i64..300, 1_i64..400, 1_i64..400), 1..6),
    ) {
        let drawn = drawn.map(|(x, y)| rect(x, y, x + 77, y + 33));
        let mut row = Row::behind(drawn, distance, grid);
        let (mut left, bottom) = drawn.map_or((0, 0), |drawn| (drawn.max.x + distance, drawn.min.y));
        for (x, y, width, height) in cells {
            let Transform { offset, mirror_x, rotation } = row.place(&rect(x, y, x + width, y + height))?;
            prop_assert_eq!((offset.x % grid, offset.y % grid, mirror_x, rotation), (0, 0, false, Default::default()));
            for gap in [offset.x + x - left, offset.y + y - bottom] {
                prop_assert!((0..grid).contains(&gap), "{} of {}", gap, grid);
            }
            left = offset.x + x + width + distance;
        }
    }
}
