//! The cell that was placed for an asked instance, and whether the drawing agrees (`docs/adr/0010-layout-of-an-instance.md`).
//!
//! The link in the layout says what was meant. It is no evidence, so nothing here changes what a comparison says about an
//! instance. It is the other way round: the comparison says what the link is worth.

use std::collections::BTreeSet;

use super::{CrossProbe, ExtractedDevice, Linked, MAX_PROBE_HITS, NoLink, ShapeIndex, Side};
use crate::{Basis, Extraction, InstanceId, PlacedShape, Refusal, Result, Session, Transform, ViewKind, quoted, schematics::reason};
use siliconcraft_geometry::Rect;

/// The most instances that a contradicted link names. All of them are counted.
const INSTEAD_LISTED: usize = 20;

/// What a comparison says about a cell that was placed for an instance.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LinkCheck {
    /// Every transistor of the cell and every one of the instance has a counterpart, those of the cell among the
    /// transistors of the instance and the other way round. In a group that the comparison cannot tell apart, this is no
    /// proof that the cell is this one of them.
    Agrees(Basis),
    /// The comparison does not decide it, for this reason.
    Undecided(String),
    /// The drawing is something else than what the link says, so nothing follows it. It is as sure as `basis` is: a wrong
    /// label can cause it too.
    Contradicted {
        basis: Basis,
        why: Contradiction,
        /// The devices of the schematic that the transistors of the cell belong to, by path. The first 20 of them.
        instead: Vec<Vec<InstanceId>>,
        /// How many there are.
        count: usize,
    },
}

/// How a drawing contradicts a link.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Contradiction {
    /// A transistor of the cell belongs to another instance.
    OtherInstance,
    /// A transistor of the instance belongs to other shapes than those of the cell.
    OtherTransistors,
    /// The link leads to an instance of another cell of the design than the one that is placed.
    OtherCell,
}

/// The cell in the layout that was placed for an asked instance.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MeantPlace {
    /// The placed cells from the top layout down. It is shorter than the asked path if one on the way is
    /// [another cell](Contradiction::OtherCell).
    pub path: Vec<InstanceId>,
    /// Around everything in the cell, in the coordinates of the top layout. `None` if nothing is drawn in it.
    pub bounds: Option<Rect>,
    pub check: LinkCheck,
}

/// What the links of a path lead to.
struct Followed {
    path: Vec<InstanceId>,
    bounds: Option<Rect>,
    is_other_cell: bool,
}

impl Session {
    /// The cell that was placed for the instance at this path of the schematic, with what the comparison says about it. `None`
    /// if a step has no cell with a link, or if the layout and the schematic are those of two cells.
    pub(crate) fn meant_place(&self, probe: &CrossProbe, asked: &[InstanceId]) -> Result<Option<MeantPlace>> {
        let Some(Followed { path, bounds, is_other_cell }) = self.follow_links(probe, asked)? else { return Ok(None) };
        let check = if is_other_cell {
            LinkCheck::Contradicted { basis: probe.basis(), why: Contradiction::OtherCell, instead: Vec::new(), count: 0 }
        } else {
            // What is asked has an answer without the link, so a check that cannot be made does not take it away.
            check(probe, asked, &path, bounds).unwrap_or_else(|refusal| LinkCheck::Undecided(reason(refusal)))
        };
        Ok(Some(MeantPlace { path, bounds, check }))
    }

    fn follow_links(&self, probe: &CrossProbe, asked: &[InstanceId]) -> Result<Option<Followed>> {
        let design = &self.database;
        let (mut layout, mut schematic) = (probe.layout, probe.schematic);
        if design.view(layout)?.cell != design.view(schematic)?.cell {
            return Ok(None);
        }
        let mut path = Vec::with_capacity(asked.len());
        let mut to_top = Transform::default();
        for (at, step) in asked.iter().enumerate() {
            let Some(placed) = design.placed_layout_of(layout, *step)? else { return Ok(None) };
            let (Some(placed), Some(step)) = (design.view(layout)?.instances.get(&placed), design.view(schematic)?.instances.get(step)) else {
                return Ok(None);
            };
            path.push(placed.id);
            to_top = placed.transform.compose(&to_top)?;
            let inner = design.find_view(step.master, ViewKind::Schematic)?;
            // A device has no layout of its own, so another cell stands for it. Every other cell stands for itself.
            let is_other_cell = inner.is_some() && placed.master != step.master;
            let drawn = design.find_view(placed.master, ViewKind::Layout)?;
            if is_other_cell || at + 1 == asked.len() {
                // The whole layout was extracted, so this can only be a cell in which nothing is drawn.
                let bounds = drawn.and_then(|view| design.bounding_box(view).ok());
                let bounds = bounds.map(|inner| Ok(Rect::from_corners(to_top.apply(inner.min)?, to_top.apply(inner.max)?))).transpose()?;
                return Ok(Some(Followed { path, bounds, is_other_cell }));
            }
            let (Some(drawn), Some(inner)) = (drawn, inner) else { return Ok(None) };
            (layout, schematic) = (drawn, inner);
        }
        Ok(None)
    }

    /// The first transistor of a layout that is not drawn wholly by one of these placed cells.
    pub(crate) fn channel_outside(&self, extraction: &Extraction, cells: &BTreeSet<InstanceId>) -> Result<Option<ExtractedDevice>> {
        let layers = extraction.devices().iter().flat_map(|device| [device.active, device.gate]).collect();
        let shapes = ShapeIndex::build(&self.database, extraction.view(), &layers)?;
        for device in extraction.devices() {
            let shapes = shapes_of(&shapes, device, MAX_PROBE_HITS)?;
            let mut owners = shapes.iter().map(|shape| shape.path.first().map(|step| step.instance));
            let first = owners.next().flatten();
            if !(first.is_some_and(|first| cells.contains(&first)) && owners.all(|owner| owner == first)) {
                return Ok(Some(device.clone()));
            }
        }
        Ok(None)
    }
}

/// The placed shapes that form a channel.
fn shapes_of(shapes: &ShapeIndex, device: &ExtractedDevice, most: usize) -> Result<Vec<PlacedShape>> {
    let found = shapes.sharing_area(&device.channel, [device.active, device.gate], most)?;
    found.ok_or_else(|| Refusal::unsupported("engine::Session::meant_place", format!("too much is around the channel of {}", quoted(&device.name))))
}

/// What the comparison says about the transistors under a placed cell and those under the asked instance.
fn check(probe: &CrossProbe, asked: &[InstanceId], placed: &[InstanceId], bounds: Option<Rect>) -> Result<LinkCheck> {
    const WHAT: &str = "engine::Session::meant_place";
    // Every device and every channel in a group is in one only, so two sets of groups say who has whom.
    let (mut of_instance, mut of_cell) = (BTreeSet::new(), BTreeSet::new());
    let mut silent = None;
    for device in probe.names.devices_under(asked, probe.limits.listed)? {
        match probe.links.device(Side::Schematic, &probe.names.device_name(&device)?) {
            Linked::Group(group) => {
                of_instance.insert(group);
            }
            Linked::None(why) => silent = silent.or(Some(("the instance", NoLink::from(why)))),
        }
    }

    let near = bounds.map(|bounds| probe.channels.query(&bounds)).transpose()?.unwrap_or_default();
    probe.check_hits(WHAT, near.len())?;
    let mut has_channel = false;
    for device in near.into_iter().filter_map(|at| probe.extraction.devices().get(at)) {
        let shapes = shapes_of(&probe.shapes, device, probe.limits.hits)?;
        let is_inside =
            |shape: &&PlacedShape| shape.path.len() >= placed.len() && shape.path.iter().zip(placed).all(|(step, placed)| step.instance == *placed);
        match shapes.iter().filter(is_inside).count() {
            0 => continue,
            inside if inside < shapes.len() => {
                let reason = format!("shapes outside of the cell take part in its transistor {}", quoted(&device.name));
                return Ok(LinkCheck::Undecided(reason));
            }
            _ => has_channel = true,
        }
        match probe.links.device(Side::Layout, &device.name) {
            Linked::Group(group) => {
                of_cell.insert(group);
            }
            Linked::None(why) => silent = silent.or(Some(("the cell", NoLink::from(why)))),
        }
    }
    if !has_channel {
        return Ok(LinkCheck::Undecided("the layout has no transistor in the cell".to_owned()));
    }

    let basis = probe.basis();
    let mut others = of_cell.difference(&of_instance).filter_map(|&group| probe.links.device_groups().get(group)).peekable();
    if others.peek().is_some() {
        let (mut instead, mut count) = (Vec::new(), 0);
        for name in others.flat_map(|group| group.schematic.iter().flatten()) {
            count += 1;
            if instead.len() < INSTEAD_LISTED {
                instead.extend(probe.names.device_path(name));
            }
        }
        return Ok(LinkCheck::Contradicted { basis, why: Contradiction::OtherInstance, instead, count });
    }
    if of_instance.difference(&of_cell).next().is_some() {
        return Ok(LinkCheck::Contradicted { basis, why: Contradiction::OtherTransistors, instead: Vec::new(), count: 0 });
    }
    Ok(match silent {
        None => LinkCheck::Agrees(basis),
        Some((side, why)) => LinkCheck::Undecided(format!("a transistor of {side} has no counterpart: {}", why_none(why))),
    })
}

fn why_none(why: NoLink) -> String {
    match why {
        NoLink::NoneOfModel => "the other side has none of its model".to_owned(),
        NoLink::NoneConnectedAlike { same_model } => format!("the other side has {same_model} of its model, and none on the same named nets"),
        NoLink::NotExtracted => "the technology does not say how it is drawn".to_owned(),
        NoLink::NotCompared => "it was not compared".to_owned(),
        NoLink::Undetermined => "what is known does not decide it".to_owned(),
    }
}
