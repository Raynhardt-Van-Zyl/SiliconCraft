//! The edges that a sweep line crosses, in order.

use crate::effort::look;

/// Edges by index, from left to right, in blocks. The caller knows the order: a place is found by
/// asking which edges are left of it, and the answers have to be yes up to some edge and no from there.
///
/// Finding a place asks about O(log n) edges. Inserting and removing also moves the rest of one block,
/// about the square root of the number of edges it was made for, and now and then the list of blocks.
pub(crate) struct Line {
    /// No block is empty.
    blocks: Vec<Vec<usize>>,
    /// The most edges in one block.
    most: usize,
}

/// A block and an index in it. The place after the last edge is index 0 of the block after the last.
pub(crate) type Place = (usize, usize);

impl Line {
    /// A line that `edges` edges cross in the course of a sweep.
    pub(crate) fn new(edges: usize) -> Self {
        Self { blocks: Vec::new(), most: edges.isqrt().max(64) }
    }

    /// The first edge that is not left of the place looked for, or the place after the last edge.
    pub(crate) fn find(&self, is_left: impl Fn(usize) -> bool) -> Place {
        let is_left = |edge| {
            look();
            is_left(edge)
        };
        let block = self.blocks.partition_point(|block| block.last().is_some_and(|&last| is_left(last)));
        (block, self.blocks.get(block).map_or(0, |block| block.partition_point(|&edge| is_left(edge))))
    }

    pub(crate) fn at(&self, (block, index): Place) -> Option<usize> {
        self.blocks.get(block)?.get(index).copied()
    }

    /// The edge left of a place.
    pub(crate) fn before(&self, (block, index): Place) -> Option<usize> {
        match index.checked_sub(1) {
            Some(left) => self.at((block, left)),
            None => self.blocks.get(block.checked_sub(1)?)?.last().copied(),
        }
    }

    /// The next place to the right.
    pub(crate) fn next(&self, (block, index): Place) -> Place {
        if self.blocks.get(block).is_some_and(|edges| index + 1 < edges.len()) { (block, index + 1) } else { (block + 1, 0) }
    }

    pub(crate) fn replace(&mut self, (block, index): Place, edge: usize) {
        if let Some(old) = self.blocks.get_mut(block).and_then(|block| block.get_mut(index)) {
            *old = edge;
        }
    }

    /// Insert edges from left to right before the one at a place. Other places are no longer valid.
    pub(crate) fn insert(&mut self, (block, index): Place, edges: impl IntoIterator<Item = usize>) {
        // After the last edge means at the end of the last block.
        let (block, index) = match self.blocks.get(block) {
            Some(_) => (block, index),
            None => (self.blocks.len().saturating_sub(1), usize::MAX),
        };
        if self.blocks.is_empty() {
            self.blocks.push(Vec::new());
        }
        let target = &mut self.blocks[block];
        let index = index.min(target.len());
        target.splice(index..index, edges);
        if target.len() > self.most {
            let rest = target.split_off(target.len() / 2);
            self.blocks.insert(block + 1, rest);
        }
    }

    /// Remove the edge at a place. Places to the left stay valid.
    pub(crate) fn remove(&mut self, (block, index): Place) {
        if let Some(edges) = self.blocks.get_mut(block).filter(|edges| index < edges.len()) {
            edges.remove(index);
            if edges.is_empty() {
                self.blocks.remove(block);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use proptest::prelude::*;
    use proptest::sample::Index;

    use super::*;

    /// The place of the edge at `position` of the whole line.
    fn place(line: &Line, position: usize) -> Place {
        (0..position).fold((0, 0), |place, _| line.next(place))
    }

    /// Inserting and removing move the rest of one block and sometimes the list of blocks, so both have
    /// to stay short.
    #[test]
    fn blocks_are_no_longer_than_the_square_root_of_the_edges() {
        const EDGES: usize = 10_000;
        let mut line = Line::new(EDGES);
        // All over the line: 7,919 has no factor in common with the number of edges.
        for edge in (0..EDGES).map(|step| step * 7_919 % EDGES) {
            line.insert(line.find(|other| other < edge), [edge]);
        }
        assert_eq!(line.blocks.concat(), (0..EDGES).collect::<Vec<_>>());
        assert!(line.blocks.iter().all(|block| (50..=100).contains(&block.len())), "{:?}", line.blocks.iter().map(Vec::len).collect::<Vec<_>>());
    }

    proptest! {
        #![proptest_config(ProptestConfig::with_cases(1_000))]

        /// Edges are even numbers in increasing order here, so that new ones fit in between.
        #[test]
        fn a_line_in_blocks_is_one_sorted_list(
            most in 1usize..5,
            actions in prop::collection::vec((0u8..5, 0usize..100, any::<Index>()), 0..80),
        ) {
            let mut line = Line { blocks: Vec::new(), most };
            let mut list: Vec<usize> = Vec::new();
            for (action, edge, which) in actions {
                let position = list.partition_point(|&other| other < 2 * edge);
                let found = line.find(|other| other < 2 * edge);
                if action < 3 && list.get(position) != Some(&(2 * edge)) {
                    // One edge or two, as where the boundary passes a vertex or starts at one.
                    let edges: Vec<_> = (2 * edge..).take(1 + usize::from(action)).take_while(|new| list.get(position) != Some(new)).collect();
                    line.insert(found, edges.clone());
                    list.splice(position..position, edges);
                } else if !list.is_empty() {
                    let position = which.index(list.len());
                    let place = place(&line, position);
                    if action == 3 {
                        // Keep the order: an odd number takes the place of the even one before it.
                        list[position] |= 1;
                        line.replace(place, list[position]);
                        list.dedup();
                        if line.at(line.next(place)) == line.at(place) {
                            line.remove(line.next(place));
                        }
                    } else {
                        list.remove(position);
                        line.remove(place);
                    }
                }
                prop_assert!(line.blocks.iter().all(|block| (1..=most.max(2) + 1).contains(&block.len())), "{:?}", line.blocks);
                let mut at = (0, 0);
                for position in 0..=list.len() {
                    prop_assert_eq!(line.at(at), list.get(position).copied());
                    prop_assert_eq!(line.before(at), position.checked_sub(1).map(|left| list[left]));
                    prop_assert_eq!(line.find(|other| list[..position].contains(&other)), at);
                    at = line.next(at);
                }
            }
        }
    }
}
