//! The search for a correspondence where refinement leaves a choice.

use crate::partition::{Partition, Refined};

/// The outcome of a search.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Outcome {
    /// The schematic vertex for each layout vertex. The caller checks it. Unless `guessed`, no other image is
    /// possible.
    ///
    /// `cells` has the cell of every vertex of each side as refinement alone left them, before any pair was
    /// chosen. Every correspondence keeps each vertex in its cell, so what it says holds for all of them and not
    /// only for `image`.
    Found { image: Vec<u32>, guessed: bool, cells: [Vec<u32>; 2] },
    /// Nothing corresponds. `guessed` is whether that took more than refinement.
    Impossible { guessed: bool },
    /// The work limit was reached first.
    Stopped,
}

/// How to choose between vertices of one cell. It affects which correspondence is found and how fast, and
/// never whether a result is right.
pub(crate) struct Guide<'a> {
    /// For each layout vertex, a schematic vertex with its name, to try first.
    pub(crate) same_name: &'a [Option<u32>],
    /// For each vertex, a class that is better kept together. `None` if refinement already does.
    pub(crate) prefer: Option<&'a [Vec<u32>; 2]>,
    /// For loose tolerances: the vertices in order of their values, and whether two devices correspond.
    pub(crate) loose: Option<Loose<'a>>,
}

pub(crate) struct Loose<'a> {
    pub(crate) value_order: &'a [Vec<u32>; 2],
    pub(crate) close: &'a dyn Fn(u32, u32) -> bool,
}

/// A layout vertex that has to be paired with some schematic vertex of its cell.
struct Choice {
    vertex: u32,
    /// The state before this choice.
    mark: usize,
    first: Option<u32>,
    /// The schematic vertices left to try, the best last.
    candidates: Option<Vec<u32>>,
    /// Layout vertices that this choice left open, in groups with no open connection between them.
    pending: Vec<Vec<u32>>,
}

/// Pair the vertices of a partition, following at most `limit` edges after the first refinement.
///
/// If the circuits are equal, any choice usually works, as in a memory array where every cell can stand for
/// every other. So the first candidate is taken each time, which costs little more than the refinement. With
/// loose tolerances, that is the one next in the order of values. Only if one of these choices fails does the
/// search start again and look at components.
///
/// After refinement, all vertices of a cell have the same terminals into every cell of one vertex. The open
/// vertices therefore fall into components that do not constrain each other, and each is solved for itself:
/// pair one vertex, refine, and solve the smaller components that remain.
///
/// A solved component is never reopened. Suppose a correspondence exists, and it pairs this component `K`
/// with `L`, but the search paired `K` with `L'`. Then `L'` corresponds to some other component `K'`. As `K`
/// corresponds to both `L` and `L'`, `K'` corresponds to `L`, so exchanging the two is a correspondence too. If
/// a component cannot be solved, the choice that led to it was wrong. Independent symmetric parts are
/// therefore tried one after the other and not in every combination.
///
/// The exchange needs "corresponds" to be transitive. With loose tolerances it is not, and `Impossible`
/// after a guess proves nothing.
pub(crate) fn search(mut partition: Partition<'_>, guide: &Guide<'_>, limit: u64) -> Outcome {
    if partition.refine() == Refined::Unbalanced || !settled_pairs_fit(&mut partition, guide) {
        return Outcome::Impossible { guessed: false };
    }
    let cells = partition.cells();
    partition.limit = partition.work.saturating_add(limit);
    let mark = partition.mark();
    match take_first_candidates(&mut partition, guide) {
        Refined::Stable => return found(&partition, partition.mark() > mark, cells),
        Refined::Stopped => return Outcome::Stopped,
        Refined::Unbalanced => partition.undo(mark),
    }

    let mut all: Vec<u32> = (0..partition.vertices() as u32).collect();
    if let Some(loose) = &guide.loose {
        all.sort_by_key(|&vertex| loose.value_order[0][vertex as usize]);
    }
    let mut seen = Components { stamps: vec![0; all.len()], stamp: 0 };
    let mut guessed = false;
    let mut choices = vec![Choice { vertex: 0, mark: partition.mark(), first: None, candidates: Some(Vec::new()), pending: vec![all] }];
    while let Some(choice) = choices.last_mut() {
        let Some(component) = seen.next(&mut partition, &mut choice.pending) else {
            // Everything this choice left open is paired.
            choices.pop();
            continue;
        };
        let value = |vertex: u32| guide.loose.as_ref().map_or(vertex, |loose| loose.value_order[0][vertex as usize]);
        let Some(vertex) = component.into_iter().min_by_key(|&vertex| (partition.size(partition.cell_of(0, vertex)), value(vertex))) else {
            continue;
        };
        choices.push(Choice { vertex, mark: partition.mark(), first: None, candidates: None, pending: Vec::new() });
        guessed = true;
        match advance(&mut partition, &mut seen, guide, &mut choices) {
            Refined::Stable => {}
            Refined::Unbalanced => return Outcome::Impossible { guessed: true },
            Refined::Stopped => return Outcome::Stopped,
        }
    }
    found(&partition, guessed, cells)
}

/// Read the image of each layout vertex off a partition into pairs.
fn found(partition: &Partition<'_>, guessed: bool, cells: [Vec<u32>; 2]) -> Outcome {
    let image = (0..partition.vertices() as u32).map(|vertex| partition.members(1, partition.cell_of(0, vertex))[0]);
    Outcome::Found { image: image.collect(), guessed, cells }
}

/// Pair vertices until every cell is a pair, without looking back.
fn take_first_candidates(partition: &mut Partition<'_>, guide: &Guide<'_>) -> Refined {
    // Cells that are split off later have higher numbers, so one pass meets them all.
    let mut cell = 0;
    while cell < partition.mark() as u32 {
        let mut by_value = guide.loose.as_ref().filter(|_| partition.size(cell) > 1).map(|loose| members_by_value(partition, loose, cell));
        while partition.size(cell) > 1 {
            let (vertex, candidate) = match &mut by_value {
                None => {
                    let vertex = partition.members(0, cell)[0];
                    (vertex, first_candidate(partition, guide, vertex))
                }
                Some([vertices, candidates]) => {
                    // Refinement may have moved some to other cells. None comes back.
                    let next = (
                        vertices.find(|&vertex| partition.cell_of(0, vertex) == cell),
                        candidates.find(|&other| partition.cell_of(1, other) == cell),
                    );
                    let (Some(vertex), Some(candidate)) = next else { return Refined::Unbalanced };
                    (vertex, candidate)
                }
            };
            partition.pair(vertex, candidate);
            let refined = partition.refine();
            if refined != Refined::Stable {
                partition.settled.clear();
                return refined;
            }
            if !settled_pairs_fit(partition, guide) {
                return Refined::Unbalanced;
            }
        }
        cell += 1;
    }
    Refined::Stable
}

/// The vertices of a cell on each side in the order of their values.
fn members_by_value(partition: &mut Partition<'_>, loose: &Loose<'_>, cell: u32) -> [std::vec::IntoIter<u32>; 2] {
    partition.work += 2 * u64::from(partition.size(cell));
    [0, 1].map(|side| {
        let mut members = partition.members(side, cell).to_vec();
        members.sort_unstable_by_key(|&vertex| loose.value_order[side][vertex as usize]);
        members.into_iter()
    })
}

/// Give the last choice its next vertex that fits. When it has none left, the choice before it was wrong.
fn advance(partition: &mut Partition<'_>, seen: &mut Components, guide: &Guide<'_>, choices: &mut Vec<Choice>) -> Refined {
    while choices.len() > 1 {
        let Some(choice) = choices.last_mut() else {
            break;
        };
        let component = seen.around(partition, choice.vertex);
        while let Some(candidate) = next_candidate(partition, guide, choice) {
            partition.pair(choice.vertex, candidate);
            let refined = partition.refine();
            let fits = settled_pairs_fit(partition, guide);
            if refined == Refined::Stopped || partition.work > partition.limit {
                return Refined::Stopped;
            }
            if refined == Refined::Stable && fits {
                choice.pending = vec![component];
                return Refined::Stable;
            }
            partition.undo(choice.mark);
        }
        choices.pop();
        if let Some(choice) = choices.last() {
            partition.undo(choice.mark);
        }
    }
    Refined::Unbalanced
}

/// With loose tolerances a cell can hold values that are too far apart.
fn settled_pairs_fit(partition: &mut Partition<'_>, guide: &Guide<'_>) -> bool {
    let settled = std::mem::take(&mut partition.settled);
    let Some(loose) = &guide.loose else {
        return true;
    };
    settled.into_iter().all(|cell| (loose.close)(partition.members(0, cell)[0], partition.members(1, cell)[0]))
}

/// The vertex with the same name if it fits, or else the first one of the preferred class. This does not
/// look at the whole cell, because it nearly always fits and cells of equal devices can be large.
fn first_candidate(partition: &mut Partition<'_>, guide: &Guide<'_>, vertex: u32) -> u32 {
    let cell = partition.cell_of(0, vertex);
    let preferred = |candidate: u32| guide.prefer.is_none_or(|classes| classes[0][vertex as usize] == classes[1][candidate as usize]);
    if let Some(named) = guide.same_name[vertex as usize].filter(|&named| partition.cell_of(1, named) == cell && preferred(named)) {
        return named;
    }
    let candidates = partition.members(1, cell);
    let (looked_at, candidate) =
        candidates.iter().position(|&candidate| preferred(candidate)).map_or((candidates.len(), candidates[0]), |place| (place, candidates[place]));
    partition.work += looked_at as u64;
    candidate
}

/// The next vertex to try. The rest of the cell is listed only once the first one has failed.
fn next_candidate(partition: &mut Partition<'_>, guide: &Guide<'_>, choice: &mut Choice) -> Option<u32> {
    if choice.first.is_none() && choice.candidates.is_none() && guide.loose.is_none() {
        choice.first = Some(first_candidate(partition, guide, choice.vertex));
        return choice.first;
    }
    if choice.candidates.is_none() {
        let mut candidates = partition.members(1, partition.cell_of(0, choice.vertex)).to_vec();
        partition.work += candidates.len() as u64;
        candidates.retain(|&candidate| Some(candidate) != choice.first);
        let class = |side: usize, vertex: u32| guide.prefer.map(|classes| classes[side][vertex as usize]);
        let own_class = class(0, choice.vertex);
        candidates.sort_by_key(|&candidate| {
            let value = guide.loose.as_ref().map(|loose| loose.value_order[1][candidate as usize]);
            std::cmp::Reverse((class(1, candidate) != own_class, value, candidate))
        });
        choice.candidates = Some(candidates);
    }
    choice.candidates.as_mut()?.pop()
}

/// Walks over open vertices of the layout: those that share their cell with others.
struct Components {
    stamps: Vec<u32>,
    stamp: u32,
}

impl Components {
    /// Take one component out of the pending groups. Groups split further while others are solved, because
    /// pairing one vertex can leave a single one in its old cell.
    fn next(&mut self, partition: &mut Partition<'_>, pending: &mut Vec<Vec<u32>>) -> Option<Vec<u32>> {
        while let Some(group) = pending.pop() {
            self.advance_stamp();
            let mut components: Vec<_> = group.into_iter().filter_map(|vertex| self.walk(partition, vertex)).collect();
            components.reverse();
            if let Some(component) = components.pop() {
                pending.extend(components);
                return Some(component);
            }
        }
        None
    }

    /// The component of an open vertex.
    fn around(&mut self, partition: &mut Partition<'_>, vertex: u32) -> Vec<u32> {
        self.advance_stamp();
        self.walk(partition, vertex).unwrap_or_default()
    }

    fn advance_stamp(&mut self) {
        self.stamp = self.stamp.checked_add(1).unwrap_or_else(|| {
            self.stamps.fill(0);
            1
        });
    }

    /// The component of `start` unless it was seen since the last stamp or is not open.
    fn walk(&mut self, partition: &mut Partition<'_>, start: u32) -> Option<Vec<u32>> {
        partition.work += 1;
        let open = |partition: &Partition<'_>, vertex: u32| partition.size(partition.cell_of(0, vertex)) > 1;
        if self.stamps[start as usize] == self.stamp || !open(partition, start) {
            return None;
        }
        self.stamps[start as usize] = self.stamp;
        let mut component = vec![start];
        let mut visited = 0;
        while let Some(&vertex) = component.get(visited) {
            visited += 1;
            let edges = partition.edges(0, vertex);
            for &(other, _) in edges {
                if self.stamps[other as usize] != self.stamp && open(partition, other) {
                    self.stamps[other as usize] = self.stamp;
                    component.push(other);
                }
            }
            partition.work += edges.len() as u64;
        }
        Some(component)
    }
}

#[cfg(test)]
mod tests;
