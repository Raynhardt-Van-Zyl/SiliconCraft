//! What a circuit takes once its subcircuits are written out, counted before that is done.
//!
//! A short text can stand for billions of devices. It can also repeat one long name on each of thousands, and a
//! server that runs out of memory loses every edit that is not saved.

use std::collections::{BTreeMap, BTreeSet};

use siliconcraft_engine::{Refusal, Result};
use siliconcraft_netlist::{DeviceInstance, Model, Netlist, Subcircuit};

use super::WHAT;

/// The most that the circuit to compare with may stand for.
#[derive(Clone, Copy)]
pub(super) struct Limits {
    /// No layout has more transistors than that.
    pub devices: usize,
    /// The characters of all names and values, with [`WORD`] more for each. The comparisons that were measured took
    /// at most three times as many bytes, for the names of devices.
    pub text: usize,
}

pub(super) const LIMITS: Limits = Limits { devices: 1 << 18, text: 1 << 28 };
/// What a name or a value counts besides its characters.
const WORD: usize = 32;

/// What one circuit stands for.
#[derive(Default)]
struct Size {
    /// Its devices, and one for each part that has none.
    devices: usize,
    /// The names that get the name of the instance in front wherever the circuit is placed.
    local: usize,
    /// The characters of the names and values, without the nets of the ports, which are named outside.
    text: usize,
    /// How often the net of each port is named.
    ports: Vec<usize>,
}

impl Size {
    fn add_words(&mut self, times: usize, length: usize) {
        self.text = self.text.saturating_add(times.saturating_mul(length.saturating_add(WORD)));
    }

    fn add_local(&mut self, times: usize, length: usize) {
        self.local = self.local.saturating_add(times);
        self.add_words(times, length);
    }
}

/// What the whole netlist says about the names in each circuit.
struct Names {
    globals: BTreeSet<String>,
    /// The length of the longest value that a parameter has. A name in place of a value can stand for it.
    longest: usize,
}

impl Names {
    fn new(netlist: &Netlist) -> Self {
        let inside = netlist.subcircuits.iter().flat_map(|circuit| {
            let given = circuit.instances.iter().flat_map(|instance| &instance.parameters);
            circuit.parameters.iter().chain(&circuit.local_parameters).chain(given)
        });
        let longest = netlist.parameters.iter().chain(inside).map(|(_, value)| value.len()).max().unwrap_or_default();
        Self { globals: netlist.globals.iter().map(|net| folded(net)).chain(["0".to_owned()]).collect(), longest }
    }

    fn value(&self, text: &str) -> usize {
        let is_number = text.starts_with(|c: char| c.is_ascii_digit() || "+-.".contains(c));
        if is_number { text.len() } else { text.len().max(self.longest) }
    }

    fn add_parameters(&self, size: &mut Size, parameters: &[(String, String)]) {
        for (name, value) in parameters {
            size.add_words(1, name.len());
            size.add_words(1, self.value(value));
        }
    }

    /// Count a circuit whose parts are counted. A part that the netlist does not define, or that contains the
    /// circuit, counts as one device: it is of a model library, or refused later.
    fn size(&self, circuit: &Subcircuit, sizes: &BTreeMap<String, Option<Size>>) -> Size {
        let ports: BTreeMap<String, usize> = circuit.ports.iter().zip(0..).map(|(port, at)| (folded(port), at)).collect();
        let mut size = Size { ports: vec![0; circuit.ports.len()], ..Size::default() };
        let mut nets = BTreeSet::new();
        let mut add_net = |size: &mut Size, net: &str, times: usize| {
            let net = folded(net);
            if let Some(&port) = ports.get(&net) {
                size.ports[port] = size.ports[port].saturating_add(times);
            } else if self.globals.contains(&net) {
                size.add_words(times, net.len());
            } else {
                // The net itself has its name too.
                let length = net.len();
                size.add_local(times.saturating_add(usize::from(nets.insert(net))), length);
            }
        };
        for DeviceInstance { name, element: _, terminals, value, model, parameters, stimulus } in &circuit.devices {
            size.devices = size.devices.saturating_add(1);
            // The element letter and a point come before the names of the instances.
            size.add_local(1, name.len() + 2);
            terminals.iter().for_each(|net| add_net(&mut size, net, 1));
            value.iter().for_each(|value| size.add_words(1, self.value(value)));
            if let Some(model) = model {
                // It can be a model of this circuit, and each copy of the circuit has its own.
                if circuit.models.is_empty() { size.add_words(1, model.len()) } else { size.add_local(1, model.len()) }
            }
            self.add_parameters(&mut size, parameters);
            if let Some(stimulus) = stimulus {
                // The comparison refuses a source, but writes it out first. Every value in it is quoted here.
                let shown = format!("{stimulus:?}");
                size.add_words(shown.matches('"').count() / 2, self.longest);
                size.add_words(1, shown.len());
            }
        }
        for Model { name, kind, parameters } in &circuit.models {
            size.add_local(1, name.len());
            size.add_words(1, kind.len());
            self.add_parameters(&mut size, parameters);
        }
        for instance in &circuit.instances {
            let prefix = instance.name.len() + 1;
            size.add_local(1, prefix);
            self.add_parameters(&mut size, &instance.parameters);
            let part = sizes.get(&folded(&instance.subcircuit)).and_then(Option::as_ref);
            if let Some(part) = part {
                size.local = size.local.saturating_add(part.local);
                size.text = size.text.saturating_add(part.text).saturating_add(part.local.saturating_mul(prefix));
            } else {
                size.add_words(1, instance.subcircuit.len());
            }
            size.devices = size.devices.saturating_add(part.map_or(1, |part| part.devices.max(1)));
            for (at, net) in instance.connections.iter().enumerate() {
                add_net(&mut size, net, part.map_or(1, |part| part.ports.get(at).copied().unwrap_or_default()));
            }
        }
        size
    }
}

/// Names are the same in any case.
fn folded(name: &str) -> String {
    name.to_ascii_lowercase()
}

/// What `top` stands for. Every circuit is counted once, however often it is used.
fn written_out(netlist: &Netlist, top: &str) -> Size {
    let circuits: BTreeMap<String, &Subcircuit> = netlist.subcircuits.iter().map(|circuit| (folded(&circuit.name), circuit)).collect();
    let names = Names::new(netlist);
    // A circuit whose parts are being counted has no size yet, so the count ends for one that contains itself too, and
    // the comparison refuses it.
    let mut sizes: BTreeMap<String, Option<Size>> = BTreeMap::new();
    let mut open = vec![folded(top)];
    while let Some(name) = open.last() {
        let Some(circuit) = circuits.get(name) else {
            open.pop();
            continue;
        };
        match sizes.get(name) {
            // It waits once for each of its instances, and is counted for the first.
            Some(Some(_)) => drop(open.pop()),
            Some(None) => {
                let size = names.size(circuit, &sizes);
                sizes.insert(open.pop().unwrap_or_default(), Some(size));
            }
            None => {
                sizes.insert(name.clone(), None);
                let parts = circuit.instances.iter().map(|part| folded(&part.subcircuit));
                let parts: Vec<String> = parts.filter(|part| !sizes.contains_key(part)).collect();
                open.extend(parts);
            }
        }
    }
    let Some((circuit, Some(mut size))) = circuits.get(&folded(top)).zip(sizes.remove(&folded(top))) else {
        return Size::default();
    };
    for (port, times) in circuit.ports.iter().zip(std::mem::take(&mut size.ports)) {
        size.add_words(times.saturating_add(1), port.len());
    }
    names.globals.iter().for_each(|net| size.add_words(1, net.len()));
    size
}

/// Refuse a circuit that stands for more than `limits` allow, before it is written out.
pub(super) fn check_size(netlist: &Netlist, top: &str, limits: Limits) -> Result<()> {
    let Size { devices, text, .. } = written_out(netlist, top);
    if devices > limits.devices {
        let reason = format!("{top:?} stands for more than {} devices, which is more than a layout can have", limits.devices);
        return Err(Refusal::unsupported(WHAT, reason));
    }
    if text > limits.text {
        let reason = format!(
            "the names and values in {top:?} have more than {} characters once its subcircuits are written out, with {WORD} more for each; use \
             shorter names",
            limits.text
        );
        return Err(Refusal::unsupported(WHAT, reason));
    }
    Ok(())
}
