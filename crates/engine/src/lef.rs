//! Abstracts of cells from and to LEF files.

use std::collections::BTreeMap;
use std::io::Read;
use std::path::Path;

use siliconcraft_commands::{ChangeSet, Created};
use siliconcraft_database::{AbstractDefinition, CellView, LibraryId, PinDefinition, Revision};
use siliconcraft_formats::{LefOptions, encode_lef, read_lef};
use siliconcraft_geometry::Rect;

use crate::{
    CellId, Command, Geometry, LayerId, LefLayer, Origin, Point, Refusal, Result, Session, Transaction, UnsupportedRecord, ViewKind, storage,
};

/// The most pairs that one import compares: a pin shape with a layout shape, or two segments of one wire to find
/// its bounds. One pair takes some nanoseconds.
const MAX_COMPARISONS: u64 = 1 << 26;

/// What a LEF import added to the design, and what the file said that the design does not.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LefImport {
    pub changes: ChangeSet,
    /// Cells that the library did not have, in the order of the file.
    pub new_cells: Vec<CellId>,
    /// Cells that the library had, and that now have an abstract view too.
    pub extended_cells: Vec<CellId>,
    /// What the design represents in another way than the file did or had to assume, and pins that do not lie on
    /// the metal of their cell's layout.
    pub warnings: Vec<String>,
    /// Kinds of statement in the file that have no place in the design, with how often each occurs.
    pub not_kept: Vec<UnsupportedRecord>,
}

/// What a LEF export wrote.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LefExport {
    pub bytes: usize,
    /// In the order of the file.
    pub cells: Vec<CellId>,
    /// The other cells of the library, if the export was of all abstracts.
    pub without_abstract: Vec<CellId>,
}

/// Counts something about cells, with the first of them.
#[derive(Default)]
struct Tally {
    count: u64,
    first: String,
}

impl Tally {
    fn add(&mut self, first: impl FnOnce() -> String) {
        if self.count == 0 {
            self.first = first();
        }
        self.count += 1;
    }

    fn warning(self, what: &str) -> Option<String> {
        (self.count > 0).then(|| format!("{what}: {}, first {}", self.count, self.first))
    }
}

impl Session {
    /// Add the macros of a LEF file to the cells of the named library, in one undoable transaction. A cell
    /// that the library has by exactly that name gets an abstract view. Other names become new cells.
    ///
    /// The whole import is refused if one of the cells has an abstract already, or has a layout and the file
    /// does not say that the two share coordinates. So import a layout before its abstract. The technology part
    /// of the file is counted and not compared with the PDK.
    ///
    /// Show the warnings and what was not kept to the person who asked for the import: the audit log and the
    /// design do not record them.
    pub fn import_lef<R: Read>(
        &mut self,
        library: &str,
        input: R,
        layers: &BTreeMap<String, LefLayer>,
        base: Revision,
        origin: Origin,
    ) -> Result<LefImport> {
        let library_id = self.import_target("engine::Session::import_lef", library, base)?;
        let file = read_lef(input, layers)?;
        let mut warnings = file.warnings;
        warnings.extend(self.compare_with_layouts(library_id, &file.macros, MAX_COMPARISONS));
        let changes = self.execute(Transaction {
            label: format!("Import LEF into {library:?}"),
            origin,
            base,
            commands: vec![Command::AppendAbstracts { library: library_id, abstracts: file.macros }],
        })?;
        let created = |object: &Created| if let Created::Cell(cell) = object { Some(*cell) } else { None };
        let new_cells: Vec<_> = changes.created.iter().filter_map(created).collect();
        // New cells get rising ids.
        let extended_cells = changes.cells.iter().copied().filter(|cell| new_cells.binary_search(cell).is_err()).collect();
        Ok(LefImport { changes, new_cells, extended_cells, warnings, not_kept: file.unsupported })
    }

    /// What to say about cells that have a layout. The pins are compared with its shapes by their bounds only,
    /// which shows a file of other cells or with other coordinates, and does not prove that it fits.
    pub(crate) fn compare_with_layouts(&self, library: LibraryId, macros: &[AbstractDefinition], mut comparisons: u64) -> Vec<String> {
        let (mut unsaid, mut missing, mut skipped) = (Tally::default(), Tally::default(), Tally::default());
        for definition in macros {
            let Some(layout) = self.layout_of(library, &definition.name) else {
                continue;
            };
            let cell = || format!("cell {:?}", definition.name);
            if definition.foreign.is_none() {
                unsaid.add(cell);
            }
            match pins_off_layout(definition, layout, &mut comparisons) {
                Some(pins) => pins.iter().for_each(|pin| missing.add(|| format!("pin {:?} of {}", pin.name, cell()))),
                None => skipped.add(cell),
            }
        }
        let warnings = [
            unsaid.warning("cells whose layout and abstract are taken to share coordinates, because the file has no FOREIGN for them"),
            missing.warning("pins with no layout shape under them on the same layer"),
            skipped.warning("cells whose pins were not compared with their layout, because it places other cells or is too large or unusual"),
        ];
        warnings.into_iter().flatten().collect()
    }

    fn layout_of(&self, library: LibraryId, name: &str) -> Option<&CellView> {
        let cell = self.database.find_cell(library, name).ok()?;
        let view = self.database.find_view(cell, ViewKind::Layout).ok()??;
        self.database.view(view).ok()
    }

    /// Publish abstracts of the named library as a new LEF file, without changing the project. Without `cells`,
    /// every cell of the library that has an abstract is written, and the result lists the others.
    ///
    /// The file has no technology part. Its lengths have up to three decimals, so a program that reads it with
    /// another technology file needs at least 1000 database units per micrometre there.
    pub fn export_lef_file(&self, library: &str, cells: &[&str], layer_map: BTreeMap<LayerId, String>, destination: &Path) -> Result<LefExport> {
        const WHAT: &str = "engine::Session::export_lef_file";
        let target = self.library_named(WHAT, library)?;
        let (mut chosen, mut without_abstract) = (Vec::new(), Vec::new());
        if cells.is_empty() {
            for &cell in &target.cells {
                let has_abstract = self.database.find_view(cell, ViewKind::Abstract)?.is_some();
                if has_abstract { chosen.push(cell) } else { without_abstract.push(cell) }
            }
            if chosen.is_empty() {
                return Err(Refusal::invalid(WHAT, format!("no cell of library {library:?} has an abstract")));
            }
        } else {
            chosen = cells.iter().map(|name| self.database.find_cell(target.id, name)).collect::<Result<_>>()?;
        }
        chosen.sort_unstable();
        let options = LefOptions { cells: chosen, layer_map };
        let bytes = encode_lef(&self.database, &options)?;
        storage::publish_export(&self.dir, destination, &bytes)?;
        Ok(LefExport { bytes: bytes.len(), cells: options.cells, without_abstract })
    }
}

/// The pins of an abstract that have shapes, none of which overlaps the bounds of a layout shape on its layer.
/// Shapes that only touch do not overlap. Returns `None` if that cannot be said, because the layout places
/// other cells, a shape has no bounds, or there are more than `comparisons` pairs to look at.
fn pins_off_layout<'a>(definition: &'a AbstractDefinition, layout: &CellView, comparisons: &mut u64) -> Option<Vec<&'a PinDefinition>> {
    if !layout.instances.is_empty() {
        return None;
    }
    let mut drawn: BTreeMap<LayerId, Vec<Rect>> = BTreeMap::new();
    for shape in layout.shapes.values().filter(|shape| !matches!(shape.geometry, Geometry::Label { .. })) {
        drawn.entry(shape.layer).or_default().push(bounds(&shape.geometry, comparisons)?);
    }
    let mut missing = Vec::new();
    for pin in definition.pins.iter().filter(|pin| !pin.ports.is_empty()) {
        let mut found = false;
        for (layer, geometry) in pin.ports.iter().flatten() {
            let bounds = bounds(geometry, comparisons)?;
            let shapes = drawn.get(layer).map_or(&[][..], Vec::as_slice);
            let hit = shapes.iter().position(|shape| overlap(shape, &bounds));
            *comparisons = comparisons.checked_sub(hit.map_or(shapes.len(), |index| index + 1) as u64)?;
            if hit.is_some() {
                found = true;
                break;
            }
        }
        if !found {
            missing.push(pin);
        }
    }
    Some(missing)
}

/// The bounds of a shape, if it has any and `comparisons` is enough to find them. The outline of a wire
/// compares every two of its segments.
fn bounds(geometry: &Geometry, comparisons: &mut u64) -> Option<Rect> {
    if let Geometry::Path(path) = geometry {
        let points = path.points.len() as u64;
        *comparisons = comparisons.checked_sub(points.saturating_mul(points) / 2)?;
    }
    geometry.bounding_box().ok()
}

/// Whether two rectangles share some area.
fn overlap(a: &Rect, b: &Rect) -> bool {
    let within = |a: Point, b: Point| a.x < b.x && a.y < b.y;
    within(a.min, b.max) && within(b.min, a.max)
}
