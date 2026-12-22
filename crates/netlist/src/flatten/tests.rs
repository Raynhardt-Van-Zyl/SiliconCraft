use std::collections::BTreeMap;

use proptest::prelude::*;

use super::*;
use crate::{Dialect, SubcircuitInstance, parse, write};

fn netlist(text: &str) -> Netlist {
    parse(&format!("title\n{text}"), Dialect::Ngspice).unwrap()
}

#[track_caller]
fn refused(text: &str, reason: &str) {
    let refusal = flatten(&netlist(text), "top").expect_err(text).to_string();
    assert!(refusal.starts_with("netlist::flatten ") && refusal.contains(reason), "{text:?} gave {refusal}");
}

/// The cards of a flattened circuit, as `write` gives them.
fn cards(circuit: Subcircuit) -> Vec<String> {
    let text = write(&Netlist { subcircuits: vec![circuit], ..Netlist::default() }, Dialect::Spice3).unwrap();
    text.lines().filter(|line| !line.is_empty() && !line.starts_with(".end")).map(str::to_owned).collect()
}

#[test]
fn names_are_hierarchical_and_ports_take_the_outer_net() -> Result<()> {
    let text = "\
.subckt inv a y vdd
MN y a 0 0 nch w=1u
MP y a vdd vdd pch
.ends
.subckt buf in out VDD
X1 in mid vdd inv
X2 mid out vdd INV
C1 mid 0 1f
.ends
.subckt top a z vdd l=1u
Xb a n vdd buf
R1 N z {l * 2}
Xc n z Vdd buf
.ends
R9 a b 1";
    let flat = flatten(&netlist(text), "TOP")?;
    assert_eq!(
        cards(flat),
        [
            ".subckt top a z vdd l=1u",
            "R1 N z {l * 2}",
            "C.Xb.C1 Xb.mid 0 1f",
            "M.Xb.X1.MN Xb.mid a 0 0 nch w=1u",
            "M.Xb.X1.MP Xb.mid a vdd vdd pch",
            "M.Xb.X2.MN N Xb.mid 0 0 nch w=1u",
            "M.Xb.X2.MP N Xb.mid vdd vdd pch",
            "C.Xc.C1 Xc.mid 0 1f",
            "M.Xc.X1.MN Xc.mid N 0 0 nch w=1u",
            "M.Xc.X1.MP Xc.mid N vdd vdd pch",
            "M.Xc.X2.MN z Xc.mid 0 0 nch w=1u",
            "M.Xc.X2.MP z Xc.mid vdd vdd pch",
        ]
    );
    Ok(())
}

/// The spelling is that of the port, or else of the first use, with devices before instances.
#[test]
fn a_net_has_one_spelling() -> Result<()> {
    let flat = flatten(&netlist(".subckt top A\nR1 a N 1\nR2 n A 1\nX1 n s\n.ends\n.subckt s p\nR1 P a 1\n.ends"), "top")?;
    assert_eq!(cards(flat), [".subckt top A", "R1 A N 1", "R2 N A 1", "R.X1.R1 N X1.a 1"]);
    Ok(())
}

/// Joining two ports outside joins them inside, and an unconnected name stays separate.
#[test]
fn one_net_on_two_ports_is_one_net() -> Result<()> {
    let flat = flatten(&netlist(".subckt s p q\nR1 p q 1\nR2 p r 1\n.ends\n.subckt top\nX1 n n s\nX2 0 r s\n.ends"), "top")?;
    assert_eq!(cards(flat), [".subckt top", "R.X1.R1 n n 1", "R.X1.R2 n X1.r 1", "R.X2.R1 0 r 1", "R.X2.R2 0 X2.r 1"]);
    Ok(())
}

#[test]
fn hierarchies_that_do_not_resolve_are_refused() {
    let leaf = ".subckt s p\nR1 p 0 1\n.ends\n";
    assert!(flatten(&Netlist::default(), "top").is_err_and(|refusal| refusal.to_string().contains("\"top\" is not defined")));
    refused(".subckt top\nX1 a b\n.ends", "\"b\" is not defined");
    refused(".include b.sp\n.subckt top\nX1 a b\n.ends", "the files the netlist includes are not read");
    refused(&format!("{leaf}.subckt top\nX1 a b s\n.ends"), "\"X1\" in \"top\" has 2 connections, but \"s\" has 1 ports");
    refused(&format!("{leaf}.subckt top\nX1 s\n.ends"), "has 0 connections");
    refused(".subckt top\nX1 TOP\n.ends", "\"top\" contains itself");
    refused(".subckt top\nX1 a\n.ends\n.subckt a\nX1 b\nX2 b\n.ends\n.subckt b\nX1 a\n.ends", "\"a\" contains itself");
}

/// Only what is under the top has to resolve, and using a subcircuit twice is not recursion.
#[test]
fn unused_definitions_do_not_matter() -> Result<()> {
    let text = ".subckt top\nX1 a\nX2 b\nX3 a\n.ends\n.subckt a\nX1 b\n.ends\n.subckt b\nR1 0 n 1\n.ends\n.subckt bad\nX1 bad\nX2 missing\n.ends";
    let names: Vec<_> = flatten(&netlist(text), "top")?.devices.into_iter().map(|device| device.name).collect();
    assert_eq!(names, ["R.X1.X1.R1", "R.X2.R1", "R.X3.X1.R1"]);
    Ok(())
}

#[test]
fn parameters_are_never_dropped() -> Result<()> {
    refused(".subckt s p\n.ends\n.subckt top\nX1 a s m=2\n.ends", "\"X1\" in \"top\" has parameters");
    refused(".subckt s p w=1\n.ends\n.subckt top\nX1 a s\n.ends", "\"s\" has parameters");
    // The top's `w` would capture a name that meant something else inside `s`.
    for card in ["R1 p 0 {w}", "R1 p 0 1 w=w", "R1 p 0 1 w='2*w'"] {
        let hierarchy = |parameters: &str| format!(".subckt s p\n{card}\n.ends\n.subckt top{parameters}\nX1 a s\n.ends");
        refused(&hierarchy(" w=1"), "resolve_parameters");
        assert_eq!(flatten(&netlist(&hierarchy("")), "top")?.devices.len(), 1);
    }
    Ok(())
}

#[test]
fn names_that_would_collide_are_refused() {
    let leaf = ".subckt s p\nR1 p n 1\n.ends\n";
    refused(&format!("{leaf}.subckt top\nX1 a s\nR2 x1.N b 1\n.ends"), "two different nets would both be named \"X1.n\"");
    refused(&format!("{leaf}.subckt top\nX1 a s\nR.x1.r1 a b 1\n.ends"), "two different devices would both be named \"R.X1.R1\"");
    refused(&format!("{leaf}.subckt mid\nX2 a s\n.ends\n.subckt top\nX1 mid\nX1.X2 b s\n.ends"), "would both be named \"X1.X2.n\"");
}

#[test]
fn nets_that_some_tools_make_global_are_refused_below_the_top() -> Result<()> {
    for net in ["gnd", "GND", "vdd!"] {
        refused(&format!(".subckt s p\nR1 p {net} 1\n.ends\n.subckt top\nX1 a s\n.ends"), "may be global or local");
        let text = format!(".subckt s {net}\nR1 {net} 0 1\n.ends\n.subckt top\nX1 {net} s\n.ends");
        assert_eq!(flatten(&netlist(&text), "top")?.devices[0].terminals, [net, "0"]);
    }
    Ok(())
}

/// A netlist built in code can break rules that `parse` checks.
#[test]
fn repeated_definitions_ports_and_devices_are_refused() {
    let base = netlist(".subckt top a b\nR1 a b 1\n.ends");
    for (change, reason) in [
        ((|n| n.subcircuits.push(n.subcircuits[0].clone())) as fn(&mut Netlist), "defined twice"),
        (|n| n.subcircuits[0].ports[1] = "A".into(), "port \"A\" twice"),
        (|n| n.subcircuits[0].ports[1] = "0".into(), "or it is ground"),
        (|n| n.subcircuits[0].devices = vec![n.subcircuits[0].devices[0].clone(); 2], "two different devices"),
    ] {
        let mut netlist = base.clone();
        change(&mut netlist);
        let refusal = flatten(&netlist, "top").expect_err(reason).to_string();
        assert!(refusal.contains(reason), "{reason:?} gave {refusal}");
    }
}

/// A chain of `depth` subcircuits, each with `fanout` instances of the next.
fn tower(depth: usize, fanout: usize) -> Netlist {
    let level = |index: usize| {
        let instances = if index + 1 == depth { 0 } else { fanout };
        let instance = |copy| SubcircuitInstance {
            name: format!("X{copy}"),
            subcircuit: format!("s{}", index + 1),
            connections: vec!["p".into()],
            parameters: Vec::new(),
        };
        let devices = if instances == 0 { netlist("R1 p 0 1").devices } else { Vec::new() };
        Subcircuit {
            name: format!("s{index}"),
            ports: vec!["p".into()],
            devices,
            instances: (0..instances).map(instance).collect(),
            ..Subcircuit::default()
        }
    };
    Netlist { subcircuits: (0..depth).map(level).collect(), ..Netlist::default() }
}

#[test]
fn deep_hierarchies_do_not_recurse_and_wide_ones_stop_at_the_limit() -> Result<()> {
    let flat = flatten(&tower(10_000, 1), "s0")?;
    assert_eq!(flat.devices.len(), 1);
    assert_eq!(flat.devices[0].name.len(), "R.".len() + "X0.".len() * 9_999 + "R1".len());
    assert_eq!(flat.devices[0].terminals, ["p", "0"]);

    let mut looped = tower(10_000, 1);
    looped.subcircuits[9_999].instances = looped.subcircuits[0].instances.clone();
    assert!(flatten(&looped, "s0").is_err_and(|refusal| refusal.to_string().contains("contains itself")));

    // 2^60 devices.
    let limited = flatten_within(&tower(61, 2), "s0", 100_000);
    assert!(matches!(&limited, Err(Refusal::Unsupported { reason, .. }) if reason.contains("1 GiB")), "{limited:?}");
    assert_eq!(flatten(&tower(11, 2), "s0")?.devices.len(), 1024);
    Ok(())
}

/// The limit is on memory, so it has to count what short words cost: a vector entry each.
#[test]
fn the_limit_holds_for_devices_with_many_short_words() -> Result<()> {
    let mut source = tower(11, 2);
    source.subcircuits[10].devices[0].parameters = (0..1000).map(|index| (format!("a{index}"), "1".into())).collect();
    let entries = 1024 * 2 * 1000 * size_of::<String>();
    let limited = flatten_within(&source, "s0", entries);
    assert!(limited.is_err(), "{entries} bytes of parameters fitted in a limit of {entries} bytes");
    assert_eq!(flatten_within(&source, "s0", 4 * entries)?.devices.len(), 1024);
    Ok(())
}

/// Instances count even when there is nothing in them.
#[test]
fn an_empty_hierarchy_stops_at_the_limit() {
    let mut source = tower(61, 2);
    for circuit in &mut source.subcircuits {
        circuit.ports.clear();
        circuit.devices.clear();
        circuit.instances.iter_mut().for_each(|instance| instance.connections.clear());
    }
    assert!(flatten_within(&source, "s0", 100_000).is_err_and(|refusal| refusal.to_string().contains("1 GiB")));
}

/// Subcircuits `s0` to `s3`, each with two ports, whose instances only use later ones.
fn hierarchies() -> impl Strategy<Value = Netlist> {
    let net = prop::sample::select(vec!["p", "P", "q", "a", "A", "b", "0"]);
    let pair = (net.clone(), net);
    let level = (prop::collection::vec(pair.clone(), 0..3), prop::collection::vec((1_usize..4, pair), 0..3));
    prop::collection::vec(level, 4).prop_map(|levels| {
        let mut text = String::new();
        for (index, (devices, instances)) in levels.iter().enumerate() {
            text += &format!(".subckt s{index} p q\n");
            for (number, (a, b)) in devices.iter().enumerate() {
                text += &format!("R{number} {a} {b} 1\n");
            }
            for (number, (step, (a, b))) in instances.iter().enumerate().filter(|(_, (step, _))| index + step < 4) {
                text += &format!("X{number} {a} {b} S{}\n", index + step);
            }
            text += ".ends\n";
        }
        netlist(&text)
    })
}

/// The oracle: every net of every placement is a node, and each port connection joins two nodes.
#[derive(Default)]
struct Nodes {
    joined: BTreeMap<String, String>,
    devices: BTreeMap<String, Vec<String>>,
}

impl Nodes {
    fn root(&self, node: &str) -> String {
        self.joined.get(node).map_or_else(|| node.to_owned(), |next| self.root(next))
    }

    fn walk(&mut self, netlist: &Netlist, name: &str, path: &str) {
        let node = |path: &str, net: &str| if net == "0" { "0".to_owned() } else { format!("{path}/{}", net.to_lowercase()) };
        let circuit = netlist.subcircuits.iter().find(|circuit| circuit.name.eq_ignore_ascii_case(name)).unwrap();
        for device in &circuit.devices {
            self.devices.insert(format!("{path}/{}", device.name), device.terminals.iter().map(|net| node(path, net)).collect());
        }
        for instance in &circuit.instances {
            let inner = format!("{path}/{}", instance.name);
            for (port, net) in ["p", "q"].iter().zip(&instance.connections) {
                self.joined.insert(node(&inner, port), node(path, net));
            }
            self.walk(netlist, &instance.subcircuit, &inner);
        }
    }
}

proptest! {
    /// Two terminals share a net after flattening exactly when port connections join them before.
    #[test]
    fn flattening_keeps_every_device_and_connection(netlist in hierarchies()) {
        let flat = flatten(&netlist, "s0")?;
        let mut nodes = Nodes::default();
        nodes.walk(&netlist, "s0", "");

        let mut net_of_node = BTreeMap::new();
        let mut node_of_net = BTreeMap::new();
        prop_assert_eq!(flat.devices.len(), nodes.devices.len());
        for device in &flat.devices {
            let path = device.name.strip_prefix("R.").unwrap_or(&device.name);
            let terminals = nodes.devices.get(&format!("/{}", path.replace('.', "/"))).unwrap();
            for (net, node) in device.terminals.iter().zip(terminals) {
                let root = nodes.root(node);
                prop_assert_eq!(net_of_node.entry(root.clone()).or_insert_with(|| net.clone()), net);
                prop_assert_eq!(node_of_net.entry(net.clone()).or_insert_with(|| root.clone()), &root);
            }
        }

        // The result can be written, and flattening it again changes nothing.
        let once = Netlist { subcircuits: vec![flat.clone()], ..Netlist::default() };
        prop_assert_eq!(parse(&write(&once, Dialect::Cdl)?, Dialect::Cdl)?, once.clone());
        prop_assert_eq!(flatten(&once, "s0")?, flat);
    }
}
