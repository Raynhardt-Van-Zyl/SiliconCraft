//! Which instance of the schematic a cell in a layout was placed for (`docs/adr/0010-layout-of-an-instance.md`).
//!
//! The layout stores the identifier of the instance. That says what a person or a script meant, and proves nothing about
//! what is drawn. Whoever uses it compares it with the drawing.
//!
//! A link is followed only if the schematic of the same cell has the instance and both have one name. Identifiers are never
//! used again in one design, but files of two branches that were merged by hand can give one number to two instances, and
//! those have other names as a rule. Nothing renames an instance. Whatever does that one day has to rename both.

use siliconcraft_geometry::Transform;

use crate::store::NewInstance;
use crate::tables::ViewRecord;
use crate::{CellId, CellView, Database, Instance, InstanceId, Refusal, Result, ViewId, ViewKind};

/// Where the record of a placed cell leads.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LayoutLink {
    /// Nothing is recorded, as for everything that was drawn by hand or imported.
    None,
    /// The instance of the schematic that it was placed for. This is the only state that anything follows.
    To(InstanceId),
    /// An instance is recorded, and it leads nowhere now: it was removed, or there is another one with its number.
    Gone(InstanceId),
}

impl Database {
    /// Place a cell in a layout for an instance in the schematic of the same cell, and record that instance. The placed cell
    /// gets the name of the instance, so there can be one for each. The other checks are those of [`Self::place_instance`].
    ///
    /// Whether the cell is what the instance asks for is not checked here.
    pub fn place_for(&mut self, layout: ViewId, master: CellId, placed_for: InstanceId, transform: Transform) -> Result<InstanceId> {
        const WHAT: &str = "database::Database::place_for";
        let view = self.view(layout)?;
        if view.kind != ViewKind::Layout {
            return Err(Refusal::invalid(WHAT, format!("{layout:?} is a {} and no layout", view.kind)));
        }
        let missing = || Refusal::invalid(WHAT, format!("no instance {placed_for:?} in the schematic of {:?}, whose layout this is", view.cell));
        let name = self.schematic_of(view.cell).and_then(|schematic| schematic.instances.get(&placed_for)).ok_or_else(missing)?.name.clone();
        self.place(WHAT, layout, NewInstance { master, name: &name, transform, array: None, placed_for: Some(placed_for) })
    }

    /// Where the record of a placed cell leads. In a view that is no layout it leads nowhere, and neither does that of an
    /// array.
    pub fn layout_link(&self, layout: ViewId, placed: InstanceId) -> Result<LayoutLink> {
        const WHAT: &str = "database::Database::layout_link";
        let view = self.view(layout)?;
        let placed = view.instances.get(&placed).ok_or_else(|| Refusal::invalid(WHAT, format!("no instance {placed:?} in {layout:?}")))?;
        Ok(self.link_of(view, placed))
    }

    /// The placed cell whose record leads to this instance of the schematic. Names are unique in a view, so there is at most
    /// one.
    pub fn placed_layout_of(&self, layout: ViewId, instance: InstanceId) -> Result<Option<InstanceId>> {
        let view = self.view(layout)?;
        let Some(meant) = self.schematic_of(view.cell).and_then(|schematic| schematic.instances.get(&instance)) else { return Ok(None) };
        let placed = self.instance_named(layout, &meant.name).filter(|placed| self.link_of(view, placed) == LayoutLink::To(instance));
        Ok(placed.map(|placed| placed.id))
    }

    pub(crate) fn link_of(&self, view: &CellView, placed: &Instance) -> LayoutLink {
        let Some(target) = placed.placed_for else { return LayoutLink::None };
        let is_same = |schematic: &ViewRecord| schematic.instances.get(&target).is_some_and(|instance| instance.name == placed.name);
        let leads = view.kind == ViewKind::Layout && placed.array.is_none() && self.schematic_of(view.cell).is_some_and(is_same);
        if leads { LayoutLink::To(target) } else { LayoutLink::Gone(target) }
    }

    /// The instance with this name in a view. It takes no search through the view.
    pub(crate) fn instance_named(&self, view: ViewId, name: &str) -> Option<&Instance> {
        self.tables.views().get(&view)?.instance_named(name)
    }

    fn schematic_of(&self, cell: CellId) -> Option<&ViewRecord> {
        let views = &self.tables.cells().get(&cell)?.views;
        views.iter().filter_map(|view| self.tables.views().get(view)).map(|view| &**view).find(|view| view.kind == ViewKind::Schematic)
    }
}

#[cfg(test)]
mod tests;
