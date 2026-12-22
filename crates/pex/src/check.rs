//! The rules that hold across the nets of a file. `read_spef` and `write_spef` share them, so that
//! `write_spef` accepts only what `read_spef` would.

use std::collections::HashMap;

use crate::names::index;
use crate::{Node, Parasitics};

/// Where in [`Parasitics::nets`] a rule is broken.
#[derive(Debug, Clone, Copy)]
pub(crate) enum Entry {
    Net,
    Connection(usize),
    Capacitor(usize),
    Resistor(usize),
}

/// A broken rule.
#[derive(Debug)]
pub(crate) struct Fault {
    pub(crate) net: usize,
    pub(crate) entry: Entry,
    pub(crate) reason: String,
}

impl Fault {
    /// The reason, with the place it is about.
    pub(crate) fn describe(&self, parasitics: &Parasitics) -> String {
        format!("{}: {}", self.entry.place(self.net, parasitics), self.reason)
    }
}

impl Entry {
    /// The entry of the net at position `net`, for a message.
    pub(crate) fn place(self, net: usize, parasitics: &Parasitics) -> String {
        let net = &parasitics.nets[net];
        let entry = match self {
            Self::Net => String::new(),
            Self::Connection(at) => format!(", connection {}", net.connections[at].node.spelled(parasitics.header.delimiter)),
            Self::Capacitor(at) => format!(", capacitor {}", net.capacitors[at].id),
            Self::Resistor(at) => format!(", resistor {}", net.resistors[at].id),
        };
        format!("net {:?}{entry}", net.net)
    }
}

impl Node {
    /// The node as text, for a message.
    pub(crate) fn spelled(&self, delimiter: char) -> String {
        match self {
            Self::Port(name) => name.to_string(),
            Self::Pin { instance, pin } => format!("{instance}{delimiter}{pin}"),
            Self::Internal { net, index } => format!("{net}{delimiter}{index}"),
        }
    }
}

/// Which net each name and connection belongs to.
pub(crate) struct Index<'a> {
    nets: HashMap<&'a str, usize>,
    connections: HashMap<&'a Node, usize>,
    /// Whether any connection is a pin such as `x:1`, whose text could also be a node of net `x`.
    numbered_pins: bool,
    delimiter: char,
}

impl<'a> Index<'a> {
    /// Look up every node, and refuse nets that break a rule.
    pub(crate) fn new(parasitics: &'a Parasitics) -> Result<Self, Fault> {
        let mut found = Self { nets: HashMap::new(), connections: HashMap::new(), numbered_pins: false, delimiter: parasitics.header.delimiter };
        for (net, parasitics) in parasitics.nets.iter().enumerate() {
            if found.nets.insert(&parasitics.net, net).is_some() {
                return Err(Fault { net, entry: Entry::Net, reason: "the net has two *D_NET sections".into() });
            }
        }
        for (net, parasitics) in parasitics.nets.iter().enumerate() {
            for (at, connection) in parasitics.connections.iter().enumerate() {
                let fault = |reason: &str| Fault { net, entry: Entry::Connection(at), reason: reason.into() };
                match &connection.node {
                    Node::Internal { .. } => return Err(fault("an internal node is neither a port nor a pin")),
                    Node::Pin { instance, pin } if index(pin).is_some() => {
                        if found.nets.contains_key(&**instance) {
                            return Err(fault("this is a pin of an instance and also a node of the net with the same name"));
                        }
                        found.numbered_pins = true;
                    }
                    _ => {}
                }
                if found.connections.insert(&connection.node, net).is_some() {
                    return Err(fault("the port or pin is in *CONN twice"));
                }
            }
        }
        for (net, parasitics) in parasitics.nets.iter().enumerate() {
            for (at, capacitor) in parasitics.capacitors.iter().enumerate() {
                let nodes = [Some(&capacitor.node), capacitor.to.as_ref()];
                found.check(net, nodes, 1).map_err(|reason| Fault { net, entry: Entry::Capacitor(at), reason })?;
            }
            for (at, resistor) in parasitics.resistors.iter().enumerate() {
                let nodes = [Some(&resistor.a), Some(&resistor.b)];
                found.check(net, nodes, 2).map_err(|reason| Fault { net, entry: Entry::Resistor(at), reason })?;
            }
        }
        Ok(found)
    }

    /// The net a node is on. A net without a `*D_NET` section has none, and neither has a port or pin
    /// that no `*CONN` section lists.
    pub(crate) fn net(&self, node: &Node) -> Option<usize> {
        match node {
            Node::Internal { net, .. } => self.nets.get(&**net).copied(),
            _ => self.connections.get(node).copied(),
        }
    }

    /// Check that at least `needed` of the nodes are on `net`, and that each reads back as it is.
    fn check(&self, net: usize, nodes: [Option<&Node>; 2], needed: usize) -> Result<(), String> {
        let nodes = || nodes.into_iter().flatten();
        for node in nodes() {
            match node {
                Node::Pin { pin, .. } if index(pin).is_some() && self.net(node).is_none() => {
                    return Err(format!("{:?} reads as an internal node, because no *CONN section lists the pin", node.spelled(self.delimiter)));
                }
                Node::Internal { net, index } if self.numbered_pins => {
                    let pin = Node::Pin { instance: net.clone(), pin: index.to_string().into() };
                    if self.net(&pin).is_some() {
                        return Err(format!("{:?} reads as a pin, because a *CONN section lists it", node.spelled(self.delimiter)));
                    }
                }
                _ => {}
            }
        }
        if nodes().filter(|node| self.net(node) == Some(net)).count() >= needed {
            return Ok(());
        }
        let stray = nodes().find(|node| self.net(node) != Some(net)).map(|node| node.spelled(self.delimiter));
        Err(format!("{:?} is neither a node of this net nor in its *CONN section", stray.unwrap_or_default()))
    }
}
