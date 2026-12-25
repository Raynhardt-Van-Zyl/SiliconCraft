//! What becomes of the records which instance a cell in a layout was placed for ([`LayoutLink`]).
//!
//! Such a record is a number, and the merge gives out numbers again. A number is no evidence, also not one that both sides
//! have from base: a merge that was made in one of the branches can have put another instance there. So a record leads on to
//! the instance with the same name in the schematic of the result only if one of two things shows that it is the one that was
//! meant. With X for the side that the layout is from, and Y for the side of the schematic:
//!
//! - Y has the same placed cell in its layout, and it leads to the instance there.
//! - In X the record leads to an instance that is the same as the one in Y: its name, its master, its place and its
//!   parameters.
//!
//! Every other record is dropped and listed.

use std::collections::BTreeMap;

use super::{Chosen, Kept, Side, Sides, ViewAt, ViewName, missing};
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
            if (layout.from == Side::Ours && stays) || layout.view.instances.values().all(|placed| placed.placed_for.is_none()) {
                continue;
            }
            let of_result = places.get(&schematic_at).and_then(|&place| views.get(place));
            let numbers: BTreeMap<&str, InstanceId> =
                of_result.iter().flat_map(|view| view.instances.values()).map(|instance| (instance.name.as_str(), instance.id)).collect();
            let mut links = BTreeMap::new();
            let mut lost = BTreeMap::new();
            for placed in layout.view.instances.values().filter(|placed| placed.placed_for.is_some()) {
                let name = placed.name.as_str();
                let link = match schematic {
                    Some(schematic) => self.evidence(at, layout, schematic, placed)?,
                    None => Err(LinkLoss::NotThere),
                };
                let link = link.and_then(|()| numbers.get(name).copied().ok_or(LinkLoss::NotThere));
                links.insert(name, link.ok());
                if let Err(why) = link {
                    let was_gone = matches!(self.side(layout.from).design.link_of(layout.view, placed), LayoutLink::Gone(_));
                    lost.insert(name, if was_gone { LinkLoss::WasGone } else { why });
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

    /// Whether the instance with the name of this placed cell in the schematic of the result is the one that it was placed for.
    fn evidence(&self, at: ViewAt, layout: &Chosen<'_>, schematic: &Chosen<'_>, placed: &Instance) -> Result<std::result::Result<(), LinkLoss>> {
        let (x, y) = (self.side(layout.from), self.side(schematic.from));
        let Some(meant) = instance_named(y.design, schematic.view, &placed.name) else { return Ok(Err(LinkLoss::NotThere)) };
        let is_same = |a: &Instance, b: &Instance| -> Result<bool> {
            let Instance { id: _, name, master, transform, array, parameters, placed_for: _ } = a;
            let same_master = x.place(*master)? == y.place(b.master)?;
            Ok(same_master && (name, transform, array, parameters) == (&b.name, &b.transform, &b.array, &b.parameters))
        };
        if let Some(there) = y.view(at)
            && let Some(other) = instance_named(y.design, there, &placed.name)
            && y.design.link_of(there, other) == LayoutLink::To(meant.id)
            && is_same(placed, other)?
        {
            return Ok(Ok(()));
        }
        if let LayoutLink::To(target) = x.design.link_of(layout.view, placed)
            && let Some(target) = x.view((at.0, ViewKind::Schematic)).and_then(|view| view.instances.get(&target))
            && is_same(target, meant)?
        {
            return Ok(Ok(()));
        }
        Ok(Err(LinkLoss::Differs))
    }
}

fn instance_named<'d>(design: &'d Database, view: &CellView, name: &str) -> Option<&'d Instance> {
    design.instance_named(view.id, name)
}
