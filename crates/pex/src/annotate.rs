//! Parasitics into a netlist.

use std::collections::{HashMap, HashSet};

use siliconcraft_netlist::{DeviceInstance, Netlist, Subcircuit, is_ground, net_key};

use crate::check::{Entry, Index};
use crate::decimal::Decimal;
use crate::names::{MAX_LENGTH, levels};
use crate::{Name, Node, Parasitics, Refusal, Result, locate};

const WHAT: &str = "pex::back_annotate";

/// The limit on the text that annotation adds: 1 GiB, counting [`ITEM_BYTES`] on top of each word, as
/// `siliconcraft_netlist::flatten` does.
const MAX_BYTES: usize = 1 << 30;
/// About what one word takes besides its text: a `String` and its allocation.
const ITEM_BYTES: usize = 64;

/// A netlist with the parasitics of one subcircuit added by [`back_annotate`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Annotated {
    /// The netlist given, with only that subcircuit changed.
    pub netlist: Netlist,
    /// The nets of the subcircuit that have no `*D_NET` section. They are still ideal wires.
    pub ideal_nets: Vec<String>,
    /// The nets whose stated total is not the sum of their capacitors. The netlist has the capacitors.
    pub total_differences: Vec<TotalDifference>,
}

/// A net whose stated total capacitance differs from the capacitors listed for it, in femtofarads.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TotalDifference {
    pub net: String,
    pub stated: String,
    pub listed: String,
}

/// Replace the nets of one subcircuit by their RC networks, for simulation after layout.
///
/// The devices and instances directly in `subcircuit` get the parasitics. What is inside its instances
/// stays as it is, so to annotate a hierarchy with a transistor-level SPEF file, flatten it first.
/// Capacitors to ground go to `ground`, which is `0`, `gnd` or a net of the subcircuit without a `*D_NET`
/// section. The design named in the header and the lists of power and ground nets are not compared with
/// the netlist.
///
/// # Ground
///
/// `0` and `gnd` are one net, in the netlist, in the SPEF and as `ground`, as [`is_ground`] says. The result calls it as the
/// subcircuit does first, and `0` if that does not use it. Two consequences of how ngspice 42 reads the names:
///
/// - The ground can only have resistors where it is a port of the subcircuit. That port stays the ground, and capacitors to
///   ground go there and not behind its resistors. A ground that is no port and has only capacitors stays one net.
/// - A port `gnd` of an instance cannot get resistors in front of it. ngspice connects the port to the ground whatever the
///   instance says, so they would have no effect.
///
/// # How names correspond
///
/// Case does not matter, as in SPICE.
///
/// - Net `X1/n` of the SPEF is net `X1.n`: levels of hierarchy are joined with `.`, as
///   [`flatten`](siliconcraft_netlist::flatten) does.
/// - Instance `X1/M1` is the device or instance `X1.M1`, or `M.X1.M1`, which is what `flatten` calls it.
/// - A port is the port of the subcircuit with that name.
/// - The pins of an `X` instance are the ports of its subcircuit, which has to be in `netlist`.
/// - The pins of a device are, by position: `D` `G` `S` `B` of an `M`, `C` `B` `E` `S` of a `Q`, `A` `K`
///   of a `D`, and `1` `2` of an `R`, `C` or `L`. The full words work too: `DRAIN`, `GATE`, `SOURCE`,
///   `BULK`, `COLLECTOR`, `BASE`, `EMITTER`, `SUBSTRATE`, `ANODE` and `CATHODE`.
///
/// # What is added
///
/// A net with resistors becomes one net for each of its nodes:
///
/// - the port, if there is one, keeps the name of the net. Without a port no net has that name any more;
/// - the pin at the gate of `M1` on net `n1` is `n1:M1:G`, and the gate is connected to it;
/// - internal node 3 is `n1:3`.
///
/// A net without resistors stays one net, and its capacitors are connected to it.
///
/// Resistor 7 of net `n1` is the device `R.n1.7` and capacitor 7 is `C.n1.7`, with the value in ohms or in
/// femtofarads (`0.25f`). They follow the devices of the subcircuit, net by net in the order of
/// `parasitics`. Each keeps all its digits, and
/// [`parse_spice_number`](siliconcraft_netlist::parse_spice_number) reads every one exactly. In farads a capacitor
/// can need 33 places after the point, which is more than the 18 of `siliconcraft-units`. A resistor of 0 ohms is
/// added as it is, and what a simulator makes of it is up to the simulator. The load of a port or pin is not added,
/// because the model of the device has it.
///
/// A capacitor between two nets is listed by both. The two are paired and one is added, named after the
/// net that comes first. If the other net has no `*D_NET` section, the capacitor goes to that ideal net.
///
/// Directives stay as they are. A `.save` or `.ic` that names a net inside the subcircuit does not find it any more
/// if the net is split and is no port.
///
/// # Refusals
///
/// - A net, instance, pin or port without a counterpart in the subcircuit, or a pin or port on another
///   net there. In the same way, each terminal and port on an annotated net has to be in its `*CONN`
///   section. `*PORTS` can leave out ports, such as the supplies.
/// - Two SPEF names that stand for one net, pin or port, such as `a` and `A`, and a port that is in `*PORTS`
///   twice.
/// - The far end `x:1` of a coupling capacitor, if no `*CONN` section has it and the subcircuit has both a net
///   `x` without a `*D_NET` section and an element `x` with a pin `1`.
/// - A net with resistors that do not connect all its nodes, which would leave part of it open.
/// - Two annotated nets that do not list the same capacitors between them.
/// - A net with resistors that is the ground, is in `netlist.globals` or has a name ending in `!`, and is not a port. Tools
///   connect it to nets elsewhere by its name, and the nodes would no longer have that.
/// - A port `gnd` of an instance on a net with resistors. Flatten the netlist first, or rename the port.
/// - An annotated net with an independent source on it, since a layout has none.
/// - A new name that is already in use, and more than 1 GiB of added text, counting 64 bytes on top of each word.
pub fn back_annotate(netlist: &Netlist, subcircuit: &str, parasitics: &Parasitics, ground: &str) -> Result<Annotated> {
    annotate_within(netlist, subcircuit, parasitics, ground, MAX_BYTES)
}

fn invalid(reason: String) -> Refusal {
    Refusal::invalid(WHAT, reason)
}

fn annotate_within(netlist: &Netlist, subcircuit: &str, parasitics: &Parasitics, ground: &str, budget: usize) -> Result<Annotated> {
    let index = Index::new(parasitics).map_err(|fault| invalid(fault.describe(parasitics)))?;
    let Some(position) = netlist.subcircuits.iter().position(|circuit| circuit.name.eq_ignore_ascii_case(subcircuit)) else {
        return Err(invalid(format!("the netlist does not define the subcircuit {subcircuit:?}")));
    };
    let target = &netlist.subcircuits[position];
    let circuit = Circuit::new(netlist, target)?;
    let globals: HashSet<String> = netlist.globals.iter().map(|net| folded(net)).collect();
    let nets = AnnotatedNets::new(&circuit, parasitics, &globals)?;
    let mut listed = vec![false; target.ports.len()];
    for name in parasitics.ports.iter().map(|port| &port.name) {
        let Some(port) = circuit.port(name, parasitics.header.divider) else {
            return Err(invalid(format!("the SPEF port {name:?} is not in the subcircuit {:?}", target.name)));
        };
        if std::mem::replace(&mut listed[port], true) {
            return Err(invalid(format!("the SPEF port {name:?} is the second one in *PORTS that stands for the port {:?}", circuit.nets[port])));
        }
    }
    let ground = match circuit.net_by_name.get(&net_key(ground)) {
        // The real ground is one net with a section too: a port of that name is on it, and other nets are not split.
        Some(&net) if nets.section[net].is_some() && !is_ground(ground) => {
            return Err(invalid(format!("the ground net {ground:?} has a *D_NET section, so it is not one net")));
        }
        Some(&net) => circuit.nets[net],
        None if is_ground(ground) => "0",
        None => return Err(invalid(format!("the ground net {ground:?} is not in the subcircuit {:?}", target.name))),
    };

    let nodes = Nodes::new(parasitics, &index).refuse_open_nets(parasitics)?;
    let mut added =
        Added { budget, nets: circuit.net_by_name.keys().cloned().collect(), elements: circuit.element_by_name.keys().cloned().collect() };
    added.nets.extend(globals);
    let pins = match_pins(&circuit, parasitics, &nets, &nodes, &mut added)?;
    let names = name_nodes(&circuit, parasitics, &nets, &nodes, &pins, &mut added)?;
    // `Nodes::new` has seen every node, so the default is never used.
    let name = |node: &Node| nodes.ids.get(node).map(|&id| names[id].as_str()).unwrap_or_default();

    refuse_unpaired_couplings(parasitics, &index)?;
    let mut devices = Vec::new();
    let mut total_differences = Vec::new();
    for (section, parasitics_of_net) in parasitics.nets.iter().enumerate() {
        let net = circuit.nets[nets.net[section]];
        let at = |entry: Entry| move |refusal| locate(refusal, WHAT, &entry.place(section, parasitics));
        for (entry, resistor) in parasitics_of_net.resistors.iter().enumerate() {
            Decimal::canonical(&resistor.value).map_err(at(Entry::Resistor(entry)))?;
            devices.push(added.device('R', net, resistor.id, [name(&resistor.a), name(&resistor.b)], resistor.value.clone())?);
        }
        for (entry, capacitor) in parasitics_of_net.capacitors.iter().enumerate() {
            Decimal::canonical(&capacitor.value).map_err(at(Entry::Capacitor(entry)))?;
            let ends = [Some(&capacitor.node), capacitor.to.as_ref()];
            if ends.into_iter().flatten().filter_map(|node| index.net(node)).any(|other| other < section) {
                continue; // The other net has added it.
            }
            let to = capacitor.to.as_ref().map_or(ground, name);
            devices.push(added.device('C', net, capacitor.id, [name(&capacitor.node), to], format!("{}f", capacitor.value))?);
        }

        let (stated, listed) = (&parasitics_of_net.total_capacitance, parasitics_of_net.listed_capacitance().map_err(at(Entry::Net))?);
        Decimal::canonical(stated).map_err(at(Entry::Net))?;
        if *stated != listed {
            total_differences.push(TotalDifference { net: net.to_owned(), stated: stated.clone(), listed });
        }
    }

    let mut annotated = netlist.clone();
    let circuit_after = &mut annotated.subcircuits[position];
    for &Pin { element, terminal, name, node } in &pins {
        let net = circuit.nets[circuit.terminals[element][terminal]];
        // Only the port of an instance can have this name. Behind resistors its net has another one than before.
        if is_ground(name) && names[node] != net {
            let element = circuit.element_name(element);
            let reason = format!(
                "the port {name:?} of {element:?} would be behind the resistors of net {net:?}, but ngspice 42 connects a port of that name to \
                 the ground and ignores the net; rename the port, or flatten the netlist first"
            );
            return Err(Refusal::unsupported(WHAT, reason));
        }
        added.charge(names[node].len())?;
        let terminals = match element.checked_sub(target.devices.len()) {
            None => &mut circuit_after.devices[element].terminals,
            Some(instance) => &mut circuit_after.instances[instance].connections,
        };
        terminals[terminal].clone_from(&names[node]);
    }
    circuit_after.devices.extend(devices);
    let ideal_nets = circuit.nets.iter().zip(&nets.section).filter(|(_, section)| section.is_none()).map(|(net, _)| (*net).to_owned()).collect();
    Ok(Annotated { netlist: annotated, ideal_nets, total_differences })
}

/// The form in which names are compared, except those of nets: `net_key` is for them.
fn folded(name: &str) -> String {
    name.to_ascii_lowercase()
}

/// Do the work of `find` once for each name. A file can refer to one long name from a million nodes, and
/// taking a name apart costs far more than finding it again.
fn once_per_name<'n, T: Clone>(mut find: impl FnMut(&'n Name) -> T) -> impl FnMut(&'n Name) -> T {
    let mut found: HashMap<&'n str, T> = HashMap::new();
    move |name| found.entry(name).or_insert_with(|| find(name)).clone()
}

/// The names of the terminals of a device, in the order the netlist has them.
pub(crate) fn terminal_names(element: char) -> &'static [[&'static str; 2]] {
    match element {
        'M' => &[["D", "DRAIN"], ["G", "GATE"], ["S", "SOURCE"], ["B", "BULK"]],
        'Q' => &[["C", "COLLECTOR"], ["B", "BASE"], ["E", "EMITTER"], ["S", "SUBSTRATE"]],
        'D' => &[["A", "ANODE"], ["K", "CATHODE"]],
        'R' | 'C' | 'L' => &[["1", "1"], ["2", "2"]],
        _ => &[],
    }
}

/// The subcircuit to annotate, with its names resolved to positions.
struct Circuit<'a> {
    subcircuit: &'a Subcircuit,
    /// The distinct nets in the spelling of their first use: the ports, then the others.
    nets: Vec<&'a str>,
    /// By their `net_key`.
    net_by_name: HashMap<String, usize>,
    /// Devices, then instances.
    element_by_name: HashMap<String, usize>,
    /// For each element, the positions of the nets on its terminals.
    terminals: Vec<Vec<usize>>,
    /// For each instance, its subcircuit if the netlist has one with as many ports as the instance has
    /// connections.
    definitions: Vec<Option<&'a Subcircuit>>,
}

impl<'a> Circuit<'a> {
    fn new(netlist: &'a Netlist, subcircuit: &'a Subcircuit) -> Result<Self> {
        let mut definitions = HashMap::new();
        for circuit in &netlist.subcircuits {
            if definitions.insert(folded(&circuit.name), circuit).is_some() {
                return Err(invalid(format!("the netlist defines the subcircuit {:?} twice", circuit.name)));
            }
        }
        let definition = |name: &str, connections| definitions.get(&folded(name)).copied().filter(|found| found.ports.len() == connections);
        let mut circuit = Self {
            subcircuit,
            nets: Vec::new(),
            net_by_name: HashMap::new(),
            element_by_name: HashMap::new(),
            terminals: Vec::new(),
            definitions: subcircuit.instances.iter().map(|instance| definition(&instance.subcircuit, instance.connections.len())).collect(),
        };
        for (at, port) in subcircuit.ports.iter().enumerate() {
            if circuit.position(port) != at {
                return Err(invalid(format!("subcircuit {:?} has port {port:?} twice", subcircuit.name)));
            }
        }
        let devices = subcircuit.devices.iter().map(|device| (&device.name, &device.terminals));
        for (name, nets) in devices.chain(subcircuit.instances.iter().map(|instance| (&instance.name, &instance.connections))) {
            if circuit.element_by_name.insert(folded(name), circuit.terminals.len()).is_some() {
                return Err(invalid(format!("subcircuit {:?} has two elements named {name:?}", subcircuit.name)));
            }
            let nets = nets.iter().map(|net| circuit.position(net)).collect();
            circuit.terminals.push(nets);
        }
        Ok(circuit)
    }

    fn position(&mut self, net: &'a str) -> usize {
        *self.net_by_name.entry(net_key(net)).or_insert_with(|| {
            self.nets.push(net);
            self.nets.len() - 1
        })
    }

    fn element_name(&self, element: usize) -> &'a str {
        let devices = &self.subcircuit.devices;
        if let Some(device) = devices.get(element) { &device.name } else { &self.subcircuit.instances[element - devices.len()].name }
    }

    /// The names that a pin at this terminal can have, the usual one first.
    fn pin_names(&self, element: usize, terminal: usize) -> Option<[&'a str; 2]> {
        let devices = &self.subcircuit.devices;
        if let Some(device) = devices.get(element) {
            return terminal_names(device.element).get(terminal).copied();
        }
        let port = self.definitions[element - devices.len()]?.ports.get(terminal)?;
        Some([port, port])
    }

    /// The keys under which SPEF pins at this terminal are looked up. A port that is longer than a SPEF
    /// name can be has none: folding it again for each of many instances could take hours.
    fn pin_keys(&self, element: usize, terminal: usize) -> impl Iterator<Item = (usize, String)> {
        let names = self.pin_names(element, terminal).into_iter().flatten();
        names.filter(|name| name.len() <= MAX_LENGTH).map(move |name| (element, folded(name)))
    }

    /// The net that a SPEF name stands for.
    fn net(&self, name: &str, divider: char) -> Option<usize> {
        self.net_by_name.get(&net_key(&levels(name, divider).join("."))).copied()
    }

    /// The port that a SPEF name stands for. The ports are the first nets.
    fn port(&self, name: &str, divider: char) -> Option<usize> {
        self.net(name, divider).filter(|&net| net < self.subcircuit.ports.len())
    }

    /// The device or instance that a SPEF name stands for.
    fn element(&self, name: &str, divider: char) -> Result<usize> {
        let levels = levels(name, divider);
        let joined = folded(&levels.join("."));
        let letter = levels.last().filter(|_| levels.len() > 1).and_then(|last| last.chars().next());
        let flattened = letter.and_then(|letter| self.element_by_name.get(&folded(&format!("{letter}.{joined}"))));
        match (self.element_by_name.get(&joined), flattened) {
            (Some(&element), None) | (None, Some(&element)) => Ok(element),
            (Some(&one), Some(&other)) => {
                Err(invalid(format!("the SPEF instance {name:?} could be {:?} or {:?}", self.element_name(one), self.element_name(other))))
            }
            (None, None) => Err(invalid(format!("the SPEF instance {name:?} is not in the subcircuit {:?}", self.subcircuit.name))),
        }
    }
}

/// Which `*D_NET` section is about which net of the circuit.
struct AnnotatedNets {
    /// The net of each section.
    net: Vec<usize>,
    /// The section of each net that has one.
    section: Vec<Option<usize>>,
}

impl AnnotatedNets {
    fn new(circuit: &Circuit<'_>, parasitics: &Parasitics, globals: &HashSet<String>) -> Result<Self> {
        let mut nets = Self { net: Vec::new(), section: vec![None; circuit.nets.len()] };
        for (section, parasitics_of_net) in parasitics.nets.iter().enumerate() {
            let name = &parasitics_of_net.net;
            let Some(net) = circuit.net(name, parasitics.header.divider) else {
                return Err(invalid(format!("the SPEF net {name:?} is not in the subcircuit {:?}", circuit.subcircuit.name)));
            };
            let own = circuit.nets[net];
            let is_port = net < circuit.subcircuit.ports.len();
            let is_declared = globals.contains(&folded(own));
            if !is_port && !parasitics_of_net.resistors.is_empty() && (is_ground(own) || is_declared || own.ends_with('!')) {
                let why = if is_ground(own) {
                    "is ground everywhere"
                } else if is_declared {
                    "is global"
                } else {
                    "may be global, depending on the tool"
                };
                let reason = format!("net {own:?} {why}, and its nodes would not have that name; connect it through a port");
                return Err(Refusal::unsupported(WHAT, reason));
            }
            if let Some(other) = nets.section[net].replace(section) {
                return Err(invalid(format!("the SPEF nets {:?} and {name:?} are both the net {own:?}", parasitics.nets[other].net)));
            }
            nets.net.push(net);
        }
        Ok(nets)
    }
}

/// The distinct nodes that connections, resistors and capacitors mention.
struct Nodes<'a> {
    ids: HashMap<&'a Node, usize>,
    /// Each node with the `*D_NET` section it belongs to, if there is one.
    list: Vec<(&'a Node, Option<usize>)>,
    /// A disjoint-set forest of the nodes that resistors join.
    parents: Vec<usize>,
}

impl<'a> Nodes<'a> {
    fn new(parasitics: &'a Parasitics, index: &Index<'_>) -> Self {
        let mut nodes = Self { ids: HashMap::new(), list: Vec::new(), parents: Vec::new() };
        for net in &parasitics.nets {
            for connection in &net.connections {
                nodes.id(&connection.node, index);
            }
        }
        for net in &parasitics.nets {
            for resistor in &net.resistors {
                let (a, b) = (nodes.id(&resistor.a, index), nodes.id(&resistor.b, index));
                let (a, b) = (nodes.root(a), nodes.root(b));
                nodes.parents[a] = b;
            }
            for capacitor in &net.capacitors {
                nodes.id(&capacitor.node, index);
                if let Some(to) = &capacitor.to {
                    nodes.id(to, index);
                }
            }
        }
        nodes
    }

    fn id(&mut self, node: &'a Node, index: &Index<'_>) -> usize {
        *self.ids.entry(node).or_insert_with(|| {
            self.list.push((node, index.net(node)));
            self.parents.push(self.parents.len());
            self.parents.len() - 1
        })
    }

    fn root(&mut self, mut id: usize) -> usize {
        while self.parents[id] != id {
            self.parents[id] = self.parents[self.parents[id]];
            id = self.parents[id];
        }
        id
    }

    /// Refuse a net with resistors that do not join all its nodes.
    fn refuse_open_nets(mut self, parasitics: &Parasitics) -> Result<Self> {
        let delimiter = parasitics.header.delimiter;
        let mut first: Vec<Option<(usize, &Node)>> = vec![None; parasitics.nets.len()];
        for id in 0..self.list.len() {
            let (node, Some(net)) = self.list[id] else {
                continue;
            };
            if parasitics.nets[net].resistors.is_empty() {
                continue;
            }
            let root = self.root(id);
            let (joined, start) = *first[net].get_or_insert((root, node));
            if joined != root {
                let (node, start) = (node.spelled(delimiter), start.spelled(delimiter));
                return Err(invalid(format!("no resistors of net {:?} lead from {start:?} to {node:?}", parasitics.nets[net].net)));
            }
        }
        Ok(self)
    }
}

/// A terminal of the circuit that a SPEF pin stands for.
struct Pin<'a> {
    element: usize,
    terminal: usize,
    /// The name of the pin in the netlist, and not in the SPEF.
    name: &'a str,
    node: usize,
}

/// Find the terminal of each pin, and check that the SPEF and the netlist have the same terminals on
/// each annotated net. The result has the pins in the order of the circuit.
fn match_pins<'a, 'n>(
    circuit: &Circuit<'a>,
    parasitics: &Parasitics,
    nets: &AnnotatedNets,
    nodes: &Nodes<'n>,
    added: &mut Added,
) -> Result<Vec<Pin<'a>>> {
    let (divider, delimiter) = (parasitics.header.divider, parasitics.header.delimiter);
    let spelled = |id: usize| nodes.list[id].0.spelled(delimiter);
    let mut wanted = HashMap::new();
    // Nodes such as `x:1` of an ideal net `x`, where `x` is also an element: the text could mean its pin 1.
    let mut unclear = HashMap::new();
    let mut element_of = once_per_name(|name: &'n Name| circuit.element(name, divider));
    let mut key_of = once_per_name(|pin: &'n Name| folded(&levels(pin, divider).join(".")));
    let mut element_and_net = once_per_name(|name: &'n Name| circuit.net(name, divider).and_then(|_| circuit.element(name, divider).ok()));
    for (id, (node, section)) in nodes.list.iter().enumerate() {
        match node {
            Node::Pin { instance, pin } => {
                added.charge(pin.len())?;
                let key = (element_of(instance)?, key_of(pin));
                if let Some(other) = wanted.insert(key, id) {
                    return Err(invalid(format!("the SPEF pins {:?} and {:?} are the same terminal", spelled(other), spelled(id))));
                }
            }
            Node::Internal { net, index } if section.is_none() => {
                if let Some(element) = element_and_net(net) {
                    unclear.insert((element, index.to_string()), (id, net));
                }
            }
            _ => {}
        }
    }

    let mut pins: Vec<Pin<'a>> = Vec::new();
    for (element, terminals) in circuit.terminals.iter().enumerate() {
        for (terminal, &net) in terminals.iter().enumerate() {
            let section = nets.section[net];
            let names = circuit.pin_names(element, terminal);
            if let Some(&(id, net)) = circuit.pin_keys(element, terminal).find_map(|key| unclear.get(&key)) {
                let element = circuit.element_name(element);
                let reason = format!("{:?} could be a node of the net {net:?} or a pin of {element:?}, and no *CONN section has it", spelled(id));
                return Err(invalid(reason));
            }
            let mut found = circuit.pin_keys(element, terminal).filter_map(|key| wanted.remove(&key));
            let (first, second) = (found.next(), found.next());
            if let (Some(first), Some(second)) = (first, second) {
                return Err(invalid(format!("the SPEF pins {:?} and {:?} are the same terminal", spelled(first), spelled(second))));
            }
            match (first, section, names) {
                (Some(node), _, Some([name, _])) if nodes.list[node].1 == section => pins.push(Pin { element, terminal, name, node }),
                (Some(node), ..) => {
                    let listed = nodes.list[node].1.map_or("none".into(), |section| format!("{:?}", parasitics.nets[section].net));
                    let reason = format!(
                        "the pin {:?} is on net {:?} in the netlist, but the SPEF net that lists it is {listed}",
                        spelled(node),
                        circuit.nets[net]
                    );
                    return Err(invalid(reason));
                }
                (None, Some(_), Some([name, _])) => {
                    let reason = format!(
                        "net {:?} is annotated, but its *CONN section lacks the pin {name} of {:?}",
                        circuit.nets[net],
                        circuit.element_name(element)
                    );
                    return Err(invalid(reason));
                }
                (None, Some(_), None) => {
                    let (net, name) = (circuit.nets[net], circuit.element_name(element));
                    let reason = if element < circuit.subcircuit.devices.len() {
                        format!("net {net:?} is annotated, but {name:?} on it is no part of a layout")
                    } else {
                        let why = "the netlist does not define its subcircuit with that many ports";
                        format!("net {net:?} is annotated, but terminal {} of {name:?} has no name: {why}", terminal + 1)
                    };
                    return Err(invalid(reason));
                }
                (None, None, _) => {}
            }
        }
    }
    if let Some(((element, _), unmatched)) = wanted.into_iter().min_by_key(|&(_, id)| id) {
        let names: Vec<_> =
            (0..circuit.terminals[element].len()).filter_map(|terminal| circuit.pin_names(element, terminal)).map(|[name, _]| name).collect();
        let (pin, name) = (spelled(unmatched), circuit.element_name(element));
        return Err(invalid(if names.is_empty() && element < circuit.subcircuit.devices.len() {
            format!("the SPEF pin {pin:?} cannot be matched: {name:?} is no part of a layout, so its terminals have no names")
        } else if names.len() < circuit.terminals[element].len() {
            format!(
                "the SPEF pin {pin:?} cannot be matched: the netlist does not define the subcircuit of {name:?} with as many ports as that has nets"
            )
        } else {
            format!("the SPEF pin {pin:?} is not in the netlist: the pins of {name:?} are {names:?}")
        }));
    }
    Ok(pins)
}

/// The net of the result that each node becomes.
fn name_nodes(
    circuit: &Circuit<'_>,
    parasitics: &Parasitics,
    nets: &AnnotatedNets,
    nodes: &Nodes<'_>,
    pins: &[Pin<'_>],
    added: &mut Added,
) -> Result<Vec<String>> {
    let divider = parasitics.header.divider;
    let pin_of_node: HashMap<_, _> = pins.iter().map(|pin| (pin.node, pin)).collect();
    let mut has_port = vec![false; circuit.subcircuit.ports.len()];
    let mut names = Vec::with_capacity(nodes.list.len());
    let mut net_of = once_per_name(|name| circuit.net(name, divider));
    for (id, &(node, section)) in nodes.list.iter().enumerate() {
        let spelled = || node.spelled(parasitics.header.delimiter);
        // The net of the circuit the node belongs to. For a pin, `match_pins` has compared the sections.
        let net = match node {
            Node::Port(name) => circuit.port(name, divider),
            Node::Internal { net, .. } => net_of(net),
            Node::Pin { .. } => pin_of_node.get(&id).map(|pin| circuit.terminals[pin.element][pin.terminal]),
        };
        let Some(net) = net else {
            let kind = if matches!(node, Node::Port(_)) { "port" } else { "node" };
            return Err(invalid(format!("the SPEF {kind} {:?} is not in the subcircuit {:?}", spelled(), circuit.subcircuit.name)));
        };
        if nets.section[net] != section {
            let reason = format!("{:?} is on net {:?} in the netlist, which is not the SPEF net it is listed under", spelled(), circuit.nets[net]);
            return Err(invalid(reason));
        }
        if let (Node::Port(_), Some(_)) = (node, section)
            && std::mem::replace(&mut has_port[net], true)
        {
            return Err(invalid(format!("the SPEF port {:?} is the second one that stands for the port {:?}", spelled(), circuit.nets[net])));
        }
        let own = circuit.nets[net];
        let split = section.is_some_and(|section| !parasitics.nets[section].resistors.is_empty());
        names.push(match (node, pin_of_node.get(&id)) {
            (Node::Internal { index, .. }, _) if split => added.net(format!("{own}:{index}"))?,
            (_, Some(pin)) if split => added.net(format!("{own}:{}:{}", circuit.element_name(pin.element), pin.name))?,
            _ => {
                added.charge(own.len())?;
                own.to_owned()
            }
        });
    }
    if let Some((port, _)) = has_port.iter().zip(&nets.section).enumerate().find(|(_, (listed, section))| !**listed && section.is_some()) {
        return Err(invalid(format!("net {:?} is annotated, but its *CONN section lacks the port of that name", circuit.nets[port])));
    }
    Ok(names)
}

/// Check that two annotated nets list the same capacitors between them.
fn refuse_unpaired_couplings(parasitics: &Parasitics, index: &Index<'_>) -> Result<()> {
    // Each capacitor between two nets, with the node of the first net first.
    let couplings = || {
        parasitics.nets.iter().enumerate().flat_map(|(section, net)| {
            net.capacitors.iter().enumerate().filter_map(move |(entry, capacitor)| {
                let (a, b) = (&capacitor.node, capacitor.to.as_ref()?);
                let (net_of_a, net_of_b) = (index.net(a)?, index.net(b)?);
                let key = if net_of_a < net_of_b { (a, b, &capacitor.value) } else { (b, a, &capacitor.value) };
                (net_of_a != net_of_b).then_some((section, entry, key, section == net_of_a.min(net_of_b)))
            })
        })
    };
    let mut balance: HashMap<_, i64> = HashMap::new();
    for (_, _, key, is_first) in couplings() {
        *balance.entry(key).or_default() += if is_first { 1 } else { -1 };
    }
    let Some((section, entry, ..)) = couplings().find(|(_, _, key, _)| balance.get(key).is_some_and(|&count| count != 0)) else {
        return Ok(());
    };
    let reason = "the net at the other end does not list this capacitor the same number of times with the same nodes and value";
    Err(invalid(format!("{}: {reason}", Entry::Capacitor(entry).place(section, parasitics))))
}

/// The names in use, and the room left for more text.
struct Added {
    budget: usize,
    nets: HashSet<String>,
    elements: HashSet<String>,
}

impl Added {
    fn charge(&mut self, bytes: usize) -> Result<()> {
        let left = self.budget.checked_sub(bytes.saturating_add(ITEM_BYTES));
        self.budget = left.ok_or_else(|| Refusal::unsupported(WHAT, "the added parasitics need more than the 1 GiB limit"))?;
        Ok(())
    }

    /// Take a new name for a net. The set of names has a copy.
    fn net(&mut self, name: String) -> Result<String> {
        self.charge(name.len())?;
        self.charge(name.len())?;
        if !self.nets.insert(folded(&name)) {
            return Err(invalid(format!("a node would be named {name:?}, but there is another net with that name")));
        }
        Ok(name)
    }

    fn device(&mut self, element: char, net: &str, id: u64, terminals: [&str; 2], value: String) -> Result<DeviceInstance> {
        let name = format!("{element}.{net}.{id}");
        for word in [&name, &name, terminals[0], terminals[1], &value] {
            self.charge(word.len())?;
        }
        if !self.elements.insert(folded(&name)) {
            return Err(invalid(format!("two devices would be named {name:?}")));
        }
        Ok(DeviceInstance {
            name,
            element,
            terminals: terminals.map(str::to_owned).to_vec(),
            value: Some(value),
            model: None,
            parameters: Vec::new(),
            stimulus: None,
        })
    }
}

#[cfg(test)]
mod tests;
