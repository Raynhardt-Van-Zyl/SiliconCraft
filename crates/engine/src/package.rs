//! Adding a PDK package to a project that has none.
//!
//! The design comes first here, and the package has to fit it. So before anything is written, the design is compared
//! with the package. A project keeps its package, and no command renames or removes a cell or changes the layer of all
//! its shapes. So what could never be used with the package is refused, and what can be put right later is reported.
//!
//! | In the design | If it does not fit |
//! | --- | --- |
//! | The layers of all shapes and labels, in every view of every cell | Refused: rules and nets go by these numbers |
//! | Cells with a schematic or a symbol, against the names of the devices | Refused: a netlist could not tell the two apart |
//! | The library with the name of the package, which gets the cells of the devices | Refused if a device could have no cell there |
//! | Shapes off the manufacturing grid | Reported: [`Session::snap_shapes`] moves most of them and needs the package |
//!
//! What a schematic places is not compared: the netlist says what is wrong with an instance, and it can be removed.

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use siliconcraft_commands::{ChangeSet, History};
use siliconcraft_database::{Cell, CellView};
use siliconcraft_layout as layout;
use siliconcraft_pdk::{self as pdk, DeviceDef, LayerDef, PdkLock, Technology};
use siliconcraft_schematic::{self as schematic, layers};
use siliconcraft_storage as storage;

use crate::{Database, Event, Geometry, LayerId, Origin, Refusal, Result, Session, ViewKind, absolute_dir, package_name, quoted, schematics::reason};

const ADD_PACKAGE: &str = "engine::Session::add_package";
/// The most layers, cells of one layer, and cells with a device's name that a refusal lists.
const LISTED: usize = 10;
/// The outline of a wire takes quadratic time in its points. This is the most that is spent on all the wires of a
/// design, as the sum of the squares: a few seconds.
const MOST_OUTLINING: u64 = 1 << 30;
/// The most bytes of names that a [`PackageFit`] holds. Nothing limits the length of a name, and that of a library is
/// repeated for each of its cells.
const MOST_NAMES: usize = 1 << 26;
/// The most characters of what is wrong with one cell. It can list all the pins of a symbol.
const MOST_REASON: usize = 300;

/// How a design without a package fits one, for the person to look at.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PackageFit {
    pub lock: PdkLock,
    /// The layers that the design uses, in the order of the package, with the names that it gives them. Whether the
    /// design was drawn with these is for the person to say: a layer with the same number and another meaning can't be
    /// told apart.
    pub layers: Vec<UsedLayer>,
    /// Layouts with shapes off the manufacturing grid of the package. [`Session::off_grid_shapes`] lists these. Like that
    /// function, the comparison leaves out labels, the positions of placed instances and every view that is no layout.
    pub off_grid: Vec<OffGridLayout>,
    /// Layouts that could not be compared with the grid.
    pub grid_unknown: Vec<UncheckedLayout>,
    /// Cells of the design that stand for the device of their name from now on.
    pub device_cells: Vec<CellName>,
}

/// A layer of a package that a design uses.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UsedLayer {
    pub layer: LayerDef,
    /// How many shapes and labels are on it, in all the views of all cells.
    pub shapes: usize,
}

/// A cell by its name.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CellName {
    pub library: String,
    pub cell: String,
}

/// A layout with shapes off the grid.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OffGridLayout {
    pub name: CellName,
    pub shapes: usize,
}

/// A layout that could not be compared with the grid, and why.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UncheckedLayout {
    pub name: CellName,
    pub reason: String,
}

impl Session {
    /// Add a PDK package to a project that was made without one.
    ///
    /// The design is first compared with the package, as [`Self::compare_package`] does. If it fits, the project folder
    /// gets the technology lock and nothing else, in one step: after a crash at any moment the project has the package
    /// or it has none. Then this session has the technology loaded, as after [`Self::open_with_pdk`].
    ///
    /// Returns how the design fits, or `None` if this session knows that the project has this very package, which is no
    /// error. Then nothing changes except that the technology is loaded. If another program has added the same package
    /// meanwhile, the design is compared all the same. Another package is refused, and so is another version of the same
    /// one.
    ///
    /// This is no edit of the design. Unsaved changes stay unsaved, and the revision, the IDs and the audit log stay as
    /// they are. Undo and redo go on too and never take the package away, so the designs that they can bring back are
    /// compared as well. Every result that depends on a package names its lock, and there is none from before. Only after
    /// a save that failed can [`Self::saved_revision`] change, because this finds out what became of that save.
    ///
    /// It is a conflict if another program has saved something else since this session opened or saved the project. A
    /// session that had the project open before the package was added can't save any more until it adds the same package
    /// itself or opens the project again.
    ///
    /// After a file error the message and [`Self::summary`] say whether the project has the package.
    pub fn add_package(&mut self, package: &Path) -> Result<Option<PackageFit>> {
        let (technology, fit) = self.fit(package)?;
        let folder = absolute_dir(ADD_PACKAGE, package)?;
        let (had_one, earlier) = (self.project.technology().is_some(), self.saved.revision()?);
        let result = storage::add_technology(&self.dir, &mut self.project, &mut self.saved, &technology.lock);
        let revision = self.saved.revision()?;
        if revision != earlier && self.saved.opens() {
            self.publish(Event::Saved { revision });
        }
        let is_new = !had_one && self.project.technology().is_some();
        if result.is_ok() || is_new {
            self.technology = Some(technology);
            self.package = Some(folder);
        }
        if let (true, Some(lock)) = (is_new, self.project.technology().cloned()) {
            self.publish(Event::PackageAdded { lock });
        }
        result.map(|()| fit)
    }

    /// Whether [`Self::add_package`] can add this package, and what a person should look at first. This changes nothing.
    ///
    /// Refused, with bounded lists of what is in the way: a layer that the package does not have, in a view of any kind
    /// and also in a cell that nothing places; a cell with a schematic or a symbol that has the name of a device and
    /// can't stand for it, or that has the name of a subcircuit of the model library; and a library that has the name of
    /// the package and can't hold its devices. This holds for the design with its unsaved changes, for the saved one and
    /// for those that undo and redo can bring back. A report that would hold more than 64 MiB of names is refused too.
    pub fn compare_package(&self, package: &Path) -> Result<Option<PackageFit>> {
        self.fit(package).map(|(_, fit)| fit)
    }

    fn fit(&self, package: &Path) -> Result<(Technology, Option<PackageFit>)> {
        let technology = pdk::load(package)?;
        if let Some(lock) = self.project.technology() {
            if let Some(difference) = other_package(lock, &technology.lock, package) {
                let reason = format!("{difference}. A project can't change to another package or to another version of its package");
                return Err(Refusal::invalid(ADD_PACKAGE, reason));
            }
            return Ok((technology, None));
        }
        // The advice of each problem is for the design as it is now. Another one is out of the way with less.
        let does_not_fit = |whose: &str, problems: Vec<Problem>, instead: Option<&str>| {
            let package = package_name(&technology.lock);
            let advice = |problem: &Problem| instead.is_none().then_some(problem.advice);
            let sentences = problems.iter().flat_map(|problem| [Some(problem.what.as_str()), advice(problem)]).chain([instead]).flatten();
            let text = sentences.filter(|sentence| !sentence.is_empty()).collect::<Vec<_>>().join(". ");
            Refusal::invalid(ADD_PACKAGE, format!("the PDK package {package} does not fit {whose}, and nothing was added. {text}"))
        };
        let current = &self.database;
        let found = problems(current, &technology, current.cells())?;
        if !found.is_empty() {
            return Err(does_not_fit("the design", found, None));
        }
        for saved in self.saved.known().filter(|saved| *saved != current) {
            let found = problems(saved, &technology, saved.cells())?;
            if !found.is_empty() {
                return Err(does_not_fit("the design that is saved", found, Some("Save the project first")));
            }
        }
        for travel in [History::undo, History::redo] {
            let (mut history, mut design) = (self.history.clone(), current.clone());
            while let Some(ChangeSet { cells, .. }) = travel(&mut history, &mut design, Origin::Person)? {
                // The other cells are those of the design before this step.
                let changed = cells.into_iter().filter_map(|cell| design.cell(cell).ok());
                let found = problems(&design, &technology, changed)?;
                if !found.is_empty() {
                    let advice = "Save the project and open it again, which forgets the edits that can be undone and made again";
                    return Err(does_not_fit("a design that undo or redo can bring back", found, Some(advice)));
                }
            }
        }
        let fit = describe(current, &technology, MOST_NAMES)?;
        Ok((technology, Some(fit)))
    }
}

/// In what way a package is not the one of the project, or `None` if it is.
pub(crate) fn other_package(expected: &PdkLock, actual: &PdkLock, package: &Path) -> Option<String> {
    if expected.is_same_package(actual) {
        return None;
    }
    let folder = package.display();
    let found = if expected.name == actual.name && expected.version == actual.version {
        format!("the package in {folder} has the same name and version, but not the same files")
    } else {
        format!("{folder} holds another one, {}", package_name(actual))
    };
    Some(format!(
        "the project has the PDK package {} (SHA-256 {}), and {found} (SHA-256 {})",
        package_name(expected),
        expected.sha256.escape_debug(),
        actual.sha256
    ))
}

/// How many shapes a view has on each layer. The numbers for the parts of a drawing in schematics and symbols are not
/// layers of a PDK (ADR 0003).
fn layers_in(view: &CellView) -> BTreeMap<LayerId, usize> {
    const DRAWING: [LayerId; 5] = [layers::WIRE, layers::JUNCTION, layers::LABEL, layers::PIN, layers::GRAPHIC];
    let is_drawing = matches!(view.kind, ViewKind::Schematic | ViewKind::Symbol);
    let mut found = BTreeMap::new();
    for shape in view.shapes.values().filter(|shape| !(is_drawing && DRAWING.contains(&shape.layer))) {
        *found.entry(shape.layer).or_default() += 1;
    }
    found
}

/// Something that rules a package out.
struct Problem {
    what: String,
    /// What a person can do about it, or nothing.
    advice: &'static str,
}

/// What rules a package out about these cells of a design, and about its libraries. Nothing limits the length of a name or
/// how many cells there are, so only what the message lists is put into words.
fn problems<'a>(design: &'a Database, technology: &Technology, cells: impl Iterator<Item = &'a Cell>) -> Result<Vec<Problem>> {
    let declared: BTreeSet<LayerId> = technology.layers.iter().map(|layer| layer.id).collect();
    let mut missing: BTreeMap<LayerId, Vec<&Cell>> = BTreeMap::new();
    let (mut names, mut clashes) = (Vec::new(), 0);
    for cell in cells {
        for &view in &cell.views {
            for layer in layers_in(design.view(view)?).into_keys().filter(|layer| !declared.contains(layer)) {
                let users = missing.entry(layer).or_default();
                // The views of a cell are read one after the other.
                if users.last().is_none_or(|last| last.id != cell.id) {
                    users.push(cell);
                }
            }
        }
        if let Some(refusal) = name_problem(design, technology, cell)? {
            clashes += 1;
            if names.len() < LISTED {
                let (mut why, name) = (reason(refusal), cell_name(design, cell)?);
                if let Some((end, _)) = why.char_indices().nth(MOST_REASON) {
                    why.replace_range(end.., "...");
                }
                names.push(format!("{name} ({why})"));
            }
        }
    }
    let mut problems = Vec::new();
    if !missing.is_empty() {
        let layers = missing.iter().take(LISTED).map(|(layer, users)| {
            let cells = users.iter().take(LISTED).map(|cell| Ok(cell_name(design, cell)?.to_string())).collect::<Result<Vec<_>>>()?;
            Ok(format!("layer {} in {}", layer.0, listed(&cells, users.len(), ", ", "cells")))
        });
        let layers = listed(&layers.collect::<Result<Vec<_>>>()?, missing.len(), "; ", "layers");
        problems.push(Problem {
            what: format!("It does not have every layer that the design uses: {layers}"),
            advice: "The numbers have to be those of the package, so import the layout into a new project that is made with the package and map \
                     them there",
        });
    }
    if clashes > 0 {
        problems.push(Problem {
            what: format!("Cells have names that the package uses: {}", listed(&names, clashes, "; ", "cells")),
            advice: "No command renames a cell, so draw it with another name in a new project that is made with the package",
        });
    }
    problems.extend(library_problem(design, technology).map(|what| Problem { what, advice: "" }));
    Ok(problems)
}

/// Why a cell is in the way of the devices of a package.
///
/// A cell without a schematic and with the exact name of a device stands for that device in a netlist, in whatever library it
/// is. Any other cell of a schematic may not have such a name in any case, as in a project that was made with the package:
/// [`Session::create_schematic`] refuses it there. A cell that has only a layout is in no netlist, so its name does not
/// matter, except where the cell of the device has to be.
fn name_problem(design: &Database, technology: &Technology, cell: &Cell) -> Result<Option<Refusal>> {
    let in_schematics = design.find_view(cell.id, ViewKind::Schematic)?.is_some() || design.find_view(cell.id, ViewKind::Symbol)?.is_some();
    let library = design.library(cell.library)?;
    Ok(match technology.devices.iter().find(|device| device.name == cell.name) {
        Some(device) if in_schematics || library.name == technology.lock.name => schematic::check_device_cell(design, cell.id, device).err(),
        // A name that no netlist can have clashes with nothing in one.
        None if in_schematics && schematic::check_cell_name(&cell.name, &[]).is_ok() => {
            schematic::check_cell_name(&cell.name, &technology.devices).err()
        }
        _ => None,
    })
}

/// The library with the name of the package gets a cell for every device that is placed.
fn library_problem(design: &Database, technology: &Technology) -> Option<String> {
    let library = design.libraries().find(|library| library.name == technology.lock.name && library.read_only)?;
    let has_cell = |device: &DeviceDef| design.find_cell(library.id, &device.name).is_ok();
    let device = technology.devices.iter().find(|device| !has_cell(device))?;
    let (library, device) = (quoted(&library.name), quoted(&device.name));
    Some(format!("Library {library} would get the cells of its devices, but it is read-only and has none for {device}"))
}

/// What a person should look at, if the names of the cells in it take no more bytes than this.
pub(crate) fn describe(design: &Database, technology: &Technology, most_names: usize) -> Result<PackageFit> {
    let mut used: BTreeMap<LayerId, usize> = BTreeMap::new();
    let (mut off_grid, mut grid_unknown, mut device_cells) = (Vec::new(), Vec::new(), Vec::new());
    let (mut outlining, mut room) = (MOST_OUTLINING, most_names);
    let mut name_of = |cell: &Cell| {
        let needed = design.library(cell.library)?.name.len().saturating_add(cell.name.len());
        room = room.checked_sub(needed).ok_or_else(|| {
            let cells = "cells that are off the grid of the package, can't be compared with it or stand for a device";
            Refusal::unsupported(
                ADD_PACKAGE,
                format!("the report has to name {cells}, and the names take more than {most_names} bytes. Nothing was added"),
            )
        })?;
        cell_name(design, cell)
    };
    for cell in design.cells() {
        for &view in &cell.views {
            for (layer, shapes) in layers_in(design.view(view)?) {
                *used.entry(layer).or_default() += shapes;
            }
        }
        if let Some(view) = design.find_view(cell.id, ViewKind::Layout)? {
            match off_grid_shapes(design.view(view)?, design, technology, &mut outlining) {
                Ok(0) => {}
                Ok(shapes) => off_grid.push(OffGridLayout { name: name_of(cell)?, shapes }),
                Err(refusal) => grid_unknown.push(UncheckedLayout { name: name_of(cell)?, reason: reason(refusal) }),
            }
        }
        // The other cells with such a name have been refused.
        let has_symbol = design.find_view(cell.id, ViewKind::Symbol)?.is_some();
        if has_symbol && technology.devices.iter().any(|device| device.name == cell.name) {
            device_cells.push(name_of(cell)?);
        }
    }
    let layers = technology.layers.iter().filter_map(|layer| Some(UsedLayer { layer: layer.clone(), shapes: *used.get(&layer.id)? })).collect();
    Ok(PackageFit { lock: technology.lock.clone(), layers, off_grid, grid_unknown, device_cells })
}

/// How many shapes of a layout are off the grid, if that does not take too long.
fn off_grid_shapes(view: &CellView, design: &Database, technology: &Technology, outlining: &mut u64) -> Result<usize> {
    let points = view.shapes.values().map(|shape| if let Geometry::Path(path) = &shape.geometry { path.points.len() as u64 } else { 0 });
    let needed = points.fold(0, |sum: u64, points| sum.saturating_add(points.saturating_mul(points)));
    *outlining = outlining
        .checked_sub(needed)
        .ok_or_else(|| Refusal::unsupported(ADD_PACKAGE, "its wires have too many points to compare all of them with the grid here"))?;
    layout::off_grid(design, view.id, technology).map(|shapes| shapes.len())
}

/// In words, with long names cut.
impl std::fmt::Display for CellName {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "cell {} of library {}", quoted(&self.cell), quoted(&self.library))
    }
}

fn cell_name(design: &Database, cell: &Cell) -> Result<CellName> {
    Ok(CellName { library: design.library(cell.library)?.name.clone(), cell: cell.name.clone() })
}

/// The first few of so many things, and how many more there are.
fn listed(first: &[String], count: usize, separator: &str, things: &str) -> String {
    let more = count.saturating_sub(first.len());
    let rest = if more > 0 { format!("{separator}and {more} more {things}") } else { String::new() };
    first.join(separator) + &rest
}
