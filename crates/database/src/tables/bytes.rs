//! How much memory a design takes beside another one that it shares parts with. Undo counts its steps so.
//!
//! The numbers are what the lists and records ask of the allocator, with the room they do not use and an
//! allowance for each allocation. The memory of the program can be somewhat higher.
//!
//! Every function here names all fields of what it counts, so that a new field cannot be forgotten.

use std::sync::Arc;

use siliconcraft_geometry::{Path, Polygon};

use super::{CellRecord, LibraryRecord, Record, Tables, ViewRecord};
use crate::shared_map::{block, list_block, shared_block};
use crate::{AbstractInfo, Cell, CellView, Geometry, Instance, Library, Net, Port, Shape, SharedMap};

/// The nodes of a map beside those of the same map in the other design, if that has it.
pub(super) fn map_beside<K: Ord, V>(map: &SharedMap<K, V>, other: Option<&SharedMap<K, V>>, held: impl FnMut(&K, &V) -> usize) -> usize {
    map.bytes_beside(other.unwrap_or(&SharedMap::default()), held)
}

/// A record: nothing if the other design has the very same one, or else its allocation and what `held` says.
fn record_beside<T, D>(
    record: &Arc<Record<T, D>>,
    other: Option<&Arc<Record<T, D>>>,
    held: impl FnOnce(&Record<T, D>, Option<&Record<T, D>>) -> usize,
) -> usize {
    if other.is_some_and(|other| Arc::ptr_eq(record, other)) {
        return 0;
    }
    shared_block::<Record<T, D>>().saturating_add(held(record, other.map(|other| &**other)))
}

fn sum(parts: impl IntoIterator<Item = usize>) -> usize {
    parts.into_iter().fold(0, usize::saturating_add)
}

fn text(text: &String) -> usize {
    block(text.capacity())
}

fn library(record: &LibraryRecord, other: Option<&LibraryRecord>) -> usize {
    let Record { object: Library { id: _, name, cells, read_only: _ }, derived } = record;
    sum([text(name), list_block(cells), derived.bytes_beside(other.map(|other| &other.derived))])
}

fn cell(record: &CellRecord, other: Option<&CellRecord>) -> usize {
    let Record { object: Cell { id: _, library: _, name, views }, derived } = record;
    sum([text(name), list_block(views), derived.bytes_beside(other.map(|other| &other.derived))])
}

fn view(record: &ViewRecord, other: Option<&ViewRecord>) -> usize {
    let Record { object: CellView { id: _, cell: _, kind: _, shapes, instances, nets, ports, abstract_info }, derived } = record;
    sum([
        map_beside(shapes, other.map(|other| &other.shapes), |_, held| shape(held)),
        map_beside(instances, other.map(|other| &other.instances), |_, held| instance(held)),
        map_beside(nets, other.map(|other| &other.nets), |_, Net { id: _, name, global: _ }| text(name)),
        map_beside(ports, other.map(|other| &other.ports), |_, Port { id: _, name, net: _, direction: _ }| text(name)),
        abstract_info.as_ref().map_or(0, about_abstract),
        derived.bytes_beside(other.map(|other| &other.derived)),
    ])
}

/// What an abstract says about its cell. It is copied whole with the record of its view.
fn about_abstract(info: &AbstractInfo) -> usize {
    let AbstractInfo { outline: _, foreign, class: _, symmetry: _, sites, pins, later_ports } = info;
    let texts = foreign.iter().chain(sites).map(text);
    sum([list_block(sites), list_block(pins), list_block(later_ports)].into_iter().chain(texts))
}

fn shape(shape: &Shape) -> usize {
    let Shape { id: _, layer: _, geometry, net: _ } = shape;
    match geometry {
        Geometry::Rect(_) => 0,
        Geometry::Polygon(Polygon { points }) | Geometry::Path(Path { points, width: _, end: _ }) => list_block(points),
        Geometry::Label { at: _, text: label } => text(label),
    }
}

fn instance(instance: &Instance) -> usize {
    let Instance { id: _, name, master: _, transform: _, array: _, parameters, placed_for: _ } = instance;
    let texts = parameters.iter().flat_map(|(name, value)| [text(name), text(value)]);
    sum([text(name), list_block(parameters)].into_iter().chain(texts))
}

impl Tables {
    /// About how many bytes these tables hold that `other` does not share.
    pub(crate) fn bytes_beside(&self, other: &Self) -> usize {
        let Self { libraries, cells, views } = self;
        sum([
            libraries.bytes_beside(&other.libraries, |id, record| record_beside(record, other.libraries.get(id), library)),
            cells.bytes_beside(&other.cells, |id, record| record_beside(record, other.cells.get(id), cell)),
            views.bytes_beside(&other.views, |id, record| record_beside(record, other.views.get(id), view)),
        ])
    }
}

#[cfg(test)]
pub(crate) mod tests;
