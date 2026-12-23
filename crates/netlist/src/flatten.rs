//! Hierarchy to one flat subcircuit.

use std::collections::{HashMap, HashSet};
use std::rc::Rc;

use crate::rational::Rational;
use crate::scope::{Circuit, Found, Meaning, Source, Symbol, Target, Value, dependencies_first, find, refuse_captured};
use crate::{DeviceInstance, Netlist, Refusal, Result, Subcircuit, brief, folded, locate};

const WHAT: &str = "netlist::flatten";

/// The limit on the text that flattening makes: 1 GiB, counting [`ITEM_BYTES`] on top of each name and
/// each other word. Most words are short, so without that the limit would not bound memory.
const MAX_BYTES: usize = 1 << 30;
/// About what one word takes besides its text: a `String` and its allocation.
const ITEM_BYTES: usize = 64;

/// Flatten the hierarchy under the subcircuit `top` into one subcircuit, with hierarchical names.
///
/// The result has the name and ports of `top`. Its devices are those of `top`, then those under each of
/// its instances in order. The main circuit is not under `top`, and only its `.param` definitions play
/// a part. The files in `netlist.includes` are not read, so a net that one of them makes global is
/// taken as local, and a parameter that one of them defines is not defined.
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
/// # Values
///
/// Every value is worked out for each instance, by the rules in the crate documentation. `top` itself
/// has its default parameters, and the result has no parameters, because they are already applied. A
/// plain number keeps its spelling, and every other number becomes a canonical decimal.
///
/// An instance with `m=3` stands for three in parallel. The devices under it get three times their
/// `m`, or `m=3` if they have none, and multipliers on nested instances multiply. SPICE elements of all
/// six kinds that this crate reads take `m`, though SPICE3 itself has it on none.
///
/// # Refusals
///
/// - A subcircuit that contains itself, is not defined in `netlist`, or has another number of ports
///   than its instance has connections.
/// - Two flattened names that are equal, which needs a `.` in one of the original names.
/// - A value on a device or an instance under `top` that cannot be worked out exactly. The refusal
///   names the value and the instance it is in. A definition of a parameter with such a fault is
///   refused only if something under `top` uses the parameter;
///   [`resolve_parameters`](crate::resolve_parameters) checks them all.
/// - Parameters of a subcircuit under `top` that depend on each other in a circle, even if an instance
///   sets one of them.
/// - A parameter on an instance that the subcircuit does not have, or sets with `.param`.
/// - A net below `top` named `gnd`, or ending in `!`, that is not a port. Some tools make it global.
/// - A hierarchy that needs more than 1 GiB, counting 64 bytes on top of each word: room for about a
///   million transistors. The values worked out for each instance count too, by their text and 8 bytes
///   for each value and each number, name, sign and operation in it, which bounds the time they take.
///   Instances are expanded one by one from a list, so depth has no limit of its own, but the instance
///   names above each instance count: a chain some 27,000 deep reaches it.
pub fn flatten(netlist: &Netlist, top: &str) -> Result<Subcircuit> {
    flatten_within(netlist, top, MAX_BYTES)
}

fn flatten_within(netlist: &Netlist, top: &str, budget: usize) -> Result<Subcircuit> {
    let main = Source { name: None, defaults: &[], definitions: &netlist.parameters, devices: &[], instances: &[] };
    let main = Circuit::read(main, None).map_err(|refusal| locate(refusal, WHAT, ""))?;
    let globals = main.evaluate(&[], |_, defined| defined);
    let definitions = reachable(netlist, top, &main)?;
    let Some(root) = definitions.first() else {
        return Err(Refusal::invalid(WHAT, format!("subcircuit {top:?} is not defined")));
    };

    let mut names = FlatNames { budget, nets: HashSet::new(), devices: HashSet::new() };
    let mut devices = Vec::new();
    let nets = root.nets.iter().map(|&net| names.net(net.to_owned())).collect::<Result<_>>()?;
    let mut pending = vec![Placement { definition: 0, prefix: String::new(), nets, given: Vec::new(), copies: Rational::ONE }];
    while let Some(placement) = pending.pop() {
        let Definition { circuit, values, terminals, children, .. } = &definitions[placement.definition];
        let Placement { prefix, nets, copies, .. } = &placement;
        // A fault may show in one instance only, so the refusal says which.
        let located = |refusal| match prefix.strip_suffix('.') {
            Some(path) => locate(refusal, WHAT, &format!("instance {}", brief(path))),
            None => locate(refusal, WHAT, ""),
        };

        names.spend(values.work)?;
        let mut given = vec![None; circuit.parameters.len()];
        placement.given.iter().for_each(|&(parameter, meaning)| given[parameter] = Some(meaning));
        let own = values.evaluate(&globals, |parameter, defined| given.get(parameter).copied().flatten().map_or(defined, Ok));
        let find = find(&own, &globals);

        for ((device, terminals), values) in circuit.devices.iter().zip(terminals).zip(&values.devices) {
            let name = if prefix.is_empty() { device.name.clone() } else { format!("{}.{prefix}{}", device.element, device.name) };
            let terminals = terminals.iter().map(|&net| nets[net].to_string()).collect();
            let device = place_device(DeviceInstance { name, terminals, ..device.clone() }, values, *copies, &find, &mut names);
            let device = device.map_err(located)?;
            names.device(&device)?;
            devices.push(device);
        }
        // The last instance is pushed first, so that instances expand in order.
        let mut placements = Vec::new();
        for ((instance, values), (child, connections)) in circuit.instances.iter().zip(&values.instances).zip(children) {
            let (given, copies) = place_instance(values, &definitions[*child].values, *copies, &find).map_err(located)?;
            let prefix = format!("{prefix}{}.", instance.name);
            names.charge(prefix.len())?;
            given.iter().try_for_each(|_| names.charge(0))?;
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
            placements.push(Placement { definition: *child, prefix, nets: inner, given, copies });
        }
        pending.extend(placements.into_iter().rev());
    }
    let Subcircuit { name, ports, .. } = root.circuit;
    Ok(Subcircuit { name: name.clone(), ports: ports.clone(), devices, ..Subcircuit::default() })
}

/// The device with its values worked out, for `copies` of the circuit it is in.
fn place_device<'a>(
    mut device: DeviceInstance,
    values: &[Value<'a>],
    copies: Rational,
    find: &impl Fn(Symbol) -> Found<'a>,
    names: &mut FlatNames,
) -> Result<DeviceInstance> {
    let mut multiplied = copies == Rational::ONE;
    if !multiplied && !matches!(device.element, 'M' | 'Q' | 'R' | 'C' | 'D' | 'L') {
        return Err(Refusal::unsupported(WHAT, format!("{:?} has an element letter without a multiplier, but its circuit has one", device.name)));
    }
    let value = device.value.iter_mut().map(|text| (false, text));
    let texts = value.chain(device.parameters.iter_mut().map(|(name, text)| (name.eq_ignore_ascii_case("m"), text)));
    for (value, (is_multiplier, text)) in values.iter().zip(texts) {
        let meaning = value.meaning(find).map_err(Rc::unwrap_or_clone)?;
        if is_multiplier && !multiplied {
            *text = value.multiplied(meaning, copies)?;
            multiplied = true;
        } else if let Some(decimal) = value.decimal(meaning)? {
            *text = decimal;
        } else if let Meaning::OutOfRange(word) | Meaning::Word(word) = meaning {
            // One long word may stand for many parameters, so it counts before it is copied.
            names.spend(word.len())?;
            word.clone_into(text);
        }
    }
    if !multiplied {
        device.parameters.push(("m".into(), copies.decimal()?));
    }
    Ok(device)
}

/// What an instance gives the parameters of its subcircuit, and how many copies of it there are.
fn place_instance<'a>(
    values: &[Value<'a>],
    child: &Circuit<'a>,
    mut copies: Rational,
    find: &impl Fn(Symbol) -> Found<'a>,
) -> Result<(Vec<(usize, Meaning<'a>)>, Rational)> {
    let mut given = Vec::new();
    for value in values {
        let meaning = value.meaning(find).map_err(Rc::unwrap_or_clone)?;
        match child.target(value, meaning)? {
            Target::Copies => copies = copies.times(value.copies(meaning)?)?,
            Target::Parameter(parameter) => given.push((parameter, meaning)),
        }
    }
    Ok((given, copies))
}

/// One placement of a definition, waiting to be expanded.
struct Placement<'a> {
    definition: usize,
    /// The instance names above this placement, each followed by the separator.
    prefix: String,
    /// The flattened name of each net of the definition.
    nets: Vec<Rc<str>>,
    /// The parameters that the instance sets, by position.
    given: Vec<(usize, Meaning<'a>)>,
    /// How many of this placement stand in parallel: the product of the multipliers above it.
    copies: Rational,
}

/// The names in the result so far, and the room left for more.
struct FlatNames {
    budget: usize,
    nets: HashSet<String>,
    devices: HashSet<String>,
}

impl FlatNames {
    fn spend(&mut self, bytes: usize) -> Result<()> {
        self.budget = self.budget.checked_sub(bytes).ok_or_else(|| Refusal::unsupported(WHAT, "flattening needs more than the 1 GiB limit"))?;
        Ok(())
    }

    /// Spend what a word of this length takes.
    fn charge(&mut self, bytes: usize) -> Result<()> {
        self.spend(bytes.saturating_add(ITEM_BYTES))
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
    values: Circuit<'a>,
    /// The distinct nets: the ports, then the others in order of first use.
    nets: Vec<&'a str>,
    /// For each device, the positions of its nets.
    terminals: Vec<Vec<usize>>,
    /// For each instance, the position of its definition and of the nets it connects.
    children: Vec<(usize, Vec<usize>)>,
}

/// The definitions of `top` and everything under it, `top` first. No definition contains itself.
fn reachable<'a>(netlist: &'a Netlist, top: &str, main: &Circuit<'a>) -> Result<Vec<Definition<'a>>> {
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
        let values = Circuit::read(circuit.into(), Some(main)).map_err(|refusal| locate(refusal, WHAT, ""))?;
        values.refuse_circle().map_err(|refusal| locate(refusal, WHAT, ""))?;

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
            let child = find(&instance.subcircuit).map_err(|refusal| locate(refusal, WHAT, &place))?;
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
        definitions.push(Definition { circuit, values, nets: nets.names, terminals, children });
    }

    let uses: Vec<Vec<usize>> = definitions.iter().map(|definition| definition.children.iter().map(|&(child, _)| child).collect()).collect();
    let mut looped = None;
    let mut order = dependencies_first(&uses, |cycle| looped = looped.or(cycle.first().copied()));
    if let Some(looped) = looped {
        return Err(Refusal::invalid(WHAT, format!("subcircuit {:?} contains itself", definitions[looped].circuit.name)));
    }
    order.reverse();
    let circuits: Vec<_> = definitions.iter().map(|definition| &definition.values).collect();
    refuse_captured(main, &circuits, &uses, &order).map_err(|refusal| locate(refusal, WHAT, ""))?;
    Ok(definitions)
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

#[cfg(test)]
mod tests;
