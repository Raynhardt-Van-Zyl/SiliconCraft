//! Hierarchy queries: walking, flattening and bounding a view without changing it (DB-001).
//!
//! An instance in a view of one kind refers to the master cell's view of the same kind: a layout
//! instance places the master's layout. A schematic instance also descends into the master's
//! schematic, but what it draws is the master's symbol, so flattening and bounding boxes use that
//! (ADR 0003). Array pitches are in the parent's coordinates, as in GDSII.
//!
//! Every walk keeps its place in a list and not on the call stack, so a design can be nested as deep as
//! memory allows.

use std::collections::{BTreeMap, BTreeSet};
use std::iter::Peekable;

use siliconcraft_geometry::{Point, Rect, Transform};

use crate::shared_map::Values;
use crate::{CellId, CellView, Database, Geometry, Instance, InstanceId, Refusal, Result, Shape, ViewId, ViewKind};

/// The most memory [`Database::flatten`] fills: 1 GiB, or about eight million rectangles one level down.
const MAX_FLAT_BYTES: u128 = 1 << 30;
/// The most instances [`Database::flatten`] visits, counting each array element. It bounds the time
/// for a hierarchy that places many cells with few shapes or none.
const MAX_FLAT_PLACEMENTS: u128 = 1 << 24;

/// One step down the hierarchy: an instance, and which element of it when it is an array.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct PathStep {
    pub instance: InstanceId,
    pub column: u32,
    pub row: u32,
}

/// A shape from somewhere under a view, moved into that view's coordinates.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FlatShape {
    /// The instances from the flattened view down to the shape's own view; empty for its own shapes.
    pub path: Vec<PathStep>,
    /// The shape, with its id, layer and net as stored in its own view.
    pub shape: Shape,
}

/// How many elements an instance has: one, or those of its array.
fn element_count(instance: &Instance) -> u64 {
    instance.array.map_or(1, |array| u64::from(array.columns) * u64::from(array.rows))
}

/// One element of an instance as (column, row, transform), counted along the columns of each row.
fn element(what: &'static str, instance: &Instance, index: u64) -> Result<(u32, u32, Transform)> {
    let Some(array) = instance.array else {
        return Ok((0, 0, instance.transform));
    };
    // An array with an element to count has columns.
    let columns = u64::from(array.columns).max(1);
    let position = |index: u64| u32::try_from(index).map_err(|_| Refusal::overflow(what));
    let (column, row) = (position(index % columns)?, position(index / columns)?);
    let offset = |c: i64, r: i64| -> Result<i64> {
        let value = i128::from(column) * i128::from(c) + i128::from(row) * i128::from(r);
        i64::try_from(value).map_err(|_| Refusal::overflow(what))
    };
    let shift = Point { x: offset(array.column_pitch.x, array.row_pitch.x)?, y: offset(array.column_pitch.y, array.row_pitch.y)? };
    Ok((column, row, instance.transform.compose(&Transform { offset: shift, ..Transform::default() })?))
}

/// The elements at the corners of an instance's array, in counting order. Placement is linear, so they
/// bound all of it.
fn corners(instance: &Instance) -> BTreeSet<u64> {
    let Some(array) = instance.array.filter(|array| array.columns > 0 && array.rows > 0) else {
        return (0..element_count(instance)).collect();
    };
    let (columns, last_row) = (u64::from(array.columns), u64::from(array.rows - 1));
    [0, columns - 1, columns * last_row, columns * last_row + columns - 1].into()
}

fn transform_geometry(geometry: &Geometry, t: &Transform) -> Result<Geometry> {
    Ok(match geometry {
        Geometry::Rect(r) => Geometry::Rect(Rect::from_corners(t.apply(r.min)?, t.apply(r.max)?)),
        Geometry::Polygon(p) => Geometry::Polygon(p.transformed(t)?),
        Geometry::Path(p) => {
            let points = p.points.iter().map(|&q| t.apply(q)).collect::<Result<Vec<_>>>()?;
            Geometry::Path(siliconcraft_geometry::Path { points, ..p.clone() })
        }
        Geometry::Label { at, text } => Geometry::Label { at: t.apply(*at)?, text: text.clone() },
    })
}

fn grow(acc: Option<Rect>, next: Rect) -> Result<Option<Rect>> {
    Ok(Some(match acc {
        Some(acc) => acc.union(&next)?,
        None => next,
    }))
}

/// The kind of view that an instance in a view of this kind draws.
fn drawn_kind(kind: ViewKind) -> ViewKind {
    if kind == ViewKind::Schematic { ViewKind::Symbol } else { kind }
}

impl Database {
    /// The view an instance in a view of this kind draws: the master's symbol in a schematic, and the
    /// view of the same kind elsewhere. Refuses a master that has none.
    fn master_view(&self, what: &'static str, master: CellId, kind: ViewKind) -> Result<ViewId> {
        let kind = drawn_kind(kind);
        self.find_view(master, kind)?.ok_or_else(|| {
            let name = self.cell(master).map(|c| c.name.clone()).unwrap_or_default();
            Refusal::invalid(what, format!("cell {name:?} is placed but has no {kind:?} view"))
        })
    }

    /// Cells used under the `top` view, with their depth, without flattening (DB-001).
    ///
    /// Every reachable cell appears once, with the deepest level it is placed at; `top`'s own cell
    /// is at depth 0. Sorted by depth, then id, so reversing the list visits every cell after all the
    /// cells placed inside it (a bottom-up order). A master without a view of `top`'s kind is listed
    /// as a leaf.
    pub fn hierarchy(&self, top: ViewId) -> Result<Vec<(CellId, usize)>> {
        let top_view = self.view(top)?;
        let kind = top_view.kind;
        let children = |cell: CellId| -> Vec<CellId> {
            let masters: BTreeSet<CellId> = self
                .find_view(cell, kind)
                .ok()
                .flatten()
                .and_then(|v| self.view(v).ok())
                .map(|v| v.instances.values().map(|i| i.master).collect())
                .unwrap_or_default();
            masters.into_iter().collect()
        };
        // Depth-first post-order, reversed, is a topological order of the (acyclic) hierarchy.
        let mut order = Vec::new();
        let mut seen = BTreeSet::new();
        let mut stack = vec![(top_view.cell, false)];
        while let Some((cell, expanded)) = stack.pop() {
            if expanded {
                order.push(cell);
                continue;
            }
            if !seen.insert(cell) {
                continue;
            }
            stack.push((cell, true));
            for child in children(cell).into_iter().rev() {
                if !seen.contains(&child) {
                    stack.push((child, false));
                }
            }
        }
        order.reverse();
        let mut depth: BTreeMap<CellId, usize> = BTreeMap::from([(top_view.cell, 0)]);
        for cell in &order {
            let here = depth.get(cell).copied().unwrap_or(0);
            for child in children(*cell) {
                let entry = depth.entry(child).or_insert(0);
                *entry = (*entry).max(here + 1);
            }
        }
        let mut out: Vec<(CellId, usize)> = depth.into_iter().collect();
        out.sort_by_key(|&(cell, d)| (d, cell));
        Ok(out)
    }

    /// All shapes of a view with instances expanded, in the view's coordinates. Explicit and costly:
    /// prefer hierarchical queries. A schematic is expanded into the symbols it places, not into the
    /// circuits behind them. Refuses a placed cell without the view that is drawn: a symbol in a
    /// schematic, or else a view of this view's kind.
    ///
    /// The result is measured before anything is expanded. It is refused if it would take more than
    /// 1 GiB, or if the hierarchy places more than 2^24 instances, counting each array element. The path
    /// of every shape counts too, so a deep hierarchy reaches the limit with fewer shapes.
    pub fn flatten(&self, view: ViewId) -> Result<Vec<FlatShape>> {
        self.flatten_within(view, MAX_FLAT_BYTES, MAX_FLAT_PLACEMENTS)
    }

    fn flatten_within(&self, view: ViewId, max_bytes: u128, max_placements: u128) -> Result<Vec<FlatShape>> {
        const WHAT: &str = "database::Database::flatten";
        let top = self.view(view)?;
        let size = self.flat_size(top)?;
        if size.placements > max_placements {
            let reason = format!("the hierarchy places more than {max_placements} instances, counting each array element");
            return Err(Refusal::unsupported(WHAT, reason));
        }
        if size.bytes() > max_bytes {
            let reason = format!("the shapes and the paths to them would take more than {max_bytes} bytes");
            return Err(Refusal::unsupported(WHAT, reason));
        }

        let mut out = Vec::with_capacity(usize::try_from(size.shapes).map_err(|_| Refusal::overflow(WHAT))?);
        let mut path = Vec::new();
        flatten_shapes(top, &Transform::default(), &path, &mut out)?;
        let mut open = vec![Expanding { view: top, to_top: Transform::default(), instances: top.instances.values(), elements: None }];
        while let Some(here) = open.last_mut() {
            let Some(elements) = &mut here.elements else {
                let Some(instance) = here.instances.next() else {
                    open.pop();
                    path.pop();
                    continue;
                };
                let master = self.view(self.master_view(WHAT, instance.master, here.view.kind)?)?;
                // An array with an element outside the coordinate range is refused before its first one.
                (0..element_count(instance)).try_for_each(|index| element(WHAT, instance, index).map(|_| ()))?;
                here.elements = Some(Elements { instance, master, next: 0 });
                continue;
            };
            let Elements { instance, master, next } = *elements;
            if next == element_count(instance) {
                here.elements = None;
                continue;
            }
            elements.next += 1;
            let (column, row, placed) = element(WHAT, instance, next)?;
            let to_top = placed.compose(&here.to_top)?;
            path.push(PathStep { instance: instance.id, column, row });
            flatten_shapes(master, &to_top, &path, &mut out)?;
            open.push(Expanding { view: master, to_top, instances: master.instances.values(), elements: None });
        }
        Ok(out)
    }

    /// How many shapes and placed cells are under a view, its own included and each array element counted. Nothing is
    /// expanded for this, so it can be asked before something that is. A placed cell without the view that is drawn counts as
    /// empty.
    pub fn placed_count(&self, view: ViewId) -> Result<u128> {
        let size = self.flat_size(self.view(view)?)?;
        Ok(size.shapes.saturating_add(size.placements))
    }

    /// How large the result of flattening a view is. A master without the view that it needs counts as
    /// empty: flattening refuses it when it gets there.
    fn flat_size(&self, top: &CellView) -> Result<FlatSize> {
        let mut sizes: BTreeMap<ViewId, FlatSize> = BTreeMap::new();
        let mut open = vec![(top, top.instances.values().peekable(), FlatSize::of_shapes(top))];
        while let Some((view, instances, size)) = open.last_mut() {
            let Some(&instance) = instances.peek() else {
                sizes.insert(view.id, *size);
                open.pop();
                continue;
            };
            let below = match self.find_view(instance.master, drawn_kind(view.kind))? {
                None => FlatSize::default(),
                Some(master) => match sizes.get(&master) {
                    Some(&below) => below,
                    None => {
                        let master = self.view(master)?;
                        open.push((master, master.instances.values().peekable(), FlatSize::of_shapes(master)));
                        continue;
                    }
                },
            };
            size.place(below, element_count(instance).into());
            instances.next();
        }
        Ok(sizes.get(&top.id).copied().unwrap_or_default())
    }

    /// Bounding box of a view including its instances, computed per master rather than by flattening.
    /// An instance in a schematic has the bounds of its symbol. A view with nothing in it has no
    /// bounding box and is refused.
    pub fn bounding_box(&self, view: ViewId) -> Result<Rect> {
        const WHAT: &str = "database::Database::bounding_box";
        let mut known: BTreeMap<ViewId, Option<Rect>> = BTreeMap::new();
        let mut open = vec![Bounding::new(self.view(view)?)?];
        while let Some(here) = open.last_mut() {
            let Some(&instance) = here.instances.peek() else {
                known.insert(here.view.id, here.bounds);
                open.pop();
                continue;
            };
            let master = self.master_view(WHAT, instance.master, here.view.kind)?;
            let Some(&inner) = known.get(&master) else {
                open.push(Bounding::new(self.view(master)?)?);
                continue;
            };
            if let Some(inner) = inner {
                let placements = corners(instance).into_iter().map(|index| element(WHAT, instance, index)).collect::<Result<Vec<_>>>()?;
                for (_, _, placed) in placements {
                    here.bounds = grow(here.bounds, Rect::from_corners(placed.apply(inner.min)?, placed.apply(inner.max)?))?;
                }
            }
            here.instances.next();
        }
        known.remove(&view).flatten().ok_or_else(|| Refusal::invalid(WHAT, "the view and everything under it is empty"))
    }
}

/// A view that is being flattened, on the way down to the current one.
struct Expanding<'a> {
    view: &'a CellView,
    to_top: Transform,
    /// The instances after the current one.
    instances: Values<'a, InstanceId, Instance>,
    elements: Option<Elements<'a>>,
}

/// The instance that is being expanded, and which of its elements is next.
#[derive(Clone, Copy)]
struct Elements<'a> {
    instance: &'a Instance,
    master: &'a CellView,
    next: u64,
}

/// Add the shapes of one placed view.
fn flatten_shapes(view: &CellView, to_top: &Transform, path: &[PathStep], out: &mut Vec<FlatShape>) -> Result<()> {
    for shape in view.shapes.values() {
        let geometry = transform_geometry(&shape.geometry, to_top)?;
        out.push(FlatShape { path: path.to_vec(), shape: Shape { geometry, ..*shape } });
    }
    Ok(())
}

/// What flattening a view makes. Totals beyond the range stay at its end, above every limit.
#[derive(Clone, Copy, Default)]
struct FlatSize {
    placements: u128,
    shapes: u128,
    /// The steps of the paths to the shapes, together.
    steps: u128,
    /// The points and the text of the shapes, in bytes.
    contents: u128,
}

impl FlatSize {
    /// The shapes of the view itself.
    fn of_shapes(view: &CellView) -> Self {
        let contents = view.shapes.values().map(|shape| match &shape.geometry {
            Geometry::Rect(_) => 0,
            Geometry::Polygon(polygon) => size_of_val(polygon.points.as_slice()) as u128,
            Geometry::Path(path) => size_of_val(path.points.as_slice()) as u128,
            Geometry::Label { text, .. } => text.len() as u128,
        });
        Self { shapes: view.shapes.len() as u128, contents: contents.sum(), ..Self::default() }
    }

    /// Add `count` placements of a view of size `below`.
    fn place(&mut self, below: Self, count: u128) {
        let add = |total: &mut u128, each: u128| *total = total.saturating_add(each.saturating_mul(count));
        add(&mut self.placements, below.placements.saturating_add(1));
        add(&mut self.shapes, below.shapes);
        // Every path to a shape below gets one more step.
        add(&mut self.steps, below.steps.saturating_add(below.shapes));
        add(&mut self.contents, below.contents);
    }

    fn bytes(self) -> u128 {
        let shapes = self.shapes.saturating_mul(size_of::<FlatShape>() as u128);
        let paths = self.steps.saturating_mul(size_of::<PathStep>() as u128);
        shapes.saturating_add(paths).saturating_add(self.contents)
    }
}

/// A view whose bounding box is being computed, on the way down to the current one.
struct Bounding<'a> {
    view: &'a CellView,
    bounds: Option<Rect>,
    instances: Peekable<Values<'a, InstanceId, Instance>>,
}

impl<'a> Bounding<'a> {
    fn new(view: &'a CellView) -> Result<Self> {
        let bounds = view.shapes.values().try_fold(None, |bounds, shape| grow(bounds, shape.geometry.bounding_box()?))?;
        Ok(Self { view, bounds, instances: view.instances.values().peekable() })
    }
}

#[cfg(test)]
mod tests;
