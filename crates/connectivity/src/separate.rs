//! Cutting conductors where another layer separates them, before any net is traced.

use std::collections::{BTreeMap, BTreeSet};

use siliconcraft_database::Database;
use siliconcraft_geometry::{PartIn, Point, Rect, Region, Slab, difference};
use siliconcraft_pdk::LayerId;

use crate::expand::{MAX_PATH_STEPS, MAX_PLACED, Placed, about};
use crate::layers::Layer;
use crate::slopes::{Budget, MAX_FRUITLESS, Query, SlabTree, cell_of};
use crate::tree::{Tree, around, overlap};
use crate::{PlacedShape, Refusal, Result, Separation};

/// How much one extraction may cut and look up.
#[derive(Clone, Copy)]
pub(crate) struct Limits {
    /// Pairs of a conductor's rectangle and a rectangle of the merged separating layers over it, or a sloped piece of
    /// one of their shapes.
    pub(crate) pairs: usize,
    /// Rectangles and labels, counted again after cutting.
    pub(crate) placed: u128,
    /// Path steps of the parts, which each name the whole path to their shape.
    pub(crate) steps: u128,
    /// Lookups of a conductor under a pin, for all pins together.
    pub(crate) lookups: u64,
    /// Comparisons with sloped shapes that find no contact.
    pub(crate) fruitless: u64,
}

pub(crate) const LIMITS: Limits = Limits { pairs: 1 << 22, placed: MAX_PLACED, steps: MAX_PATH_STEPS, lookups: 1 << 24, fruitless: MAX_FRUITLESS };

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
            return refuse("the separating layer neither conducts nor holds the cuts of a via");
        }
        separating.entry(conductor).or_default().insert(by);
    }
    Ok(separating)
}

/// The merged rectangles that separate one conductor and the slabs that do, each with an index of them.
struct Cutter {
    rectangles: Vec<Rect>,
    index: Tree,
    slabs: Option<SlabTree>,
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

/// Add what each separating slab has of one rectangle of a conductor, and stop once there are more than `most`. A slab that
/// has something else than a rectangle of it is refused with the edge that makes it so.
#[allow(clippy::too_many_arguments)] // One loop body of `cut`.
fn list_parts(
    what: &'static str,
    database: &Database,
    placed: &Placed,
    node: usize,
    piece: &Rect,
    slabs: &SlabTree,
    most: usize,
    budget: &Budget,
    parts: &mut Vec<Rect>,
) -> Result<()> {
    let Some(area) = Slab::from_rect(piece) else {
        return Ok(());
    };
    let mut found = Vec::new();
    slabs.list(&placed.slopes, budget, &Query::rect(piece), |slab| slab.overlaps(&area), most, &mut found)?;
    found.sort_unstable();
    for slab in found {
        match placed.slopes.slab(slab).part_in(piece) {
            PartIn::Nothing => {}
            PartIn::Rect(part) => parts.push(part),
            PartIn::Crossed(side) => {
                let ([from, to], Rect { min, max }) = (side.ends(), piece);
                let conductor = &placed.shapes[node];
                let by = placed.slopes.owner(slab).map(|owner| &placed.shapes[owner]);
                let by = by
                    .map_or_else(String::new, |by| format!("shape {} on layer {} in cell {:?}", by.shape.0, by.layer.0, cell_of(database, by.shape)));
                let reason = format!(
                    "{by} separates layer {} with a sloped edge: the edge from ({}, {}) to ({}, {}) runs through the area from ({}, {}) to \
                     ({}, {}) of shape {} in cell {:?}. Only an edge beside the separated conductor may be sloped",
                    conductor.layer.0,
                    from.x,
                    from.y,
                    to.x,
                    to.y,
                    min.x,
                    min.y,
                    max.x,
                    max.y,
                    conductor.shape.0,
                    cell_of(database, conductor.shape),
                );
                return Err(Refusal::unsupported(what, reason));
            }
        }
    }
    Ok(())
}

/// Refuse a separated conductor with a sloped edge, unless nothing that separates it shares area with it.
fn refuse_overlap(what: &'static str, database: &Database, placed: &Placed, node: usize, cutter: &Cutter, budget: &Budget) -> Result<()> {
    let shape = &placed.shapes[node];
    let pieces = placed.pieces[placed.starts[node]..placed.starts[node + 1]].iter().filter_map(Slab::from_rect);
    for slab in pieces.chain(placed.slopes.slabs_of(node).iter().copied()) {
        let overlaps = |rect: &Rect| Slab::from_rect(rect).is_some_and(|other| slab.overlaps(&other));
        let rectangle = budget.watch(shape.layer, overlaps, |condition| cutter.index.find(condition))?;
        let by = match (rectangle, &cutter.slabs) {
            (Some(number), _) => Some(cutter.rectangles[number]),
            (None, Some(slabs)) => {
                let mut found = Vec::new();
                slabs.list(&placed.slopes, budget, &Query::slab(&slab), |other| slab.overlaps(other), 0, &mut found)?;
                found.first().map(|&number| placed.slopes.slab(number).bounds())
            }
            (None, None) => None,
        };
        if let (Some(by), Some(edge)) = (by, placed.slopes.edge_of(node)) {
            let ([from, to], own) = (edge.ends(), slab.bounds());
            let reason = format!(
                "shape {} on layer {} in cell {:?} has a sloped edge from ({}, {}) to ({}, {}), and a separated conductor may have none. \
                 What separates it covers a part of it between ({}, {}) and ({}, {})",
                shape.shape.0,
                shape.layer.0,
                cell_of(database, shape.shape),
                from.x,
                from.y,
                to.x,
                to.y,
                by.min.x.max(own.min.x),
                by.min.y.max(own.min.y),
                by.max.x.min(own.max.x),
                by.max.y.min(own.max.y),
            );
            return Err(Refusal::unsupported(what, reason));
        }
    }
    Ok(())
}

/// Replace each shape on a separated conductor by its edge-connected parts outside the shapes that
/// separate it. The parts follow each other in place of the shape, so the order by path and shape
/// stays. Return the shapes with no part left as well.
///
/// Every shape is cut by what was placed, whether or not another separation cuts that in turn. All
/// overlaps are counted before the first shape is cut: a few thousand equal plates under as many
/// gates are millions of parts.
///
/// What remains of a conductor has to be rectangles. So a sloped edge of a separating shape may run beside it but not
/// through it, and a conductor with a sloped edge stays whole or is refused.
pub(crate) fn cut(
    what: &'static str,
    database: &Database,
    placed: Placed,
    layers: &BTreeMap<LayerId, Layer>,
    separations: &[Separation],
    limits: Limits,
    budget: &Budget,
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
        let sloped: Vec<_> = placed.slopes.nodes().filter(|&node| by.contains(&placed.shapes[node].layer)).collect();
        let slabs = sloped.into_iter().flat_map(|node| placed.slopes.numbered(node)).collect::<Vec<_>>();
        let slabs = (!slabs.is_empty()).then(|| SlabTree::new(conductor, &placed.slopes, slabs));
        let merged = merged.map_err(|refusal| about(what, format_args!("the shapes that separate layer {}", conductor.0), refusal))?;
        let rectangles = merged.rectangles().to_vec();
        let index = Tree::new(rectangles.iter().enumerate().map(|(number, &rect)| (rect, number)).collect());
        cutters.insert(conductor, Cutter { rectangles, index, slabs });
    }

    // The separating rectangles over each shape and what separating slabs have of it, one shape after the other.
    let (mut over, mut parts_over) = (Vec::new(), Vec::new());
    let mut ends = Vec::with_capacity(placed.shapes.len());
    for (node, shape) in placed.shapes.iter().enumerate() {
        if let Some(cutter) = cutters.get(&shape.layer) {
            if placed.slopes.corners_of(node).is_some() {
                refuse_overlap(what, database, &placed, node, cutter, budget)?;
            } else {
                for piece in pieces_of(node) {
                    cutter.index.list(|rect| overlap(piece, rect), limits.pairs, &mut over);
                }
                if let Some(slabs) = &cutter.slabs {
                    for piece in pieces_of(node) {
                        let most = limits.pairs.saturating_sub(over.len() + parts_over.len());
                        list_parts(what, database, &placed, node, piece, slabs, most, budget, &mut parts_over)?;
                    }
                }
            }
            let pairs = over.len() + parts_over.len();
            if pairs > limits.pairs {
                let reason = format!(
                    "the conductors to separate have at least {pairs} overlaps with the merged shapes that separate them, more than the limit of {}",
                    limits.pairs
                );
                return Err(Refusal::unsupported(what, reason));
            }
        }
        ends.push((over.len(), parts_over.len()));
    }

    let mut out = Placed { starts: vec![0], ..Placed::default() };
    let mut covered = Vec::new();
    let (mut rectangles, mut steps) = (placed.rectangles, placed.steps);
    let (mut start, mut parts_start) = (0, 0);
    for (node, shape) in placed.shapes.iter().enumerate() {
        let (end, parts_end) = ends[node];
        let (mut cuts, sloped) = (over[start..end].to_vec(), &parts_over[parts_start..parts_end]);
        (start, parts_start) = (end, parts_end);
        let pieces = pieces_of(node);
        let Some(cutter) = cutters.get(&shape.layer).filter(|_| !cuts.is_empty() || !sloped.is_empty()) else {
            out.slopes.copy(out.shapes.len(), &placed.slopes, node);
            out.pieces.extend_from_slice(pieces);
            out.starts.push(out.pieces.len());
            out.shapes.push(shape.clone());
            continue;
        };
        // One separating rectangle can lie over several pieces of the shape.
        cuts.sort_unstable();
        cuts.dedup();
        let mut away = cutter.over(&cuts, pieces);
        away.extend_from_slice(sloped);
        let away = Region::from_rectangles(away);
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
