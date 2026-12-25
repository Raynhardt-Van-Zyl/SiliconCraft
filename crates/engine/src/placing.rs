//! Placing the layout of a schematic instance, and recording which one it is (`docs/adr/0010-layout-of-an-instance.md`).
//!
//! A transistor of the PDK becomes one generated cell for all of its fingers and copies. A cell of the design is placed as it
//! is. Everything else is refused: nothing says how to draw a resistor yet.
//!
//! The record is the only link between the two sides that a project stores. It says what was meant, so it is compared with the
//! drawing whenever it is used, and one that the drawing contradicts is reported and not followed.
//!
//! | File | What it decides |
//! | --- | --- |
//! | `parameters.rs` | The transistor that the values of an instance ask for, exactly |
//! | `row.rs` | The distance between cells, and where each goes |
//! | `present.rs` | Whether a cell that is there already is still what is asked for |

use std::collections::{BTreeMap, BTreeSet, HashMap};

use siliconcraft_commands::{Created, Draft};
use siliconcraft_database::{CellView, LayoutLink};
use siliconcraft_geometry::{Coord, Rect};
use siliconcraft_lvs::{ParallelTransistors, Reduction};
use siliconcraft_pcell::{self as pcell, GeneratedCell, MosParams};
use siliconcraft_pdk::{DeviceDef, DeviceKind};
use siliconcraft_schematic as schematic;

use crate::{
    CellId, ChangeSet, Command, CompareOptions, CrossProbe, Database, Geometry, Instance, InstanceId, LayerId, LayoutDefinition, LibraryId,
    LinkCheck, Origin, Refusal, Result, Revision, Session, Technology, Transform, UnsupportedRule, ViewId, ViewKind, quoted,
    schematics::{created, reason},
};

mod parameters;
mod present;
mod row;

use parameters::{ignored, mos_params};
pub use present::PresentState;
use present::States;
use row::{Needed, Row};

const WHAT: &str = "engine::Session::place_layouts";

/// The most instances that one call places or looks at.
pub const MAX_PLACED: usize = 1 << 16;
/// The most shapes that all different transistors of one call have together. They are counted after each is generated, so one
/// cell more than this can be in memory.
pub const MAX_GENERATED_SHAPES: usize = 1 << 20;
/// The most instances that a refusal lists with their reasons.
const LISTED: usize = 20;
/// The highest number behind the name of a cell that is there already and was edited.
const LAST_SUFFIX: u32 = 99;

/// What to place a layout for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlaceRequest {
    /// The layout is that of the same cell. It is made if the cell has none.
    pub schematic: ViewId,
    pub which: Which,
    /// Whether transistors get a contact to the well or substrate below them. It is never left out without being asked for:
    /// a layout without one does not say which net the bulk is on.
    pub bulk_contact: bool,
    /// Parameters that the layout does not have to show, such as `ad`. Without this, an instance that sets one is refused.
    pub ignore: Vec<String>,
}

/// The instances of a [`PlaceRequest`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Which {
    /// Every instance that no record in the layout leads to.
    Missing {
        /// Between the cells, if it should be more than the rules ask for.
        distance: Option<Coord>,
    },
    Named {
        instances: Vec<InstanceId>,
        /// Where the origin of the cell goes: the lower left corner of the first channel of a transistor. Only for one
        /// instance, without `replace` and `distance`. Without it, cells go in a row right of the layout.
        at: Option<Transform>,
        distance: Option<Coord>,
        /// Take away the placed cell with the name of the instance, and place the right one where it was.
        replace: bool,
    },
}

/// What was placed, or would be.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlaceReport {
    /// `None` for a preview, and if nothing had to change.
    pub changes: Option<ChangeSet>,
    /// `None` if the cell has no layout, because this was a preview or there was nothing to place.
    pub layout: Option<ViewId>,
    /// In the order of the instances.
    pub placed: Vec<PlacedLayout>,
    /// The asked instances that have their cell already, or every one that has it. Nothing is changed about these.
    pub present: Vec<PresentLayout>,
    /// The placed cells whose record leads to no instance any more, by name.
    pub gone: Vec<String>,
    /// Between the cells of the row. `None` if there is no row.
    pub distance: Option<Coord>,
    /// The layers of the new cells for which the package has no spacing to the same layer. Nothing says whether the cells of
    /// the row are far enough apart there.
    pub without_spacing: Vec<String>,
    /// The rules that nothing here checks, such as those that the package only describes.
    pub unchecked: Vec<UnsupportedRule>,
}

impl PlaceReport {
    /// Whether something that is there already needs a look: a cell is not what its instance asks for or could not be compared,
    /// the drawing contradicts its record, or its instance is gone.
    pub fn needs_attention(&self) -> bool {
        let is_fine = |present: &PresentLayout| {
            matches!(present.state, PresentState::Current | PresentState::SameTransistors) && !matches!(present.check, LinkCheck::Contradicted { .. })
        };
        !self.gone.is_empty() || !self.present.iter().all(is_fine)
    }
}

/// One cell that was placed for an instance.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlacedLayout {
    pub instance: InstanceId,
    /// The name of the instance, and of the placed cell too.
    pub name: String,
    /// The library and the name of the cell.
    pub master: (String, String),
    pub source: CellFrom,
    /// What was drawn. `None` for a cell of the design.
    pub params: Option<MosParams>,
    pub transform: Transform,
    /// Around everything in the cell, in the coordinates of the layout.
    pub bounds: Rect,
    /// Where wires can land. Only a generated cell says that.
    pub pins: Vec<PinMetal>,
    /// The parameters of the instance that the layout does not show, because they were to be ignored.
    pub ignored: Vec<(String, String)>,
    /// The placed cell that this one took the place of.
    pub replaced: Option<InstanceId>,
}

/// Where a placed cell comes from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CellFrom {
    /// The cell of the design that the instance places.
    DesignCell,
    /// Generated in this call.
    Generated,
    /// Generated earlier, with exactly these shapes.
    Reused,
    /// The cell `edited` has the name for these shapes and others in it, because somebody edited it. It was left alone, and
    /// this one has a number behind the name.
    BesideEdited { edited: String },
}

/// A terminal of a placed transistor.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PinMetal {
    pub terminal: String,
    /// The pieces of metal of this terminal, in the coordinates of the layout. The cell does not connect them: each copy of an
    /// `m` above 1 has its own.
    pub islands: Vec<(LayerId, Rect)>,
}

/// An instance that had its cell before.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PresentLayout {
    pub instance: InstanceId,
    pub name: String,
    pub placed: InstanceId,
    /// What is in the cell.
    pub state: PresentState,
    /// What it is connected as, by a comparison of the layout as it was before this call.
    pub check: LinkCheck,
}

#[derive(Debug, Clone, Copy)]
pub(crate) struct Limits {
    pub placed: usize,
    pub shapes: usize,
}

const LIMITS: Limits = Limits { placed: MAX_PLACED, shapes: MAX_GENERATED_SHAPES };

impl Session {
    /// What [`Self::place_layouts`] would do. It refuses the same and changes nothing.
    pub fn preview_layouts(&self, request: &PlaceRequest, base: Revision) -> Result<PlaceReport> {
        Ok(self.plan_layouts(request, base, LIMITS)?.0)
    }

    /// Place the layout of schematic instances in the layout of the same cell, and record in each placed cell which instance
    /// it stands for. It is one transaction, so undo takes away the cells, their records and every new library, cell and view
    /// together.
    ///
    /// - An instance of a transistor gets a generated cell. It is in the library with the name of the package, and equal
    ///   transistors share it. An instance of a cell of the design gets that cell.
    /// - An instance that has its cell already is not placed again. The report says whether the cell is still what the
    ///   instance asks for, and whether the drawing agrees with the record.
    /// - The cells keep the spacing rules to each other and to the rest of the layout. With a position of the caller's own,
    ///   nothing checks what is around it.
    ///
    /// # Refusals
    ///
    /// All asked instances are placed or none, and the refusal lists what is wrong with each. Refused are:
    ///
    /// - Another revision than that of the design, and a project whose package is not open.
    /// - An instance that nothing here can draw: another device than a transistor, one without a layout in the package, a size
    ///   that is not exact in nanometres or that the generator refuses, and a cell of the design without a layout.
    /// - A parameter that the layout would not show, unless the request ignores it.
    /// - An instance whose name a placed cell has that was not placed for it, unless it is to be replaced.
    /// - [`Which::Missing`], if the layout has a transistor outside of the cells that were placed for an instance. It could be one
    ///   that is missing here.
    /// - More than [`MAX_PLACED`] instances, and transistors of more than [`MAX_GENERATED_SHAPES`] shapes.
    pub fn place_layouts(&mut self, request: &PlaceRequest, base: Revision, origin: Origin) -> Result<PlaceReport> {
        self.place_layouts_within(request, base, origin, LIMITS)
    }

    fn place_layouts_within(&mut self, request: &PlaceRequest, base: Revision, origin: Origin, limits: Limits) -> Result<PlaceReport> {
        let (mut report, draft) = self.plan_layouts(request, base, limits)?;
        if let Some(draft) = draft {
            let label = match &report.placed[..] {
                [only] => format!("Place the layout of {}", quoted(&only.name)),
                all => format!("Place the layout of {} instances", all.len()),
            };
            report.changes = Some(self.execute(draft.into_transaction(label, origin)?)?);
            report.layout = self.database.find_view(self.database.view(request.schematic)?.cell, ViewKind::Layout)?;
        }
        Ok(report)
    }

    /// The report, and the edit if there is something to place.
    pub(crate) fn plan_layouts(&self, request: &PlaceRequest, base: Revision, limits: Limits) -> Result<(PlaceReport, Option<Draft>)> {
        self.check_base(WHAT, "the placement", base)?;
        self.check_schematic(WHAT, request.schematic)?;
        let technology = self.technology()?;
        let schematic = self.database.view(request.schematic)?;
        let asked = asked_instances(request, schematic, technology, limits)?;
        let layout = self.database.find_view(schematic.cell, ViewKind::Layout)?;
        let there = Placed::read(&self.database, layout)?;
        let replace = matches!(request.which, Which::Named { replace: true, .. });

        // What is there, and what is to be placed.
        let mut states = States::new(self);
        let (mut present, mut jobs, mut problems) = (Vec::new(), Vec::new(), Problems::default());
        for &instance in asked.values() {
            let linked = there.linked.get(&instance.id).copied();
            let state = linked.map(|placed| states.of(instance, placed));
            if let (Some(placed), Some(state)) = (linked, &state)
                && !(replace && *state != PresentState::Current)
            {
                present.push((instance, placed, state.clone()));
                continue;
            }
            match there.named.get(instance.name.as_str()).copied() {
                _ if instance.array.is_some() => problems.add(instance, "it is an array, and only single instances have a layout"),
                Some(placed) if placed.array.is_some() => {
                    problems.add(instance, "the layout has an array of this name, which is not replaced; remove it, or give it another name");
                }
                Some(placed) if !replace => problems.add(instance, there.why_taken(placed)),
                replaced => jobs.push(Job { instance, replaced, cell: 0 }),
            }
        }
        let mut cells = Cells::new(self, request, limits);
        for job in &mut jobs {
            match cells.find(job.instance)? {
                Ok(cell) => job.cell = cell,
                Err(reason) => problems.add(job.instance, reason),
            }
        }
        problems.check()?;

        let options = CompareOptions {
            // A copy of an `m` above 1 is a channel of its own in the layout.
            reduction: Reduction { parallel_transistors: ParallelTransistors::AddMultipliers, ..Reduction::default() },
            ..CompareOptions::default()
        };
        let probe = layout.filter(|_| !present.is_empty()).map(|layout| self.cross_probe(layout, request.schematic, &options));
        if let (Which::Missing { .. }, Some(layout), false) = (&request.which, layout, jobs.is_empty()) {
            self.check_nothing_else_drawn(layout, &there, probe.as_ref().and_then(|probe| probe.as_ref().ok()))?;
        }
        let present = present.into_iter().map(|(instance, placed, state)| {
            let check = match &probe {
                Some(Ok(probe)) => self.meant_place(probe, &[instance.id])?.map(|place| place.check),
                Some(Err(refusal)) => Some(LinkCheck::Undecided(reason(refusal.clone()))),
                None => None,
            };
            let check = check.unwrap_or_else(|| LinkCheck::Undecided("no comparison was made".to_owned()));
            Ok(PresentLayout { instance: instance.id, name: instance.name.clone(), placed: placed.id, state, check })
        });
        let replaced: BTreeSet<InstanceId> = jobs.iter().filter_map(|job| job.replaced).map(|placed| placed.id).collect();
        let gone = there.gone.iter().filter(|placed| !replaced.contains(&placed.id)).map(|placed| placed.name.clone()).collect();
        let mut report = PlaceReport {
            changes: None,
            layout,
            placed: Vec::new(),
            present: present.collect::<Result<_>>()?,
            gone,
            distance: None,
            without_spacing: Vec::new(),
            unchecked: Vec::new(),
        };
        if jobs.is_empty() {
            return Ok((report, None));
        }

        let drawn: BTreeSet<LayerId> = jobs.iter().flat_map(|job| &cells.found[job.cell].layers).copied().collect();
        (report.without_spacing, report.unchecked) = row::unchecked(technology, &drawn);
        let transforms = self.positions(request, &jobs, &cells, layout, &drawn, &mut report.distance)?;
        let mut placed = Vec::with_capacity(jobs.len());
        for (job, transform) in jobs.iter().zip(&transforms) {
            placed.push(cells.found[job.cell].report(job, *transform, &request.ignore)?);
        }
        report.placed = placed;
        let draft = self.draft_layouts(schematic.cell, layout, &jobs, cells, &transforms)?;
        Ok((report, Some(draft)))
    }

    /// Refuse to place what is missing in a layout that may have it, drawn by hand or imported.
    fn check_nothing_else_drawn(&self, layout: ViewId, there: &Placed<'_>, probe: Option<&CrossProbe>) -> Result<()> {
        let view = self.database.view(layout)?;
        if view.shapes.is_empty() && view.instances.is_empty() {
            return Ok(());
        }
        let refuse = |reason: String| Refusal::unsupported(WHAT, format!("{reason}. Name the instances to place, so that none gets a second layout"));
        let own;
        let extraction = match probe {
            Some(probe) => probe.extraction(),
            None => {
                let unread =
                    |refusal| refuse(format!("the layout could not be searched for transistors that are drawn already: {}", reason(refusal)));
                own = self.extract_layout_netlist(layout).map_err(unread)?;
                &own
            }
        };
        if let Some(finding) = extraction.findings().iter().find(|finding| finding.problem.may_hide_transistor()) {
            let at = finding.places.first().map(|place| format!(" at {}", place_text(&place.area))).unwrap_or_default();
            return Err(refuse(format!("the layout may have a transistor{at} that is not understood: {}", finding.problem)));
        }
        let cells = there.linked.values().map(|placed| placed.id).collect();
        if let Some(device) = self.channel_outside(extraction, &cells)? {
            let at = place_text(&device.channel);
            let reason = format!("the layout has a transistor {:?} at {at} that is in no cell placed for an instance, or not wholly", device.device);
            return Err(refuse(reason));
        }
        Ok(())
    }

    /// Where each cell goes.
    fn positions(
        &self,
        request: &PlaceRequest,
        jobs: &[Job<'_>],
        cells: &Cells<'_>,
        layout: Option<ViewId>,
        drawn: &BTreeSet<LayerId>,
        distance: &mut Option<Coord>,
    ) -> Result<Vec<Transform>> {
        let technology = self.technology()?;
        if let Which::Named { at: Some(at), .. } = &request.which {
            return Ok(vec![*at; jobs.len()]);
        }
        let mut around = match layout {
            Some(layout) if self.has_shapes(layout)? => Some(self.database.bounding_box(layout)?),
            _ => None,
        };
        let mut transforms = Vec::with_capacity(jobs.len());
        for job in jobs {
            let transform = job.replaced.map(|placed| placed.transform);
            if let Some(transform) = &transform {
                if !is_on_grid(transform, technology.grid) {
                    let reason =
                        format!("the placed cell {:?} is off the grid of {} nm; move it onto the grid first", job.instance.name, technology.grid);
                    return Err(Refusal::unsupported(WHAT, reason));
                }
                // The new cell can reach further than the old one did.
                let bounds = moved(&cells.found[job.cell].bounds, transform)?;
                around = Some(around.map_or(Ok(bounds), |around| around.union(&bounds))?);
            }
            transforms.push(transform);
        }
        let asked = match request.which {
            Which::Missing { distance } | Which::Named { distance, .. } => distance,
        };
        let Needed { distance: needed, from } = row::needed(technology, drawn)?;
        if let Some(asked) = asked.filter(|&asked| asked < needed) {
            let from = from.unwrap_or_else(|| "the grid".to_owned());
            return Err(Refusal::invalid(WHAT, format!("a distance of {asked} nm is too small: {from} asks for {needed} nm")));
        }
        let used = asked.unwrap_or(needed);
        let mut row = Row::behind(around, used, technology.grid);
        jobs.iter()
            .zip(transforms)
            .map(|(job, transform)| {
                if let Some(transform) = transform {
                    return Ok(transform);
                }
                *distance = Some(used);
                row.place(&cells.found[job.cell].bounds)
            })
            .collect()
    }

    fn has_shapes(&self, layout: ViewId) -> Result<bool> {
        for (cell, _) in self.database.hierarchy(layout)? {
            if let Some(view) = self.database.find_view(cell, ViewKind::Layout)?
                && !self.database.view(view)?.shapes.is_empty()
            {
                return Ok(true);
            }
        }
        Ok(false)
    }

    /// The whole edit: the library, the new cells, the layout, what is replaced, and then every placed cell.
    fn draft_layouts(&self, cell: CellId, layout: Option<ViewId>, jobs: &[Job<'_>], cells: Cells<'_>, transforms: &[Transform]) -> Result<Draft> {
        let mut draft = Draft::new(&self.database)?;
        let Cells { found, new, home, .. } = cells;
        let mut made = Vec::new();
        if !new.is_empty() {
            let library = match home {
                Some(library) => library,
                None => {
                    let name = self.technology()?.lock.name.clone();
                    created(draft.run(Command::CreateLibrary { name })?, |object| if let Created::Library(id) = object { Some(id) } else { None })?
                }
            };
            let count = new.len();
            made = draft.run(Command::AppendLayouts { library, layouts: new })?.into_iter().filter_map(cell_of).collect();
            if made.len() != count {
                return Err(Refusal::invalid(WHAT, format!("{count} cells were to be added, and {} were", made.len())));
            }
        }
        let layout =
            match layout {
                Some(layout) => layout,
                None => created(draft.run(Command::AddView { cell, kind: ViewKind::Layout })?, |object| {
                    if let Created::View(id) = object { Some(id) } else { None }
                })?,
            };
        for placed in jobs.iter().filter_map(|job| job.replaced) {
            draft.run(Command::RemoveInstance { view: layout, instance: placed.id })?;
        }
        for (job, &transform) in jobs.iter().zip(transforms) {
            let master = match found[job.cell].id {
                Where::Cell(id) => id,
                Where::New(at) => *made.get(at).ok_or_else(|| Refusal::invalid(WHAT, "a new cell was not added"))?,
            };
            draft.run(Command::PlaceFor { view: layout, master, placed_for: job.instance.id, transform })?;
        }
        Ok(draft)
    }
}

/// The instances that a request is about, by identifier, after every check that needs no layout.
fn asked_instances<'a>(
    request: &PlaceRequest,
    schematic: &'a CellView,
    technology: &Technology,
    limits: Limits,
) -> Result<BTreeMap<InstanceId, &'a Instance>> {
    let refuse = |reason: String| Err(Refusal::invalid(WHAT, reason));
    let count = match &request.which {
        Which::Missing { .. } => schematic.instances.len(),
        Which::Named { instances, .. } => instances.len(),
    };
    if count > limits.placed {
        return Err(Refusal::unsupported(WHAT, format!("{count} instances are above the limit of {} in one call", limits.placed)));
    }
    let Which::Named { instances, at, distance, replace } = &request.which else {
        return Ok(schematic.instances.iter().map(|(&id, instance)| (id, instance)).collect());
    };
    if instances.is_empty() {
        return refuse("no instance is named".to_owned());
    }
    if let Some(at) = at {
        if instances.len() > 1 {
            return refuse(format!("a position is for one instance, and {} are named", instances.len()));
        }
        if *replace {
            return refuse("a cell that is replaced keeps its position, so none can be given".to_owned());
        }
        if distance.is_some() {
            return refuse("a cell with a position is in no row, so a distance has no meaning for it".to_owned());
        }
        if !is_on_grid(at, technology.grid) {
            let (x, y) = (at.offset.x, at.offset.y);
            return refuse(format!("the position ({x}, {y}) is off the grid of {} nm", technology.grid));
        }
    }
    let mut asked = BTreeMap::new();
    for id in instances {
        let Some(instance) = schematic.instances.get(id) else { return refuse(format!("the schematic has no instance {}", id.0)) };
        if asked.insert(*id, instance).is_some() {
            return refuse(format!("instance {:?} is named twice", instance.name));
        }
    }
    Ok(asked)
}

fn is_on_grid(transform: &Transform, grid: Coord) -> bool {
    grid > 0 && transform.offset.x % grid == 0 && transform.offset.y % grid == 0
}

fn moved(bounds: &Rect, transform: &Transform) -> Result<Rect> {
    Ok(Rect::from_corners(transform.apply(bounds.min)?, transform.apply(bounds.max)?))
}

fn place_text(area: &Rect) -> String {
    format!("({}, {}) to ({}, {})", area.min.x, area.min.y, area.max.x, area.max.y)
}

/// What is wrong with each instance.
#[derive(Default)]
struct Problems {
    listed: Vec<String>,
    count: usize,
}

impl Problems {
    fn add(&mut self, instance: &Instance, reason: impl AsRef<str>) {
        self.count += 1;
        if self.listed.len() < LISTED {
            self.listed.push(format!("{}: {}", quoted(&instance.name), reason.as_ref()));
        }
    }

    fn check(self) -> Result<()> {
        if self.count == 0 {
            return Ok(());
        }
        let more = if self.count > self.listed.len() { format!("; and {} more", self.count - self.listed.len()) } else { String::new() };
        Err(Refusal::unsupported(WHAT, format!("nothing was placed. {}{more}", self.listed.join("; "))))
    }
}

/// The placed cells of the layout before the edit.
#[derive(Default)]
struct Placed<'a> {
    named: HashMap<&'a str, &'a Instance>,
    /// By the instance of the schematic that a record leads to.
    linked: BTreeMap<InstanceId, &'a Instance>,
    gone: Vec<&'a Instance>,
}

impl<'a> Placed<'a> {
    fn read(database: &'a Database, layout: Option<ViewId>) -> Result<Self> {
        let mut placed = Self::default();
        let Some(layout) = layout else { return Ok(placed) };
        for instance in database.view(layout)?.instances.values() {
            placed.named.insert(&instance.name, instance);
            match database.layout_link(layout, instance.id)? {
                LayoutLink::None => {}
                LayoutLink::To(meant) => {
                    placed.linked.insert(meant, instance);
                }
                LayoutLink::Gone(_) => placed.gone.push(instance),
            }
        }
        Ok(placed)
    }

    fn why_taken(&self, placed: &Instance) -> &'static str {
        if self.gone.iter().any(|gone| gone.id == placed.id) {
            "the layout has a cell of this name that was placed for an instance that is gone; replace it (--replace) to place the right one there"
        } else {
            "the layout has a cell of this name, and nothing records that it was placed for this instance; replace it (--replace) to place the right \
             one there, or remove it"
        }
    }
}

/// One instance to place a cell for.
struct Job<'a> {
    instance: &'a Instance,
    replaced: Option<&'a Instance>,
    /// Its position in [`Cells::found`].
    cell: usize,
}

/// A cell of the design, or the position of one that is added.
#[derive(Debug, Clone, Copy)]
enum Where {
    Cell(CellId),
    New(usize),
}

/// A cell that instances get.
struct Found {
    id: Where,
    name: (String, String),
    source: CellFrom,
    params: Option<MosParams>,
    bounds: Rect,
    /// In the coordinates of the cell.
    pins: Vec<PinMetal>,
    layers: BTreeSet<LayerId>,
}

impl Found {
    fn report(&self, job: &Job<'_>, transform: Transform, ignore: &[String]) -> Result<PlacedLayout> {
        let pin = |pin: &PinMetal| -> Result<PinMetal> {
            let islands = pin.islands.iter().map(|(layer, area)| Ok((*layer, moved(area, &transform)?))).collect::<Result<_>>()?;
            Ok(PinMetal { terminal: pin.terminal.clone(), islands })
        };
        Ok(PlacedLayout {
            instance: job.instance.id,
            name: job.instance.name.clone(),
            master: self.name.clone(),
            source: self.source.clone(),
            params: self.params.clone(),
            transform,
            bounds: moved(&self.bounds, &transform)?,
            pins: self.pins.iter().map(pin).collect::<Result<_>>()?,
            ignored: ignored(&job.instance.parameters, ignore),
            replaced: job.replaced.map(|placed| placed.id),
        })
    }
}

/// The cell for a generated transistor if there is one, its name, and where it is from.
type Named = (Option<CellId>, String, CellFrom);

/// What tells two cells apart: the cell of the design, or the numbers that a transistor is drawn with.
#[derive(PartialEq, Eq, PartialOrd, Ord)]
enum Kind {
    Design(CellId),
    Transistor { device: CellId, finger_width: Coord, length: Coord, fingers: u32, multiplier: u32 },
}

/// The different cells of one call, each found or generated once.
struct Cells<'a> {
    session: &'a Session,
    request: &'a PlaceRequest,
    limits: Limits,
    /// The library for generated cells, which has the name of the package.
    home: Option<LibraryId>,
    known: BTreeMap<Kind, std::result::Result<usize, String>>,
    found: Vec<Found>,
    new: Vec<LayoutDefinition>,
    /// How many shapes were generated.
    shapes: usize,
}

impl<'a> Cells<'a> {
    fn new(session: &'a Session, request: &'a PlaceRequest, limits: Limits) -> Self {
        let name = session.technology.as_ref().map(|technology| technology.lock.name.as_str());
        let home = session.database.libraries().find(|library| Some(library.name.as_str()) == name).map(|library| library.id);
        Self { session, request, limits, home, known: BTreeMap::new(), found: Vec::new(), new: Vec::new(), shapes: 0 }
    }

    /// The cell for an instance, or why there is none. A refusal is about the whole call.
    fn find(&mut self, instance: &Instance) -> Result<std::result::Result<usize, String>> {
        let session = self.session;
        let (kind, wanted) = match asked_cell(session, instance) {
            Err(refusal) => return Ok(Err(reason(refusal))),
            Ok(None) if !instance.parameters.is_empty() => {
                return Ok(Err("it sets parameters, and a cell of the design takes none".to_owned()));
            }
            Ok(None) => (Kind::Design(instance.master), None),
            Ok(Some(device)) => match mos_params(device, &instance.parameters, &self.request.ignore, self.request.bulk_contact) {
                Err(refusal) => return Ok(Err(reason(refusal))),
                Ok(params) => {
                    let MosParams { finger_width, length, fingers, multiplier, .. } = params;
                    (Kind::Transistor { device: instance.master, finger_width, length, fingers, multiplier }, Some((device, params)))
                }
            },
        };
        if let Some(known) = self.known.get(&kind) {
            return Ok(known.clone());
        }
        let found = match wanted {
            Some((device, params)) => self.transistor(device, params)?,
            None => design_cell(&session.database, instance.master).map_err(reason),
        };
        let found = found.map(|found| {
            self.found.push(found);
            self.found.len() - 1
        });
        self.known.insert(kind, found.clone());
        Ok(found)
    }

    /// Generate a transistor, and look for its cell in the library.
    fn transistor(&mut self, device: &DeviceDef, params: MosParams) -> Result<std::result::Result<Found, String>> {
        let technology = self.session.technology()?;
        let generated = match generate(technology, device, &params) {
            Ok(generated) => generated,
            Err(refusal) => {
                let mut why = reason(refusal);
                // A package can say how to draw the transistor and not its bulk contact.
                if params.bulk_contact && generate(technology, device, &MosParams { bulk_contact: false, ..params }).is_ok() {
                    why.push_str("; without a bulk contact (--no-tap) it can be drawn, and then nothing in the layout connects its bulk");
                }
                return Ok(Err(why));
            }
        };
        self.shapes += generated.shapes.len();
        if self.shapes > self.limits.shapes {
            let reason =
                format!("the different transistors have {} shapes or more, above the limit of {} in one call", self.shapes, self.limits.shapes);
            return Err(Refusal::unsupported(WHAT, reason));
        }
        let library = technology.lock.name.clone();
        let (id, name, source) = match self.name(&generated, &params)? {
            Ok(found) => found,
            Err(reason) => return Ok(Err(reason)),
        };
        let bounds = generated.bounding_box()?;
        let layers = generated.shapes.iter().map(|(layer, _)| *layer).collect();
        let pins = generated
            .pins
            .iter()
            .map(|pin| PinMetal { terminal: pin.name.clone(), islands: pin.islands.iter().map(|island| (island.layer, island.area)).collect() });
        let pins = pins.collect();
        let id = id.map_or(Where::New(self.new.len()), Where::Cell);
        if matches!(id, Where::New(_)) {
            self.new.push(LayoutDefinition { name: name.clone(), shapes: generated.shapes, placements: Vec::new() });
        }
        Ok(Ok(Found { id, name: (library, name), source, params: Some(params), bounds, pins, layers }))
    }

    /// The name for a generated cell, with the cell that has these shapes already. A cell with other shapes is never used or
    /// changed.
    fn name(&self, generated: &GeneratedCell, params: &MosParams) -> Result<std::result::Result<Named, String>> {
        let design = &self.session.database;
        let first = generated.content_name(params)?;
        let Some(home) = self.home else { return Ok(Ok((None, first, CellFrom::Generated))) };
        let mut is_edited = false;
        for suffix in 1..=LAST_SUFFIX {
            let name = if suffix == 1 { first.clone() } else { format!("{first}_{suffix}") };
            let beside = || CellFrom::BesideEdited { edited: first.clone() };
            let Ok(cell) = design.find_cell(home, &name) else {
                let library = design.library(home)?;
                if library.read_only {
                    return Ok(Err(format!("library {:?} is read-only, so the cell of the transistor cannot be added", library.name)));
                }
                return Ok(Ok((None, name, if is_edited { beside() } else { CellFrom::Generated })));
            };
            if holds(design, cell, &generated.shapes)? {
                return Ok(Ok((Some(cell), name, if is_edited { beside() } else { CellFrom::Reused })));
            }
            is_edited = true;
        }
        Ok(Err(format!("cell {first:?} and all of its copies up to {first}_{LAST_SUFFIX} were edited, so there is no name left for the right one")))
    }
}

/// The transistor of the package that an instance places, or nothing for a cell of the design. An instance of another device is
/// refused.
fn asked_cell<'a>(session: &'a Session, instance: &Instance) -> Result<Option<&'a DeviceDef>> {
    let name = &session.database.cell(instance.master)?.name;
    let Some(device) = session.technology()?.devices.iter().find(|device| device.name == *name) else { return Ok(None) };
    schematic::check_device_cell(&session.database, instance.master, device)?;
    let by_hand = |reason: String| Refusal::unsupported(WHAT, format!("{reason}; draw it by hand"));
    if !matches!(device.kind, DeviceKind::Nmos | DeviceKind::Pmos) {
        let kind = format!("{:?}", device.kind).to_lowercase();
        return Err(by_hand(format!("device {name:?} is a {kind}, and only transistors can be generated")));
    }
    device.mos_layout().map_err(|refusal| by_hand(reason(refusal)))?;
    Ok(Some(device))
}

fn generate(technology: &Technology, device: &DeviceDef, params: &MosParams) -> Result<GeneratedCell> {
    if device.kind == DeviceKind::Pmos { pcell::pmos(technology, params) } else { pcell::nmos(technology, params) }
}

/// The layout of a cell of the design, if it has one with something in it.
fn design_cell(design: &Database, id: CellId) -> Result<Found> {
    let cell = design.cell(id)?;
    let refuse = |why: &str| Refusal::invalid(WHAT, format!("cell {:?} {why}; draw, import or place its layout first", cell.name));
    let layout = design.find_view(id, ViewKind::Layout)?.ok_or_else(|| refuse("has no layout"))?;
    let view = design.view(layout)?;
    if view.shapes.is_empty() && view.instances.is_empty() {
        return Err(refuse("has an empty layout"));
    }
    let bounds = design.bounding_box(layout)?;
    let mut layers = BTreeSet::new();
    for (inner, _) in design.hierarchy(layout)? {
        if let Some(view) = design.find_view(inner, ViewKind::Layout)? {
            let shapes = design.view(view)?.shapes.values().filter(|shape| !matches!(shape.geometry, Geometry::Label { .. }));
            layers.extend(shapes.map(|shape| shape.layer));
        }
    }
    let name = (design.library(cell.library)?.name.clone(), cell.name.clone());
    Ok(Found { id: Where::Cell(id), name, source: CellFrom::DesignCell, params: None, bounds, pins: Vec::new(), layers })
}

/// Whether the layout of a cell is exactly these shapes, in any order, and nothing else.
fn holds(design: &Database, cell: CellId, shapes: &[(LayerId, Geometry)]) -> Result<bool> {
    let Some(layout) = design.find_view(cell, ViewKind::Layout)? else { return Ok(false) };
    let view = design.view(layout)?;
    if view.shapes.len() != shapes.len() || !(view.instances.is_empty() && view.nets.is_empty() && view.ports.is_empty()) {
        return Ok(false);
    }
    let sorted = |shapes: &mut dyn Iterator<Item = (LayerId, &Geometry)>| -> Option<Vec<(LayerId, [Coord; 4])>> {
        let corners = shapes.map(|(layer, geometry)| match geometry {
            Geometry::Rect(Rect { min, max }) => Some((layer, [min.x, min.y, max.x, max.y])),
            _ => None,
        });
        let mut corners: Vec<_> = corners.collect::<Option<_>>()?;
        corners.sort_unstable();
        Some(corners)
    };
    let drawn = sorted(&mut view.shapes.values().map(|shape| (shape.layer, &shape.geometry)));
    Ok(drawn.is_some() && drawn == sorted(&mut shapes.iter().map(|(layer, geometry)| (*layer, geometry))))
}

fn cell_of(object: Created) -> Option<CellId> {
    if let Created::Cell(id) = object { Some(id) } else { None }
}
