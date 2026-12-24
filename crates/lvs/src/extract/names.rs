//! Names for nets, and the ports.

use std::cmp::Ordering;
use std::collections::{BTreeMap, HashSet};

use siliconcraft_connectivity::{Connectivity, PlacedLabel, UnattachedReason};
use siliconcraft_database::CellView;
use siliconcraft_geometry::Rect;
use siliconcraft_netlist::{is_ground, is_name, net_key};
use siliconcraft_pdk::LayerId;

use super::{Finding, LinkedNames, Place, Problem};
use crate::circuit::folded;

/// Where the ports of an extracted circuit came from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PortSource {
    /// The layout view has ports, and exactly those were taken.
    ViewPorts,
    /// The view has none, so every net that a label of the view names is a port.
    Labels,
}

/// The names of all nets of a connectivity result.
pub(super) struct Names {
    /// By net.
    pub(super) nets: Vec<String>,
    pub(super) ports: Vec<String>,
    pub(super) source: PortSource,
    /// The names that no generated one may have, in lower case.
    taken: HashSet<String>,
}

/// The order of names without regard to ASCII case.
pub(super) fn compare_folded(a: &str, b: &str) -> Ordering {
    let lower = |byte: u8| byte.to_ascii_lowercase();
    a.bytes().map(lower).cmp(b.bytes().map(lower))
}

fn anchor(label: &PlacedLabel) -> Place {
    Place { layer: label.placed.layer, area: Rect { min: label.at, max: label.at } }
}

/// The names that the labels of the view give one net.
#[derive(Default)]
struct Given<'a> {
    /// In byte order, with the first label of each. Names that differ only in case are all here.
    usable: BTreeMap<&'a str, &'a PlacedLabel>,
    unusable: BTreeMap<&'a str, &'a PlacedLabel>,
}

impl<'a> Given<'a> {
    /// The first spelling of each name, in byte order. All names of the ground are one.
    fn different(&self) -> Vec<(&'a str, &'a PlacedLabel)> {
        let mut seen = HashSet::new();
        self.usable.iter().filter(|(name, _)| seen.insert(net_key(name))).map(|(&name, &label)| (name, label)).collect()
    }

    /// The name for the net: the first one, but `gnd` before `0`, which no port can have.
    fn name(&self) -> Option<&'a str> {
        let (&first, _) = self.usable.first_key_value()?;
        let other = self.usable.keys().find(|name| first == "0" && is_ground(name) && **name != first);
        Some(other.copied().unwrap_or(first))
    }
}

impl Names {
    /// Name every net, and report what the labels and ports leave open. Only labels of the view itself
    /// name nets. Nets are never joined by name.
    pub(super) fn new(connectivity: &Connectivity, view: &CellView, findings: &mut Vec<Finding>) -> Self {
        let mut given: BTreeMap<usize, Given<'_>> = BTreeMap::new();
        for (net, extracted) in connectivity.nets().iter().enumerate() {
            for label in extracted.naming_labels() {
                let given = given.entry(net).or_default();
                let names = if is_name(&label.text) { &mut given.usable } else { &mut given.unusable };
                names.entry(&label.text).or_insert(label);
            }
        }
        // For each name by its key: every net it is on, with its first spelling and label there.
        let mut on: BTreeMap<String, Vec<(usize, &str, &PlacedLabel)>> = BTreeMap::new();
        for (&net, given) in &given {
            let different = given.different();
            if different.len() > 1 {
                let names = different.iter().map(|(name, _)| (*name).to_owned()).collect();
                let places = different.iter().map(|(_, label)| anchor(label)).collect();
                findings.push(Finding { problem: Problem::Short { net, names }, places });
            }
            for (name, label) in different {
                on.entry(net_key(name)).or_default().push((net, name, label));
            }
        }
        for nets in on.values().filter(|nets| nets.len() > 1) {
            let places = nets.iter().map(|(.., label)| anchor(label)).collect();
            let mut names: Vec<&str> = nets.iter().map(|(_, name, _)| *name).collect();
            let nets = nets.iter().map(|(net, ..)| *net).collect();
            names.sort_unstable();
            names.dedup_by_key(|name| folded(name));
            // Only the ground has several names.
            let problem = match names[..] {
                [name] => Problem::NameOnSeveralNets { name: name.to_owned(), nets },
                _ => Problem::GroundOnSeveralNets { names: names.into_iter().map(str::to_owned).collect(), nets },
            };
            findings.push(Finding { problem, places });
        }
        for given in given.values() {
            for (&name, label) in &given.unusable {
                findings.push(Finding { problem: Problem::UnusableName { name: name.to_owned() }, places: vec![anchor(label)] });
            }
        }

        // A net has its first name if no lower net has that name as well.
        let mut nets = vec![String::new(); connectivity.nets().len()];
        let mut labelled = Vec::new();
        for (&net, given) in &given {
            if let Some(name) = given.name()
                && on.get(&net_key(name)).and_then(|nets| nets.first()).is_some_and(|(first, ..)| *first == net)
            {
                nets[net] = name.to_owned();
                labelled.push(name);
            }
        }
        let loose = connectivity.unattached_labels().iter().map(|label| &label.label).filter(|label| label.placed.path.is_empty());
        let mut taken: HashSet<String> = on.keys().cloned().chain(loose.map(|label| folded(&label.text))).collect();
        taken.extend(view.ports.values().map(|port| folded(&port.name)));

        let (ports, source) = if view.ports.is_empty() {
            labelled.sort_unstable();
            // The net 0 is ground in every circuit, and a port cannot have its name.
            (labelled.into_iter().filter(|name| *name != "0").map(str::to_owned).collect(), PortSource::Labels)
        } else {
            let mut seen = HashSet::new();
            let mut ports = Vec::new();
            for port in view.ports.values() {
                let name = net_key(&port.name);
                let report = |problem| Finding { problem, places: Vec::new() };
                if !is_name(&port.name) || port.name == "0" || !seen.insert(name.clone()) {
                    findings.push(report(Problem::UnusableName { name: port.name.clone() }));
                    continue;
                }
                let net = on.get(&name).and_then(|nets| nets.first()).map(|(net, ..)| *net);
                if net.is_none() {
                    findings.push(report(Problem::PortWithoutNet { name: port.name.clone() }));
                }
                // A net that is only labelled `0` gets the name of its port.
                if let Some(net) = net.filter(|&net| nets[net] == "0") {
                    nets[net].clone_from(&port.name);
                }
                // On a net with several names, another one may stand for it. Then this port has no net in the
                // netlist, and the short is reported.
                let spelled = net.map(|net| &nets[net]).filter(|spelled| net_key(spelled) == name);
                ports.push(spelled.unwrap_or(&port.name).clone());
            }
            (ports, PortSource::ViewPorts)
        };
        let mut names = Self { nets, ports, source, taken };
        for net in 0..names.nets.len() {
            if names.nets[net].is_empty() {
                names.nets[net] = names.free(format!("_net{net}"));
            }
        }
        names
    }

    /// A generated name that no label and no port has: with as many `_` added at the end as it takes.
    /// Generated names are in lower case and differ even without a `_` at the end, so they stay different.
    pub(super) fn free(&self, mut name: String) -> String {
        while self.taken.contains(&name) {
            name.push('_');
        }
        name
    }
}

/// Report the labels of the view that are on no net although their layer conducts or belongs to a conductor, and
/// count those on other layers.
pub(super) fn loose_labels(connectivity: &Connectivity, findings: &mut Vec<Finding>) -> usize {
    let mut not_read = 0;
    for label in connectivity.unattached_labels().iter().filter(|label| label.label.placed.path.is_empty()) {
        if label.reason == UnattachedReason::LayerNotConducting {
            not_read += 1;
        } else {
            let conductor = label.label.is_linked().then_some(label.label.target);
            let problem = Problem::LooseLabel { text: label.label.text.to_string(), conductor };
            findings.push(Finding { problem, places: vec![anchor(&label.label)] });
        }
    }
    not_read
}

/// The names that nets would lose without the labels on the pin and label layers of a conductor. As for the nets,
/// names that differ only in case are one, and the first spelling in byte order stands for it. A label `0` adds
/// nothing to a net that a label on the conductor's own layer calls `gnd`. But `gnd` adds a port to a net that is only
/// `0` there, because no port has the name `0`.
pub(super) fn linked_names(connectivity: &Connectivity) -> Vec<LinkedNames> {
    let mut layers: BTreeMap<LayerId, (LayerId, BTreeMap<String, &str>)> = BTreeMap::new();
    for net in connectivity.nets() {
        let (linked, own): (Vec<_>, Vec<_>) = net.naming_labels().filter(|label| is_name(&label.text)).partition(|label| label.is_linked());
        if linked.is_empty() {
            continue;
        }
        let own: HashSet<String> = own.into_iter().map(|label| folded(&label.text)).collect();
        let has_ground_port = own.iter().any(|name| is_ground(name) && name != "0");
        for label in linked {
            let name = folded(&label.text);
            if !own.contains(&name) && !(name == "0" && has_ground_port) {
                let (_, names) = layers.entry(label.placed.layer).or_insert_with(|| (label.target, BTreeMap::new()));
                let spelled = names.entry(name).or_insert(&label.text);
                *spelled = (*spelled).min(&label.text);
            }
        }
    }
    let listed = |names: BTreeMap<String, &str>| names.into_values().map(str::to_owned).collect();
    layers.into_iter().map(|(layer, (conductor, names))| LinkedNames { layer, conductor, names: listed(names) }).collect()
}
