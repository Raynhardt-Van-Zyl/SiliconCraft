//! How much one file may hold, counted before any memory is used for it.

use siliconcraft_database::Geometry;

/// The limits of one file. The writer keeps to them too, so that a file it writes can be read.
#[derive(Debug, Clone, Copy)]
pub(super) struct Limits {
    pub(super) text: u64,
    /// Macros, pins and sites.
    pub(super) names: u64,
    /// The bytes of these names and of the `FOREIGN` names.
    pub(super) name_bytes: u64,
    pub(super) shapes: u64,
    /// The points of polygons and paths.
    pub(super) points: u64,
    /// Shapes and points that `ITERATE` makes. A line of text can ask for any number of them.
    pub(super) iterated: u64,
}

pub(super) const LIMITS: Limits =
    Limits { text: 512 << 20, names: 1 << 21, name_bytes: 1 << 26, shapes: 1 << 22, points: 1 << 24, iterated: 1 << 20 };

pub(super) struct Budget {
    limits: Limits,
    names: u64,
    name_bytes: u64,
    shapes: u64,
    points: u64,
    iterated: u64,
}

/// Add to a total, or say which limit that would pass.
fn take(total: &mut u64, more: u128, limit: u64, what: &str) -> Result<(), String> {
    let sum = u128::from(*total) + more;
    *total =
        u64::try_from(sum).ok().filter(|&sum| sum <= limit).ok_or_else(|| format!("the file has more than {limit} {what}, which is the limit"))?;
    Ok(())
}

impl Budget {
    pub(super) fn new(limits: Limits) -> Self {
        Self { limits, names: 0, name_bytes: 0, shapes: 0, points: 0, iterated: 0 }
    }

    /// Count a macro, pin or site.
    pub(super) fn name(&mut self, name: &str) -> Result<(), String> {
        take(&mut self.names, 1, self.limits.names, "macros, pins and sites")?;
        self.name_bytes(name)
    }

    pub(super) fn name_bytes(&mut self, name: &str) -> Result<(), String> {
        take(&mut self.name_bytes, name.len() as u128, self.limits.name_bytes, "bytes of names")
    }

    /// Count the shapes of one statement, before they are copied.
    pub(super) fn shapes(&mut self, pieces: &[Geometry], copies: Option<u128>) -> Result<(), String> {
        let shapes = pieces.len() as u128;
        let points: u128 = pieces.iter().map(|piece| point_count(piece) as u128).sum();
        // At most 2^64 copies of a statement that has at most some thousand points.
        if let Some(copies) = copies {
            take(&mut self.iterated, copies * (shapes + points), self.limits.iterated, "shapes and points made by ITERATE")?;
        }
        let copies = copies.unwrap_or(1);
        take(&mut self.shapes, copies * shapes, self.limits.shapes, "shapes")?;
        take(&mut self.points, copies * points, self.limits.points, "points of polygons and paths")
    }
}

/// The points of a polygon or path. The corners of a rectangle are part of the shape itself.
fn point_count(geometry: &Geometry) -> usize {
    match geometry {
        Geometry::Rect(_) | Geometry::Label { .. } => 0,
        Geometry::Polygon(polygon) => polygon.points.len(),
        Geometry::Path(path) => path.points.len(),
    }
}
