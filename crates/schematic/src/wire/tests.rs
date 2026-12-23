use proptest::prelude::*;

use super::*;
use crate::testing::{p, wire};

#[test]
fn a_route_is_one_straight_wire_or_two_that_meet_at_the_bend() {
    assert_eq!(route_wire(p(0, 0), p(30, 0)), Ok(vec![wire((0, 0), (30, 0))]));
    assert_eq!(route_wire(p(0, 40), p(0, 0)), Ok(vec![wire((0, 40), (0, 0))]));
    assert_eq!(route_wire(p(0, 0), p(30, 40)), Ok(vec![wire((0, 0), (30, 0)), wire((30, 0), (30, 40))]));
    assert_eq!(route_wire(p(30, 40), p(0, 0)), Ok(vec![wire((30, 40), (0, 40)), wire((0, 40), (0, 0))]));
    let (low, high) = ((i64::MIN, i64::MIN), (i64::MAX, i64::MAX));
    assert_eq!(route_wire(p(low.0, low.1), p(high.0, high.1)), Ok(vec![wire(low, (i64::MAX, i64::MIN)), wire((i64::MAX, i64::MIN), high)]));
    assert!(matches!(route_wire(p(3, 3), p(3, 3)), Err(Refusal::Invalid { .. })));
}

#[test]
fn dots_belong_where_three_or_more_wires_leave_a_node() {
    let (across, up) = (wire((0, 0), (10, 0)), wire((5, -5), (5, 5)));
    let split = [wire((0, 0), (5, 0)), wire((5, 0), (10, 0)), up];
    let corners = [wire((0, 0), (5, 0)), wire((5, 0), (5, 5)), wire((10, 0), (5, 0)), wire((5, 0), (5, -5))];
    let cases: [(&[Wire], &[Point], &[Point]); 10] = [
        (&[across, wire((5, 0), (5, 5))], &[], &[p(5, 0)]),
        (&[across, up], &[], &[]),
        (&[across, up], &[p(5, 0), p(5, 0), p(7, 0)], &[p(5, 0)]),
        (&split, &[], &[p(5, 0)]),
        (&corners, &[], &[p(5, 0)]),
        (&[wire((0, 0), (5, 0)), wire((5, 0), (5, 5))], &[p(5, 0)], &[]),
        (&[wire((0, 0), (5, 0)), wire((5, 0), (10, 0))], &[], &[]),
        (&[across, wire((4, 0), (12, 0))], &[], &[]),
        (&[across, wire((12, 0), (10, 0)), wire((10, -1), (10, 1)), wire((0, 3), (0, 0))], &[p(10, 0)], &[p(10, 0)]),
        (&[], &[p(1, 1)], &[]),
    ];
    for (wires, points, expected) in cases {
        assert_eq!(junctions(wires, points).as_deref(), Ok(expected), "{wires:?} with {points:?}");
    }
    // Sorted by x and then y, whatever the order of the wires.
    let ladder = [wire((3, 9), (3, 0)), wire((3, 2), (0, 2)), wire((3, 7), (9, 7)), wire((0, 0), (0, 4))];
    assert_eq!(junctions(&ladder, &[]), Ok(vec![p(0, 2), p(3, 2), p(3, 7)]));
}

#[test]
fn wires_that_are_not_wires_are_refused() {
    for wire in [wire((0, 0), (0, 0)), wire((0, 0), (1, 1))] {
        assert!(matches!(junctions(&[wire], &[]), Err(Refusal::Invalid { what: "schematic::junctions", .. })));
    }
}

#[test]
fn runs_use_the_full_coordinate_range() {
    let (min, max) = (i64::MIN, i64::MAX);
    let wires = [wire((min, 0), (max, 0)), wire((max, min), (max, max)), wire((min, max), (min, 0))];
    let runs = Runs::new(wires);
    assert_eq!([p(min, 0), p(max, 0), p(0, 0), p(max, max), p(0, 1)].map(|at| runs.arms(at)), [2, 3, 2, 1, 0]);
    assert_eq!(junctions(&wires, &[]), Ok(vec![p(max, 0)]));
}

fn point() -> impl Strategy<Value = Point> {
    (0_i64..6, 0_i64..6).prop_map(|(x, y)| p(x, y))
}

fn wires() -> impl Strategy<Value = Vec<Wire>> {
    let one = (point(), any::<bool>(), 1_i64..5, any::<bool>()).prop_map(|(from, across, length, swap)| {
        let to = if across { p(from.x + length, from.y) } else { p(from.x, from.y + length) };
        if swap { Wire { from: to, to: from } } else { Wire { from, to } }
    });
    prop::collection::vec(one, 0..8)
}

/// Whether some wire covers the unit step from `at` in a direction.
fn leaves(wires: &[Wire], at: Point, (dx, dy): (i64, i64)) -> bool {
    let next = p(at.x + dx, at.y + dy);
    let covers = |wire: &Wire, at: Point| {
        let (x, y) = (wire.from.x.min(wire.to.x)..=wire.from.x.max(wire.to.x), wire.from.y.min(wire.to.y)..=wire.from.y.max(wire.to.y));
        x.contains(&at.x) && y.contains(&at.y)
    };
    wires.iter().any(|wire| covers(wire, at) && covers(wire, next))
}

proptest! {
    #[test]
    fn junctions_match_a_count_of_unit_steps(wires in wires(), points in prop::collection::vec(point(), 0..4)) {
        let mut expected = Vec::new();
        for (x, y) in (-1..12).flat_map(|x| (-1..12).map(move |y| (x, y))) {
            let at = p(x, y);
            let node = points.contains(&at) || wires.iter().any(|wire| wire.from == at || wire.to == at);
            if node && [(1, 0), (-1, 0), (0, 1), (0, -1)].into_iter().filter(|&step| leaves(&wires, at, step)).count() >= 3 {
                expected.push(at);
            }
        }
        prop_assert_eq!(junctions(&wires, &points)?, expected);
    }

    #[test]
    fn a_route_runs_from_end_to_end(from in (any::<i64>(), any::<i64>()), to in (any::<i64>(), any::<i64>()), align in 0..3) {
        let from = p(from.0, from.1);
        let to = match align { 0 => p(from.x, to.1), 1 => p(to.0, from.y), _ => p(to.0, to.1) };
        prop_assume!(from != to);
        let wires = route_wire(from, to)?;
        prop_assert_eq!(wires.len(), if from.x == to.x || from.y == to.y { 1 } else { 2 });
        prop_assert!(wires.iter().all(|wire| wire.check("test").is_ok()));
        prop_assert_eq!((wires[0].from, wires[wires.len() - 1].to), (from, to));
        prop_assert!(wires.windows(2).all(|pair| pair[0].to == pair[1].from && pair[0].from.y == pair[0].to.y));
    }
}
