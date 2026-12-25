//! The contact graph of the placed shapes: tracing nets, looking up points and joining labels.

use std::collections::BTreeMap;
use std::ops::Range;

use siliconcraft_geometry::{Point, Rect, Slab};
use siliconcraft_pdk::LayerId;

use crate::Result;
use crate::expand::Placed;
use crate::layers::Layer;
use crate::members::Members;
use crate::slopes::{Budget, Corners, Query, SlabTree, Slopes};
use crate::tree::{Tree, connect, covers_beside, meet, overlap};

/// An index into the placed shapes, which are in path and shape order. A shape that a separation cut
/// has one for each part, one after the other.
pub(crate) type Node = usize;

/// The pieces that can touch a conductor, by conducting layer.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
struct Sheets {
    /// The conductors on the layer. Every conducting layer has an entry.
    conductors: BTreeMap<LayerId, Tree>,
    /// The cuts that join the layer to another one.
    cuts: BTreeMap<LayerId, Tree>,
    /// The slabs of both with a sloped side. Only a layer that has one has an entry.
    sloped_conductors: BTreeMap<LayerId, SlabTree>,
    sloped_cuts: BTreeMap<LayerId, SlabTree>,
}

/// Index slabs by their numbers, for each layer that has any.
fn index_slabs(slopes: &Slopes, slabs: BTreeMap<LayerId, Vec<(usize, Node)>>) -> BTreeMap<LayerId, SlabTree> {
    slabs.into_iter().map(|(layer, items)| (layer, SlabTree::new(layer, slopes, items))).collect()
}

/// Whether a contact rule for slabs holds for a rectangle. If it does, it holds for every box around the rectangle.
fn with_rect<'a>(slab: &'a Slab, rule: fn(&Slab, &Slab) -> bool) -> impl Fn(&Rect) -> bool + 'a {
    move |rect| Slab::from_rect(rect).is_some_and(|other| rule(slab, &other))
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
    pub(crate) slopes: Slopes,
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
    pub(crate) fn new(placed: &mut Placed, layers: &BTreeMap<LayerId, Layer>, budget: &Budget) -> Result<(Self, Vec<Dangling>)> {
        let mut graph = Self {
            layers: placed.shapes.iter().map(|shape| shape.layer).collect(),
            pieces: std::mem::take(&mut placed.pieces),
            starts: std::mem::take(&mut placed.starts),
            join: vec![0; placed.shapes.len()],
            joins: vec![Vec::new()],
            slopes: std::mem::take(&mut placed.slopes),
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
        let mut sloped: BTreeMap<_, Vec<_>> = BTreeMap::new();
        for node in graph.slopes.nodes().filter(|&node| graph.conducts(graph.layers[node])) {
            sloped.entry(graph.layers[node]).or_default().extend(graph.slopes.numbered(node));
        }
        graph.sheets.sloped_conductors = index_slabs(&graph.slopes, sloped);

        let mut dangling = Vec::new();
        let mut cuts: BTreeMap<LayerId, Vec<(Rect, Node)>> = BTreeMap::new();
        let mut sloped: BTreeMap<_, Vec<_>> = BTreeMap::new();
        let mut known = BTreeMap::from([(Vec::new(), 0)]);
        for (node, id) in graph.layers.iter().enumerate() {
            let Some(layer) = layers.get(id).filter(|layer| layer.is_cut()) else {
                continue;
            };
            let mut lands_on = Vec::new();
            for &id in &layer.lands_on {
                if graph.covers_conductor(node, id, budget)? {
                    lands_on.push(id);
                }
            }
            let joined = layer.joined(&lands_on);
            if joined.is_empty() || joined != lands_on {
                dangling.push(Dangling { node, lands_on, joins: joined.clone() });
            }
            if joined.is_empty() {
                continue;
            }
            for &layer in &joined {
                cuts.entry(layer).or_default().extend(graph.pieces_of(node).iter().map(|&piece| (piece, node)));
                if !graph.slopes.slabs_of(node).is_empty() {
                    sloped.entry(layer).or_default().extend(graph.slopes.numbered(node));
                }
            }
            graph.join[node] = *known.entry(joined).or_insert_with_key(|joined| {
                graph.joins.push(joined.clone());
                graph.joins.len() - 1
            });
        }
        graph.sheets.cuts = cuts.into_iter().map(|(layer, items)| (layer, Tree::new(items))).collect();
        graph.sheets.sloped_cuts = index_slabs(&graph.slopes, sloped);
        Ok((graph, dangling))
    }

    /// Whether a cut covers positive area of a conductor on this layer.
    fn covers_conductor(&self, cut: Node, layer: LayerId, budget: &Budget) -> Result<bool> {
        let Some(conductors) = self.sheets.conductors.get(&layer) else {
            return Ok(false);
        };
        if self.pieces_of(cut).iter().any(|cut| conductors.find(|other| overlap(cut, other)).is_some()) {
            return Ok(true);
        }
        for slab in self.slopes.slabs_of(cut) {
            if budget.watch(layer, with_rect(slab, Slab::overlaps), |condition| conductors.find(condition))?.is_some() {
                return Ok(true);
            }
        }
        if let Some(sloped) = self.sheets.sloped_conductors.get(&layer) {
            for slab in self.pieces_of(cut).iter().filter_map(Slab::from_rect).chain(self.slopes.slabs_of(cut).iter().copied()) {
                if sloped.find(&self.slopes, budget, &Query::slab(&slab), |other, _| slab.overlaps(other))?.is_some() {
                    return Ok(true);
                }
            }
        }
        Ok(false)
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
    pub(crate) fn trace(&self, budget: &Budget) -> Result<(Vec<Option<usize>>, usize)> {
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
                self.take_touching(&mut sheets, node, budget, &mut reached)?;
                for next in reached.drain(..) {
                    if nets[next].is_none() {
                        nets[next] = Some(count);
                        pending.push(next);
                    }
                }
            }
            count += 1;
        }
        Ok((nets, count))
    }

    /// Take the remaining pieces connected to a shape out of the sheets, and list the shapes
    /// they belong to. Every piece found is a real connection and is found only once, so a
    /// whole trace handles each piece once however many others it touches.
    fn take_touching(&self, sheets: &mut Sheets, node: Node, budget: &Budget, reached: &mut Vec<Node>) -> Result<()> {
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
        if self.slopes.is_empty() { Ok(()) } else { self.take_sloped(sheets, node, budget, reached) }
    }

    /// Take the remaining pieces that touch a shape, where it or they have a sloped side.
    fn take_sloped(&self, sheets: &mut Sheets, node: Node, budget: &Budget, reached: &mut Vec<Node>) -> Result<()> {
        let layer = self.layers[node];
        for slab in self.slopes.slabs_of(node) {
            if let Some(conductors) = sheets.conductors.get_mut(&layer) {
                budget.watch(layer, with_rect(slab, Slab::connects), |condition| conductors.take(condition, reached))?;
            }
            if let Some(cuts) = sheets.cuts.get_mut(&layer) {
                budget.watch(layer, with_rect(slab, Slab::overlaps), |condition| cuts.take(condition, reached))?;
            }
            for &layer in &self.joins[self.join[node]] {
                if let Some(conductors) = sheets.conductors.get_mut(&layer) {
                    budget.watch(layer, with_rect(slab, Slab::overlaps), |condition| conductors.take(condition, reached))?;
                }
            }
        }
        for slab in self.pieces_of(node).iter().filter_map(Slab::from_rect).chain(self.slopes.slabs_of(node).iter().copied()) {
            let query = Query::slab(&slab);
            if let Some(conductors) = sheets.sloped_conductors.get_mut(&layer) {
                conductors.take(&self.slopes, budget, &query, |other| slab.connects(other), reached)?;
            }
            if let Some(cuts) = sheets.sloped_cuts.get_mut(&layer) {
                cuts.take(&self.slopes, budget, &query, |cut| slab.overlaps(cut), reached)?;
            }
            for layer in &self.joins[self.join[node]] {
                if let Some(conductors) = sheets.sloped_conductors.get_mut(layer) {
                    conductors.take(&self.slopes, budget, &query, |other| slab.overlaps(other), reached)?;
                }
            }
        }
        Ok(())
    }

    pub(crate) fn conducts(&self, layer: LayerId) -> bool {
        self.sheets.conductors.contains_key(&layer)
    }

    /// Whether a conductor on the layer has a sloped side.
    pub(crate) fn has_slopes(&self, layer: LayerId) -> bool {
        self.sheets.sloped_conductors.contains_key(&layer)
    }

    /// The nets at the corners of the conductors with a sloped edge, for [`Self::nets_at`].
    pub(crate) fn corners(&self, nets: &[Option<usize>]) -> Corners {
        let on = |node: Node| Some((self.layers[node], nets[node]?)).filter(|&(layer, _)| self.conducts(layer));
        Corners::new(&self.slopes, on)
    }

    /// The nets with a conductor that has area in the unit square whose lower left corner this is, in no order: at most
    /// two, although there can be more. Rectangles cover a square whole, so only sloped conductors can share one without
    /// connecting.
    pub(crate) fn nets_on_square(&self, members: &Members, (layer, corner): Anchor, budget: &Budget) -> Result<Vec<usize>> {
        let covering = self.sheets.conductors.get(&layer).and_then(|tree| tree.find(|rect| covers_beside(rect, corner, true, true)));
        if let Some(node) = covering {
            return Ok(members.net_of[node].into_iter().collect());
        }
        // A square that leaves the coordinate range has nothing on it.
        let (Some(sloped), Some(x), Some(y)) = (self.sheets.sloped_conductors.get(&layer), corner.x.checked_add(1), corner.y.checked_add(1)) else {
            return Ok(Vec::new());
        };
        let rect = Rect { min: corner, max: Point { x, y } };
        let mut found = Vec::new();
        if let Some(square) = Slab::from_rect(&rect) {
            for _ in 0..2 {
                let is_new = |slab: &Slab, node: Node| members.net_of[node].is_some_and(|net| !found.contains(&net)) && slab.overlaps(&square);
                let node = sloped.find(&self.slopes, budget, &Query::rect(&rect), is_new)?;
                found.extend(node.and_then(|node| members.net_of[node]));
            }
        }
        Ok(found)
    }

    /// The nets with a conductor on the point, boundary included, in ascending order. If more than `most` nets have a
    /// corner of a sloped conductor there, only the lowest of those are looked at.
    ///
    /// Every rectangle on the point covers one of the four quadrants around it, and conductors that cover the same
    /// quadrant or neighbouring ones connect. One of them per quadrant is enough, and only nets in opposite quadrants can
    /// differ. A sloped conductor on the point covers a quadrant as well, unless the point is one of its corners.
    pub(crate) fn nets_at(&self, members: &Members, (layer, at): Anchor, most: usize, budget: &Budget) -> Result<Vec<usize>> {
        let Some(conductors) = self.sheets.conductors.get(&layer) else {
            return Ok(Vec::new());
        };
        let quadrants = [(true, true), (false, true), (false, false), (true, false)];
        let on_point = quadrants.into_iter().filter_map(|(right, above)| conductors.find(|rect| covers_beside(rect, at, right, above)));
        let mut found: Vec<_> = on_point.filter_map(|node| members.net_of[node]).collect();
        if let Some(sloped) = self.sheets.sloped_conductors.get(&layer) {
            let point = Query::rect(&Rect { min: at, max: at });
            for (right, above) in quadrants {
                let node = sloped.find(&self.slopes, budget, &point, |slab, _| slab.covers_beside(at, right, above))?;
                found.extend(node.and_then(|node| members.net_of[node]));
            }
        }
        // A sloped conductor can be all rectangles where the point is, but its corners are still in the list.
        found.extend(members.corners.nets_at(layer, at).take(most));
        found.sort_unstable();
        found.dedup();
        Ok(found)
    }
}

/// Searches for the shortest chains between labels, for a set of nets that are each searched once.
pub(crate) struct ChainSearch<'a> {
    graph: &'a Graph,
    /// Of all searches together.
    budget: Budget,
    /// The pieces that no search has reached. Nets do not touch, so searches do not interact.
    sheets: Sheets,
    /// The shape before each reached one. A shape that starts a chain points to itself.
    previous: Vec<Option<Node>>,
}

impl<'a> ChainSearch<'a> {
    pub(crate) fn new(graph: &'a Graph, budget: Budget) -> Self {
        Self { graph, budget, sheets: graph.sheets.clone(), previous: vec![None; graph.layers.len()] }
    }

    /// The shortest chain of connected shapes from one under an anchor in `from` to one under an
    /// anchor in `to`, with the indices of the anchors at its two ends. Among equally short chains,
    /// the end has the lowest index, then the shape before it, and so on. The first anchor on it wins
    /// at the start shape and at the end shape.
    pub(crate) fn shortest(&mut self, from: &[Anchor], to: &[Anchor]) -> Result<Option<(Vec<Node>, [usize; 2])>> {
        let mut targets: BTreeMap<LayerId, Vec<(Rect, usize)>> = BTreeMap::new();
        for (index, &(layer, at)) in to.iter().enumerate() {
            targets.entry(layer).or_default().push((Rect { min: at, max: at }, index));
        }
        let mut targets: BTreeMap<_, _> = targets.into_iter().map(|(layer, items)| (layer, Tree::new(items))).collect();

        let mut reached = Vec::new();
        // For each shape in `reached` the anchor that reached it. The first one on a shape is the
        // first to reach it, because every piece under an anchor is taken by it or before it.
        let mut anchors = Vec::new();
        for (index, &(layer, at)) in from.iter().enumerate() {
            let point = Rect { min: at, max: at };
            if let Some(conductors) = self.sheets.conductors.get_mut(&layer) {
                conductors.take(|rect| meet(rect, &point), &mut reached);
            }
            if let Some(sloped) = self.sheets.sloped_conductors.get_mut(&layer) {
                sloped.take(&self.graph.slopes, &self.budget, &Query::rect(&point), |slab| slab.contains(at), &mut reached)?;
            }
            anchors.resize(reached.len(), index);
        }
        let starts: Vec<(Node, usize)> = reached.iter().copied().zip(anchors).collect();
        // `None` stands for the start of the chain, before the first shape.
        let mut level = self.advance(None, &mut reached);
        while !level.is_empty() {
            // Shapes of one level are equally far from the start. In ascending order, the first
            // to reach a shape of the next level is its lowest neighbour.
            level.sort_unstable();
            for &node in &level {
                if let Some(end) = self.first_target(&mut targets, node)? {
                    let chain = self.chain_to(node);
                    let start = starts.iter().find(|(start, _)| chain.first() == Some(start));
                    return Ok(start.map(|&(_, start)| (chain, [start, end])));
                }
            }
            let mut next = Vec::new();
            for node in level {
                self.graph.take_touching(&mut self.sheets, node, &self.budget, &mut reached)?;
                next.extend(self.advance(Some(node), &mut reached));
            }
            level = next;
        }
        Ok(None)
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

    fn first_target(&self, targets: &mut BTreeMap<LayerId, Tree>, node: Node) -> Result<Option<usize>> {
        let layer = self.graph.layers[node];
        let Some(targets) = targets.get_mut(&layer) else {
            return Ok(None);
        };
        let mut under = Vec::new();
        for piece in self.graph.pieces_of(node) {
            targets.take(|anchor| meet(piece, anchor), &mut under);
        }
        for slab in self.graph.slopes.slabs_of(node) {
            self.budget.watch(layer, |anchors| slab.meets(anchors), |condition| targets.take(condition, &mut under))?;
        }
        Ok(under.into_iter().min())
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
