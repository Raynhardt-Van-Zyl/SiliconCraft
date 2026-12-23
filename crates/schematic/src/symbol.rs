//! Symbols: reading the stored view, and proposing one from the ports of a schematic.

use std::collections::BTreeMap;

use siliconcraft_database::{CellId, CellView, Database, Geometry, PortDirection, PortId, ViewKind};
use siliconcraft_geometry::{Coord, Point, Rect};
use siliconcraft_pdk::LayerId;

use crate::item::{self, Item};
use crate::read::check_ports;
use crate::{PIN_PITCH, Refusal, Result, Symbol, SymbolPin, Wire, locate};

impl Symbol {
    /// The shapes to store the symbol with: a label for each pin, then the graphics. The view also needs a
    /// port and a net record for each pin.
    pub fn shapes(&self) -> Result<Vec<(LayerId, Geometry)>> {
        let pins = self.pins.iter().map(|pin| Item::Pin { at: pin.at, name: pin.name.clone() }.to_shape());
        pins.chain(self.graphics.iter().map(|geometry| Item::Graphic(geometry.clone()).to_shape())).collect()
    }
}

/// The stored symbol of a cell, with its pins in the order of the ports.
///
/// Each port of the symbol view has one pin label with its name, each pin label has a port, no two pins
/// are at one point and the view places no instances. Any other symbol is refused.
pub fn symbol(database: &Database, cell: CellId) -> Result<Symbol> {
    read_symbol(database, cell, "schematic::symbol")
}

/// [`symbol`] for a caller that refuses under its own name.
pub(crate) fn read_symbol(database: &Database, cell: CellId, what: &'static str) -> Result<Symbol> {
    let name = &database.cell(cell)?.name;
    let Some(view) = database.find_view(cell, ViewKind::Symbol)? else {
        return Err(Refusal::invalid(what, format!("cell {name:?} has no symbol")));
    };
    read_view(database.view(view)?, what).map_err(|refusal| locate(refusal, format_args!("the symbol of cell {name:?}")))
}

fn read_view(view: &CellView, what: &'static str) -> Result<Symbol> {
    check_ports(view, what)?;
    if let Some(instance) = view.instances.values().next() {
        return Err(Refusal::unsupported(what, format!("it places instance {:?}, and a symbol is drawn in one view", instance.name)));
    }
    let mut places = BTreeMap::new();
    let mut names = BTreeMap::new();
    let mut graphics = Vec::new();
    for shape in view.shapes.values() {
        match item::read(view.kind, shape, what)? {
            Item::Pin { at, name } => {
                if let Some(first) = names.insert(at, name.clone()) {
                    return Err(Refusal::invalid(what, format!("pins {first:?} and {name:?} are both at {at:?}")));
                }
                if places.insert(name.clone(), at).is_some() {
                    return Err(Refusal::invalid(what, format!("there are two pins {name:?}")));
                }
            }
            Item::Graphic(geometry) => graphics.push(geometry),
            Item::Wire(_) | Item::Junction(_) | Item::Label { .. } => {}
        }
    }
    let mut pins = Vec::with_capacity(places.len());
    for port in view.ports.values() {
        let Some(at) = places.remove(&port.name) else {
            return Err(Refusal::invalid(what, format!("port {:?} has no pin", port.name)));
        };
        pins.push(SymbolPin { name: port.name.clone(), at, direction: port.direction });
    }
    if let Some(name) = places.keys().next() {
        return Err(Refusal::invalid(what, format!("pin {name:?} has no port")));
    }
    Ok(Symbol { cell: view.cell, pins, graphics })
}

/// A symbol made from the ports of a cell's schematic. It is a proposal: nothing is stored, and shapes in
/// the schematic are not looked at.
///
/// Inputs are on the left, outputs and then bidirectional ports on the right, supplies on top and
/// grounds at the bottom, each in port order from the top or the left. Pins are [`PIN_PITCH`] apart
/// and one pitch outside the body, which has its lower left corner at the origin. The graphics are the
/// body and a line to each pin. The cell name is not drawn, because it could become out of date.
///
/// A cell with no schematic, or whose schematic has no ports, is refused.
pub fn generate_symbol(database: &Database, cell: CellId) -> Result<Symbol> {
    const WHAT: &str = "schematic::generate_symbol";
    let name = &database.cell(cell)?.name;
    let Some(view) = database.find_view(cell, ViewKind::Schematic)? else {
        return Err(Refusal::invalid(WHAT, format!("cell {name:?} has no schematic to take ports from")));
    };
    let view = database.view(view)?;
    check_ports(view, WHAT).map_err(|refusal| locate(refusal, format_args!("the schematic of cell {name:?}")))?;
    if view.ports.is_empty() {
        return Err(Refusal::invalid(WHAT, format!("the schematic of cell {name:?} has no ports")));
    }

    let on_side = |directions: &[PortDirection]| -> Vec<PortId> {
        directions.iter().flat_map(|direction| view.ports.values().filter(move |port| port.direction == *direction)).map(|port| port.id).collect()
    };
    let left = on_side(&[PortDirection::Input]);
    let right = on_side(&[PortDirection::Output, PortDirection::InOut]);
    let (top, bottom) = (on_side(&[PortDirection::Supply]), on_side(&[PortDirection::Ground]));
    let columns = top.len().max(bottom.len()).max(1) + 1;
    let rows = left.len().max(right.len()).max(1) + 1;

    let at = |column: usize, row: usize| Ok(Point { x: pitches(column, WHAT)?, y: pitches(row, WHAT)? });
    let corner = at(columns, rows)?;
    let mut leads = BTreeMap::new();
    for (index, port) in left.into_iter().enumerate() {
        let from = at(0, rows - 1 - index)?;
        leads.insert(port, Wire { from, to: Point { x: -PIN_PITCH, ..from } });
    }
    for (index, port) in right.into_iter().enumerate() {
        leads.insert(port, Wire { from: at(columns, rows - 1 - index)?, to: at(columns + 1, rows - 1 - index)? });
    }
    for (index, port) in top.into_iter().enumerate() {
        leads.insert(port, Wire { from: at(index + 1, rows)?, to: at(index + 1, rows + 1)? });
    }
    for (index, port) in bottom.into_iter().enumerate() {
        let from = at(index + 1, 0)?;
        leads.insert(port, Wire { from, to: Point { y: -PIN_PITCH, ..from } });
    }

    let mut graphics = vec![Geometry::Rect(Rect { min: Point::default(), max: corner })];
    graphics.extend(leads.values().map(|lead| Geometry::Path(lead.path())));
    // Every port is on one side, so ports and leads run in step.
    let pins = view.ports.values().zip(leads.values());
    let pins = pins.map(|(port, lead)| SymbolPin { name: port.name.clone(), at: lead.to, direction: port.direction }).collect();
    Ok(Symbol { cell, pins, graphics })
}

fn pitches(count: usize, what: &'static str) -> Result<Coord> {
    Coord::try_from(count).ok().and_then(|count| count.checked_mul(PIN_PITCH)).ok_or(Refusal::overflow(what))
}

#[cfg(test)]
mod tests;
