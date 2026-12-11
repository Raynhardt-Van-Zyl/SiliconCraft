//! Bounding-box queries for the authored shapes of a layout view.

use siliconcraft_database::{CellView, Database, Revision, ShapeId, ViewId};
use siliconcraft_geometry::{Point, Rect};
use siliconcraft_pdk::LayerId;
use siliconcraft_spatial::{Entry, RTree};

use crate::{Result, layout_view};

/// Resolve each authored shape's bounds once, before either spatial snapshot indexes it.
pub(crate) fn authored_bounds(view: &CellView) -> impl Iterator<Item = Result<(Entry<ShapeId>, LayerId)>> + '_ {
    view.shapes.values().map(|shape| Ok((Entry { bbox: shape.geometry.bounding_box()?, key: shape.id }, shape.layer)))
}

/// An owned snapshot of the shape bounds in one layout view, in the view's coordinates.
/// Queries use authored shapes directly in the view. Rebuild after an edit to query the new
/// revision. Bounds can identify candidates for a subsequent exact geometry test.
#[derive(Debug, Clone)]
pub struct ViewSpatialIndex {
    view: ViewId,
    revision: Revision,
    entries: RTree<ShapeId>,
}

impl ViewSpatialIndex {
    /// Build a reusable snapshot. Labels are indexed at their anchors and unsupported path
    /// outlines are refused.
    pub fn build(database: &Database, view: ViewId) -> Result<Self> {
        let layout = layout_view(database, view, "layout::ViewSpatialIndex::build")?;
        let entries = authored_bounds(layout).map(|entry| entry.map(|(bounds, _)| bounds)).collect::<Result<Vec<_>>>()?;
        Ok(Self { view, revision: database.revision()?, entries: RTree::bulk_load(entries)? })
    }

    /// The indexed view.
    pub fn view(&self) -> ViewId {
        self.view
    }

    /// The database revision captured by this snapshot.
    pub fn revision(&self) -> Revision {
        self.revision
    }

    /// Shape IDs whose closed bounds intersect `area`, in ID order.
    pub fn query(&self, area: &Rect) -> Result<Vec<ShapeId>> {
        self.entries.query(area)
    }

    /// Up to `count` shape IDs, ordered by squared Euclidean distance to their closed bounds,
    /// with ties in ID order.
    pub fn nearest(&self, point: Point, count: usize) -> Result<Vec<ShapeId>> {
        self.entries.nearest(point, count)
    }
}
