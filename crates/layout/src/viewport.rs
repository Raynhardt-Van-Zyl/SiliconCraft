//! Spatial snapshots of placed layout bounds, without flattening the hierarchy.

use std::collections::BTreeMap;
use std::ops::ControlFlow;

use siliconcraft_database::{ArraySpec, CellId, Database, InstanceId, PathStep, Revision, ShapeId, ViewId, ViewKind};
use siliconcraft_geometry::Rect;
use siliconcraft_pdk::LayerId;
use siliconcraft_spatial::RTree;

use crate::spatial::authored_bounds;
use crate::{Refusal, Result, layout_view};
use placement::{ArrayWindow, EquivalentIndices, IndexBlock, WideRect, WideTransform};

mod groups;
mod placement;
#[cfg(test)]
mod tests;

pub use groups::{Cover, Detail, Group, GroupedShape, LayerSet, LayoutGroups, LeftOut, Place, Placement, Repeat, Step, Walker, WideBox};

const WHAT: &str = "layout::HierarchySpatialIndex";
/// The most memory the hits of one collected query fill, with their paths: 1 GiB.
const MAX_QUERY_BYTES: usize = 1 << 30;

/// One authored shape occurrence and its closed bounding box clipped to the top layout's query.
/// The shape ID identifies the source definition. The path distinguishes its placements, with
/// an empty path for a shape directly in the queried layout. Clipping applies to the bounding box.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlacedShapeBounds {
    pub view: ViewId,
    pub shape: ShapeId,
    pub layer: LayerId,
    pub path: Vec<PathStep>,
    pub clipped_bounds: Rect,
}

/// An owned snapshot of the reachable layout definitions and placements at one design revision.
/// Its spatial trees index each definition once. Query traversal prunes array blocks by their
/// envelopes and tests parallel pitches against the finite array lattice. The snapshot remains
/// usable after the source design changes.
#[derive(Debug, Clone)]
pub struct HierarchySpatialIndex {
    view: ViewId,
    root: CellId,
    revision: Revision,
    layouts: BTreeMap<CellId, IndexedLayout>,
}

#[derive(Debug, Clone)]
struct IndexedLayout {
    view: ViewId,
    shapes: RTree<ShapeId>,
    authored: BTreeMap<ShapeId, (Rect, LayerId)>,
    bounds: Option<WideRect>,
    placements: Vec<IndexedPlacement>,
}

#[derive(Debug, Clone)]
struct IndexedPlacement {
    id: InstanceId,
    master: CellId,
    transform: WideTransform,
    bounds: WideRect,
    array: ArraySpec,
    block: IndexBlock,
}

impl HierarchySpatialIndex {
    /// Build from a layout view and its reachable master definitions. Labels contribute their
    /// anchors. Missing layout views and unsupported bounds are refused when building, including
    /// definitions outside a later viewport. Empty definitions and empty arrays contribute no hits.
    pub fn build(database: &Database, view: ViewId) -> Result<Self> {
        let top = layout_view(database, view, WHAT)?;
        let mut layouts: BTreeMap<CellId, IndexedLayout> = BTreeMap::new();
        for (cell, _) in database.hierarchy(view)?.into_iter().rev() {
            let view_id = database
                .find_view(cell, ViewKind::Layout)?
                .ok_or_else(|| Refusal::invalid(WHAT, format!("placed cell {cell:?} has no layout view")))?;
            let layout = database.view(view_id)?;
            let mut authored = BTreeMap::new();
            let mut bounds = None;
            let entries = authored_bounds(layout)
                .map(|shape| {
                    let (entry, layer) = shape?;
                    bounds = merge(bounds, entry.bbox.into());
                    authored.insert(entry.key, (entry.bbox, layer));
                    Ok(entry)
                })
                .collect::<Result<Vec<_>>>()?;
            let mut placements = Vec::new();
            for instance in layout.instances.values() {
                let array =
                    instance.array.unwrap_or(ArraySpec { columns: 1, rows: 1, column_pitch: Default::default(), row_pitch: Default::default() });
                let Some(block) = IndexBlock::all(array) else {
                    continue;
                };
                let master = layouts
                    .get(&instance.master)
                    .ok_or_else(|| Refusal::invalid(WHAT, format!("instance {:?} has no indexed layout master", instance.id)))?;
                let Some(inner) = master.bounds else {
                    continue;
                };
                let transform = WideTransform::from(instance.transform);
                let placed = transform.place_rect(inner)?;
                let offsets = block.envelope(array);
                bounds = merge(bounds, placed.displaced(offsets)?);
                placements.push(IndexedPlacement { id: instance.id, master: instance.master, transform, bounds: placed, array, block });
            }
            layouts.insert(cell, IndexedLayout { view: view_id, shapes: RTree::bulk_load(entries)?, authored, bounds, placements });
        }
        Ok(Self { view, root: top.cell, revision: database.revision()?, layouts })
    }

    /// The top layout view used as the coordinate frame.
    pub fn view(&self) -> ViewId {
        self.view
    }

    /// The global design revision captured by the snapshot.
    pub fn revision(&self) -> Revision {
        self.revision
    }

    /// Collect the placed bounds touching or overlapping `area`, sorted by instance path and
    /// shape ID. Use [`Self::visit`] to stop after a bounded number of hits. Refuses to collect more
    /// than 1 GiB. The instance path of each hit counts, so a deep hierarchy gets there with fewer hits.
    pub fn query(&self, area: &Rect) -> Result<Vec<PlacedShapeBounds>> {
        self.query_within(area, MAX_QUERY_BYTES)
    }

    fn query_within(&self, area: &Rect, max_bytes: usize) -> Result<Vec<PlacedShapeBounds>> {
        let mut hits = Vec::new();
        let mut left = max_bytes;
        let collected = self.visit(area, |hit| {
            let Some(rest) = left.checked_sub(size_of_val(&hit) + size_of_val(hit.path.as_slice())) else {
                return ControlFlow::Break(());
            };
            left = rest;
            hits.push(hit);
            ControlFlow::Continue(())
        })?;
        if collected.is_break() {
            return Err(Refusal::unsupported(WHAT, format!("the shapes in the area and the paths to them take more than {max_bytes} bytes")));
        }
        hits.sort_unstable_by(|a, b| a.path.cmp(&b.path).then_with(|| a.shape.cmp(&b.shape)));
        Ok(hits)
    }

    /// Visit placed bounds touching or overlapping `area` in deterministic depth-first order.
    /// Parallel array occurrences with the same translation are visited together. A break from
    /// the callback returns its value immediately. Inverted areas are refused, and zero-width and
    /// zero-height areas retain closed-box contact. Required widened arithmetic outside i128
    /// returns [`Refusal::Overflow`].
    pub fn visit<B>(&self, area: &Rect, mut visitor: impl FnMut(PlacedShapeBounds) -> ControlFlow<B>) -> Result<ControlFlow<B>> {
        if area.min.x > area.max.x || area.min.y > area.max.y {
            return Err(Refusal::invalid(WHAT, format!("inverted viewport bounds {area:?}")));
        }
        let area = WideRect::from(*area);
        let mut path = Vec::new();
        let mut produced_hit = false;
        let mut pending = vec![Task::Layout { cell: self.root, to_top: WideTransform::default() }];
        while let Some(task) = pending.pop() {
            match task {
                Task::Layout { cell, to_top } => {
                    let layout = self.layouts.get(&cell).ok_or_else(|| Refusal::invalid(WHAT, format!("cell {cell:?} has no indexed layout")))?;
                    let Some(bounds) = layout.bounds else {
                        continue;
                    };
                    let Some(local_area) = to_top.local_rect(area)?.intersection(bounds) else {
                        continue;
                    };
                    if let Some(native_area) = local_area.clipped_native()? {
                        for shape in layout.shapes.query(&native_area)? {
                            let &(bounds, layer) = layout
                                .authored
                                .get(&shape)
                                .ok_or_else(|| Refusal::invalid(WHAT, format!("shape {shape:?} has no recorded bounds")))?;
                            let Some(clipped) = local_area.intersection(bounds.into()) else {
                                continue;
                            };
                            let hit = PlacedShapeBounds {
                                view: layout.view,
                                shape,
                                layer,
                                path: path.clone(),
                                clipped_bounds: to_top.place_rect(clipped)?.narrow()?,
                            };
                            produced_hit = true;
                            if let ControlFlow::Break(value) = visitor(hit) {
                                return Ok(ControlFlow::Break(value));
                            }
                        }
                    }
                    for placement in layout.placements.iter().rev() {
                        let window = local_area.offset_window(placement.bounds)?;
                        if let Some((block, window)) = placement.block.restrict(placement.array, window) {
                            let task = ArrayTask { placement, to_top, window, block, equivalents: None };
                            if let Some((representatives, equivalents)) = window.representatives(block) {
                                for block in representatives.into_iter().rev() {
                                    pending.push(Task::Array(ArrayTask { block, equivalents: Some(equivalents), ..task }));
                                }
                            } else {
                                pending.push(Task::Array(task));
                            }
                        }
                    }
                }
                Task::Array(task) => {
                    let ArrayTask { placement, to_top, window, block, equivalents } = task;
                    if !window.intersects(block, placement.array) {
                        continue;
                    }
                    if let Some([first, second]) = block.split(placement.array) {
                        let second = ArrayTask { block: second, ..task };
                        if block.coincident(placement.array) {
                            // Both halves place the same master at the same coordinates. If the
                            // first subtree emits nothing, every occurrence in the second is empty too.
                            let earlier_hit = std::mem::take(&mut produced_hit);
                            pending.push(Task::RepeatIfHit { remaining: Remaining::Array(second), earlier_hit });
                        } else {
                            pending.push(Task::Array(second));
                        }
                        pending.push(Task::Array(ArrayTask { block: first, ..task }));
                    } else {
                        let indices = block.first();
                        let to_top = placement.transform.translated(block.offset(placement.array)?)?.compose(to_top)?;
                        if let Some(equivalents) = equivalents {
                            let occurrence = EquivalentTask { placement, to_top, indices, equivalents };
                            if let Some(next) = occurrence.next() {
                                let earlier_hit = std::mem::take(&mut produced_hit);
                                pending.push(Task::RepeatIfHit { remaining: Remaining::Equivalent(next), earlier_hit });
                            }
                        }
                        enqueue_occurrence(&mut pending, &mut path, placement, to_top, indices);
                    }
                }
                Task::RepeatIfHit { remaining, earlier_hit } => {
                    if produced_hit {
                        pending.push(match remaining {
                            Remaining::Array(task) => Task::Array(task),
                            Remaining::Equivalent(task) => Task::Equivalent(task),
                        });
                    }
                    produced_hit |= earlier_hit;
                }
                Task::Equivalent(task) => {
                    if let Some(next) = task.next() {
                        pending.push(Task::Equivalent(next));
                    }
                    enqueue_occurrence(&mut pending, &mut path, task.placement, task.to_top, task.indices);
                }
                Task::Leave => {
                    path.pop();
                }
            }
        }
        Ok(ControlFlow::Continue(()))
    }
}

fn merge(bounds: Option<WideRect>, next: WideRect) -> Option<WideRect> {
    Some(bounds.map_or(next, |bounds| bounds.union(next)))
}

fn enqueue_occurrence<'a>(
    pending: &mut Vec<Task<'a>>,
    path: &mut Vec<PathStep>,
    placement: &'a IndexedPlacement,
    to_top: WideTransform,
    (column, row): (u32, u32),
) {
    path.push(PathStep { instance: placement.id, column, row });
    pending.push(Task::Leave);
    pending.push(Task::Layout { cell: placement.master, to_top });
}

enum Task<'a> {
    Layout { cell: CellId, to_top: WideTransform },
    Array(ArrayTask<'a>),
    RepeatIfHit { remaining: Remaining<'a>, earlier_hit: bool },
    Equivalent(EquivalentTask<'a>),
    Leave,
}

enum Remaining<'a> {
    Array(ArrayTask<'a>),
    Equivalent(EquivalentTask<'a>),
}

#[derive(Clone, Copy)]
struct ArrayTask<'a> {
    placement: &'a IndexedPlacement,
    to_top: WideTransform,
    window: ArrayWindow,
    block: IndexBlock,
    equivalents: Option<EquivalentIndices>,
}

#[derive(Clone, Copy)]
struct EquivalentTask<'a> {
    placement: &'a IndexedPlacement,
    to_top: WideTransform,
    indices: (u32, u32),
    equivalents: EquivalentIndices,
}

impl EquivalentTask<'_> {
    fn next(self) -> Option<Self> {
        Some(Self { indices: self.equivalents.next(self.indices)?, ..self })
    }
}
