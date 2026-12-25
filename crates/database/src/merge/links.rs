//! What becomes of the records which instance a cell in a layout was placed for ([`LayoutLink`]).
//!
//! Such a record is a number, and the merge gives out numbers again. A number is no evidence, also not one that both sides
//! have from base: a merge that was made in one of the branches can have put another instance there. So a record of the result
//! leads to the instance with the name of the placed cell only if ours or theirs shows that it is the one that was meant:
//!
//! - It has the same placed cell in its layout. Of the version that the layout is from, that is the cell itself.
//! - The record there leads to the instance of the result. If the schematic is from the other version, that is one with the
//!   same name, master, place and parameters.
//!
//! Every other record is dropped and listed. If both views are from ours, nothing is dropped, because all numbers stay.

use std::collections::BTreeMap;

use super::{Chosen, Kept, Named, SIDES, Side, Sides, ViewAt, ViewName, missing};
use crate::{CellView, Database, Instance, InstanceId, LayoutLink, Result, ViewKind};

/// A placed cell in a layout of the result that no longer says for which instance it was placed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DroppedLink {
    pub view: ViewName,
    /// The name of the placed cell, which is also that of the instance.
    pub placed: String,
    /// The side that the layout is from.
    pub from: Side,
    pub why: LinkLoss,
}

/// Why a merge has dropped the record.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LinkLoss {
    /// It led nowhere already in the version that the layout is from.
    WasGone,
    /// The merged design has no schematic of the cell, or no instance of that name in it.
    NotThere,
    /// The instance of that name cannot be shown to be the same one.
    Differs,
}

impl Sides<'_> {
    /// Set the records in the layouts of the result, whose `views` are those of `kept` in the same order. Gives those that are
    /// dropped, by view and then by name.
    pub(super) fn settle_links(&self, kept: &Kept<'_>, views: &mut [CellView]) -> Result<Vec<DroppedLink>> {
        let places: BTreeMap<ViewAt, usize> = kept.views.keys().copied().zip(0..).collect();
        let mut dropped = Vec::new();
        for (&at, layout) in &kept.views {
            let schematic_at = (at.0, ViewKind::Schematic);
            let schematic = kept.views.get(&schematic_at);
            let stays = match schematic {
                Some(schematic) => schematic.from == Side::Ours,
                None => self.ours.view(schematic_at).is_none(),
            };
            let stays = stays && layout.from == Side::Ours;
            // A record that ours has as well can lead on by itself. One that leads nowhere there can have been made again by theirs.
            let of_layout = self.side(layout.from).design;
            let is_open = |placed: &&Instance| match of_layout.link_of(layout.view, placed) {
                LayoutLink::None => false,
                LayoutLink::To(_) => !stays,
                LayoutLink::Gone(_) => true,
            };
            let open: Vec<&Instance> = layout.view.instances.values().filter(is_open).collect();
            if open.is_empty() {
                continue;
            }
            let of_result = places.get(&schematic_at).and_then(|&place| views.get(place));
            let numbers: BTreeMap<&str, InstanceId> =
                of_result.iter().flat_map(|view| view.instances.values()).map(|instance| (instance.name.as_str(), instance.id)).collect();
            let mut links = BTreeMap::new();
            let mut lost = BTreeMap::new();
            for placed in open {
                let name = placed.name.as_str();
                let link = match schematic {
                    Some(schematic) => self.evidence(at, layout, schematic, placed)?,
                    None => Err(LinkLoss::NotThere),
                };
                match link.and_then(|()| numbers.get(name).copied().ok_or(LinkLoss::NotThere)) {
                    Ok(link) => {
                        links.insert(name, Some(link));
                    }
                    Err(_) if stays => {}
                    Err(why) => {
                        links.insert(name, None);
                        let was_gone = matches!(of_layout.link_of(layout.view, placed), LayoutLink::Gone(_));
                        lost.insert(name, if was_gone { LinkLoss::WasGone } else { why });
                    }
                }
            }
            let of_result = places.get(&at).and_then(|&place| views.get_mut(place)).ok_or_else(missing)?;
            let ids: Vec<InstanceId> = of_result.instances.keys().copied().collect();
            for id in ids {
                let known = of_result.instances.get(&id);
                let Some((link, before)) = known.and_then(|placed| Some((*links.get(placed.name.as_str())?, placed.placed_for))) else { continue };
                if link != before
                    && let Some(placed) = of_result.instances.get_mut(&id)
                {
                    placed.placed_for = link;
                }
            }
            let view = self.names.view(at)?;
            dropped.extend(lost.into_iter().map(|(name, why)| DroppedLink { view: view.clone(), placed: name.to_owned(), from: layout.from, why }));
        }
        Ok(dropped)
    }

    /// Whether ours or theirs shows that this placed cell is for the instance with its name in the schematic of the result.
    fn evidence(&self, at: ViewAt, layout: &Chosen<'_>, schematic: &Chosen<'_>, placed: &Instance) -> Result<std::result::Result<(), LinkLoss>> {
        let (x, y) = (self.side(layout.from), self.side(schematic.from));
        let Some(meant) = instance_named(y.design, schematic.view, &placed.name) else { return Ok(Err(LinkLoss::NotThere)) };
        let is_same = |(of_a, a): (&Named<'_>, &Instance), (of_b, b): (&Named<'_>, &Instance)| -> Result<bool> {
            let Instance { id: _, name, master, transform, array, parameters, placed_for: _ } = a;
            let same_master = of_a.place(*master)? == of_b.place(b.master)?;
            Ok(same_master && (name, transform, array, parameters) == (&b.name, &b.transform, &b.array, &b.parameters))
        };
        for side in SIDES {
            let z = self.side(side);
            if let Some(there) = z.view(at)
                && let Some(other) = instance_named(z.design, there, &placed.name)
                && let LayoutLink::To(target) = z.design.link_of(there, other)
                && let Some(target) = z.view((at.0, ViewKind::Schematic)).and_then(|view| view.instances.get(&target))
                && is_same((x, placed), (z, other))?
                && (side == schematic.from || is_same((z, target), (y, meant))?)
            {
                return Ok(Ok(()));
            }
        }
        Ok(Err(LinkLoss::Differs))
    }
}

fn instance_named<'d>(design: &'d Database, view: &CellView, name: &str) -> Option<&'d Instance> {
    design.instance_named(view.id, name)
}
