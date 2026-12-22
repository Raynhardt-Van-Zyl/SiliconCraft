//! Hierarchy to one flat subcircuit.

use std::collections::{HashMap, HashSet};
use std::rc::Rc;

use crate::card::is_number;
use crate::{DeviceInstance, Netlist, Refusal, Result, Subcircuit, folded};

const WHAT: &str = "netlist::flatten";

/// The limit on the text that flattening makes: 1 GiB, counting [`ITEM_BYTES`] on top of each name and
/// each other word. Most words are short, so without that the limit would not bound memory.
const MAX_BYTES: usize = 1 << 30;
/// About what one word takes besides its text: a `String` and its allocation.
const ITEM_BYTES: usize = 64;

/// Flatten the hierarchy under the subcircuit `top` into one subcircuit, with hierarchical names.
///
/// The result has the name, ports and parameters of `top`. Its devices are those of `top`, then
/// those under each of its instances in order. The main circuit is not under `top` and plays no part.
/// The files in `netlist.includes` are not read, so a net that one of them makes global is taken as
/// local.
///
/// # Names
///
/// The separator is `.`. A net or device of `top` keeps its name. Below `top`:
///
/// - a net connected to a port takes the name of the net the port is connected to;
/// - net `0` is ground everywhere and stays `0`;
/// - any other net `n` under instance `X2` of instance `X1` is `X1.X2.n`;
/// - device `M1` there is `M.X1.X2.M1`, so that its name still starts with its element letter.
///
/// Each net has one spelling in the result: that of the port, or else of its first use,
/// looking at devices before instances.
///
/// # Refusals
///
/// - A subcircuit that contains itself, is not defined in `netlist`, or has another number of ports
///   than its instance has connections.
/// - Two flattened names that are equal, which needs a `.` in one of the original names.
/// - Parameters on an instance, or on a subcircuit below `top`, because they need
///   [`resolve_parameters`](crate::resolve_parameters). When `top` itself has parameters, that also
///   goes for any device below it with an expression or a name as a value.
/// - A net below `top` named `gnd`, or ending in `!`, that is not a port. Some tools make it global.
/// - A hierarchy that needs more than 1 GiB, counting 64 bytes on top of each word: room for about a
///   million transistors. Instances are expanded one by one from a list, so depth has no limit of its
///   own, but the instance names above each instance count too: a chain some 27,000 deep reaches it.
pub fn flatten(netlist: &Netlist, top: &str) -> Result<Subcircuit> {
    flatten_within(netlist, top, MAX_BYTES)
}

fn flatten_within(netlist: &Netlist, top: &str, budget: usize) -> Result<Subcircuit> {
    let definitions = reachable(netlist, top)?;
    refuse_recursion(&definitions)?;
    let Some(root) = definitions.first() else {
        return Err(Refusal::invalid(WHAT, format!("subcircuit {top:?} is not defined")));
    };

    let mut names = FlatNames { budget, nets: HashSet::new(), devices: HashSet::new() };
    let mut devices = Vec::new();
    let nets = root.nets.iter().map(|&net| names.net(net.to_owned())).collect::<Result<_>>()?;
    let mut pending = vec![Scope { definition: 0, prefix: String::new(), nets }];
    while let Some(Scope { definition, prefix, nets }) = pending.pop() {
        let Definition { circuit, terminals, children, .. } = &definitions[definition];
        for (device, terminals) in circuit.devices.iter().zip(terminals) {
            let name = if prefix.is_empty() { device.name.clone() } else { format!("{}.{prefix}{}", device.element, device.name) };
            let terminals: Vec<_> = terminals.iter().map(|&net| nets[net].to_string()).collect();
            let device = DeviceInstance { name, terminals, ..device.clone() };
            names.device(&device)?;
            devices.push(device);
        }
        // The last instance is pushed first, so that instances expand in order.
        let mut scopes = Vec::new();
        for (instance, (child, connections)) in circuit.instances.iter().zip(children) {
            let prefix = format!("{prefix}{}.", instance.name);
            names.charge(prefix.len())?;
            let mut inner = Vec::new();
            for (port, net) in definitions[*child].nets.iter().enumerate() {
                inner.push(match connections.get(port) {
                    Some(&outer) => {
                        names.charge(0)?;
                        Rc::clone(&nets[outer])
                    }
                    None if *net == "0" => Rc::from("0"),
                    None => names.net(format!("{prefix}{net}"))?,
                });
            }
            scopes.push(Scope { definition: *child, prefix, nets: inner });
        }
        pending.extend(scopes.into_iter().rev());
    }
    let Subcircuit { name, ports, parameters, .. } = root.circuit;
    Ok(Subcircuit { name: name.clone(), ports: ports.clone(), parameters: parameters.clone(), devices, instances: Vec::new() })
}

/// One placement of a definition, waiting to be expanded.
struct Scope {
    definition: usize,
    /// The instance names above this placement, each followed by the separator.
    prefix: String,
    /// The flattened name of each net of the definition.
    nets: Vec<Rc<str>>,
}

/// The names in the result so far, and the room left for more.
struct FlatNames {
    budget: usize,
    nets: HashSet<String>,
    devices: HashSet<String>,
}

impl FlatNames {
    fn charge(&mut self, bytes: usize) -> Result<()> {
        let left = self.budget.checked_sub(bytes.saturating_add(ITEM_BYTES));
        self.budget = left.ok_or_else(|| Refusal::unsupported(WHAT, "flattening needs more than the 1 GiB limit"))?;
        Ok(())
    }

    fn net(&mut self, name: String) -> Result<Rc<str>> {
        self.charge(name.len())?;
        if !self.nets.insert(folded(&name)) {
            return Err(Refusal::invalid(WHAT, format!("two different nets would both be named {name:?}")));
        }
        Ok(name.into())
    }

    fn device(&mut self, device: &DeviceInstance) -> Result<()> {
        let DeviceInstance { name, terminals, value, model, parameters, .. } = device;
        let texts = terminals.iter().chain(value).chain(model).chain(parameters.iter().flat_map(|(name, value)| [name, value]));
        self.charge(texts.fold(name.len(), |bytes, text| bytes.saturating_add(text.len()).saturating_add(ITEM_BYTES)))?;
        if !self.devices.insert(folded(name)) {
            return Err(Refusal::invalid(WHAT, format!("two different devices would both be named {name:?}")));
        }
        Ok(())
    }
}

/// A subcircuit with its names resolved to positions.
struct Definition<'a> {
    circuit: &'a Subcircuit,
    /// The distinct nets: the ports, then the others in order of first use.
    nets: Vec<&'a str>,
    /// For each device, the positions of its nets.
    terminals: Vec<Vec<usize>>,
    /// For each instance, the position of its definition and of the nets it connects.
    children: Vec<(usize, Vec<usize>)>,
}

/// The definitions of `top` and everything under it, `top` first.
fn reachable<'a>(netlist: &'a Netlist, top: &str) -> Result<Vec<Definition<'a>>> {
    let mut by_name = HashMap::new();
    for circuit in &netlist.subcircuits {
        if by_name.insert(folded(&circuit.name), circuit).is_some() {
            return Err(Refusal::invalid(WHAT, format!("subcircuit {:?} is defined twice", circuit.name)));
        }
    }
    let find = |name: &str| {
        by_name.get(&folded(name)).copied().ok_or_else(|| {
            let includes = if netlist.includes.is_empty() { "" } else { ", and the files the netlist includes are not read" };
            Refusal::invalid(WHAT, format!("subcircuit {name:?} is not defined{includes}"))
        })
    };

    let mut found = vec![find(top)?];
    let mut positions = HashMap::from([(folded(top), 0)]);
    let mut definitions: Vec<Definition<'a>> = Vec::new();
    while let Some(&circuit) = found.get(definitions.len()) {
        let below_top = !definitions.is_empty();
        if below_top && !circuit.parameters.is_empty() {
            return Err(needs_parameters(format!("subcircuit {:?} has parameters", circuit.name)));
        }
        if below_top && !found[0].parameters.is_empty() {
            for device in &circuit.devices {
                let mut values = device.value.iter().chain(device.parameters.iter().map(|(_, value)| value));
                if let Some(value) = values.find(|value| !is_number(value)) {
                    return Err(needs_parameters(format!("{:?} in {:?} has the value {value:?}", device.name, circuit.name)));
                }
            }
        }

        let mut nets = Nets::default();
        for port in &circuit.ports {
            let count = nets.names.len();
            if port == "0" || nets.position(port) < count {
                return Err(Refusal::invalid(WHAT, format!("subcircuit {:?} has port {port:?} twice, or it is ground", circuit.name)));
            }
        }
        let terminals = circuit.devices.iter().map(|device| device.terminals.iter().map(|net| nets.position(net)).collect()).collect();
        let mut children = Vec::new();
        for instance in &circuit.instances {
            let place = format!("instance {:?} in {:?}", instance.name, circuit.name);
            if !instance.parameters.is_empty() {
                return Err(needs_parameters(format!("{place} has parameters")));
            }
            let child = find(&instance.subcircuit)?;
            if child.ports.len() != instance.connections.len() {
                let (connections, ports) = (instance.connections.len(), child.ports.len());
                return Err(Refusal::invalid(WHAT, format!("{place} has {connections} connections, but {:?} has {ports} ports", child.name)));
            }
            let position = *positions.entry(folded(&child.name)).or_insert_with(|| {
                found.push(child);
                found.len() - 1
            });
            children.push((position, instance.connections.iter().map(|net| nets.position(net)).collect()));
        }
        let own = &nets.names[circuit.ports.len()..];
        if let Some(net) = own.iter().find(|net| below_top && (net.eq_ignore_ascii_case("gnd") || net.ends_with('!'))) {
            let reason = format!("net {net:?} in {:?} may be global or local, depending on the tool; connect it through a port", circuit.name);
            return Err(Refusal::unsupported(WHAT, reason));
        }
        definitions.push(Definition { circuit, nets: nets.names, terminals, children });
    }
    Ok(definitions)
}

fn needs_parameters(reason: String) -> Refusal {
    Refusal::unsupported(WHAT, format!("{reason}; flattening it needs resolve_parameters"))
}

/// The distinct nets of one circuit.
#[derive(Default)]
struct Nets<'a> {
    names: Vec<&'a str>,
    positions: HashMap<String, usize>,
}

impl<'a> Nets<'a> {
    fn position(&mut self, net: &'a str) -> usize {
        *self.positions.entry(folded(net)).or_insert_with(|| {
            self.names.push(net);
            self.names.len() - 1
        })
    }
}

/// Walk the definitions depth first, without recursing here either.
fn refuse_recursion(definitions: &[Definition<'_>]) -> Result<()> {
    let mut started = vec![false; definitions.len()];
    let mut finished = started.clone();
    // Each definition on the path from the top, with the number of its instances already walked.
    let mut path = vec![(0, 0)];
    while let Some((definition, walked)) = path.last_mut() {
        let definition = *definition;
        started[definition] = true;
        let Some(&(child, _)) = definitions[definition].children.get(*walked) else {
            finished[definition] = true;
            path.pop();
            continue;
        };
        *walked += 1;
        if !started[child] {
            path.push((child, 0));
        } else if !finished[child] {
            return Err(Refusal::invalid(WHAT, format!("subcircuit {:?} contains itself", definitions[child].circuit.name)));
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests;
