//! Wells, the substrate and their taps.

use std::collections::{BTreeMap, BTreeSet};

use siliconcraft_database::{Database, ViewId};
use siliconcraft_geometry::{Point, Rect, Region, intersection};
use siliconcraft_layout::merged_layer;
use siliconcraft_pdk::LayerId;

use super::islands::{Islands, STEPS, moved};
use super::roles::Roles;
use super::{Limits, Place, WHAT, on};
use crate::{Refusal, Result};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BodyKind {
    /// The silicon outside every well, which is p-type. There is one for the whole view.
    Substrate,
    /// A connected piece of the merged layer.
    Well(LayerId),
}

/// The silicon that a transistor's bulk is connected to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Body {
    pub kind: BodyKind,
    /// The box around the well. `None` for the substrate, which has no outline.
    pub place: Option<Rect>,
    /// The name of the bulk's net in the netlist. If the taps do not decide it, this is a net of the body's
    /// own: `_substrate`, or `_well<layer>_<x>_<y>` after the lower left corner of its first rectangle.
    pub net: String,
    /// The names of the different nets that its connected taps are on.
    pub tap_nets: Vec<String>,
    /// How many connected taps it has. Diffusion that nothing connects to is no tap.
    pub taps: usize,
    /// How many of the extracted transistors are in it.
    pub devices: usize,
}

/// A body before its nets have names.
pub(super) struct Silicon {
    pub(super) kind: BodyKind,
    pub(super) place: Option<Rect>,
    /// The lower left corner of its first rectangle.
    pub(super) corner: Point,
    /// The nets of its taps, each with the place of the first one.
    pub(super) taps: BTreeMap<usize, Place>,
    pub(super) tap_count: usize,
    pub(super) devices: usize,
}

impl Silicon {
    /// The net that all its taps are on.
    pub(super) fn net(&self) -> Option<usize> {
        self.taps.keys().next().copied().filter(|_| self.taps.len() == 1)
    }

    pub(super) fn add_tap(&mut self, net: usize, place: Place) {
        self.taps.entry(net).or_insert(place);
        self.tap_count += 1;
    }
}

struct Well {
    layer: LayerId,
    n_type: bool,
    region: Region,
    islands: Islands,
    /// The position of its first island among the bodies.
    first: usize,
}

pub(super) struct Wells {
    wells: Vec<Well>,
    /// The substrate, then the islands of each well layer.
    pub(super) bodies: Vec<Silicon>,
}

impl Wells {
    pub(super) fn read(database: &Database, view: ViewId, roles: &Roles<'_>, limits: Limits) -> Result<Self> {
        let read = |layer: LayerId| on(format_args!("layer {}", layer.0), merged_layer(database, view, layer));
        let regions = roles.wells().into_iter().map(|(layer, n_type)| Ok((layer, n_type, read(layer)?)));
        let regions = regions.collect::<Result<Vec<_>>>()?;
        let count: usize = regions.iter().map(|(.., region)| region.rectangles().len()).sum();
        if count > limits.wells {
            let reason = format!("the merged wells have {count} rectangles, more than the limit of {}", limits.wells);
            return Err(Refusal::unsupported(WHAT, reason));
        }
        let silicon = |kind, place, corner| Silicon { kind, place, corner, taps: BTreeMap::new(), tap_count: 0, devices: 0 };
        let mut bodies = vec![silicon(BodyKind::Substrate, None, Point::default())];
        let mut wells = Vec::new();
        for (layer, n_type, region) in regions {
            let (islands, first) = (Islands::new(vec![region.clone()])?, bodies.len());
            for island in 0..islands.len() {
                let corner = islands.rectangles_of(island).first().map_or_else(Point::default, |rect| rect.min);
                bodies.push(silicon(BodyKind::Well(layer), Some(islands.bounds(island)), corner));
            }
            wells.push(Well { layer, n_type, region, islands, first });
        }
        Ok(Self { wells, bodies })
    }

    /// The body with the well of `layer` on the unit square at `corner`. Without a layer, the substrate.
    pub(super) fn body_at(&self, layer: Option<LayerId>, corner: Point) -> Result<usize> {
        let Some(layer) = layer else {
            return Ok(0);
        };
        let well = self.wells.iter().find(|well| well.layer == layer);
        let island = well.map(|well| Ok::<_, Refusal>(well.islands.at(corner)?.map(|island| well.first + island))).transpose()?.flatten();
        // The caller has found the layer over the whole piece that the square is in.
        island.ok_or_else(|| Refusal::invalid(WHAT, format!("no well on layer {} covers {corner:?}", layer.0)))
    }

    /// The groups of bodies that are one piece of silicon: the substrate with all p-type wells, and n-type
    /// wells of different layers that overlap or share an edge.
    pub(super) fn joined(&self) -> Result<Vec<Vec<usize>>> {
        let mut group: Vec<usize> = (0..self.bodies.len()).collect();
        for well in self.wells.iter().filter(|well| !well.n_type) {
            group[well.first..well.first + well.islands.len()].fill(0);
        }
        let n_wells: Vec<_> = self.wells.iter().filter(|well| well.n_type).collect();
        for (at, one) in n_wells.iter().enumerate() {
            for other in &n_wells[at + 1..] {
                for step in [Point::default()].into_iter().chain(STEPS) {
                    let shared = moved(&other.region, step).and_then(|other| intersection(&one.region, &other));
                    let shared = on(format_args!("well layer {} against well layer {}", one.layer.0, other.layer.0), shared)?;
                    for rect in shared.rectangles() {
                        // Both squares are in their layers, so the way back does not leave the range.
                        let back = Point { x: rect.min.x.saturating_sub(step.x), y: rect.min.y.saturating_sub(step.y) };
                        if let (Some(a), Some(b)) = (one.islands.at(rect.min)?, other.islands.at(back)?) {
                            join(&mut group, one.first + a, other.first + b);
                        }
                    }
                }
            }
        }
        let mut groups: BTreeMap<usize, Vec<usize>> = BTreeMap::new();
        for body in 0..group.len() {
            groups.entry(first_of(&mut group, body)).or_default().push(body);
        }
        Ok(groups.into_values().filter(|bodies| bodies.len() > 1).collect())
    }

    /// The bodies of each group whose taps are each on one net, if those nets differ.
    pub(super) fn not_isolated(&self) -> Result<Vec<(Vec<usize>, BTreeSet<usize>)>> {
        let decided = |bodies: Vec<usize>| {
            let bodies: Vec<_> = bodies.into_iter().filter(|&body| self.bodies[body].net().is_some()).collect();
            let nets: BTreeSet<_> = bodies.iter().filter_map(|&body| self.bodies[body].net()).collect();
            (bodies, nets)
        };
        Ok(self.joined()?.into_iter().map(decided).filter(|(_, nets)| nets.len() > 1).collect())
    }
}

/// The body that stands for a group. The way to it is halved each time, which keeps later ones short.
fn first_of(group: &mut [usize], mut body: usize) -> usize {
    while group[body] != body {
        group[body] = group[group[body]];
        body = group[body];
    }
    body
}

fn join(group: &mut [usize], a: usize, b: usize) {
    let (a, b) = (first_of(group, a), first_of(group, b));
    group[a.max(b)] = a.min(b);
}
