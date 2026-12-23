//! Channels and the diffusion around them: their shapes, their neighbours and the layers over them.

use siliconcraft_database::{Database, ViewId};
use siliconcraft_geometry::{Rect, Region, difference, intersection, union};
use siliconcraft_layout::merged_layer;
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

/// The diffusion along one side of a channel.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
struct Side {
    /// How much of the side has diffusion against it.
    length: u64,
    /// A piece of diffusion on this side. Diffusion along a whole side is one piece, because its unit
    /// squares next to the side share edges.
    piece: Option<usize>,
}

/// One active layer over the whole placed hierarchy.
pub(super) struct Diffusion {
    pub(super) layer: LayerId,
    /// The connected pieces under a gate.
    channels: Islands,
    /// The connected pieces outside every gate.
    pub(super) pieces: Islands,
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

/// The merged active layers, divided by the gates.
pub(super) struct Divided {
    /// Each active layer with all of its area, kept only if there are several.
    whole: Vec<Region>,
    gates: Vec<(LayerId, Region)>,
    pub(super) diffusions: Vec<Diffusion>,
}

/// Divide every active layer into channels and the diffusion between them. The rectangles are counted
/// before they are indexed.
pub(super) fn divide(database: &Database, view: ViewId, roles: &Roles<'_>, limits: Limits) -> Result<Divided> {
    let read = |layer: LayerId| on(format_args!("layer {}", layer.0), merged_layer(database, view, layer));
    let gates = roles.gates().into_iter().map(|gate| Ok((gate, read(gate)?))).collect::<Result<Vec<_>>>()?;
    let mut all = Region::default();
    for (_, gate) in &gates {
        all = on(format_args!("all gate layers together"), union(&all, gate))?;
    }
    let actives = roles.actives();
    let (mut whole, mut parts) = (Vec::new(), Vec::new());
    let (mut channels, mut diffusion) = (0, 0);
    for &layer in &actives {
        let active = read(layer)?;
        let part = (
            on(format_args!("active layer {} under the gates", layer.0), intersection(&active, &all))?,
            on(format_args!("active layer {} outside the gates", layer.0), difference(&active, &all))?,
        );
        channels += part.0.rectangles().len();
        diffusion += part.1.rectangles().len();
        parts.push(part);
        if actives.len() > 1 {
            whole.push(active);
        }
    }
    for (count, limit, place) in [(channels, limits.channels, "under gates"), (diffusion, limits.diffusion, "outside gates")] {
        if count > limit {
            let reason = format!("the merged active has {count} rectangles {place}, more than the limit of {limit}");
            return Err(Refusal::unsupported(WHAT, reason));
        }
    }
    let diffusions =
        actives.into_iter().zip(parts).map(|(layer, (channels, pieces))| Diffusion::new(layer, channels, pieces)).collect::<Result<_>>()?;
    Ok(Divided { whole, gates, diffusions })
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
    Sides { full: u8, partial: u8 },
    Good { gate: LayerId, channel: Channel },
}

impl Diffusion {
    fn new(layer: LayerId, channels: Region, pieces: Region) -> Result<Self> {
        let (channels, pieces) = (Islands::new(channels)?, Islands::new(pieces)?);
        let mut sides = vec![[Side::default(); 4]; channels.len()];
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
                    *side = Side { length: side.length.saturating_add(length), piece: Some(piece) };
                }
            }
        }
        Ok(Self {
            layer,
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
                && let (Some(from), Some(to)) = (sides[low].piece, sides[high].piece)
            {
                return Shape::Good { gate, channel: Channel { area, width, length, ends: [from, to] } };
            }
        }
        let count = |test: &dyn Fn(usize) -> bool| (LEFT..=TOP).filter(|&side| test(side)).map(|_| 1).sum();
        Shape::Sides { full: count(&is_full), partial: count(&|side| !is_full(side) && !is_open(side)) }
    }

    /// Another active layer that the channel or its source or drain meets.
    pub(super) fn meets(&self, channel: usize, ends: [usize; 2]) -> Option<LayerId> {
        [self.channel_meets[channel], self.piece_meets[ends[0]], self.piece_meets[ends[1]]].into_iter().flatten().min()
    }

    /// The layers over the channel with its source and drain. One that covers all of the channel and
    /// nothing of the source covers a part.
    pub(super) fn cover(&self, channel: usize, ends: [usize; 2]) -> Cover {
        let parts = [self.channel_covers.of(channel), self.piece_covers.of(ends[0]), self.piece_covers.of(ends[1])];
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
