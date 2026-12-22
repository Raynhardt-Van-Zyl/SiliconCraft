//! Regions as sets of 1 nm cells, for models that know nothing about edges, sweeps or indexes.

use std::collections::BTreeSet;

use proptest::prelude::*;
use siliconcraft_geometry::Point;

use super::*;
use crate::places::order;

/// The lower left corners of the covered cells.
pub(crate) type Cells = BTreeSet<Cell>;
pub(crate) type Cell = (Coord, Coord);

/// Side of the square that [`cells`] fills.
pub(crate) const SIDE: Coord = 7;

pub(crate) fn rect(x0: Coord, y0: Coord, x1: Coord, y1: Coord) -> Rect {
    Rect { min: Point { x: x0, y: y0 }, max: Point { x: x1, y: y1 } }
}

pub(crate) fn region(rectangles: &[Rect]) -> Result<Region> {
    Region::from_rectangles(rectangles.to_vec())
}

pub(crate) fn minus(solid: &[Rect], holes: &[Rect]) -> Result<Region> {
    siliconcraft_geometry::difference(&region(solid)?, &region(holes)?)
}

pub(crate) fn block(rect: Rect) -> Cells {
    (rect.min.x..rect.max.x).flat_map(|x| (rect.min.y..rect.max.y).map(move |y| (x, y))).collect()
}

pub(crate) fn region_of(cells: &Cells) -> Result<Region> {
    Region::from_rectangles(cells.iter().map(|&(x, y)| rect(x, y, x + 1, y + 1)).collect())
}

/// Rectangles added to and removed from a small grid, or cells at random.
pub(crate) fn cells() -> impl Strategy<Value = Cells> {
    let shape = (0..SIDE, 0..SIDE, 1..=SIDE, 1..=SIDE, prop::bool::weighted(0.75));
    let shapes = prop::collection::vec(shape, 1..6).prop_map(|shapes| {
        let mut cells = Cells::new();
        for (x, y, width, height, add) in shapes {
            for cell in block(rect(x, y, (x + width).min(SIDE), (y + height).min(SIDE))) {
                if add {
                    cells.insert(cell);
                } else {
                    cells.remove(&cell);
                }
            }
        }
        cells
    });
    prop_oneof![shapes, noise(0..SIDE), drifting()]
}

/// Rows that differ from the one below in two cells at most. A sweep has to notice what such a small change does to
/// distances that start and end elsewhere in the row.
pub(crate) fn drifting() -> impl Strategy<Value = Cells> {
    let row = prop::collection::vec(any::<bool>(), SIDE as usize);
    let changes = prop::collection::vec(prop::collection::vec(0..SIDE as usize, 0..3), SIDE as usize);
    (row, changes).prop_map(|(mut row, changes)| {
        let mut cells = Cells::new();
        for (y, changes) in (0..).zip(changes) {
            changes.into_iter().for_each(|x| row[x] = !row[x]);
            cells.extend((0..).zip(&row).filter(|(_, covered)| **covered).map(|(x, _)| (x, y)));
        }
        cells
    })
}

/// Every cell of a square on its own, at one of several fill levels.
pub(crate) fn noise(range: std::ops::Range<Coord>) -> impl Strategy<Value = Cells> {
    prop::sample::select(vec![0.3, 0.5, 0.7, 0.85, 0.95]).prop_flat_map(move |fill| {
        let all: Vec<_> = range.clone().flat_map(|x| range.clone().map(move |y| (x, y))).collect();
        prop::collection::vec(prop::bool::weighted(fill), all.len())
            .prop_map(move |covered| all.iter().zip(covered).filter(|(_, covered)| *covered).map(|(&cell, _)| cell).collect())
    })
}

/// The squared distance between two closed cells.
pub(crate) fn distance((ax, ay): Cell, (bx, by): Cell) -> Coord {
    let gap = |a: Coord, b: Coord| (a.abs_diff(b) as Coord - 1).max(0);
    gap(ax, bx).pow(2) + gap(ay, by).pow(2)
}

/// The smallest squared distance between a cell of each set.
pub(crate) fn closest(a: &Cells, b: &Cells) -> Option<Coord> {
    a.iter().flat_map(|&a| b.iter().map(move |&b| distance(a, b))).min()
}

/// The sets of cells that are connected through edges.
pub(crate) fn components(cells: &Cells) -> Vec<Cells> {
    let mut left = cells.clone();
    let mut all = Vec::new();
    while let Some(first) = left.pop_first() {
        let mut component = Cells::from([first]);
        let mut pending = vec![first];
        while let Some((x, y)) = pending.pop() {
            for next in [(x + 1, y), (x - 1, y), (x, y + 1), (x, y - 1)] {
                if left.remove(&next) {
                    component.insert(next);
                    pending.push(next);
                }
            }
        }
        all.push(component);
    }
    all
}

/// The four turns and reflections that bring every direction to up and right, on cells.
pub(crate) const FLIPS: [(bool, bool); 4] = [(false, false), (true, false), (false, true), (true, true)];

pub(crate) fn flip((x, y): Cell, (mirror_x, mirror_y): (bool, bool)) -> Cell {
    (if mirror_x { -1 - x } else { x }, if mirror_y { -1 - y } else { y })
}

/// The box between two points of the flipped plane, in the original plane.
pub(crate) fn flipped_box((px, py): (Coord, Coord), (dx, dy): (Coord, Coord), (mirror_x, mirror_y): (bool, bool)) -> Rect {
    let side = |from: Coord, length: Coord, mirror: bool| if mirror { (-from - length, -from) } else { (from, from + length) };
    let ((x0, x1), (y0, y1)) = (side(px, dx, mirror_x), side(py, dy, mirror_y));
    rect(x0, y0, x1, y1)
}

/// Strips from a side to its counterpart, as tall as they stay the same. `length` gets a cell to the right of a
/// possible side, in a plane where the strip leads to the right, and returns the length of a strip that is too
/// short. With `directed`, equal strips that lead in opposite directions are kept apart.
pub(crate) fn strips(directed: bool, length: impl Fn(&dyn Fn(Coord, Coord) -> Cell, Coord, Coord) -> Option<Coord>) -> Vec<(Fault, Rect)> {
    let mut rows: BTreeSet<(bool, bool, Coord, Coord, Coord)> = BTreeSet::new();
    for (exchanged, backwards) in FLIPS {
        let at = move |x: Coord, y: Coord| {
            let x = if backwards { -1 - x } else { x };
            if exchanged { (y, x) } else { (x, y) }
        };
        for (x, y) in (-2 * SIDE..2 * SIDE).flat_map(|x| (-SIDE..2 * SIDE).map(move |y| (x, y))) {
            if let Some(length) = length(&at, x, y) {
                rows.insert((exchanged, directed && backwards, if backwards { -x - length } else { x }, length, y));
            }
        }
    }
    let starts = rows.iter().filter(|&&(exchanged, backwards, x, length, y)| !rows.contains(&(exchanged, backwards, x, length, y - 1)));
    starts
        .map(|&(exchanged, backwards, x, length, start)| {
            let end = (start..).find(|&y| !rows.contains(&(exchanged, backwards, x, length, y))).unwrap();
            if exchanged {
                (Fault::Distance { dx: 0, dy: length }, rect(start, x, end, x + length))
            } else {
                (Fault::Distance { dx: length, dy: 0 }, rect(x, start, x + length, end))
            }
        })
        .collect()
}

/// Boxes from a corner to a corner in the four diagonal directions. `starts` gets the cells below left, below
/// right, above left and above right of a point and decides whether it can be the start: `None` if not, and
/// otherwise whether the other corner is right there. `clear` and `ends` look at a single cell.
pub(crate) fn boxes(
    limit: Coord,
    starts: impl Fn([Cell; 4]) -> Option<bool>,
    clear: impl Fn(Cell) -> bool,
    ends: impl Fn(Cell) -> bool,
) -> Vec<(Fault, Rect)> {
    let mut found = Vec::new();
    for direction in FLIPS {
        let at = |x: Coord, y: Coord| flip((x, y), direction);
        for px in -SIDE - 2..2 * SIDE {
            for py in -SIDE - 2..2 * SIDE {
                match starts([at(px - 1, py - 1), at(px, py - 1), at(px - 1, py), at(px, py)]) {
                    None => continue,
                    Some(true) if limit > 0 => found.push((Fault::Distance { dx: 0, dy: 0 }, flipped_box((px, py), (0, 0), direction))),
                    Some(true) => {}
                    Some(false) => {
                        for (dx, dy) in (0..limit).flat_map(|dx| (0..limit).map(move |dy| (dx, dy))) {
                            // Every cell that touches the closed box is open, except the two at its ends.
                            let around = (px - 1..=px + dx).flat_map(|x| (py - 1..=py + dy).map(move |y| (x, y)));
                            let mut between = around.filter(|&cell| cell != (px - 1, py - 1) && cell != (px + dx, py + dy));
                            if (dx, dy) != (0, 0)
                                && dx * dx + dy * dy < limit * limit
                                && ends(at(px + dx, py + dy))
                                && between.all(|(x, y)| clear(at(x, y)))
                            {
                                found.push((Fault::Distance { dx, dy }, flipped_box((px, py), (dx, dy), direction)));
                            }
                        }
                    }
                }
            }
        }
    }
    found
}

/// The findings for raw markers, grouped by comparing every pair.
pub(crate) fn grouped(raw: Vec<(Fault, Rect)>) -> Findings {
    let widen = |low: Coord, high: Coord| if low == high { (low - 1, high + 1) } else { (low, high) };
    let widened = raw.into_iter().map(|(fault, marker)| {
        let ((x0, x1), (y0, y1)) = (widen(marker.min.x, marker.max.x), widen(marker.min.y, marker.max.y));
        (fault, rect(x0, y0, x1, y1))
    });
    let same_kind = |a: Fault, b: Fault| std::mem::discriminant(&a) == std::mem::discriminant(&b);
    let size = |fault: Fault| if let Fault::Distance { dx, dy } = fault { (dx * dx + dy * dy, dx, dy) } else { (0, 0, 0) };
    let mut groups: Vec<Vec<(Fault, Rect)>> = Vec::new();
    for (fault, marker) in widened {
        let (joining, mut rest): (Vec<_>, Vec<_>) = groups.into_iter().partition(|group| {
            group.iter().any(|&(other, shape)| {
                let across = marker.max.x.min(shape.max.x) - marker.min.x.max(shape.min.x);
                let up = marker.max.y.min(shape.max.y) - marker.min.y.max(shape.min.y);
                same_kind(fault, other) && across.min(up) >= 0 && across.max(up) > 0
            })
        });
        let mut joined: Vec<_> = joining.into_iter().flatten().collect();
        joined.push((fault, marker));
        rest.push(joined);
        groups = rest;
    }
    let mut places: Vec<_> = groups
        .into_iter()
        .map(|group| {
            let mut markers: Vec<_> = group.iter().map(|&(_, marker)| marker).collect();
            markers.sort_by_key(order);
            markers.dedup();
            let fault = group.iter().map(|&(fault, _)| fault).min_by_key(|&fault| size(fault)).unwrap();
            Place { fault, markers }
        })
        .collect();
    places.sort_by_key(|place| (order(&place.markers[0]), place.fault));
    Findings { places, truncated: false }
}

/// The smallest distance found, squared.
pub(crate) fn smallest(findings: &Findings) -> Option<Coord> {
    let squared = |place: &Place| if let Fault::Distance { dx, dy } = place.fault { Some(dx * dx + dy * dy) } else { None };
    findings.places.iter().filter_map(squared).min()
}

/// Whether two closed rectangles touch or overlap.
pub(crate) fn touch(a: &Rect, b: &Rect) -> bool {
    a.min.x <= b.max.x && b.min.x <= a.max.x && a.min.y <= b.max.y && b.min.y <= a.max.y
}

/// The closed box between the closest points of two cells.
pub(crate) fn between((ax, ay): Cell, (bx, by): Cell) -> Rect {
    let axis = |a: Coord, b: Coord| {
        let (low, high) = (a.max(b), a.min(b) + 1);
        (low.min(high), low.max(high))
    };
    let ((x0, x1), (y0, y1)) = (axis(ax, bx), axis(ay, by));
    rect(x0, y0, x1, y1)
}

pub(crate) fn gap(dx: Coord, dy: Coord, markers: &[Rect]) -> Place {
    Place { fault: Fault::Distance { dx, dy }, markers: markers.to_vec() }
}

pub(crate) fn fault(fault: Fault, markers: &[Rect]) -> Place {
    Place { fault, markers: markers.to_vec() }
}

/// Expect these places from a check, and the same places wherever the input is turned, mirrored or moved.
pub(crate) fn expect<const N: usize>(inputs: [&Region; N], places: &[Place], check: impl Fn([&Region; N]) -> Result<Findings>) -> Result<()> {
    assert_eq!(check(inputs)?, Findings { places: places.to_vec(), truncated: false });
    for (direction, exchanged) in FLIPS.into_iter().flat_map(|direction| [(direction, false), (direction, true)]) {
        let turn = |shape: &Rect| {
            let Rect { min, max } = *shape;
            let (min, max) = if exchanged { (Point { x: min.y, y: min.x }, Point { x: max.y, y: max.x }) } else { (min, max) };
            let turned = flipped_box((min.x, min.y), (max.x - min.x, max.y - min.y), direction);
            rect(turned.min.x + 1000, turned.min.y - 77, turned.max.x + 1000, turned.max.y - 77)
        };
        let mut turned = Vec::new();
        for input in inputs {
            turned.push(region(&input.rectangles().iter().map(turn).collect::<Vec<_>>())?);
        }
        // Equal distances along x and y may change places when the axes do, so compare the squares. Area may
        // be cut into other rectangles, so compare it in the form of a region.
        let summary = |places: &[Place], turn: &dyn Fn(&Rect) -> Rect| {
            let mut all: Vec<_> = places
                .iter()
                .map(|place| {
                    let mut markers: Vec<_> = place.markers.iter().map(turn).collect();
                    markers.sort_by_key(order);
                    let kind = if let Fault::Distance { dx, dy } = place.fault {
                        (None, dx * dx + dy * dy)
                    } else {
                        markers = region(&markers).unwrap().rectangles().to_vec();
                        (Some(place.fault), 0)
                    };
                    (markers.iter().map(order).collect::<Vec<_>>(), kind)
                })
                .collect();
            all.sort();
            all
        };
        let found = check(std::array::from_fn(|index| &turned[index]))?;
        assert_eq!(summary(&found.places, &|shape| *shape), summary(places, &turn), "{direction:?} {exchanged}");
    }
    Ok(())
}
