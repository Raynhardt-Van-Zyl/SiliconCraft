//! The transistors of a layout, and their comparison with a netlist (DESIGN_SPEC.md §4.4).

use siliconcraft_lvs as lvs;

use crate::{CompareOptions, Extraction, LvsReport, LvsSource, Result, Session, ViewId};

impl Session {
    /// Recognise the transistors of a layout view and everything placed under it, including unsaved edits, with
    /// the devices of the verified technology.
    ///
    /// Reads the whole hierarchy each time. The result is a snapshot: its provenance names the revision and the
    /// PDK lock, and later edits don't change it. It lists what was not understood, and gives a netlist
    /// only if that is nothing. [`siliconcraft_lvs::extract_netlist`] says what is refused.
    pub fn extract_layout_netlist(&self, view: ViewId) -> Result<Extraction> {
        lvs::extract_netlist(&self.database, view, self.technology()?)
    }

    /// Extract the netlist of a layout view and compare it with a schematic netlist. The report leads
    /// back to the layout through the extraction: [`Extraction::device`] and [`Extraction::net`] take its names.
    ///
    /// The verdict is a match only if the whole layout was understood. See [`siliconcraft_lvs::compare_layout`].
    pub fn run_lvs(&self, view: ViewId, schematic: LvsSource<'_>, options: &CompareOptions) -> Result<(Extraction, LvsReport)> {
        let layout = self.extract_layout_netlist(view)?;
        let report = lvs::compare_layout(&layout, schematic, options)?;
        Ok((layout, report))
    }
}
