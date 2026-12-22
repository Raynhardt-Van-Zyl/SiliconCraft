//! The nets of a layout, extracted from its geometry (DESIGN_SPEC.md §6.2).

use siliconcraft_connectivity as connectivity;
use siliconcraft_database::Instance;

use crate::{Connectivity, PathStep, Refusal, Result, Session, ViewId};

impl Session {
    /// Extract the nets of a layout view and everything placed under it, including unsaved edits,
    /// with the conducting layers and vias of the verified technology.
    ///
    /// Reads the whole hierarchy each time. The result is a snapshot: its provenance names the
    /// revision and the PDK lock, and later edits don't change it.
    /// [`siliconcraft_connectivity::extract`] says what connects and what is refused.
    pub fn extract_nets(&self, view: ViewId) -> Result<Connectivity> {
        connectivity::extract(&self.database, view, self.technology()?)
    }

    /// The instances on the way down from a view to a placed shape, outermost first, one for each
    /// step of its path. They have the names to show for it.
    ///
    /// The path is followed in the current design. A path from an older snapshot is refused if one
    /// of its placements or array elements is gone.
    pub fn instances_on_path(&self, view: ViewId, path: &[PathStep]) -> Result<Vec<&Instance>> {
        const WHAT: &str = "engine::Session::instances_on_path";
        let top = self.database.view(view)?;
        let mut here = Some(top);
        let mut instances = Vec::with_capacity(path.len());
        for step in path {
            let element = |instance: &&Instance| {
                let (columns, rows) = instance.array.map_or((1, 1), |array| (array.columns, array.rows));
                step.column < columns && step.row < rows
            };
            let instance = here.and_then(|view| view.instances.get(&step.instance)).filter(element);
            let instance = instance.ok_or_else(|| Refusal::invalid(WHAT, format!("{step:?} is not placed on this path of {view:?}")))?;
            here = self.database.find_view(instance.master, top.kind)?.map(|view| self.database.view(view)).transpose()?;
            instances.push(instance);
        }
        Ok(instances)
    }
}
