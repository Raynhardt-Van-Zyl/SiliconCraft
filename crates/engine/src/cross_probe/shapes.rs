//! Which placed shapes form a channel, found without going through the rest of the layout.
//!
//! A question can list a hundred thousand transistors under one polygon or in a cell with as many placed cells. So one
//! transistor must not cost a look at all corners of the polygon or at all placed cells.

use std::collections::{BTreeSet, HashMap};

use siliconcraft_database::{Database, ViewKind};
use siliconcraft_layout::{Cover, Detail, Group, GroupedShape, LayerSet, LayoutGroups, Placement, Step, Walker, WideBox};

use super::{Entry, Geometry, LayerId, PlacedShape, RTree, Rect, Refusal, Result, Transform, ViewId, outline, overlap};

/// The placed shapes of a layout, by place.
#[derive(Debug)]
pub(super) struct ShapeIndex {
    groups: LayoutGroups,
    /// What each polygon and wire on the wanted layers divides into.
    pieces: HashMap<(ViewId, crate::ShapeId), Pieces>,
}

/// Rectangles in the coordinates of the cell that the shape is drawn in.
#[derive(Debug)]
struct Pieces {
    rectangles: Vec<Rect>,
    index: RTree<usize>,
}

impl ShapeIndex {
    /// Index a layout to look for shapes on these layers.
    pub(super) fn build(database: &Database, layout: ViewId, layers: &BTreeSet<LayerId>) -> Result<Self> {
        let mut pieces = HashMap::new();
        for (cell, _) in database.hierarchy(layout)? {
            let Some(view) = database.find_view(cell, ViewKind::Layout)? else { continue };
            let is_divided = |geometry: &Geometry| matches!(geometry, Geometry::Polygon(_) | Geometry::Path(_));
            for shape in database.view(view)?.shapes.values().filter(|shape| layers.contains(&shape.layer) && is_divided(&shape.geometry)) {
                let rectangles = outline(&shape.geometry, &Transform::default())?;
                let entries = rectangles.iter().enumerate().map(|(key, &bbox)| Entry { bbox, key }).collect();
                pieces.insert((view, shape.id), Pieces { index: RTree::bulk_load(entries)?, rectangles });
            }
        }
        // A shape without a box is on another layer, because extraction and the lines above refuse it on these.
        let cover = |geometry: &Geometry| {
            let detail = match geometry {
                Geometry::Rect(_) => Detail::Box,
                Geometry::Label { .. } => Detail::Anchor,
                Geometry::Polygon(_) | Geometry::Path(_) => Detail::Exact,
            };
            Ok(Cover { bounds: geometry.bounding_box()?, detail })
        };
        Ok(Self { groups: LayoutGroups::build(database, layout, cover)?, pieces })
    }

    /// The placed shapes on these layers that share area with a rectangle, by path and then by shape. Each group, shape and
    /// piece whose box is looked at takes one of the steps that are `left`. `None` if there are too few.
    pub(super) fn sharing_area(&self, area: &Rect, layers: [LayerId; 2], left: &mut usize) -> Result<Option<Vec<PlacedShape>>> {
        let mut words = vec![0; self.groups.layers().len().div_ceil(64)];
        for position in layers.iter().filter_map(|layer| self.groups.layers().binary_search(layer).ok()) {
            words[position / 64] |= 1 << (position % 64);
        }
        let mut finder = Finder { index: self, area: (*area).into(), layers: words, left: *left, found: Vec::new(), is_complete: true };
        self.groups.walk(&WideBox::from(*area), &mut finder)?;
        let Finder { mut found, is_complete, left: rest, .. } = finder;
        *left = rest;
        found.sort_unstable();
        Ok(is_complete.then_some(found))
    }
}

struct Finder<'a> {
    index: &'a ShapeIndex,
    area: WideBox,
    /// The wanted layers, as a [`LayerSet`] holds them.
    layers: Vec<u64>,
    /// The steps that are left.
    left: usize,
    found: Vec<PlacedShape>,
    is_complete: bool,
}

impl Finder<'_> {
    /// Take some steps, and say whether there were as many.
    fn spend(&mut self, steps: usize) -> bool {
        let left = self.left.checked_sub(steps);
        self.left = left.unwrap_or(0);
        self.is_complete &= left.is_some();
        left.is_some()
    }

    /// Whether a box shares area with the searched one, and not only an edge.
    fn is_on(&self, bounds: &WideBox) -> bool {
        (0..2).all(|axis| bounds.min[axis].max(self.area.min[axis]) < bounds.max[axis].min(self.area.max[axis]))
    }
}

impl Walker for Finder<'_> {
    fn group(&mut self, group: &Group<'_>) -> Result<Step> {
        if !self.spend(1) {
            return Ok(Step::Stop);
        }
        Ok(if self.is_on(&group.bounds) && group.layers.intersects(LayerSet::from_words(&self.layers)) { Step::Into } else { Step::Past })
    }

    fn shape(&mut self, shape: &GroupedShape<'_>) -> Result<Step> {
        if !self.spend(1) {
            return Ok(Step::Stop);
        }
        if !self.is_on(&shape.bounds) || !LayerSet::from_words(&self.layers).contains(shape.layer) {
            return Ok(Step::Past);
        }
        if let Some(pieces) = self.index.pieces.get(&(shape.view, shape.shape)) {
            let area = local(&self.area, &shape.placement)?;
            let near = pieces.index.query(&area)?;
            if !self.spend(near.len()) {
                return Ok(Step::Stop);
            }
            if !near.iter().filter_map(|&piece| pieces.rectangles.get(piece)).any(|piece| overlap(piece, &area)) {
                return Ok(Step::Past);
            }
        }
        let layer = self.index.groups.layers()[shape.layer];
        self.found.push(PlacedShape { path: shape.path.to_vec(), shape: shape.shape, layer });
        Ok(Step::Past)
    }

    fn unvisited(&mut self, _: &WideBox, _: LayerSet<'_>) -> Result<()> {
        // The walk also stops by itself, when too many parts of the layout wait at once.
        self.is_complete = false;
        Ok(())
    }
}

/// An area of the top layout in the coordinates of a placed cell. What is outside the range of coordinates is cut off,
/// and no shape shares area with that.
fn local(area: &WideBox, placement: &Placement) -> Result<Rect> {
    let corner = |at: [i128; 2]| {
        let [x, y] = placement.local(at)?.map(|value| value.clamp(i64::MIN.into(), i64::MAX.into()));
        let narrow = |value: i128| i64::try_from(value).map_err(|_| Refusal::overflow("engine::Session::channel_shapes"));
        Ok(crate::Point { x: narrow(x)?, y: narrow(y)? })
    };
    Ok(Rect::from_corners(corner(area.min)?, corner(area.max)?))
}
