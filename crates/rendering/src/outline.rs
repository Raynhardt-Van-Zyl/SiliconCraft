//! What is drawn for a shape. The index takes the bounds of it and the raster draws it, so the two cannot
//! disagree about where a shape is.

use siliconcraft_database::Geometry;
use siliconcraft_geometry::{Path, PathEnd, Polygon};
use siliconcraft_layout::{Cover, Detail};

use crate::{Coord, Point, Rect, Refusal, Result};

const WHAT: &str = "rendering::outline";

/// The parts that are drawn for a shape, in its own coordinates.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Outline<'a> {
    Box(Rect),
    Anchor(Point),
    /// A simple polygon.
    Polygon(&'a Polygon),
    /// The rectangles of a wire with an exact outline.
    Strips(Vec<Rect>),
    /// A polygon whose edges touch or cross, which can be read in more than one way.
    RoughPolygon(&'a Polygon),
    /// Four-cornered pieces of a wire without an exact outline.
    RoughWire(Vec<[Point; 4]>),
}

impl<'a> Outline<'a> {
    /// Decide how a shape is drawn. A shape with a part outside the coordinate range is refused.
    pub(crate) fn of(geometry: &'a Geometry) -> Result<Self> {
        let exact = match geometry {
            Geometry::Polygon(polygon) => polygon.is_simple()?,
            _ => true,
        };
        Self::known(geometry, if exact { Detail::Exact } else { Detail::Approximate })
    }

    /// The same without checking again whether a polygon is simple.
    pub(crate) fn known(geometry: &'a Geometry, detail: Detail) -> Result<Self> {
        Ok(match geometry {
            Geometry::Rect(rect) => Self::Box(*rect),
            Geometry::Label { at, .. } => Self::Anchor(*at),
            Geometry::Polygon(polygon) if detail == Detail::Approximate => Self::RoughPolygon(polygon),
            Geometry::Polygon(polygon) => Self::Polygon(polygon),
            Geometry::Path(path) => match path.to_strips() {
                Ok(strips) => Self::Strips(strips),
                Err(_) => Self::RoughWire(rough_wire(path)?),
            },
        })
    }

    pub(crate) fn detail(&self) -> Detail {
        match self {
            Self::Box(_) => Detail::Box,
            // A straight wire needs no more work than a rectangle.
            Self::Strips(strips) if strips.len() == 1 => Detail::Box,
            Self::Anchor(_) => Detail::Anchor,
            Self::Polygon(_) | Self::Strips(_) => Detail::Exact,
            Self::RoughPolygon(_) | Self::RoughWire(_) => Detail::Approximate,
        }
    }

    /// The bounds of everything that is drawn.
    pub(crate) fn cover(&self) -> Result<Cover> {
        let bounds = match self {
            Self::Box(rect) => Some(*rect),
            Self::Anchor(at) => Some(Rect { min: *at, max: *at }),
            Self::Polygon(polygon) | Self::RoughPolygon(polygon) => around(polygon.points.iter().copied()),
            Self::Strips(strips) => around(strips.iter().flat_map(|strip| [strip.min, strip.max])),
            Self::RoughWire(pieces) => around(pieces.iter().flatten().copied()),
        };
        let bounds = bounds.ok_or_else(|| Refusal::invalid(WHAT, "a shape without points"))?;
        Ok(Cover { bounds, detail: self.detail() })
    }

    /// How many corners or rectangles there are to look at.
    pub(crate) fn corners(&self) -> u64 {
        match self {
            Self::Box(_) | Self::Anchor(_) => 0,
            Self::Polygon(polygon) | Self::RoughPolygon(polygon) => polygon.points.len() as u64,
            Self::Strips(strips) => strips.len() as u64,
            Self::RoughWire(pieces) => 4 * pieces.len() as u64,
        }
    }

    /// The work before the first pixel. The parts of a wire are made again for each place it is drawn at.
    pub(crate) fn steps(&self) -> u64 {
        match self {
            Self::Box(_) | Self::Anchor(_) | Self::Polygon(_) | Self::RoughPolygon(_) => self.corners(),
            Self::Strips(_) => 16 + 3 * self.corners(),
            Self::RoughWire(_) => 16 + 2 * self.corners(),
        }
    }

    /// Whether an exact shape holds a point, edges included. `None` for an approximate one.
    pub(crate) fn contains(&self, point: Point) -> Result<Option<bool>> {
        let inside = |rect: &Rect| (rect.min.x..=rect.max.x).contains(&point.x) && (rect.min.y..=rect.max.y).contains(&point.y);
        Ok(match self {
            Self::Box(rect) => Some(inside(rect)),
            Self::Anchor(at) => Some(*at == point),
            Self::Strips(strips) => Some(strips.iter().any(inside)),
            Self::Polygon(polygon) => Some(polygon.contains(point)?),
            Self::RoughPolygon(_) | Self::RoughWire(_) => None,
        })
    }
}

/// The box around some points.
pub(crate) fn around(points: impl Iterator<Item = Point>) -> Option<Rect> {
    points.fold(None, |bounds: Option<Rect>, point| {
        let Rect { min, max } = bounds.unwrap_or(Rect { min: point, max: point });
        Some(Rect { min: Point { x: min.x.min(point.x), y: min.y.min(point.y) }, max: Point { x: max.x.max(point.x), y: max.y.max(point.y) } })
    })
}

/// Why a shape is drawn approximately, for a shape that is.
pub(crate) fn rough_reason(geometry: &Geometry) -> &'static str {
    let Geometry::Path(path) = geometry else {
        return "the outline touches or crosses itself, or encloses no area";
    };
    let points = distinct(path);
    if points.len() < 2 {
        "the wire has no length"
    } else if path.width == 0 {
        "the wire has no width"
    } else if path.end == PathEnd::Round {
        "the wire has round ends"
    } else if matches!(path.end, PathEnd::Extended { begin, end } if begin < 0 || end < 0) {
        "the wire has a negative end extension"
    } else if points.windows(2).any(|pair| pair[0].x != pair[1].x && pair[0].y != pair[1].y) {
        "the wire has a sloped piece"
    } else if path.width % 2 != 0 {
        "the edges of the wire lie between whole nanometres"
    } else if points.windows(3).any(|turn| reverses(turn[0], turn[1], turn[2])) {
        "the wire goes back over itself"
    } else {
        "a piece of the wire is shorter than its bends"
    }
}

fn distinct(path: &Path) -> Vec<Point> {
    let mut points = path.points.clone();
    points.dedup();
    points
}

fn delta(a: Point, b: Point) -> [i128; 2] {
    [i128::from(b.x) - i128::from(a.x), i128::from(b.y) - i128::from(a.y)]
}

/// Whether the way from `b` on is back towards `a`.
fn reverses(a: Point, b: Point, c: Point) -> bool {
    let ([ax, ay], [bx, by]) = (delta(a, b), delta(b, c));
    // Each product is below 2^128 in size, and comparing them needs no difference.
    parallel([ax, ay], [bx, by]) && (ax.signum() != bx.signum() || ay.signum() != by.signum())
}

/// Whether two directions, each with sides below 2^64, are parallel.
fn parallel(a: [i128; 2], b: [i128; 2]) -> bool {
    let product = |a: i128, b: i128| (a.signum() * b.signum(), a.unsigned_abs() * b.unsigned_abs());
    product(a[0], b[1]) == product(a[1], b[0])
}

/// The corner at an offset from a point.
fn corner(at: Point, offset: [i128; 2]) -> Result<Point> {
    let coord = |value: Coord, offset: i128| Coord::try_from(i128::from(value) + offset).map_err(|_| Refusal::overflow(WHAT));
    Ok(Point { x: coord(at.x, offset[0])?, y: coord(at.y, offset[1])? })
}

/// Rounds half a width to the nearest nanometre, halves up.
fn half(width: Coord) -> i128 {
    (i128::from(width) + 1).div_euclid(2)
}

/// A four-cornered piece for each straight piece of the centreline, with its corners at the nearest
/// nanometre, and an upright square at each bend. Half-width and round ends are longer by half the width.
/// A wire without length is one square.
///
/// The corners of a sloped piece come from floating point. They are off by more than the rounding only
/// for a width or an end above 2^50 nm.
fn rough_wire(path: &Path) -> Result<Vec<[Point; 4]>> {
    if path.width < 0 {
        return Err(Refusal::invalid(WHAT, "the wire has a negative width"));
    }
    let points = distinct(path);
    let reach = half(path.width);
    let square = |at: Point| -> Result<[Point; 4]> {
        Ok([corner(at, [-reach, -reach])?, corner(at, [reach, -reach])?, corner(at, [reach, reach])?, corner(at, [-reach, reach])?])
    };
    match points[..] {
        [] => return Err(Refusal::invalid(WHAT, "a wire without points")),
        [at] => return Ok(vec![square(at)?]),
        _ => {}
    }
    // Twice the length of each end, so that half of an odd width is a whole number.
    let doubled = |end: Coord| 2 * i128::from(end.max(0));
    let (begin, end) = match path.end {
        PathEnd::Flush => (0, 0),
        PathEnd::HalfWidth | PathEnd::Round => (path.width.into(), path.width.into()),
        PathEnd::Extended { begin, end } => (doubled(begin), doubled(end)),
    };
    let mut pieces = Vec::with_capacity(2 * points.len());
    for (index, pair) in points.windows(2).enumerate() {
        let (from, to) = (pair[0], pair[1]);
        let direction = delta(from, to);
        if index > 0 && path.width > 0 {
            let before = delta(points[index - 1], from);
            let straight = parallel(before, direction) && !reverses(points[index - 1], from, to);
            if !straight {
                pieces.push(square(from)?);
            }
        }
        let begin = if index == 0 { begin } else { 0 };
        let end = if index + 2 == points.len() { end } else { 0 };
        let across = |along: i128, side: i128| offset(direction, along, side * i128::from(path.width));
        pieces.push([corner(from, across(-begin, 1))?, corner(from, across(-begin, -1))?, corner(to, across(end, -1))?, corner(to, across(end, 1))?]);
    }
    Ok(pieces)
}

/// The offset along a direction and to the left of it, both given doubled, to the nearest nanometre with halves
/// away from zero.
fn offset([dx, dy]: [i128; 2], along: i128, left: i128) -> [i128; 2] {
    let half = |doubled: i128| doubled.signum() * ((doubled.abs() + 1) / 2);
    if dy == 0 {
        return [half(along * dx.signum()), half(left * dx.signum())];
    }
    if dx == 0 {
        return [half(-left * dy.signum()), half(along * dy.signum())];
    }
    let (dx, dy, along, left) = (dx as f64, dy as f64, along as f64 / 2.0, left as f64 / 2.0);
    let length = (dx * dx + dy * dy).sqrt();
    // The conversion back saturates, and is then outside the coordinate range.
    [(along * dx - left * dy) / length, (along * dy + left * dx) / length].map(|value| value.round() as i128)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn p(x: Coord, y: Coord) -> Point {
        Point { x, y }
    }

    fn wire(points: &[(Coord, Coord)], width: Coord, end: PathEnd) -> Geometry {
        Geometry::Path(Path { points: points.iter().map(|&(x, y)| p(x, y)).collect(), width, end })
    }

    fn rough(geometry: &Geometry) -> Result<Vec<Vec<(Coord, Coord)>>> {
        match Outline::of(geometry)? {
            Outline::RoughWire(pieces) => Ok(pieces.iter().map(|piece| piece.iter().map(|point| (point.x, point.y)).collect()).collect()),
            other => Err(Refusal::invalid("test", format!("{other:?}"))),
        }
    }

    #[test]
    fn a_sloped_wire_has_its_corners_at_the_nearest_nanometre() -> Result<()> {
        assert_eq!(rough(&wire(&[(0, 0), (30, 40)], 10, PathEnd::Flush))?, [[(-4, 3), (4, -3), (34, 37), (26, 43)]]);
        let round = rough(&wire(&[(0, 0), (30, 40)], 10, PathEnd::Round))?;
        assert_eq!(round, [[(-7, -1), (1, -7), (37, 41), (29, 47)]], "longer by half the width");
        assert_eq!(round, rough(&wire(&[(0, 0), (30, 40)], 10, PathEnd::HalfWidth))?);
        assert_eq!(rough(&wire(&[(0, 0), (30, 40)], 10, PathEnd::Extended { begin: -9, end: 5 }))?, [[(-4, 3), (4, -3), (37, 41), (29, 47)]]);
        Ok(())
    }

    #[test]
    fn an_upright_wire_has_whole_corners_at_any_size() -> Result<()> {
        assert_eq!(rough(&wire(&[(0, 0), (10, 0)], 3, PathEnd::HalfWidth))?, [[(-2, 2), (-2, -2), (12, -2), (12, 2)]]);
        assert_eq!(rough(&wire(&[(0, 10), (0, 0)], 3, PathEnd::Extended { begin: 7, end: 0 }))?, [[(2, 17), (-2, 17), (-2, 0), (2, 0)]]);
        let far = 1 << 62;
        assert_eq!(rough(&wire(&[(0, 0), (1, 0)], Coord::MAX, PathEnd::Flush))?, [[(0, far), (0, -far), (1, -far), (1, far)]]);
        assert_eq!(rough(&wire(&[(0, Coord::MAX), (1, Coord::MAX)], 3, PathEnd::Flush)), Err(Refusal::overflow(WHAT)));
        Ok(())
    }

    #[test]
    fn bends_have_a_square_and_straight_points_do_not() -> Result<()> {
        let bent = rough(&wire(&[(0, 0), (5, 0), (10, 0), (20, 10)], 4, PathEnd::Flush))?;
        assert_eq!(bent.len(), 4);
        assert_eq!(bent[2], [(8, -2), (12, -2), (12, 2), (8, 2)]);
        assert_eq!(rough(&wire(&[(0, 0), (9, 0), (4, 0)], 4, PathEnd::Flush))?.len(), 3, "a reversal is a bend");
        assert_eq!(rough(&wire(&[(3, 3), (3, 3)], 4, PathEnd::Flush))?, [[(1, 1), (5, 1), (5, 5), (1, 5)]]);
        assert_eq!(rough(&wire(&[(0, 0), (9, 5), (4, 8)], 0, PathEnd::Flush))?, [[(0, 0), (0, 0), (9, 5), (9, 5)], [(9, 5), (9, 5), (4, 8), (4, 8)]]);
        Ok(())
    }

    #[test]
    fn each_reason_is_named() -> Result<()> {
        use PathEnd::{Extended, Flush, Round};
        let polygon = |points: &[(Coord, Coord)]| Geometry::Polygon(Polygon { points: points.iter().map(|&(x, y)| p(x, y)).collect() });
        for (geometry, reason) in [
            (wire(&[(0, 0)], 4, Flush), "no length"),
            (wire(&[(0, 0), (9, 0)], 0, Flush), "no width"),
            (wire(&[(0, 0), (9, 0)], 4, Round), "round ends"),
            (wire(&[(0, 0), (9, 0)], 4, Extended { begin: 0, end: -1 }), "negative"),
            (wire(&[(0, 0), (9, 2)], 4, Flush), "sloped"),
            (wire(&[(0, 0), (9, 0)], 3, Flush), "between whole"),
            (wire(&[(0, 0), (9, 0), (3, 0)], 4, Flush), "back over"),
            (wire(&[(0, 0), (9, 0), (9, 1), (20, 1), (20, 2), (0, 2)], 4, Flush), "shorter"),
            (polygon(&[(0, 0), (9, 9), (9, 0), (0, 9)]), "crosses itself"),
            (polygon(&[(0, 0), (9, 9), (3, 3)]), "no area"),
        ] {
            let outline = Outline::of(&geometry)?;
            assert_eq!(outline.detail(), Detail::Approximate, "{geometry:?}");
            assert_eq!(outline.contains(p(0, 0))?, None);
            assert!(rough_reason(&geometry).contains(reason), "{geometry:?}: {}", rough_reason(&geometry));
        }
        Ok(())
    }

    #[test]
    fn exact_shapes_know_their_points() -> Result<()> {
        let bent = wire(&[(0, 0), (10, 0), (10, 8)], 4, PathEnd::Flush);
        let outline = Outline::of(&bent)?;
        assert_eq!(outline.cover()?, Cover { bounds: Rect { min: p(0, -2), max: p(12, 8) }, detail: Detail::Exact });
        assert_eq!((outline.contains(p(12, 8))?, outline.contains(p(0, 8))?), (Some(true), Some(false)));
        let straight = wire(&[(0, 0), (4, 0), (10, 0)], 4, PathEnd::HalfWidth);
        assert_eq!(Outline::of(&straight)?.cover()?, Cover { bounds: Rect { min: p(-2, -2), max: p(12, 2) }, detail: Detail::Box });
        let triangle = Geometry::Polygon(Polygon { points: vec![p(0, 0), p(20, 0), p(0, 20)] });
        let outline = Outline::of(&triangle)?;
        assert_eq!((outline.contains(p(10, 10))?, outline.contains(p(11, 10))?), (Some(true), Some(false)));
        let label = Geometry::Label { at: p(3, 4), text: "a".into() };
        assert_eq!(Outline::of(&label)?.contains(p(3, 4))?, Some(true));
        Ok(())
    }
}
