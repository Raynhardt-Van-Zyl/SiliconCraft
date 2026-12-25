use siliconcraft_netlist::{DeviceInstance, Dialect, Netlist, flatten, parse};

use super::*;
use crate::{back_annotate, read_spef, write_spef};

/// Two stages in a row and a transistor of a model library, which stands as an `M` in the lowest cell.
const HIERARCHY: &str = "\
title
.subckt inv a y vdd vss
MN y a vss vss nch w=1u l=0.1u
Mlow y a vdd vdd pch w=2u l=0.1u
.ends
.subckt stage in out vdd vss
X1 in mid vdd vss inv
X2 mid out vdd vss inv
.ends
.subckt top A Y VDD VSS
Xs A Y VDD VSS stage
M1 Y n[1] net-3 VSS nch w=1u l=0.1u
M2 net-3 A VSS VSS nch w=1u l=0.1u
.ends
";

fn flat(text: &str, top: &str) -> Subcircuit {
    flatten(&parse(text, Dialect::Ngspice).unwrap(), top).unwrap()
}

fn values(values: &[(&str, &str)]) -> Vec<(String, String)> {
    values.iter().map(|&(net, value)| (net.to_owned(), value.to_owned())).collect()
}

fn refused(result: Result<Parasitics>, expected: &str) {
    assert!(matches!(&result, Err(Refusal::Invalid { what: WHAT, reason }) if reason.contains(expected)), "expected {expected:?}, got {result:?}");
}

/// The capacitors that back-annotation adds, with their nets. Everything else has to stay as it was.
fn capacitors(circuit: &Subcircuit, parasitics: &Parasitics, ground: &str) -> (Vec<[String; 4]>, Vec<String>) {
    let read = read_spef(&write_spef(parasitics).unwrap()).unwrap();
    assert_eq!(read, *parasitics);
    let netlist = Netlist { subcircuits: vec![circuit.clone()], ..Netlist::default() };
    let annotated = back_annotate(&netlist, &circuit.name, &read, ground).unwrap();
    assert_eq!(annotated.total_differences, []);
    let mut after = annotated.netlist.subcircuits[0].clone();
    let added = after.devices.split_off(circuit.devices.len());
    assert_eq!(after, *circuit);
    let line = |device: DeviceInstance| match (&device.terminals[..], device.value) {
        ([a, b], Some(value)) if device.element == 'C' => [device.name, a.clone(), b.clone(), value],
        other => panic!("not a capacitor: {other:?}"),
    };
    (added.into_iter().map(line).collect(), annotated.ideal_nets)
}

#[test]
fn each_net_gets_one_capacitor_to_the_substrate() -> Result<()> {
    let circuit = flat(HIERARCHY, "top");
    assert_eq!(circuit.devices.iter().map(|device| device.name.as_str()).collect::<Vec<_>>()[2..4], ["M.Xs.X1.MN", "M.Xs.X1.Mlow"]);
    // In any order and any case, and `n[1]` has none.
    let given = values(&[("VSS", "9"), ("xs.MID", "0.000001"), ("net-3", "2"), ("y", "0.1712"), ("a", "0.1048024"), ("vdd", "0")]);
    let parasitics = lumped(&circuit, Header::new("top"), Some("vss"), &given)?;
    let names: Vec<&str> = parasitics.nets.iter().map(|net| &*net.net).collect();
    // The devices of the top come before those of its instances.
    assert_eq!(names, ["A", "Y", "net\\-3", "Xs/mid"]);
    assert_eq!(parasitics.ground_nets.iter().map(|net| &**net).collect::<Vec<_>>(), ["vss"]);
    assert_eq!(parasitics.ports.iter().map(|port| &*port.name).collect::<Vec<_>>(), ["A", "Y", "VDD", "VSS"]);
    let pins: Vec<String> = parasitics.nets[3].connections.iter().map(|connection| connection.node.spelled(':')).collect();
    assert_eq!(pins, ["Xs/X1/MN:D", "Xs/X1/Mlow:D", "Xs/X2/MN:G", "Xs/X2/Mlow:G"]);
    assert_eq!(parasitics.nets[0].capacitors[0].node, Node::Port("A".into()));
    assert!(parasitics.nets.iter().all(|net| net.capacitors.len() == 1 && net.total_capacitance == net.capacitors[0].value));

    let (added, ideal) = capacitors(&circuit, &parasitics, "VSS");
    let line = |line: [&str; 4]| line.map(str::to_owned);
    let expected = [
        ["C.A.1", "A", "VSS", "0.1048024f"],
        ["C.Y.1", "Y", "VSS", "0.1712f"],
        ["C.net-3.1", "net-3", "VSS", "2f"],
        ["C.Xs.mid.1", "Xs.mid", "VSS", "0.000001f"],
    ];
    assert_eq!(added, expected.map(line));
    assert_eq!(ideal, ["VDD", "VSS", "n[1]"]);
    Ok(())
}

/// An `X` line of a model library that is one transistor stands as an `M` in the circuit and has the name of its line.
#[test]
fn a_transistor_of_a_model_library_has_no_letter_in_front_of_its_path() -> Result<()> {
    let mut circuit = flat(HIERARCHY, "top");
    for device in &mut circuit.devices {
        device.name =
            device.name.strip_prefix("M.").and_then(|path| path.strip_suffix("Mlow")).map_or(device.name.clone(), |cell| format!("X.{cell}Xlow"));
    }
    assert_eq!(circuit.devices.iter().filter(|device| device.name.ends_with(".Xlow")).count(), 2);
    let parasitics = lumped(&circuit, Header::new("top"), Some("vss"), &values(&[("xs.mid", "1")]))?;
    let pins: Vec<String> = parasitics.nets[0].connections.iter().map(|connection| connection.node.spelled(':')).collect();
    assert_eq!(pins, ["Xs/X1/MN:D", "Xs/X1/Xlow:D", "Xs/X2/MN:G", "Xs/X2/Xlow:G"]);
    let (added, _) = capacitors(&circuit, &parasitics, "VSS");
    assert_eq!(added, [["C.Xs.mid.1", "Xs.mid", "VSS", "1f"].map(str::to_owned)]);
    Ok(())
}

#[test]
fn without_a_substrate_the_other_end_is_the_ground() -> Result<()> {
    let circuit = flat("title\n.subckt top a b\nM1 a b 0 0 nch\n.ends\n", "top");
    let parasitics = lumped(&circuit, Header::new("top"), None, &values(&[("b", "1"), ("a", "2"), ("gnd", "3")]))?;
    assert_eq!((parasitics.nets.len(), parasitics.ground_nets.len()), (2, 0));
    let (added, ideal) = capacitors(&circuit, &parasitics, "0");
    assert_eq!(added.iter().map(|[_, a, b, value]| [&**a, b, value]).collect::<Vec<_>>(), [["a", "0", "2f"], ["b", "0", "1f"]]);
    assert_eq!(ideal, ["0"]);
    Ok(())
}

/// Every character that a netlist name can have and SPEF gives a meaning to.
#[test]
fn a_name_with_other_characters_is_found_again() -> Result<()> {
    let net = "a/b:c-d..e";
    let circuit =
        flat(&format!("title\n.subckt top {net} .x s\nM.x {net} .x s s nch\nM#1. {net} .x s s nch\nM1.a.b {net} .x s s nch\n.ends\n"), "top");
    let parasitics = lumped(&circuit, Header::new("top"), Some("s"), &values(&[(net, "1"), (".x", "2")]))?;
    assert_eq!(&*parasitics.nets[0].net, "a\\/b\\:c\\-d/\\.e");
    // No cell `M1` with a device `b` in it: a device has the letter of its element in front.
    assert_eq!(parasitics.nets[0].connections.last().map(|on| on.node.spelled(':')).as_deref(), Some("M1/a/b:D"));
    let (added, _) = capacitors(&circuit, &parasitics, "s");
    assert_eq!(added.iter().map(|[_, net, ..]| &**net).collect::<Vec<_>>(), [net, ".x"]);
    Ok(())
}

#[test]
fn what_does_not_fit_the_circuit_is_refused() {
    let circuit = flat(HIERARCHY, "top");
    let of = |circuit: &Subcircuit, substrate, given: &[(&str, &str)]| lumped(circuit, Header::new("top"), substrate, &values(given));
    refused(of(&circuit, None, &[("nowhere", "1")]), "\"nowhere\" is no net of the circuit \"top\"");
    refused(of(&circuit, Some("0"), &[("A", "1")]), "the substrate is on \"0\", which is no net");
    refused(of(&circuit, None, &[("A", "1"), ("a", "1")]), "the net \"a\" has two values");
    refused(of(&circuit, None, &[("A", "-1")]), "the net \"A\" has the negative capacitance -1");
    for value in ["", "1f", "1e3", "01"] {
        refused(of(&circuit, None, &[("A", value)]), "net \"A\"");
    }
    let mut drawn = parse(HIERARCHY, Dialect::Ngspice).unwrap();
    refused(of(&drawn.subcircuits.remove(2), None, &[]), "the circuit \"top\" is not flat: it has the instance \"Xs\"");
    let source = flat("title\n.subckt top a b\nV1 a b 1\n.ends\n", "top");
    refused(of(&source, None, &[]), "the device \"V1\" is no part of a layout");
}
