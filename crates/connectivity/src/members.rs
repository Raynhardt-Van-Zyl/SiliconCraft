//! The net of a placed shape, and the geometry of a net.

use std::cmp::Ordering;
use std::collections::BTreeMap;

use siliconcraft_geometry::{Rect, Region};
use siliconcraft_pdk::LayerId;

use crate::graph::{Dangling, Node};
use crate::{Connectivity, PlacedShape, Refusal, Result};

/// The most visits of a net that one call may merge ([`merge_visits`]). The merged regions cannot have
/// more rectangles than that, which keeps them below 512 MiB.
const MAX_MERGE_VISITS: u128 = 1 << 24;

/// Which shapes of the graph are on which net, in both directions.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Members {
    /// The net of each shape. A dangling cut may have none.
    pub(crate) net_of: Vec<Option<usize>>,
    /// The position of each shape among the shapes of its net. For a cut on no net, its position
    /// among the dangling cuts.
    position: Vec<usize>,
    /// The shapes of all nets, one net after the other and ascending in each.
    nodes: Vec<Node>,
    /// Where each net starts in `nodes`, and the end of the last.
    starts: Vec<usize>,
}

impl Members {
    pub(crate) fn new(net_of: Vec<Option<usize>>, count: usize, dangling: &[Dangling]) -> Self {
        let mut sizes = vec![0; count];
        let mut position = vec![0; net_of.len()];
        for (index, cut) in dangling.iter().enumerate() {
            position[cut.node] = index;
        }
        for (node, net) in net_of.iter().enumerate() {
            if let Some(net) = *net {
                position[node] = sizes[net];
                sizes[net] += 1;
            }
        }
        let mut starts = vec![0; count + 1];
        for (net, size) in sizes.iter().enumerate() {
            starts[net + 1] = starts[net] + size;
        }
        let mut nodes = vec![0; starts[count]];
        for (node, net) in net_of.iter().enumerate() {
            if let Some(net) = *net {
                nodes[starts[net] + position[node]] = node;
            }
        }
        Self { net_of, position, nodes, starts }
    }
}

impl Connectivity {
    /// The net of a placed conductor or cut. `None` for a cut that joins nothing and does not
    /// conduct, and for a rectangle without area.
    ///
    /// This is a binary search that copies nothing: at most 22 path comparisons in the largest
    /// result, and as many again for a rectangle without area or a refused shape. An occurrence that
    /// the extraction did not place is refused, and so are a label and a shape on a layer that takes
    /// no part. For a label, ask [`Self::net_at`] about its anchor.
    pub fn net_of(&self, shape: &PlacedShape) -> Result<Option<usize>> {
        Ok(self.find("connectivity::Connectivity::net_of", shape)?.and_then(|node| self.members.net_of[node]))
    }

    /// The rectangles that a placed conductor or cut divides into, in the extracted view's
    /// coordinates. Their interiors are disjoint. Empty for a rectangle without area.
    ///
    /// Costs the same as [`Self::net_of`] and refuses the same shapes.
    pub fn rectangles_of(&self, shape: &PlacedShape) -> Result<&[Rect]> {
        Ok(self.find("connectivity::Connectivity::rectangles_of", shape)?.map_or(&[], |node| self.graph.pieces_of(node)))
    }

    /// The rectangles of a net on each layer it uses, cuts included, in the extracted view's
    /// coordinates.
    ///
    /// They are the [`Self::rectangles_of`] each shape in turn, so rectangles of different shapes
    /// can overlap or coincide. The call copies the rectangles of this net and reads no other.
    pub fn net_rectangles(&self, net: usize) -> Result<BTreeMap<LayerId, Vec<Rect>>> {
        self.rectangles_on("connectivity::Connectivity::net_rectangles", net)
    }

    /// The merged geometry of a net on each layer it uses, cuts included, in the extracted view's
    /// coordinates. Abutting cuts merge as well, so count cuts in the net's shapes instead.
    ///
    /// Merged wires that cross can take far more rectangles than the wires did. The limit on that counts
    /// a visit to each rectangle of [`Self::net_rectangles`] for every height between its bottom and its
    /// top at which a rectangle of the net on the same layer starts or ends. The merged geometry never
    /// has more rectangles than this, and often far fewer. A net with more than 2^24 visits is refused
    /// before any of it is merged.
    pub fn net_regions(&self, net: usize) -> Result<BTreeMap<LayerId, Region>> {
        const WHAT: &str = "connectivity::Connectivity::net_regions";
        let layers = self.rectangles_on(WHAT, net)?;
        let visits: u128 = layers.values().map(|rectangles| merge_visits(rectangles)).sum();
        if visits > MAX_MERGE_VISITS {
            let reason = format!(
                "merging net {net} takes {visits} visits to its rectangles, more than the limit of {MAX_MERGE_VISITS}. \
                 Its unmerged rectangles are available"
            );
            return Err(Refusal::unsupported(WHAT, reason));
        }
        layers.into_iter().map(|(layer, rectangles)| Ok((layer, Region::from_rectangles(rectangles)?))).collect()
    }

    fn rectangles_on(&self, what: &'static str, net: usize) -> Result<BTreeMap<LayerId, Vec<Rect>>> {
        let Some(extracted) = self.nets.get(net) else {
            return Err(Refusal::invalid(what, format!("there is no net {net}: the view has {}, numbered from 0", self.nets.len())));
        };
        let Members { nodes, starts, .. } = &self.members;
        let nodes = &nodes[starts[net]..starts[net + 1]];
        let mut layers: BTreeMap<_, Vec<_>> = BTreeMap::new();
        for (&node, shape) in nodes.iter().zip(&extracted.shapes) {
            layers.entry(shape.layer).or_default().extend_from_slice(self.graph.pieces_of(node));
        }
        Ok(layers)
    }

    /// The shape in the graph with this path, ID and layer. `None` for a rectangle without area.
    fn find(&self, what: &'static str, shape: &PlacedShape) -> Result<Option<Node>> {
        let (mut start, mut end) = (0, self.members.net_of.len());
        while start < end {
            let middle = start + (end - start) / 2;
            match self.placed(middle).cmp(shape) {
                Ordering::Less => start = middle + 1,
                Ordering::Equal => return Ok(Some(middle)),
                Ordering::Greater => end = middle,
            }
        }
        if self.without_area.binary_search(shape).is_ok() {
            return Ok(None);
        }
        let PlacedShape { path, shape, layer } = shape;
        let reason = format!("no conductor or cut with ID {} on layer {} was extracted at the path {path:?}", shape.0, layer.0);
        Err(Refusal::invalid(what, reason))
    }

    pub(crate) fn placed(&self, node: Node) -> &PlacedShape {
        let position = self.members.position[node];
        match self.members.net_of[node] {
            Some(net) => &self.nets[net].shapes[position],
            None => &self.dangling_cuts[position].cut,
        }
    }
}

/// How many rectangles there are if each is cut at every height at which one starts or ends. Merging
/// never gives more.
fn merge_visits(rectangles: &[Rect]) -> u128 {
    let mut heights: Vec<_> = rectangles.iter().flat_map(|rect| [rect.min.y, rect.max.y]).collect();
    heights.sort_unstable();
    heights.dedup();
    let below = |y| heights.partition_point(|&height| height < y);
    rectangles.iter().map(|rect| (below(rect.max.y) - below(rect.min.y)) as u128).sum()
}
