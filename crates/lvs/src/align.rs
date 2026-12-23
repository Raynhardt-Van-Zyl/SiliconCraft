//! Pair as much of two different circuits as possible, to describe the difference.
//!
//! Nothing here decides a verdict: a wrong pair makes a report longer, and never turns a mismatch into a
//! match. The pairs grow outwards from ports and from places that look alike on both sides only once. A
//! pair of devices is made when all connections known so far agree, and pairs with the most evidence come
//! first, so that one wrong connection does not spread. Where several devices fit equally well, as in a
//! memory array, one is picked and the growth goes on from there. What remains is paired in spite of
//! differences.

use std::cmp::Reverse;
use std::collections::{BinaryHeap, HashMap};
use std::hash::{DefaultHasher, Hash, Hasher};

use crate::partition::Graph;
use crate::problem::{END_LABELS, Level, Problem};

/// For each device and each net of each side, its partner on the other side.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Pairing {
    pub(crate) devices: [Vec<Option<u32>>; 2],
    pub(crate) nets: [Vec<Option<u32>>; 2],
}

impl Pairing {
    /// A pairing without gaps, from the image of each layout device and net.
    pub(crate) fn complete(devices: &[u32], nets: &[u32]) -> Self {
        let both = |images: &[u32]| {
            let mut back = vec![None; images.len()];
            images.iter().zip(0..).for_each(|(&image, vertex)| back[image as usize] = Some(vertex));
            [images.iter().copied().map(Some).collect(), back]
        };
        Self { devices: both(devices), nets: both(nets) }
    }
}

/// How far around a vertex to look for places that look alike.
const RADIUS: usize = 6;
/// Evidence is a fraction of the terminals of a device or net, in this unit.
const WHOLE: u64 = 1 << 20;
/// Nets with more terminals than this are not compared terminal by terminal.
const LARGE: usize = 256;
/// The most passes over all devices to pair them in spite of a difference.
const PASSES: usize = 100;
/// The most steps to spend on guesses, and about the most on those passes. After that the rest stays unpaired.
const STEPS: usize = 1 << 27;

/// The partner of the net at each terminal of a device, as a schematic vertex, sorted by label. Unused
/// places come last.
type Known = [(u32, Option<u32>); 4];

/// Pair devices and nets. With `anchored`, nets with one name are partners from the start. Otherwise port
/// names are not used at all.
pub(crate) fn align(problem: &Problem<'_>, anchored: bool) -> Pairing {
    let first_net = [0, 1].map(|side| problem.device_count(side) as u32);
    let graphs = problem.graphs(false);
    let mut pairs = Pairs {
        first_net,
        classes: problem.device_classes(Level::Merged),
        elements: problem.device_classes(Level::Element),
        partner: [0, 1].map(|side| vec![None; problem.device_count(side) + problem.circuits[side].nets.len()]),
        same_name: problem.same_names(),
        surroundings: surroundings(&graphs, problem.colours(Level::Merged, anchored)),
        graphs,
        votes: HashMap::new(),
        heap: BinaryHeap::new(),
        guesses: BinaryHeap::new(),
        steps: 0,
    };
    for &(layout, schematic) in problem.common.iter().filter(|_| anchored) {
        pairs.pair(first_net[0] + layout, first_net[1] + schematic);
    }
    for radius in (1..=RADIUS).rev() {
        // One terminal more or less is enough to make a net look like its neighbour at the shortest radius.
        if radius == 1 {
            pairs.grow();
        }
        for (layout, schematic) in pairs.alike(radius) {
            if let ([layout], [schematic]) = (layout.as_slice(), schematic.as_slice()) {
                pairs.pair(*layout, *schematic);
            } else if layout.len() == schematic.len() {
                pairs.guesses.push((radius as u64, Reverse(layout.len()), Reverse(Guess::Alike(layout, schematic))));
            }
        }
    }

    let vertices = pairs.partner[0].len() + pairs.partner[1].len();
    let mut passes = PASSES.min(STEPS / vertices.max(1));
    loop {
        pairs.grow();
        if pairs.guess(WHOLE / 4) {
            continue;
        }
        let pass = passes > 0;
        passes = passes.saturating_sub(1);
        if !(pass && pairs.pair_different_devices() || pairs.guess(0) || pass && pairs.pair_similar_nets()) {
            break;
        }
    }

    let [layout, schematic] = pairs.partner;
    let split = |mut devices: Vec<Option<u32>>, side: usize| {
        let nets = devices.split_off(first_net[side] as usize);
        (devices, nets.into_iter().map(|partner| partner.map(|net| net - first_net[1 - side])).collect())
    };
    let ((devices, nets), (devices_back, nets_back)) = (split(layout, 0), split(schematic, 1));
    Pairing { devices: [devices, devices_back], nets: [nets, nets_back] }
}

/// Hashes of the surroundings of every vertex, for each radius from 0 to [`RADIUS`]. Equal hashes almost
/// always mean equal surroundings, which is enough here.
fn surroundings(graphs: &[Graph; 2], colours: [Vec<u32>; 2]) -> Vec<[Vec<u64>; 2]> {
    let hash = |value: (u64, u64)| {
        let mut hasher = DefaultHasher::new();
        value.hash(&mut hasher);
        hasher.finish()
    };
    let mut all = vec![colours.map(|colours| colours.into_iter().map(u64::from).collect::<Vec<_>>())];
    for radius in 0..RADIUS {
        all.push([0, 1].map(|side| {
            let inner: &[u64] = &all[radius][side];
            let around = |vertex: u32| {
                let edges = graphs[side].edges(vertex).iter();
                edges.fold(0_u64, |sum, &(other, label)| sum.wrapping_add(hash((inner[other as usize], u64::from(label)))))
            };
            inner.iter().zip(0..).map(|(&own, vertex)| hash((own, around(vertex)))).collect()
        }));
    }
    all
}

/// A choice between pairs that fit equally well.
#[derive(Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Guess {
    /// Layout and schematic vertices of one kind.
    Alike(Vec<u32>, Vec<u32>),
    /// Two paired devices whose ends could correspond either way.
    Ends(u32, u32),
}

struct Pairs {
    graphs: [Graph; 2],
    /// Vertices before this are devices.
    first_net: [u32; 2],
    classes: [Vec<u32>; 2],
    elements: [Vec<u32>; 2],
    partner: [Vec<Option<u32>>; 2],
    /// For each layout vertex, a schematic vertex with its name.
    same_name: Vec<Option<u32>>,
    surroundings: Vec<[Vec<u64>; 2]>,
    /// For two nets, how many paired terminals say that they are partners, and how many of all their
    /// terminals have the same role on a device of the same class.
    votes: HashMap<(u32, u32), (u64, u64)>,
    /// Pairs that follow from others, those with the most evidence first and then in layout order.
    heap: BinaryHeap<(u64, Reverse<(u32, u32)>)>,
    /// Choices to make when nothing follows: by evidence, then with the fewest possibilities.
    guesses: BinaryHeap<(u64, Reverse<usize>, Reverse<Guess>)>,
    /// Pairs looked at for guesses so far.
    steps: usize,
}

impl Pairs {
    fn is_open(&self, side: usize, vertex: u32) -> bool {
        self.partner[side][vertex as usize].is_none()
    }

    fn both_open(&self, layout: u32, schematic: u32) -> bool {
        self.is_open(0, layout) && self.is_open(1, schematic)
    }

    /// Make a pair and note what it says about its neighbours.
    fn pair(&mut self, layout: u32, schematic: u32) {
        if !self.both_open(layout, schematic) {
            return;
        }
        self.partner[0][layout as usize] = Some(schematic);
        self.partner[1][schematic as usize] = Some(layout);
        if layout < self.first_net[0] {
            self.vote(layout, schematic, false);
            return;
        }

        let mut open: Vec<((u32, Known), usize, u32)> = Vec::new();
        let mut paired = Vec::new();
        for (side, net) in [(0, layout), (1, schematic)] {
            for &(device, _) in self.graphs[side].edges(net) {
                match self.partner[side][device as usize] {
                    None => open.push(((self.classes[side][device as usize], self.known(side, device)), side, device)),
                    Some(partner) if side == 0 => paired.push((device, partner)),
                    Some(_) => {}
                }
            }
        }
        paired.dedup();
        for (device, partner) in paired {
            self.vote(device, partner, true);
        }
        // Devices with this net and equal in class and in the connections known so far.
        open.sort_unstable();
        open.dedup();
        for group in open.chunk_by(|a, b| a.0 == b.0) {
            let (left, right) = group.split_at(group.partition_point(|entry| entry.1 == 0));
            let (Some((_, _, first)), false) = (left.first(), right.is_empty()) else { continue };
            let agreeing = group[0].0.1.iter().filter(|(_, net)| net.is_some()).count() as u64;
            let evidence = agreeing * WHOLE / self.graphs[0].edges(*first).len() as u64;
            // If all connections are known, equal devices are parallel, and which is which does not matter.
            if evidence == WHOLE || (left.len(), right.len()) == (1, 1) {
                self.heap.extend(left.iter().zip(right).map(|(a, b)| (WHOLE + evidence, Reverse((a.2, b.2)))));
            } else {
                let vertices = |entries: &[((u32, Known), usize, u32)]| entries.iter().map(|entry| entry.2).collect::<Vec<_>>();
                self.guesses.push((evidence, Reverse(group.len()), Reverse(Guess::Alike(vertices(left), vertices(right)))));
            }
        }
    }

    /// Pair everything that follows from the pairs made so far.
    fn grow(&mut self) {
        while let Some((_, Reverse((layout, schematic)))) = self.heap.pop() {
            // More may be known about two devices by now.
            if self.agree(layout, schematic) {
                self.pair(layout, schematic);
            }
        }
    }

    /// Whether nothing known so far speaks against this pair.
    fn agree(&self, layout: u32, schematic: u32) -> bool {
        layout >= self.first_net[0] || self.known(0, layout) == self.known(1, schematic)
    }

    fn known(&self, side: usize, device: u32) -> Known {
        let mut known = [(u32::MAX, None); 4];
        for (place, &(net, label)) in known.iter_mut().zip(self.graphs[side].edges(device)) {
            let partner = self.partner[side][net as usize];
            *place = (label, if side == 0 { partner } else { partner.map(|_| net) });
        }
        known.sort_unstable();
        known
    }

    /// Two paired devices say that the nets at each role are partners. For two ends that can change places,
    /// that is clear once one of them is known. `ends` limits this to those.
    fn vote(&mut self, layout: u32, schematic: u32, ends: bool) {
        let mut labels: Vec<u32> = self.graphs[0].edges(layout).iter().map(|&(_, label)| label).collect();
        labels.sort_unstable();
        for group in labels.chunk_by(|a, b| a == b).filter(|group| !ends || group.len() > 1) {
            let (left, right) = self.undecided_nets(layout, schematic, group[0]);
            let (net, other, count) = match (left.as_slice(), right.as_slice()) {
                (&[net], &[other]) => (net, other, 1),
                (&[net, same], &[other, too]) if net == same && other == too => (net, other, 2),
                (&[_, _], &[_, _]) => {
                    self.guesses.push((WHOLE, Reverse(2), Reverse(Guess::Ends(layout, schematic))));
                    continue;
                }
                _ => continue,
            };
            if self.both_open(net, other) {
                let (known, similar) = self.votes.get(&(net, other)).copied().unwrap_or_else(|| (0, self.similar_terminals(net, other, LARGE)));
                self.votes.insert((net, other), (known + count, similar));
                let terminals = self.graphs[0].edges(net).len().max(self.graphs[1].edges(other).len()) as u64;
                self.heap.push(((known + count + similar) * WHOLE / terminals, Reverse((net, other))));
            }
        }
    }

    /// The nets that two devices have at terminals with this label, without those that are partners.
    fn undecided_nets(&self, layout: u32, schematic: u32, label: u32) -> (Vec<u32>, Vec<u32>) {
        let nets = |side: usize, device: u32| -> Vec<u32> {
            self.graphs[side].edges(device).iter().filter(|edge| edge.1 == label).map(|edge| edge.0).collect()
        };
        let (mut left, mut right) = (nets(0, layout), nets(1, schematic));
        left.retain(|&net| {
            let place = self.partner[0][net as usize].and_then(|partner| right.iter().position(|&other| other == partner));
            place.map(|place| right.remove(place)).is_none()
        });
        (left, right)
    }

    /// Start where nothing else shows a way: with the largest open nets, if they are alike for the most part.
    fn pair_similar_nets(&mut self) -> bool {
        let largest = |side: usize| {
            let nets = (self.first_net[side]..self.partner[side].len() as u32).filter(|&net| self.is_open(side, net));
            nets.max_by_key(|&net| (self.graphs[side].edges(net).len(), Reverse(net)))
        };
        let (Some(layout), Some(schematic)) = (largest(0), largest(1)) else { return false };
        let terminals = self.graphs[0].edges(layout).len().max(self.graphs[1].edges(schematic).len());
        if 2 * self.similar_terminals(layout, schematic, usize::MAX) <= terminals as u64 {
            return false;
        }
        self.pair(layout, schematic);
        true
    }

    /// The number of terminals on two nets that can be matched by role and class. 0 for nets with more than
    /// `limit` terminals.
    fn similar_terminals(&self, layout: u32, schematic: u32, limit: usize) -> u64 {
        if self.graphs[0].edges(layout).len().max(self.graphs[1].edges(schematic).len()) > limit {
            return 0;
        }
        let terminals = |side: usize, net: u32| {
            let edges = self.graphs[side].edges(net).iter();
            let mut terminals: Vec<_> = edges.map(|&(device, label)| (self.classes[side][device as usize], label)).collect();
            terminals.sort_unstable();
            terminals
        };
        let mut others = terminals(1, schematic).into_iter().peekable();
        let same = terminals(0, layout).into_iter().filter(|terminal| {
            while others.next_if(|other| other < terminal).is_some() {}
            others.next_if_eq(terminal).is_some()
        });
        same.count() as u64
    }

    /// Settle one choice that has at least this much evidence. `false` if there is none.
    fn guess(&mut self, evidence: u64) -> bool {
        while let Some(guess) = self.guesses.pop() {
            if guess.0 < evidence || self.steps > STEPS {
                self.guesses.push(guess);
                return false;
            }
            let (evidence, size, Reverse(guess)) = guess;
            match guess {
                Guess::Ends(layout, schematic) => {
                    let (left, right) = self.undecided_nets(layout, schematic, END_LABELS);
                    if let (&[a, b], &[x, y]) = (left.as_slice(), right.as_slice())
                        && self.both_open(a, x)
                        && self.both_open(b, y)
                    {
                        let turned = self.likeness(a, y) + self.likeness(b, x) > self.likeness(a, x) + self.likeness(b, y);
                        self.pair(a, if turned { y } else { x });
                        return true;
                    }
                }
                Guess::Alike(mut left, mut right) => {
                    left.retain(|&vertex| self.is_open(0, vertex));
                    right.retain(|&vertex| self.is_open(1, vertex));
                    self.steps += left.len() + right.len();
                    let Some((&layout, rest)) = left.split_first() else { continue };
                    let fitting = right.iter().filter(|&&schematic| self.agree(layout, schematic));
                    let best =
                        fitting.max_by_key(|&&schematic| (self.likeness(layout, schematic), self.same_name[layout as usize] == Some(schematic)));
                    let best = best.copied();
                    if !rest.is_empty() && !right.is_empty() {
                        self.guesses.push((evidence, size, Reverse(Guess::Alike(rest.to_vec(), right))));
                    }
                    if let Some(schematic) = best {
                        self.pair(layout, schematic);
                        return true;
                    }
                }
            }
        }
        false
    }

    /// The largest radius up to which the surroundings of two vertices are equal.
    fn likeness(&self, layout: u32, schematic: u32) -> usize {
        self.surroundings.iter().take_while(|colours| colours[0][layout as usize] == colours[1][schematic as usize]).count()
    }

    /// Pair devices whose class or connections differ, the smallest differences first. `false` if there are
    /// none left that resemble each other.
    fn pair_different_devices(&mut self) -> bool {
        // The number of terminals that may disagree, and whether the class may.
        [(0, false), (0, true), (1, false), (1, true), (2, false), (2, true)]
            .into_iter()
            .any(|(disagreeing, any_class)| self.pair_similar(disagreeing, any_class))
    }

    /// Pair open devices with equal nets at all but `disagreeing` terminals. If some disagree, only when no
    /// other device fits as well.
    fn pair_similar(&mut self, disagreeing: usize, any_class: bool) -> bool {
        let mut keys: Vec<((u32, Known), usize, u32)> = Vec::new();
        for side in [0, 1] {
            let classes = if any_class { &self.elements } else { &self.classes };
            for device in (0..self.first_net[side]).filter(|&device| self.is_open(side, device)) {
                let terminals = self.graphs[side].edges(device).len();
                for left_out in 0_u32..1 << terminals {
                    if left_out.count_ones() as usize != disagreeing || terminals < 2 * disagreeing {
                        continue;
                    }
                    let mut known = self.known(side, device);
                    let kept = |place: usize| left_out & 1 << place == 0;
                    if (0..terminals).any(|place| kept(place) && known[place].1.is_none()) {
                        continue;
                    }
                    known.iter_mut().enumerate().filter(|(place, _)| !kept(*place)).for_each(|(_, terminal)| terminal.1 = None);
                    known.sort_unstable();
                    keys.push(((classes[side][device as usize], known), side, device));
                }
            }
        }
        keys.sort_unstable();
        keys.dedup();
        let mut progress = false;
        for group in keys.chunk_by(|a, b| a.0 == b.0) {
            let (layout, schematic) = group.split_at(group.partition_point(|key| key.1 == 0));
            if disagreeing > 0 && (layout.len(), schematic.len()) != (1, 1) {
                continue;
            }
            for (layout, schematic) in layout.iter().zip(schematic) {
                progress |= self.both_open(layout.2, schematic.2);
                self.pair(layout.2, schematic.2);
            }
        }
        progress
    }

    /// The open vertices with equal surroundings, where both sides have some.
    fn alike(&self, radius: usize) -> Vec<(Vec<u32>, Vec<u32>)> {
        let colours = &self.surroundings[radius];
        let open =
            |side: usize| (0..self.partner[side].len() as u32).filter(move |&vertex| self.is_open(side, vertex)).map(move |vertex| (side, vertex));
        let mut sorted: Vec<(u64, usize, u32)> =
            open(0).chain(open(1)).map(|(side, vertex)| (colours[side][vertex as usize], side, vertex)).collect();
        sorted.sort_unstable();
        let groups = sorted.chunk_by(|a, b| a.0 == b.0).map(|group| {
            let (layout, schematic) = group.split_at(group.partition_point(|entry| entry.1 == 0));
            let vertices = |entries: &[(u64, usize, u32)]| entries.iter().map(|entry| entry.2).collect::<Vec<_>>();
            (vertices(layout), vertices(schematic))
        });
        groups.filter(|(layout, schematic)| !layout.is_empty() && !schematic.is_empty()).collect()
    }
}
