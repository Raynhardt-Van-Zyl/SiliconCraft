//! What a check reports, how much work it may do, and how markers become places.

use std::collections::BTreeMap;

use siliconcraft_geometry::{Coord, Point, Rect, Region};

use crate::index::Index;
use crate::{Refusal, Result};

#[cfg(test)]
mod tests;

/// Most markers listed for one rule. Past it the rule is named in
/// [`DrcReport::truncated`](crate::DrcReport::truncated).
pub const MAX_MARKERS: usize = 10_000;

/// Most rectangles all inputs of one check may have together.
pub(crate) const MAX_RECTANGLES: usize = 1 << 20;

/// Most steps one check may take: places where a layer starts or ends along the sweep, plus nodes and
/// shapes that the index looks at near a corner. An ordinary layout takes about a hundred per corner, so this
/// leaves room for a check of the most rectangles.
const MAX_STEPS: usize = 1 << 30;

/// How a place breaks its rule.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Fault {
    /// The smallest distance in this place, as its extent in x and y. One of them is 0 between
    /// parallel edges, and both are 0 at a contact.
    Distance { dx: Coord, dy: Coord },
    /// Two layers that must be apart share this area.
    Overlap,
    /// This area of the inner layer has no outer layer on it.
    Outside,
    /// The layer ends on the other layer instead of crossing it.
    Ends,
}

impl Fault {
    fn kind(self) -> u8 {
        match self {
            Self::Distance { .. } => 0,
            Self::Overlap => 1,
            Self::Outside => 2,
            Self::Ends => 3,
        }
    }

    /// Orders distances from the smallest. Both extents are below a limit that is a [`Coord`], so the
    /// squares add up to less than 2^127.
    fn measure(self) -> (i128, Coord, Coord) {
        match self {
            Self::Distance { dx, dy } => (i128::from(dx) * i128::from(dx) + i128::from(dy) * i128::from(dy), dx, dy),
            _ => (0, 0, 0),
        }
    }
}

/// One separate place where a rule is broken.
///
/// Every marker has a positive area. They are sorted by bottom, left, top and right, without repeats,
/// and markers of a distance may overlap. A gap without width or height is drawn 1 nm wider on both
/// sides, so that it can be seen. Markers belong to one place if they overlap or share part of an edge.
/// Markers that only meet at a point, or have another kind of fault, are separate places.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Place {
    pub fault: Fault,
    pub markers: Vec<Rect>,
}

/// The places one check found, sorted by their first marker.
///
/// If `truncated`, there were more markers than the check may list. The listed places are real and
/// there is at least one, but others may be missing, and a listed place may be larger or have a smaller
/// distance than shown.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Findings {
    pub places: Vec<Place>,
    pub truncated: bool,
}

/// Why a check ends before it has looked at everything.
#[derive(Debug)]
pub(crate) enum Stop {
    /// It found more markers than it may list.
    Full,
    Refused(Refusal),
}

/// The result of a part of a check.
pub(crate) type Step<T = ()> = std::result::Result<T, Stop>;

impl From<Refusal> for Stop {
    fn from(refusal: Refusal) -> Self {
        Self::Refused(refusal)
    }
}

/// The markers found so far and the work done for them.
#[derive(Debug)]
pub(crate) struct Search {
    what: &'static str,
    /// Most markers to keep, at least 1.
    cap: usize,
    found: Vec<(Fault, Rect)>,
    steps: usize,
}

impl Search {
    pub(crate) fn new(what: &'static str, cap: usize) -> Self {
        Self { what, cap: cap.max(1), found: Vec::new(), steps: 0 }
    }

    /// Run a check of at most [`MAX_RECTANGLES`] and group what it found.
    pub(crate) fn run(what: &'static str, cap: usize, inputs: &[&Region], check: impl FnOnce(&mut Self) -> Step) -> Result<Findings> {
        refuse_above_limit(what, inputs)?;
        let mut search = Self::new(what, cap);
        let outcome = check(&mut search);
        search.finish(outcome)
    }

    pub(crate) fn finish(self, outcome: Step) -> Result<Findings> {
        let truncated = match outcome {
            Ok(()) => false,
            Err(Stop::Full) => true,
            Err(Stop::Refused(refusal)) => return Err(refusal),
        };
        Ok(Findings { places: group(self.found), truncated })
    }

    pub(crate) fn what(&self) -> &'static str {
        self.what
    }

    #[cfg(test)]
    pub(crate) fn steps(&self) -> usize {
        self.steps
    }

    /// Count work, and refuse once it passes the limit.
    pub(crate) fn step(&mut self, count: usize) -> Result<()> {
        self.steps = self.steps.saturating_add(count);
        if self.steps > MAX_STEPS {
            let reason = format!("it takes more than the limit of {MAX_STEPS} steps, because too many shapes cross or lie close together");
            return Err(Refusal::unsupported(self.what, reason));
        }
        Ok(())
    }

    /// Record one marker. A marker without width or height is widened by 1 nm on both sides, as far
    /// as the coordinate range goes.
    pub(crate) fn found(&mut self, fault: Fault, marker: Rect) -> Step {
        if self.found.len() == self.cap {
            return Err(Stop::Full);
        }
        let widen = |low: Coord, high: Coord| if low == high { (low.saturating_sub(1), high.saturating_add(1)) } else { (low, high) };
        let ((left, right), (bottom, top)) = (widen(marker.min.x, marker.max.x), widen(marker.min.y, marker.max.y));
        self.found.push((fault, Rect { min: Point { x: left, y: bottom }, max: Point { x: right, y: top } }));
        Ok(())
    }
}

pub(crate) fn refuse_above_limit(what: &'static str, inputs: &[&Region]) -> Result<()> {
    let count = inputs.iter().fold(0usize, |total, region| total.saturating_add(region.rectangles().len()));
    if count > MAX_RECTANGLES {
        let reason = format!("the merged input has {count} rectangles, more than the limit of {MAX_RECTANGLES} for one check");
        return Err(Refusal::unsupported(what, reason));
    }
    Ok(())
}

/// The order of markers in every result.
pub(crate) fn order(rect: &Rect) -> [Coord; 4] {
    [rect.min.y, rect.min.x, rect.max.y, rect.max.x]
}

/// Whether two rectangles with positive area share area or part of an edge.
fn joined(a: &Rect, b: &Rect) -> bool {
    let (left, right) = (a.min.x.max(b.min.x), a.max.x.min(b.max.x));
    let (bottom, top) = (a.min.y.max(b.min.y), a.max.y.min(b.max.y));
    left <= right && bottom <= top && (left < right || bottom < top)
}

fn group(mut found: Vec<(Fault, Rect)>) -> Vec<Place> {
    found.sort_unstable_by_key(|(fault, marker)| (fault.kind(), order(marker), fault.measure()));
    // Of equal markers the one with the smallest distance comes first and stays.
    found.dedup_by_key(|(fault, marker)| (fault.kind(), *marker));

    let index = Index::new(found.iter().map(|&(_, marker)| marker));
    let mut near = Vec::new();
    let mut groups = Groups::new(found.len());
    for (current, (fault, marker)) in found.iter().enumerate() {
        index.near(marker, &mut near);
        for &other in near.iter().filter(|&&other| other > current) {
            let (other_fault, other_marker) = &found[other];
            if fault.kind() == other_fault.kind() && joined(marker, other_marker) {
                groups.join(current, other);
            }
        }
    }

    let mut places: BTreeMap<usize, Place> = BTreeMap::new();
    for (current, (fault, marker)) in found.into_iter().enumerate() {
        let place = places.entry(groups.root(current)).or_insert_with(|| Place { fault, markers: Vec::new() });
        if fault.measure() < place.fault.measure() {
            place.fault = fault;
        }
        place.markers.push(marker);
    }
    let mut places: Vec<_> = places.into_values().collect();
    places.sort_by_key(|place| (place.markers.first().map(order), place.fault));
    places
}

/// Disjoint sets of indices.
pub(crate) struct Groups(Vec<usize>);

impl Groups {
    pub(crate) fn new(count: usize) -> Self {
        Self((0..count).collect())
    }

    /// The smallest index in the same set. Halves the path walked to keep later lookups short.
    pub(crate) fn root(&mut self, mut index: usize) -> usize {
        while self.0[index] != index {
            self.0[index] = self.0[self.0[index]];
            index = self.0[index];
        }
        index
    }

    pub(crate) fn join(&mut self, a: usize, b: usize) {
        let (a, b) = (self.root(a), self.root(b));
        self.0[a.max(b)] = a.min(b);
    }
}
