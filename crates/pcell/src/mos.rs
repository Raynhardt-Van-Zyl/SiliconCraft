//! MOS transistors: gate fingers over one row of diffusion, contacts, straps, implants, well, markers
//! and an optional bulk tap below the row.

use std::collections::{BTreeMap, BTreeSet};

use siliconcraft_pdk::{DeviceDef, DeviceKind, LayerId, LayerPurpose, MosLayout, Technology, ViaDef};

use crate::place::{Area, Axis, Block, CutRow, Group, Span, count, cover, shift};
use crate::rules::{Needs, Rules};
use crate::write::{Channels, Drawing, Terminal, check_size, write};
use crate::{CellSource, GeneratedCell, MosParams, Refusal, Result};

/// The MOS device with this name and how it is drawn.
pub(crate) fn mos_device<'a>(what: &'static str, technology: &'a Technology, name: &str) -> Result<(&'a DeviceDef, &'a MosLayout)> {
    let device = technology.device(name)?;
    if !matches!(device.kind, DeviceKind::Nmos | DeviceKind::Pmos) {
        return Err(Refusal::invalid(what, format!("device {name:?} is not a MOS transistor")));
    }
    if device.terminals.len() != 4 {
        return Err(Refusal::invalid(what, format!("device {name:?} needs 4 terminals, not {}", device.terminals.len())));
    }
    Ok((device, device.mos_layout()?))
}

/// The layers of a bulk tap and the via that contacts it.
#[derive(Clone, Copy)]
pub(crate) struct TapRoles<'a> {
    pub active: LayerId,
    pub implant: Option<LayerId>,
    pub via: &'a ViaDef,
}

/// Which layer has which role in one device.
pub(crate) struct Roles<'a> {
    pub active: LayerId,
    pub gate: LayerId,
    pub implant: Option<LayerId>,
    pub well: Option<LayerId>,
    pub markers: &'a [LayerId],
    pub tap: Option<TapRoles<'a>>,
}

impl<'a> Roles<'a> {
    pub fn read(rules: &mut Rules<'a>, device: &'a DeviceDef, layout: &'a MosLayout, with_tap: bool) -> Result<Self> {
        let tap = match (&layout.bulk_tap, with_tap) {
            (_, false) => None,
            (Some(tap), true) => Some(TapRoles { active: tap.active, implant: tap.implant, via: rules.draw_via(&tap.via)? }),
            (None, true) => {
                let reason = format!("device {:?} declares no bulk_tap: declare one in the package, or set bulk_contact to false", device.name);
                return Err(Refusal::unsupported(rules.what, reason));
            }
        };
        Ok(Self { active: layout.active, gate: layout.gate, implant: layout.implant, well: layout.well, markers: &layout.markers, tap })
    }

    /// The package loader gives each layer one role, but the fields are public, so check it again. A
    /// layer in two roles would draw another device. The loader does allow contacts that end on
    /// different metals. The package doesn't say which metal is above the other, so a strap could cross
    /// and short a taller contact.
    pub fn check(&self, rules: &Rules, device: &DeviceDef, contacts: &[(&str, LayerId, &ViaDef)]) -> Result<LayerId> {
        let refuse = |reason: String| Err(Refusal::unsupported(rules.what, format!("device {:?} {reason}", device.name)));
        let separate_tap = self.tap.map(|tap| tap.active).filter(|&layer| layer != self.active);
        let tap_implant = self.tap.and_then(|tap| tap.implant);
        let covers = [separate_tap, self.implant, tap_implant, self.well].into_iter().flatten().chain(self.markers.iter().copied());
        let mut roles = BTreeSet::new();
        for layer in [self.active, self.gate].into_iter().chain(covers) {
            let purpose = rules.layer(layer)?.purpose;
            if !matches!(purpose, LayerPurpose::Drawing | LayerPurpose::Marker) {
                return refuse(format!("draws on {}, which must have the purpose drawing or marker", rules.name(layer)));
            }
            if !roles.insert(layer) {
                return refuse(format!("uses the layer {} in two roles", rules.name(layer)));
            }
        }
        let Some(&(_, _, first)) = contacts.first() else {
            return refuse("has no contact".to_owned());
        };
        for &(role, bottom, via) in contacts {
            if via.bottom != bottom {
                return refuse(format!("has the {role} {:?}, which starts on {}, not on {}", via.name, rules.name(via.bottom), rules.name(bottom)));
            }
            if via.top != first.top {
                let reason = format!("has contacts that end on different metals, {} and {}", rules.name(first.top), rules.name(via.top));
                return refuse(format!("{reason}, which the generator can't join"));
            }
            for (part, layer) in [("cut", via.cut), ("top", via.top)] {
                if roles.contains(&layer) {
                    return refuse(format!("has the {role} {:?}, whose {part} layer {} also has another role", via.name, rules.name(layer)));
                }
            }
        }
        Ok(first.top)
    }
}

/// The declared distances that size the contacts and the gate ends.
struct Margins {
    contact_in_active: i128,
    contact_in_metal: i128,
    gate_contact_in_gate: i128,
    gate_contact_in_metal: i128,
    end_cap: i128,
    /// Of the tap contact in the tap and in metal: both have the same outline.
    tap_contact: i128,
}

impl Margins {
    /// The list depends only on the device and the bulk contact, never on the sizes asked for.
    fn read(rules: &Rules, roles: &Roles, contact: &ViaDef, gate_contact: &ViaDef, metal: LayerId) -> Result<Self> {
        let (active, gate) = (roles.active, roles.gate);
        // On one active layer, the implant of the transistor has to stay off the tap and the other way round.
        let tap_shares_active = roles.tap.is_some_and(|tap| tap.active == active);
        let covers = || roles.well.into_iter().chain(roles.markers.iter().copied());
        let mut needs = Needs::new(rules);
        for layer in [active, gate, metal].into_iter().chain(roles.implant).chain(covers()) {
            needs.width(layer);
        }
        needs.clearance(active, active, false);
        needs.clearance(gate, gate, false);
        needs.clearance(metal, metal, false);
        needs.clearance(gate, active, true);
        needs.clearance(contact.cut, gate, rules.cut_starts_on(contact.cut, gate));
        needs.clearance(gate_contact.cut, active, rules.cut_starts_on(gate_contact.cut, active));
        let contact_in_active = needs.enclosure(contact.cut, active, rules.cut_starts_beside(contact.cut, active));
        let contact_in_metal = needs.enclosure(contact.cut, metal, false);
        let gate_contact_in_gate = needs.enclosure(gate_contact.cut, gate, rules.cut_starts_beside(gate_contact.cut, gate));
        let gate_contact_in_metal = needs.enclosure(gate_contact.cut, metal, false);
        if let Some(implant) = roles.implant {
            needs.enclosure(active, implant, tap_shares_active);
        }
        for outer in covers() {
            needs.enclosure(active, outer, false);
        }
        let end_cap = needs.end_cap(gate, active);
        needs.cut_gap(contact.cut);
        needs.cut_gap(gate_contact.cut);
        let mut tap_contact = 0;
        if let Some(tap) = roles.tap {
            for layer in [Some(tap.active), tap.implant].into_iter().flatten() {
                needs.width(layer);
            }
            needs.clearance(tap.active, active, false);
            needs.clearance(gate, tap.active, tap_shares_active);
            if let Some(implant) = roles.implant {
                needs.spacing(implant, tap.active, tap_shares_active);
            }
            if let Some(implant) = tap.implant {
                needs.spacing(implant, active, tap_shares_active);
            }
            if let (Some(a), Some(b)) = (roles.implant, tap.implant) {
                needs.spacing(a, b, false);
            }
            let in_active = needs.enclosure(tap.via.cut, tap.active, rules.cut_starts_beside(tap.via.cut, tap.active));
            tap_contact = in_active.max(needs.enclosure(tap.via.cut, metal, false));
            if let Some(implant) = tap.implant {
                needs.enclosure(tap.active, implant, tap_shares_active);
            }
            for outer in covers() {
                needs.enclosure(tap.active, outer, false);
            }
            needs.cut_gap(tap.via.cut);
        }
        needs.finish()?;
        Ok(Self { contact_in_active, contact_in_metal, gate_contact_in_gate, gate_contact_in_metal, end_cap, tap_contact })
    }
}

/// The sizes the caller asks for.
struct Sizes {
    width: i128,
    length: i128,
    fingers: i128,
    units: i128,
}

/// One row of diffusion with its fingers, contacts and straps. The other units are copies of it.
struct Unit<'a> {
    blocks: Vec<Block<'a>>,
    /// From one finger to the next.
    pitch: i128,
    drain: Area,
    gate: Area,
    source: Area,
}

/// What a transistor is drawn with.
struct Transistor<'r, 'a> {
    rules: &'r Rules<'a>,
    roles: Roles<'a>,
    contact: &'a ViaDef,
    gate_contact: &'a ViaDef,
    metal: LayerId,
    margins: Margins,
}

/// Draw a transistor whose parameters have been validated.
pub(crate) fn draw(what: &'static str, technology: &Technology, source: CellSource, params: &MosParams) -> Result<GeneratedCell> {
    let (device, layout) = mos_device(what, technology, &params.device)?;
    let mut rules = Rules::new(what, technology)?;
    let contact = rules.draw_via(&layout.source_drain_via)?;
    let gate_contact = rules.draw_via(&layout.gate_via)?;
    let roles = Roles::read(&mut rules, device, layout, params.bulk_contact)?;
    let mut contacts = vec![("source_drain_via", roles.active, contact), ("gate_via", roles.gate, gate_contact)];
    contacts.extend(roles.tap.map(|tap| ("bulk_tap.via", tap.active, tap.via)));
    let metal = roles.check(&rules, device, &contacts)?;
    let margins = Margins::read(&rules, &roles, contact, gate_contact, metal)?;
    let sizes = Sizes {
        width: i128::from(params.finger_width),
        length: i128::from(params.length),
        fingers: i128::from(params.fingers),
        units: i128::from(params.multiplier),
    };
    let transistor = Transistor { rules: &rules, roles, contact, gate_contact, metal, margins };
    let drawing = transistor.cell(device, &sizes)?;
    write(&rules, source, drawing)
}

impl<'a> Transistor<'_, 'a> {
    fn cell(&self, device: &DeviceDef, sizes: &Sizes) -> Result<Drawing<'a>> {
        let (rules, roles) = (self.rules, &self.roles);
        let unit = self.unit(sizes)?;
        let single = Group::of(&unit.blocks);
        let unit_pitch = if sizes.units > 1 { shift(rules, &single, &single, Axis::X) } else { 0 };
        let mut row = single.union(&single.moved((sizes.units - 1) * unit_pitch, 0));

        // One implant, tap, well and set of markers serve all units.
        let mut shared = Vec::new();
        if let Some(implant) = roles.implant {
            let area = cover(rules, implant, &row, &[])?;
            row.add(implant, area);
            shared.push(Block::one(implant, area));
        }
        let mut whole = row.clone();
        let mut bulk = None;
        if let (Some(tap), Some(active)) = (roles.tap, row.get(roles.active)) {
            let (blocks, band) = self.tap(tap, active.x)?;
            let group = Group::of(&blocks);
            let down = -shift(rules, &group, &row, Axis::Y);
            whole = whole.union(&group.moved(0, down));
            shared.extend(blocks.into_iter().map(|block| block.moved(0, down)));
            bulk = Some(band.moved(0, down));
        }
        let diffusion_and_gate = [Some(roles.active), Some(roles.gate), roles.tap.map(|tap| tap.active)].map(|layer| layer.unwrap_or(roles.active));
        let covers = roles.well.map(|well| (well, &[][..])).into_iter().chain(roles.markers.iter().map(|&marker| (marker, &diffusion_and_gate[..])));
        for (layer, always_covered) in covers {
            let area = cover(rules, layer, &whole, always_covered)?;
            whole.add(layer, area);
            shared.push(Block::one(layer, area));
        }

        // From here on lists grow with the number of units.
        check_size(rules.what, count(&unit.blocks).saturating_mul(sizes.units).saturating_add(count(&shared)))?;
        let steps: Vec<_> = (0..sizes.units).map(|copy| copy * unit_pitch).collect();
        let copies = |area: Area| steps.iter().map(|&x| area.moved(x, 0)).collect::<Vec<_>>();
        let islands = [copies(unit.drain), copies(unit.gate), copies(unit.source), bulk.into_iter().collect()];
        let terminals = device.terminals.iter().zip(islands).map(|(name, areas)| Terminal { name: name.clone(), layer: self.metal, areas }).collect();

        let channel = Area::new(Span::new(0, sizes.length), Span::new(0, sizes.width));
        let fingers = |x: i128| (0..sizes.fingers).map(move |finger| x + finger * unit.pitch);
        let channels = steps.iter().flat_map(|&x| fingers(x)).map(|x| channel.moved(x, 0)).collect();
        let mut islands = BTreeMap::from([(roles.gate, steps.len()), (roles.active, steps.len())]);
        if let Some(tap) = roles.tap {
            *islands.entry(tap.active).or_default() += 1;
        }
        let mut blocks = shared;
        blocks.extend(steps.iter().flat_map(|&x| unit.blocks.iter().map(move |block| block.moved(x, 0))));
        Ok(Drawing { blocks, terminals, islands, channels: Some(Channels { gate: roles.gate, active: roles.active, areas: channels }) })
    }

    /// The fingers of one unit. The origin is the lower left corner of the first channel, and current
    /// flows along x. Diffusion regions alternate source, drain, source from the left.
    fn unit(&self, sizes: &Sizes) -> Result<Unit<'a>> {
        let (rules, margins, metal) = (self.rules, &self.margins, self.metal);
        let &Sizes { width, length, fingers, units } = sizes;
        let size = i128::from(self.contact.cut_size);
        let metal_width = rules.width(metal).unwrap_or(0);
        let metal_gap = rules.spacing(metal, metal).unwrap_or(0);

        let cut_gap = rules.spacing(self.contact.cut, self.contact.cut).unwrap_or(0);
        let rows = CutRow::fit(Span::new(0, width), margins.contact_in_active, size, cut_gap, rules).ok_or_else(|| {
            let least = size + 2 * margins.contact_in_active;
            Refusal::invalid(rules.what, format!("a finger {width} nm wide is narrower than one contact, which needs {least} nm"))
        })?;
        // The sums below multiply by these counts, so check them before anything else.
        check_size(rules.what, least_shapes(rows.count, fingers, units))?;

        // One contact column with its metal strip, with the cuts at x = 0.
        let cuts = Area::new(Span::new(0, size), rows.span());
        let strip_width = (size + 2 * margins.contact_in_metal).max(metal_width);
        let strip_height = metal_width.max(rules.height_for_area(metal, strip_width)?);
        let strip = Area::new(cuts.x.widened(strip_width, rules), cuts.y.grown(margins.contact_in_metal).widened(strip_height, rules));
        let mut column = Group::default();
        column.add(self.contact.cut, cuts);
        column.add(metal, strip);
        let mut finger = Group::default();
        finger.add(self.roles.gate, Area::new(Span::new(0, length), Span::new(0, width)));

        // The length of every source and drain region. The margin beside the cuts holds on both sides,
        // and columns and gates also have to clear each other across a short gate or a short region.
        let left = shift(rules, &finger, &column, Axis::X) - length;
        let right = shift(rules, &column, &finger, Axis::X) - size;
        let margin = left.max(right).max(margins.contact_in_active);
        let least_active = rules.width(self.roles.active).unwrap_or(0) - fingers * length;
        let region = [
            size + 2 * margin,
            rules.spacing(self.roles.gate, self.roles.gate).unwrap_or(0),
            shift(rules, &column, &column, Axis::X) - length,
            rules.extension(self.roles.active, self.roles.gate).unwrap_or(0),
            // A row of diffusion this short would be narrower than its minimum width.
            rules.up(-(-least_active).div_euclid(fingers + 1)),
        ];
        let region = region.into_iter().fold(0, i128::max);
        let pitch = length + region;
        let first = rules.down((region - size) / 2) - region;

        let mut blocks = vec![
            Block::one(self.roles.active, Area::new(Span::new(-region, fingers * pitch), Span::new(0, width))),
            Block::cuts(self.contact, CutRow { first, count: fingers + 1, size, pitch }, rows),
        ];
        // Strips of the terminal below join below the drain strips, and those of the drain above.
        let strip = strip.moved(first, 0);
        let (sources, drains) = (fingers / 2 + 1, (fingers + 1) / 2);
        let below = Span::new(strip.y.lo - metal_gap - strip_width, strip.y.lo - metal_gap);
        let above = Span::new(strip.y.hi + metal_gap, strip.y.hi + metal_gap + strip_width);
        let mut comb = |first: Area, count: i128, joined: Span, strap: Span| {
            let row = Block::columns(metal, first, count, 2 * pitch);
            if count == 1 {
                blocks.push(row);
                return first;
            }
            let strap = Area::new(row.bounds().x, strap);
            blocks.push(Block { first: Area::new(first.x, joined), ..row });
            blocks.push(Block::one(metal, strap));
            strap
        };
        let source = comb(strip, sources, Span::new(below.hi, strip.y.hi), below);
        let drain = comb(strip.moved(pitch, 0), drains, Span::new(strip.y.lo, above.lo), above);

        let (head, pad) = self.gate_head(Span::new(0, fingers * pitch - region))?;
        // The bar clears the diffusion, its contacts and its metal. The fingers are gate as well.
        let gate_width = rules.width(self.roles.gate).unwrap_or(0);
        let up = shift(rules, &Group::of(&blocks), &Group::of(&head), Axis::Y).max(width + margins.end_cap).max(gate_width - margins.end_cap);
        blocks.push(Block::columns(self.roles.gate, Area::new(Span::new(0, length), Span::new(-margins.end_cap, up)), fingers, pitch));
        blocks.extend(head.into_iter().map(|block| block.moved(0, up)));
        Ok(Unit { blocks, pitch, drain, gate: pad.moved(0, up), source })
    }

    /// The bar that joins the fingers, with one row of contacts and their pad. The bar starts at y = 0.
    fn gate_head(&self, fingers: Span) -> Result<(Vec<Block<'a>>, Area)> {
        let (rules, margins, metal) = (self.rules, &self.margins, self.metal);
        let size = i128::from(self.gate_contact.cut_size);
        let height = (size + 2 * margins.gate_contact_in_gate).max(rules.width(self.roles.gate).unwrap_or(0));
        let bar = Area::new(fingers.widened(height, rules), Span::new(0, height));
        let gap = rules.spacing(self.gate_contact.cut, self.gate_contact.cut).unwrap_or(0);
        let columns = CutRow::fit(bar.x, margins.gate_contact_in_gate, size, gap, rules).ok_or_else(|| no_room(rules, self.gate_contact))?;
        let row = CutRow { first: rules.down((height - size) / 2), count: 1, size, pitch: size };

        let metal_width = rules.width(metal).unwrap_or(0);
        let x = columns.span().grown(margins.gate_contact_in_metal).widened(metal_width, rules);
        let y = row.span().grown(margins.gate_contact_in_metal).widened(metal_width, rules);
        // Height for the minimum area goes on top, away from the transistor.
        let y = Span::new(y.lo, y.hi.max(y.lo + rules.height_for_area(metal, x.length())?));
        let pad = Area::new(x, y);
        Ok((vec![Block::one(self.roles.gate, bar), Block::cuts(self.gate_contact, columns, row), Block::one(metal, pad)], pad))
    }

    /// A band of tap active as long as the row, under metal of the same outline, with one row of
    /// contacts and its implant. The band starts at y = 0. Returns the band as well.
    fn tap(&self, tap: TapRoles<'a>, row: Span) -> Result<(Vec<Block<'a>>, Area)> {
        let rules = self.rules;
        let size = i128::from(tap.via.cut_size);
        let margin = self.margins.tap_contact;
        let least = [tap.active, self.metal].into_iter().filter_map(|layer| rules.width(layer)).fold(size + 2 * margin, i128::max);
        let x = row.widened(least, rules);
        let mut height = least;
        for layer in [tap.active, self.metal] {
            height = height.max(rules.height_for_area(layer, x.length())?);
        }
        let band = Area::new(x, Span::new(0, height));
        let gap = rules.spacing(tap.via.cut, tap.via.cut).unwrap_or(0);
        let columns = CutRow::fit(x, margin, size, gap, rules).ok_or_else(|| no_room(rules, tap.via))?;
        let row = CutRow { first: rules.down((height - size) / 2), count: 1, size, pitch: size };
        let mut blocks = vec![Block::one(tap.active, band), Block::one(self.metal, band), Block::cuts(tap.via, columns, row)];
        if let Some(implant) = tap.implant {
            blocks.push(Block::one(implant, cover(rules, implant, &Group::of(&blocks), &[])?));
        }
        Ok((blocks, band))
    }
}

/// How many rectangles the contacts, strips and fingers of a cell are. There are more in the end.
pub(crate) fn least_shapes(contacts: i128, fingers: i128, units: i128) -> i128 {
    (fingers + 1).saturating_mul(contacts + 1).saturating_add(fingers).saturating_mul(units)
}

/// The bands above are at least as long as one contact needs, so this never happens.
fn no_room(rules: &Rules, via: &ViaDef) -> Refusal {
    Refusal::unsupported(rules.what, format!("there is no room for one contact of the via {:?}", via.name))
}
