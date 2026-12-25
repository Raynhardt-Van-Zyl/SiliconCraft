//! One capacitor for each net, as the parasitics of a flat circuit.

use std::collections::HashMap;

use siliconcraft_netlist::{Subcircuit, net_key};

use crate::annotate::terminal_names;
use crate::decimal::Decimal;
use crate::names::canonical;
use crate::{Attributes, Capacitor, Connection, Direction, Header, Name, NetParasitics, Node, Parasitics, Port, Refusal, Result, locate};

const WHAT: &str = "pex::lumped";

/// Parasitics with one capacitor to ground for each net in `values`, which has names of nets and femtofarads as canonical
/// decimals.
///
/// `circuit` is a flat subcircuit, as [`flatten`](siliconcraft_netlist::flatten) makes it, in which every device is one that a
/// layout can have. [`back_annotate`](crate::back_annotate) accepts the result for it, with `substrate` as the ground, and then
/// adds exactly these capacitors.
///
/// - The nets are in the order of their first use, ports before the others, whatever the order of `values`.
/// - `*CONN` has the port and every terminal on the net, all of them bidirectional: a flat circuit does not say which way a
///   signal goes. The capacitor is at the first of them, and the total is its value.
/// - `X1.X2.n` is the net `X1/X2/n` of the SPEF, and the device `M.X1.X2.MN` is `X1/X2/MN`. In the same way `X.X1.X2.XMP` is
///   `X1/X2/XMP`, whatever the element of the device is: a transistor that a model library has as a subcircuit can be an `M` here.
/// - A net without a value, or with 0, gets no section, so it stays an ideal wire.
/// - `substrate` is the net at the other end of all capacitors, and `None` stands for the ground `0`. It gets no section either,
///   because a capacitor from it to itself does nothing. If it has a name, `*GROUND_NETS` has it too.
///
/// # Refusals
///
/// A name in `values` or a `substrate` that is no net of the circuit, one net twice, a value that is negative or no canonical
/// decimal, a circuit with instances or with a device that is no part of a layout, and names that SPEF cannot have.
pub fn lumped(circuit: &Subcircuit, header: Header, substrate: Option<&str>, values: &[(String, String)]) -> Result<Parasitics> {
    let invalid = |reason: String| Refusal::invalid(WHAT, reason);
    if let Some(instance) = circuit.instances.first() {
        return Err(invalid(format!("the circuit {:?} is not flat: it has the instance {:?}", circuit.name, instance.name)));
    }
    // The nets in the order of their first use, with what is on them.
    let mut nets: Vec<(&str, Vec<Node>)> = Vec::new();
    let mut place: HashMap<String, usize> = HashMap::new();
    let mut connect = |net, node| {
        let at = *place.entry(net_key(net)).or_insert_with(|| {
            nets.push((net, Vec::new()));
            nets.len() - 1
        });
        nets[at].1.push(node);
    };
    let ports = circuit.ports.iter().map(|port| spelled(port, &header)).collect::<Result<Vec<Name>>>()?;
    for (port, name) in circuit.ports.iter().zip(&ports) {
        connect(port, Node::Port(Name::clone(name)));
    }
    for device in &circuit.devices {
        let pins = terminal_names(device.element);
        if pins.len() < device.terminals.len() {
            return Err(invalid(format!("the device {:?} is no part of a layout", device.name)));
        }
        let instance = spelled(device_path(&device.name), &header)?;
        for (net, [pin, _]) in device.terminals.iter().zip(pins) {
            connect(net, Node::Pin { instance: Name::clone(&instance), pin: Name::from(*pin) });
        }
    }

    let mut given: HashMap<String, &str> = HashMap::new();
    for (net, value) in values {
        if !place.contains_key(&net_key(net)) {
            return Err(invalid(format!("{net:?} is no net of the circuit {:?}", circuit.name)));
        }
        Decimal::canonical(value).map_err(|refusal| locate(refusal, WHAT, &format!("net {net:?}")))?;
        if value.starts_with('-') {
            return Err(invalid(format!("the net {net:?} has the negative capacitance {value}")));
        }
        if given.insert(net_key(net), value).is_some() {
            return Err(invalid(format!("the net {net:?} has two values")));
        }
    }
    if let Some(substrate) = substrate.filter(|substrate| !place.contains_key(&net_key(substrate))) {
        return Err(invalid(format!("the substrate is on {substrate:?}, which is no net of the circuit {:?}", circuit.name)));
    }

    let ground = net_key(substrate.unwrap_or("0"));
    let mut sections = Vec::new();
    for (net, nodes) in nets {
        let key = net_key(net);
        let Some(value) = given.get(&key).filter(|value| **value != "0" && key != ground) else { continue };
        let capacitors = nodes.first().map(|first| Capacitor { id: 1, node: first.clone(), to: None, value: (*value).to_owned() });
        let on = |node| Connection { node, direction: Direction::Bidirectional, attributes: Attributes::default() };
        sections.push(NetParasitics {
            net: spelled(net, &header)?,
            total_capacitance: (*value).to_owned(),
            routing_confidence: None,
            capacitors: capacitors.into_iter().collect(),
            connections: nodes.into_iter().map(on).collect(),
            locations: Vec::new(),
            resistors: Vec::new(),
        });
    }
    let ground_nets = substrate.map(|substrate| spelled(substrate, &header)).into_iter().collect::<Result<_>>()?;
    let port = |name| Port { name, direction: Direction::Bidirectional, attributes: Attributes::default() };
    Ok(Parasitics { ground_nets, power_nets: Vec::new(), ports: ports.into_iter().map(port).collect(), nets: sections, header })
}

/// The path of a device from the top down. [`flatten`](siliconcraft_netlist::flatten) puts the first letter of its last name in
/// front of it, and SPEF does not: `M.X1.MN` is `X1.MN`.
fn device_path(name: &str) -> &str {
    let below = name.split_once('.').filter(|(letter, path)| {
        let last = path.rsplit_once('.').and_then(|(_, last)| last.get(..1));
        last.is_some_and(|first| first.eq_ignore_ascii_case(letter))
    });
    below.map_or(name, |(_, path)| path)
}

/// A name of a flat circuit in the spelling of SPEF: a point between two levels becomes the divider, and a character that has
/// no role gets a backslash.
fn spelled(text: &str, header: &Header) -> Result<Name> {
    let mut name = String::with_capacity(text.len());
    for c in text.chars() {
        if c == '.' && !name.is_empty() && !name.ends_with(header.divider) {
            name.push(header.divider);
        } else if c.is_ascii_alphanumeric() || c == '_' || (header.bus_delimiters.contains(c) && c != '.') {
            name.push(c);
        } else {
            name.extend(['\\', c]);
        }
    }
    canonical(&name, header).map(Name::from).map_err(|refusal| locate(refusal, WHAT, "a name of the circuit"))
}

#[cfg(test)]
mod tests;
