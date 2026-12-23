//! Hierarchy to one flat subcircuit.

use std::collections::{HashMap, HashSet};
use std::rc::Rc;

use crate::directive::refuse_options;
use crate::model::bin_of;
use crate::rational::Rational;
use crate::scope::{
    Circuit, Found, Meaning, Source, Symbol, Target, Value, dependencies_first, find, refuse_captured, refuse_outer_words, texts_mut,
};
use crate::{DeviceInstance, Model, Netlist, Refusal, Result, Stimulus, Subcircuit, brief, folded, locate};

const WHAT: &str = "netlist::flatten";

/// The limit on the text that flattening makes: 1 GiB, counting [`ITEM_BYTES`] on top of each name and
/// each other word. Most words are short, so without that the limit would not bound memory.
const MAX_BYTES: usize = 1 << 30;
/// About what one word takes besides its text: a `String` and its allocation.
const ITEM_BYTES: usize = 64;

/// Flatten the hierarchy under the subcircuit `top` into one subcircuit, with hierarchical names.
///
/// The result has the name and ports of `top`. Its devices are those of `top`, then those under each of
/// its instances in order, sources among them. The files in `netlist.includes` are not read, so a net that one
/// of them makes global is taken as local, and a parameter that one of them defines is not defined.
///
/// The main circuit is not under `top`. Its `.param` definitions, `.global` nets and `.options` play a part, and
/// nothing else of it is looked at. **Whoever puts the result into a netlist has to carry over** `globals`, `models`, `directives` and
/// `includes`. Take the models and directives from [`resolve_parameters`](crate::resolve_parameters), which works out
/// the parameters in them.
///
/// To flatten the main circuit itself, add a subcircuit to the netlist that has its `devices` and `instances`, and
/// flatten that one.
///
/// # Names
///
/// The separator is `.`. A net or device of `top` keeps its name. Below `top`:
///
/// - a net connected to a port takes the name of the net the port is connected to;
/// - net `0` is ground everywhere and stays `0`;
/// - a net in `netlist.globals` keeps its name too, and is the same net everywhere;
/// - any other net `n` under instance `X2` of instance `X1` is `X1.X2.n`;
/// - device `M1` there is `M.X1.X2.M1`, so that its name still starts with its element letter;
/// - a model `nch` that the subcircuit of `X2` defines is `X1.X2.nch`, and so it is on the devices there that use it.
///   Every instance gets its own, because the parameters of a model can depend on those of the instance. The bins
///   `nch.1` and `nch.2` of a model become `X1.X2.nch.1` and `X1.X2.nch.2`, and devices use them as `X1.X2.nch`.
///
/// Nets keep the names that ngspice gives them in the hierarchy, wherever the result is placed. Devices do so only in
/// the main circuit: in an instance `X0`, ngspice 42 calls the device above `m.x0.m.x1.x2.m1` and no longer
/// `m.x0.x1.x2.m1`. **A `.save` or `.dc` card that names a device below `top` then has to be changed.** ngspice 42
/// writes zeros for the current of one that it does not find.
///
/// Each net has one spelling in the result: that of the port, or else of its first use,
/// looking at devices before instances. A global net that `top` does not use has the spelling of its `.global` card.
///
/// # Values
///
/// Every value is worked out for each instance, by the rules in the crate documentation. `top` itself
/// has its default parameters, and the result has no parameters, because they are already applied. A
/// plain number keeps its spelling, and every other number becomes a canonical decimal.
///
/// An instance with `m=3` stands for three in parallel. The devices under it get three times their
/// `m`, or `m=3` if they have none, and multipliers on nested instances multiply. All elements that this crate reads
/// take `m`, though SPICE3 itself has it on none, except `V`. A voltage source stays as it is: three equal ones in
/// parallel are one, and its current is then that of all three.
///
/// So multipliers mean parallel copies, on every level. **ngspice 42 does not multiply them.** In a subcircuit that some
/// instance gives an `m`, each device and instance gets that `m` in place of its own, and 1 where the instance has none.
///
/// # Refusals
///
/// - A subcircuit that contains itself, is not defined in `netlist`, or has another number of ports
///   than its instance has connections.
/// - Two flattened names that are equal, which needs a `.` in one of the original names.
/// - A device below `top` that uses a model from outside the subcircuits, if a model that `top` defines has that name.
///   In the result it would get the one of `top`.
/// - A word on a model that is the name of a parameter in a circuit above it, or `m`. Some simulators take the value
///   from there, and the result has no such parameter.
/// - A port with the name of a global net, unless the instance connects it to that net. ngspice 42 takes the global
///   net and ignores the connection.
/// - An option of the netlist that could change what the values on a device card mean, such as `scale`, because
///   the result has no place for it. Only options that are known not to are left alone.
/// - A value on a device, a model or an instance under `top` that cannot be worked out exactly. The refusal
///   names the value and the instance it is in. A definition of a parameter with such a fault is
///   refused only if something under `top` uses the parameter;
///   [`resolve_parameters`](crate::resolve_parameters) checks them all.
/// - Parameters of a subcircuit under `top` that depend on each other in a circle, even if an instance
///   sets one of them.
/// - A parameter on an instance that the subcircuit does not have, or sets with `.param`.
/// - A net below `top` named `gnd`, or ending in `!`, that is neither a port nor in `netlist.globals`. Some tools make
///   it global.
/// - A hierarchy that needs more than 1 GiB, counting 64 bytes on top of each word: room for about a
///   million transistors. The values worked out for each instance count too, by their text and 8 bytes
///   for each value and each number, name, sign and operation in it, which bounds the time they take.
///   Instances are expanded one by one from a list, so depth has no limit of its own, but the instance
///   names above each instance count: a chain some 27,000 deep reaches it.
pub fn flatten(netlist: &Netlist, top: &str) -> Result<Subcircuit> {
    flatten_within(netlist, top, MAX_BYTES)
}

fn flatten_within(netlist: &Netlist, top: &str, budget: usize) -> Result<Subcircuit> {
    refuse_options(netlist, true, WHAT)?;
    let main = Source { definitions: &netlist.parameters, ..Source::default() };
    let main = Circuit::read(main, None).map_err(|refusal| locate(refusal, WHAT, ""))?;
    let globals = main.evaluate(&[], |_, defined| defined);
    let definitions = reachable(netlist, top, &main)?;
    let Some(root) = definitions.first() else {
        return Err(Refusal::invalid(WHAT, format!("subcircuit {top:?} is not defined")));
    };

    let mut names = FlatNames { budget, nets: HashSet::new(), devices: HashSet::new(), models: HashMap::new() };
    // All of them, so that no other net gets the name of one that is not used.
    let mut spellings = distinct(&netlist.globals).names;
    for net in &root.nets {
        net.global.into_iter().for_each(|at| spellings[at] = net.name);
    }
    let global_nets: Vec<Rc<str>> = spellings.into_iter().map(|net| names.net(net.to_owned())).collect::<Result<_>>()?;
    let (mut models, mut devices) = (Vec::new(), Vec::new());
    let place_net = |net: &Net<'_>| net.global.map_or_else(|| names.net(net.name.to_owned()), |at| Ok(Rc::clone(&global_nets[at])));
    let nets = root.nets.iter().map(place_net).collect::<Result<_>>()?;
    let mut placed = 0;
    let mut pending = vec![Placement { definition: 0, prefix: String::new(), nets, given: Vec::new(), copies: Rational::ONE }];
    while let Some(placement) = pending.pop() {
        let Definition { circuit, values, terminals, uses_own_model, children, .. } = &definitions[placement.definition];
        placed += 1;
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

        for (model, values) in circuit.models.iter().zip(&values.models) {
            let mut model = Model { name: format!("{prefix}{}", model.name), ..model.clone() };
            for (value, (_, text)) in values.iter().zip(&mut model.parameters) {
                value.meaning(&find).map_err(Rc::unwrap_or_clone).and_then(|meaning| names.settle(value, meaning, text)).map_err(located)?;
            }
            names.model(&model, placed)?;
            models.push(model);
        }
        for (((device, terminals), uses_own_model), values) in circuit.devices.iter().zip(terminals).zip(uses_own_model).zip(&values.devices) {
            let name = if prefix.is_empty() { device.name.clone() } else { format!("{}.{prefix}{}", device.element, device.name) };
            let terminals = terminals.iter().map(|&net| nets[net].to_string()).collect();
            let mut device = DeviceInstance { name, terminals, ..device.clone() };
            if let (true, Some(model)) = (uses_own_model, &mut device.model) {
                model.insert_str(0, prefix);
            }
            let device = place_device(device, values, *copies, &find, &mut names);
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
                let global = net.global.map(|at| &global_nets[at]);
                inner.push(match (connections.get(port).map(|&outer| &nets[outer]), global) {
                    (Some(outer), Some(global)) if outer != global => {
                        let reason = format!(
                            "the port {:?} of {:?} is connected to {outer:?}, but it has the name of a global net",
                            net.name, instance.subcircuit
                        );
                        return Err(located(Refusal::unsupported(WHAT, format!("{reason}, which some simulators take instead; rename the port"))));
                    }
                    (Some(net), _) | (None, Some(net)) => {
                        names.charge(0)?;
                        Rc::clone(net)
                    }
                    (None, None) if net.name == "0" => Rc::from("0"),
                    (None, None) => names.net(format!("{prefix}{}", net.name))?,
                });
            }
            placements.push(Placement { definition: *child, prefix, nets: inner, given, copies });
        }
        pending.extend(placements.into_iter().rev());
    }
    for Definition { circuit, uses_own_model, .. } in &definitions {
        let outside = circuit.devices.iter().zip(uses_own_model).filter(|(_, uses_own_model)| !**uses_own_model);
        for (device, model) in outside.filter_map(|(device, _)| Some((device, device.model.as_ref()?))) {
            if names.models.contains_key(&folded(model)) {
                let reason = format!("{:?} in {:?} uses the model {model:?} from outside the subcircuit", device.name, circuit.name);
                return Err(Refusal::unsupported(
                    WHAT,
                    format!("{reason}, and in the flattened circuit another one has that name; rename one of them"),
                ));
            }
        }
    }
    let Subcircuit { name, ports, .. } = root.circuit;
    Ok(Subcircuit { name: name.clone(), ports: ports.clone(), models, devices, ..Subcircuit::default() })
}

/// The device with its values worked out, for `copies` of the circuit it is in.
fn place_device<'a>(
    mut device: DeviceInstance,
    values: &[Value<'a>],
    copies: Rational,
    find: &impl Fn(Symbol) -> Found<'a>,
    names: &mut FlatNames,
) -> Result<DeviceInstance> {
    // Voltage sources with the same value in parallel are one of them.
    let mut multiplied = copies == Rational::ONE || device.element == 'V';
    if !multiplied && !matches!(device.element, 'M' | 'Q' | 'R' | 'C' | 'D' | 'L' | 'I') {
        return Err(Refusal::unsupported(WHAT, format!("{:?} has an element letter without a multiplier, but its circuit has one", device.name)));
    }
    for (value, (name, text)) in values.iter().zip(texts_mut(&mut device)) {
        let meaning = value.meaning(find).map_err(Rc::unwrap_or_clone)?;
        if !multiplied && name.is_some_and(|name| name.eq_ignore_ascii_case("m")) {
            *text = value.multiplied(meaning, copies)?;
            multiplied = true;
        } else {
            names.settle(value, meaning, text)?;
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
    /// Each name that a device can use for a model of the result, with the number of the placement it is from, and
    /// whether a model has just this name. Otherwise it is that of its bins.
    models: HashMap<String, (usize, bool)>,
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

    /// Write what `value` means over its text, unless the text says it already.
    fn settle(&mut self, value: &Value<'_>, meaning: Meaning<'_>, text: &mut String) -> Result<()> {
        if let Some(decimal) = value.decimal(meaning)? {
            *text = decimal;
        } else if let Meaning::OutOfRange(word) | Meaning::Word(word) = meaning {
            // One long word may stand for many parameters, so it counts before it is copied.
            self.spend(word.len())?;
            word.clone_into(text);
        }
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
        // Written out in full, so that a field added to a device breaks this line instead of escaping the limit.
        let DeviceInstance { name, element: _, terminals, value, model, parameters, stimulus } = device;
        let texts = terminals.iter().chain(value).chain(model).chain(parameters.iter().flat_map(|(name, value)| [name, value]));
        let texts = texts.chain(stimulus.iter().flat_map(Stimulus::texts).map(|(_, text)| text));
        self.charge(texts.fold(name.len(), |bytes, text| bytes.saturating_add(text.len()).saturating_add(ITEM_BYTES)))?;
        if !self.devices.insert(folded(name)) {
            return Err(Refusal::invalid(WHAT, format!("two different devices would both be named {name:?}")));
        }
        Ok(())
    }

    fn model(&mut self, model: &Model, placement: usize) -> Result<()> {
        let Model { name, kind, parameters } = model;
        let texts = [name, kind].into_iter().chain(parameters.iter().flat_map(|(name, value)| [name, value]));
        self.charge(texts.fold(name.len(), |bytes, text| bytes.saturating_add(text.len()).saturating_add(ITEM_BYTES)))?;
        for (used, is_exact) in [(Some(name.as_str()), true), (bin_of(name), false)] {
            let Some(used) = used else { continue };
            let (other, has_one) = self.models.entry(folded(used)).or_insert((placement, false));
            if *other != placement || (is_exact && *has_one) {
                return Err(Refusal::invalid(WHAT, format!("two different models would both be used by the name {used:?}")));
            }
            *has_one |= is_exact;
        }
        Ok(())
    }
}

/// A subcircuit with its names resolved to positions.
struct Definition<'a> {
    circuit: &'a Subcircuit,
    values: Circuit<'a>,
    /// The distinct nets: the ports, then the others in order of first use.
    nets: Vec<Net<'a>>,
    /// For each device, the positions of its nets.
    terminals: Vec<Vec<usize>>,
    /// For each device, whether it uses a model of this subcircuit.
    uses_own_model: Vec<bool>,
    /// For each instance, the position of its definition and of the nets it connects.
    children: Vec<(usize, Vec<usize>)>,
}

/// A net of a subcircuit.
struct Net<'a> {
    name: &'a str,
    /// Its position among the distinct nets of `netlist.globals`, if it is one of them.
    global: Option<usize>,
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

    let globals = distinct(&netlist.globals);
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
        let nets: Vec<_> = nets.names.into_iter().map(|name| Net { name, global: globals.positions.get(&folded(name)).copied() }).collect();
        let is_ambiguous = |net: &&Net<'_>| net.global.is_none() && (net.name.eq_ignore_ascii_case("gnd") || net.name.ends_with('!'));
        if let Some(Net { name, .. }) = nets[circuit.ports.len()..].iter().find(is_ambiguous).filter(|_| below_top) {
            let reason = format!("net {name:?} in {:?} may be global or local, depending on the tool", circuit.name);
            return Err(Refusal::unsupported(WHAT, format!("{reason}; connect it through a port, or declare it with .global")));
        }
        let own_models: HashSet<String> =
            circuit.models.iter().flat_map(|model| [Some(model.name.as_str()), bin_of(&model.name)]).flatten().map(folded).collect();
        let uses_own_model = |device: &DeviceInstance| device.model.as_ref().is_some_and(|model| own_models.contains(&folded(model)));
        let uses_own_model = circuit.devices.iter().map(uses_own_model).collect();
        definitions.push(Definition { circuit, values, nets, terminals, uses_own_model, children });
    }

    let uses: Vec<Vec<usize>> = definitions.iter().map(|definition| definition.children.iter().map(|&(child, _)| child).collect()).collect();
    let mut looped = None;
    let mut order = dependencies_first(&uses, |cycle| looped = looped.or(cycle.first().copied()));
    if let Some(looped) = looped {
        return Err(Refusal::invalid(WHAT, format!("subcircuit {:?} contains itself", definitions[looped].circuit.name)));
    }
    order.reverse();
    let circuits: Vec<_> = definitions.iter().map(|definition| &definition.values).collect();
    let is_certain = refuse_captured(main, &circuits, &uses, &order).and_then(|()| refuse_outer_words(&circuits, &uses, &order));
    is_certain.map_err(|refusal| locate(refusal, WHAT, ""))?;
    Ok(definitions)
}

fn distinct(names: &[String]) -> Nets<'_> {
    let mut nets = Nets::default();
    names.iter().for_each(|net| _ = nets.position(net));
    nets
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
