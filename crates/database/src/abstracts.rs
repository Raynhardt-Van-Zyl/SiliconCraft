//! Abstract views: what the rest of a design has to know about a cell without its layout (ADR 0005).
//!
//! In an abstract view a shape with a net is metal of the pin on that net. A shape without a net is an area
//! that the cell blocks on its layer. What the shapes, nets and ports cannot say is in [`AbstractInfo`].

use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};
use siliconcraft_geometry::{Point, Rect};
use siliconcraft_pdk::LayerId;

use crate::store::{check_geometry, check_name};
use crate::{
    CellId, CellView, Database, Geometry, LibraryId, Net, NetId, Port, PortDirection, PortId, Refusal, Result, Shape, ShapeId, ViewId, ViewKind,
};

/// What an abstract view says besides its shapes, nets and ports.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AbstractInfo {
    /// The area that the cell takes when it is placed (LEF `SIZE`), in the coordinates of the view's shapes.
    pub outline: Rect,
    /// The layout structure whose coordinates the view uses (LEF `FOREIGN`). `None`: the source did not say.
    pub foreign: Option<String>,
    /// `None`: not stated.
    pub class: Option<CellClass>,
    pub symmetry: Symmetry,
    /// The placement sites that the cell fits on.
    pub sites: Vec<String>,
    /// The pins that differ from [`PinAttributes::usual`] for the direction of their port, by port id.
    pub pins: Vec<AbstractPin>,
    /// The shapes outside the first `PORT` block of their net, by shape id.
    pub later_ports: Vec<LaterPort>,
}

/// The attributes of the pin on one port.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AbstractPin {
    pub port: PortId,
    pub attributes: PinAttributes,
}

/// A shape that is not in the first `PORT` block of its pin. Blocks are joined inside the cell only, so a
/// router may not use the cell to get from one to the other.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LaterPort {
    pub shape: ShapeId,
    /// 1 for the second block. A shape that is not listed is in block 0.
    pub block: u32,
}

/// What an abstract says about a pin.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PinAttributes {
    pub direction: PinDirection,
    pub usage: PinUse,
    pub shape: Option<PinShape>,
}

/// The direction of a pin (LEF `DIRECTION`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PinDirection {
    Input,
    Output,
    OutputTristate,
    InOut,
    Feedthru,
}

/// What a pin is for (LEF `USE`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PinUse {
    Signal,
    Analog,
    Power,
    Ground,
    Clock,
}

/// How a pin meets its neighbours (LEF `SHAPE`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PinShape {
    Abutment,
    Ring,
    Feedthru,
}

/// The ways a cell may be turned over when it is placed (LEF `SYMMETRY`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Symmetry {
    pub x: bool,
    pub y: bool,
    pub r90: bool,
}

/// The kind of cell, with one variant for each wording of LEF `CLASS`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CellClass {
    Cover,
    CoverBump,
    Ring,
    Block,
    BlockBlackbox,
    BlockSoft,
    Pad,
    PadInput,
    PadOutput,
    PadInout,
    PadPower,
    PadSpacer,
    PadAreaio,
    Core,
    CoreFeedthru,
    CoreTiehigh,
    CoreTielow,
    CoreSpacer,
    CoreAntennacell,
    CoreWelltap,
    EndcapPre,
    EndcapPost,
    EndcapTopleft,
    EndcapTopright,
    EndcapBottomleft,
    EndcapBottomright,
}

/// An abstract without identifiers: what a reader returns, a command takes and a writer starts from. It is
/// not stored.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AbstractDefinition {
    /// The name of the cell.
    pub name: String,
    pub outline: Rect,
    pub foreign: Option<String>,
    pub class: Option<CellClass>,
    pub symmetry: Symmetry,
    pub sites: Vec<String>,
    pub pins: Vec<PinDefinition>,
    /// The areas that the cell blocks.
    pub obstructions: Vec<(LayerId, Geometry)>,
}

/// A pin of an [`AbstractDefinition`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PinDefinition {
    /// Also the name of its net.
    pub name: String,
    pub attributes: PinAttributes,
    /// One group for each `PORT` block, never an empty one. A pin without geometry has no group.
    pub ports: Vec<Vec<(LayerId, Geometry)>>,
}

impl PinAttributes {
    /// The attributes that a port of this direction has unless the record says otherwise.
    pub fn usual(direction: PortDirection) -> Self {
        let (direction, usage) = match direction {
            PortDirection::Input => (PinDirection::Input, PinUse::Signal),
            PortDirection::Output => (PinDirection::Output, PinUse::Signal),
            PortDirection::InOut => (PinDirection::InOut, PinUse::Signal),
            PortDirection::Supply => (PinDirection::InOut, PinUse::Power),
            PortDirection::Ground => (PinDirection::InOut, PinUse::Ground),
        };
        Self { direction, usage, shape: None }
    }

    /// The direction of the port. Power and ground pins are supplies whatever their own direction is.
    pub fn port_direction(self) -> PortDirection {
        match (self.usage, self.direction) {
            (PinUse::Power, _) => PortDirection::Supply,
            (PinUse::Ground, _) => PortDirection::Ground,
            (_, PinDirection::Input) => PortDirection::Input,
            (_, PinDirection::Output | PinDirection::OutputTristate) => PortDirection::Output,
            (_, PinDirection::InOut | PinDirection::Feedthru) => PortDirection::InOut,
        }
    }
}

impl AbstractInfo {
    /// Forget which `PORT` block a shape is in, because it is gone or on another net.
    pub(crate) fn forget_shape(&mut self, shape: ShapeId) {
        if let Ok(index) = self.later_ports.binary_search_by_key(&shape, |later| later.shape) {
            self.later_ports.remove(index);
        }
    }

    /// Forget the attributes of a port that is gone.
    pub(crate) fn forget_port(&mut self, port: PortId) {
        if let Ok(index) = self.pins.binary_search_by_key(&port, |pin| pin.port) {
            self.pins.remove(index);
        }
    }
}

/// Say which cell a refusal is about.
fn about_cell(name: &str, refusal: Refusal) -> Refusal {
    match refusal {
        Refusal::Invalid { what, reason } => Refusal::invalid(what, format!("cell {name:?}: {reason}")),
        Refusal::Unsupported { what, reason } => Refusal::unsupported(what, format!("cell {name:?}: {reason}")),
        other => other,
    }
}

fn check_outline(what: &'static str, outline: &Rect) -> Result<()> {
    if outline.min.x >= outline.max.x || outline.min.y >= outline.max.y {
        return Err(Refusal::invalid(what, "its outline has no area"));
    }
    Ok(())
}

fn check_shapes(what: &'static str, shapes: &[(LayerId, Geometry)]) -> Result<()> {
    for (_, geometry) in shapes {
        match geometry {
            Geometry::Label { text, .. } => {
                return Err(Refusal::unsupported(what, format!("the label {text:?}, because an abstract only has metal and blocked areas")));
            }
            Geometry::Rect(rect) if rect.min.x == rect.max.x || rect.min.y == rect.max.y => {
                return Err(Refusal::invalid(what, format!("a rectangle without area at ({}, {})", rect.min.x, rect.min.y)));
            }
            _ => check_geometry(what, geometry)?,
        }
    }
    Ok(())
}

fn check_definition(what: &'static str, definition: &AbstractDefinition) -> Result<()> {
    check_name(what, &definition.name)?;
    check_outline(what, &definition.outline)?;
    definition.foreign.iter().chain(&definition.sites).try_for_each(|name| check_name(what, name))?;
    let mut names = BTreeSet::new();
    for pin in &definition.pins {
        check_name(what, &pin.name)?;
        if !names.insert(pin.name.as_str()) {
            return Err(Refusal::invalid(what, format!("two pins are named {:?}", pin.name)));
        }
        for group in &pin.ports {
            if group.is_empty() {
                return Err(Refusal::invalid(what, format!("pin {:?} has a PORT group without shapes", pin.name)));
            }
            check_shapes(what, group)?;
        }
    }
    check_shapes(what, &definition.obstructions)
}

/// Check the record of a view that arrived from outside. One abstract has one stored form, so an entry that
/// says nothing is refused as well as one that is wrong.
pub(crate) fn check_record(what: &'static str, view: &CellView) -> Result<()> {
    let Some(info) = &view.abstract_info else {
        return Ok(());
    };
    let invalid = |reason: String| Err(Refusal::invalid(what, format!("the abstract record of view {:?}: {reason}", view.id)));
    if view.kind != ViewKind::Abstract {
        return invalid(format!("the view is a {:?} view", view.kind));
    }
    if let Err(Refusal::Invalid { reason, .. }) = check_outline(what, &info.outline) {
        return invalid(reason);
    }
    for name in info.foreign.iter().chain(&info.sites) {
        if let Err(Refusal::Invalid { reason, .. }) = check_name(what, name) {
            return invalid(reason);
        }
    }
    if !info.pins.is_sorted_by(|a, b| a.port < b.port) {
        return invalid("its pins are not in the order of their ports, each once".into());
    }
    for AbstractPin { port, attributes } in &info.pins {
        let Some(stored) = view.ports.get(port) else {
            return invalid(format!("it describes port {port:?}, which the view does not have"));
        };
        if attributes.port_direction() != stored.direction || *attributes == PinAttributes::usual(stored.direction) {
            return invalid(format!("{attributes:?} does not belong to port {:?} of direction {:?}", stored.name, stored.direction));
        }
    }
    if !info.later_ports.is_sorted_by(|a, b| a.shape < b.shape) {
        return invalid("its PORT blocks are not in the order of their shapes, each once".into());
    }
    for LaterPort { shape, block } in &info.later_ports {
        if *block == 0 || view.shapes.get(shape).is_none_or(|shape| shape.net.is_none()) {
            return invalid(format!("shape {shape:?} in PORT block {block} needs a net and a block from 1"));
        }
    }
    Ok(())
}

impl Database {
    /// Add an abstract view to the cell of that name, and create the cell if the library has none.
    ///
    /// Each pin becomes a net, a port of the same name on it and its shapes. Obstructions become shapes
    /// without a net. A cell that has an abstract view already is refused, because nothing is replaced.
    ///
    /// If the cell has a layout, the two have to share coordinates. So the abstract must name the cell as its
    /// `foreign` structure, or name none and have an outline that starts at (0, 0).
    ///
    /// Everything is checked first, so a refusal changes nothing. The whole view is one change: the revision
    /// moves by one.
    pub fn append_abstract(&mut self, library: LibraryId, definition: &AbstractDefinition) -> Result<ViewId> {
        const WHAT: &str = "database::Database::append_abstract";
        let name = definition.name.as_str();
        let refuse = |refusal| Err(about_cell(name, refusal));
        if let Err(refusal) = self.editable_library(WHAT, library).and_then(|()| check_definition(WHAT, definition)) {
            return refuse(refusal);
        }
        let existing = self.tables.find_cell(library, name);
        if let Some(cell) = existing {
            if self.find_view(cell, ViewKind::Abstract)?.is_some() {
                return refuse(Refusal::invalid(WHAT, "it already has an abstract view, which is not replaced"));
            }
            if self.find_view(cell, ViewKind::Layout)?.is_some()
                && let Err(refusal) = check_alignment(WHAT, definition)
            {
                return refuse(refusal);
            }
        }

        let shapes = definition.pins.iter().flat_map(|pin| &pin.ports).map(Vec::len).sum::<usize>() + definition.obstructions.len();
        let count = usize::from(existing.is_none()) + 1 + 2 * definition.pins.len() + shapes;
        let next_id = u64::try_from(count).ok().and_then(|count| self.next_id.checked_add(count)).ok_or(Refusal::overflow(WHAT))?;
        let revision = self.revision.next(WHAT)?;
        let mut ids = self.next_id..next_id;
        let mut id = || ids.next().ok_or(Refusal::overflow(WHAT));
        let cell = match existing {
            Some(cell) => cell,
            None => CellId(id()?),
        };
        let view = build(ViewId(id()?), cell, definition, id)?;
        let view_id = view.id;

        if existing.is_none() {
            self.tables.add_cell(cell, library, definition.name.clone());
        }
        self.tables.add_view(view);
        self.next_id = next_id;
        self.revision = revision;
        Ok(view_id)
    }

    /// Read an abstract view back, with its pins in the order of their ports and its shapes in the order of
    /// their ids. Appending the result gives the same abstract. Refuses a view of another kind, one without
    /// an [`AbstractInfo`], and content that a definition cannot hold: placed cells, labels, global nets, and
    /// a net without exactly one port of the same name.
    pub fn abstract_definition(&self, view: ViewId) -> Result<AbstractDefinition> {
        const WHAT: &str = "database::Database::abstract_definition";
        let view = self.view(view)?;
        let name = &self.cell(view.cell)?.name;
        read_back(WHAT, name, view).map_err(|refusal| about_cell(name, refusal))
    }
}

/// Refuse an abstract that is not known to share the coordinates of the layout of its cell.
fn check_alignment(what: &'static str, definition: &AbstractDefinition) -> Result<()> {
    let Point { x, y } = definition.outline.min;
    match &definition.foreign {
        Some(foreign) if *foreign == definition.name => Ok(()),
        Some(foreign) => Err(Refusal::unsupported(
            what,
            format!("the abstract is in the coordinates of structure {foreign:?} (FOREIGN), and not in those of this cell's layout"),
        )),
        None if (x, y) == (0, 0) => Ok(()),
        None => Err(Refusal::unsupported(
            what,
            format!(
                "the cell has a layout, and the abstract does not say how the two line up: its area starts at ({x}, {y}) nm. In LEF, a FOREIGN \
                 statement with the name of this cell and a point says it"
            ),
        )),
    }
}

/// The view of a checked definition, with identifiers from `id` in the order of the definition.
fn build(view: ViewId, cell: CellId, definition: &AbstractDefinition, mut id: impl FnMut() -> Result<u64>) -> Result<CellView> {
    let (mut shapes, mut nets, mut ports) = (Vec::new(), Vec::new(), Vec::new());
    let (mut unusual, mut later_ports) = (Vec::new(), Vec::new());
    for PinDefinition { name, attributes, ports: groups } in &definition.pins {
        let (net, port) = (NetId(id()?), PortId(id()?));
        let direction = attributes.port_direction();
        nets.push((net, Net { id: net, name: name.clone(), global: false }));
        ports.push((port, Port { id: port, name: name.clone(), net, direction }));
        if *attributes != PinAttributes::usual(direction) {
            unusual.push(AbstractPin { port, attributes: *attributes });
        }
        for (block, group) in (0u32..).zip(groups) {
            for (layer, geometry) in group {
                let shape = ShapeId(id()?);
                shapes.push((shape, Shape { id: shape, layer: *layer, geometry: geometry.clone(), net: Some(net) }));
                if block > 0 {
                    later_ports.push(LaterPort { shape, block });
                }
            }
        }
    }
    for (layer, geometry) in &definition.obstructions {
        let shape = ShapeId(id()?);
        shapes.push((shape, Shape { id: shape, layer: *layer, geometry: geometry.clone(), net: None }));
    }
    let info = AbstractInfo {
        outline: definition.outline,
        foreign: definition.foreign.clone(),
        class: definition.class,
        symmetry: definition.symmetry,
        sites: definition.sites.clone(),
        pins: unusual,
        later_ports,
    };
    Ok(CellView {
        shapes: shapes.into_iter().collect(),
        nets: nets.into_iter().collect(),
        ports: ports.into_iter().collect(),
        abstract_info: Some(info),
        ..CellView::empty(view, cell, ViewKind::Abstract)
    })
}

fn read_back(what: &'static str, name: &str, view: &CellView) -> Result<AbstractDefinition> {
    if view.kind != ViewKind::Abstract {
        return Err(Refusal::invalid(what, format!("view {:?} is a {:?} view and not an abstract", view.id, view.kind)));
    }
    let Some(info) = &view.abstract_info else {
        return Err(Refusal::unsupported(what, "its abstract view has no outline, because it was not made from an abstract"));
    };
    if !view.instances.is_empty() {
        return Err(Refusal::unsupported(what, "its abstract view places other cells"));
    }
    let mut pin_nets = BTreeSet::new();
    for port in view.ports.values() {
        let same_name = view.nets.get(&port.net).is_some_and(|net| net.name == port.name);
        if !same_name || !pin_nets.insert(port.net) {
            return Err(Refusal::unsupported(what, format!("port {:?} needs a net of its own with the same name", port.name)));
        }
    }
    for net in view.nets.values() {
        if net.global || !pin_nets.contains(&net.id) {
            return Err(Refusal::unsupported(what, format!("net {:?} is global or has no port of the same name", net.name)));
        }
    }

    let mut obstructions = Vec::new();
    let mut groups: BTreeMap<(NetId, u32), Vec<(LayerId, Geometry)>> = BTreeMap::new();
    let mut later = info.later_ports.iter().peekable();
    for shape in view.shapes.values() {
        if let Geometry::Label { text, .. } = &shape.geometry {
            return Err(Refusal::unsupported(what, format!("its abstract view has the label {text:?}")));
        }
        let block = later.next_if(|later| later.shape == shape.id).map_or(0, |later| later.block);
        let content = (shape.layer, shape.geometry.clone());
        match shape.net {
            Some(net) => groups.entry((net, block)).or_default().push(content),
            None => obstructions.push(content),
        }
    }
    let mut ports: BTreeMap<NetId, Vec<_>> = BTreeMap::new();
    for ((net, _), group) in groups {
        ports.entry(net).or_default().push(group);
    }
    let attributes = |port: &Port| {
        let unusual = info.pins.binary_search_by_key(&port.id, |pin| pin.port).ok().and_then(|index| info.pins.get(index));
        unusual.map_or_else(|| PinAttributes::usual(port.direction), |pin| pin.attributes)
    };
    let pins = view.ports.values().map(|port| PinDefinition {
        name: port.name.clone(),
        attributes: attributes(port),
        ports: ports.remove(&port.net).unwrap_or_default(),
    });
    Ok(AbstractDefinition {
        name: name.to_owned(),
        outline: info.outline,
        foreign: info.foreign.clone(),
        class: info.class,
        symmetry: info.symmetry,
        sites: info.sites.clone(),
        pins: pins.collect(),
        obstructions,
    })
}

#[cfg(test)]
mod tests;
