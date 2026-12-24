//! Partition refinement: which vertices of two graphs could still correspond.
//!
//! Vertices are devices and nets, and an edge is a terminal with a label for its role. The vertices of
//! both graphs are kept in cells. Two vertices in different cells never correspond, so every cell needs as
//! many vertices of one graph as of the other. Refinement splits cells until all vertices of a cell have
//! the same terminals into every cell, which is the coarsest such partition. If a split leaves a cell
//! unbalanced, no correspondence exists.
//!
//! Only the smaller parts of a split are looked at again (Hopcroft's rule, applied to counts of labelled
//! edges as in Paige and Tarjan 1987). This keeps a chain of n inverters, where each stage is told apart
//! only through the one before it, at about n log n steps instead of n^2.

use std::collections::VecDeque;
use std::ops::Range;

/// One circuit as a graph: devices first, then nets.
pub(crate) struct Graph {
    /// Where the edges of each vertex start.
    first: Vec<u32>,
    /// The other vertex and the label.
    edges: Vec<(u32, u32)>,
}

impl Graph {
    /// Build the graph from the terminals of each device: the net, counted from 0, and a label.
    pub(crate) fn new<'a>(devices: impl Iterator<Item = &'a [(u32, u32)]> + Clone, nets: usize) -> Self {
        let count = devices.clone().count();
        let mut first = vec![0_u32; count + nets + 1];
        for (device, terminals) in devices.clone().enumerate() {
            first[device + 1] = terminals.len() as u32;
            for &(net, _) in terminals {
                first[count + net as usize + 1] += 1;
            }
        }
        for vertex in 1..first.len() {
            first[vertex] += first[vertex - 1];
        }
        let mut next = first.clone();
        let mut edges = vec![(0, 0); first.last().map_or(0, |&edges| edges as usize)];
        let mut place = |from: usize, to: usize, label: u32| {
            edges[next[from] as usize] = (to as u32, label);
            next[from] += 1;
        };
        for (device, terminals) in devices.enumerate() {
            for &(net, label) in terminals {
                place(device, count + net as usize, label);
                place(count + net as usize, device, label);
            }
        }
        Self { first, edges }
    }

    /// The edges of a vertex. Those of a device are in terminal order, and those of a net in device order.
    pub(crate) fn edges(&self, vertex: u32) -> &[(u32, u32)] {
        &self.edges[self.first[vertex as usize] as usize..self.first[vertex as usize + 1] as usize]
    }

    /// The number of terminals. Each is an edge of its device and of its net.
    pub(crate) fn terminal_count(&self) -> usize {
        self.edges.len() / 2
    }
}

/// How a refinement ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Refined {
    /// Every cell is balanced and uniform.
    Stable,
    /// A cell has other terminals on one side than on the other, so nothing corresponds.
    Unbalanced,
    /// The work limit was reached.
    Stopped,
}

pub(crate) struct Partition<'a> {
    graphs: &'a [Graph; 2],
    /// The vertices of each graph, cell by cell. A cell has the same places in both lists.
    order: [Vec<u32>; 2],
    /// Where each vertex is in `order`.
    place: [Vec<u32>; 2],
    cell: [Vec<u32>; 2],
    /// The places of each cell: the first, and how many.
    cells: Vec<(u32, u32)>,
    /// The cell each later cell was split off from. The first cells have none.
    split_from: Vec<u32>,
    queue: VecDeque<u32>,
    queued: Vec<bool>,
    /// Cells that came down to one vertex on each side, for the caller to check and clear.
    pub(crate) settled: Vec<u32>,
    /// Edges and vertices visited so far, and the most that may be.
    pub(crate) work: u64,
    pub(crate) limit: u64,
}

/// The vertices with edges into a cell, grouped by their own cell and the labels of those edges.
struct Touched {
    labels: Vec<u32>,
    /// Cell, vertex, and the vertex's part of `labels`.
    vertices: Vec<(u32, u32, Range<usize>)>,
}

impl Touched {
    fn labels_of(&self, index: usize) -> &[u32] {
        &self.labels[self.vertices[index].2.clone()]
    }

    /// Whether two entries belong to the same group.
    fn alike(&self, index: usize, other: &Self, position: usize) -> bool {
        self.vertices[index].0 == other.vertices[position].0 && self.labels_of(index) == other.labels_of(position)
    }
}

impl<'a> Partition<'a> {
    /// Put vertices of one colour in one cell. `None` if the graphs have different numbers of a colour.
    pub(crate) fn new(graphs: &'a [Graph; 2], colours: &[Vec<u32>; 2]) -> Option<Self> {
        let order = colours.each_ref().map(|colours| {
            let mut order: Vec<u32> = (0..colours.len() as u32).collect();
            order.sort_by_key(|&vertex| colours[vertex as usize]);
            order
        });
        let colour = |side: usize, place: usize| colours[side][order[side][place] as usize];
        let length = order[0].len();
        if order[1].len() != length || (0..length).any(|place| colour(0, place) != colour(1, place)) {
            return None;
        }

        let mut cells: Vec<(u32, u32)> = Vec::new();
        let mut cell_at = Vec::with_capacity(length);
        for place in 0..length {
            if place == 0 || colour(0, place) != colour(0, place - 1) {
                cells.push((place as u32, 0));
            }
            cell_at.push(cells.len() as u32 - 1);
            if let Some((_, count)) = cells.last_mut() {
                *count += 1;
            }
        }
        let mut cell = [vec![0; length], vec![0; length]];
        let mut place_of = [vec![0; length], vec![0; length]];
        for side in [0, 1] {
            for (place, (&vertex, &own)) in order[side].iter().zip(&cell_at).enumerate() {
                cell[side][vertex as usize] = own;
                place_of[side][vertex as usize] = place as u32;
            }
        }
        let count = cells.len() as u32;
        let settled = (0..count).filter(|&cell| cells[cell as usize].1 == 1).collect();
        Some(Self {
            graphs,
            order,
            place: place_of,
            cell,
            split_from: vec![0; cells.len()],
            queued: vec![true; cells.len()],
            queue: (0..count).collect(),
            cells,
            settled,
            work: 0,
            limit: u64::MAX,
        })
    }

    /// The number of vertices on each side.
    pub(crate) fn vertices(&self) -> usize {
        self.order[0].len()
    }

    pub(crate) fn edges(&self, side: usize, vertex: u32) -> &'a [(u32, u32)] {
        self.graphs[side].edges(vertex)
    }

    pub(crate) fn cell_of(&self, side: usize, vertex: u32) -> u32 {
        self.cell[side][vertex as usize]
    }

    /// The cell of every vertex of each side.
    pub(crate) fn cells(&self) -> [Vec<u32>; 2] {
        self.cell.clone()
    }

    /// The number of vertices a cell has on each side.
    pub(crate) fn size(&self, cell: u32) -> u32 {
        self.cells[cell as usize].1
    }

    /// The vertices of a cell on one side.
    pub(crate) fn members(&self, side: usize, cell: u32) -> &[u32] {
        let (start, length) = self.cells[cell as usize];
        &self.order[side][start as usize..(start + length) as usize]
    }

    /// Put one vertex of each side, from the same cell, in a cell of their own. Then [`refine`](Self::refine).
    pub(crate) fn pair(&mut self, left: u32, right: u32) {
        let cell = self.cell_of(0, left);
        let new = self.split_off(cell, [&[left], &[right]]);
        if self.size(cell) == 1 {
            self.settled.push(cell);
        }
        self.enqueue(new);
    }

    /// A point to come back to with [`undo`](Self::undo).
    pub(crate) fn mark(&self) -> usize {
        self.cells.len()
    }

    /// Join the cells that were split off since the mark to those they came from.
    pub(crate) fn undo(&mut self, mark: usize) {
        while self.cells.len() > mark {
            let (Some((start, length)), Some(origin)) = (self.cells.pop(), self.split_from.pop()) else {
                break;
            };
            self.queued.pop();
            for side in [0, 1] {
                for place in start..start + length {
                    self.cell[side][self.order[side][place as usize] as usize] = origin;
                }
            }
            // Cells are split off from the end of the places, so the last one is next to its origin.
            self.cells[origin as usize].1 += length;
            self.work += u64::from(length);
        }
    }

    /// Split cells until they are uniform. The caller undoes an unbalanced result.
    pub(crate) fn refine(&mut self) -> Refined {
        while let Some(splitter) = self.queue.pop_front() {
            self.queued[splitter as usize] = false;
            let touched = [self.touched(0, splitter), self.touched(1, splitter)];
            let balanced = touched[0].vertices.len() == touched[1].vertices.len()
                && (0..touched[0].vertices.len()).all(|index| touched[0].alike(index, &touched[1], index));
            if balanced {
                self.split(&touched);
            }
            let stopped = self.work > self.limit;
            if !balanced || stopped {
                while let Some(cell) = self.queue.pop_front() {
                    self.queued[cell as usize] = false;
                }
                return if balanced { Refined::Stopped } else { Refined::Unbalanced };
            }
        }
        Refined::Stable
    }

    /// The groups are in the same order on both sides, because they are sorted by what defines them.
    fn touched(&mut self, side: usize, splitter: u32) -> Touched {
        let graph = &self.graphs[side];
        let mut edges: Vec<(u32, u32)> = self.members(side, splitter).iter().flat_map(|&vertex| graph.edges(vertex)).copied().collect();
        self.work += edges.len() as u64 + 1;
        edges.sort_unstable();
        let labels: Vec<u32> = edges.iter().map(|&(_, label)| label).collect();
        let mut vertices = Vec::new();
        let mut start = 0;
        for group in edges.chunk_by(|a, b| a.0 == b.0) {
            vertices.push((self.cell_of(side, group[0].0), group[0].0, start..start + group.len()));
            start += group.len();
        }
        vertices.sort_unstable_by(|a, b| (a.0, &labels[a.2.clone()], a.1).cmp(&(b.0, &labels[b.2.clone()], b.1)));
        Touched { labels, vertices }
    }

    /// Split every touched cell into its groups and the vertices that were not touched.
    fn split(&mut self, touched: &[Touched; 2]) {
        let [left, right] = touched;
        let mut start = 0;
        while start < left.vertices.len() {
            let cell = left.vertices[start].0;
            let mut groups: Vec<Range<usize>> = Vec::new();
            let mut end = start;
            while end < left.vertices.len() && left.vertices[end].0 == cell {
                let from = end;
                while end < left.vertices.len() && left.alike(from, left, end) {
                    end += 1;
                }
                groups.push(from..end);
            }
            if end - start == self.size(cell) as usize {
                // Nothing is untouched, so the largest group keeps the cell.
                let largest = (0..groups.len()).max_by_key(|&group| groups[group].len()).unwrap_or(0);
                groups.swap_remove(largest);
            }
            start = end;

            let mut parts = vec![cell];
            for group in groups {
                let vertices = [left, right].map(|touched| touched.vertices[group.clone()].iter().map(|entry| entry.1).collect::<Vec<_>>());
                parts.push(self.split_off(cell, [&vertices[0], &vertices[1]]));
            }
            if parts.len() == 1 {
                continue;
            }
            if self.size(cell) == 1 {
                self.settled.push(cell);
            }
            if !self.queued[cell as usize] {
                // The cell was uniform for all vertices, so what holds for all parts but one holds for that one.
                let largest = (0..parts.len()).max_by_key(|&part| self.size(parts[part])).unwrap_or(0);
                parts.swap_remove(largest);
            }
            for part in parts {
                self.enqueue(part);
            }
        }
    }

    /// Move some vertices of a cell, as many on each side, to a new cell.
    fn split_off(&mut self, cell: u32, vertices: [&[u32]; 2]) -> u32 {
        let new = self.cells.len() as u32;
        let (start, length) = self.cells[cell as usize];
        let moved = vertices[0].len() as u32;
        let end = start + length;
        for (side, vertices) in vertices.into_iter().enumerate() {
            for (last, &vertex) in (start..end).rev().zip(vertices) {
                let (place, other) = (self.place[side][vertex as usize], self.order[side][last as usize]);
                self.order[side].swap(place as usize, last as usize);
                self.place[side][vertex as usize] = last;
                self.place[side][other as usize] = place;
                self.cell[side][vertex as usize] = new;
            }
        }
        self.cells[cell as usize].1 = length - moved;
        self.cells.push((end - moved, moved));
        self.split_from.push(cell);
        self.queued.push(false);
        if moved == 1 {
            self.settled.push(new);
        }
        new
    }

    fn enqueue(&mut self, cell: u32) {
        if !self.queued[cell as usize] {
            self.queued[cell as usize] = true;
            self.queue.push_back(cell);
        }
    }
}

#[cfg(test)]
mod tests;
