//! Physical design file formats: GDSII, OASIS, LEF and DEF, with lossless-or-reported import
//!
//! - Design: DESIGN_SPEC.md §12.1
//! - Milestone: M1
//! - Reuse: Write from the published format specifications only; never read KLayout's readers (GPL, AGENTS.md).
//!
//! **Status:** GDSII import and export are implemented for boundaries at any angle, wires, labels, references
//! and arrays. Import divides boundaries that touch themselves, such as a ring with a cut line to its hole,
//! and accepts files padded with null bytes. Reading and writing OASIS, LEF and DEF are planned.
#![allow(unused_variables)] // Stub parameters. Remove once this crate's functions are implemented.

use std::collections::BTreeMap;
use std::io::{Read, Write};

use siliconcraft_database::{CellId, Database, LibraryId};
use siliconcraft_pdk::{GdsLayer, LayerId};
pub use siliconcraft_refusal::{Refusal, Result};

mod gds;

pub use gds::{encode_gds, read_gds, write_gds};

/// A kind of record an importer could not represent. Nothing is dropped silently (DESIGN_SPEC.md §12.2).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UnsupportedRecord {
    pub format: &'static str,
    /// The record and what it belongs to, such as `PRESENTATION on TEXT`.
    pub record: String,
    /// How many of them the input has. An importer counts them instead of listing each one, so a
    /// report stays small however large the input is.
    pub count: u64,
    /// Where the first one is.
    pub location: String,
    /// Whether the design still holds the original information in another form.
    pub preserved: bool,
}

/// What an import did.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ImportReport {
    pub cells: Vec<CellId>,
    /// What the design represents in another way than the input did, with the same geometry.
    pub warnings: Vec<String>,
    /// What the input has and the design does not.
    pub unsupported: Vec<UnsupportedRecord>,
}

/// How large the records of a GDSII export may be, and which names and layer numbers it may use.
/// The syntax is that of Release 6 in every case.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum GdsLimits {
    /// Everything the Release 6 manual limits: layer and type numbers from 0 to 63, names of 1 to 32
    /// letters, digits and `_` (also `$` and `?` for structures), 200 coordinate pairs in an element,
    /// and 512 characters in a label.
    Release6,
    /// Layer and type numbers from 0 to 65535, and names of any printable ASCII characters except
    /// spaces, as current tools write them. Elements and labels keep to the Release 6 sizes.
    #[default]
    Current,
    /// As [`Self::Current`], with elements and labels as large as one record can hold: 8191
    /// coordinate pairs or 65530 characters. A reader that keeps to Release 6 may refuse them.
    LongRecords,
}

/// GDSII export options.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GdsOptions {
    pub library_name: String,
    /// The top layout cell to export. Exactly one is required. Reachable masters are included.
    pub top_cells: Vec<CellId>,
    /// The writer supports 1000 database units per micrometre user unit on the native 1 nm grid.
    pub db_units_per_user_unit: u32,
    /// GDSII layer and datatype pairs for the native layers used by the exported hierarchy.
    /// Used layers must map to distinct pairs. The datatype is also the text type of labels.
    pub layer_map: BTreeMap<LayerId, GdsLayer>,
    /// Sizes, numbers and names allowed in the stream.
    pub limits: GdsLimits,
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
