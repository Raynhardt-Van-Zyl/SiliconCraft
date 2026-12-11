//! Physical design file formats: GDSII, OASIS, LEF and DEF, with lossless-or-reported import
//!
//! - Design: DESIGN_SPEC.md §12.1
//! - Milestone: M1
//! - Reuse: Write from the published format specifications only; never read KLayout's readers (GPL, AGENTS.md).
//!
//! **Status:** flat GDSII export is implemented. The other format operations are planned.
#![allow(unused_variables)] // Stub parameters. Remove once this crate's functions are implemented.

use std::collections::BTreeMap;
use std::io::{Read, Write};

use siliconcraft_database::{CellId, Database, LibraryId};
use siliconcraft_pdk::{GdsLayer, LayerId};
pub use siliconcraft_refusal::{Refusal, Result};

mod gds;

pub use gds::write_gds;

/// A record an importer could not represent. Nothing is dropped silently (DESIGN_SPEC.md §12.2).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UnsupportedRecord {
    pub format: &'static str,
    pub record: String,
    pub location: String,
    pub preserved: bool,
}

/// What an import did.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ImportReport {
    pub cells: Vec<CellId>,
    pub warnings: Vec<String>,
    pub unsupported: Vec<UnsupportedRecord>,
}

/// GDSII export options.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GdsOptions {
    pub library_name: String,
    /// The layout cell to export. Flat GDSII export requires exactly one cell.
    pub top_cells: Vec<CellId>,
    /// The writer supports 1000 database units per micrometre user unit on the native 1 nm grid.
    pub db_units_per_user_unit: u32,
    /// GDSII layer and datatype pairs for the native layers used by the exported cell.
    /// Used layers must map to distinct pairs, each with a layer and datatype in `0..=63`.
    pub layer_map: BTreeMap<LayerId, GdsLayer>,
}

/// TODO(M1): Read a GDSII stream into a library.
pub fn read_gds<R: Read>(input: R, database: &mut Database, library: LibraryId) -> Result<ImportReport> {
    Err(Refusal::not_implemented("formats::read_gds", "§12.1"))
}

/// TODO(M1): Read an OASIS file.
pub fn read_oasis<R: Read>(input: R, database: &mut Database, library: LibraryId) -> Result<ImportReport> {
    Err(Refusal::not_implemented("formats::read_oasis", "§12.1"))
}

/// TODO(M1): Write an OASIS file.
pub fn write_oasis<W: Write>(database: &Database, top_cells: &[CellId], output: W) -> Result<()> {
    Err(Refusal::not_implemented("formats::write_oasis", "§12.1"))
}

/// TODO(M1): Read LEF technology and cell abstracts.
pub fn read_lef(text: &str, database: &mut Database, library: LibraryId) -> Result<ImportReport> {
    Err(Refusal::not_implemented("formats::read_lef", "§12.1"))
}

/// TODO(M1): Write a cell's abstract as LEF.
pub fn write_lef(database: &Database, cell: CellId) -> Result<String> {
    Err(Refusal::not_implemented("formats::write_lef", "§12.1"))
}

/// TODO(M1): Read a DEF placement and routing.
pub fn read_def(text: &str, database: &mut Database, library: LibraryId) -> Result<ImportReport> {
    Err(Refusal::not_implemented("formats::read_def", "§12.1"))
}

/// TODO(M1): Write a cell as DEF.
pub fn write_def(database: &Database, cell: CellId) -> Result<String> {
    Err(Refusal::not_implemented("formats::write_def", "§12.1"))
}
