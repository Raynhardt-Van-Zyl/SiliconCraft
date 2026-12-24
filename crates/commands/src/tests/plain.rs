//! A design in lists and maps of the standard library, to compare a database with.

use std::collections::BTreeMap;

use siliconcraft_database::{AbstractInfo, Cell, CellView, DatabaseParts, Instance, Library, Net, Port, Shape, SharedMap};

use super::*;

/// Everything a design holds, in memory of its own. Copies of a [`Database`] share what they have in common, so
/// an edit that wrongly changed a shared part would change every copy, and nobody could tell from the copies.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Plain {
    pub next_id: u64,
    pub revision: Revision,
    pub libraries: Vec<Library>,
    pub cells: Vec<Cell>,
    pub views: Vec<PlainView>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct PlainView {
    pub id: ViewId,
    pub cell: CellId,
    pub kind: ViewKind,
    pub shapes: BTreeMap<ShapeId, Shape>,
    pub instances: BTreeMap<InstanceId, Instance>,
    pub nets: BTreeMap<NetId, Net>,
    pub ports: BTreeMap<PortId, Port>,
    pub abstract_info: Option<AbstractInfo>,
}

fn copied<K: Copy + Ord, V: Clone>(map: &SharedMap<K, V>) -> BTreeMap<K, V> {
    map.iter().map(|(&key, value)| (key, value.clone())).collect()
}

impl PlainView {
    pub fn of(view: &CellView) -> Self {
        Self {
            id: view.id,
            cell: view.cell,
            kind: view.kind,
            shapes: copied(&view.shapes),
            instances: copied(&view.instances),
            nets: copied(&view.nets),
            ports: copied(&view.ports),
            abstract_info: view.abstract_info.clone(),
        }
    }
}

impl Plain {
    pub fn of(database: &Database) -> Self {
        Self {
            next_id: database.next_id(),
            revision: database.revision().unwrap(),
            libraries: database.libraries().cloned().collect(),
            cells: database.cells().cloned().collect(),
            views: database.views().map(PlainView::of).collect(),
        }
    }

    /// The same design at other counters.
    pub fn at(self, next_id: u64, revision: Revision) -> Self {
        Self { next_id, revision, ..self }
    }

    /// A database with this content, which shares nothing with the one that it was read from.
    pub fn build(&self) -> Database {
        let view = |view: &PlainView| CellView {
            id: view.id,
            cell: view.cell,
            kind: view.kind,
            shapes: view.shapes.clone().into_iter().collect(),
            instances: view.instances.clone().into_iter().collect(),
            nets: view.nets.clone().into_iter().collect(),
            ports: view.ports.clone().into_iter().collect(),
            abstract_info: view.abstract_info.clone(),
        };
        let views = self.views.iter().map(view).collect();
        let (libraries, cells) = (self.libraries.clone(), self.cells.clone());
        Database::from_parts(DatabaseParts { next_id: self.next_id, revision: self.revision, libraries, cells, views }).unwrap()
    }
}
