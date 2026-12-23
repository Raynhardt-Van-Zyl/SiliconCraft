//! The differences that a pairing of two circuits leaves.

use std::collections::HashMap;
use std::hash::Hash;

use crate::align::Pairing;
use crate::circuit::{ends, folded, parameter_differences, terminal_names};
use crate::problem::Problem;
use crate::{Mismatch, NetRef, Pair, Side, Terminal};

/// Items collected under a key, in the order in which the keys came up.
struct Groups<K, V> {
    index: HashMap<K, usize>,
    list: Vec<(K, Vec<V>)>,
}

impl<K: Clone + Eq + Hash, V> Groups<K, V> {
    fn new() -> Self {
        Self { index: HashMap::new(), list: Vec::new() }
    }

    fn add(&mut self, key: K, value: V) {
        let index = *self.index.entry(key.clone()).or_insert_with(|| {
            self.list.push((key, Vec::new()));
            self.list.len() - 1
        });
        self.list[index].1.push(value);
    }
}

/// Every difference between the circuits under this pairing: ports, devices without a partner,
/// connections, models and parameters, each in layout order. Differences between the same two nets, models
/// or values are one entry, because they usually have one cause.
pub(crate) fn differences(problem: &Problem<'_>, pairing: &Pairing) -> Vec<Mismatch> {
    let circuits = &problem.circuits;
    let net = |side: usize, net: u32| {
        let counterpart = pairing.nets[side][net as usize].map(|other| circuits[1 - side].net_name(other).to_owned());
        NetRef { net: circuits[side].net_name(net).to_owned(), counterpart }
    };
    let mut mismatches = Vec::new();

    let [layout, schematic] = [0, 1].map(|side| {
        let lacking = circuits[side].named.iter().filter(|(name, own)| {
            let other = circuits[1 - side].named.get(*name);
            other.is_none_or(|other| own.port && !other.port)
        });
        let mut nets: Vec<u32> = lacking.map(|(_, named)| named.net).collect();
        nets.sort_unstable();
        nets.into_iter().map(|number| net(side, number)).collect::<Vec<_>>()
    });
    if !layout.is_empty() || !schematic.is_empty() {
        mismatches.push(Mismatch::Ports { layout, schematic });
    }
    let mut misplaced: Vec<u32> = Vec::new();
    misplaced.extend(problem.common.iter().filter(|(a, b)| pairing.nets[0][*a as usize] != Some(*b)).map(|(a, _)| a));
    misplaced.sort_unstable();
    if !misplaced.is_empty() {
        mismatches.push(Mismatch::MisplacedPorts { ports: misplaced.into_iter().map(|number| net(0, number)).collect() });
    }

    for (index, side) in [Side::Layout, Side::Schematic].into_iter().enumerate() {
        let mut alone = Groups::new();
        for (_, device) in pairing.devices[index].iter().zip(0..).filter(|(partner, _)| partner.is_none()) {
            let kind = problem.kind(index, device);
            alone.add((kind.element, kind.model.as_deref().map(folded)), device);
        }
        mismatches.extend(alone.list.into_iter().map(|((element, _), devices)| Mismatch::Devices {
            side,
            element,
            model: problem.kind(index, devices[0]).model.clone(),
            names: devices.into_iter().map(|device| circuits[index].device_name(device).to_owned()).collect(),
        }));
    }

    let (mut connections, mut models, mut parameters) = (Groups::new(), Groups::new(), Groups::new());
    for (partner, device) in pairing.devices[0].iter().zip(0..) {
        let Some(partner) = *partner else { continue };
        let (kind, other) = (problem.kind(0, device), problem.kind(1, partner));
        let (nets, other_nets) = (problem.nets(0, device), problem.nets(1, partner));
        let position = |terminal: usize, turned: bool| match ends(kind.element) {
            Some([a, b]) if turned && terminal == a => b,
            Some([a, b]) if turned && terminal == b => a,
            _ => terminal,
        };
        let moved = |turned: bool| {
            let agree = |terminal: &usize| pairing.nets[0][nets[*terminal] as usize] == Some(other_nets[position(*terminal, turned)]);
            (0..nets.len()).filter(|terminal| !agree(terminal)).collect::<Vec<_>>()
        };
        let cost = |turned: bool| (moved(turned).len(), parameter_differences(kind, other, turned, &problem.rules).len());
        let turned = kind.turnable && other.turnable && cost(true) < cost(false);

        for terminal in moved(turned) {
            let to = position(terminal, turned);
            let end = |side: usize, device: u32, terminal: usize| Terminal {
                device: circuits[side].device_name(device).to_owned(),
                terminal: terminal_names(kind.element)[terminal],
            };
            connections.add((nets[terminal], other_nets[to]), (end(0, device, terminal), end(1, partner, to)));
        }
        let names = || Pair { layout: circuits[0].device_name(device).to_owned(), schematic: circuits[1].device_name(partner).to_owned() };
        if !kind.same_model(other) {
            models.add((kind.model.clone(), other.model.clone()), names());
        }
        for difference in parameter_differences(kind, other, turned, &problem.rules) {
            let text = |parameter: Option<&crate::circuit::Parameter>| parameter.map(|parameter| parameter.text.clone());
            let is_text = |parameter: Option<&crate::circuit::Parameter>| {
                parameter.is_some_and(|parameter| matches!(parameter.value, crate::circuit::Value::Text(_)))
            };
            let as_text = is_text(difference.layout) || is_text(difference.schematic);
            parameters.add((kind.element, difference.name, text(difference.layout), text(difference.schematic), as_text), names());
        }
    }
    mismatches.extend(connections.list.into_iter().map(|((a, b), terminals)| Mismatch::Connection {
        layout: net(0, a),
        schematic: net(1, b),
        terminals,
    }));
    mismatches.extend(models.list.into_iter().map(|((layout, schematic), devices)| Mismatch::Model { layout, schematic, devices }));
    mismatches.extend(parameters.list.into_iter().map(|((element, parameter, layout, schematic, as_text), devices)| Mismatch::Parameter {
        element,
        parameter,
        layout,
        schematic,
        as_text,
        devices,
    }));
    mismatches
}

/// How much a mismatch says is different, to choose the shorter of two descriptions.
pub(crate) fn size(mismatch: &Mismatch) -> usize {
    match mismatch {
        Mismatch::Ports { layout, schematic } => layout.len() + schematic.len(),
        Mismatch::MisplacedPorts { ports } => ports.len(),
        Mismatch::Devices { names, .. } => names.len(),
        Mismatch::Connection { terminals, .. } => terminals.len(),
        Mismatch::Model { devices, .. } | Mismatch::Parameter { devices, .. } => devices.len(),
    }
}
