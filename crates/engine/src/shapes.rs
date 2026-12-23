//! Aligning and snapping authored shapes in place, and finding the ones off the grid (DESIGN_SPEC.md §4.2).
//!
//! `siliconcraft-layout` proposes the geometry. The session applies it as one undoable transaction.

use std::collections::BTreeSet;

use siliconcraft_layout::{self as layout, ShapeEdit};

use crate::{AlignEdge, ChangeSet, Command, Origin, Refusal, Result, Revision, Session, ShapeId, Transaction, ViewId, ViewKind};

impl Session {
    /// Move the selected shapes of a layout view to one edge or centre line of the selection, as
    /// [`siliconcraft_layout::align`] proposes, in one undoable transaction.
    ///
    /// If one shape cannot move exactly, none moves. Shapes already in place are left alone. If none
    /// moves, the change set is empty, at the current revision. The manufacturing grid is not
    /// considered: a centred shape can land off it.
    pub fn align_shapes(&mut self, view: ViewId, shapes: &[ShapeId], edge: AlignEdge, base: Revision, origin: Origin) -> Result<ChangeSet> {
        self.check_base("engine::Session::align_shapes", "the alignment", base)?;
        let edits = layout::align(&self.database, view, shapes, edge)?;
        self.apply_shape_edits(format!("Align {} shape(s) on {edge:?}", edits.len()), view, edits, base, origin)
    }

    /// Move the vertices of the selected shapes of a layout view to the manufacturing grid of the
    /// verified technology, as [`siliconcraft_layout::snap`] does, in one undoable transaction.
    ///
    /// Either every selected shape ends up on the grid or none changes. A refusal names the shape
    /// that cannot be snapped, the lowest ID first. Valid shapes already on the grid are left alone.
    /// A degenerate one, such as a rectangle without width, is refused there too. If none moves, as
    /// with an empty selection, the change set is empty, at the current revision. A repeated shape
    /// and a shape outside the view are refused.
    pub fn snap_shapes(&mut self, view: ViewId, shapes: &[ShapeId], base: Revision, origin: Origin) -> Result<ChangeSet> {
        const WHAT: &str = "engine::Session::snap_shapes";
        self.check_base(WHAT, "the snap", base)?;
        let grid = self.technology()?.grid;
        let here = self.database.view(view)?;
        if here.kind != ViewKind::Layout {
            return Err(Refusal::invalid(WHAT, format!("{view:?} is a {:?} view, expected a layout", here.kind)));
        }
        let mut selected = BTreeSet::new();
        if let Some(repeated) = shapes.iter().find(|&&shape| !selected.insert(shape)) {
            return Err(Refusal::invalid(WHAT, format!("{repeated:?} is selected more than once")));
        }
        let mut edits = Vec::new();
        for id in selected {
            let shape = here.shapes.get(&id).ok_or_else(|| Refusal::invalid(WHAT, format!("{id:?} is not a shape in {view:?}")))?;
            let geometry = layout::snap(&shape.geometry, grid).map_err(|refusal| about_shape(WHAT, id, refusal))?;
            if geometry != shape.geometry {
                edits.push(ShapeEdit { shape: id, geometry });
            }
        }
        self.apply_shape_edits(format!("Snap {} shape(s) to the {grid} nm grid", edits.len()), view, edits, base, origin)
    }

    /// The shapes authored in a layout view that are off the manufacturing grid of the verified
    /// technology, in ID order. [`siliconcraft_layout::off_grid`] says what counts: labels and placed
    /// instances are not checked. A refusal names the shape that cannot be checked.
    pub fn off_grid_shapes(&self, view: ViewId) -> Result<Vec<ShapeId>> {
        layout::off_grid(&self.database, view, self.technology()?)
    }

    fn apply_shape_edits(&mut self, label: String, view: ViewId, edits: Vec<ShapeEdit>, base: Revision, origin: Origin) -> Result<ChangeSet> {
        let commands = edits.into_iter().map(|edit| Command::SetShapeGeometry { view, shape: edit.shape, geometry: edit.geometry }).collect();
        self.execute(Transaction { label, origin, base, commands })
    }
}

/// The refusal as this operation's own, saying which shape it is about. An overflow has no reason to
/// add the shape to, so it becomes an unsupported shape.
fn about_shape(what: &'static str, shape: ShapeId, refusal: Refusal) -> Refusal {
    match refusal {
        Refusal::Invalid { reason, .. } => Refusal::invalid(what, format!("{shape:?}: {reason}")),
        Refusal::Unsupported { reason, .. } => Refusal::unsupported(what, format!("{shape:?}: {reason}")),
        other => Refusal::unsupported(what, format!("{shape:?}: {other}")),
    }
}
