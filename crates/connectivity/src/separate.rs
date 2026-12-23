//! Cutting conductors where another layer separates them, before any net is traced.

use std::collections::{BTreeMap, BTreeSet};

use siliconcraft_geometry::{Point, Rect, Region, difference};
use siliconcraft_pdk::LayerId;

use crate::expand::{MAX_PATH_STEPS, MAX_PLACED, Placed, about};
use crate::layers::Layer;
use crate::members::merge_visits;
use crate::tree::{Tree, around, overlap};
use crate::{PlacedShape, Refusal, Result, Separation};

/// How much one extraction may cut.
#[derive(Clone, Copy)]
pub(crate) struct Limits {
    /// Pairs of a conductor's rectangle and a rectangle of the merged separating layers over it.
    pub(crate) pairs: usize,
    /// Rectangles visited while cutting, summed over the heights at which one starts or ends. The
    /// limit is a few minutes of work.
    pub(crate) visits: u128,
    /// Rectangles and labels, counted again after cutting.
    pub(crate) placed: u128,
    /// Path steps of the parts, which each name the whole path to their shape.
    pub(crate) steps: u128,
}

pub(crate) const LIMITS: Limits = Limits { pairs: 1 << 22, visits: 1 << 31, placed: MAX_PLACED, steps: MAX_PATH_STEPS };

/// The separating layers of each conductor. A layer that extraction does not place cannot separate.
fn by_conductor(what: &'static str, layers: &BTreeMap<LayerId, Layer>, separations: &[Separation]) -> Result<BTreeMap<LayerId, BTreeSet<LayerId>>> {
    let mut separating: BTreeMap<_, BTreeSet<_>> = BTreeMap::new();
    for &Separation { conductor, by } in separations {
        let refuse = |reason: &str| Err(Refusal::invalid(what, format!("layer {} cannot separate layer {}: {reason}", by.0, conductor.0)));
        if conductor == by {
            return refuse("they are the same layer");
        }
        match layers.get(&conductor) {
            Some(layer) if layer.conducting && !layer.is_cut() => {}
            Some(layer) if layer.conducting => return refuse("the separated layer also holds the cuts of a via"),
            _ => return refuse("the separated layer does not conduct"),
        }
        if !layers.get(&by).is_some_and(|layer| layer.conducting || layer.is_cut()) {
            return refuse("the separating layer neither conducts nor holds the cuts of a via, so its shapes are not read");
        }
        separating.entry(conductor).or_default().insert(by);
    }
    Ok(separating)
}

/// The merged rectangles that separate one conductor, and an index of them.
struct Cutter {
    rectangles: Vec<Rect>,
    index: Tree,
}

impl Cutter {
    /// The numbered rectangles, each of which overlaps one of `pieces`, clipped to the box around
    /// the pieces. Their ends outside it would add heights to visit and cut nothing.
    fn over(&self, numbers: &[usize], pieces: &[Rect]) -> Vec<Rect> {
        let Some(bounds) = around(pieces.iter().copied()) else {
            return Vec::new();
        };
        let clip = |rect: &Rect| Rect {
            min: Point { x: rect.min.x.max(bounds.min.x), y: rect.min.y.max(bounds.min.y) },
            max: Point { x: rect.max.x.min(bounds.max.x), y: rect.max.y.min(bounds.max.y) },
        };
        numbers.iter().map(|&number| clip(&self.rectangles[number])).collect()
    }
}

/// Replace each shape on a separated conductor by its edge-connected parts outside the shapes that
/// separate it. The parts follow each other in place of the shape, so the order by path and shape
/// stays. Return the shapes with no part left as well.
///
/// Every shape is cut by what was placed, whether or not another separation cuts that in turn. All
/// overlaps are counted before the first shape is cut: a few thousand equal plates under as many
/// gates are millions of parts.
pub(crate) fn cut(
    what: &'static str,
    placed: Placed,
    layers: &BTreeMap<LayerId, Layer>,
    separations: &[Separation],
    limits: Limits,
) -> Result<(Placed, Vec<PlacedShape>)> {
    let separating = by_conductor(what, layers, separations)?;
    if separating.is_empty() {
        return Ok((placed, Vec::new()));
    }
    let pieces_of = |node: usize| &placed.pieces[placed.starts[node]..placed.starts[node + 1]];
    let mut cutters = BTreeMap::new();
    for (&conductor, by) in &separating {
        let on = placed.shapes.iter().enumerate().filter(|(_, shape)| by.contains(&shape.layer));
        let merged = Region::from_rectangles(on.flat_map(|(node, _)| pieces_of(node)).copied().collect());
        let merged = merged.map_err(|refusal| about(what, format_args!("the shapes that separate layer {}", conductor.0), refusal))?;
        let rectangles = merged.rectangles().to_vec();
        let index = Tree::new(rectangles.iter().enumerate().map(|(number, &rect)| (rect, number)).collect());
        cutters.insert(conductor, Cutter { rectangles, index });
    }

    // The separating rectangles over each shape, one shape after the other, clipped to its bounds.
    let mut over = Vec::new();
    let mut ends = Vec::with_capacity(placed.shapes.len());
    let mut visits = 0u128;
    for (node, shape) in placed.shapes.iter().enumerate() {
        if let Some(cutter) = cutters.get(&shape.layer) {
            let start = over.len();
            for piece in pieces_of(node) {
                cutter.index.list(|rect| overlap(piece, rect), limits.pairs, &mut over);
            }
            if over.len() > limits.pairs {
                let reason = format!(
                    "the conductors to separate have at least {} overlaps with the merged shapes that separate them, more than the limit of {}",
                    over.len(),
                    limits.pairs
                );
                return Err(Refusal::unsupported(what, reason));
            }
            if over.len() > start {
                let mut both = cutter.over(&over[start..], pieces_of(node));
                both.extend_from_slice(pieces_of(node));
                visits = visits.saturating_add(merge_visits(&both));
            }
        }
        ends.push(over.len());
    }
    if visits > limits.visits {
        let reason = format!("cutting the separated conductors takes {visits} visits to rectangles, more than the limit of {}", limits.visits);
        return Err(Refusal::unsupported(what, reason));
    }

    let mut out = Placed { starts: vec![0], ..Placed::default() };
    let mut covered = Vec::new();
    let (mut rectangles, mut steps) = (placed.rectangles, placed.steps);
    let mut start = 0;
    for (node, shape) in placed.shapes.iter().enumerate() {
        let mut cuts = over[start..ends[node]].to_vec();
        start = ends[node];
        let pieces = pieces_of(node);
        let Some(cutter) = cutters.get(&shape.layer).filter(|_| !cuts.is_empty()) else {
            out.pieces.extend_from_slice(pieces);
            out.starts.push(out.pieces.len());
            out.shapes.push(shape.clone());
            continue;
        };
        // One separating rectangle can lie over several pieces of the shape.
        cuts.sort_unstable();
        cuts.dedup();
        let away = Region::from_rectangles(cutter.over(&cuts, pieces));
        let left = away.and_then(|away| difference(&Region::from_rectangles(pieces.to_vec())?, &away));
        let left =
            left.map_err(|refusal| about(what, format_args!("what is left of shape {} on layer {}", shape.shape.0, shape.layer.0), refusal))?;
        // A separated layer holds no cuts, so each of its rectangles counted once.
        rectangles = rectangles.saturating_sub(pieces.len() as u128) + left.rectangles().len() as u128;
        if rectangles > limits.placed {
            let reason =
                format!("cutting the conductors gives at least {rectangles} rectangles and labels, more than the limit of {}", limits.placed);
            return Err(Refusal::unsupported(what, reason));
        }
        let parts = left.islands();
        steps += (shape.path.len() * parts.len().saturating_sub(1)) as u128;
        if steps > limits.steps {
            let reason = format!("the paths to the parts of the cut conductors have at least {steps} steps, more than the limit of {}", limits.steps);
            return Err(Refusal::unsupported(what, reason));
        }
        if parts.is_empty() {
            covered.push(shape.clone());
        }
        for part in parts {
            out.pieces.extend_from_slice(part.rectangles());
            out.starts.push(out.pieces.len());
            out.shapes.push(shape.clone());
        }
    }
    Ok((Placed { labels: placed.labels, without_area: placed.without_area, rectangles, steps, ..out }, covered))
}
