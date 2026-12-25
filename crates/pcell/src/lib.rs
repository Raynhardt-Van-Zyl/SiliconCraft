//! Parametric cells: deterministic, versioned device generators, native and scripted
//!
//! - Design: DESIGN_SPEC.md §9
//! - Milestone: M2
//! - Reuse: Scripted PCells run in SolidCraft's sandboxed Rhai runtime `craft-script` (tangency-labs/solidcraft crates/script), as a git dependency.
//!
//! **Status:** [`nmos`], [`pmos`], [`via_array`] and [`guard_ring`] draw cells from an installed
//! package, and [`validate`] checks their parameters. [`resistor`] and [`capacitor`] return
//! [`Refusal::NotImplemented`] because the package format declares no layout for them, and so does
//! [`scripted`], which needs `craft-script`.
//!
//! Every dimension comes from a parameter, a via definition or a declared rule. A generator refuses
//! when a rule it depends on isn't declared or forbids what the cell has to do, such as a gate over active,
//! and names every such rule. It then has native DRC check the finished rectangles, rule by rule: a
//! [`GeneratedCell`] meets every declared width, spacing, enclosure, extension and area rule on its own
//! shapes, as docs/pdk-package-format.md defines them. [`RuleReport`] names the rules nobody checked. Nothing
//! here checks the distance between a cell and its neighbours.
//!
//! [`GeneratedCell::content_name`] gives a transistor a cell name that stands for all of its contents, so that equal ones can
//! share one cell of a library.

use siliconcraft_database::Geometry;
use siliconcraft_geometry::{Coord, Rect};
use siliconcraft_pdk::{LayerId, PdkLock, Technology};
pub use siliconcraft_refusal::{Refusal, Result};

mod guard_ring;
mod measure;
mod mos;
mod name;
mod params;
mod place;
mod rules;
#[cfg(test)]
mod tests;
mod via_array;
mod write;

pub use params::validate;

/// Most rectangles in one generated cell. They are counted before any of them is made, so that a few large
/// parameters cannot fill the memory.
pub const MAX_SHAPES: usize = 1 << 14;

/// MOSFET parameters (DESIGN_SPEC.md §9). The terminal configuration that the spec asks for is not one of
/// them yet: every row starts with a source and has its gate contacts on top.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MosParams {
    /// Name of an NMOS or PMOS device of the technology.
    pub device: String,
    /// Drawn channel width of ONE gate finger. [`MosParams::total_width`] is the width of the
    /// transistor.
    pub finger_width: Coord,
    /// Drawn channel length.
    pub length: Coord,
    /// Gates side by side in one diffusion. They share source and drain regions, and the cell joins
    /// their gates, sources and drains.
    pub fingers: u32,
    /// Separate copies of the row of fingers, left to right. The cell does not join them: every pin
    /// has one island for each copy.
    pub multiplier: u32,
    /// Whether to draw the device's bulk tap below the row.
    pub bulk_contact: bool,
}

impl MosParams {
    /// Channel width of all fingers of all copies together.
    pub fn total_width(&self) -> Result<Coord> {
        let width = i128::from(self.finger_width) * i128::from(self.fingers);
        let width = width.checked_mul(i128::from(self.multiplier)).and_then(|width| Coord::try_from(width).ok());
        width.ok_or(Refusal::overflow("pcell::MosParams::total_width"))
    }
}

/// A parameter value.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ParamValue {
    /// In nanometres.
    Length(Coord),
    Count(u32),
    Flag(bool),
    Text(String),
}

/// The type and range of a parameter. Forms, tool schemas and [`validate`] all read it from here.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Allowed {
    /// `min`, `min + step` and so on, up to `max`.
    Length {
        min: Coord,
        max: Option<Coord>,
        step: Coord,
    },
    Count {
        min: u32,
        max: u32,
    },
    Flag,
    /// One of these texts.
    OneOf(Vec<String>),
}

/// A parameter a generator accepts.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParamDef {
    pub name: String,
    /// `None` means that the caller must give a value.
    pub default: Option<ParamValue>,
    pub allowed: Allowed,
    pub description: String,
}

/// One connected piece of a terminal: a metal rectangle that a wire may land on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PinIsland {
    /// Index of the rectangle in [`GeneratedCell::shapes`]. If one transaction appends this cell alone,
    /// its `ChangeSet::created` lists the cell, the view and then the shapes, so the rectangle is entry
    /// `2 + shape`.
    pub shape: usize,
    pub layer: LayerId,
    pub area: Rect,
}

/// A terminal of a generated cell. The cell does not connect the islands of a pin to each other: that
/// is left to the router. A pin without islands has no contact in the cell.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GeneratedPin {
    /// The device's own name for the terminal.
    pub name: String,
    pub islands: Vec<PinIsland>,
}

/// What a cell was generated with. The same source and parameters always give the same cell.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CellSource {
    pub generator: String,
    pub version: u32,
    pub pdk: PdkLock,
}

/// A rule that a generated cell may break.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UncheckedRule {
    pub id: String,
    pub reason: String,
}

/// What is known about each rule of the technology. Every rule is in exactly one list, in package
/// order. A cell that breaks a measured rule is refused, so there is no list for that.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RuleReport {
    /// Width, spacing, enclosure, extension and area rules that the shapes of this cell meet on their
    /// own.
    pub measured: Vec<String>,
    /// Rules that hold because this cell has no shape on a layer they name. A `min_enclosure` whose outer
    /// layer is missing doesn't hold unless it allows a shape beside that layer.
    pub not_drawn: Vec<String>,
    /// Density rules, and rules that the package gives only as text.
    pub unchecked: Vec<UncheckedRule>,
}

/// The output of a generator. `shapes` has the element type of `LayoutDefinition::shapes` in
/// `siliconcraft-commands`, so a cell can be appended to a library as it is. The pins, the source and
/// the rule report have no place in the design database yet.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GeneratedCell {
    pub source: CellSource,
    /// Rectangles ordered by layer ID, then bottom, left, top and right. Rectangles on one layer may
    /// share an edge but never overlap.
    pub shapes: Vec<(LayerId, Geometry)>,
    /// All four terminals of a transistor in the device's order, the bulk of a guard ring, or nothing
    /// for a via array.
    pub pins: Vec<GeneratedPin>,
    pub rules: RuleReport,
}

impl GeneratedCell {
    /// The bounds of all shapes, which is what [`guard_ring`] takes as `around`.
    pub fn bounding_box(&self) -> Result<Rect> {
        let mut bounds: Option<Rect> = None;
        for (_, geometry) in &self.shapes {
            let shape = geometry.bounding_box()?;
            bounds = Some(bounds.map_or(Ok(shape), |bounds| bounds.union(&shape))?);
        }
        bounds.ok_or_else(|| Refusal::invalid("pcell::GeneratedCell::bounding_box", "the cell has no shapes"))
    }
}

/// A parametric cell generator. The same parameters, version and technology always give the same cell.
pub trait Generator {
    /// The generator's name.
    fn name(&self) -> &str;
    /// Bumped whenever output changes for the same parameters.
    fn version(&self) -> u32;
    /// The parameters it accepts in this technology. `values` may be partial or wrong. A device or via
    /// it names narrows the ranges of the other parameters. A device that the package declares without a
    /// layout, or with limits that its rules don't allow, is refused.
    fn parameters(&self, technology: &Technology, values: &[(String, ParamValue)]) -> Result<Vec<ParamDef>>;
    /// Generate the cell. Validates the values first.
    fn generate(&self, technology: &Technology, values: &[(String, ParamValue)]) -> Result<GeneratedCell>;
}

/// Generates NMOS transistors: see [`nmos`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Nmos;

/// Generates PMOS transistors: see [`pmos`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Pmos;

/// Generates via and contact arrays: see [`via_array`]. The lower left corner is at the origin.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ViaArray;

/// Generates guard rings: see [`guard_ring`]. The lower left corner of the area inside is at the origin.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct GuardRing;

/// Every native generator.
pub fn generators() -> [&'static dyn Generator; 4] {
    [&Nmos, &Pmos, &ViaArray, &GuardRing]
}

/// An NMOS transistor.
///
/// The origin is the lower left corner of the first channel, and current flows along x. The gate
/// crosses the diffusion in exactly `fingers * multiplier` rectangles of `length` by `finger_width`.
/// Source and drain regions alternate from the left, beginning with a source. Metal straps join the
/// sources below the diffusion and the drains above it, and a gate bar above that joins the gates. One
/// implant, tap, well and set of markers serve all copies of a multiplier.
///
/// A finger narrower than one contact with its enclosure is refused. No wider contact head is drawn,
/// because the package has no rule for the diffusion corner that would put beside the gate.
pub fn nmos(technology: &Technology, params: &MosParams) -> Result<GeneratedCell> {
    Nmos.generate(technology, &params.values())
}

/// A PMOS transistor with its well, drawn like [`nmos`].
pub fn pmos(technology: &Technology, params: &MosParams) -> Result<GeneratedCell> {
    Pmos.generate(technology, &params.values())
}

/// TODO(M2): A resistor of a PDK resistor device. The package format declares no layout for one yet.
pub fn resistor(_technology: &Technology, _device: &str, _width: Coord, _length: Coord) -> Result<GeneratedCell> {
    Err(Refusal::not_implemented("pcell::resistor", "§9"))
}

/// TODO(M2): A capacitor of a PDK capacitor device. The package format declares no layout for one yet.
pub fn capacitor(_technology: &Technology, _device: &str, _width: Coord, _length: Coord) -> Result<GeneratedCell> {
    Err(Refusal::not_implemented("pcell::capacitor", "§9"))
}

/// The largest array of one via that fits in an area, with both layers drawn over the whole area.
///
/// The cuts form a grid at the least legal pitch. It is centred, and a spare grid step goes to the right
/// and top. `via` is an exact name: `Technology::via_between` lists the choices for two layers. An array
/// of a contact draws no implant or well, so it adds contacts to a diffusion that has them already. It
/// is not a tap.
pub fn via_array(technology: &Technology, via: &str, area: Rect) -> Result<GeneratedCell> {
    params::draw_vias(technology, via, &area)
}

/// A closed ring with the bulk tap of `device`, contacted all round and in the corners.
///
/// An NMOS device gives a p-type ring and a PMOS device an n-type ring. The ring keeps the widest
/// declared spacing of each of its layers to `around`, so shapes on any layer may reach the edge of that
/// area. For its contacts that includes the cut spacing of every via on the same cut layer. If the
/// device has a well, the ring fills its opening with it. The function sees only a rectangle: put only
/// devices of the same kind inside, or the well covers a device it must not. The ring has none of the
/// device's markers.
pub fn guard_ring(technology: &Technology, device: &str, around: Rect, ring_width: Coord) -> Result<GeneratedCell> {
    params::draw_ring(technology, device, &around, ring_width)
}

/// TODO(M2): Load a scripted generator (Rhai, via `craft-script`).
pub fn scripted(_source: &str) -> Result<Box<dyn Generator>> {
    Err(Refusal::not_implemented("pcell::scripted", "§9"))
}
