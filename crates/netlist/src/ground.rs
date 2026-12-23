//! Which names of a net are ground, and what that takes in the dialects that read them in another way.

use std::collections::HashMap;

use crate::{Dialect, Refusal, Result, Subcircuit, SubcircuitInstance, folded};

const WHAT: &str = "netlist::parse";

/// Whether a net with this name is ground: `0`, or `gnd` in any case.
///
/// Only these two whole names are. `gnd!`, `00`, `vss` and the net `X1.gnd` of a flattened circuit are nets like any
/// other, in ngspice 42 as well. A port can be called `gnd` too; the crate documentation says under "Ground" when it is
/// ground.
pub fn is_ground(net: &str) -> bool {
    net == "0" || net.eq_ignore_ascii_case("gnd")
}

/// The form in which the names of nets are compared: two names of one circuit are the same net exactly if this is equal.
/// It is `0` for every name of the ground, and the name in lower case for any other net.
pub fn net_key(net: &str) -> String {
    if is_ground(net) { "0".to_owned() } else { folded(net) }
}

/// The first port of `circuit` that is ground by its name while `instance` connects another net to it, with that net.
///
/// A simulator that knows `gnd` as ground, such as ngspice 42, connects everything on such a port to ground. It leaves
/// the net of the instance open there and prints no warning.
///
/// This looks at the names in one circuit. A net that is a port of the circuit around the instance can be the ground all the
/// same, if that circuit is placed on it. [`flatten`](crate::flatten()) follows this through the hierarchy.
pub fn ignored_connection<'a>(instance: &'a SubcircuitInstance, circuit: &'a Subcircuit) -> Option<(&'a str, &'a str)> {
    let connected = circuit.ports.iter().zip(&instance.connections);
    connected.map(|(port, net)| (port.as_str(), net.as_str())).find(|(port, net)| is_ground(port) && !is_ground(net))
}

fn name_of(dialect: Dialect) -> &'static str {
    match dialect {
        Dialect::Spice3 => "SPICE3",
        Dialect::Ngspice => "ngspice",
        Dialect::Cdl => "CDL",
    }
}

/// Refuse a net `gnd` in a dialect in which it may not be the ground, unless its circuit has a port of that name.
pub(crate) fn refuse_other_ground(net: &str, is_port: bool, dialect: Dialect) -> Result<()> {
    if is_port || dialect == Dialect::Ngspice || net == "0" || !is_ground(net) {
        return Ok(());
    }
    let reason = match dialect {
        Dialect::Cdl => "CDL tools disagree on whether it is the ground 0; write 0 or connect it through a port",
        _ => "SPICE3 takes it for an ordinary net, and here it would be the ground 0; write 0, rename it, or read the netlist as ngspice",
    };
    Err(Refusal::unsupported(WHAT, format!("the net {net:?}: {reason}")))
}

/// Refuse a name that ngspice 42 would replace by `0`, as it does with every word `gnd` of a circuit. A model or a
/// subcircuit with the name is then not found, or a resistor gets the least resistance there is instead of its model,
/// and a parameter is 0 in some expressions.
pub(crate) fn refuse_replaced_name(kind: &str, name: &str, dialect: Dialect) -> Result<()> {
    if dialect != Dialect::Ngspice || !name.eq_ignore_ascii_case("gnd") {
        return Ok(());
    }
    Err(Refusal::unsupported(WHAT, format!("the {kind} {name:?}: ngspice replaces the word gnd by 0, wherever it stands; use another name")))
}

/// Refuse a subcircuit with a port `gnd` that also reaches the net `0`, in itself or in what it contains. ngspice takes
/// these for one net, and so does the rest of this crate. In the other dialects they can be two.
pub(crate) fn refuse_second_ground(subcircuits: &[Subcircuit], dialect: Dialect) -> Result<()> {
    if dialect == Dialect::Ngspice || !subcircuits.iter().any(|circuit| circuit.ports.iter().any(|port| is_ground(port))) {
        return Ok(());
    }
    let positions: HashMap<String, usize> = subcircuits.iter().zip(0..).map(|(circuit, at)| (folded(&circuit.name), at)).collect();
    let mut users = vec![Vec::new(); subcircuits.len()];
    for (circuit, at) in subcircuits.iter().zip(0..) {
        for inside in circuit.instances.iter().filter_map(|instance| positions.get(&folded(&instance.subcircuit))) {
            users[*inside].push(at);
        }
    }
    let mut reaches: Vec<bool> = subcircuits.iter().map(|circuit| nets(circuit).any(|net| net == "0")).collect();
    let mut next: Vec<usize> = (0..subcircuits.len()).filter(|&at| reaches[at]).collect();
    while let Some(at) = next.pop() {
        let circuit = &subcircuits[at];
        if let Some(port) = circuit.ports.iter().find(|port| is_ground(port)) {
            let reason =
                format!("the subcircuit {:?} has the port {port:?} and also uses the net 0, in itself or in a subcircuit under it", circuit.name);
            let advice = "these can be two nets, and here they would be one; rename the port";
            return Err(Refusal::unsupported(WHAT, format!("{reason}. In {} {advice}", name_of(dialect))));
        }
        next.extend(users[at].iter().filter(|&&user| !std::mem::replace(&mut reaches[user], true)));
    }
    Ok(())
}

/// The nets on the terminals and connections of a circuit, some of them more than once.
pub(crate) fn nets(circuit: &Subcircuit) -> impl Iterator<Item = &String> {
    let devices = circuit.devices.iter().flat_map(|device| &device.terminals);
    devices.chain(circuit.instances.iter().flat_map(|instance| &instance.connections))
}

#[cfg(test)]
mod tests;
