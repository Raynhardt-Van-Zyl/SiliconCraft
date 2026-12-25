//! Channels and the diffusion around them: their shapes, their neighbours and the layers over them.

use std::collections::BTreeSet;

use siliconcraft_database::{Database, ViewId};
use siliconcraft_geometry::{Coord, CornerStyle, Point, Rect, Region, difference, intersection, size, union};
use siliconcraft_layout::{first_sloped_shape, layer_over, merged_layer};
use siliconcraft_pdk::LayerId;

use super::islands::{Cover, Covers, Islands, met_by};
use super::roles::Roles;
use super::{Limits, Room, WHAT, on};
use crate::{Refusal, Result};

/// The sides of a channel. Opposite sides are neighbours in this order.
const LEFT: usize = 0;
const RIGHT: usize = 1;
const BOTTOM: usize = 2;
const TOP: usize = 3;

/// The most different sets of implants over the diffusion of one layer that is divided at their edges. Each is a region
/// of its own, and a process has a few.
const IMPLANT_SETS: usize = 64;

/// The diffusion along one side of a channel.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
struct Side {
    /// How much of the side has diffusion against it.
    length: u64,
    /// Every piece of diffusion on this side. Diffusion along a whole side is one conductor, because its unit squares
    /// next to the side share edges. So it is one piece, unless an implant ends there and divides it.
    pieces: Vec<usize>,
}

/// One active layer over the whole placed hierarchy.
pub(super) struct Diffusion {
    pub(super) layer: LayerId,
    /// The connected pieces under a gate.
    channels: Islands,
    /// The connected pieces outside every gate. If a tap may abut other diffusion on this layer, they are divided at the
    /// edges of all implants as well. Pieces of one conductor then differ in at least one implant where they share an edge.
    pub(super) pieces: Islands,
    /// The conductor that each piece belongs to. Without a division it is the piece itself.
    pub(super) conductors: Vec<usize>,
    sides: Vec<[Side; 4]>,
    /// The pieces that share an edge of positive length with a channel.
    pub(super) beside_channel: Vec<bool>,
    /// The gate layers over each channel.
    gates: Covers,
    channel_covers: Covers,
    piece_covers: Covers,
    /// For each channel and each piece, another active layer that it overlaps or shares an edge with.
    channel_meets: Vec<Option<LayerId>>,
    pub(super) piece_meets: Vec<Option<LayerId>>,
}

/// Where the current flows in a channel, and what it flows between.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Channel {
    pub(super) area: Rect,
    pub(super) width: u64,
    pub(super) length: u64,
    /// The pieces of diffusion at the lower and at the upper end of the current.
    pub(super) ends: [usize; 2],
}

/// The merged active layers, divided by the gates and maybe by the implants.
pub(super) struct Divided {
    /// Each active layer with all of its area, kept only if there are several.
    whole: Vec<Region>,
    /// Each gate layer, or only its part over the active layers if it has a sloped edge somewhere.
    gates: Vec<(LayerId, Region)>,
    pub(super) diffusions: Vec<Diffusion>,
}

/// Divide every active layer into channels and the diffusion between them. The rectangles are counted
/// before they are indexed.
pub(super) fn divide(database: &Database, view: ViewId, roles: &Roles<'_>, limits: Limits) -> Result<Divided> {
    let read = |layer: LayerId| on(format_args!("layer {}", layer.0), merged_layer(database, view, layer));
    let actives = roles.actives();
    // A gate may have sloped edges beside the active areas. Then only what lies over them is read, and they come first.
    let is_sloped = |gate: &LayerId| on(format_args!("layer {}", gate.0), first_sloped_shape(database, view, *gate)).map(|shape| shape.is_some());
    let sloped = roles.gates().iter().map(is_sloped).collect::<Result<Vec<_>>>()?;
    let (mut merged, mut over) = (Vec::new(), Region::default());
    if sloped.contains(&true) {
        for &layer in &actives {
            merged.push(read(layer)?);
        }
        for active in &merged {
            over = on(format_args!("all active layers together"), union(&over, active))?;
        }
    }
    let read_gate = |(gate, is_sloped): (LayerId, bool)| {
        if !is_sloped {
            return Ok((gate, read(gate)?));
        }
        let part = layer_over(database, view, gate, &over);
        Ok((gate, on(format_args!("gate layer {} over the active layers", gate.0), part)?))
    };
    let gates = roles.gates().into_iter().zip(sloped).map(read_gate).collect::<Result<Vec<_>>>()?;
    let mut merged = merged.into_iter();
    let mut all = Region::default();
    for (_, gate) in &gates {
        all = on(format_args!("all gate layers together"), union(&all, gate))?;
    }
    let (mut whole, mut parts) = (Vec::new(), Vec::new());
    let (mut channels, mut diffusion) = (0, 0);
    let too_many = |count: usize, limit: usize, place: &str| {
        let reason = format!("the merged active has {count} rectangles {place}, more than the limit of {limit}");
        Refusal::unsupported(WHAT, reason)
    };
    for &layer in &actives {
        let active = match merged.next() {
            Some(active) => active,
            None => read(layer)?,
        };
        let under = on(format_args!("active layer {} under the gates", layer.0), intersection(&active, &all))?;
        let outside = on(format_args!("active layer {} outside the gates", layer.0), difference(&active, &all))?;
        channels += under.rectangles().len();
        diffusion += outside.rectangles().len();
        let conductors = roles.may_abut(layer).then(|| outside.clone());
        parts.push(Part { layer, channels: under, conductors, pieces: vec![outside] });
        if actives.len() > 1 {
            whole.push(active);
        }
    }
    for (count, limit, place) in [(channels, limits.channels, "under gates"), (diffusion, limits.diffusion, "outside gates")] {
        if count > limit {
            return Err(too_many(count, limit, place));
        }
    }

    let implants = if parts.iter().any(|part| part.conductors.is_some()) { roles.implants() } else { Vec::new() };
    for implant in implants {
        let geometry = read(implant)?;
        for Part { layer, pieces, .. } in parts.iter_mut().filter(|part| part.conductors.is_some()) {
            let mut next = Vec::new();
            for region in std::mem::take(pieces) {
                for part in [intersection(&region, &geometry), difference(&region, &geometry)] {
                    let part = on(format_args!("active layer {} at the edges of implant layer {}", layer.0, implant.0), part)?;
                    if !part.is_empty() {
                        next.push(part);
                    }
                }
            }
            if next.len() > IMPLANT_SETS {
                let reason = format!("active layer {} is under more than {IMPLANT_SETS} different sets of implants", layer.0);
                return Err(Refusal::unsupported(WHAT, reason));
            }
            *pieces = next;
        }
        let count: usize = parts.iter().flat_map(|part| &part.pieces).map(|region| region.rectangles().len()).sum();
        if count > limits.diffusion {
            return Err(too_many(count, limits.diffusion, "outside gates, divided at the edges of implants"));
        }
    }
    Ok(Divided { whole, gates, diffusions: parts.into_iter().map(Diffusion::new).collect::<Result<_>>()? })
}

/// One active layer before its pieces are numbered.
struct Part {
    layer: LayerId,
    /// The active under the gates.
    channels: Region,
    /// All of the diffusion outside the gates, if `pieces` are divided at the edges of implants.
    conductors: Option<Region>,
    /// Regions that together are the diffusion outside the gates. Each is under one set of implants if they are divided.
    pieces: Vec<Region>,
}

impl Divided {
    /// Find out what covers each channel and each piece. Every implant, well and marker layer is read,
    /// used and dropped in turn, so only one of them is in memory.
    pub(super) fn cover(&mut self, database: &Database, view: ViewId, roles: &Roles<'_>, room: &mut Room) -> Result<()> {
        // What `layer` does on the active layer `over`.
        let both = |layer: LayerId, over: LayerId, result| on(format_args!("layer {} over active layer {}", layer.0, over.0), result);
        for (layer, gate) in &self.gates {
            for diffusion in &mut self.diffusions {
                both(*layer, diffusion.layer, diffusion.gates.add(*layer, gate, &diffusion.channels, room))?;
            }
        }
        for layer in roles.covers() {
            let geometry = on(format_args!("layer {}", layer.0), merged_layer(database, view, layer))?;
            for diffusion in &mut self.diffusions {
                both(layer, diffusion.layer, diffusion.channel_covers.add(layer, &geometry, &diffusion.channels, room))?;
                both(layer, diffusion.layer, diffusion.piece_covers.add(layer, &geometry, &diffusion.pieces, room))?;
            }
        }
        for (at, geometry) in self.whole.iter().enumerate() {
            let other = self.diffusions[at].layer;
            for diffusion in self.diffusions.iter_mut().filter(|diffusion| diffusion.layer != other) {
                let Diffusion { layer, channels, pieces, channel_meets, piece_meets, .. } = diffusion;
                for (islands, meets) in [(channels, channel_meets), (pieces, piece_meets)] {
                    let met = on(format_args!("active layer {} against active layer {}", other.0, layer.0), met_by(geometry, islands))?;
                    for (meets, met) in meets.iter_mut().zip(met) {
                        if met && meets.is_none() {
                            *meets = Some(other);
                        }
                    }
                }
            }
        }
        Ok(())
    }
}

/// Why a channel is no device, before the declarations are asked.
pub(super) enum Shape {
    NotRectangle,
    SeveralGates(Vec<LayerId>),
    Sides {
        full: u8,
        partial: u8,
    },
    /// `beside` has every piece of diffusion along the two ends of the channel, which is one at each unless an implant ends
    /// there.
    Good {
        gate: LayerId,
        channel: Channel,
        beside: Vec<usize>,
    },
}

impl Diffusion {
    fn new(part: Part) -> Result<Self> {
        let Part { layer, channels, conductors, pieces } = part;
        let (channels, pieces) = (Islands::new(vec![channels])?, Islands::new(pieces)?);
        let conductors = match conductors {
            None => (0..pieces.len()).collect(),
            Some(conductors) => {
                let conductors = Islands::new(vec![conductors])?;
                let conductor_of = |piece: usize| {
                    let corner = pieces.rectangles_of(piece).first().map(|rect| rect.min);
                    let conductor = corner.map(|corner| conductors.at(corner)).transpose()?.flatten();
                    conductor.ok_or_else(|| Refusal::invalid(WHAT, format!("a piece of layer {} is not on the layer", layer.0)))
                };
                (0..pieces.len()).map(conductor_of).collect::<Result<_>>()?
            }
        };
        let mut sides = vec![<[Side; 4]>::default(); channels.len()];
        let mut beside_channel = vec![false; pieces.len()];
        for (piece, beside) in beside_channel.iter_mut().enumerate() {
            for rect in pieces.rectangles_of(piece) {
                for (channel, under_gate) in channels.meeting(rect)? {
                    let Some((side, length)) = contact(under_gate, rect) else {
                        continue;
                    };
                    *beside = true;
                    // The sides of a channel with several rectangles are not used.
                    let side = &mut sides[channel][side];
                    side.length = side.length.saturating_add(length);
                    if side.pieces.last() != Some(&piece) {
                        side.pieces.push(piece);
                    }
                }
            }
        }
        Ok(Self {
            layer,
            conductors,
            sides,
            beside_channel,
            gates: Covers::new(&channels),
            channel_covers: Covers::new(&channels),
            piece_covers: Covers::new(&pieces),
            channel_meets: vec![None; channels.len()],
            piece_meets: vec![None; pieces.len()],
            channels,
            pieces,
        })
    }

    pub(super) fn channel_count(&self) -> usize {
        self.channels.len()
    }

    /// The box around a channel.
    pub(super) fn channel_bounds(&self, channel: usize) -> Rect {
        self.channels.bounds(channel)
    }

    pub(super) fn shape(&self, channel: usize) -> Shape {
        let &[area] = self.channels.rectangles_of(channel) else {
            return Shape::NotRectangle;
        };
        // Every place in the channel is under some gate, so a single layer covers all of it.
        let Cover { whole, part } = self.gates.of(channel);
        let gate = match (&whole[..], &part[..]) {
            (&[gate], []) => gate,
            _ => {
                let mut gates: Vec<_> = whole.iter().chain(part).copied().collect();
                gates.sort_unstable();
                return Shape::SeveralGates(gates);
            }
        };
        let sides = &self.sides[channel];
        let (across_x, across_y) = (area.max.x.abs_diff(area.min.x), area.max.y.abs_diff(area.min.y));
        let is_full = |side: usize| sides[side].length == if side < BOTTOM { across_y } else { across_x };
        let is_open = |side: usize| sides[side].length == 0;
        for (low, high, others, width, length) in [(LEFT, RIGHT, [BOTTOM, TOP], across_y, across_x), (BOTTOM, TOP, [LEFT, RIGHT], across_x, across_y)]
        {
            if is_full(low)
                && is_full(high)
                && others.into_iter().all(is_open)
                && let (Some(&from), Some(&to)) = (sides[low].pieces.first(), sides[high].pieces.first())
            {
                let beside = sides[low].pieces.iter().chain(&sides[high].pieces).copied().collect();
                return Shape::Good { gate, channel: Channel { area, width, length, ends: [from, to] }, beside };
            }
        }
        let count = |test: &dyn Fn(usize) -> bool| (LEFT..=TOP).filter(|&side| test(side)).map(|_| 1).sum();
        Shape::Sides { full: count(&is_full), partial: count(&|side| !is_full(side) && !is_open(side)) }
    }

    /// Another active layer that the channel or a piece beside it meets.
    pub(super) fn meets(&self, channel: usize, beside: &[usize]) -> Option<LayerId> {
        beside.iter().map(|&piece| self.piece_meets[piece]).chain([self.channel_meets[channel]]).flatten().min()
    }

    /// The layers over the channel with its source and drain. One that covers all of the channel and
    /// nothing of the source covers a part.
    pub(super) fn cover(&self, channel: usize, beside: &[usize]) -> Cover {
        let parts: Vec<_> = beside.iter().map(|&piece| self.piece_covers.of(piece)).chain([self.channel_covers.of(channel)]).collect();
        let mut layers: Vec<_> = parts.iter().flat_map(|cover| cover.whole.iter().chain(&cover.part)).copied().collect();
        layers.sort_unstable();
        layers.dedup();
        // The lists are in ID order, and a technology can have thousands of layers.
        let (whole, part) = layers.into_iter().partition(|layer| parts.iter().all(|cover| cover.whole.binary_search(layer).is_ok()));
        Cover { whole, part }
    }

    pub(super) fn piece_cover(&self, piece: usize) -> &Cover {
        self.piece_covers.of(piece)
    }

    /// The pieces that share an edge of positive length with this one.
    pub(super) fn abutting(&self, piece: usize) -> Result<BTreeSet<usize>> {
        let mut found = BTreeSet::new();
        for rect in self.pieces.rectangles_of(piece) {
            let others = self.pieces.meeting(rect)?.filter(|(other, _)| *other != piece);
            found.extend(others.filter(|(_, beside)| contact(rect, beside).is_some()).map(|(other, _)| other));
        }
        Ok(found)
    }

    /// Whether a square with this side fits into a piece.
    ///
    /// At twice the size, shrinking by one less than the side leaves area exactly if it does: a square of just that side
    /// becomes one of 2 nm, and one that is smaller by 1 nm becomes a line, which has no area.
    pub(super) fn holds_square(&self, piece: usize, side: Coord) -> Result<bool> {
        let rectangles = self.pieces.rectangles_of(piece);
        let bounds = self.pieces.bounds(piece);
        let fits = |rect: &Rect| rect.max.x.abs_diff(rect.min.x).min(rect.max.y.abs_diff(rect.min.y)) >= side.unsigned_abs();
        if rectangles.iter().any(fits) {
            return Ok(true);
        }
        if !fits(&bounds) {
            return Ok(false);
        }
        let moved = |at: Coord, from: Coord| at.checked_sub(from)?.checked_mul(2);
        let doubled = |at: Point| Some(Point { x: moved(at.x, bounds.min.x)?, y: moved(at.y, bounds.min.y)? });
        let doubled = rectangles.iter().map(|rect| Some(Rect { min: doubled(rect.min)?, max: doubled(rect.max)? }));
        let doubled = doubled.collect::<Option<Vec<_>>>().ok_or_else(|| Refusal::overflow(WHAT))?;
        Ok(!size(&Region::from_rectangles(doubled)?, 1 - side, CornerStyle::Square)?.is_empty())
    }
}

/// The side of `channel` that `diffusion` lies against, and along how much of it. The two share no area.
fn contact(channel: &Rect, diffusion: &Rect) -> Option<(usize, u64)> {
    let shared = |a: (i64, i64), b: (i64, i64)| {
        let (from, to) = (a.0.max(b.0), a.1.min(b.1));
        (from < to).then(|| to.abs_diff(from))
    };
    let along_y = || shared((channel.min.y, channel.max.y), (diffusion.min.y, diffusion.max.y));
    let along_x = || shared((channel.min.x, channel.max.x), (diffusion.min.x, diffusion.max.x));
    if diffusion.max.x == channel.min.x {
        along_y().map(|length| (LEFT, length))
    } else if diffusion.min.x == channel.max.x {
        along_y().map(|length| (RIGHT, length))
    } else if diffusion.max.y == channel.min.y {
        along_x().map(|length| (BOTTOM, length))
    } else if diffusion.min.y == channel.max.y {
        along_x().map(|length| (TOP, length))
    } else {
        None
    }
}
