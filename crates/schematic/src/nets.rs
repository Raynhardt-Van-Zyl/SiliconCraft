//! Nets from wires, dots, pins, labels and ports.

use std::collections::{BTreeMap, BTreeSet};

use siliconcraft_database::{Database, PortId, Revision, ShapeId, ViewId};
use siliconcraft_geometry::Point;

use crate::read::{Label, Masters, Sheet};
use crate::wire::Runs;
use crate::{ErcObject, Loose, LooseReason, MAX_PINS_PER_VIEW, NetName, Nets, PlacedPin, Result, SchematicNet};

/// The nets of a schematic view. The crate documentation says what connects.
///
/// Every net that has a wire, a pin or a port is in the result. Each instance pin and each port is in
/// one net, and each wire, label and dot is in one net or in [`Nets::loose`]. A pin that touches nothing
/// is a net of its own. So is a port, until a label has its name.
///
/// Two names on one net give [`NetName::Conflict`] and are not a refusal, so that a drawing can be
/// examined while it is wrong. [`to_netlist`](crate::to_netlist) refuses it.
///
/// # Refusals
///
/// - A view that is not a schematic.
/// - A shape that is not a wire, dot, label or graphic as [`Item`](crate::Item) stores it.
/// - Instance arrays, and a placed cell without a symbol or with one that [`symbol`](crate::symbol)
///   refuses.
/// - Names outside the rule in the crate documentation, two ports with one name, and a port whose net
///   record has another name. Net records without a port are not looked at, unless they are global,
///   which is refused.
/// - More than [`MAX_PINS_PER_VIEW`] instance pins, or a pin outside the coordinate range.
pub fn nets(database: &Database, view: ViewId) -> Result<Nets> {
    let sheet = Sheet::read(database, view, &mut Masters::default(), MAX_PINS_PER_VIEW, "schematic::nets")?;
    Ok(trace(&sheet, database.revision()?))
}

/// The runs, then the pins, then the ports of a sheet, joined into sets.
struct Pieces(Vec<usize>);

impl Pieces {
    fn find(&mut self, mut piece: usize) -> usize {
        while self.0[piece] != piece {
            self.0[piece] = self.0[self.0[piece]];
            piece = self.0[piece];
        }
        piece
    }

    fn join(&mut self, a: usize, b: usize) {
        let (a, b) = (self.find(a), self.find(b));
        self.0[a.max(b)] = a.min(b);
    }
}

/// What ends up in one net.
#[derive(Default)]
struct Group<'a> {
    names: BTreeSet<&'a str>,
    pins: Vec<usize>,
    ports: Vec<PortId>,
    shapes: Vec<ShapeId>,
    lowest_wire: Option<ShapeId>,
}

pub(crate) fn trace(sheet: &Sheet<'_>, revision: Revision) -> Nets {
    let runs = Runs::new(sheet.wires.iter().map(|&(_, wire)| wire));
    let first_pin = runs.len();
    let first_port = first_pin + sheet.pins.len();
    let mut pieces = Pieces((0..first_port + sheet.view.ports.len()).collect());

    // The first pin at each point stands for all of them, with their number.
    let mut pins_at: BTreeMap<Point, (usize, usize)> = BTreeMap::new();
    for (piece, pin) in (first_pin..).zip(&sheet.pins) {
        let (first, count) = pins_at.entry(pin.at).or_insert((piece, 0));
        *count += 1;
        pieces.join(*first, piece);
    }
    let pieces_at = |at: Point| {
        let [horizontal, vertical] = runs.through(at);
        [horizontal, vertical, pins_at.get(&at).map(|&(first, _)| first)].into_iter().flatten()
    };
    let ends = sheet.wires.iter().flat_map(|(_, wire)| [wire.from, wire.to]);
    for node in ends.chain(sheet.dots.iter().map(|&(_, at)| at)).chain(pins_at.keys().copied()) {
        let mut here = pieces_at(node);
        if let Some(first) = here.next() {
            here.for_each(|other| pieces.join(first, other));
        }
    }

    // Labels are placed before any name joins pieces. Otherwise a label on a crossing of two pieces that
    // share another name would seem to have one piece under it.
    let mut loose = Vec::new();
    let mut shapes: Vec<(ShapeId, usize)> = Vec::new();
    let mut labels: Vec<(&Label, usize)> = Vec::new();
    for label in &sheet.labels {
        let mut here: Vec<usize> = pieces_at(label.at).map(|piece| pieces.find(piece)).collect();
        here.dedup();
        let reason = match here[..] {
            [piece] => {
                labels.push((label, piece));
                shapes.push((label.id, piece));
                continue;
            }
            [] => LooseReason::LabelOnNothing,
            _ => LooseReason::LabelOnCrossing,
        };
        loose.push(Loose { shape: label.id, at: label.at, reason });
    }
    for &(shape, at) in &sheet.dots {
        let on_lines = runs.through(at).into_iter().flatten().count();
        let pins = pins_at.get(&at).map_or(0, |&(_, count)| count);
        match pieces_at(at).next() {
            Some(piece) if on_lines + pins >= 2 => shapes.push((shape, piece)),
            _ => loose.push(Loose { shape, at, reason: LooseReason::DotJoinsNothing }),
        }
    }
    loose.sort_unstable_by_key(|loose| loose.shape);

    let mut named: BTreeMap<&str, usize> = BTreeMap::new();
    let ports = (first_port..).zip(sheet.view.ports.values());
    let given = labels.iter().map(|&(label, piece)| (label.name.as_str(), piece)).chain(ports.map(|(piece, port)| (port.name.as_str(), piece)));
    for (name, piece) in given {
        let first = *named.entry(name).or_insert(piece);
        pieces.join(first, piece);
    }

    let mut groups: BTreeMap<usize, Group<'_>> = BTreeMap::new();
    for (name, piece) in named {
        groups.entry(pieces.find(piece)).or_default().names.insert(name);
    }
    for (index, piece) in (first_pin..first_port).enumerate() {
        groups.entry(pieces.find(piece)).or_default().pins.push(index);
    }
    for (piece, port) in (first_port..).zip(sheet.view.ports.keys()) {
        groups.entry(pieces.find(piece)).or_default().ports.push(*port);
    }
    for &(id, wire) in &sheet.wires {
        // An end is a node, so whichever run is found first there is in the wire's net.
        if let Some(piece) = pieces_at(wire.from).next() {
            let group = groups.entry(pieces.find(piece)).or_default();
            group.lowest_wire.get_or_insert(id);
            group.shapes.push(id);
        }
    }
    for (id, piece) in shapes {
        groups.entry(pieces.find(piece)).or_default().shapes.push(id);
    }
    let mut nets: Vec<_> = groups.into_values().map(|group| finish(group, &sheet.pins)).collect();
    nets.sort_unstable_by_key(|&(key, _)| key);
    Nets { view: sheet.view.id, revision, nets: nets.into_iter().map(|(_, net)| net).collect(), loose }
}

/// The net, after what it is sorted by.
fn finish(mut group: Group<'_>, pins: &[PlacedPin]) -> ((u64, Option<usize>), SchematicNet) {
    group.shapes.sort_unstable();
    let lowest_pin = group.pins.first().copied();
    let pins: Vec<PlacedPin> = group.pins.iter().map(|&index| pins[index].clone()).collect();
    let ids = [group.shapes.first().map(|id| id.0), group.ports.first().map(|id| id.0), pins.first().map(|pin| pin.pin.instance.0)];
    let mut names = group.names.into_iter().map(str::to_owned);
    let name = match (names.next(), names.next()) {
        (Some(name), None) => NetName::Named(name),
        (Some(first), Some(second)) => NetName::Conflict([first, second].into_iter().chain(names).collect()),
        (None, _) => NetName::Generated(match pins.first() {
            Some(PlacedPin { pin, .. }) => format!("_n{}_{}", pin.instance.0, pin.pin),
            // A net without a port or a pin has a wire.
            None => format!("_w{}", group.lowest_wire.map_or(0, |id| id.0)),
        }),
    };
    let key = (ids.into_iter().flatten().min().unwrap_or(0), lowest_pin);
    (key, SchematicNet { name, pins, ports: group.ports, shapes: group.shapes })
}

/// A name of a net and where it comes from.
#[derive(Debug)]
pub(crate) struct Source<'a> {
    pub(crate) name: &'a str,
    pub(crate) object: Option<ErcObject>,
    /// The place of the object. Ports have none.
    pub(crate) at: Option<Point>,
}

/// Which object gives a net each of its names: the lowest label that has it, or else the port.
pub(crate) struct Sources<'a> {
    labels: BTreeMap<&'a str, &'a Label>,
    ports: BTreeMap<&'a str, PortId>,
}

impl<'a> Sources<'a> {
    pub(crate) fn new(sheet: &'a Sheet<'_>, nets: &Nets) -> Self {
        let loose: BTreeSet<ShapeId> = nets.loose.iter().map(|loose| loose.shape).collect();
        let labels = sheet.labels.iter().rev().filter(|label| !loose.contains(&label.id)).map(|label| (label.name.as_str(), label)).collect();
        Self { labels, ports: sheet.view.ports.values().map(|port| (port.name.as_str(), port.id)).collect() }
    }

    /// The lowest label with a name.
    pub(crate) fn label(&self, name: &str) -> Option<&'a Label> {
        self.labels.get(name).copied()
    }

    /// Each name of a net.
    pub(crate) fn names<'n>(&self, net: &'n SchematicNet) -> Vec<Source<'n>> {
        let given = |name: &'n str| match self.labels.get(name) {
            Some(label) => Source { name, object: Some(ErcObject::Shape(label.id)), at: Some(label.at) },
            None => Source { name, object: self.ports.get(name).map(|&port| ErcObject::Port(port)), at: None },
        };
        match &net.name {
            NetName::Named(name) => vec![given(name)],
            NetName::Conflict(names) => names.iter().map(|name| given(name)).collect(),
            NetName::Generated(name) => vec![match net.pins.first() {
                Some(pin) => Source { name, object: Some(ErcObject::Pin(pin.pin.clone())), at: Some(pin.at) },
                None => Source { name, object: net.shapes.first().map(|&id| ErcObject::Shape(id)), at: None },
            }],
        }
    }
}

#[cfg(test)]
pub(crate) mod tests;
