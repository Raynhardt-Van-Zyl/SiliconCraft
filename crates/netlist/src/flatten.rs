//! Hierarchy to one flat subcircuit.

use std::collections::{HashMap, HashSet};
use std::rc::Rc;

use crate::directive::refuse_options;
use crate::expression::is_identifier;
use crate::ground::nets;
use crate::model::bin_of;
use crate::rational::Rational;
use crate::scope::{
    Circuit, Found, Meaning, Source, Symbol, Target, Value, dependencies_first, find, refuse_captured, refuse_outer_words, texts_mut,
};
use crate::shared::{Given, Multiplied, Shared, because_of, multiplied, shared};
use crate::{
    DeviceInstance, Model, Netlist, Refusal, Result, Stimulus, Subcircuit, SubcircuitInstance, brief, folded, is_ground, locate, net_key, number,
};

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
/// The main circuit is not under `top`. Its `.param` definitions, `.global` nets and `.options` play a part, and so does
/// which subcircuits its instances give an `m`. Nothing else of it is looked at. **Whoever puts the result into a netlist
/// has to carry over** `globals`, `models`, `directives` and `includes`. Take the models and directives from
/// [`resolve_parameters`](crate::resolve_parameters), which works out the parameters in them.
///
/// To flatten the main circuit itself, add a subcircuit to the netlist that has its `devices` and `instances`, and
/// flatten that one.
///
/// # Names
///
/// The separator is `.`. A net or device of `top` keeps its name. Below `top`:
///
/// - a net connected to a port takes the name of the net the port is connected to;
/// - a net `0` or `gnd` that is no port is the ground, which is one net everywhere. It is `0` in the result;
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
/// # Ground
///
/// The ground is `0` in the result, whichever of its names the circuit uses, because `0` is ground in every dialect and
/// under every netlist that the result is put into. A signal `v(gnd)` then stands for the same net, and has no waveform
/// either way.
///
/// If `top` has a port `gnd`, that port is the ground too. It keeps its name, since no port can be called `0`. The devices on
/// it are on `gnd` as well if that port is the only way to the ground under `top`, as in most library cells. If anything
/// under `top` is on `0`, or on a `gnd` that is no port, all of them are on `0`: the result has to show that they are on
/// the ground whatever the port is connected to later.
///
/// ngspice 42 connects a port `gnd` below `top` to the ground and ignores the net that the instance gives it. So that net
/// has to be the ground, and any other is refused: the devices would be on one net here and on another in the simulator.
/// [`flatten_as_drawn`] keeps such a port as a port, for a comparison with a layout.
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
/// So multipliers mean parallel copies, on every level. ngspice 42 does not multiply them, and it can ignore one that is
/// further out. A device that might not get the same `m` there is refused, as the crate documentation says. The result
/// has at most one `m` on each device, which all simulators read alike. ngspice 42 fails to load some hierarchies that
/// are flattened here: an instance without an `m` inside one with an `m`, if the inner subcircuit has no parameters.
///
/// # Refusals
///
/// - A subcircuit that contains itself, is not defined in `netlist`, or has another number of ports
///   than its instance has connections.
/// - Two flattened names that are equal, which needs a `.` in one of the original names.
/// - A device below `top` that uses a model from outside the subcircuits, if a model that `top` defines has that name.
///   In the result it would get the one of `top`.
/// - A word on a model or an instance that is the name of a parameter in a circuit above it, or `m`. Some simulators
///   take the value from there, and the result has no such parameter.
/// - A value on an instance, a number with `MIL` and an `m` that ngspice 42 reads differently. The crate documentation
///   has the rules.
/// - A port with the name of a global net, unless the instance connects it to that net. ngspice 42 takes the global
///   net and ignores the connection. The ground is such a net, by the name `gnd`.
/// - An option of the netlist that could change what the values on a device card mean, such as `scale`, because
///   the result has no place for it. Only options that are known not to are left alone.
/// - A value on a device, a model or an instance under `top` that cannot be worked out exactly. The refusal
///   names the value and the instance it is in. A definition of a parameter with such a fault is
///   refused only if something under `top` uses the parameter;
///   [`resolve_parameters`](crate::resolve_parameters) checks them all.
/// - Parameters of a subcircuit under `top` that depend on each other in a circle, even if an instance
///   sets one of them.
/// - A parameter on an instance that the subcircuit does not have, or sets with `.param`.
/// - A net below `top` with a name ending in `!`, that is neither a port nor in `netlist.globals`. Some tools make
///   it global.
/// - A hierarchy that needs more than 1 GiB, counting 64 bytes on top of each word: room for about a
///   million transistors. The values worked out for each instance count too, by their text and 8 bytes
///   for each value and each number, name, sign and operation in it, which bounds the time they take.
///   Instances are expanded one by one from a list, so depth has no limit of its own, but the instance
///   names above each instance count: a chain some 27,000 deep reaches it.
pub fn flatten(netlist: &Netlist, top: &str) -> Result<Subcircuit> {
    flatten_within(netlist, top, GroundPorts::AreGround, MAX_BYTES)
}

/// Flatten a hierarchy as [`flatten`] does, for a comparison with a layout: a port `gnd` below `top` is on the net that its
/// instance connects to it, whether or not that is the ground.
///
/// Many library cells have a port `gnd`, and a layout joins it to the net `vss` of the circuit around it as the instance
/// says. ngspice 42 connects it to `0` instead, so **a result with such a port must not be simulated in place of the
/// netlist**. In a netlist without one, this gives what `flatten` gives.
///
/// Two cases are refused all the same, because then the netlist itself says that the port is the ground: a subcircuit that has
/// a port `gnd` and also uses the ground without it, in itself or in a subcircuit under it, and a netlist with a card
/// `.global gnd`.
pub fn flatten_as_drawn(netlist: &Netlist, top: &str) -> Result<Subcircuit> {
    flatten_within(netlist, top, GroundPorts::AreConnected, MAX_BYTES)
}

/// What a port `gnd` below the top is, if its instance connects another net than the ground.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum GroundPorts {
    /// The ground, as in ngspice. So the connection is refused.
    AreGround,
    /// That net.
    AreConnected,
}

fn flatten_within(netlist: &Netlist, top: &str, ground_ports: GroundPorts, budget: usize) -> Result<Subcircuit> {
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
    let mut spellings = global_nets(netlist).names;
    for net in &root.nets {
        net.global.into_iter().for_each(|at| spellings[at] = net.name);
    }
    let global_nets: Vec<Rc<str>> = spellings.into_iter().map(|net| names.net(net.to_owned())).collect::<Result<_>>()?;
    let ground_port = root.circuit.ports.iter().find(|port| is_ground(port));
    let ground = names.net(ground_port.filter(|_| root.own_ground.is_none()).map_or("0", String::as_str).to_owned())?;
    let is_declared = netlist.globals.iter().any(|net| net.eq_ignore_ascii_case("gnd"));
    let (mut models, mut devices) = (Vec::new(), Vec::new());
    let place_net = |net: &Net<'_>| match net.global {
        Some(at) => Ok(Rc::clone(&global_nets[at])),
        None if is_ground(net.name) => Ok(Rc::clone(&ground)),
        None => names.net(net.name.to_owned()),
    };
    let nets = root.nets.iter().map(place_net).collect::<Result<_>>()?;
    let mut placed = 0;
    let mut pending = vec![Placement { definition: 0, prefix: String::new(), nets, given: Vec::new(), copies: Copies::TOP }];
    while let Some(placement) = pending.pop() {
        let Definition { circuit, values, terminals, uses_own_model, children, shared, .. } = &definitions[placement.definition];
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
        let copies = copies.below_parameter(values, &own).map_err(located)?;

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
            let device = place_device(device, values, copies, &find, &mut names);
            let device = device.map_err(located)?;
            names.device(&device)?;
            devices.push(device);
        }
        // The last instance is pushed first, so that instances expand in order.
        let mut placements = Vec::new();
        for (((instance, values), &(at, ref connections)), shared) in circuit.instances.iter().zip(&values.instances).zip(children).zip(shared) {
            let child = &definitions[at];
            let instantiated = Instantiated { values, name: &instance.subcircuit, child, shared };
            let (given, copies) = instantiated.place(copies, &find, &globals, &mut names).map_err(located)?;
            let prefix = format!("{prefix}{}.", instance.name);
            names.charge(prefix.len())?;
            given.iter().try_for_each(|_| names.charge(0))?;
            let mut inner = Vec::new();
            for (port, net) in child.nets.iter().enumerate() {
                let global = net.global.map(|at| &global_nets[at]).or_else(|| is_ground(net.name).then_some(&ground));
                inner.push(match (connections.get(port).map(|&outer| &nets[outer]), global) {
                    (Some(outer), Some(global)) if outer != global && is_ground(net.name) => {
                        let place = format!("the port {:?} of {:?} is connected to {outer:?}", net.name, instance.subcircuit);
                        let reason = match (ground_ports, child.own_ground) {
                            (GroundPorts::AreGround, _) => {
                                "but ngspice 42 connects a port of that name to the ground and ignores the net; rename the port".to_owned()
                            }
                            (_, Some(own)) => {
                                format!(
                                    "but the subcircuit uses the net {own:?} too, in itself or under it, which is the same ground; rename the port"
                                )
                            }
                            _ if is_declared => "but a .global card makes that name one net everywhere; rename the port".to_owned(),
                            _ => {
                                names.charge(0)?;
                                inner.push(Rc::clone(outer));
                                continue;
                            }
                        };
                        return Err(located(Refusal::unsupported(WHAT, format!("{place}, {reason}"))));
                    }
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
                    (None, None) => names.net(format!("{prefix}{}", net.name))?,
                });
            }
            placements.push(Placement { definition: at, prefix, nets: inner, given, copies });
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
    copies: Copies<'_>,
    find: &impl Fn(Symbol) -> Found<'a>,
    names: &mut FlatNames,
) -> Result<DeviceInstance> {
    // Voltage sources with the same value in parallel are one of them, and have no multiplier.
    let has_multiplier = device.element != 'V';
    let is_multiplied = copies.count != Rational::ONE && has_multiplier;
    if is_multiplied && !matches!(device.element, 'M' | 'Q' | 'R' | 'C' | 'D' | 'L' | 'I') {
        return Err(Refusal::unsupported(WHAT, format!("{:?} has an element letter without a multiplier, but its circuit has one", device.name)));
    }
    let mut own = None;
    for (value, (name, text)) in values.iter().zip(texts_mut(&mut device)) {
        let meaning = value.meaning(find).map_err(Rc::unwrap_or_clone)?;
        let is_multiplier = has_multiplier && name.is_some_and(|name| name.eq_ignore_ascii_case("m"));
        if is_multiplier && !copies.is_plain() {
            own = Some((value.number(meaning)?, value.text));
        }
        if is_multiplier && is_multiplied {
            *text = value.multiplied(meaning, copies.count)?;
        } else {
            names.settle(value, meaning, text)?;
        }
    }
    if has_multiplier {
        copies.refuse_replaced(own).map_err(|refusal| locate(refusal, WHAT, &brief(&device.name)))?;
    }
    if is_multiplied && own.is_none() {
        device.parameters.push(("m".into(), copies.count.decimal()?));
    }
    Ok(device)
}

/// How many of a placement stand in parallel, by each reading.
#[derive(Debug, Clone, Copy)]
struct Copies<'a> {
    /// The product of the multipliers above it.
    count: Rational,
    /// Each `m` that ngspice 42 can give the devices and instances in it in place of their own. There are several if that
    /// depends on the order of the cards. The first is that of the outermost instance with an `m`. One of two always
    /// differs from the product, so a third is left out.
    replacements: [Option<Rational>; 2],
    /// Whether ngspice 42 can leave every `m` in it as it is.
    is_kept: bool,
    /// Whether an instance without an `m` can hide those above it.
    is_hidden: bool,
    /// The subcircuit of an instance without an `m` that has a 1 in ngspice 42 all the same, and the instance that is
    /// the reason. Then the 1 is among the `replacements`.
    elsewhere: Option<(&'a str, &'a SubcircuitInstance)>,
}

impl<'a> Copies<'a> {
    /// Those of the circuit that is flattened.
    const TOP: Self = Self { count: Rational::ONE, replacements: [None; 2], is_kept: true, is_hidden: false, elsewhere: None };

    /// Whether every reading leaves every `m` in the placement as it is.
    fn is_plain(self) -> bool {
        self.count == Rational::ONE && self.replacements == [None; 2]
    }

    fn replace(&mut self, m: Rational) {
        if !self.replacements.contains(&Some(m)) {
            self.replacements.iter_mut().find(|other| other.is_none()).into_iter().for_each(|free| *free = Some(m));
        }
    }

    /// The copies in an instance of `child` with this `m`, for those of the circuit it is in.
    fn below(self, own: Option<Rational>, child: &Definition<'a>) -> Result<Self> {
        let count = own.map_or(Ok(self.count), |own| self.count.times(own))?;
        // ngspice 42 hands an `m` that replaces others on to every instance. A subcircuit that has none ignores it.
        let is_replaced = self.replacements != [None; 2];
        let is_lost = is_replaced && child.multiplied.is_some_and(|multiplied| !multiplied.is_certain);
        let mut below = Self { count, is_kept: is_lost, is_hidden: self.is_hidden || is_lost, ..self };
        if self.is_kept {
            match (own, child.multiplied) {
                (Some(own), _) => below.replace(own),
                (None, None) => below.is_kept = true,
                (None, Some(Multiplied { by, is_certain })) => {
                    below.is_kept = !is_certain;
                    below.replace(Rational::ONE);
                    below.elsewhere = Some((&child.circuit.name, by));
                }
            }
        }
        Ok(below)
    }

    /// Where `m` is from, if it is the 1 of an instance without one.
    fn origin(self, m: Rational) -> Option<String> {
        let (name, by) = self.elsewhere.filter(|_| m == Rational::ONE)?;
        Some(format!("the m=1 that an instance of {} has {}", brief(name), because_of(by)))
    }

    /// The copies for what is in a circuit that may have a parameter `m`. ngspice 42 gives that parameter the
    /// multiplier, and leaves everything below it alone.
    fn below_parameter(self, circuit: &Circuit<'_>, own: &[Found<'_>]) -> Result<Self> {
        let Some(at) = circuit.position("m") else { return Ok(self) };
        for replacement in self.replacements.into_iter().flatten() {
            if !matches!(&own[at], Ok(Meaning::Number(m)) if *m == replacement) {
                let name = brief(circuit.name.unwrap_or_default());
                let reason = format!("subcircuit {name} has a parameter \"m\", and ngspice 42 sets it to {}", replacement.shown());
                let origin = self.origin(replacement).unwrap_or_else(|| "the multiplier of an instance above it".into());
                return Err(Refusal::unsupported(WHAT, format!("{reason}, {origin}; rename the parameter")));
            }
        }
        Ok(Self { count: self.count, ..Self::TOP })
    }

    /// Refuse a device whose `m` is not the same by both readings. `own` is the one on its card, with its text.
    fn refuse_replaced(self, own: Option<(Rational, &str)>) -> Result<()> {
        let m = own.map_or(Rational::ONE, |(m, _)| m);
        let here = m.times(self.count)?;
        let kept = self.is_kept.then_some(m);
        let Some(there) = self.replacements.into_iter().flatten().chain(kept).find(|there| *there != here) else { return Ok(()) };
        if self.is_hidden && self.replacements[0] == Some(here) {
            let reason = "an instance without an m is inside one with an m, and by the order of the cards ngspice 42 can ignore that m here";
            let consequence = format!("so its m is {} or {}", here.shown(), there.shown());
            let advice = "write m=1 on each instance that is inside one with an m";
            return Err(Refusal::unsupported(WHAT, format!("{reason}, {consequence}; {advice}")));
        }
        let reason = "multipliers multiply here, and in ngspice 42 the m of an instance replaces every m below it";
        let origin = self.origin(there).map(|origin| format!(", also {origin}")).unwrap_or_default();
        let consequence = format!("so its m is {} or {}", here.shown(), there.shown());
        let device = match own.map_or(Some("{k}".into()), |(_, text)| times_k(text)) {
            Some(product) => format!("the device m={product}"),
            None => "multiply the m of the device by it".into(),
        };
        // If only one instance has an `m`, that is the product of all.
        let is_nested = !self.replacements.into_iter().flatten().any(|m| m == self.count);
        let inner = if is_nested { "; an instance with m=2 inside another one gets k={2*k}" } else { "" };
        let advice = format!("give the instances a parameter in place of m, such as k with k=1 on the .subckt card, and {device}{inner}");
        Err(Refusal::unsupported(WHAT, format!("{reason}{origin}, {consequence}; {advice}")))
    }
}

/// This multiplier times a parameter `k`, as it can be written on a card, unless it is too long for a message. It has the
/// text and not the value, which can be another one in another instance.
fn times_k(text: &str) -> Option<String> {
    let inside = |open, close| text.strip_prefix(open)?.strip_suffix(close);
    // The braces at the ends of `{a}+{b}` are not a pair.
    let inner = inside('{', '}').filter(|inner| !inner.contains(['{', '}'])).or_else(|| inside('\'', '\'')).unwrap_or(text).trim();
    if inner.len() > 40 {
        return None;
    }
    Some(match number::parse_spice_number(inner) {
        Ok(one) if one == "1" => "{k}".into(),
        Ok(_) => format!("{{{inner}*k}}"),
        Err(_) if is_identifier(inner) => format!("{{{inner}*k}}"),
        Err(_) => format!("{{({inner})*k}}"),
    })
}

/// An instance and its subcircuit.
struct Instantiated<'n, 'a> {
    values: &'n [Value<'a>],
    /// The name of the subcircuit on the instance.
    name: &'n str,
    child: &'n Definition<'a>,
    shared: &'n [Shared<'a>],
}

impl<'a> Instantiated<'_, 'a> {
    /// What the instance gives the parameters of its subcircuit, and how many copies of it there are, for `copies` of
    /// the circuit it is in.
    fn place(
        &self,
        copies: Copies<'a>,
        find: &impl Fn(Symbol) -> Found<'a>,
        globals: &[Found<'a>],
        names: &mut FlatNames,
    ) -> Result<(Vec<(usize, Meaning<'a>)>, Copies<'a>)> {
        let Self { values, name, child, shared } = self;
        let mut given = Vec::new();
        let mut own = None;
        let mut meanings = Vec::with_capacity(values.len());
        for value in *values {
            let meaning = value.meaning(find).map_err(Rc::unwrap_or_clone)?;
            match child.values.target(value, meaning)? {
                Target::Copies => own = Some(value.copies(meaning)?),
                Target::Parameter(parameter) => given.push((parameter, meaning)),
            }
            meanings.push(meaning);
        }
        let instance = Given { values, meanings: &meanings, name, child: Some(&child.values), find, globals };
        instance.refuse_ambiguous(shared, |work| names.spend(work))?;
        Ok((given, copies.below(own, child)?))
    }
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
    copies: Copies<'a>,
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
    /// The name by which it, or else a subcircuit under it, reaches the ground without a port. In a circuit with a port
    /// `gnd` that can only be `0`.
    own_ground: Option<&'a str>,
    /// For each device, the positions of its nets.
    terminals: Vec<Vec<usize>>,
    /// For each device, whether it uses a model of this subcircuit.
    uses_own_model: Vec<bool>,
    /// For each instance, the position of its definition and of the nets it connects.
    children: Vec<(usize, Vec<usize>)>,
    /// For each instance, its values with names that the subcircuit has too.
    shared: Vec<Vec<Shared<'a>>>,
    /// Its `m` in ngspice 42, if it can have one that is only the multiplier of its instance.
    multiplied: Option<Multiplied<'a>>,
}

/// A net of a subcircuit.
struct Net<'a> {
    name: &'a str,
    /// Its position among [`global_nets`], if it is one of them.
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

    let globals = global_nets(netlist);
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
        let nets: Vec<_> = nets.names.into_iter().map(|name| Net { name, global: globals.positions.get(&net_key(name)).copied() }).collect();
        let has_ground_port = circuit.ports.iter().any(|port| is_ground(port));
        let own_ground = self::nets(circuit).find(|net| *net == "0" || !has_ground_port && is_ground(net)).map(String::as_str);
        let is_ambiguous = |net: &&Net<'_>| net.global.is_none() && net.name.ends_with('!');
        if let Some(Net { name, .. }) = nets[circuit.ports.len()..].iter().find(is_ambiguous).filter(|_| below_top) {
            let reason = format!("net {name:?} in {:?} may be global or local, depending on the tool", circuit.name);
            return Err(Refusal::unsupported(WHAT, format!("{reason}; connect it through a port, or declare it with .global")));
        }
        let own_models: HashSet<String> =
            circuit.models.iter().flat_map(|model| [Some(model.name.as_str()), bin_of(&model.name)]).flatten().map(folded).collect();
        let uses_own_model = |device: &DeviceInstance| device.model.as_ref().is_some_and(|model| own_models.contains(&folded(model)));
        let uses_own_model = circuit.devices.iter().map(uses_own_model).collect();
        definitions.push(Definition { circuit, values, nets, own_ground, terminals, uses_own_model, children, shared: Vec::new(), multiplied: None });
    }

    let uses: Vec<Vec<usize>> = definitions.iter().map(|definition| definition.children.iter().map(|&(child, _)| child).collect()).collect();
    let mut looped = None;
    let mut order = dependencies_first(&uses, |cycle| looped = looped.or(cycle.first().copied()));
    if let Some(looped) = looped {
        return Err(Refusal::invalid(WHAT, format!("subcircuit {:?} contains itself", definitions[looped].circuit.name)));
    }
    for &at in &order {
        let below = uses[at].iter().find_map(|&child| definitions[child].own_ground);
        definitions[at].own_ground = definitions[at].own_ground.or(below);
    }
    order.reverse();
    let circuits: Vec<_> = definitions.iter().map(|definition| &definition.values).collect();
    let is_certain = refuse_captured(main, &circuits, &uses, &order).and_then(|()| refuse_outer_words(&circuits, &uses, &order));
    is_certain.map_err(|refusal| locate(refusal, WHAT, ""))?;

    // Like ngspice 42, this counts the instances of the main circuit and those of everything it contains, and here those of
    // `top` and below it too. Others are never used.
    let multiplied = multiplied([&netlist.instances[..], &definitions[0].circuit.instances], |name| by_name.get(name).copied());
    let multiplied = |definition: &Definition<'_>| multiplied.get(&folded(&definition.circuit.name)).copied();
    let shared_with_children = |definition: &Definition<'a>| -> Vec<_> {
        let instances = definition.values.instances.iter().zip(&definition.children);
        let shared = instances.map(|(values, &(child, _))| {
            let child = &definitions[child];
            shared(values, &definition.values, main, Some(&child.values), multiplied(child))
        });
        shared.collect()
    };
    let all_shared: Vec<_> = definitions.iter().map(shared_with_children).collect();
    for (definition, shared) in definitions.iter_mut().zip(all_shared) {
        definition.multiplied = multiplied(definition);
        definition.shared = shared;
    }
    Ok(definitions)
}

/// The distinct nets that `.global` cards name. The ground is not among them: it is one net everywhere without a card.
fn global_nets(netlist: &Netlist) -> Nets<'_> {
    let mut nets = Nets::default();
    netlist.globals.iter().filter(|net| !is_ground(net)).for_each(|net| _ = nets.position(net));
    nets
}

/// The distinct nets of one circuit. All names of the ground are one of them.
#[derive(Default)]
struct Nets<'a> {
    names: Vec<&'a str>,
    positions: HashMap<String, usize>,
}

impl<'a> Nets<'a> {
    fn position(&mut self, net: &'a str) -> usize {
        *self.positions.entry(net_key(net)).or_insert_with(|| {
            self.names.push(net);
            self.names.len() - 1
        })
    }
}

#[cfg(test)]
mod tests;
