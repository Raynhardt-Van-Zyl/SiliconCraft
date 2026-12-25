//! What two outlines share, by clipping them with fractions. The model knows no slabs. The tests of
//! `siliconcraft-connectivity` include this file as well.

use std::cmp::Ordering;
use std::ops::{Add, Div, Mul, Sub};

use super::{Point, Polygon, Rect};

/// A fraction in lowest terms with a positive divisor, for the small numbers of the tests.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct F(pub(super) i128, pub(super) i128);

impl F {
    pub(super) fn new(over: i128, under: i128) -> Self {
        let (mut a, mut b) = (over.abs(), under.abs());
        while b != 0 {
            (a, b) = (b, a % b);
        }
        let divisor = a * under.signum();
        Self(over / divisor, under / divisor)
    }

    pub(super) fn sign(self) -> Ordering {
        self.0.cmp(&0)
    }
}

impl From<i64> for F {
    fn from(value: i64) -> Self {
        Self(value.into(), 1)
    }
}

impl Add for F {
    type Output = Self;
    fn add(self, other: Self) -> Self {
        Self::new(self.0 * other.1 + other.0 * self.1, self.1 * other.1)
    }
}

impl Sub for F {
    type Output = Self;
    fn sub(self, other: Self) -> Self {
        Self::new(self.0 * other.1 - other.0 * self.1, self.1 * other.1)
    }
}

impl Mul for F {
    type Output = Self;
    fn mul(self, other: Self) -> Self {
        Self::new(self.0 * other.0, self.1 * other.1)
    }
}

impl Div for F {
    type Output = Self;
    fn div(self, other: Self) -> Self {
        Self::new(self.0 * other.1, self.1 * other.0)
    }
}

impl PartialOrd for F {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

impl Ord for F {
    fn cmp(&self, other: &Self) -> Ordering {
        (self.0 * other.1).cmp(&(other.0 * self.1))
    }
}

type At = (F, F);

pub(super) fn wide(point: Point) -> At {
    (point.x.into(), point.y.into())
}

fn cross(o: At, a: At, b: At) -> F {
    (a.0 - o.0) * (b.1 - o.1) - (a.1 - o.1) * (b.0 - o.0)
}

fn edges<T: Copy>(points: &[T]) -> impl Iterator<Item = (T, T)> + '_ {
    points.iter().enumerate().map(|(at, &point)| (point, points[(at + 1) % points.len()]))
}

fn area2(points: &[At]) -> F {
    edges(points).fold(F(0, 1), |sum, (a, b)| sum + a.0 * b.1 - a.1 * b.0)
}

/// Counter-clockwise triangles that a simple polygon divides into, cut off one ear after the other.
fn ears(polygon: &Polygon) -> Vec<[At; 3]> {
    let mut points: Vec<At> = polygon.points.iter().copied().map(wide).collect();
    points.dedup();
    if points.first() == points.last() {
        points.pop();
    }
    if area2(&points).sign() == Ordering::Less {
        points.reverse();
    }
    let mut found = Vec::new();
    while points.len() > 2 {
        let count = points.len();
        let ear = (0..count).find(|&at| {
            let [a, b, c] = [(at + count - 1) % count, at, (at + 1) % count].map(|at| points[at]);
            let inside = |point: At| [(a, b), (b, c), (c, a)].iter().all(|&(from, to)| cross(from, to, point).sign() != Ordering::Less);
            match cross(a, b, c).sign() {
                Ordering::Less => false,
                Ordering::Equal => true,
                Ordering::Greater => !points.iter().any(|&point| ![a, b, c].contains(&point) && inside(point)),
            }
        });
        let at = ear.expect("a simple polygon has an ear");
        let triangle = [(at + count - 1) % count, at, (at + 1) % count].map(|at| points[at]);
        if cross(triangle[0], triangle[1], triangle[2]).sign() == Ordering::Greater {
            found.push(triangle);
        }
        points.remove(at);
    }
    found
}

/// What a convex outline has on the left of a line.
fn clip(points: &[At], (from, to): (At, At)) -> Vec<At> {
    let mut left = Vec::new();
    for (a, b) in edges(points) {
        let (at_a, at_b) = (cross(from, to, a), cross(from, to, b));
        if at_a.sign() != Ordering::Less {
            left.push(a);
        }
        if at_a.sign() == at_b.sign().reverse() && at_a.sign() != Ordering::Equal {
            let share = at_a / (at_a - at_b);
            left.push((a.0 + share * (b.0 - a.0), a.1 + share * (b.1 - a.1)));
        }
    }
    left
}

/// Twice the area that two simple polygons have in common.
pub(super) fn common_area2(a: &Polygon, b: &Polygon) -> F {
    let (a, b) = (ears(a), ears(b));
    let pairs = a.iter().flat_map(|one| b.iter().map(move |other| (one, other)));
    pairs.fold(F(0, 1), |sum, (one, other)| {
        let common = edges(other).fold(one.to_vec(), |left, line| clip(&left, line));
        sum + area2(&common)
    })
}

/// Whether two outlines have a stretch of positive length in common.
pub(super) fn share_an_edge(a: &Polygon, b: &Polygon) -> bool {
    let on_one_line = |(a, b): (Point, Point), (c, d): (Point, Point)| {
        let [a, b, c, d] = [a, b, c, d].map(wide);
        if a == b || c == d || [c, d].iter().any(|&point| cross(a, b, point).sign() != Ordering::Equal) {
            return false;
        }
        let along = |point: At| if a.0 == b.0 { point.1 } else { point.0 };
        along(a).min(along(b)).max(along(c).min(along(d))) < along(a).max(along(b)).min(along(c).max(along(d)))
    };
    edges(&a.points).any(|one| edges(&b.points).any(|other| on_one_line(one, other)))
}

/// Whether a sloped edge of the outline has a stretch of positive length in the open rectangle.
pub(super) fn runs_through(outline: &Polygon, area: &Rect) -> bool {
    edges(&outline.points).any(|(a, b)| {
        if a.x == b.x || a.y == b.y {
            return false;
        }
        // The share of the edge between both pairs of parallel lines.
        let between = |from: i64, to: i64, low: i64, high: i64| {
            let share = |limit: i64| (F::from(limit) - from.into()) / (F::from(to) - from.into());
            (share(low).min(share(high)), share(low).max(share(high)))
        };
        let (across, up) = (between(a.x, b.x, area.min.x, area.max.x), between(a.y, b.y, area.min.y, area.max.y));
        across.0.max(up.0).max(F(0, 1)) < across.1.min(up.1).min(F(1, 1))
    })
}
