use std::collections::{BTreeMap, BTreeSet};

use proptest::prelude::*;

use super::*;

/// Devices as nets with labels.
type Devices = Vec<Vec<(u32, u32)>>;

const NETS: usize = 6;

fn graph(devices: &Devices) -> Graph {
    Graph::new(devices.iter().map(Vec::as_slice), NETS)
}

fn devices(count: std::ops::Range<usize>) -> impl Strategy<Value = Devices> {
    prop::collection::vec(prop::collection::vec((0..NETS as u32, 0..2_u32), 1..4), count)
}

/// The cells of a partition as sets of (side, vertex).
fn cells(partition: &Partition<'_>) -> BTreeSet<Vec<(usize, u32)>> {
    let mut cells: BTreeMap<u32, Vec<(usize, u32)>> = BTreeMap::new();
    for side in [0, 1] {
        for vertex in 0..partition.vertices() as u32 {
            cells.entry(partition.cell_of(side, vertex)).or_default().push((side, vertex));
        }
    }
    for (&cell, vertices) in &cells {
        for side in [0, 1] {
            let mut members = partition.members(side, cell).to_vec();
            members.sort_unstable();
            assert_eq!(members, vertices.iter().filter(|vertex| vertex.0 == side).map(|vertex| vertex.1).collect::<Vec<_>>());
            assert_eq!(members.len(), partition.size(cell) as usize);
        }
    }
    cells.into_values().collect()
}

/// The model: recolour every vertex by its colour and the colours around it until nothing changes.
fn model(graphs: &[Graph; 2], colours: &[Vec<u32>; 2]) -> [Vec<u32>; 2] {
    let mut colours = colours.clone();
    loop {
        let signature = |side: usize, vertex: u32| {
            let mut around: Vec<_> = graphs[side].edges(vertex).iter().map(|&(other, label)| (label, colours[side][other as usize])).collect();
            around.sort_unstable();
            (colours[side][vertex as usize], around)
        };
        let all = [0, 1].map(|side| (0..colours[side].len() as u32).map(|vertex| signature(side, vertex)).collect::<Vec<_>>());
        let numbers: BTreeMap<_, _> = all.iter().flatten().cloned().collect::<BTreeSet<_>>().into_iter().zip(0..).collect();
        let next = all.map(|signatures| signatures.iter().map(|signature| numbers[signature]).collect::<Vec<u32>>());
        if numbers.len() == colours.iter().flatten().collect::<BTreeSet<_>>().len() {
            return next;
        }
        colours = next;
    }
}

fn colours_of(devices: &Devices) -> Vec<u32> {
    [vec![0; devices.len()], vec![1; NETS]].concat()
}

proptest! {
    /// Refinement gives the cells of the model, or says that they are unbalanced. Pairing two vertices and
    /// undoing it restores the cells.
    #[test]
    fn refinement_agrees_with_recolouring(left in devices(1..7), other in devices(1..7), copy in any::<bool>(), pick in any::<prop::sample::Index>()) {
        let right = if copy { left.iter().rev().cloned().collect() } else { other };
        let graphs = [graph(&left), graph(&right)];
        let colours = [colours_of(&left), colours_of(&right)];
        let Some(mut partition) = Partition::new(&graphs, &colours) else {
            prop_assert_ne!(left.len(), right.len());
            return Ok(());
        };
        let expected = model(&graphs, &colours);
        let sorted = |side: usize| { let mut colours = expected[side].clone(); colours.sort_unstable(); colours };
        let refined = partition.refine();
        prop_assert_eq!(refined == Refined::Stable, sorted(0) == sorted(1));
        if refined != Refined::Stable {
            return Ok(());
        }
        let mut groups: BTreeMap<u32, Vec<(usize, u32)>> = BTreeMap::new();
        for side in [0, 1] {
            expected[side].iter().zip(0..).for_each(|(&colour, vertex)| groups.entry(colour).or_default().push((side, vertex)));
        }
        let stable = cells(&partition);
        prop_assert_eq!(&stable, &groups.into_values().collect::<BTreeSet<_>>());

        let open: Vec<u32> = (0..partition.vertices() as u32).filter(|&vertex| partition.size(partition.cell_of(0, vertex)) > 1).collect();
        if !open.is_empty() {
            let vertex = *pick.get(&open);
            let partner = partition.members(1, partition.cell_of(0, vertex))[0];
            let mark = partition.mark();
            partition.pair(vertex, partner);
            partition.refine();
            partition.undo(mark);
            prop_assert_eq!(cells(&partition), stable);
        }
    }
}

#[test]
fn cells_of_one_vertex_are_reported_once_they_settle() {
    // A line of nets 0 to 3, with nets 4 and 5 unused.
    let line: Devices = (0..3).map(|net| vec![(net, 0), (net + 1, 1)]).collect();
    let graphs = [graph(&line), graph(&line)];
    let mut partition = Partition::new(&graphs, &[colours_of(&line), colours_of(&line)]).unwrap();
    assert!(partition.settled.is_empty());
    assert_eq!(partition.refine(), Refined::Stable);
    let settled: BTreeSet<_> = partition.settled.iter().copied().collect();
    let single: BTreeSet<_> = (0..9).map(|vertex| partition.cell_of(0, vertex)).filter(|&cell| partition.size(cell) == 1).collect();
    assert_eq!((settled.len(), settled), (7, single));

    let before = partition.mark();
    partition.settled.clear();
    partition.pair(7, 8);
    assert_eq!(partition.settled.len(), 2);
    partition.undo(before);
    assert_eq!(partition.size(partition.cell_of(0, 7)), 2);

    partition.limit = partition.work;
    partition.pair(7, 8);
    assert_eq!(partition.refine(), Refined::Stopped);
}
