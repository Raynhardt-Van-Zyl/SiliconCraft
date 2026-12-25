//! Merging two designs that people have both edited from a common one (`docs/adr/0008-merging-branches.md`).
//!
//! Both sides give the next free identifier to what they add, so one identifier can stand for different objects.
//! An earlier merge has also given new identifiers to objects of one side. So an identifier never decides here
//! whether two things are the same. A library, a cell and a view are the same in all versions if they have the
//! same names, which nothing changes, and two views hold the same if they do so apart from identifiers.
//!
//! Every view of the result is the whole view of one version. If both sides changed a view in different ways, the
//! merge stops, because two drawings that are each right can be a wrong one together. Ours keeps its identifiers.
//! What comes from theirs keeps the ones that ours has for it too, and gets new ones for the rest.
//!
//! A layout can say for which instance of the schematic a cell was placed. If the two views come together from two sides, the
//! layout goes on saying so only where the versions show that it is still that instance ([`LinkLoss`]).

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::sync::Arc;

use crate::{
    AbstractInfo, AbstractPin, Cell, CellId, CellView, Database, DatabaseParts, Instance, InstanceId, LaterPort, Library, LibraryId, Net, NetId,
    Port, PortId, Refusal, Result, Shape, ShapeId, ViewId, ViewKind,
};

mod links;

pub use links::{DroppedLink, LinkLoss};

const WHAT: &str = "database::merge";

/// Three designs that can each be loaded. Ours is the branch that the person is on.
#[derive(Debug, Clone, Copy)]
pub struct Versions<'a> {
    pub base: &'a Database,
    pub ours: &'a Database,
    pub theirs: &'a Database,
}

/// One of the two branches.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Side {
    Ours,
    Theirs,
}

const SIDES: [Side; 2] = [Side::Ours, Side::Theirs];

impl Side {
    fn other(self) -> Self {
        match self {
            Self::Ours => Self::Theirs,
            Self::Theirs => Self::Ours,
        }
    }
}

/// One of the three designs that a merge reads.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Version {
    Base,
    Ours,
    Theirs,
}

const VERSIONS: [Version; 3] = [Version::Base, Version::Ours, Version::Theirs];

impl From<Side> for Version {
    fn from(side: Side) -> Self {
        match side {
            Side::Ours => Self::Ours,
            Side::Theirs => Self::Theirs,
        }
    }
}

impl fmt::Display for Version {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Base => "base",
            Self::Ours => "ours",
            Self::Theirs => "theirs",
        })
    }
}

impl fmt::Display for Side {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        Version::from(*self).fmt(f)
    }
}

/// A cell by its exact names. The names are shared, because one can stand for very many objects.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct CellName {
    pub library: Arc<str>,
    pub cell: Arc<str>,
}

/// In words, with long names cut.
impl fmt::Display for CellName {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let quoted = |name: &str| match name.char_indices().nth(60) {
            Some((end, _)) => format!("{:?}...", &name[..end]),
            None => format!("{name:?}"),
        };
        write!(f, "cell {} of library {}", quoted(&self.cell), quoted(&self.library))
    }
}

/// A view by its cell and kind.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct ViewName {
    pub cell: CellName,
    pub kind: ViewKind,
}

/// What is the same object in every version.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub enum Place {
    Library(Arc<str>),
    Cell(CellName),
    View(ViewName),
}

/// A file of a project that holds objects, by the identifiers that its version has. Storage gives it a path.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum DocumentId {
    Library(LibraryId),
    View(ViewKind, ViewId),
}

/// Something in the files of a project that no version has.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Other {
    Place(Place),
    /// A view of a cell that the files do not name, because they do not fit together.
    View(ViewKind, ViewId),
}

/// Why the two sides cannot be merged, and where to look.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MergeConflict {
    pub problem: MergeProblem,
    /// The files that show it. Each has the identifiers of its own version.
    pub files: Vec<(Version, DocumentId)>,
}

/// What two sides did that does not fit together.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MergeProblem {
    /// Both sides have this view with different contents, and neither has those of base. Only here can the version of
    /// one side be taken.
    View(ViewName),
    /// `by` removed it, and the other side changed it or added something in it.
    Removed { place: Place, by: Side },
    /// A view of the result places a cell that `by` removed.
    PlacesRemoved { view: ViewName, instance: String, master: CellName, by: Side },
    /// Both sides made this library, and only one of the two is read-only.
    ReadOnly { library: Arc<str> },
    /// Cells that would contain themselves: the placements of one loop, each a view and the instance in it that goes on.
    Cycle { placements: Vec<(ViewName, String)> },
}

/// What a side did with something, compared with base.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Change {
    Added,
    Changed,
    Removed,
}

/// The objects `theirs..theirs + count` of theirs are `merged..merged + count` in the result.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct IdRun {
    pub theirs: u64,
    pub count: u64,
    pub merged: u64,
}

/// A cell that is neither in ours nor in theirs as it is in the result, with all that it places. So no result of a check
/// or a simulation describes it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CheckAgain {
    pub cell: CellName,
    /// The cells placed in its schematic whose symbol neither side had together with this schematic. Their pins can be
    /// at other places than the wires expect.
    pub redrawn: Vec<CellName>,
}

/// A merged design and what a person has to know about it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Merged {
    pub database: Database,
    /// What each side did, compared with base: ours first, and what a side removed before the rest. A library or a cell
    /// that was added or removed whole is one entry. What both sides did alike is there for each of them.
    pub changes: Vec<(Side, Place, Change)>,
    /// The versions of views that were left out because the other side was to be taken: whose, and of which view.
    pub left_out: Vec<(Side, ViewName)>,
    /// Libraries and cells that both sides made under one name. Each is one in the result.
    pub made_twice: Vec<Place>,
    /// The objects of theirs that have another identifier in the result, in the order of their old ones. It does not have
    /// the objects in a view that is as in ours and not as in theirs.
    pub renumbered: Vec<IdRun>,
    /// In the order of their names.
    pub check_again: Vec<CheckAgain>,
    /// The cells in layouts that no longer say for which instance of the schematic they were placed, by view and then by
    /// name. What is drawn is as it was.
    pub dropped_links: Vec<DroppedLink>,
}

/// What came of a merge.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MergeOutcome {
    Merged(Box<Merged>),
    /// At least one, first those about libraries, then about cells and then about views, each in the order of their names.
    /// A loop is only looked for when there is nothing else.
    Conflicts(Vec<MergeConflict>),
}

impl<'a> Versions<'a> {
    fn get(self, version: Version) -> &'a Database {
        match version {
            Version::Base => self.base,
            Version::Ours => self.ours,
            Version::Theirs => self.theirs,
        }
    }

    /// Refuse designs that are not a base and two branches that both went on from it, as when two of them were exchanged.
    /// That would drop the work of one side. `name` says what the message calls a version.
    pub fn check(self, name: impl Fn(Version) -> String) -> Result<()> {
        let invalid = |reason: String| Err(Refusal::invalid(WHAT, reason));
        for (one, two) in [(Version::Ours, Version::Base), (Version::Theirs, Version::Base), (Version::Ours, Version::Theirs)] {
            if self.get(one) == self.get(two) {
                return invalid(format!("{} and {} hold the same design, so there is nothing to merge", name(one), name(two)));
            }
        }
        for side in SIDES.map(Version::from) {
            let (here, base) = (self.get(side), self.base);
            if here.revision <= base.revision || here.next_id < base.next_id {
                return invalid(format!(
                    "{} is at revision {} with next_id {}, and {} at revision {} with next_id {}. A branch that went on from the base has a higher \
                     revision and no lower next_id. So two of the folders are exchanged, or this branch took the project back with Git. If it did, \
                     raise revision and next_id in the design.json of this folder above those of the base, and run this again",
                    name(side),
                    here.revision.0,
                    here.next_id,
                    name(Version::Base),
                    base.revision.0,
                    base.next_id
                ));
            }
        }
        Ok(())
    }

    /// The libraries, cells and views in the files of a project that none of the versions has with the same contents: the first
    /// `most` of them, and how many there are. A library or a cell with a new name is one, with all that is in it.
    ///
    /// The files need not fit together. A view that a version has with the same identifiers too is known whatever its cell is:
    /// Git puts the file of one branch beside the libraries of the other one.
    pub fn find_others(self, files: &DatabaseParts, most: usize) -> Result<(Vec<Other>, usize)> {
        let (mut others, mut count) = (Vec::new(), 0);
        // Names can be long, so only those that are asked for are copied.
        let mut add = |other: &dyn Fn() -> Other| {
            if count < most {
                others.push(other());
            }
            count += 1;
        };
        let versions = VERSIONS.map(|version| self.get(version));
        let libraries: BTreeSet<(&str, bool)> =
            versions.iter().flat_map(|there| there.libraries()).map(|library| (library.name.as_str(), library.read_only)).collect();
        for library in files.libraries.iter().filter(|library| !libraries.contains(&(library.name.as_str(), library.read_only))) {
            add(&|| Other::Place(Place::Library(library.name.as_str().into())));
        }

        // Every cell of the files with its identifier in each version. A library name can be long and have very many cells, so it
        // is looked up once for the library.
        let library_ids = versions.map(|there| there.libraries().map(|library| (library.name.as_str(), library.id)).collect::<BTreeMap<_, _>>());
        let cell_ids = versions.map(|there| there.cells().map(|cell| ((cell.library, cell.name.as_str()), cell.id)).collect::<BTreeMap<_, _>>());
        let libraries: BTreeMap<LibraryId, (&str, [Option<LibraryId>; 3])> = files
            .libraries
            .iter()
            .map(|library| (library.id, (library.name.as_str(), library_ids.each_ref().map(|ids| ids.get(library.name.as_str()).copied()))))
            .collect();
        // An identifier that two cells have says nothing.
        let mut cells: BTreeMap<CellId, Option<FileCell<'_>>> = BTreeMap::new();
        for cell in &files.cells {
            let &(library, in_versions) = libraries.get(&cell.library).ok_or_else(missing)?;
            let mut here = FileCell { library, name: &cell.name, in_versions: [None; 3] };
            for ((found, library), ids) in here.in_versions.iter_mut().zip(in_versions).zip(&cell_ids) {
                *found = library.and_then(|library| ids.get(&(library, here.name)).copied());
            }
            if here.is_new() && in_versions != [None; 3] {
                add(&|| Other::Place(Place::Cell(here.full_name())));
            }
            cells.entry(cell.id).and_modify(|cell| *cell = None).or_insert(Some(here));
        }

        for view in &files.views {
            let cell = cells.get(&view.cell).copied().flatten();
            if cell.is_some_and(FileCell::is_new) {
                continue;
            }
            let is_same = |there: &Database, version: usize| -> Result<bool> {
                if there.view(view.id).is_ok_and(|other| other == view) {
                    return Ok(true);
                }
                let counterpart = |cell: CellId| cells.get(&cell)?.as_ref()?.in_versions[version];
                let Some(cell) = counterpart(view.cell) else { return Ok(false) };
                let Some(other) = there.find_view(cell, view.kind)? else { return Ok(false) };
                Ok(same_contents(view, there.view(other)?, |here, there| counterpart(here) == Some(there)))
            };
            let mut is_known = false;
            for (version, there) in versions.into_iter().enumerate() {
                is_known = is_known || is_same(there, version)?;
            }
            if !is_known {
                let place = || cell.map(|cell| Place::View(ViewName { cell: cell.full_name(), kind: view.kind }));
                add(&|| place().map_or(Other::View(view.kind, view.id), Other::Place));
            }
        }
        Ok((others, count))
    }
}

/// A cell in the files of a project.
#[derive(Clone, Copy)]
struct FileCell<'a> {
    library: &'a str,
    name: &'a str,
    /// The cell with these names in each version.
    in_versions: [Option<CellId>; 3],
}

impl FileCell<'_> {
    /// Whether no version has a cell with these names.
    fn is_new(self) -> bool {
        self.in_versions == [None; 3]
    }

    fn full_name(self) -> CellName {
        CellName { library: self.library.into(), cell: self.name.into() }
    }
}

/// Merge what both sides did since base, or say everything that does not fit together.
///
/// A library, a cell or a view that only one side changed is as that side has it, and one that both changed alike is as
/// both have it. `take` chooses a side for views that both changed in different ways. Naming any other view is refused.
/// `same_technology` says for ours and for theirs whether it has the technology lock of the result, because a result of a
/// check holds for one technology only.
///
/// The result passes every check that loading a design makes. No electrical or design rule is checked.
pub fn merge(versions: Versions<'_>, take: &BTreeMap<ViewName, Side>, same_technology: [bool; 2]) -> Result<MergeOutcome> {
    versions.check(|version| if version == Version::Base { "the base".to_owned() } else { version.to_string() })?;
    let sides = Sides::new(versions)?;
    let taken = sides.find_views(take)?;
    let Decided { kept, mut conflicts, view_conflicts } = sides.decide(&taken)?;
    conflicts.extend(sides.conflicts_of_views(&kept, view_conflicts)?);
    if !conflicts.is_empty() {
        return Ok(MergeOutcome::Conflicts(conflicts));
    }
    let placements = sides.placements(&kept)?;
    let bottom_up = match bottom_up(&placements) {
        Ok(order) => order,
        Err(ring) => {
            let files = ring.iter().filter_map(|placement| sides.file(placement.from.into(), placement.view)).collect();
            let placements = ring.iter().map(|placement| Ok((sides.names.view(placement.view)?, placement.instance.name.clone())));
            let problem = MergeProblem::Cycle { placements: placements.collect::<Result<_>>()? };
            return Ok(MergeOutcome::Conflicts(vec![MergeConflict { problem, files }]));
        }
    };

    let numbers = sides.numbers(&kept)?;
    let (parts, dropped_links) = sides.build(&kept, &numbers)?;
    let database = Database::from_parts(parts)?;
    Ok(MergeOutcome::Merged(Box::new(Merged {
        database,
        changes: sides.changes(&taken)?,
        left_out: taken.iter().map(|(&view, side)| Ok((side.other(), sides.names.view(view)?))).collect::<Result<_>>()?,
        made_twice: sides.made_twice()?,
        renumbered: runs(&numbers.merged),
        check_again: sides.check_again(&kept, &placements, &bottom_up, same_technology)?,
        dropped_links,
    })))
}

/// Whether two views hold the same apart from identifiers.
///
/// Their nets, ports, instances and shapes are compared by position in the order of the identifiers, because that order
/// has a meaning: the ports of a netlist follow it. `same_cell` says whether two placed cells have the same names. The
/// order between two kinds of object does not count.
///
/// Of the instance that a cell was placed for, only that there is one counts. It is a number of its version, and one that
/// leads nowhere since the schematic has changed is no change of the layout.
fn same_contents(a: &CellView, b: &CellView, mut same_cell: impl FnMut(CellId, CellId) -> bool) -> bool {
    let lengths = |view: &CellView| [view.nets.len(), view.ports.len(), view.instances.len(), view.shapes.len()];
    if a.kind != b.kind || lengths(a) != lengths(b) {
        return false;
    }
    // Net names are unique in a view, so two nets have one name if they are at one position in lists with the same names.
    let nets: BTreeMap<NetId, NetId> = a.nets.keys().copied().zip(b.nets.keys().copied()).collect();
    let same_net = |a: &NetId, b: &NetId| nets.get(a) == Some(b);
    let same_nets = a.nets.values().zip(b.nets.values()).all(|(a, b)| {
        let Net { id: _, name, global } = a;
        *name == b.name && *global == b.global
    });
    let same_ports = || {
        a.ports.values().zip(b.ports.values()).all(|(a, b)| {
            let Port { id: _, name, net, direction } = a;
            *name == b.name && same_net(net, &b.net) && *direction == b.direction
        })
    };
    let mut same_instances = || {
        a.instances.values().zip(b.instances.values()).all(|(a, b)| {
            let Instance { id: _, name, master, transform, array, parameters, placed_for } = a;
            *name == b.name
                && same_cell(*master, b.master)
                && *transform == b.transform
                && *array == b.array
                && *parameters == b.parameters
                && placed_for.is_some() == b.placed_for.is_some()
        })
    };
    let same_shapes = || {
        a.shapes.values().zip(b.shapes.values()).all(|(a, b)| {
            let Shape { id: _, layer, geometry, net } = a;
            let same_net = match (net, &b.net) {
                (Some(a), Some(b)) => same_net(a, b),
                (None, None) => true,
                _ => false,
            };
            *layer == b.layer && same_net && *geometry == b.geometry
        })
    };
    same_nets && same_ports() && same_instances() && same_shapes() && same_record(a, b)
}

/// Whether two views, whose ports and shapes are the same by position, have the same abstract record.
fn same_record(a: &CellView, b: &CellView) -> bool {
    let (here, there) = match (&a.abstract_info, &b.abstract_info) {
        (None, None) => return true,
        (Some(here), Some(there)) => (here, there),
        _ => return false,
    };
    let AbstractInfo { outline, foreign, class, symmetry, sites, pins, later_ports } = here;
    let ports: BTreeMap<PortId, PortId> = a.ports.keys().copied().zip(b.ports.keys().copied()).collect();
    let shapes: BTreeMap<ShapeId, ShapeId> = a.shapes.keys().copied().zip(b.shapes.keys().copied()).collect();
    (outline, foreign, class, symmetry, sites) == (&there.outline, &there.foreign, &there.class, &there.symmetry, &there.sites)
        && (pins.len(), later_ports.len()) == (there.pins.len(), there.later_ports.len())
        && pins.iter().zip(&there.pins).all(|(AbstractPin { port, attributes }, b)| ports.get(port) == Some(&b.port) && *attributes == b.attributes)
        && later_ports.iter().zip(&there.later_ports).all(|(LaterPort { shape, block }, b)| shapes.get(shape) == Some(&b.shape) && *block == b.block)
}

/// A version refers to something that it does not have, which no design that was edited or loaded does.
fn missing() -> Refusal {
    Refusal::invalid(WHAT, "a version refers to a library, a cell or a view that it does not have")
}

/// A view in every version: the place of its cell in [`Names::cells`], and its kind.
type ViewAt = (usize, ViewKind);

/// The names of the libraries and cells of all versions, each once and in order. The rest of this module knows a library
/// and a cell by its place in these lists, so that long names are compared only here.
struct Names {
    libraries: Vec<Arc<str>>,
    /// Each with the place of its library.
    cells: Vec<(usize, CellName)>,
}

impl Names {
    fn library(&self, library: usize) -> Result<Arc<str>> {
        self.libraries.get(library).cloned().ok_or_else(missing)
    }

    fn cell(&self, cell: usize) -> Result<CellName> {
        self.cells.get(cell).map(|(_, name)| name.clone()).ok_or_else(missing)
    }

    fn view(&self, (cell, kind): ViewAt) -> Result<ViewName> {
        Ok(ViewName { cell: self.cell(cell)?, kind })
    }
}

/// One version, with its objects at the places of their names.
struct Named<'a> {
    design: &'a Database,
    libraries: Vec<Option<&'a Library>>,
    cells: Vec<Option<&'a Cell>>,
    /// The places of its cells by their identifiers.
    places: BTreeMap<CellId, usize>,
    views: BTreeMap<ViewAt, &'a CellView>,
}

impl<'a> Named<'a> {
    fn library(&self, library: usize) -> Option<&'a Library> {
        self.libraries.get(library).copied().flatten()
    }

    fn cell(&self, cell: usize) -> Option<&'a Cell> {
        self.cells.get(cell).copied().flatten()
    }

    fn view(&self, view: ViewAt) -> Option<&'a CellView> {
        self.views.get(&view).copied()
    }

    fn place(&self, cell: CellId) -> Result<usize> {
        self.places.get(&cell).copied().ok_or_else(missing)
    }
}

/// Which versions have a view with the same contents. A version without the view has the contents of another one without it.
#[derive(Clone, Copy)]
struct Agreement {
    ours_and_base: bool,
    theirs_and_base: bool,
    ours_and_theirs: bool,
}

impl Agreement {
    fn with_base(self, side: Side) -> bool {
        match side {
            Side::Ours => self.ours_and_base,
            Side::Theirs => self.theirs_and_base,
        }
    }
}

/// The three versions side by side.
struct Sides<'a> {
    names: Names,
    base: Named<'a>,
    ours: Named<'a>,
    theirs: Named<'a>,
    /// Every view that a version has.
    views: BTreeMap<ViewAt, Agreement>,
}

/// What becomes of a library or a cell.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Fate {
    Kept,
    Gone,
    /// This side removed it, and the other one changed it.
    Disputed(Side),
}

/// What becomes of something that these versions have, if these sides have changed it.
fn fate(has: impl Fn(Version) -> bool, changed: impl Fn(Side) -> bool) -> Fate {
    let was_there = has(Version::Base);
    let removed_by = match (has(Version::Ours), has(Version::Theirs)) {
        (false, true) if was_there => Side::Ours,
        (true, false) if was_there => Side::Theirs,
        (false, false) => return Fate::Gone,
        _ => return Fate::Kept,
    };
    if changed(removed_by.other()) { Fate::Disputed(removed_by) } else { Fate::Gone }
}

/// What the versions of a view say about it.
enum Choice {
    /// The result has what this side has, which can be nothing.
    From(Side),
    /// Both sides have changed it in different ways.
    Disputed,
    /// This side removed it, and the other one changed it.
    RemovedBy(Side),
}

/// A view of the result, which is that of one side.
#[derive(Clone, Copy)]
struct Chosen<'a> {
    view: &'a CellView,
    from: Side,
    /// Whether ours and theirs have the view with these contents. Base needs no answer: if it has them, both do.
    same: [bool; 2],
}

/// The libraries, cells and views of the result by their places.
struct Kept<'a> {
    /// Whether each is read-only.
    libraries: BTreeMap<usize, bool>,
    cells: BTreeSet<usize>,
    views: BTreeMap<ViewAt, Chosen<'a>>,
}

/// What the rules for libraries, cells and views give.
struct Decided<'a> {
    kept: Kept<'a>,
    /// About libraries and cells, in their order.
    conflicts: Vec<MergeConflict>,
    view_conflicts: BTreeMap<ViewAt, MergeConflict>,
}

/// An instance in a view of the result, and the place of the cell that it places.
struct Placement<'a> {
    view: ViewAt,
    from: Side,
    instance: &'a Instance,
    master: usize,
}

/// The identifiers of the result.
struct Numbers {
    /// What each object of theirs that is in the result has there.
    merged: BTreeMap<u64, u64>,
    next_id: u64,
}

impl Numbers {
    fn of(&self, theirs: u64) -> Result<u64> {
        self.merged.get(&theirs).copied().ok_or_else(missing)
    }
}

/// Each of these once and in order, with its place.
fn places<T: Ord>(items: impl Iterator<Item = T>) -> BTreeMap<T, usize> {
    let items: BTreeSet<T> = items.collect();
    items.into_iter().zip(0..).collect()
}

fn index<'a>(versions: Versions<'a>) -> Result<(Names, [Named<'a>; 3])> {
    let designs = VERSIONS.map(|version| versions.get(version));
    let libraries = places(designs.iter().flat_map(|design| design.libraries()).map(|library| library.name.as_str()));
    let library_places = |design: &'a Database| -> Result<BTreeMap<LibraryId, usize>> {
        design.libraries().map(|library| Ok((library.id, *libraries.get(library.name.as_str()).ok_or_else(missing)?))).collect()
    };
    let [base, ours, theirs] = designs.map(library_places);
    let library_places = [base?, ours?, theirs?];
    let mut found = Vec::new();
    for (design, library_places) in designs.iter().zip(&library_places) {
        for cell in design.cells() {
            found.push((*library_places.get(&cell.library).ok_or_else(missing)?, cell.name.as_str()));
        }
    }
    let cells = places(found.into_iter());

    let mut named = Vec::with_capacity(designs.len());
    for (design, library_places) in designs.into_iter().zip(&library_places) {
        let mut here =
            Named { design, libraries: vec![None; libraries.len()], cells: vec![None; cells.len()], places: BTreeMap::new(), views: BTreeMap::new() };
        for library in design.libraries() {
            let place = library_places.get(&library.id).and_then(|&place| here.libraries.get_mut(place));
            *place.ok_or_else(missing)? = Some(library);
        }
        for cell in design.cells() {
            let library = *library_places.get(&cell.library).ok_or_else(missing)?;
            let place = *cells.get(&(library, cell.name.as_str())).ok_or_else(missing)?;
            *here.cells.get_mut(place).ok_or_else(missing)? = Some(cell);
            here.places.insert(cell.id, place);
        }
        for view in design.views() {
            here.views.insert((here.place(view.cell)?, view.kind), view);
        }
        named.push(here);
    }
    let named = <[Named<'a>; 3]>::try_from(named).map_err(|_| missing())?;

    let libraries: Vec<Arc<str>> = libraries.into_keys().map(Arc::from).collect();
    let cells = cells.into_keys().map(|(library, cell)| {
        let name = CellName { library: libraries.get(library).cloned().ok_or_else(missing)?, cell: Arc::from(cell) };
        Ok((library, name))
    });
    let cells = cells.collect::<Result<_>>()?;
    Ok((Names { libraries, cells }, named))
}

impl<'a> Sides<'a> {
    fn new(versions: Versions<'a>) -> Result<Self> {
        let (names, [base, ours, theirs]) = index(versions)?;
        let keys: BTreeSet<ViewAt> = [&base, &ours, &theirs].into_iter().flat_map(|version| version.views.keys().copied()).collect();
        let same = |a: &Named<'_>, b: &Named<'_>, at: ViewAt| match (a.view(at), b.view(at)) {
            (Some(one), Some(two)) => same_contents(one, two, |one, two| a.places.get(&one) == b.places.get(&two)),
            (None, None) => true,
            _ => false,
        };
        let agreement = |at: ViewAt| {
            let (ours_and_base, theirs_and_base) = (same(&ours, &base, at), same(&theirs, &base, at));
            let ours_and_theirs = if ours_and_base || theirs_and_base { ours_and_base && theirs_and_base } else { same(&ours, &theirs, at) };
            Agreement { ours_and_base, theirs_and_base, ours_and_theirs }
        };
        let views = keys.into_iter().map(|at| (at, agreement(at))).collect();
        Ok(Self { names, base, ours, theirs, views })
    }

    fn version(&self, version: Version) -> &Named<'a> {
        match version {
            Version::Base => &self.base,
            Version::Ours => &self.ours,
            Version::Theirs => &self.theirs,
        }
    }

    fn side(&self, side: Side) -> &Named<'a> {
        self.version(side.into())
    }

    /// The places of the views in `take`.
    fn find_views(&self, take: &BTreeMap<ViewName, Side>) -> Result<BTreeMap<ViewAt, Side>> {
        let find = |(name, &side): (&ViewName, &Side)| {
            let cell = self.names.cells.binary_search_by(|(_, cell)| cell.cmp(&name.cell)).ok();
            let at = cell.map(|cell| (cell, name.kind)).filter(|at| self.views.contains_key(at));
            Ok((at.ok_or_else(|| nothing_to_take(name))?, side))
        };
        take.iter().map(find).collect()
    }

    /// The file of a view in a version, if that has the view.
    fn file(&self, version: Version, at: ViewAt) -> Option<(Version, DocumentId)> {
        self.version(version).view(at).map(|view| (version, DocumentId::View(view.kind, view.id)))
    }

    /// Decide what the result has.
    fn decide(&self, taken: &BTreeMap<ViewAt, Side>) -> Result<Decided<'a>> {
        let changed_cells = SIDES.map(|side| self.changed_cells(side));
        let changed_libraries = SIDES.map(|side| self.changed_libraries(side, &changed_cells[side as usize]));
        let mut kept = Kept { libraries: BTreeMap::new(), cells: BTreeSet::new(), views: BTreeMap::new() };
        let mut conflicts = Vec::new();

        for library in 0..self.names.libraries.len() {
            let has = |version| self.version(version).library(library).is_some();
            match fate(has, |side| changed_libraries[side as usize].contains(&library)) {
                Fate::Gone => {}
                Fate::Disputed(by) => {
                    let place = Place::Library(self.names.library(library)?);
                    let files = self.files_of_library(library, by.other());
                    conflicts.push(MergeConflict { problem: MergeProblem::Removed { place, by }, files });
                }
                Fate::Kept => {
                    let [base, ours, theirs] = VERSIONS.map(|version| self.version(version).library(library).map(|library| library.read_only));
                    if base.is_none() && ours.is_some() && theirs.is_some() && ours != theirs {
                        let files = SIDES.into_iter().filter_map(|side| self.library_file(side.into(), library)).collect();
                        conflicts.push(MergeConflict { problem: MergeProblem::ReadOnly { library: self.names.library(library)? }, files });
                    }
                    let read_only = if ours == base { theirs } else { ours };
                    kept.libraries.insert(library, read_only.ok_or_else(missing)?);
                }
            }
        }
        for (cell, (library, name)) in self.names.cells.iter().enumerate() {
            if !kept.libraries.contains_key(library) {
                continue;
            }
            let has = |version| self.version(version).cell(cell).is_some();
            match fate(has, |side| changed_cells[side as usize].contains(&cell)) {
                Fate::Gone => {}
                Fate::Disputed(by) => {
                    let problem = MergeProblem::Removed { place: Place::Cell(name.clone()), by };
                    conflicts.push(MergeConflict { problem, files: self.files_of_cell(cell, by.other()) });
                }
                Fate::Kept => {
                    kept.cells.insert(cell);
                }
            }
        }
        let (mut view_conflicts, mut disputed) = (BTreeMap::new(), BTreeSet::new());
        for (&at, &agreement) in self.views.iter().filter(|((cell, _), _)| kept.cells.contains(cell)) {
            let choice = self.choice(at, agreement);
            if matches!(choice, Choice::Disputed) {
                disputed.insert(at);
            }
            let problem = match (choice, taken.get(&at)) {
                (Choice::From(side), _) | (Choice::Disputed, Some(&side)) => {
                    if let Some(chosen) = self.chosen(at, side, agreement) {
                        kept.views.insert(at, chosen);
                    }
                    continue;
                }
                (Choice::Disputed, None) => MergeProblem::View(self.names.view(at)?),
                (Choice::RemovedBy(by), _) => MergeProblem::Removed { place: Place::View(self.names.view(at)?), by },
            };
            let files = VERSIONS.into_iter().filter_map(|version| self.file(version, at)).collect();
            view_conflicts.insert(at, MergeConflict { problem, files });
        }
        match taken.keys().find(|at| !disputed.contains(at)) {
            Some(&at) => Err(nothing_to_take(&self.names.view(at)?)),
            None => Ok(Decided { kept, conflicts, view_conflicts }),
        }
    }

    /// Whose version of a view the result has. That can be none, if this side does not have the view.
    fn choice(&self, at: ViewAt, agreement: Agreement) -> Choice {
        if agreement.ours_and_theirs || agreement.theirs_and_base {
            return Choice::From(Side::Ours);
        }
        if agreement.ours_and_base {
            return Choice::From(Side::Theirs);
        }
        match (self.ours.view(at), self.theirs.view(at)) {
            (Some(_), Some(_)) => Choice::Disputed,
            (None, _) => Choice::RemovedBy(Side::Ours),
            (_, None) => Choice::RemovedBy(Side::Theirs),
        }
    }

    fn chosen(&self, at: ViewAt, from: Side, agreement: Agreement) -> Option<Chosen<'a>> {
        let same = SIDES.map(|side| side == from || agreement.ours_and_theirs);
        Some(Chosen { view: self.side(from).view(at)?, from, same })
    }

    /// The cells that base and this side have with different views.
    fn changed_cells(&self, side: Side) -> BTreeSet<usize> {
        let changed = self.views.iter().filter(|(_, agreement)| !agreement.with_base(side)).map(|(&(cell, _), _)| cell);
        changed.filter(|&cell| self.base.cell(cell).is_some() && self.side(side).cell(cell).is_some()).collect()
    }

    /// The libraries that base and this side have with a different flag or different cells.
    fn changed_libraries(&self, side: Side, changed_cells: &BTreeSet<usize>) -> BTreeSet<usize> {
        let here = self.side(side);
        let flag = |version: &Named<'_>, library| version.library(library).map(|library| library.read_only);
        let with_flags = (0..self.names.libraries.len()).filter(|&library| flag(&self.base, library) != flag(here, library));
        let with_cells = self
            .names
            .cells
            .iter()
            .enumerate()
            .filter(|&(cell, _)| self.base.cell(cell).is_some() != here.cell(cell).is_some() || changed_cells.contains(&cell));
        with_flags.chain(with_cells.map(|(_, &(library, _))| library)).collect()
    }

    fn library_file(&self, version: Version, library: usize) -> Option<(Version, DocumentId)> {
        self.version(version).library(library).map(|library| (version, DocumentId::Library(library.id)))
    }

    /// The files of the views of a cell that this side has changed, in base and as this side has them.
    fn files_of_cell(&self, cell: usize, changed_by: Side) -> Vec<(Version, DocumentId)> {
        let kinds = (cell, ViewKind::Schematic)..=(cell, ViewKind::ExtractedNetlist);
        let differing: Vec<ViewAt> = self.views.range(kinds).filter(|(_, agreement)| !agreement.with_base(changed_by)).map(|(&at, _)| at).collect();
        let files = [Version::Base, changed_by.into()].into_iter().flat_map(|version| differing.iter().map(move |&at| self.file(version, at)));
        files.flatten().collect()
    }

    /// The files of a library that this side has changed, in base and as this side has it, and those of its changed views.
    fn files_of_library(&self, library: usize, changed_by: Side) -> Vec<(Version, DocumentId)> {
        let mut files: Vec<_> = [Version::Base, changed_by.into()].into_iter().filter_map(|version| self.library_file(version, library)).collect();
        let place_of = |bound: usize| self.names.cells.partition_point(|&(library, _)| library < bound);
        files.extend((place_of(library)..place_of(library + 1)).flat_map(|cell| self.files_of_cell(cell, changed_by)));
        files
    }

    /// The conflicts about views, and with them those of the views in the result that place a cell which one side removed.
    fn conflicts_of_views(&self, kept: &Kept<'a>, mut decided: BTreeMap<ViewAt, MergeConflict>) -> Result<Vec<MergeConflict>> {
        let mut conflicts = Vec::new();
        for &at in self.views.keys() {
            conflicts.extend(decided.remove(&at));
            let Some(chosen) = kept.views.get(&at) else { continue };
            for instance in chosen.view.instances.values() {
                let master = self.side(chosen.from).place(instance.master)?;
                // The side that the view is from has the cell. If base has not, there is a conflict about its library already.
                if !kept.cells.contains(&master) && self.base.cell(master).is_some() {
                    let (view, instance, master, by) = (self.names.view(at)?, instance.name.clone(), self.names.cell(master)?, chosen.from.other());
                    let files = self.file(chosen.from.into(), at).into_iter().collect();
                    conflicts.push(MergeConflict { problem: MergeProblem::PlacesRemoved { view, instance, master, by }, files });
                }
            }
        }
        Ok(conflicts)
    }

    /// What each cell of the result places, by the place of the cell.
    fn placements(&self, kept: &Kept<'a>) -> Result<BTreeMap<usize, Vec<Placement<'a>>>> {
        let mut placements: BTreeMap<usize, Vec<Placement<'a>>> = kept.cells.iter().map(|&cell| (cell, Vec::new())).collect();
        for (&view, chosen) in &kept.views {
            let here = placements.get_mut(&view.0).ok_or_else(missing)?;
            for instance in chosen.view.instances.values() {
                here.push(Placement { view, from: chosen.from, instance, master: self.side(chosen.from).place(instance.master)? });
            }
        }
        Ok(placements)
    }

    /// The identifiers of all objects of theirs that are in the result.
    fn numbers(&self, kept: &Kept<'a>) -> Result<Numbers> {
        // What ours has for each object, or none for a new identifier. An object of theirs that ours has in the same place
        // is the same one, whatever the two identifiers are.
        let mut found: BTreeMap<u64, Option<u64>> = BTreeMap::new();
        let libraries = kept.libraries.keys().filter_map(|&at| Some((self.theirs.library(at)?.id.0, self.ours.library(at).map(|here| here.id.0))));
        found.extend(libraries);
        found.extend(kept.cells.iter().filter_map(|&at| Some((self.theirs.cell(at)?.id.0, self.ours.cell(at).map(|here| here.id.0)))));
        for (&at, chosen) in &kept.views {
            let (ours, Some(theirs)) = (self.ours.view(at), self.theirs.view(at)) else { continue };
            found.insert(theirs.id.0, ours.map(|here| here.id.0));
            let lists = identifiers(theirs);
            match (chosen.from, ours) {
                // Ours has left the view as in base, so its identifiers belong to the objects at the same positions there.
                (Side::Theirs, Some(ours)) if self.views.get(&at).is_some_and(|agreement| agreement.ours_and_base) => {
                    let base = self.base.view(at).ok_or_else(missing)?;
                    for ((theirs, base), ours) in lists.into_iter().zip(identifiers(base)).zip(identifiers(ours)) {
                        found.extend(carried_on(&theirs, &base, &ours));
                    }
                }
                (Side::Theirs, _) => found.extend(lists.into_iter().flatten().map(|id| (id, None))),
                (Side::Ours, Some(ours)) if chosen.same[Side::Theirs as usize] => {
                    let ours = identifiers(ours).into_iter().flatten().map(Some);
                    // Most views are the same in all versions, and only another identifier says something.
                    found.extend(lists.into_iter().flatten().zip(ours).filter(|&(theirs, ours)| ours != Some(theirs)));
                }
                (Side::Ours, _) => {}
            }
        }

        let mut next_id = self.ours.design.next_id.max(self.theirs.design.next_id);
        let mut merged = BTreeMap::new();
        for (theirs, ours) in found {
            let id = match ours {
                Some(id) => id,
                None => {
                    let id = next_id;
                    next_id = id.checked_add(1).ok_or(Refusal::overflow(WHAT))?;
                    id
                }
            };
            merged.insert(theirs, id);
        }
        Ok(Numbers { merged, next_id })
    }

    /// The result, not yet checked, and what its layouts no longer say.
    fn build(&self, kept: &Kept<'a>, numbers: &Numbers) -> Result<(DatabaseParts, Vec<DroppedLink>)> {
        let library_id = |at: usize| match (self.ours.library(at), self.theirs.library(at)) {
            (Some(ours), _) => Ok(ours.id),
            (None, theirs) => numbers.of(theirs.ok_or_else(missing)?.id.0).map(LibraryId),
        };
        let cell_id = |at: usize| match (self.ours.cell(at), self.theirs.cell(at)) {
            (Some(ours), _) => Ok(ours.id),
            (None, theirs) => numbers.of(theirs.ok_or_else(missing)?.id.0).map(CellId),
        };
        // The lists of a library and a cell are those of ours without what is gone, followed by what is new.
        let mut new_cells: BTreeMap<usize, BTreeSet<CellId>> = BTreeMap::new();
        let mut new_views: BTreeMap<usize, BTreeSet<ViewId>> = BTreeMap::new();

        let mut views = Vec::with_capacity(kept.views.len());
        for (&at, chosen) in &kept.views {
            let id = match self.ours.view(at) {
                Some(ours) => ours.id,
                None => {
                    let id = ViewId(numbers.of(chosen.view.id.0)?);
                    new_views.entry(at.0).or_default().insert(id);
                    id
                }
            };
            views.push(match chosen.from {
                Side::Ours => chosen.view.clone(),
                Side::Theirs => renumbered(chosen.view, id, cell_id(at.0)?, numbers)?,
            });
        }
        let dropped_links = self.settle_links(kept, &mut views)?;
        let mut cells = Vec::with_capacity(kept.cells.len());
        for &at in &kept.cells {
            let (library, name) = self.names.cells.get(at).ok_or_else(missing)?;
            let id = cell_id(at)?;
            let mut listed = Vec::new();
            match self.ours.cell(at) {
                Some(ours) => {
                    for &view in &ours.views {
                        if kept.views.contains_key(&(at, self.ours.design.view(view)?.kind)) {
                            listed.push(view);
                        }
                    }
                }
                None => drop(new_cells.entry(*library).or_default().insert(id)),
            }
            listed.extend(new_views.remove(&at).unwrap_or_default());
            cells.push(Cell { id, library: library_id(*library)?, name: name.cell.to_string(), views: listed });
        }
        let mut libraries = Vec::with_capacity(kept.libraries.len());
        for (&at, &read_only) in &kept.libraries {
            let mut listed = Vec::new();
            for &cell in self.ours.library(at).into_iter().flat_map(|ours| &ours.cells) {
                if kept.cells.contains(&self.ours.place(cell)?) {
                    listed.push(cell);
                }
            }
            listed.extend(new_cells.remove(&at).unwrap_or_default());
            libraries.push(Library { id: library_id(at)?, name: self.names.library(at)?.to_string(), cells: listed, read_only });
        }
        libraries.sort_unstable_by_key(|library| library.id);
        cells.sort_unstable_by_key(|cell| cell.id);
        views.sort_unstable_by_key(|view| view.id);
        let revision = self.ours.design.revision.max(self.theirs.design.revision).next(WHAT)?;
        Ok((DatabaseParts { next_id: numbers.next_id, revision, libraries, cells, views }, dropped_links))
    }

    /// What each side did that is in the result.
    fn changes(&self, taken: &BTreeMap<ViewAt, Side>) -> Result<Vec<(Side, Place, Change)>> {
        let change = |before: bool, after: bool| match (before, after) {
            (true, true) => Change::Changed,
            (true, false) => Change::Removed,
            (false, _) => Change::Added,
        };
        let mut changes = Vec::new();
        for side in SIDES {
            let (base, here) = (&self.base, self.side(side));
            let mut found = Vec::new();
            for library in 0..self.names.libraries.len() {
                let (before, after) = (base.library(library), here.library(library));
                if before.map(|library| library.read_only) != after.map(|library| library.read_only) {
                    found.push((Place::Library(self.names.library(library)?), change(before.is_some(), after.is_some())));
                }
            }
            let in_both = |library: usize| base.library(library).is_some() && here.library(library).is_some();
            for (cell, (library, name)) in self.names.cells.iter().enumerate() {
                let (before, after) = (base.cell(cell).is_some(), here.cell(cell).is_some());
                if in_both(*library) && before != after {
                    found.push((Place::Cell(name.clone()), change(before, after)));
                }
            }
            for (&at, agreement) in &self.views {
                let is_left_out = taken.get(&at).is_some_and(|taken| *taken != side);
                if !agreement.with_base(side) && !is_left_out && base.cell(at.0).is_some() && here.cell(at.0).is_some() {
                    found.push((Place::View(self.names.view(at)?), change(base.view(at).is_some(), here.view(at).is_some())));
                }
            }
            found.sort_by_key(|(_, change)| *change != Change::Removed);
            changes.extend(found.into_iter().map(|(place, change)| (side, place, change)));
        }
        Ok(changes)
    }

    fn made_twice(&self) -> Result<Vec<Place>> {
        let twice = |has: &dyn Fn(Version) -> bool| VERSIONS.map(has) == [false, true, true];
        let libraries = (0..self.names.libraries.len()).filter(|&at| twice(&|version| self.version(version).library(at).is_some()));
        let cells = (0..self.names.cells.len()).filter(|&at| twice(&|version| self.version(version).cell(at).is_some()));
        libraries.map(|at| self.names.library(at).map(Place::Library)).chain(cells.map(|at| self.names.cell(at).map(Place::Cell))).collect()
    }

    /// The cells that neither side had with all that they place.
    fn check_again(
        &self,
        kept: &Kept<'a>,
        placements: &BTreeMap<usize, Vec<Placement<'a>>>,
        bottom_up: &[usize],
        same_technology: [bool; 2],
    ) -> Result<Vec<CheckAgain>> {
        let is_known = SIDES.map(|side| {
            // First each cell on its own. Then every cell comes after those that it places.
            let mut known: BTreeSet<usize> = kept.cells.iter().copied().filter(|&cell| self.side(side).cell(cell).is_some()).collect();
            for &at in self.views.keys() {
                let is_same = match kept.views.get(&at) {
                    Some(chosen) => chosen.same[side as usize],
                    None => self.side(side).view(at).is_none(),
                };
                if !is_same {
                    known.remove(&at.0);
                }
            }
            if !same_technology[side as usize] {
                known.clear();
            }
            for cell in bottom_up {
                if placements.get(cell).into_iter().flatten().any(|placement| !known.contains(&placement.master)) {
                    known.remove(cell);
                }
            }
            known
        });
        let unknown = kept.cells.iter().filter(|cell| is_known.iter().all(|known| !known.contains(cell)));
        unknown.map(|&cell| Ok(CheckAgain { cell: self.names.cell(cell)?, redrawn: self.redrawn(kept, placements, cell)? })).collect()
    }

    /// The cells placed in the schematic of a cell whose symbol neither side had together with it.
    fn redrawn(&self, kept: &Kept<'a>, placements: &BTreeMap<usize, Vec<Placement<'a>>>, cell: usize) -> Result<Vec<CellName>> {
        let Some(schematic) = kept.views.get(&(cell, ViewKind::Schematic)) else { return Ok(Vec::new()) };
        let placed = placements.get(&cell).into_iter().flatten().filter(|placement| placement.view.1 == ViewKind::Schematic);
        let masters: BTreeSet<usize> = placed.map(|placement| placement.master).collect();
        let had_both = |master: usize| {
            let at = (master, ViewKind::Symbol);
            let symbol = kept.views.get(&at);
            SIDES.into_iter().any(|side| {
                let same_symbol = symbol.map_or_else(|| self.side(side).view(at).is_none(), |symbol| symbol.same[side as usize]);
                schematic.same[side as usize] && same_symbol
            })
        };
        masters.into_iter().filter(|&master| !had_both(master)).map(|master| self.names.cell(master)).collect()
    }
}

fn nothing_to_take(view: &ViewName) -> Refusal {
    let ViewName { cell: CellName { library, cell }, kind } = view;
    let reason = format!("the {kind} of cell {cell:?} in library {library:?} was not changed in two ways, so there is no version to choose");
    Refusal::invalid(WHAT, reason)
}

/// The cells, each after all that it places. Or the placements of one loop, if a cell would contain itself.
fn bottom_up<'p, 'a>(placements: &'p BTreeMap<usize, Vec<Placement<'a>>>) -> std::result::Result<Vec<usize>, Vec<&'p Placement<'a>>> {
    let mut order = Vec::with_capacity(placements.len());
    let (mut entered, mut left) = (BTreeSet::new(), BTreeSet::new());
    for &start in placements.keys() {
        if !entered.insert(start) {
            continue;
        }
        // The way down to the current cell, each with the placement that goes on and those after it.
        let mut path = vec![(start, None, placements.get(&start).into_iter().flatten())];
        while let Some((cell, current, rest)) = path.last_mut() {
            let Some(placement) = rest.next() else {
                left.insert(*cell);
                order.push(*cell);
                path.pop();
                continue;
            };
            *current = Some(placement);
            let master = placement.master;
            if entered.insert(master) {
                path.push((master, None, placements.get(&master).into_iter().flatten()));
            } else if !left.contains(&master) {
                return Err(path.into_iter().skip_while(|(cell, ..)| *cell != master).filter_map(|(_, current, _)| current).collect());
            }
        }
    }
    Ok(order)
}

/// The identifiers of the objects in a view, one list for each kind of object.
fn identifiers(view: &CellView) -> [Vec<u64>; 4] {
    [
        view.shapes.keys().map(|id| id.0).collect(),
        view.instances.keys().map(|id| id.0).collect(),
        view.nets.keys().map(|id| id.0).collect(),
        view.ports.keys().map(|id| id.0).collect(),
    ]
}

/// What ours has for each object in a list of theirs, when the lists of base and ours hold the same.
///
/// An object that theirs has kept from base has in ours the identifier at the same position. From the first object on that
/// base does not have, all get new ones. So the order stays as it is, also when undo has brought back an object from the
/// middle of the list.
fn carried_on(theirs: &[u64], base: &[u64], ours: &[u64]) -> impl Iterator<Item = (u64, Option<u64>)> {
    let mut known = base.iter().zip(ours).peekable();
    let mut is_new = false;
    theirs.iter().map(move |id| {
        while !is_new && known.next_if(|(base, _)| *base < id).is_some() {}
        let kept = known.next_if(|(base, _)| *base == id).map(|(_, ours)| *ours).filter(|_| !is_new);
        is_new |= kept.is_none();
        (*id, kept)
    })
}

/// A view of theirs with the identifiers of the result. Every reference in it moves along, but for the instances that cells
/// were placed for: [`Sides::settle_links`] sets those when all views are there.
fn renumbered(view: &CellView, id: ViewId, cell: CellId, numbers: &Numbers) -> Result<CellView> {
    let CellView { id: _, cell: _, kind, shapes, instances, nets, ports, abstract_info } = view;
    let shape = |id: ShapeId| numbers.of(id.0).map(ShapeId);
    let net = |id: NetId| numbers.of(id.0).map(NetId);
    let port = |id: PortId| numbers.of(id.0).map(PortId);
    let shapes = shapes.values().map(|old| {
        let id = shape(old.id)?;
        Ok((id, Shape { id, net: old.net.map(net).transpose()?, ..old.clone() }))
    });
    let instances = instances.values().map(|old| {
        let id = InstanceId(numbers.of(old.id.0)?);
        Ok((id, Instance { id, master: CellId(numbers.of(old.master.0)?), placed_for: None, ..old.clone() }))
    });
    let nets = nets.values().map(|old| {
        let id = net(old.id)?;
        Ok((id, Net { id, ..old.clone() }))
    });
    let ports = ports.values().map(|old| {
        let id = port(old.id)?;
        Ok((id, Port { id, net: net(old.net)?, ..old.clone() }))
    });
    let record = |old: &AbstractInfo| {
        let pins = old.pins.iter().map(|pin| Ok(AbstractPin { port: port(pin.port)?, ..*pin }));
        let later_ports = old.later_ports.iter().map(|later| Ok(LaterPort { shape: shape(later.shape)?, ..*later }));
        Ok(AbstractInfo { pins: pins.collect::<Result<_>>()?, later_ports: later_ports.collect::<Result<_>>()?, ..old.clone() })
    };
    Ok(CellView {
        id,
        cell,
        kind: *kind,
        shapes: shapes.collect::<Result<_>>()?,
        instances: instances.collect::<Result<_>>()?,
        nets: nets.collect::<Result<_>>()?,
        ports: ports.collect::<Result<_>>()?,
        abstract_info: abstract_info.as_ref().map(record).transpose()?,
    })
}

/// The objects with another identifier, joined where both identifiers go on by one.
fn runs(merged: &BTreeMap<u64, u64>) -> Vec<IdRun> {
    let mut runs: Vec<IdRun> = Vec::new();
    for (&theirs, &merged) in merged.iter().filter(|(theirs, merged)| theirs != merged) {
        match runs.last_mut() {
            Some(last) if theirs - last.theirs == last.count && merged.checked_sub(last.merged) == Some(last.count) => last.count += 1,
            _ => runs.push(IdRun { theirs, count: 1, merged }),
        }
    }
    runs
}

#[cfg(test)]
mod tests;
