//! How often closed contours wind around each area, by cutting the plane into slabs at every height where
//! something starts, ends or crosses. It works with fractions and looks at every pair of lines, and shares
//! nothing with the code it checks.

use std::cmp::Ordering;
use std::collections::BTreeSet;

use crate::Point;

/// A fraction in lowest terms with a positive denominator.
#[derive(Clone, Copy, PartialEq, Eq)]
struct Fraction(i128, i128);

impl Fraction {
    fn new(above: i128, below: i128) -> Self {
        let (mut a, mut b) = (above.abs(), below.abs());
        while b != 0 {
            (a, b) = (b, a % b);
        }
        let sign = below.signum() * a;
        Self(above / sign, below / sign)
    }
}

impl PartialOrd for Fraction {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

impl Ord for Fraction {
    fn cmp(&self, other: &Self) -> Ordering {
        (self.0 * other.1).cmp(&(other.0 * self.1))
    }
}

struct Line {
    from: [i128; 2],
    run: i128,
    rise: i128,
    set: usize,
}

impl Line {
    /// The height at which two lines meet in one point, between their ends.
    fn meets(&self, other: &Line) -> Option<Fraction> {
        let scale = self.run * other.rise - self.rise * other.run;
        let (x, y) = (other.from[0] - self.from[0], other.from[1] - self.from[1]);
        let (along, along_other) = (x * other.rise - y * other.run, x * self.rise - y * self.run);
        let within = |along: i128| (0..=scale.abs()).contains(&(along * scale.signum()));
        (scale != 0 && within(along) && within(along_other)).then(|| Fraction::new(self.from[1] * scale + self.rise * along, scale))
    }

    fn at(&self, height: Fraction) -> Option<Fraction> {
        let (low, high) = (self.from[1].min(self.from[1] + self.rise), self.from[1].max(self.from[1] + self.rise));
        let inside = low * height.1 < height.0 && height.0 < high * height.1;
        inside.then(|| Fraction::new(self.from[0] * self.rise * height.1 + (height.0 - self.from[1] * height.1) * self.run, self.rise * height.1))
    }
}

/// For each area that the contours of all sets together divide the plane into, how often those of each
/// set wind around it. Equal answers are listed once.
pub(super) fn windings<const SETS: usize>(sets: &[Vec<Vec<Point>>; SETS]) -> BTreeSet<[i64; SETS]> {
    let mut lines = Vec::new();
    for (set, contours) in sets.iter().enumerate() {
        for contour in contours {
            for (a, b) in contour.iter().zip(contour.iter().cycle().skip(1)) {
                let (from, to) = ([a.x.into(), a.y.into()], [i128::from(b.x), i128::from(b.y)]);
                lines.push(Line { from, run: to[0] - from[0], rise: to[1] - from[1], set });
            }
        }
    }
    let mut levels: BTreeSet<Fraction> = lines.iter().map(|line| Fraction(line.from[1], 1)).collect();
    for (index, line) in lines.iter().enumerate() {
        levels.extend(lines[index + 1..].iter().filter_map(|other| line.meets(other)));
    }
    let levels: Vec<_> = levels.into_iter().collect();
    let mut found = BTreeSet::from([[0; SETS]]);
    for pair in levels.windows(2) {
        let middle = Fraction::new(pair[0].0 * pair[1].1 + pair[1].0 * pair[0].1, 2 * pair[0].1 * pair[1].1);
        let mut crossings: Vec<_> = lines.iter().filter_map(|line| Some((line.at(middle)?, line))).collect();
        crossings.sort_by_key(|&(x, _)| x);
        let mut winding = [0; SETS];
        for here in crossings.chunk_by(|a, b| a.0 == b.0) {
            for (_, line) in here {
                winding[line.set] -= line.rise.signum() as i64;
            }
            found.insert(winding);
        }
    }
    found
}

/// Whether two lines of a contour cross between its points, apart from lines that it runs along as often
/// one way as the other.
pub(super) fn crosses_itself(contour: &[Point]) -> bool {
    type Ends = (Point, Point);
    let lines: Vec<Ends> = contour.iter().copied().zip(contour.iter().copied().cycle().skip(1)).filter(|(a, b)| a != b).collect();
    let side = |(a, b): Ends, point: Point| (b.x - a.x) * (point.y - a.y) - (b.y - a.y) * (point.x - a.x);
    let separates = |line: Ends, other: Ends| side(line, other.0).signum() * side(line, other.1).signum() < 0;
    let on_one_line = |line: Ends, other: Ends| side(line, other.0) == 0 && side(line, other.1) == 0;
    // Whether the contour runs along `line` more often one way than the other where it meets `cut`, and
    // has no point there.
    let passes = |line: Ends, cut: Ends| {
        let along = lines.iter().filter(|&&other| on_one_line(line, other));
        let net: i64 = along.clone().filter(|&&other| separates(cut, other)).map(|&other| side(cut, other.1).signum()).sum();
        net != 0 && along.clone().all(|&other| side(cut, other.0) != 0 && side(cut, other.1) != 0)
    };
    lines.iter().any(|&a| lines.iter().any(|&b| separates(a, b) && separates(b, a) && passes(a, b) && passes(b, a)))
}
