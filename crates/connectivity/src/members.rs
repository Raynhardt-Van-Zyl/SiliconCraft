//! The net of a placed shape, and the geometry of a net.

use std::cmp::Ordering;
use std::collections::BTreeMap;
use std::ops::Range;

use siliconcraft_geometry::{Rect, Region};
use siliconcraft_pdk::LayerId;

use crate::graph::{Dangling, Node};
use crate::{Connectivity, PlacedShape, Refusal, Result};

/// The most rectangles that merging one net may be able to give ([`most_merged`]), which keeps the merged
/// regions below 512 MiB.
const MAX_MERGED: u128 = 1 << 24;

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
    /// conduct, for a rectangle without area, and for a conductor in [`Self::covered`].
    ///
    /// This is a binary search that copies nothing: at most 22 path comparisons in the largest
    /// result, and as many again for a rectangle without area or a refused shape. It takes up to
    /// three times as many in a result of [`extract_separated`](crate::extract_separated). An
    /// occurrence that the extraction did not place is refused, and so are a label, a pin on a layer
    /// that belongs to a conductor and a shape on a layer that takes no part. For a label, ask
    /// [`Self::net_at`] about its anchor on its [target](crate::PlacedLabel::target).
    ///
    /// A shape that a separation cut into parts on several nets has no one net. It is refused with
    /// the net numbers. [`Self::net_on_square`] tells its parts apart.
    pub fn net_of(&self, shape: &PlacedShape) -> Result<Option<usize>> {
        const WHAT: &str = "connectivity::Connectivity::net_of";
        let nets = self.nets_with_parts(WHAT, shape)?;
        match nets[..] {
            [] => Ok(None),
            [net] => Ok(Some(net)),
            _ => {
                const NAMED: usize = 8;
                let named: Vec<_> = nets.iter().take(NAMED).map(ToString::to_string).collect();
                let more = if nets.len() > NAMED { format!(" and {} more", nets.len() - NAMED) } else { String::new() };
                let PlacedShape { shape, layer, .. } = shape;
                let reason = format!("shape {} on layer {} was cut into parts on {} nets: {}{more}", shape.0, layer.0, nets.len(), named.join(", "));
                Err(Refusal::unsupported(WHAT, reason))
            }
        }
    }

    /// Every net with a part of the placed conductor or cut, in ascending order. Unlike [`Self::net_of`], this
    /// answers for a shape that a separation cut: diffusion under a gate is on the nets of its source and its drain.
    /// Empty where [`Self::net_of`] gives `None`. The other refusals are the same.
    pub fn nets_of(&self, shape: &PlacedShape) -> Result<Vec<usize>> {
        self.nets_with_parts("connectivity::Connectivity::nets_of", shape)
    }

    fn nets_with_parts(&self, what: &'static str, shape: &PlacedShape) -> Result<Vec<usize>> {
        let mut nets: Vec<_> = self.find(what, shape)?.filter_map(|node| self.members.net_of[node]).collect();
        nets.sort_unstable();
        nets.dedup();
        Ok(nets)
    }

    /// The rectangles that a placed conductor or cut divides into, in the extracted view's
    /// coordinates. Their interiors are disjoint. Empty for a rectangle without area and for a
    /// conductor in [`Self::covered`]. A shape that a separation cut has those of all its parts.
    ///
    /// Costs the same as [`Self::net_of`] and refuses a shape that the extraction did not place.
    pub fn rectangles_of(&self, shape: &PlacedShape) -> Result<&[Rect]> {
        let nodes = self.find("connectivity::Connectivity::rectangles_of", shape)?;
        // The parts of one shape follow each other.
        Ok(self.graph.pieces_of_all(nodes))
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
    /// Merged wires that cross can take far more rectangles than the wires did. They never take more than
    /// there are when each of [`Self::net_rectangles`] is cut at every height at which a rectangle of the
    /// net on the same layer starts or ends. If that is more than 2^24, the net is refused before any of
    /// it is merged, although the merged geometry is often far smaller.
    pub fn net_regions(&self, net: usize) -> Result<BTreeMap<LayerId, Region>> {
        const WHAT: &str = "connectivity::Connectivity::net_regions";
        let layers = self.rectangles_on(WHAT, net)?;
        let most: u128 = layers.values().map(|rectangles| most_merged(rectangles)).sum();
        if most > MAX_MERGED {
            let reason = format!(
                "merging net {net} could give up to {most} rectangles, more than the limit of {MAX_MERGED}. \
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

    /// The nodes of the graph with this path, ID and layer: one for each part. There is none for a
    /// rectangle without area and for a covered conductor.
    fn find(&self, what: &'static str, shape: &PlacedShape) -> Result<Range<Node>> {
        let (mut start, mut end) = (0, self.members.net_of.len());
        while start < end {
            let middle = start + (end - start) / 2;
            match self.placed(middle).cmp(shape) {
                Ordering::Less => start = middle + 1,
                Ordering::Equal if self.separations.is_empty() => return Ok(middle..middle + 1),
                Ordering::Equal => {
                    let first = self.first_not(start..middle, |placed| placed < shape);
                    return Ok(first..self.first_not(middle + 1..end, |placed| placed == shape));
                }
                Ordering::Greater => end = middle,
            }
        }
        if self.without_area.binary_search(shape).is_ok() || self.covered.binary_search(shape).is_ok() {
            return Ok(0..0);
        }
        let PlacedShape { path, shape, layer } = shape;
        let reason = format!("no conductor or cut with ID {} on layer {} was extracted at the path {path:?}", shape.0, layer.0);
        Err(Refusal::invalid(what, reason))
    }

    /// The first of these nodes whose shape does not satisfy the condition, or their end. The shapes
    /// that satisfy it come first.
    fn first_not(&self, nodes: Range<Node>, condition: impl Fn(&PlacedShape) -> bool) -> Node {
        let (mut start, mut end) = (nodes.start, nodes.end);
        while start < end {
            let middle = start + (end - start) / 2;
            if condition(self.placed(middle)) { start = middle + 1 } else { end = middle }
        }
        start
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
fn most_merged(rectangles: &[Rect]) -> u128 {
    let mut heights: Vec<_> = rectangles.iter().flat_map(|rect| [rect.min.y, rect.max.y]).collect();
    heights.sort_unstable();
    heights.dedup();
    let below = |y| heights.partition_point(|&height| height < y);
    rectangles.iter().map(|rect| (below(rect.max.y) - below(rect.min.y)) as u128).sum()
}
