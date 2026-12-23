//! Schematic views, checked as a whole before anything is worked out from them.

use std::collections::BTreeMap;
use std::collections::btree_map::Entry;

use siliconcraft_database::{CellId, CellView, Database, ShapeId, ViewId, ViewKind};
use siliconcraft_geometry::Point;

use crate::item::{self, Item, check_name, check_net_name};
use crate::symbol::read_symbol;
use crate::{PinRef, PlacedPin, Refusal, Result, Symbol, Wire, locate};

/// A net label.
#[derive(Debug)]
pub(crate) struct Label {
    pub(crate) id: ShapeId,
    pub(crate) at: Point,
    pub(crate) name: String,
}

/// The contents of a schematic view, each list in id order.
#[derive(Debug)]
pub(crate) struct Sheet<'a> {
    pub(crate) view: &'a CellView,
    pub(crate) wires: Vec<(ShapeId, Wire)>,
    pub(crate) dots: Vec<(ShapeId, Point)>,
    pub(crate) labels: Vec<Label>,
    /// By instance, then by port of the symbol.
    pub(crate) pins: Vec<PlacedPin>,
}

impl<'a> Sheet<'a> {
    /// Read a view, or refuse all of it. Symbols are added to `masters` unless they are there already, and
    /// a view with more than `limit` pins is refused before any pin is placed.
    pub(crate) fn read(database: &'a Database, view: ViewId, masters: &mut Masters, limit: usize, what: &'static str) -> Result<Self> {
        let view = database.view(view)?;
        if view.kind != ViewKind::Schematic {
            return Err(Refusal::invalid(what, format!("{:?} is a {:?} view, expected a schematic", view.id, view.kind)));
        }
        check_ports(view, what)?;
        let mut sheet = Self { view, wires: Vec::new(), dots: Vec::new(), labels: Vec::new(), pins: Vec::new() };
        for shape in view.shapes.values() {
            match item::read(view.kind, shape, what)? {
                Item::Wire(wire) => sheet.wires.push((shape.id, wire)),
                Item::Junction(at) => sheet.dots.push((shape.id, at)),
                Item::Label { at, name } => sheet.labels.push(Label { id: shape.id, at, name }),
                Item::Pin { .. } | Item::Graphic(_) => {}
            }
        }
        let count = masters.read(database, view, what)?;
        if count > limit {
            return Err(Refusal::unsupported(what, format!("{:?} has {count} instance pins, more than the limit of {limit}", view.id)));
        }
        sheet.pins.reserve_exact(count);
        for instance in view.instances.values() {
            for pin in masters.0.get(&instance.master).map(|symbol| symbol.pins.as_slice()).unwrap_or_default() {
                // The transform refuses nothing but overflow, which has no room for the name.
                let at = instance.transform.apply(pin.at).map_err(|_| {
                    let reason = format!("pin {:?} of instance {:?} would be outside the coordinate range", pin.name, instance.name);
                    Refusal::unsupported(what, reason)
                })?;
                sheet.pins.push(PlacedPin { pin: PinRef { instance: instance.id, pin: pin.name.clone() }, at, direction: pin.direction });
            }
        }
        Ok(sheet)
    }

    /// The wire with this id, if the shape is one.
    pub(crate) fn wire(&self, id: ShapeId) -> Option<Wire> {
        self.wires.binary_search_by_key(&id, |&(id, _)| id).ok().map(|index| self.wires[index].1)
    }

    /// The label with this id, if the shape is one.
    pub(crate) fn label(&self, id: ShapeId) -> Option<&Label> {
        self.labels.binary_search_by_key(&id, |label| label.id).ok().map(|index| &self.labels[index])
    }
}

/// The symbols of placed cells, each read once.
#[derive(Debug, Default)]
pub(crate) struct Masters(BTreeMap<CellId, Symbol>);

impl Masters {
    /// Check the instances of a schematic view, read the symbols they show and count their pins.
    pub(crate) fn read(&mut self, database: &Database, view: &CellView, what: &'static str) -> Result<usize> {
        let mut count = 0_usize;
        for instance in view.instances.values() {
            check_name(&instance.name, what).map_err(|refusal| locate(refusal, format_args!("{:?}", instance.id)))?;
            if instance.array.is_some() {
                let reason =
                    format!("instance {:?} is an array, and which element connects to what is not defined; place single instances", instance.name);
                return Err(Refusal::unsupported(what, reason));
            }
            let symbol = match self.0.entry(instance.master) {
                Entry::Occupied(entry) => entry.into_mut(),
                Entry::Vacant(entry) => {
                    let symbol = read_symbol(database, instance.master, what);
                    entry.insert(symbol.map_err(|refusal| locate(refusal, format_args!("instance {:?}", instance.name)))?)
                }
            };
            count = count.saturating_add(symbol.pins.len());
        }
        Ok(count)
    }

    /// The symbol of a cell that a view read so far places.
    pub(crate) fn symbol(&self, cell: CellId) -> Option<&Symbol> {
        self.0.get(&cell)
    }
}

/// Check the port and net records of a schematic or symbol view. The direction, the order and the name
/// of a port come from its record, and the name is also that of its net.
pub(crate) fn check_ports(view: &CellView, what: &'static str) -> Result<()> {
    if let Some(net) = view.nets.values().find(|net| net.global) {
        let reason = format!("net {:?} is global, which nets of one schematic cannot be; use a port", net.name);
        return Err(Refusal::unsupported(what, reason));
    }
    let mut names = BTreeMap::new();
    for port in view.ports.values() {
        let check = if view.kind == ViewKind::Schematic { check_net_name } else { check_name };
        check(&port.name, what).map_err(|refusal| locate(refusal, format_args!("{:?}", port.id)))?;
        if let Some(first) = names.insert(&port.name, port.id) {
            return Err(Refusal::invalid(what, format!("{first:?} and {:?} are both named {:?}", port.id, port.name)));
        }
        match view.nets.get(&port.net) {
            Some(net) if net.name == port.name => {}
            net => {
                let net = net.map(|net| net.name.as_str());
                return Err(Refusal::invalid(what, format!("port {:?} is on the net record {net:?}, which must have the same name", port.name)));
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests;
