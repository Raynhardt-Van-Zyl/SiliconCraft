//! The corners of the `TRAPEZOID` and `CTRAPEZOID` records, relative to the lower left corner of the box around them.

use super::Vector;

/// Why numbers do not describe a figure.
type Reason = &'static str;

/// A trapezoid in a box of the given size. The draft names its corners: the side from P to Q lies on the top of the
/// box and the one from R to S on the bottom, or on the left and on the right if the trapezoid is `upright`. P is
/// further along its side than R by `delta_a`, and Q further than S by `delta_b`.
pub(super) fn trapezoid(upright: bool, width: i128, height: i128, delta_a: i128, delta_b: i128) -> Result<Vec<Vector>, Reason> {
    let length = if upright { height } else { width };
    let (p, r) = (delta_a.max(0), (-delta_a).max(0));
    let (q, s) = (length - (-delta_b).max(0), length - delta_b.max(0));
    if p > q || r > s {
        return Err("slopes that do not fit in the box or that cross in it");
    }
    let corners = if upright { [(0, p), (width, r), (width, s), (0, q)] } else { [(r, 0), (s, 0), (q, height), (p, height)] };
    Ok(corners.map(|(x, y)| Vector { x, y }).to_vec())
}

/// Which of the two sizes of a box a `CTRAPEZOID` type uses. The other one follows from it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Sizes {
    Both,
    Width,
    Height,
}

/// `None` for types that are not defined.
pub(super) fn sizes(kind: u64) -> Option<Sizes> {
    match kind {
        0..=15 | 24 => Some(Sizes::Both),
        16..=19 | 22 | 23 | 25 => Some(Sizes::Width),
        20 | 21 => Some(Sizes::Height),
        _ => None,
    }
}

/// The corners of a `CTRAPEZOID` of a defined type. If the type has only one size, both arguments are that size.
pub(super) fn compact_trapezoid(kind: u64, w: i128, h: i128) -> Result<Vec<Vector>, Reason> {
    let fits = match kind {
        0..=3 => w >= h,
        4..=7 => w >= 2 * h,
        8..=11 => h >= w,
        12..=15 => h >= 2 * w,
        _ => true,
    };
    if !fits {
        return Err("a box that is too short for the slopes of its type");
    }
    let corners: &[(i128, i128)] = &match kind {
        0 => [(0, 0), (w, 0), (w - h, h), (0, h)],
        1 => [(0, 0), (w - h, 0), (w, h), (0, h)],
        2 => [(0, 0), (w, 0), (w, h), (h, h)],
        3 => [(h, 0), (w, 0), (w, h), (0, h)],
        4 => [(0, 0), (w, 0), (w - h, h), (h, h)],
        5 => [(h, 0), (w - h, 0), (w, h), (0, h)],
        6 => [(0, 0), (w - h, 0), (w, h), (h, h)],
        7 => [(h, 0), (w, 0), (w - h, h), (0, h)],
        8 => [(0, 0), (w, 0), (w, h - w), (0, h)],
        9 => [(0, 0), (w, 0), (w, h), (0, h - w)],
        10 => [(0, 0), (w, w), (w, h), (0, h)],
        11 => [(w, 0), (w, h), (0, h), (0, w)],
        12 => [(0, 0), (w, w), (w, h - w), (0, h)],
        13 => [(w, 0), (w, h), (0, h - w), (0, w)],
        14 => [(0, 0), (w, w), (w, h), (0, h - w)],
        15 => [(w, 0), (w, h - w), (0, h), (0, w)],
        // The triangles have one corner twice here.
        16 => [(0, 0), (w, 0), (0, w), (0, w)],
        17 => [(0, 0), (w, w), (0, w), (0, w)],
        18 => [(0, 0), (w, 0), (w, w), (w, w)],
        19 => [(w, 0), (w, w), (0, w), (0, w)],
        20 => [(0, 0), (2 * h, 0), (h, h), (h, h)],
        21 => [(h, 0), (2 * h, h), (0, h), (0, h)],
        22 => [(0, 0), (w, w), (0, 2 * w), (0, 2 * w)],
        23 => [(w, 0), (w, 2 * w), (0, w), (0, w)],
        _ => [(0, 0), (w, 0), (w, h), (0, h)],
    };
    Ok(corners.iter().map(|&(x, y)| Vector { x, y }).collect())
}

#[cfg(test)]
mod tests;
