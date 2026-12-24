//! One side as one flat circuit, with every value worked out.

use std::borrow::Cow;
use std::collections::{BTreeMap, HashMap, HashSet};

use siliconcraft_netlist::{DeviceInstance, Netlist, Subcircuit, SubcircuitInstance, flatten_as_drawn, is_ground, net_key};

use crate::circuit::{Rules, folded, locate, positional};
use crate::{GroundPort, Refusal, Result, Side, Source};

/// Flatten one side, without reading the values that `rules` ignore. `place` starts the reason of a refusal.
///
/// A port `gnd` is on the net that its instance gives it, as [`flatten_as_drawn`] says and as a layout is drawn.
///
/// This refuses some netlists that `flatten_as_drawn` accepts: one with files that were not read, which could define or join
/// anything, one with models inside a subcircuit, which have no name that the other side could use, and one in which
/// [`Hierarchy`] finds something that the flat circuit would not show.
pub(crate) fn flat(source: Source<'_>, rules: &Rules, what: &'static str, place: &str) -> Result<Subcircuit> {
    let unsupported = |reason: String| Refusal::unsupported(what, format!("{place}{reason}"));
    if let Some(path) = source.netlist.includes.first() {
        return Err(unsupported(format!("the netlist includes {path:?}, which has not been read")));
    }
    let netlist = without_ignored(source.netlist, rules);
    let circuit = flatten_as_drawn(&netlist, source.top).map_err(|refusal| locate(refusal, what, place))?;
    let hierarchy = Hierarchy::new(&netlist, source.top);
    hierarchy.refuse_empty().and_then(|()| hierarchy.refuse_outer_words()).map_err(unsupported)?;
    if let Some(model) = circuit.models.first() {
        let reason = "is defined inside a subcircuit, so a device elsewhere with a model of that name could be another one";
        return Err(unsupported(format!("the model {:?} {reason}; define it outside the subcircuits", model.name)));
    }
    Ok(circuit)
}

/// The ports named `gnd` that are on another net than the ground somewhere under the top, for a netlist that [`flat`]
/// accepted.
pub(crate) fn ground_ports(source: Source<'_>, side: Side) -> Vec<GroundPort> {
    let circuits = &source.netlist.subcircuits;
    let hierarchy = Hierarchy::new(source.netlist, source.top);
    // For each port of each circuit, whether it is on another net somewhere. Those above a circuit come before it.
    let mut is_elsewhere: Vec<Vec<bool>> = circuits.iter().map(|circuit| vec![false; circuit.ports.len()]).collect();
    if let Some(&top) = hierarchy.order.first() {
        is_elsewhere[top] = circuits[top].ports.iter().map(|port| !is_ground(port)).collect();
    }
    let mut found: BTreeMap<usize, GroundPort> = BTreeMap::new();
    for &at in &hierarchy.order {
        let ports: HashMap<String, usize> = circuits[at].ports.iter().map(|port| net_key(port)).zip(0..).collect();
        for instance in &circuits[at].instances {
            // A library transistor is no subcircuit here.
            let Some(child) = hierarchy.position(&instance.subcircuit) else { continue };
            for (place, (port, net)) in circuits[child].ports.iter().zip(&instance.connections).enumerate() {
                if ports.get(&net_key(net)).map_or(!is_ground(net), |&port| is_elsewhere[at][port]) {
                    is_elsewhere[child][place] = true;
                    if is_ground(port) {
                        let new = || GroundPort { side, subcircuit: circuits[child].name.clone(), port: port.clone(), instances: 0 };
                        found.entry(child).or_insert_with(new).instances += 1;
                    }
                }
            }
        }
    }
    found.into_values().collect()
}

/// The number of `M` lines under the top that name one of `models`, for a netlist that [`with_transistors`] accepted.
pub(crate) fn model_lines(source: Source<'_>, models: &[String]) -> usize {
    let models: HashSet<String> = models.iter().map(|model| folded(model)).collect();
    if models.is_empty() {
        return 0;
    }
    let hierarchy = Hierarchy::new(source.netlist, source.top);
    let devices = hierarchy.order.iter().flat_map(|&at| &source.netlist.subcircuits[at].devices);
    devices.filter(|device| is_transistor_of(device, &|name| models.contains(&folded(name)))).count()
}

/// Whether a device is an `M` whose model is listed.
fn is_transistor_of(device: &DeviceInstance, is_listed: &dyn Fn(&str) -> bool) -> bool {
    device.element == 'M' && device.model.as_deref().is_some_and(is_listed)
}

/// The netlist with an `M` in place of every instance of a subcircuit that `models` lists, with the same name,
/// nets and parameters. The model library describes each of them as one transistor, so there is nothing in the
/// netlist to flatten. An `M` that already names such a subcircuit stays as it is. A netlist that contradicts the
/// model library is refused.
pub(crate) fn with_transistors<'a>(netlist: &'a Netlist, models: &[String], what: &'static str, place: &str) -> Result<Cow<'a, Netlist>> {
    let models: HashSet<String> = models.iter().map(|model| folded(model)).collect();
    if models.is_empty() {
        return Ok(Cow::Borrowed(netlist));
    }
    let invalid = |reason: String| Err(Refusal::invalid(what, format!("{place}{reason}")));
    let is_listed = |name: &str| models.contains(&folded(name));
    if let Some(circuit) = netlist.subcircuits.iter().find(|circuit| is_listed(&circuit.name)) {
        return invalid(format!("the netlist defines subcircuit {:?}, which the options list as one transistor of a model library", circuit.name));
    }
    // With a card for it, an `M` is a transistor of that model, whose sizes can mean something else than those of the subcircuit.
    let own_model = netlist.models.iter().chain(netlist.subcircuits.iter().flat_map(|circuit| &circuit.models));
    let own_model = own_model.filter(|model| is_listed(&model.name)).map(|model| folded(&model.name)).collect::<HashSet<_>>();
    for circuit in &netlist.subcircuits {
        let is_ambiguous = |device: &&DeviceInstance| is_transistor_of(device, &|name| own_model.contains(&folded(name)));
        if let Some(device) = circuit.devices.iter().find(is_ambiguous) {
            let model = device.model.as_deref().unwrap_or_default();
            let reason = "for which the netlist has a .model card, but the options list it as a subcircuit of a model library";
            return invalid(format!("{:?} in {:?} uses the model {model:?}, {reason}", device.name, circuit.name));
        }
        if let Some(instance) = circuit.instances.iter().find(|instance| is_listed(&instance.subcircuit) && instance.connections.len() != 4) {
            let (name, count) = (&instance.name, instance.connections.len());
            return invalid(format!(
                "{name:?} in {:?} connects {count} nets to the transistor {:?}, which has 4: drain, gate, source and bulk",
                circuit.name, instance.subcircuit
            ));
        }
    }
    let mut netlist = netlist.clone();
    for circuit in &mut netlist.subcircuits {
        let (transistors, others) = std::mem::take(&mut circuit.instances).into_iter().partition(|instance| is_listed(&instance.subcircuit));
        circuit.instances = others;
        let transistors: Vec<SubcircuitInstance> = transistors;
        circuit.devices.extend(transistors.into_iter().map(|SubcircuitInstance { name, subcircuit, connections, parameters }| DeviceInstance {
            name,
            element: 'M',
            terminals: connections,
            value: None,
            model: Some(subcircuit),
            stimulus: None,
            parameters,
        }));
    }
    Ok(Cow::Owned(netlist))
}

/// The netlist with a plain number in place of every value that is ignored, so that no fault in one is found.
/// The parameters themselves stay, because a device can mean something else without one: in `R1 a b {x} rpoly`,
/// `rpoly` can only be a model.
fn without_ignored<'a>(netlist: &'a Netlist, rules: &Rules) -> Cow<'a, Netlist> {
    if !rules.ignores_any() {
        return Cow::Borrowed(netlist);
    }
    let mut netlist = netlist.clone();
    for device in netlist.subcircuits.iter_mut().flat_map(|circuit| &mut circuit.devices) {
        let element = device.element;
        let by_position = device.value.iter_mut().filter_map(|text| Some((positional(element)?, text)));
        let by_name = device.parameters.iter_mut().map(|(name, text)| (name.as_str(), text));
        by_position.chain(by_name).filter(|(name, _)| rules.ignores(element, name)).for_each(|(_, text)| "1".clone_into(text));
    }
    Cow::Owned(netlist)
}

/// The subcircuits of a netlist that `flatten` accepted.
struct Hierarchy<'a> {
    netlist: &'a Netlist,
    /// Each subcircuit by its name in lower case.
    positions: HashMap<String, usize>,
    /// For each instance in each subcircuit, the position of what it is an instance of.
    children: Vec<Vec<usize>>,
    /// The top and everything under it, each after all that contain it.
    order: Vec<usize>,
}

impl<'a> Hierarchy<'a> {
    fn new(netlist: &'a Netlist, top: &str) -> Self {
        let circuits = &netlist.subcircuits;
        let positions: HashMap<String, usize> = circuits.iter().zip(0..).map(|(circuit, at)| (folded(&circuit.name), at)).collect();
        let position = |name: &str| positions.get(&folded(name)).copied();
        let inside = |circuit: &Subcircuit| circuit.instances.iter().filter_map(|instance| position(&instance.subcircuit)).collect();
        let children: Vec<Vec<usize>> = circuits.iter().map(inside).collect();

        // Count the instances of each circuit under the top. Then a circuit follows once all of them have been seen.
        let mut unseen = vec![0_usize; circuits.len()];
        let mut found: Vec<usize> = position(top).into_iter().collect();
        let mut order = found.clone();
        let mut next = 0;
        while let Some(&at) = found.get(next) {
            for &child in &children[at] {
                if unseen[child] == 0 {
                    found.push(child);
                }
                unseen[child] += 1;
            }
            next += 1;
        }
        next = 0;
        while let Some(&at) = order.get(next) {
            for &child in &children[at] {
                unseen[child] -= 1;
                if unseen[child] == 0 {
                    order.push(child);
                }
            }
            next += 1;
        }
        Self { netlist, positions, children, order }
    }

    fn position(&self, name: &str) -> Option<usize> {
        self.positions.get(&folded(name)).copied()
    }

    /// Refuse an instance of a subcircuit with nothing in it. It leaves no trace in the flat circuit, and usually
    /// stands for a cell that is described elsewhere.
    fn refuse_empty(&self) -> std::result::Result<(), String> {
        let circuits = &self.netlist.subcircuits;
        let is_empty = |child: &usize| circuits[*child].devices.is_empty() && circuits[*child].instances.is_empty();
        for &at in &self.order {
            if let Some(place) = self.children[at].iter().position(is_empty) {
                let (instance, circuit) = (&circuits[at].instances[place], &circuits[at].name);
                let reason = "which has nothing in it, so the instance would be lost; describe the subcircuit or remove the instance";
                return Err(format!("instance {:?} in {circuit:?} is of subcircuit {:?}, {reason}", instance.name, instance.subcircuit));
            }
        }
        Ok(())
    }

    /// Refuse a word that has a value in a circuit further out, as a parameter or as the multiplier `m`. `flatten`
    /// keeps it as a word, but some simulators would find it there, so equal words could be different values. The
    /// model of an `M`, `Q` or `D` is refused for a parameter of its own circuit too, which `flatten` also ignores.
    fn refuse_outer_words(&self) -> std::result::Result<(), String> {
        let circuits = &self.netlist.subcircuits;
        let own = |at: usize| circuits[at].parameters.iter().chain(&circuits[at].local_parameters).map(|(name, _)| folded(name));
        // `flatten` has refused a name that both an outer circuit and a `.param` outside every subcircuit define.
        let defined: HashSet<String> = self.order.iter().flat_map(|&at| own(at)).chain(["m".to_owned()]).collect();
        let open_words = |&at: &usize| {
            let own: HashSet<String> = own(at).collect();
            let is_open = |(name, word): &(String, Word<'_>)| defined.contains(name) && (word.is_only_a_name || !own.contains(name));
            words(&circuits[at]).map(|word| (folded(word.name), word)).filter(is_open).collect()
        };
        let open: Vec<Vec<(String, Word<'_>)>> = self.order.iter().map(open_words).collect();

        let mut names: Vec<&String> = open.iter().flatten().map(|(name, _)| name).collect();
        names.sort_unstable();
        names.dedup();
        let number = |name: &String| names.binary_search(&name).ok();
        let read: Vec<Vec<usize>> = open.iter().map(|words| words.iter().filter_map(|(name, _)| number(name)).collect()).collect();
        let declared: Vec<Vec<usize>> = self.order.iter().map(|&at| own(at).filter_map(|name| number(&name)).collect()).collect();
        let multiplier = number(&"m".to_owned());
        // One bit for each name keeps the memory in proportion to the netlist.
        for first in (0..names.len()).step_by(64) {
            let bit = |number: usize| if (first..first + 64).contains(&number) { 1_u64 << (number - first) } else { 0 };
            let mut outside = vec![0_u64; circuits.len()];
            for (place, &at) in self.order.iter().enumerate() {
                let seen = declared[place].iter().fold(outside[at], |seen, &number| seen | bit(number));
                if let Some(found) = read[place].iter().position(|&number| seen & bit(number) != 0) {
                    return Err(open[place][found].1.refusal(&circuits[at].name));
                }
                let below = seen | multiplier.map_or(0, bit);
                self.children[at].iter().for_each(|&child| outside[child] |= below);
            }
        }
        Ok(())
    }
}

/// Text that `flatten` may have kept as a word, and where it stands.
struct Word<'a> {
    /// The device, or nothing for the default of a parameter.
    card: Option<&'a str>,
    field: &'a str,
    text: &'a str,
    /// What could have a value: the whole text, or a name in a model.
    name: &'a str,
    /// Whether this is the model of an `M`, `Q` or `D`, which `flatten` takes as a name whatever it could stand for.
    is_only_a_name: bool,
}

impl Word<'_> {
    /// Why this word is refused in a circuit, and what helps.
    fn refusal(&self, circuit: &str) -> String {
        let Self { card, field, text, name, is_only_a_name } = self;
        let card = card.map(|card| format!(" of {card:?}")).unwrap_or_default();
        let which = if name == text { "which".to_owned() } else { format!("in which {name:?}") };
        let reason = if name.eq_ignore_ascii_case("m") {
            "is the multiplier of the instance in some simulators; use another word".to_owned()
        } else if *is_only_a_name {
            "is also the name of a parameter, so instances could mean different models by it; rename the parameter".to_owned()
        } else {
            format!("has a value only outside {circuit:?}, and simulators differ on whether that counts; give {circuit:?} a parameter for it")
        };
        format!("{field:?}{card} in subcircuit {circuit:?} is the word {text:?}, {which} {reason}")
    }
}

/// Every text in a circuit that can be a word, which a `.param` definition cannot. `flatten` looks at those on instances
/// itself. In `R1 a b rval` the model is one, because some simulators take it as the value. They would also calculate
/// `rval*2`, so there each name counts, as it does in `flatten`. The model of an `M`, `Q` or `D` could be a parameter
/// that names one.
fn words(circuit: &Subcircuit) -> impl Iterator<Item = Word<'_>> {
    fn given<'a>(card: Option<&'a str>, parameters: &'a [(String, String)]) -> impl Iterator<Item = Word<'a>> {
        parameters.iter().map(move |(name, text)| Word { card, field: name, text, name: text, is_only_a_name: false })
    }
    let devices = circuit.devices.iter().flat_map(|device| {
        let is_passive = matches!(device.element, 'R' | 'C' | 'L');
        let model = device.model.as_deref().filter(|_| device.value.is_none() || !is_passive);
        let card = Some(device.name.as_str());
        let names = model.into_iter().flat_map(move |text| {
            let names = text.split(move |c: char| is_passive && !c.is_ascii_alphanumeric() && c != '_');
            names.map(move |name| Word { card, field: "model", text, name, is_only_a_name: !is_passive })
        });
        names.chain(given(card, &device.parameters))
    });
    given(None, &circuit.parameters).chain(devices)
}

#[cfg(test)]
mod tests;
