//! Layouts from and to OASIS files.

use std::collections::BTreeMap;
use std::io::Read;
use std::path::Path;

use siliconcraft_database::Revision;
use siliconcraft_formats::{OasisOptions, encode_oasis, read_oasis};

use crate::{GdsLayer, LayerId, LayoutImport, Origin, Result, Session, storage};

impl Session {
    /// Append layouts from an OASIS file to the named project library in one undoable transaction.
    ///
    /// The rules are those of [`Self::import_gds`], and `layer_map` has the layers and datatypes of the file. Show the
    /// warnings and what was not kept to the person who asked for the import: the audit log and the design do not
    /// record them.
    pub fn import_oasis<R: Read>(
        &mut self,
        library: &str,
        input: R,
        layer_map: &BTreeMap<GdsLayer, LayerId>,
        base: Revision,
        origin: Origin,
    ) -> Result<LayoutImport> {
        self.import_layouts("engine::Session::import_oasis", "OASIS", library, base, origin, |incoming, library| {
            read_oasis(input, incoming, library, layer_map)
        })
    }

    /// Encode one layout cell and its reachable masters as OASIS. The library and cell names select an exact cell in
    /// this session's design.
    pub fn export_oasis(&self, library: &str, cell: &str, layer_map: BTreeMap<LayerId, GdsLayer>) -> Result<Vec<u8>> {
        let library = self.library_named("engine::Session::export_oasis", library)?;
        let cell = self.database.find_cell(library.id, cell)?;
        encode_oasis(&self.database, &OasisOptions { top_cells: vec![cell], layer_map })
    }

    /// Publish a validated OASIS export to a new file without changing the native project.
    /// Returns the number of bytes published.
    pub fn export_oasis_file(&self, library: &str, cell: &str, layer_map: BTreeMap<LayerId, GdsLayer>, destination: &Path) -> Result<usize> {
        let bytes = self.export_oasis(library, cell, layer_map)?;
        storage::publish_export(&self.dir, destination, &bytes)?;
        Ok(bytes.len())
    }
}
