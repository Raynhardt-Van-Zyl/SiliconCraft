//! Areas made of triangles, and random contours around them.

use std::collections::{BTreeMap, BTreeSet};

use proptest::prelude::*;

use crate::Point;
use crate::test_polygons::p;

/// Some of the triangles that a sheared grid is divided into.
#[derive(Debug, Clone)]
pub(super) struct Mosaic {
    triangles: Vec<[Point; 3]>,
    /// How many parts the triangles form, where those that share a side are one part.
    pub(super) areas: usize,
    /// How many parts the empty triangles within the grid form that do not reach its edge.
    pub(super) holes: usize,
}

/// Numbers without a pattern.
struct Random(u64);

impl Random {
    fn below(&mut self, limit: usize) -> usize {
        self.0 = self.0.wrapping_mul(0x5851_f42d_4c95_7f2d).wrapping_add(0x1405_7b7e_f767_814f);
        (self.0 >> 33) as usize % limit
    }
}

fn sides(triangle: &[Point; 3]) -> [(Point, Point); 3] {
    let [a, b, c] = *triangle;
    [(a, b), (b, c), (c, a)]
}

/// The number of parts that some counter-clockwise triangles form, without those that `reaches` picks.
fn parts(triangles: &[[Point; 3]], reaches: impl Fn(&[Point; 3]) -> bool) -> usize {
    let owners: BTreeMap<_, _> = triangles.iter().enumerate().flat_map(|(index, triangle)| sides(triangle).map(|side| (side, index))).collect();
    let mut seen = BTreeSet::new();
    let mut count = 0;
    for first in 0..triangles.len() {
        let mut waiting = vec![first];
        let (mut any, mut reached) = (false, false);
        while let Some(index) = waiting.pop() {
            if seen.insert(index) {
                any = true;
                reached |= reaches(&triangles[index]);
                waiting.extend(sides(&triangles[index]).iter().filter_map(|&(a, b)| owners.get(&(b, a))));
            }
        }
        count += usize::from(any && !reached);
    }
    count
}

pub(super) fn mosaic() -> impl Strategy<Value = Mosaic> {
    let cell = || (any::<bool>(), prop::bool::weighted(0.65), prop::bool::weighted(0.65));
    let shear = prop::sample::select(vec![[1, 0, 0, 1], [2, 1, 0, 1], [3, 1, -1, 2], [1, -2, 1, 1], [1, 1, -1, 1]]);
    ((1usize..=5, 1usize..=5), prop::collection::vec(cell(), 25), shear).prop_filter_map("some area", |((width, height), cells, shear)| {
        let at = |x: usize, y: usize| {
            let (x, y) = (x as i64, y as i64);
            p(shear[0] * x + shear[1] * y, shear[2] * x + shear[3] * y)
        };
        let (mut triangles, mut empty) = (Vec::new(), Vec::new());
        for x in 0..width {
            for y in 0..height {
                let (rising, first, second) = cells[5 * x + y];
                let [a, b, c, d] = [at(x, y), at(x + 1, y), at(x + 1, y + 1), at(x, y + 1)];
                let pair = if rising { [[a, b, c], [a, c, d]] } else { [[a, b, d], [b, c, d]] };
                for (triangle, filled) in pair.into_iter().zip([first, second]) {
                    if filled { &mut triangles } else { &mut empty }.push(triangle);
                }
            }
        }
        let edge: BTreeSet<_> = (0..width)
            .flat_map(|x| [(at(x, 0), at(x + 1, 0)), (at(x + 1, height), at(x, height))])
            .chain((0..height).flat_map(|y| [(at(width, y), at(width, y + 1)), (at(0, y + 1), at(0, y))]))
            .collect();
        let holes = parts(&empty, |triangle| sides(triangle).iter().any(|side| edge.contains(side)));
        let areas = parts(&triangles, |_| false);
        (areas > 0).then_some(Mosaic { triangles, areas, holes })
    })
}

impl Mosaic {
    pub(super) fn doubled_area(&self) -> i128 {
        let doubled = |[a, b, c]: &[Point; 3]| (b.x - a.x) * (c.y - a.y) - (b.y - a.y) * (c.x - a.x);
        self.triangles.iter().map(|triangle| i128::from(doubled(triangle))).sum()
    }

    /// One closed contour, counter-clockwise around the triangles. It goes along any of the sides that
    /// leave a point, and from one closed walk to the next along a line and back.
    pub(super) fn contour(&self, seed: u64) -> Vec<Point> {
        let mut random = Random(seed);
        let all: BTreeSet<_> = self.triangles.iter().flat_map(sides).collect();
        let mut leaving: BTreeMap<Point, Vec<Point>> = BTreeMap::new();
        for &(from, to) in all.iter().filter(|&&(from, to)| !all.contains(&(to, from))) {
            leaving.entry(from).or_default().push(to);
        }
        let mut contour: Vec<Point> = Vec::new();
        while !leaving.is_empty() {
            let mut at = *leaving.keys().nth(random.below(leaving.len())).unwrap();
            let mut walk = vec![at];
            while let Some(ways) = leaving.get_mut(&at) {
                let next = ways.swap_remove(random.below(ways.len()));
                if ways.is_empty() {
                    leaving.remove(&at);
                }
                at = next;
                walk.push(at);
            }
            if contour.is_empty() {
                walk.pop();
                contour = walk;
            } else {
                let from = random.below(contour.len());
                walk.push(contour[from]);
                contour.splice(from + 1..from + 1, walk);
            }
        }
        contour
    }
}
