use super::*;

fn corners(points: &[Vector]) -> Vec<(i128, i128)> {
    points.iter().map(|point| (point.x, point.y)).collect()
}

/// The outlines of figure 29-1 of the draft, in a box of 10 by 4, 4 by 10 or a size that the type has itself.
#[test]
fn compact_trapezoids_look_as_in_the_figure_of_the_draft() {
    type Corners = &'static [(i128, i128)];
    let figures: [(u64, i128, i128, Corners); 26] = [
        (0, 10, 4, &[(0, 0), (10, 0), (6, 4), (0, 4)]),
        (1, 10, 4, &[(0, 0), (6, 0), (10, 4), (0, 4)]),
        (2, 10, 4, &[(0, 0), (10, 0), (10, 4), (4, 4)]),
        (3, 10, 4, &[(4, 0), (10, 0), (10, 4), (0, 4)]),
        (4, 10, 4, &[(0, 0), (10, 0), (6, 4), (4, 4)]),
        (5, 10, 4, &[(4, 0), (6, 0), (10, 4), (0, 4)]),
        (6, 10, 4, &[(0, 0), (6, 0), (10, 4), (4, 4)]),
        (7, 10, 4, &[(4, 0), (10, 0), (6, 4), (0, 4)]),
        (8, 4, 10, &[(0, 0), (4, 0), (4, 6), (0, 10)]),
        (9, 4, 10, &[(0, 0), (4, 0), (4, 10), (0, 6)]),
        (10, 4, 10, &[(0, 0), (4, 4), (4, 10), (0, 10)]),
        (11, 4, 10, &[(4, 0), (4, 10), (0, 10), (0, 4)]),
        (12, 4, 10, &[(0, 0), (4, 4), (4, 6), (0, 10)]),
        (13, 4, 10, &[(4, 0), (4, 10), (0, 6), (0, 4)]),
        (14, 4, 10, &[(0, 0), (4, 4), (4, 10), (0, 6)]),
        (15, 4, 10, &[(4, 0), (4, 6), (0, 10), (0, 4)]),
        (16, 5, 5, &[(0, 0), (5, 0), (0, 5)]),
        (17, 5, 5, &[(0, 0), (5, 5), (0, 5)]),
        (18, 5, 5, &[(0, 0), (5, 0), (5, 5)]),
        (19, 5, 5, &[(5, 0), (5, 5), (0, 5)]),
        (20, 5, 5, &[(0, 0), (10, 0), (5, 5)]),
        (21, 5, 5, &[(5, 0), (10, 5), (0, 5)]),
        (22, 5, 5, &[(0, 0), (5, 5), (0, 10)]),
        (23, 5, 5, &[(5, 0), (5, 10), (0, 5)]),
        (24, 10, 4, &[(0, 0), (10, 0), (10, 4), (0, 4)]),
        (25, 5, 5, &[(0, 0), (5, 0), (5, 5), (0, 5)]),
    ];
    for (kind, w, h, expected) in figures {
        let mut found = corners(&compact_trapezoid(kind, w, h).unwrap());
        found.dedup();
        assert_eq!(found, expected, "type {kind}");
        // Counter-clockwise, which the area shows, and touching all four sides of its box.
        let area: i128 = (0..found.len()).map(|i| (found[i], found[(i + 1) % found.len()])).map(|(a, b)| a.0 * b.1 - b.0 * a.1).sum();
        assert!(area > 0, "type {kind}");
        let most = |axis: fn(&(i128, i128)) -> i128| found.iter().map(axis).max().unwrap();
        let double = |doubled: [u64; 2]| if doubled.contains(&kind) { 2 } else { 1 };
        assert_eq!((most(|p| p.0), most(|p| p.1)), (w * double([20, 21]), h * double([22, 23])), "type {kind}");
    }
    assert_eq!(sizes(26), None);
    assert_eq!(
        [sizes(15), sizes(16), sizes(20), sizes(22), sizes(24), sizes(25)].map(Option::unwrap),
        [Sizes::Both, Sizes::Width, Sizes::Height, Sizes::Width, Sizes::Both, Sizes::Width]
    );
}

#[test]
fn a_box_has_to_be_long_enough_for_the_slopes() {
    for (kind, w, h) in [(0, 4, 4), (3, 4, 4), (4, 8, 4), (7, 8, 4), (8, 4, 4), (11, 4, 4), (12, 4, 8), (15, 4, 8)] {
        assert!(compact_trapezoid(kind, w, h).is_ok(), "type {kind}");
        let shorter = if kind < 8 { (w - 1, h) } else { (w, h - 1) };
        assert!(compact_trapezoid(kind, shorter.0, shorter.1).is_err(), "type {kind}");
    }
}

/// Figure 28-1 of the draft: with P, Q, R and S as there, xP - xR and xQ - xS are the two numbers of a level trapezoid, and
/// yP - yR and yQ - yS those of an upright one. P and Q are on the top or on the left.
#[test]
fn trapezoids_have_the_slopes_of_their_two_numbers() {
    for a in -10i128..=10 {
        for b in -10i128..=10 {
            for upright in [false, true] {
                let (w, h) = if upright { (4, 10) } else { (10, 4) };
                let Ok(found) = trapezoid(upright, w, h, a, b) else {
                    // What each of the two parallel sides loses at its ends.
                    let (pq, rs) = (a.max(0) + (-b).max(0), (-a).max(0) + b.max(0));
                    assert!(pq > 10 || rs > 10, "{a} {b}");
                    continue;
                };
                let found = corners(&found);
                let along = |point: (i128, i128)| if upright { point.1 } else { point.0 };
                let (p, q, r, s) = if upright { (found[0], found[3], found[1], found[2]) } else { (found[3], found[2], found[0], found[1]) };
                assert_eq!((along(p) - along(r), along(q) - along(s)), (a, b));
                assert!(along(p) <= along(q) && along(r) <= along(s));
                assert_eq!((along(p).min(along(r)), along(q).max(along(s))), (0, 10), "it fills the box");
                let across = |point: (i128, i128)| if upright { point.0 } else { point.1 };
                let (of_pq, of_rs) = if upright { (0, 4) } else { (4, 0) };
                assert_eq!([p, q, r, s].map(across), [of_pq, of_pq, of_rs, of_rs]);
            }
        }
    }
}
