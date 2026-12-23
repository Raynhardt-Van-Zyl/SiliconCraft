//! Hierarchy queries: walking, flattening and bounding a view without changing it (DB-001).
//!
//! An instance in a view of one kind refers to the master cell's view of the same kind: a layout
//! instance places the master's layout. A schematic instance also descends into the master's
//! schematic, but what it draws is the master's symbol, so flattening and bounding boxes use that
//! (ADR 0003). Array pitches are in the parent's coordinates, as in GDSII.

use std::collections::{BTreeMap, BTreeSet};

use siliconcraft_geometry::{Point, Rect, Transform};

use crate::{CellId, Database, Geometry, Instance, InstanceId, Refusal, Result, Shape, ViewId, ViewKind};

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

/// Every element of an instance as (column, row, transform): one for a plain instance.
fn elements(what: &'static str, instance: &Instance, corners_only: bool) -> Result<Vec<(u32, u32, Transform)>> {
    let Some(array) = instance.array else {
        return Ok(vec![(0, 0, instance.transform)]);
    };
    let pick = |count: u32| -> Vec<u32> {
        match count {
            0 => Vec::new(),
            _ if corners_only => {
                let mut ends = vec![0, count - 1];
                ends.dedup();
                ends
            }
            _ => (0..count).collect(),
        }
    };
    let mut out = Vec::new();
    for row in pick(array.rows) {
        for column in pick(array.columns) {
            let offset = |c: i64, r: i64| -> Result<i64> {
                let value = i128::from(column) * i128::from(c) + i128::from(row) * i128::from(r);
                i64::try_from(value).map_err(|_| Refusal::overflow(what))
            };
            let shift = Point { x: offset(array.column_pitch.x, array.row_pitch.x)?, y: offset(array.column_pitch.y, array.row_pitch.y)? };
            let transform = instance.transform.compose(&Transform { offset: shift, ..Transform::default() })?;
            out.push((column, row, transform));
        }
    }
    Ok(out)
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

impl Database {
    /// The view an instance in a view of this kind draws: the master's symbol in a schematic, and the
    /// view of the same kind elsewhere. Refuses a master that has none.
    fn master_view(&self, what: &'static str, master: CellId, kind: ViewKind) -> Result<ViewId> {
        let kind = if kind == ViewKind::Schematic { ViewKind::Symbol } else { kind };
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
    pub fn flatten(&self, view: ViewId) -> Result<Vec<FlatShape>> {
        let mut out = Vec::new();
        self.flatten_into(view, &Transform::default(), &mut Vec::new(), &mut out)?;
        Ok(out)
    }

    fn flatten_into(&self, view: ViewId, to_top: &Transform, path: &mut Vec<PathStep>, out: &mut Vec<FlatShape>) -> Result<()> {
        const WHAT: &str = "database::Database::flatten";
        let here = self.view(view)?;
        for shape in here.shapes.values() {
            let geometry = transform_geometry(&shape.geometry, to_top)?;
            out.push(FlatShape { path: path.clone(), shape: Shape { geometry, ..shape.clone() } });
        }
        for instance in here.instances.values() {
            let master = self.master_view(WHAT, instance.master, here.kind)?;
            for (column, row, element) in elements(WHAT, instance, false)? {
                path.push(PathStep { instance: instance.id, column, row });
                self.flatten_into(master, &element.compose(to_top)?, path, out)?;
                path.pop();
            }
        }
        Ok(())
    }

    /// Bounding box of a view including its instances, computed per master rather than by flattening.
    /// An instance in a schematic has the bounds of its symbol. A view with nothing in it has no
    /// bounding box and is refused.
    pub fn bounding_box(&self, view: ViewId) -> Result<Rect> {
        const WHAT: &str = "database::Database::bounding_box";
        self.view_box(view, &mut BTreeMap::new())?.ok_or_else(|| Refusal::invalid(WHAT, "the view and everything under it is empty"))
    }

    fn view_box(&self, view: ViewId, known: &mut BTreeMap<ViewId, Option<Rect>>) -> Result<Option<Rect>> {
        const WHAT: &str = "database::Database::bounding_box";
        if let Some(found) = known.get(&view) {
            return Ok(*found);
        }
        let here = self.view(view)?;
        let mut acc = None;
        for shape in here.shapes.values() {
            acc = grow(acc, shape.geometry.bounding_box()?)?;
        }
        for instance in here.instances.values() {
            let master = self.master_view(WHAT, instance.master, here.kind)?;
            let Some(inner) = self.view_box(master, known)? else {
                continue;
            };
            // Placement is linear, so the corner elements of an array bound all of it.
            for (_, _, element) in elements(WHAT, instance, true)? {
                acc = grow(acc, Rect::from_corners(element.apply(inner.min)?, element.apply(inner.max)?))?;
            }
        }
        known.insert(view, acc);
        Ok(acc)
    }
}
