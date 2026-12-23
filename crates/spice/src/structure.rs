//! Errors in the structure of a circuit, found and named before anything is solved.
//!
//! For one analysis each element is a joint, a short or an open. With positive element values, the
//! equations of an operating point have exactly one solution when two rules hold: every net reaches
//! ground through joints and shorts, and the shorts form no loop.

use std::collections::VecDeque;
use std::fmt;

use crate::circuit::{Element, Mna};

/// One analysis lists at most this many problems.
pub(crate) const MAX_PROBLEMS: usize = 16;
/// A message lists at most this many names.
const MAX_NAMES: usize = 8;
/// Once the loops of an analysis name this many elements, no further one is listed: each can lead through
/// every inductor of the circuit.
const MAX_LOOPED: usize = 1 << 16;

/// One reason why an analysis refuses a circuit.
///
/// The text of each lists at most 8 names and the number of the others.
#[derive(Debug, Clone, PartialEq)]
pub enum Problem {
    /// No element connects to net `0`.
    NoGround,
    /// Nets whose voltage nothing fixes, because no path leads from them to ground.
    NoPathToGround {
        nets: Vec<String>,
        /// The elements between these nets and the others: current sources and, without a frequency,
        /// capacitors. In the start of a transient, also inductors with an initial current.
        through: Vec<String>,
    },
    /// Elements that fix voltages around a closed loop: voltage sources and, without a frequency,
    /// inductors. In the start of a transient, also capacitors with an initial voltage.
    Loop { elements: Vec<String> },
    /// Rounding decides the value of an unknown.
    IllConditioned {
        /// A signal, such as `v(out)`. In the start of a transient, also the current of a capacitor with
        /// an initial voltage, such as `i(c1)`.
        unknown: String,
        /// For an AC analysis.
        frequency_hz: Option<f64>,
        /// How far rounded input can move the unknown, an estimate in volts or amperes. `None` when
        /// the equations are singular in `f64` or refinement does not converge.
        movement: Option<f64>,
    },
}

impl fmt::Display for Problem {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NoGround => write!(f, "no element connects to net 0, which is ground"),
            Self::NoPathToGround { nets, through } => {
                write!(f, "nothing fixes the voltage of {}: ", names("net", nets))?;
                match through.as_slice() {
                    [] => write!(f, "nothing connects to the rest of the circuit")?,
                    through => write!(f, "only {} lead to the rest of the circuit, and set no voltage here", names("", through))?,
                }
                write!(f, "; add a resistor to 0, or give a transient an initial capacitor voltage")
            }
            Self::Loop { elements } => match elements.as_slice() {
                [element] => write!(f, "{element:?} fixes the voltage between a net and itself"),
                elements => write!(f, "{} fix the voltages around a closed loop; add a resistor in series", names("", elements)),
            },
            Self::IllConditioned { unknown, frequency_hz, movement } => {
                write!(f, "rounding decides {unknown}")?;
                if let Some(frequency) = frequency_hz {
                    write!(f, " at {frequency:?} Hz")?;
                }
                match movement {
                    Some(movement) => write!(f, ": it moves by about {movement:.1e} when each element value changes by 4e-16 of itself")?,
                    None => write!(f, ": the equations are singular, or nearly so")?,
                }
                write!(f, "; the circuit is close to a resonance without loss, or its values lie too far apart")
            }
        }
    }
}

/// Quoted names after a word for their kind.
fn names(kind: &str, names: &[String]) -> String {
    let shown: Vec<_> = names.iter().take(MAX_NAMES).map(|name| format!("{name:?}")).collect();
    let kind = match (kind, names.len()) {
        ("", _) => String::new(),
        (kind, 1) => format!("{kind} "),
        (kind, _) => format!("{kind}s "),
    };
    let others = names.len() - shown.len();
    let others = if others == 0 { String::new() } else { format!(" and {others} more") };
    format!("{kind}{}{others}", shown.join(", "))
}

/// What an element does in one analysis.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Role {
    /// Its current follows from its voltage.
    Joint,
    /// Its voltage is given.
    Short,
    /// Its current is given.
    Open,
}

/// The first [`MAX_PROBLEMS`] problems of a circuit: missing ground, then nets, then loops, of which
/// there are fewer when they are long.
pub(crate) fn problems(mna: &Mna, role: impl Fn(usize, &Element) -> Role) -> Vec<Problem> {
    let ground = mna.nets.len();
    let ends = |element: &Element| element.terminals.map(|net| net.map_or(ground, |net| net as usize));
    let mut problems = Vec::new();

    let mut joined = Groups::new(ground + 1);
    for (index, element) in mna.elements.iter().enumerate() {
        if role(index, element) != Role::Open {
            let [a, b] = ends(element);
            joined.join(a, b);
        }
    }
    if mna.elements.iter().all(|element| !ends(element).contains(&ground)) {
        problems.push(Problem::NoGround);
    } else {
        // Each group without ground, numbered in the order of its first net.
        let grounded = joined.find(ground);
        let mut numbers = vec![None; ground + 1];
        let mut groups: Vec<(Vec<String>, Vec<String>)> = Vec::new();
        for (net, name) in mna.nets.iter().enumerate() {
            let root = joined.find(net);
            if root == grounded {
                continue;
            }
            let number = *numbers[root].get_or_insert_with(|| {
                groups.push(Default::default());
                groups.len() - 1
            });
            groups[number].0.push(name.clone());
        }
        for element in &mna.elements {
            let [a, b] = ends(element).map(|net| joined.find(net));
            if a != b {
                for number in [numbers[a], numbers[b]].into_iter().flatten() {
                    groups[number].1.push(element.name.clone());
                }
            }
        }
        problems.extend(groups.into_iter().take(MAX_PROBLEMS).map(|(nets, through)| Problem::NoPathToGround { nets, through }));
    }

    // The shorts that close no loop form trees. Each other short closes one loop through them.
    let mut shorted = Groups::new(ground + 1);
    let mut trees: Vec<Vec<(usize, usize)>> = vec![Vec::new(); ground + 1];
    let mut closing = Vec::new();
    for (index, element) in mna.elements.iter().enumerate() {
        if role(index, element) == Role::Short {
            let [a, b] = ends(element);
            if shorted.join(a, b) {
                trees[a].push((b, index));
                trees[b].push((a, index));
            } else if problems.len() + closing.len() < MAX_PROBLEMS {
                closing.push((index, a, b));
            }
        }
    }
    let mut looped = 0;
    for (last, from, to) in closing {
        if looped >= MAX_LOOPED {
            break;
        }
        let loop_elements = path(&trees, from, to).into_iter().chain([last]);
        let elements: Vec<_> = loop_elements.map(|index| mna.elements[index].name.clone()).collect();
        looped += elements.len();
        problems.push(Problem::Loop { elements });
    }
    problems
}

/// The elements on the way between two nets of one tree.
fn path(trees: &[Vec<(usize, usize)>], from: usize, to: usize) -> Vec<usize> {
    let mut before = vec![None; trees.len()];
    let mut waiting = VecDeque::from([to]);
    while let Some(net) = waiting.pop_front() {
        if net == from {
            break;
        }
        for &(next, element) in &trees[net] {
            if next != to && before[next].is_none() {
                before[next] = Some((net, element));
                waiting.push_back(next);
            }
        }
    }
    let mut elements = Vec::new();
    let mut net = from;
    while let Some((next, element)) = before[net] {
        elements.push(element);
        net = next;
    }
    elements
}

/// Disjoint groups of nets.
pub(crate) struct Groups {
    parents: Vec<usize>,
}

impl Groups {
    pub(crate) fn new(size: usize) -> Self {
        Self { parents: (0..size).collect() }
    }

    pub(crate) fn find(&mut self, mut net: usize) -> usize {
        while self.parents[net] != net {
            // Halving the path keeps later walks short.
            self.parents[net] = self.parents[self.parents[net]];
            net = self.parents[net];
        }
        net
    }

    /// Whether the two were apart. The lower root wins, so groups do not depend on hashing.
    pub(crate) fn join(&mut self, a: usize, b: usize) -> bool {
        let (a, b) = (self.find(a), self.find(b));
        self.parents[a.max(b)] = a.min(b);
        a != b
    }
}

#[cfg(test)]
mod tests;
