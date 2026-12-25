//! The capacitance of the wires of a layout to the substrate.

use std::collections::{BTreeMap, BTreeSet, HashMap};

use siliconcraft_connectivity::{Connectivity, Separation};
use siliconcraft_database::{Database, Provenance};
use siliconcraft_geometry::{Point, Region, difference, intersection, union};
use siliconcraft_layout::merged_layer;
use siliconcraft_pdk::{LayerDef, LayerId, Technology, WireParasitics};

use crate::decimal::Decimal;
use crate::{Mode, Refusal, Result};

const WHAT: &str = "pex::extract";

/// The most rectangles that the search for wires over each other holds: in all wires together, in the area under one layer
/// and in the area under two. It is twice what a layout can place. A few thousand wires that cross on two layers can ask for
/// more, and then that part of the result is left out.
const MAX_STACKED: usize = 1 << 22;

/// The capacitance that the wires of a layout have to the substrate, by net.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Wires {
    /// One entry for each net of the connectivity, by its number. The number depends on the order in which the shapes were
    /// drawn, so it is no name for a net in a report: use [`NetWires::place`].
    pub nets: Vec<NetWires>,
    /// What the package declares, from which the values were made.
    pub declared: WireParasitics,
    pub provenance: Provenance,
}

/// The wires of one net.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct NetWires {
    /// The lowest layer ID on which the net has wire or gate, with the lower left corner of its lowest, then leftmost
    /// rectangle there. No other net has a conductor on the unit square above and to the right of it. `None` for a net
    /// without wire, which is only diffusion or contacts.
    pub place: Option<(LayerId, Point)>,
    /// In layer ID order.
    pub layers: Vec<LayerWire>,
    /// The exact sum over `layers`, as a canonical decimal in femtofarads. It is `0` for a net without wire, and `None`
    /// if a layer has no declared value.
    pub femtofarads: Option<String>,
}

/// The wire of one net on one layer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LayerWire {
    pub layer: LayerId,
    /// Without the part of a gate that is over active, which belongs to the transistor.
    pub area_nm2: i128,
    /// The outline of the wire, holes included. The line where a gate enters active is none.
    pub edge_nm: i128,
    /// The part of `area_nm2` with another conducting layer over or under it, on any net. It plays no part in the value,
    /// which takes the wire as if it were alone. `None` if it was too much to measure.
    pub overlapped_nm2: Option<i128>,
    /// `None` if the package declares no value for the layer. That is not 0.
    pub femtofarads: Option<String>,
}

/// Calculate the capacitance of every wire of a layout to the substrate, exactly as the crate documentation defines it.
///
/// `connectivity` says which net each wire is on. It must have been made from this design, as it is now, with the active of
/// every device cut under its gates, as the `Extraction::connectivity` of `siliconcraft-lvs` is. The wires are read from the
/// merged layers of its view, so it makes no difference how they are divided into shapes and cells.
///
/// [`Mode::ResistanceCapacitance`] is refused.
///
/// # Size
///
/// Each layer is merged once and each rectangle of it is looked up once, so the time grows as n log n with the number of
/// rectangles, whatever the number of nets. [`LayerWire::overlapped_nm2`] needs the layers on top of each other, which can
/// have far more rectangles. If that is more than 2^22, it is `None` everywhere and all else is as usual.
///
/// # Refusals
///
/// - A package that declares no capacitances. A layer without a value is no refusal, because a layout may have no wire on it.
/// - A connectivity of another revision or package, or one in which a declared gate does not cut its active.
/// - What [`merged_layer`] refuses, with the layer: more than 2^23 rectangles on one layer, for example.
/// - An area, outline or value that does not fit. Nothing is rounded.
pub fn extract(database: &Database, connectivity: &Connectivity, technology: &Technology, mode: Mode) -> Result<Wires> {
    extract_within(database, connectivity, technology, mode, MAX_STACKED)
}

fn extract_within(database: &Database, connectivity: &Connectivity, technology: &Technology, mode: Mode, stacked: usize) -> Result<Wires> {
    if mode == Mode::ResistanceCapacitance {
        let missing = "packages declare no sheet and cut resistances with their width correction and temperature, there is no rule yet that divides \
                       a wire into resistors, and a layout does not say where on its wire each pin is";
        return Err(Refusal::unsupported(WHAT, format!("the resistance of wires cannot be extracted: {missing}")));
    }
    let declared = declared_capacitances(technology)?;
    check_current(database, connectivity, technology)?;
    let actives = actives(connectivity, technology)?;
    let cuts: BTreeSet<LayerId> = technology.vias.iter().map(|via| via.cut).collect();
    let conductors: BTreeMap<LayerId, &LayerDef> =
        technology.layers.iter().filter(|layer| layer.conducting && !cuts.contains(&layer.id)).map(|layer| (layer.id, layer)).collect();

    let view = connectivity.view();
    let mut nets = vec![NetWires::default(); connectivity.nets().len()];
    // In units of 10^-15 fF.
    let mut totals = vec![Some(0_i128); nets.len()];
    let mut stack = Some(Stack { limit: stacked, held: 0, wires: Vec::new(), once: Region::default(), twice: Region::default() });
    for (&id, &layer) in &conductors {
        let merged = merged_layer(database, view, id).map_err(|refusal| on_layer(layer, refusal))?;
        stack = stack.map(|stack| stack.lay(&merged)).transpose()?.flatten();
        if actives.contains(&id) {
            continue;
        }
        let whole = tally(connectivity, layer, &merged)?;
        let mut over_active = Region::default();
        for separation in connectivity.separations().iter().filter(|separation| separation.by == id) {
            let active = conductors.get(&separation.conductor).copied().unwrap_or(layer);
            let active = merged_layer(database, view, separation.conductor).map_err(|refusal| on_layer(active, refusal))?;
            over_active = union(&over_active, &intersection(&merged, &active)?)?;
        }
        let hidden = tally(connectivity, layer, &over_active)?;
        let wire = if over_active.is_empty() { merged } else { difference(&merged, &over_active)? };
        let outside = tally(connectivity, layer, &wire)?;

        let value = declared.capacitance(id);
        for (&net, whole) in &whole {
            let on = |tallies: &HashMap<usize, Tally>| tallies.get(&net).map_or((0, 0), |tally| (tally.area, tally.outline));
            let ((area_nm2, outside), (_, hidden)) = (on(&outside), on(&hidden));
            // With A for the outline of the net beside its wire, B for the one beside the part over active, and I for the line
            // between the two parts, these are A + I, A + B and B + I. What is left is 2 A.
            let edge_nm = (outside + whole.outline - hidden) / 2;
            let units = value.map(|value| {
                let area = area_nm2.checked_mul(value.area.get().into());
                let edge = edge_nm.checked_mul(1000).and_then(|edge| edge.checked_mul(value.edge.get().into()));
                area.zip(edge).and_then(|(area, edge)| area.checked_add(edge)).ok_or(Refusal::overflow(WHAT))
            });
            let units = units.transpose()?;
            totals[net] = match totals[net].zip(units) {
                Some((total, units)) => Some(total.checked_add(units).ok_or(Refusal::overflow(WHAT))?),
                None => None,
            };
            nets[net].place.get_or_insert((id, whole.first));
            let femtofarads = units.map(femtofarads).transpose()?;
            nets[net].layers.push(LayerWire { layer: id, area_nm2, edge_nm, overlapped_nm2: None, femtofarads });
        }
        stack = stack.and_then(|stack| stack.keep(layer, wire));
    }
    for (net, total) in nets.iter_mut().zip(totals) {
        net.femtofarads = total.map(femtofarads).transpose()?;
    }
    if let Some(stack) = stack {
        stack.measure(connectivity, &mut nets)?;
    }
    let provenance = Provenance {
        revision: database.revision()?,
        pdk: technology.lock.clone(),
        tool: "SiliconCraft wire capacitance".to_owned(),
        tool_version: env!("CARGO_PKG_VERSION").to_owned(),
    };
    Ok(Wires { nets, declared: declared.clone(), provenance })
}

/// The capacitances that a package declares, or the refusal of one that declares none. [`extract`] starts with this. A caller
/// that has to find the nets first can ask before it does so.
pub fn declared_capacitances(technology: &Technology) -> Result<&WireParasitics> {
    technology.parasitics.as_ref().ok_or_else(|| {
        let lock = &technology.lock;
        let reason = "declares no capacitance of wires: its pdk.toml has no parasitics_file, which docs/pdk-package-format.md describes";
        Refusal::unsupported(WHAT, format!("the package {} {} {reason}", lock.name, lock.version))
    })
}

fn check_current(database: &Database, connectivity: &Connectivity, technology: &Technology) -> Result<()> {
    let Provenance { revision, pdk, .. } = connectivity.provenance();
    let now = database.revision()?;
    if *revision != now {
        let reason = format!("the nets are those of revision {}, and the design is at revision {}: extract them again", revision.0, now.0);
        return Err(Refusal::conflict(WHAT, reason));
    }
    if !pdk.is_same_package(&technology.lock) {
        let (theirs, ours) = (pdk, &technology.lock);
        let reason = format!("the nets were made with the package {} {}, and this is {} {}", theirs.name, theirs.version, ours.name, ours.version);
        return Err(Refusal::conflict(WHAT, format!("{reason}, or its files have changed")));
    }
    Ok(())
}

/// The active layers of all devices and taps. Refuses nets on which the source and drain of a transistor are still one.
fn actives(connectivity: &Connectivity, technology: &Technology) -> Result<BTreeSet<LayerId>> {
    let layouts = || technology.devices.iter().filter_map(|device| Some((device, device.layout.as_ref()?)));
    let taps = layouts().filter_map(|(_, layout)| layout.bulk_tap.as_ref()).map(|tap| tap.active);
    let actives: BTreeSet<LayerId> = layouts().map(|(_, layout)| layout.active).chain(taps).collect();
    for (device, layout) in layouts() {
        if actives.contains(&layout.gate) {
            return Err(Refusal::invalid(WHAT, format!("layer {} is the gate of device {:?} and the active of another", layout.gate.0, device.name)));
        }
        if !connectivity.separations().contains(&Separation { conductor: layout.active, by: layout.gate }) {
            let reason = "is not cut under its gate in these nets, so its source and drain would be one: use the nets of an LVS extraction";
            return Err(Refusal::invalid(WHAT, format!("the active of device {:?} {reason}", device.name)));
        }
    }
    Ok(actives)
}

/// Say which layer an operation on its geometry refused.
fn on_layer(layer: &LayerDef, refusal: Refusal) -> Refusal {
    let place = format!("layer {:?}", layer.name);
    match refusal {
        Refusal::Unsupported { reason, .. } => Refusal::unsupported(WHAT, format!("{place}: {reason}")),
        Refusal::Invalid { reason, .. } => Refusal::invalid(WHAT, format!("{place}: {reason}")),
        other => other,
    }
}

/// The canonical decimal for a number of 10^-15 fF.
fn femtofarads(units: i128) -> Result<String> {
    Decimal::new(units < 0, units.unsigned_abs(), -15).stored().ok_or(Refusal::overflow(WHAT))
}

/// What one net has of a region.
struct Tally {
    area: i128,
    outline: i128,
    /// The lower left corner of the lowest, then leftmost rectangle.
    first: Point,
}

/// Divide a region that lies on a layer among the nets, in one pass over its rectangles.
fn tally(connectivity: &Connectivity, layer: &LayerDef, region: &Region) -> Result<HashMap<usize, Tally>> {
    let mut found: HashMap<usize, Tally> = HashMap::new();
    let mut nets = Vec::with_capacity(region.rectangles().len());
    for rect in region.rectangles() {
        let Some(net) = connectivity.net_on_square(layer.id, rect.min)? else {
            let reason = format!("the wire at ({}, {}) on layer {:?} is on no net of the connectivity", rect.min.x, rect.min.y, layer.name);
            return Err(Refusal::invalid(WHAT, reason));
        };
        nets.push(net);
        let tally = found.entry(net).or_insert(Tally { area: 0, outline: 0, first: rect.min });
        tally.area = tally.area.checked_add(rect.area()?).ok_or(Refusal::overflow(WHAT))?;
        // A region has at most 2^23 rectangles, so this fits.
        tally.outline += 2 * (i128::from(rect.min.x.abs_diff(rect.max.x)) + i128::from(rect.min.y.abs_diff(rect.max.y)));
    }
    let mut is_torn = false;
    region.contacts(|lower, upper, length| {
        is_torn |= nets[lower] != nets[upper];
        if let Some(tally) = found.get_mut(&nets[lower]) {
            tally.outline -= 2 * i128::from(length);
        }
    });
    if is_torn {
        return Err(Refusal::invalid(
            WHAT,
            format!("wires on layer {:?} touch and are on two nets, so the nets are not those of this layout", layer.name),
        ));
    }
    Ok(found)
}

/// The search for the parts of wires that have another conducting layer over or under them.
struct Stack {
    limit: usize,
    /// The rectangles in `wires`.
    held: usize,
    wires: Vec<(LayerId, Region)>,
    /// The area under at least one of the layers so far, and under at least two.
    once: Region,
    twice: Region,
}

impl Stack {
    /// Put a layer on top. Nothing is left of a stack that becomes too large.
    fn lay(self, layer: &Region) -> Result<Option<Self>> {
        let Some(both) = within(self.limit, intersection(&self.once, layer))? else { return Ok(None) };
        let Some(twice) = within(self.limit, union(&self.twice, &both))? else { return Ok(None) };
        let once = within(self.limit, union(&self.once, layer))?;
        Ok(once.map(|once| Self { once, twice, ..self }))
    }

    /// Keep the wires of a layer until all layers are there.
    fn keep(mut self, layer: &LayerDef, wire: Region) -> Option<Self> {
        self.held = self.held.checked_add(wire.rectangles().len()).filter(|held| *held <= self.limit)?;
        self.wires.push((layer.id, wire));
        Some(self)
    }

    /// Fill in [`LayerWire::overlapped_nm2`] for all nets, or for none.
    fn measure(self, connectivity: &Connectivity, nets: &mut [NetWires]) -> Result<()> {
        let mut covered: HashMap<(usize, LayerId), i128> = HashMap::new();
        for (layer, wire) in &self.wires {
            let Some(under_two) = within(self.limit, intersection(wire, &self.twice))? else { return Ok(()) };
            for rect in under_two.rectangles() {
                // The wire is part of a layer that was divided among the nets, so it is on one of them.
                if let Some(net) = connectivity.net_on_square(*layer, rect.min)? {
                    let area = covered.entry((net, *layer)).or_default();
                    *area = area.checked_add(rect.area()?).ok_or(Refusal::overflow(WHAT))?;
                }
            }
        }
        for (net, wires) in nets.iter_mut().enumerate() {
            for wire in &mut wires.layers {
                wire.overlapped_nm2 = Some(covered.get(&(net, wire.layer)).copied().unwrap_or_default());
            }
        }
        Ok(())
    }
}

/// The result of an operation on regions, or nothing if it has too many rectangles.
fn within(limit: usize, result: Result<Region>) -> Result<Option<Region>> {
    match result {
        Ok(region) => Ok(Some(region).filter(|region| region.rectangles().len() <= limit)),
        // The only size an operation on two regions refuses is that of its result.
        Err(Refusal::Unsupported { .. }) => Ok(None),
        Err(refusal) => Err(refusal),
    }
}

#[cfg(test)]
mod tests;
