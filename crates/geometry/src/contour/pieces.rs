//! Triangles joined to polygons that are as large as they can be without touching themselves.

use std::cmp::{Ordering, Reverse};
use std::collections::BTreeSet;

use super::invalid;
use super::sweep::{Cut, Side};
use crate::arith::turn;
use crate::effort::look;
use crate::{Point, Polygon, Result};

/// A straight line from one point to another, seen from the first one. The two directions of a line are
/// the edges of the faces on its two sides, each with the face on its left.
struct Ray {
    from: usize,
    to: usize,
    /// The edge that leaves along the ray, if the area on its left is inside.
    leaves: Option<usize>,
    /// The edge that arrives along the ray, if the area on its left is inside.
    arrives: Option<usize>,
}

/// The parts that cuts divide the inside into.
struct Faces {
    /// The points around each face, counter-clockwise.
    points: Vec<Vec<usize>>,
    /// The face of each edge: one for each side, and then two for each cut.
    of_edge: Vec<usize>,
}

/// Join the triangles between `cuts` over every cut that is not needed, and return the polygons.
///
/// Two simple polygons with a cut between them make a simple polygon when the ends of the cut are the
/// only points that they share. The polygons only grow, so a cut that is needed once stays needed, and
/// looking at each cut once is enough. The longest go first, which leaves the short ones across a narrow
/// ring. Another order could leave fewer polygons around a row of holes.
pub(super) fn join(points: &[Point], sides: &[Side], mut cuts: Vec<Cut>) -> Result<Vec<Polygon>> {
    let length = |&(a, b): &Cut| u128::from(points[a].x.abs_diff(points[b].x)) + u128::from(points[a].y.abs_diff(points[b].y));
    cuts.sort_unstable_by_key(|cut| (Reverse(length(cut)), *cut));

    let faces = faces(points, sides, &cuts)?;
    let mut parts = Parts::new(&faces);
    let mut beside = faces.of_edge[sides.len()..].as_chunks::<2>().0.iter();
    cuts.retain(|_| beside.next().is_some_and(|&[left, right]| !parts.join(left, right)));

    let mut outlines = self::faces(points, sides, &cuts)?.points;
    for outline in &mut outlines {
        // The lowest point is a corner of its polygon.
        let start = outline.iter().enumerate().min_by_key(|&(_, &point)| point).map_or(0, |(index, _)| index);
        outline.rotate_left(start);
    }
    outlines.sort_unstable();
    Ok(outlines.into_iter().map(|outline| Polygon { points: corners(points, &outline) }).collect())
}

/// The points of an outline without those along a straight side.
fn corners(points: &[Point], outline: &[usize]) -> Vec<Point> {
    let count = outline.len();
    let point = |index: usize| points[outline[index % count]];
    (0..count).filter(|&index| turn(point(index + count - 1), point(index), point(index + 1)) != Ordering::Equal).map(point).collect()
}

/// Walk around every face, with the face on the left.
fn faces(points: &[Point], sides: &[Side], cuts: &[Cut]) -> Result<Faces> {
    let mut rays = Vec::with_capacity(2 * (sides.len() + cuts.len()));
    for (edge, side) in sides.iter().enumerate() {
        // The inside is on the right of a side that opens it, so the edge there runs down.
        let (from, to) = if side.opens { (side.high, side.low) } else { (side.low, side.high) };
        rays.push(Ray { from, to, leaves: Some(edge), arrives: None });
        rays.push(Ray { from: to, to: from, leaves: None, arrives: Some(edge) });
    }
    for (index, &(low, high)) in cuts.iter().enumerate() {
        let (up, down) = (sides.len() + 2 * index, sides.len() + 2 * index + 1);
        rays.push(Ray { from: low, to: high, leaves: Some(up), arrives: Some(down) });
        rays.push(Ray { from: high, to: low, leaves: Some(down), arrives: Some(up) });
    }
    // Counter-clockwise around each point: first the rays that go up, from right to left.
    rays.sort_unstable_by(|a, b| {
        let goes_down = |ray: &Ray| ray.to < ray.from;
        let around = || turn(points[a.from], points[b.to], points[a.to]);
        (a.from, goes_down(a)).cmp(&(b.from, goes_down(b))).then_with(around)
    });

    // An edge goes on along the first ray clockwise from the one it arrives along.
    let count = sides.len() + 2 * cuts.len();
    let mut next = vec![None; count];
    for around in rays.chunk_by(|a, b| a.from == b.from) {
        for (index, ray) in around.iter().enumerate() {
            if let Some(edge) = ray.arrives {
                next[edge] = around[(index + around.len() - 1) % around.len()].leaves;
            }
        }
    }
    let mut start = vec![0; count];
    for ray in &rays {
        if let Some(edge) = ray.leaves {
            start[edge] = ray.from;
        }
    }

    let mut faces = Faces { points: Vec::new(), of_edge: vec![usize::MAX; count] };
    for first in 0..count {
        let mut outline = Vec::new();
        let mut edge = first;
        while faces.of_edge[edge] == usize::MAX {
            faces.of_edge[edge] = faces.points.len();
            outline.push(start[edge]);
            edge = next[edge].ok_or_else(|| invalid("the sides around a point do not alternate".to_owned()))?;
        }
        if !outline.is_empty() {
            faces.points.push(outline);
        }
    }
    Ok(faces)
}

/// Faces that are joined step by step.
struct Parts {
    /// Another face of the same part, or the face itself if it stands for its part.
    into: Vec<usize>,
    /// The points around each part, by the face that stands for it.
    points: Vec<BTreeSet<usize>>,
    /// Pairs of parts that share more than two points, and always will. Two long parts can have a cut
    /// between any two holes in a column, and are compared once.
    apart: BTreeSet<(usize, usize)>,
}

impl Parts {
    fn new(faces: &Faces) -> Self {
        Self {
            into: (0..faces.points.len()).collect(),
            points: faces.points.iter().map(|outline| outline.iter().copied().collect()).collect(),
            apart: BTreeSet::new(),
        }
    }

    fn part_of(&mut self, mut face: usize) -> usize {
        while self.into[face] != face {
            self.into[face] = self.into[self.into[face]];
            face = self.into[face];
        }
        face
    }

    /// Join the parts with the two faces beside a cut, unless they share more than its two ends.
    fn join(&mut self, a: usize, b: usize) -> bool {
        let (a, b) = (self.part_of(a), self.part_of(b));
        if self.apart.contains(&(a.min(b), a.max(b))) {
            return false;
        }
        let (small, large) = if self.points[a].len() < self.points[b].len() { (a, b) } else { (b, a) };
        let shared = self.points[small].iter().inspect(|_| look()).filter(|point| self.points[large].contains(point)).take(3).count();
        if shared != 2 {
            self.apart.insert((a.min(b), a.max(b)));
            return false;
        }
        let points = std::mem::take(&mut self.points[small]);
        self.points[large].extend(points);
        self.into[small] = large;
        true
    }
}
