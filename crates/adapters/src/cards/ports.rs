//! Ports that ngspice connects to the ground because of their name.
//!
//! ngspice 42 connects a port `gnd` or `0` of a subcircuit to the ground, and leaves the net that an instance connects to it
//! open, without a warning. So a library cell with a port `gnd` on a supply `vss` would be simulated as another circuit. The
//! cell can be in a file of models and its instance in the netlist, so all texts of a run are followed together.

use std::collections::{HashMap, HashSet};

use siliconcraft_netlist::is_ground;

use super::{each_card_of, possible_nets, without_comment};
use crate::Result;
use crate::log::quoted;

/// One text of a run.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Text<'a> {
    pub(crate) bytes: &'a [u8],
    /// The `.lib` section that ngspice reads, if the text has any.
    pub(crate) section: Option<&'a str>,
    /// What refusals call it.
    pub(crate) place: &'a str,
}

/// The most ports of subcircuits and words of instances that are followed. They take up to about 100 bytes each.
const MAX_WORDS: usize = 1 << 22;

/// A net on the line of an instance that is the ground by its name, and one that belongs to the circuit around it. Any
/// other number is the position of a port of that circuit.
const GROUND: u32 = u32::MAX;
const INNER: u32 = u32::MAX - 1;

/// A card that says how subcircuits are connected.
enum Card<'a> {
    Start { name: &'a str, ports: &'a [&'a str] },
    End,
    Instance { nets: &'a [&'a str], subcircuit: &'a str },
}

/// Refuse an instance that connects a port `gnd` or `0` to a net that is not the ground. A net is the ground if it has one of
/// these names, or if it is a port that all instances of its subcircuit connect to the ground.
///
/// The texts have passed [`check`](super::check). A subcircuit that nothing places does not count. Both branches of an `.if`
/// do, and so do all subcircuits that have one name, so a text with those can be refused although ngspice would use the
/// other one.
pub(crate) fn refuse_ground_ports(texts: &[Text<'_>]) -> Result<()> {
    refuse_within(texts, MAX_WORDS)
}

fn refuse_within(texts: &[Text<'_>], limit: usize) -> Result<()> {
    // Few texts have such a port, and the others are not kept in memory.
    let mut has_ports = false;
    for text in texts {
        each_in_section(text, |_, head, rest| {
            has_ports |= head == ".subckt" && words(head, rest).skip(1).any(is_ground);
            Ok(())
        })?;
    }
    if !has_ports {
        return Ok(());
    }
    let Some(found) = Connections::read(texts, limit)?.on_other_nets() else {
        return Ok(());
    };

    // Read again to the instance with this number, to name it.
    let mut instances = 0;
    for text in texts {
        each_connection(text, limit, |line, card| {
            let Card::Instance { nets, subcircuit } = card else { return Ok(()) };
            instances += 1;
            if instances <= found.instance {
                return Ok(());
            }
            let net = nets.get(found.port as usize).copied().unwrap_or_default();
            let (line, net, port, subcircuit) = (quoted(line), quoted(net), if found.is_zero { "0" } else { "gnd" }, quoted(subcircuit));
            Err(format!(
                "{line} connects {net} to the port {port:?} of {subcircuit}, but ngspice 42 connects a port of that name to the ground and ignores \
                 the net; rename the port"
            ))
        })?;
    }
    Ok(())
}

/// Call a function with every card in the section of a text, without comments: the card, and in lower case its first word and
/// the rest. The last word of an instance says what it places, so a comment after it would hide that.
fn each_in_section(text: &Text<'_>, mut each: impl FnMut(&str, &str, &str) -> std::result::Result<(), String>) -> Result<()> {
    let mut inside = text.section.is_none();
    each_card_of(text.bytes, text.place, without_comment, |card| {
        let lower = card.to_ascii_lowercase();
        // ngspice ends the name of an instance at a bracket or comma as well: `X1,a b s` is `X1 a b s`.
        let (head, rest) = lower.split_at(lower.find([' ', '\t', '(', ',']).unwrap_or(lower.len()));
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

/// The names on the card of an instance or subcircuit, without its parameters.
fn words<'a>(head: &str, rest: &'a str) -> impl Iterator<Item = &'a str> {
    possible_nets(head, rest).flat_map(|word| word.split(['(', ')'])).filter(|word| !matches!(*word, "" | "params:"))
}

/// Call a function with every card in the section of a text that starts, ends or places a subcircuit. All names are in lower
/// case.
fn each_connection(text: &Text<'_>, limit: usize, mut each: impl FnMut(&str, Card<'_>) -> std::result::Result<(), String>) -> Result<()> {
    each_in_section(text, |card, head, rest| {
        let words = || {
            let words: Vec<&str> = words(head, rest).take(limit.saturating_add(1)).collect();
            if words.len() > limit { Err(too_many(limit)) } else { Ok(words) }
        };
        match head {
            ".subckt" => {
                if let Some((name, ports)) = words()?.split_first() {
                    each(card, Card::Start { name, ports })?;
                }
            }
            ".ends" => each(card, Card::End)?,
            _ if head.starts_with('x') => {
                if let Some((subcircuit, nets)) = words()?.split_last() {
                    each(card, Card::Instance { nets, subcircuit })?;
                }
            }
            _ => {}
        }
        Ok(())
    })
}

fn too_many(limit: usize) -> String {
    format!("a subcircuit has a port gnd, and to follow what is connected to it, there may be at most {limit} ports and nets of instances")
}

struct Instance {
    /// The subcircuit that it is in. 0 is the main circuit.
    circuit: u32,
    subcircuit: u32,
    /// Where its nets start in [`Connections::nets`]. They end where those of the next instance start.
    start: usize,
}

/// What all texts together connect. Subcircuits are numbers, in the order in which their names are first seen.
#[derive(Default)]
struct Connections {
    instances: Vec<Instance>,
    nets: Vec<u32>,
    /// The ports that are the ground, by subcircuit and position, and whether they are called `0`.
    ground_ports: HashMap<(u32, u32), bool>,
}

/// An instance that connects a port with the name of the ground to another net.
struct Found {
    instance: usize,
    port: u32,
    is_zero: bool,
}

impl Connections {
    fn read(texts: &[Text<'_>], limit: usize) -> Result<Self> {
        let mut found = Self::default();
        let mut numbers: HashMap<String, u32> = HashMap::new();
        let mut number = |name: &str| {
            let next = numbers.len() as u32 + 1;
            *numbers.entry(name.to_owned()).or_insert(next)
        };
        let mut left = limit;
        for text in texts {
            // The subcircuits around the card, each with its ports.
            let mut around: Vec<(u32, HashMap<String, u32>)> = Vec::new();
            each_connection(text, limit, |_, card| {
                let words = match &card {
                    Card::Start { ports, .. } => ports.len() + 1,
                    Card::End => 0,
                    Card::Instance { nets, .. } => nets.len() + 1,
                };
                left = left.checked_sub(words).ok_or_else(|| too_many(limit))?;
                match card {
                    Card::Start { name, ports } => {
                        let circuit = number(name);
                        let (grounds, others): (Vec<_>, Vec<_>) = (0..).zip(ports).partition(|(_, port)| is_ground(port));
                        found.ground_ports.extend(grounds.into_iter().map(|(at, port)| ((circuit, at), *port == "0")));
                        around.push((circuit, others.into_iter().map(|(at, port)| ((*port).to_owned(), at)).collect()));
                    }
                    Card::End => drop(around.pop()),
                    Card::Instance { nets, subcircuit } => {
                        let ports = around.last().map(|(_, ports)| ports);
                        let circuit = around.last().map_or(0, |(circuit, _)| *circuit);
                        found.instances.push(Instance { circuit, subcircuit: number(subcircuit), start: found.nets.len() });
                        found.nets.extend(
                            nets.iter().map(
                                |net| {
                                    if is_ground(net) { GROUND } else { ports.and_then(|ports| ports.get(*net)).copied().unwrap_or(INNER) }
                                },
                            ),
                        );
                    }
                }
                Ok(())
            })?;
        }
        Ok(found)
    }

    /// The nets of an instance, each with the position of its port.
    fn nets(&self, instance: usize) -> impl Iterator<Item = (u32, u32)> {
        let start = self.instances[instance].start;
        let end = self.instances.get(instance + 1).map_or(self.nets.len(), |next| next.start);
        (0..).zip(self.nets[start..end].iter().copied())
    }

    /// The first instance under the main circuit that connects a ground port to another net.
    fn on_other_nets(&self) -> Option<Found> {
        // Everything under the main circuit.
        let mut below: Vec<(u32, u32)> = self.instances.iter().map(|instance| (instance.circuit, instance.subcircuit)).collect();
        let is_placed = reached(&mut below, vec![0]);

        // The ports that some instance connects to another net than the ground, by subcircuit and position.
        let mut passed_on = Vec::new();
        let mut elsewhere = Vec::new();
        for (at, instance) in self.instances.iter().enumerate().filter(|(_, instance)| is_placed.contains(&instance.circuit)) {
            for (port, net) in self.nets(at) {
                match net {
                    GROUND => {}
                    INNER => elsewhere.push((instance.subcircuit, port)),
                    outer => passed_on.push(((instance.circuit, outer), (instance.subcircuit, port))),
                }
            }
        }
        let is_elsewhere = reached(&mut passed_on, elsewhere);

        self.instances.iter().enumerate().filter(|(_, instance)| is_placed.contains(&instance.circuit)).find_map(|(at, instance)| {
            self.nets(at).find_map(|(port, net)| {
                let is_zero = *self.ground_ports.get(&(instance.subcircuit, port))?;
                let is_other = net == INNER || net != GROUND && is_elsewhere.contains(&(instance.circuit, net));
                is_other.then_some(Found { instance: at, port, is_zero })
            })
        })
    }
}

/// Everything that `edges` lead to from `start`, which counts as well. The edges of each are looked at once.
fn reached<T: Copy + Ord + std::hash::Hash>(edges: &mut [(T, T)], mut start: Vec<T>) -> HashSet<T> {
    edges.sort_unstable();
    let mut found = HashSet::new();
    start.retain(|from| found.insert(*from));
    let mut pending = start;
    while let Some(from) = pending.pop() {
        let first = edges.partition_point(|(other, _)| *other < from);
        pending.extend(edges[first..].iter().take_while(|(other, _)| *other == from).map(|(_, to)| *to).filter(|to| found.insert(*to)));
    }
    found
}

#[cfg(test)]
mod tests;
