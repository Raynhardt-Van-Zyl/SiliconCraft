//! Random simple polygons, shared by the decomposition tests.

use proptest::prelude::*;

use crate::{AngleClass, Point, Polygon, reference};

pub(crate) fn p(x: i64, y: i64) -> Point {
    Point { x, y }
}

pub(crate) fn poly(points: &[(i64, i64)]) -> Polygon {
    Polygon { points: points.iter().map(|&(x, y)| p(x, y)).collect() }
}

pub(crate) fn scaled(polygon: &Polygon, x: i64, y: i64) -> Polygon {
    Polygon { points: polygon.points.iter().map(|point| p(point.x * x, point.y * y)).collect() }
}

/// Put a vertex on an edge if the boundary stays simple.
fn insert(points: &mut Vec<Point>, edge: usize, point: Point, accept: impl Fn(&Polygon) -> bool) {
    let mut longer = Polygon { points: points.clone() };
    longer.points.insert(edge % points.len() + 1, point);
    if reference::is_simple(&longer) == Ok(true) && accept(&longer) {
        *points = longer.points;
    }
}

/// The same outline written differently: another start, a repeated closing point or the other winding.
fn rewritten(mut points: Vec<Point>, start: usize, close: bool, reverse: bool) -> Polygon {
    let start = start % points.len();
    points.rotate_left(start);
    if close {
        points.push(points[0]);
    }
    if reverse {
        points.reverse();
    }
    Polygon { points }
}

/// Any-angle simple polygons with coordinates from -8 to 8, with some collinear vertices.
pub(crate) fn simple_polygon() -> impl Strategy<Value = Polygon> {
    let point = || (-8i64..=8, -8i64..=8).prop_map(|(x, y)| p(x, y));
    let triangle = [point(), point(), point()]
        .prop_filter("a triangle needs area", |points| reference::is_simple(&Polygon { points: points.to_vec() }) == Ok(true));
    let inserts = prop::collection::vec((any::<usize>(), point()), 0..40);
    (triangle, inserts, any::<(usize, bool, bool)>()).prop_map(|(triangle, inserts, (start, close, reverse))| {
        let mut points = triangle.to_vec();
        for (edge, point) in inserts {
            insert(&mut points, edge, point, |_| true);
        }
        rewritten(points, start, close, reverse)
    })
}

/// Simple polygons whose edges are all horizontal, vertical or at 45 degrees.
pub(crate) fn simple_45_polygon() -> impl Strategy<Value = Polygon> {
    let inserts = prop::collection::vec((any::<usize>(), 0usize..8, 1i64..=6), 0..80);
    (inserts, any::<(usize, bool, bool)>()).prop_map(|(inserts, (start, close, reverse))| {
        const DIRECTIONS: [(i64, i64); 8] = [(1, 0), (1, 1), (0, 1), (-1, 1), (-1, 0), (-1, -1), (0, -1), (1, -1)];
        let mut points = vec![p(0, 0), p(6, 0), p(0, 6)];
        for (edge, direction, length) in inserts {
            let from = points[edge % points.len()];
            let (dx, dy) = DIRECTIONS[direction];
            insert(&mut points, edge, p(from.x + dx * length, from.y + dy * length), |longer| longer.angle_class() != Ok(AngleClass::Any));
        }
        rewritten(points, start, close, reverse)
    })
}

/// Simple polygons with horizontal and vertical edges, with some collinear vertices. They grow from a
/// rectangle by moving a part of one side in or out, which often puts edges at one height or right next
/// to each other.
pub(crate) fn manhattan_polygon() -> impl Strategy<Value = Polygon> {
    let moves = prop::collection::vec((any::<usize>(), 0i64..8, 1i64..8, prop_oneof![-3i64..=3, -30i64..=30]), 0..40);
    (moves, any::<(usize, bool, bool)>()).prop_map(|(moves, (start, close, reverse))| {
        let mut points = vec![p(-10, -10), p(10, -10), p(10, 10), p(-10, 10)];
        for (edge, skip, width, depth) in moves {
            let edge = edge % points.len();
            let (a, b) = (points[edge], points[(edge + 1) % points.len()]);
            let along = p((b.x - a.x).signum(), (b.y - a.y).signum());
            let on = |distance: i64, depth: i64| p(a.x + along.x * distance - along.y * depth, a.y + along.y * distance + along.x * depth);
            let mut longer = Polygon { points: points.clone() };
            longer.points.splice(edge + 1..edge + 1, [on(skip, 0), on(skip, depth), on(skip + width, depth), on(skip + width, 0)]);
            if reference::is_simple(&longer) == Ok(true) {
                points = longer.points;
            }
        }
        rewritten(points, start, close, reverse)
    })
}
