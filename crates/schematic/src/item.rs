//! The stored form of what schematic and symbol views hold (ADR 0003). Nothing else encodes or decodes
//! it.

use siliconcraft_database::{Geometry, Shape, ViewKind};
use siliconcraft_geometry::{Path, PathEnd, Point, Rect};
use siliconcraft_pdk::LayerId;

use crate::{MAX_NAME, Refusal, Result, WIRE_WIDTH, Wire, locate};

/// What `Shape::layer` means in schematic and symbol views. The view kind gives the number its meaning,
/// so these are not layers of a PDK, even if a PDK declares the same number.
pub mod layers {
    use siliconcraft_pdk::LayerId;

    /// A wire. Schematic views only.
    pub const WIRE: LayerId = LayerId(4_000_000_001);
    /// A junction dot. Schematic views only.
    pub const JUNCTION: LayerId = LayerId(4_000_000_002);
    /// A net label. Schematic views only.
    pub const LABEL: LayerId = LayerId(4_000_000_003);
    /// The place of the port with the same name. Symbol views only.
    pub const PIN: LayerId = LayerId(4_000_000_004);
    /// Any geometry that is only drawn, text included. Both kinds of view.
    pub const GRAPHIC: LayerId = LayerId(4_000_000_005);
}

/// One shape of a schematic or symbol view.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Item {
    /// Stored as a path of two points, [`WIRE_WIDTH`] wide with half-width ends.
    Wire(Wire),
    /// Connects whatever wires and pins are at the point. Stored as a rectangle of no size.
    Junction(Point),
    /// Names the net at its anchor.
    Label { at: Point, name: String },
    /// Places the port of the same name on a symbol.
    Pin { at: Point, name: String },
    /// Is drawn, and never connects or names anything.
    Graphic(Geometry),
}

impl Item {
    /// The layer and geometry to store the item with. Wires that are not straight and names the crate
    /// documentation does not allow are refused. The geometry of a graphic is left to the database.
    pub fn to_shape(&self) -> Result<(LayerId, Geometry)> {
        self.check("schematic::Item::to_shape")?;
        Ok(match self {
            Self::Wire(wire) => (layers::WIRE, Geometry::Path(wire.path())),
            Self::Junction(at) => (layers::JUNCTION, Geometry::Rect(Rect { min: *at, max: *at })),
            Self::Label { at, name } => (layers::LABEL, Geometry::Label { at: *at, text: name.clone() }),
            Self::Pin { at, name } => (layers::PIN, Geometry::Label { at: *at, text: name.clone() }),
            Self::Graphic(geometry) => (layers::GRAPHIC, geometry.clone()),
        })
    }

    /// The item a shape stands for in a view of this kind. Refused, with the shape's id: a layer that has
    /// no meaning in that kind of view, geometry that [`to_shape`](Self::to_shape) would not have made,
    /// and a shape tied to a net record, which would connect without showing it.
    pub fn from_shape(kind: ViewKind, shape: &Shape) -> Result<Item> {
        read(kind, shape, "schematic::Item::from_shape")
    }

    fn check(&self, what: &'static str) -> Result<()> {
        match self {
            Self::Wire(wire) => wire.check(what),
            Self::Label { name, .. } => check_net_name(name, what),
            Self::Pin { name, .. } => check_name(name, what),
            Self::Junction(_) | Self::Graphic(_) => Ok(()),
        }
    }
}

/// [`Item::from_shape`] for a caller that refuses under its own name.
pub(crate) fn read(kind: ViewKind, shape: &Shape, what: &'static str) -> Result<Item> {
    let refuse = |reason: String| Refusal::invalid(what, format!("{:?} in a {kind:?} view: {reason}", shape.id));
    let allowed: &[LayerId] = match kind {
        ViewKind::Schematic => &[layers::WIRE, layers::JUNCTION, layers::LABEL, layers::GRAPHIC],
        ViewKind::Symbol => &[layers::PIN, layers::GRAPHIC],
        _ => &[],
    };
    if !allowed.contains(&shape.layer) {
        return Err(refuse(format!("layer {} has no meaning there", shape.layer.0)));
    }
    if shape.net.is_some() {
        return Err(refuse("it is tied to a net record, which the drawing does not show; use a label".into()));
    }
    let item = match (shape.layer, &shape.geometry) {
        (layers::WIRE, Geometry::Path(Path { points, width: WIRE_WIDTH, end: PathEnd::HalfWidth })) => match points[..] {
            [from, to] => Item::Wire(Wire { from, to }),
            _ => return Err(refuse(format!("a wire has two points, not {}", points.len()))),
        },
        (layers::WIRE, _) => return Err(refuse(format!("a wire is a path {WIRE_WIDTH} wide with half-width ends"))),
        (layers::JUNCTION, Geometry::Rect(Rect { min, max })) if min == max => Item::Junction(*min),
        (layers::JUNCTION, _) => return Err(refuse("a junction dot is a rectangle of no size".into())),
        (layers::LABEL, Geometry::Label { at, text }) => Item::Label { at: *at, name: text.clone() },
        (layers::PIN, Geometry::Label { at, text }) => Item::Pin { at: *at, name: text.clone() },
        (layers::LABEL | layers::PIN, _) => return Err(refuse("a net label or a pin is a text label".into())),
        (_, geometry) => Item::Graphic(geometry.clone()),
    };
    item.check(what).map_err(|refusal| locate(refusal, format_args!("{:?} in a {kind:?} view", shape.id)))?;
    Ok(item)
}

impl Wire {
    pub(crate) fn check(&self, what: &'static str) -> Result<()> {
        let Wire { from, to } = self;
        match (from.x == to.x, from.y == to.y) {
            (true, true) => Err(Refusal::invalid(what, format!("a wire from {from:?} to itself has no length"))),
            (false, false) => Err(Refusal::invalid(what, format!("a wire from {from:?} to {to:?} is neither horizontal nor vertical"))),
            _ => Ok(()),
        }
    }

    /// The path a wire or a symbol's lead is drawn with.
    pub(crate) fn path(&self) -> Path {
        Path { points: vec![self.from, self.to], width: WIRE_WIDTH, end: PathEnd::HalfWidth }
    }
}

/// Whether a name can be that of a cell, an instance or a symbol pin: 1 to [`MAX_NAME`] ASCII letters, digits
/// and underscores. The names of nets, labels and ports have one more rule, which [`Item::to_shape`] checks.
pub fn check_instance_name(name: &str) -> Result<()> {
    check_name(name, "schematic::check_instance_name")
}

/// The rule for every name this crate reads. Allowing more later breaks no project, and allowing less
/// would.
pub(crate) fn check_name(name: &str, what: &'static str) -> Result<()> {
    if (1..=MAX_NAME).contains(&name.len()) && name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_') {
        return Ok(());
    }
    let reason =
        format!("{name:?} is not a name of 1 to {MAX_NAME} ASCII letters, digits and underscores; buses are not supported, so write d3 for d[3]");
    Err(Refusal::unsupported(what, reason))
}

/// The rule for labels and schematic ports, which name nets.
pub(crate) fn check_net_name(name: &str, what: &'static str) -> Result<()> {
    check_name(name, what)?;
    if name.starts_with('_') {
        return Err(Refusal::invalid(what, format!("{name:?} starts with _, as the names of nets without a label do")));
    }
    Ok(())
}

#[cfg(test)]
mod tests;
