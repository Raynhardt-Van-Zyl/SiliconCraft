//! The contact graph of the placed shapes: tracing nets, looking up points and joining labels.

use std::collections::BTreeMap;
use std::ops::Range;

use siliconcraft_geometry::{Point, Rect};
use siliconcraft_pdk::LayerId;

use crate::expand::Placed;
use crate::layers::Layer;
use crate::tree::{Tree, connect, covers_beside, meet, overlap};

/// An index into the placed shapes, which are in path and shape order. A shape that a separation cut
/// has one for each part, one after the other.
pub(crate) type Node = usize;

/// The rectangles that can touch a conductor, by conducting layer.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
struct Sheets {
    /// The conductors on the layer. Every conducting layer has an entry.
    conductors: BTreeMap<LayerId, Tree>,
    /// The cuts that join the layer to another one.
    cuts: BTreeMap<LayerId, Tree>,
}

/// The placed conductors and cuts, and what each cut joins. Touching shapes are found on demand,
/// because dense artwork can have far more touching pairs than shapes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Graph {
    layers: Vec<LayerId>,
    pieces: Vec<Rect>,
    starts: Vec<usize>,
    /// For each shape, the entry of `joins` with the layers it joins as a cut.
    join: Vec<usize>,
    joins: Vec<Vec<LayerId>>,
    sheets: Sheets,
}

/// A cut that does not join every layer it covers a conductor on, or covers none.
pub(crate) struct Dangling {
    pub(crate) node: Node,
    pub(crate) lands_on: Vec<LayerId>,
    pub(crate) joins: Vec<LayerId>,
}

/// Where a label sits.
pub(crate) type Anchor = (LayerId, Point);

impl Graph {
    /// Index the placed shapes and work out what each cut joins.
    pub(crate) fn new(placed: &mut Placed, layers: &BTreeMap<LayerId, Layer>) -> (Self, Vec<Dangling>) {
        let mut graph = Self {
            layers: placed.shapes.iter().map(|shape| shape.layer).collect(),
            pieces: std::mem::take(&mut placed.pieces),
            starts: std::mem::take(&mut placed.starts),
            join: vec![0; placed.shapes.len()],
            joins: vec![Vec::new()],
            sheets: Sheets::default(),
        };
        let conducting = layers.iter().filter(|(_, layer)| layer.conducting);
        let mut conductors: BTreeMap<_, _> = conducting.map(|(&id, _)| (id, Vec::new())).collect();
        for (node, layer) in graph.layers.iter().enumerate() {
            if let Some(items) = conductors.get_mut(layer) {
                items.extend(graph.pieces_of(node).iter().map(|&piece| (piece, node)));
            }
        }
        graph.sheets.conductors = conductors.into_iter().map(|(layer, items)| (layer, Tree::new(items))).collect();

        let mut dangling = Vec::new();
        let mut cuts: BTreeMap<LayerId, Vec<(Rect, Node)>> = BTreeMap::new();
        let mut known = BTreeMap::from([(Vec::new(), 0)]);
        for (node, id) in graph.layers.iter().enumerate() {
            let Some(layer) = layers.get(id).filter(|layer| layer.is_cut()) else {
                continue;
            };
            let covers = |id: &LayerId| {
                let conductors = graph.sheets.conductors.get(id);
                conductors.is_some_and(|tree| graph.pieces_of(node).iter().any(|cut| tree.find(|other| overlap(cut, other)).is_some()))
            };
            let lands_on: Vec<_> = layer.lands_on.iter().copied().filter(covers).collect();
            let joined = layer.joined(&lands_on);
            if joined.is_empty() || joined != lands_on {
                dangling.push(Dangling { node, lands_on, joins: joined.clone() });
            }
            if joined.is_empty() {
                continue;
            }
            for &layer in &joined {
                cuts.entry(layer).or_default().extend(graph.pieces_of(node).iter().map(|&piece| (piece, node)));
            }
            graph.join[node] = *known.entry(joined).or_insert_with_key(|joined| {
                graph.joins.push(joined.clone());
                graph.joins.len() - 1
            });
        }
        graph.sheets.cuts = cuts.into_iter().map(|(layer, items)| (layer, Tree::new(items))).collect();
        (graph, dangling)
    }

    pub(crate) fn pieces_of(&self, node: Node) -> &[Rect] {
        self.pieces_of_all(node..node + 1)
    }

    /// The rectangles of consecutive nodes.
    pub(crate) fn pieces_of_all(&self, nodes: Range<Node>) -> &[Rect] {
        &self.pieces[self.starts[nodes.start]..self.starts[nodes.end]]
    }

    /// The net of every shape, numbered in the order of their first shapes, and the number of
    /// nets. A cut that joins nothing and does not conduct has no net.
    pub(crate) fn trace(&self) -> (Vec<Option<usize>>, usize) {
        let mut sheets = self.sheets.clone();
        let mut nets = vec![None; self.layers.len()];
        let mut count = 0;
        let (mut pending, mut reached) = (Vec::new(), Vec::new());
        for first in 0..self.layers.len() {
            let on_a_net = self.sheets.conductors.contains_key(&self.layers[first]) || self.join[first] != 0;
            if nets[first].is_some() || !on_a_net {
                continue;
            }
            nets[first] = Some(count);
            pending.push(first);
            while let Some(node) = pending.pop() {
                self.take_touching(&mut sheets, node, &mut reached);
                for next in reached.drain(..) {
                    if nets[next].is_none() {
                        nets[next] = Some(count);
                        pending.push(next);
                    }
                }
            }
            count += 1;
        }
        (nets, count)
    }

    /// Take the remaining rectangles connected to a shape out of the sheets, and list the shapes
    /// they belong to. Every rectangle found is a real connection and is found only once, so a
    /// whole trace handles each rectangle once however many others it touches.
    fn take_touching(&self, sheets: &mut Sheets, node: Node, reached: &mut Vec<Node>) {
        let layer = self.layers[node];
        for piece in self.pieces_of(node) {
            if let Some(conductors) = sheets.conductors.get_mut(&layer) {
                conductors.take(|other| connect(piece, other), reached);
            }
            if let Some(cuts) = sheets.cuts.get_mut(&layer) {
                cuts.take(|cut| overlap(piece, cut), reached);
            }
            for layer in &self.joins[self.join[node]] {
                if let Some(conductors) = sheets.conductors.get_mut(layer) {
                    conductors.take(|other| overlap(piece, other), reached);
                }
            }
        }
    }

    pub(crate) fn conducts(&self, layer: LayerId) -> bool {
        self.sheets.conductors.contains_key(&layer)
    }

    /// The net with a conductor on the unit square whose lower left corner this is. Conductors that
    /// share a square connect, so there is at most one.
    pub(crate) fn net_on_square(&self, nets: &[Option<usize>], (layer, corner): Anchor) -> Option<usize> {
        let conductors = self.sheets.conductors.get(&layer)?;
        conductors.find(|rect| covers_beside(rect, corner, true, true)).and_then(|node| nets[node])
    }

    /// The nets with a conductor on the point, boundary included, in ascending order: at most two.
    ///
    /// Every conductor on the point covers one of the four quadrants around it, and conductors
    /// that cover the same quadrant or neighbouring ones connect. One shape per quadrant is
    /// enough, and only nets in opposite quadrants can differ.
    pub(crate) fn nets_at(&self, nets: &[Option<usize>], (layer, at): Anchor) -> Vec<usize> {
        let Some(conductors) = self.sheets.conductors.get(&layer) else {
            return Vec::new();
        };
        let quadrants = [(true, true), (false, true), (false, false), (true, false)];
        let on_point = quadrants.into_iter().filter_map(|(right, above)| conductors.find(|rect| covers_beside(rect, at, right, above)));
        let mut found: Vec<_> = on_point.filter_map(|node| nets[node]).collect();
        found.sort_unstable();
        found.dedup();
        found
    }
}

/// Searches for the shortest chains between labels, for a set of nets that are each searched once.
pub(crate) struct ChainSearch<'a> {
    graph: &'a Graph,
    /// The rectangles that no search has reached. Nets do not touch, so searches do not interact.
    sheets: Sheets,
    /// The shape before each reached one. A shape that starts a chain points to itself.
    previous: Vec<Option<Node>>,
}

impl<'a> ChainSearch<'a> {
    pub(crate) fn new(graph: &'a Graph) -> Self {
        Self { graph, sheets: graph.sheets.clone(), previous: vec![None; graph.layers.len()] }
    }

    /// The shortest chain of connected shapes from one under an anchor in `from` to one under an
    /// anchor in `to`, with the indices of the anchors at its two ends. Among equally short chains,
    /// the end has the lowest index, then the shape before it, and so on. The first anchor on it wins
    /// at the start shape and at the end shape.
    pub(crate) fn shortest(&mut self, from: &[Anchor], to: &[Anchor]) -> Option<(Vec<Node>, [usize; 2])> {
        let mut targets: BTreeMap<LayerId, Vec<(Rect, usize)>> = BTreeMap::new();
        for (index, &(layer, at)) in to.iter().enumerate() {
            targets.entry(layer).or_default().push((Rect { min: at, max: at }, index));
        }
        let mut targets: BTreeMap<_, _> = targets.into_iter().map(|(layer, items)| (layer, Tree::new(items))).collect();

        let mut reached = Vec::new();
        // For each shape in `reached` the anchor that reached it. The first one on a shape is the
        // first to reach it, because every rectangle under an anchor is taken by it or before it.
        let mut anchors = Vec::new();
        for (index, &(layer, at)) in from.iter().enumerate() {
            if let Some(conductors) = self.sheets.conductors.get_mut(&layer) {
                conductors.take(|rect| meet(rect, &Rect { min: at, max: at }), &mut reached);
                anchors.resize(reached.len(), index);
            }
        }
        let starts: Vec<(Node, usize)> = reached.iter().copied().zip(anchors).collect();
        // `None` stands for the start of the chain, before the first shape.
        let mut level = self.advance(None, &mut reached);
        while !level.is_empty() {
            // Shapes of one level are equally far from the start. In ascending order, the first
            // to reach a shape of the next level is its lowest neighbour.
            level.sort_unstable();
            for &node in &level {
                if let Some(end) = self.first_target(&mut targets, node) {
                    let chain = self.chain_to(node);
                    let &(_, start) = starts.iter().find(|(start, _)| chain.first() == Some(start))?;
                    return Some((chain, [start, end]));
                }
            }
            let mut next = Vec::new();
            for node in level {
                self.graph.take_touching(&mut self.sheets, node, &mut reached);
                next.extend(self.advance(Some(node), &mut reached));
            }
            level = next;
        }
        None
    }

    /// Record the shapes reached for the first time from `node`, and return them.
    fn advance(&mut self, node: Option<Node>, reached: &mut Vec<Node>) -> Vec<Node> {
        let mut fresh = Vec::new();
        for next in reached.drain(..) {
            if self.previous[next].is_none() {
                self.previous[next] = Some(node.unwrap_or(next));
                fresh.push(next);
            }
        }
        fresh
    }

    fn first_target(&self, targets: &mut BTreeMap<LayerId, Tree>, node: Node) -> Option<usize> {
        let targets = targets.get_mut(&self.graph.layers[node])?;
        let mut under = Vec::new();
        for piece in self.graph.pieces_of(node) {
            targets.take(|anchor| meet(piece, anchor), &mut under);
        }
        under.into_iter().min()
    }

    fn chain_to(&self, end: Node) -> Vec<Node> {
        let mut chain = vec![end];
        let mut node = end;
        while let Some(previous) = self.previous[node].filter(|&previous| previous != node) {
            chain.push(previous);
            node = previous;
        }
        chain.reverse();
        chain
    }
}
