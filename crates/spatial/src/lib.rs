//! Spatial indexes for shapes and instances: incremental R-tree and hierarchical queries
//!
//! - Design: DESIGN_SPEC.md §7.3
//! - Milestone: M1
//!
//! **Status: architectural skeleton.** The types below are the proposed design. Every function
//! returns [`Refusal::NotImplemented`] until someone implements it: pick one, read its spec
//! section, and send a PR with tests (CONTRIBUTING.md, "Finding work").
#![allow(unused_variables)] // Stub parameters. Remove once this crate's functions are implemented.

use siliconcraft_geometry::{Point, Rect};
pub use siliconcraft_refusal::{Refusal, Result};

/// One indexed item: its bounding box and the caller's key.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entry<K> {
    pub bbox: Rect,
    pub key: K,
}

/// An R-tree over bounding boxes, updated incrementally as shapes change.
/// Representation is open: choose it in the PR that implements it (an `rstar` dependency is an option).
#[derive(Debug, Clone, Default)]
pub struct RTree<K> {
    _todo: std::marker::PhantomData<K>,
}

impl<K: Clone + PartialEq> RTree<K> {
    /// TODO(M1): Build a balanced tree from many entries at once.
    pub fn bulk_load(entries: Vec<Entry<K>>) -> Result<Self> {
        Err(Refusal::not_implemented("spatial::RTree::bulk_load", "§7.3"))
    }

    /// TODO(M1): Insert one entry.
    pub fn insert(&mut self, entry: Entry<K>) -> Result<()> {
        Err(Refusal::not_implemented("spatial::RTree::insert", "§7.3"))
    }

    /// TODO(M1): Remove the entry with this key; report whether it was present.
    pub fn remove(&mut self, key: &K) -> Result<bool> {
        Err(Refusal::not_implemented("spatial::RTree::remove", "§7.3"))
    }

    /// TODO(M1): Keys whose boxes intersect the area.
    pub fn query(&self, area: &Rect) -> Result<Vec<K>> {
        Err(Refusal::not_implemented("spatial::RTree::query", "§7.3"))
    }

    /// TODO(M1): The `count` keys nearest the point.
    pub fn nearest(&self, point: Point, count: usize) -> Result<Vec<K>> {
        Err(Refusal::not_implemented("spatial::RTree::nearest", "§7.3"))
    }

    /// TODO(M1): Number of entries.
    pub fn len(&self) -> Result<usize> {
        Err(Refusal::not_implemented("spatial::RTree::len", "§7.3"))
    }

    /// TODO(M1): Whether the tree is empty.
    pub fn is_empty(&self) -> Result<bool> {
        Err(Refusal::not_implemented("spatial::RTree::is_empty", "§7.3"))
    }
}
