//! Placements that a layout file makes by name. The cell can come later in the file, so an import places everything
//! once it has all cells.

use siliconcraft_database::{ArraySpec, CellId, Database, ViewId};
use siliconcraft_geometry::Transform;

use crate::Result;

/// Place a cell in a view. No layout format has names for placements, so the instance gets one from its place among
/// those of its parent, counted from 1.
pub(crate) fn place(
    database: &mut Database,
    parent: ViewId,
    index: usize,
    master: CellId,
    transform: Transform,
    array: Option<ArraySpec>,
) -> Result<()> {
    let name = format!("reference_{index}");
    match array {
        Some(array) => database.place_array_instance(parent, master, &name, transform, array)?,
        None => database.place_instance(parent, master, &name, transform)?,
    };
    Ok(())
}
