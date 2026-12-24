//! What instances connect to the ports of subcircuits, where ngspice reads that in another way than it is written.
//!
//! ngspice 42 does not compare the nets of an instance with the ports of its subcircuit. It leaves out the nets that are too
//! many. If there is one too few, it takes the name of the subcircuit for the last net. Only from two too few on it stops.
//!
//! It connects a port that has the name of a global net to that net, and leaves the net that an instance connects to it open,
//! without a warning. The ground is such a net, with the names `gnd` and `0`. So a library cell with a port `gnd` on a supply
//! `vss` would be simulated as another circuit. The others are the nets of `.global` cards. Such a card counts for all
//! texts, wherever it stands, also inside a subcircuit that is placed and in a false `.if`.
//!
//! The cell can be in a file of models and its instance in the netlist, so all texts of a run are followed together. A cell that
//! is defined inside another one is known only there, and there it comes before one with that name outside. Of two definitions
//! in one place, ngspice 42 uses the first, also if that is in a branch of an `.if` that does not count, so a cell that is placed
//! may have only one. It replaces a cell that places itself some twenty times by its content. Then it stops, or uses a cell of
//! that name from outside.

use std::collections::{HashMap, HashSet};

use super::{each_card_of, nets, without_comment};
use crate::log::quoted;
use crate::ngspice::WHAT;
use crate::{Refusal, Result};

/// One text of a run.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Text<'a> {
    pub(crate) bytes: &'a [u8],
    /// The `.lib` section that ngspice reads, if the text has any.
    pub(crate) section: Option<&'a str>,
    /// What refusals call it.
    pub(crate) place: &'a str,
}

/// The most ports of subcircuits and words of instances that are followed, and the most subcircuits and different pairs of a
/// subcircuit and what it places. They take up to about 150 bytes each.
const MAX_WORDS: usize = 1 << 22;
/// The most subcircuits that are defined inside one another. To find what an instance places, each can be looked at.
const MAX_NESTED: usize = 64;

/// The names on the card of a subcircuit or an instance. They stay in the card: it can have as many as fit in a file.
struct Names<'a> {
    subcircuit: &'a str,
    count: usize,
    rest: &'a str,
    /// Whether the subcircuit is the first name, and not the last.
    is_first: bool,
}

impl<'a> Names<'a> {
    fn of_subcircuit(rest: &'a str) -> Option<Self> {
        let mut names = nets::names(rest);
        let subcircuit = names.next()?;
        Some(Self { subcircuit, count: names.count(), rest, is_first: true })
    }

    fn of_instance(rest: &'a str) -> Option<Self> {
        let mut names = nets::names(rest);
        let mut subcircuit = names.next()?;
        let (mut count, mut has_slash) = (0, false);
        for name in names {
            has_slash = subcircuit == "/";
            subcircuit = name;
            count += 1;
        }
        // Other tools write `X1 a b / s`. ngspice 42 takes the slash for one net too many, which does no harm.
        Some(Self { subcircuit, count: count - usize::from(has_slash), rest, is_first: false })
    }

    /// The ports of a subcircuit, or the nets of an instance.
    fn nets(&self) -> impl Iterator<Item = &'a str> {
        nets::names(self.rest).skip(usize::from(self.is_first)).take(self.count)
    }
}

/// A card that says how subcircuits are connected.
enum Card<'a> {
    Start(Names<'a>),
    End,
    Instance(Names<'a>),
}

/// Refuse a subcircuit that is defined twice in one place, an instance that places a subcircuit inside itself, one that has
/// another number of nets than its subcircuit has ports, and one that connects a port with the name of a global net to another
/// net. A net is the global one if it has its name, or if it is a port that all instances of its subcircuit connect to the
/// global one.
///
/// The texts have passed [`check`](super::check). A subcircuit that nothing places does not count, and one that no text defines
/// is left to ngspice, which stops. An instance in a branch of an `.if` counts, whether or not the condition holds.
pub(crate) fn refuse_misconnected(texts: &[Text<'_>]) -> Result<()> {
    refuse_within(texts, MAX_WORDS)
}

fn refuse_within(texts: &[Text<'_>], limit: usize) -> Result<()> {
    let globals = Globals::read(texts, limit)?;
    let outline = Outline::read(texts, &globals, limit)?;
    let (is_placed, inside_itself) = outline.placed();
    if let Some(second) = outline.second_definition(&is_placed) {
        return Err(refusal_of(texts, Place::Subcircuit(second), |line, card| {
            format!(
                "{}: {} is defined twice, and ngspice 42 uses the one that it reads first, also if that is in a branch of an .if that does not \
                 count; leave only one of them",
                quoted(line),
                quoted(card.subcircuit)
            )
        }));
    }
    if let Some(instance) = inside_itself {
        return Err(refusal_of(texts, Place::Instance(instance), |line, card| {
            let (line, subcircuit) = (quoted(line), quoted(card.subcircuit));
            format!("{line} places {subcircuit} inside itself, directly or by way of others, so the circuit has no end; place another subcircuit")
        }));
    }
    if let Some((instance, ports)) = outline.wrong_count(&is_placed) {
        return Err(refusal_of(texts, Place::Instance(instance), |line, card| {
            let (line, nets, subcircuit) = (quoted(line), card.count, quoted(card.subcircuit));
            format!(
                "{line}: the number of nets is {nets}, but the number of ports of {subcircuit} is {ports}. ngspice 42 does not compare them; \
                 connect one net to each port"
            )
        }));
    }
    // Few texts have a port with the name of a global net, and the others are not kept in memory.
    if !outline.has_global_port {
        return Ok(());
    }
    let Some(found) = Connections::read(texts, &globals, &outline, limit)?.on_other_nets(&is_placed) else {
        return Ok(());
    };
    Err(refusal_of(texts, Place::Instance(found.instance), |line, card| {
        let net = card.nets().nth(found.port as usize).unwrap_or_default();
        let (line, net, port, subcircuit) = (quoted(line), quoted(net), quoted(globals.name(found.global)), quoted(card.subcircuit));
        let place = format!("{line} connects {net} to the port {port} of {subcircuit}, but");
        if Globals::one_ground(found.global) == ZERO {
            format!("{place} ngspice 42 connects a port of that name to the ground and ignores the net; rename the port")
        } else {
            format!("{place} a .global card makes {port} one net everywhere, and ngspice 42 ignores the net of the instance; rename the port")
        }
    }))
}

/// The card that a refusal is about, by its number over all texts: an instance, or a subcircuit as in [`Outline`].
#[derive(Clone, Copy, PartialEq, Eq)]
enum Place {
    Instance(usize),
    Subcircuit(u32),
}

/// The refusal of a card. The texts are read again to name it.
fn refusal_of(texts: &[Text<'_>], place: Place, reason: impl Fn(&str, &Names<'_>) -> String) -> Refusal {
    let (mut instances, mut subcircuits) = (0, 0);
    for text in texts {
        let read = each_connection(text, |line, card| {
            let (this, names) = match card {
                Card::Instance(names) => {
                    instances += 1;
                    (Place::Instance(instances - 1), names)
                }
                Card::Start(names) => {
                    subcircuits += 1;
                    (Place::Subcircuit(subcircuits), names)
                }
                Card::End => return Ok(()),
            };
            if this == place { Err(reason(line, &names)) } else { Ok(()) }
        });
        if let Err(refusal) = read {
            return refusal;
        }
    }
    Refusal::unsupported(WHAT, "an instance that ngspice 42 connects in another way than it is written")
}

/// Call a function with every card in the section of a text, without comments: the card, and in lower case its first word and
/// the rest. The last word of an instance says what it places, so a comment after it would hide that.
fn each_in_section(text: &Text<'_>, mut each: impl FnMut(&str, &str, &str) -> std::result::Result<(), String>) -> Result<()> {
    let mut inside = text.section.is_none();
    each_card_of(text.bytes, text.place, without_comment, |card| {
        let lower = card.to_ascii_lowercase();
        let (head, rest) = nets::split_head(&lower);
        match head {
            ".lib" => {
                let name = rest.split_ascii_whitespace().next().unwrap_or_default();
                inside = text.section.is_some_and(|section| name.eq_ignore_ascii_case(section));
            }
            ".endl" => inside = text.section.is_none(),
            _ if inside => each(card, head, rest)?,
            _ => {}
        }
        Ok(())
    })
}

/// Call a function with every card in the section of a text that starts, ends or places a subcircuit. All names are in lower
/// case.
fn each_connection(text: &Text<'_>, mut each: impl FnMut(&str, Card<'_>) -> std::result::Result<(), String>) -> Result<()> {
    each_in_section(text, |line, head, rest| {
        let card = match head {
            ".subckt" => Names::of_subcircuit(rest).map(Card::Start),
            ".ends" => Some(Card::End),
            _ if head.starts_with('x') => Names::of_instance(rest).map(Card::Instance),
            _ => None,
        };
        card.map_or(Ok(()), |card| each(line, card))
    })
}

/// The number of the ground in [`Globals`], and of its other name.
const ZERO: u32 = 0;
const GND: u32 = 1;

/// The names of all nets that are one net everywhere, with their numbers.
struct Globals(HashMap<String, u32>);

impl Globals {
    fn read(texts: &[Text<'_>], limit: usize) -> Result<Self> {
        let mut found = HashMap::from([("0".to_owned(), ZERO), ("gnd".to_owned(), GND)]);
        for text in texts {
            each_in_section(text, |_, head, rest| {
                if head == ".global" {
                    for net in nets::globals(rest) {
                        let next = found.len() as u32;
                        found.entry(net.to_owned()).or_insert(next);
                        if found.len() > limit {
                            return Err(format!("there may be at most {limit} global nets"));
                        }
                    }
                }
                Ok(())
            })?;
        }
        Ok(Self(found))
    }

    /// One number for each net: the two names of the ground have the same.
    const fn one_ground(number: u32) -> u32 {
        if number == GND { ZERO } else { number }
    }

    fn name(&self, number: u32) -> &str {
        self.0.iter().find(|(_, other)| **other == number).map_or("", |(name, _)| name)
    }
}

/// A `.subckt` card, or the main circuit.
struct Circuit {
    /// The circuit that it is defined in.
    around: u32,
    ports: usize,
}

/// Which subcircuits there are, and what places what with how many nets. A subcircuit has the number of its card, counted over
/// all texts from 1. 0 is the main circuit.
struct Outline {
    /// The names of subcircuits, each with a number of its own.
    names: HashMap<String, u32>,
    circuits: Vec<Circuit>,
    /// The first subcircuit with a name in the circuit that it is defined in.
    defined: HashMap<(u32, u32), u32>,
    /// Those of them that are defined again in the same circuit, and the first card that does so.
    defined_again: HashMap<u32, u32>,
    /// The circuit around an instance, the name of its subcircuit and the number of its nets, and the first instance like that.
    /// However often a subcircuit places another one, that is here only once.
    instances: HashMap<(u32, u32, usize), usize>,
    /// Whether some subcircuit has a port with the name of a global net.
    has_global_port: bool,
}

impl Outline {
    fn read(texts: &[Text<'_>], globals: &Globals, limit: usize) -> Result<Self> {
        let circuits = vec![Circuit { around: 0, ports: 0 }];
        let mut found = Self {
            names: HashMap::new(),
            circuits,
            defined: HashMap::new(),
            defined_again: HashMap::new(),
            instances: HashMap::new(),
            has_global_port: false,
        };
        let mut instances = 0;
        for text in texts {
            let mut around = Vec::new();
            each_connection(text, |_, card| {
                let outer = around.last().copied().unwrap_or(0);
                match card {
                    Card::Start(names) => {
                        if around.len() == MAX_NESTED {
                            return Err(format!("at most {MAX_NESTED} subcircuits may be defined inside one another"));
                        }
                        let circuit = found.circuits.len() as u32;
                        found.circuits.push(Circuit { around: outer, ports: names.count });
                        let name = found.number_of(names.subcircuit);
                        let first = *found.defined.entry((outer, name)).or_insert(circuit);
                        if first != circuit {
                            found.defined_again.entry(first).or_insert(circuit);
                        }
                        found.has_global_port |= names.nets().any(|port| globals.0.contains_key(port));
                        around.push(circuit);
                    }
                    Card::End => drop(around.pop()),
                    Card::Instance(names) => {
                        let kind = (outer, found.number_of(names.subcircuit), names.count);
                        found.instances.entry(kind).or_insert(instances);
                        instances += 1;
                    }
                }
                if found.circuits.len() - 1 + found.instances.len() > limit {
                    return Err(format!("there may be at most {limit} subcircuits and different subcircuits in them"));
                }
                Ok(())
            })?;
        }
        Ok(found)
    }

    fn number_of(&mut self, name: &str) -> u32 {
        if let Some(number) = self.names.get(name) {
            return *number;
        }
        let number = self.names.len() as u32;
        self.names.insert(name.to_owned(), number);
        number
    }

    /// The subcircuit that a name stands for in a circuit: the one defined there, or else in the circuit around it, and so on.
    fn find(&self, mut circuit: u32, name: u32) -> Option<u32> {
        loop {
            if let Some(found) = self.defined.get(&(circuit, name)) {
                return Some(*found);
            }
            if circuit == 0 {
                return None;
            }
            circuit = self.circuits[circuit as usize].around;
        }
    }

    /// The circuits under the main circuit, which is one of them, and the first instance there that places a circuit inside itself.
    fn placed(&self) -> (HashSet<u32>, Option<usize>) {
        let below = self.instances.iter().filter_map(|(&(circuit, name, _), &instance)| Some((circuit, self.find(circuit, name)?, instance)));
        let mut below: Vec<(u32, u32, usize)> = below.collect();
        below.sort_unstable();
        let first = |circuit: u32| below.partition_point(|(other, ..)| *other < circuit);
        let mut found = HashSet::from([0]);
        let mut inside_itself: Option<usize> = None;
        // The way from the main circuit to the one that is looked at, and for each what it places next.
        let mut way = vec![(0, first(0))];
        let mut is_on_way = HashSet::from([0]);
        while let Some((circuit, next)) = way.last_mut() {
            let Some(&(_, subcircuit, instance)) = below.get(*next).filter(|(other, ..)| other == circuit) else {
                is_on_way.remove(circuit);
                way.pop();
                continue;
            };
            *next += 1;
            if is_on_way.contains(&subcircuit) {
                inside_itself = Some(inside_itself.map_or(instance, |known| known.min(instance)));
            } else if found.insert(subcircuit) {
                is_on_way.insert(subcircuit);
                way.push((subcircuit, first(subcircuit)));
            }
        }
        (found, inside_itself)
    }

    /// The first card that defines a subcircuit again that is placed under the main circuit.
    fn second_definition(&self, is_placed: &HashSet<u32>) -> Option<u32> {
        self.defined_again.iter().filter(|(first, _)| is_placed.contains(first)).map(|(_, second)| *second).min()
    }

    /// The first instance that has another number of nets than its subcircuit has ports, and the number of ports.
    fn wrong_count(&self, is_placed: &HashSet<u32>) -> Option<(usize, usize)> {
        let placed = self.instances.iter().filter(|((circuit, ..), _)| is_placed.contains(circuit));
        let wrong = placed.filter_map(|(&(circuit, name, nets), instance)| {
            let ports = self.circuits[self.find(circuit, name)? as usize].ports;
            (ports != nets).then_some((*instance, ports))
        });
        wrong.min()
    }
}

/// What the sorted `edges` lead to from `from`.
fn after<T: Copy + Ord>(edges: &[(T, T)], from: T) -> impl Iterator<Item = T> {
    let first = edges.partition_point(|(other, _)| *other < from);
    edges[first..].iter().take_while(move |(other, _)| *other == from).map(|(_, to)| *to)
}

/// What is connected to a port.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Net {
    /// The global net with this number.
    Global(u32),
    /// The port of the circuit around the instance at this position.
    Port(u32),
    /// Another net of that circuit, or not the same one for all instances.
    Other,
}

struct Instance {
    circuit: u32,
    /// 0 if no text defines it. The main circuit has no ports.
    subcircuit: u32,
    /// Where its nets start in [`Connections::nets`]. They end where those of the next instance start.
    start: usize,
}

/// What all texts together connect.
#[derive(Default)]
struct Connections {
    instances: Vec<Instance>,
    nets: Vec<Net>,
    /// The ports that have the name of a global net, by subcircuit and position, and the number of that name.
    global_ports: HashMap<(u32, u32), u32>,
}

/// An instance that connects a port with the name of a global net to another net.
struct Found {
    instance: usize,
    port: u32,
    global: u32,
}

impl Connections {
    fn read(texts: &[Text<'_>], globals: &Globals, outline: &Outline, limit: usize) -> Result<Self> {
        let mut found = Self::default();
        // The number of the last subcircuit.
        let mut last = 0;
        let mut left = limit;
        for text in texts {
            // The subcircuits around the card, each with its ports.
            let mut around: Vec<(u32, HashMap<String, u32>)> = Vec::new();
            each_connection(text, |_, card| {
                if let Card::Start(names) | Card::Instance(names) = &card {
                    left = left.checked_sub(names.count + 1).ok_or_else(|| {
                        format!(
                            "a subcircuit has a port with the name of a global net, such as gnd, and to follow what is connected to it, there may be \
                             at most {limit} ports and nets of instances"
                        )
                    })?;
                }
                match card {
                    Card::Start(names) => {
                        last += 1;
                        let mut others = HashMap::new();
                        for (at, port) in (0..).zip(names.nets()) {
                            match globals.0.get(port) {
                                Some(global) => drop(found.global_ports.insert((last, at), *global)),
                                None => drop(others.insert(port.to_owned(), at)),
                            }
                        }
                        around.push((last, others));
                    }
                    Card::End => drop(around.pop()),
                    Card::Instance(names) => {
                        let circuit = around.last().map_or(0, |(circuit, _)| *circuit);
                        let name = outline.names.get(names.subcircuit);
                        let subcircuit = name.and_then(|name| outline.find(circuit, *name)).unwrap_or(0);
                        found.instances.push(Instance { circuit, subcircuit, start: found.nets.len() });
                        let port = |net| around.last().and_then(|(_, ports)| ports.get(net)).map_or(Net::Other, |at| Net::Port(*at));
                        let net = |net| globals.0.get(net).map_or_else(|| port(net), |global| Net::Global(Globals::one_ground(*global)));
                        found.nets.extend(names.nets().map(net));
                    }
                }
                Ok(())
            })?;
        }
        Ok(found)
    }

    /// The instances under the main circuit, each with its number and with its nets by the position of their port.
    fn placed<'a>(&'a self, is_placed: &'a HashSet<u32>) -> impl Iterator<Item = (usize, &'a Instance, impl Iterator<Item = (u32, Net)>)> {
        self.instances.iter().enumerate().filter(|(_, instance)| is_placed.contains(&instance.circuit)).map(|(at, instance)| {
            let end = self.instances.get(at + 1).map_or(self.nets.len(), |next| next.start);
            (at, instance, (0..).zip(self.nets[instance.start..end].iter().copied()))
        })
    }

    /// The first instance under the main circuit that connects a port with the name of a global net to another net.
    fn on_other_nets(&self, is_placed: &HashSet<u32>) -> Option<Found> {
        // The ports by subcircuit and position: those that others are connected to, and what comes to each from outside.
        let mut passed_on = Vec::new();
        let mut pending = Vec::new();
        for (_, instance, nets) in self.placed(is_placed) {
            for (at, net) in nets {
                let port = (instance.subcircuit, at);
                match net {
                    Net::Port(outer) => passed_on.push(((instance.circuit, outer), port)),
                    net => pending.push((port, net)),
                }
            }
        }
        passed_on.sort_unstable();
        // A port changes at most twice here, first to one global net and then to `Other`.
        let mut connected: HashMap<(u32, u32), Net> = HashMap::new();
        while let Some((port, net)) = pending.pop() {
            let known = connected.get(&port).copied();
            if known == Some(net) || known == Some(Net::Other) {
                continue;
            }
            let net = if known.is_some() { Net::Other } else { net };
            connected.insert(port, net);
            pending.extend(after(&passed_on, port).map(|inner| (inner, net)));
        }

        self.placed(is_placed).find_map(|(at, instance, mut nets)| {
            nets.find_map(|(port, net)| {
                let global = *self.global_ports.get(&(instance.subcircuit, port))?;
                let net = match net {
                    // Something is connected to each port of what is placed.
                    Net::Port(outer) => *connected.get(&(instance.circuit, outer))?,
                    net => net,
                };
                (net != Net::Global(Globals::one_ground(global))).then_some(Found { instance: at, port, global })
            })
        })
    }
}

#[cfg(test)]
mod tests;
