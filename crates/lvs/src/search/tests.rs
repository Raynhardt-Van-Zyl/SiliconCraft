use super::*;
use crate::partition::Graph;

/// Nets joined by equal two-ended devices.
fn graph(nets: usize, edges: &[(u32, u32)]) -> Graph {
    let devices: Vec<_> = edges.iter().map(|&(a, b)| [(a, 0), (b, 0)]).collect();
    Graph::new(devices.iter().map(|device| device.as_slice()), nets)
}

fn outcome(nets: usize, left: &[(u32, u32)], right: &[(u32, u32)], limit: u64) -> Outcome {
    let graphs = [graph(nets, left), graph(nets, right)];
    let colours = [left, right].map(|edges| [vec![0; edges.len()], vec![1; nets]].concat());
    let names = vec![None; left.len() + nets];
    let guide = Guide { same_name: &names, prefer: None, loose: None };
    let found = Partition::new(&graphs, &colours).map(|partition| search(partition, &guide, limit));
    if let Some(Outcome::Found { image, cells, .. }) = &found {
        assert!(image.iter().zip(&cells[0]).all(|(&image, &cell)| cells[1][image as usize] == cell), "a vertex left its cell");
        let first_net = left.len() as u32;
        for (device, &(a, b)) in left.iter().enumerate() {
            let (x, y) = right[image[device] as usize];
            let ends = [a, b].map(|net| image[(first_net + net) as usize] - first_net);
            assert!(ends == [x, y] || ends == [y, x], "device {device} is not on the nets of its image");
        }
    }
    found.unwrap_or(Outcome::Impossible { guessed: false })
}

fn ring(first: u32, length: u32) -> impl Iterator<Item = (u32, u32)> {
    (0..length).map(move |step| (first + step, first + (step + 1) % length))
}

const NO_LIMIT: u64 = 1 << 26;

#[test]
fn refinement_alone_does_not_decide_rings() {
    let two: Vec<_> = ring(0, 5).chain(ring(5, 5)).collect();
    let one: Vec<_> = ring(0, 10).collect();
    assert_eq!(outcome(10, &two, &one, NO_LIMIT), Outcome::Impossible { guessed: true });
    assert!(matches!(outcome(10, &two, &two, NO_LIMIT), Outcome::Found { guessed: true, .. }));
    let line: Vec<_> = (0..9).map(|net| (net, net + 1)).collect();
    assert_eq!(outcome(10, &two, &[line, vec![(0, 5)]].concat(), NO_LIMIT), Outcome::Impossible { guessed: false });
}

/// Rings of 3, 4 and 5 nets, all alike to refinement, against the same rings in another order. The first
/// choices are often wrong. Without solving each ring for itself, 60 rings would never finish.
#[test]
fn wrong_choices_are_taken_back_ring_by_ring() {
    let rings = |lengths: &[u32]| {
        let mut first = 0;
        let mut edges = Vec::new();
        for &length in lengths {
            edges.extend(ring(first, length));
            first += length;
        }
        edges
    };
    let lengths: Vec<u32> = (0..60).map(|index| 3 + index % 3).collect();
    let mut other = lengths.clone();
    other.sort_unstable();
    assert!(matches!(outcome(240, &rings(&lengths), &rings(&other), NO_LIMIT), Outcome::Found { .. }));
    // Whenever the limit comes, a search that did not finish says so.
    for limit in (4..26).map(|power| 1 << power) {
        let outcome = outcome(240, &rings(&lengths), &rings(&other), limit);
        assert!(matches!(outcome, Outcome::Found { .. } | Outcome::Stopped), "{limit}: {outcome:?}");
    }
    // Two rings of 4 against rings of 3 and 5.
    let last = other.len() - 1;
    (other[last], other[0]) = (4, 4);
    assert_eq!(outcome(240, &rings(&lengths), &rings(&other), NO_LIMIT), Outcome::Impossible { guessed: true });
}

/// Pairs of graphs that differ by one twist, which only trying every combination shows (Cai, Fürer and
/// Immerman 1992). Each vertex of a cubic graph becomes 4 inner nets, and each edge two pairs of outer nets.
fn twisted(edges: &[(u32, u32)], twist: bool) -> (usize, Vec<(u32, u32)>) {
    let vertices = edges.iter().map(|edge| edge.0.max(edge.1) + 1).max().unwrap();
    let outer = |edge: usize, end: u32, bit: u32| 4 * vertices + 4 * edge as u32 + 2 * end + bit;
    let mut result = Vec::new();
    for vertex in 0..vertices {
        let around: Vec<(usize, u32)> = edges
            .iter()
            .enumerate()
            .flat_map(|(index, edge)| [(index, 0, edge.0), (index, 1, edge.1)])
            .filter(|end| end.2 == vertex)
            .map(|(index, end, _)| (index, end))
            .collect();
        for (inner, bits) in [[0, 0, 0], [0, 1, 1], [1, 0, 1], [1, 1, 0]].into_iter().enumerate() {
            result.extend(around.iter().zip(bits).map(|(&(edge, end), bit)| (4 * vertex + inner as u32, outer(edge, end, bit))));
        }
    }
    for edge in 0..edges.len() {
        let cross = u32::from(twist && edge == 0);
        result.extend([0, 1].map(|bit| (outer(edge, 0, bit), outer(edge, 1, bit ^ cross))));
    }
    (4 * vertices as usize + 4 * edges.len(), result)
}

#[test]
fn hard_graphs_are_decided_or_stopped_and_never_guessed() {
    // The complete graph on 4 vertices, and a ladder of 16 rungs closed to a ring.
    let small = [(0, 1), (0, 2), (0, 3), (1, 2), (1, 3), (2, 3)];
    let rungs = 16;
    let ladder: Vec<_> = (0..rungs)
        .flat_map(|rung| {
            let next = (rung + 1) % rungs;
            [(rung, next), (rungs + rung, rungs + next), (rung, rungs + rung)]
        })
        .collect();
    for edges in [small.as_slice(), &ladder] {
        let (nets, plain) = twisted(edges, false);
        let (_, twist) = twisted(edges, true);
        assert!(matches!(outcome(nets, &plain, &plain, NO_LIMIT), Outcome::Found { guessed: true, .. }));
        assert!(!matches!(outcome(nets, &plain, &twist, 1 << 22), Outcome::Found { .. } | Outcome::Impossible { guessed: false }));
    }
    let (nets, plain) = twisted(&small, false);
    let (_, twist) = twisted(&small, true);
    assert_eq!(outcome(nets, &plain, &twist, NO_LIMIT), Outcome::Impossible { guessed: true });
    assert_eq!(outcome(nets, &plain, &twist, 10), Outcome::Stopped);
}
