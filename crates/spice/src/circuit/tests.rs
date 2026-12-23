use siliconcraft_netlist::{Dialect, parse};

use super::*;
use crate::testing::{bench, dc, netlist, refused};
use crate::{AcStimulus, SourceValue};

fn accepted(text: &str, top: Option<&str>, sources: &[Source]) -> Mna {
    build_mna(&netlist(text), top, sources).expect("the circuit must be accepted")
}

fn build(text: &str, sources: &[Source]) -> Result<Mna> {
    build_mna(&netlist(text), None, sources)
}

#[test]
fn unknowns_are_nets_then_sources_then_inductors() {
    let circuit = bench("R1 a b 1\nL1 b 0 1", &[dc("V1", "a", "0", 1.0)]);
    assert_eq!(circuit.mna().unknowns(), ["v(a)", "v(b)", "i(v1)", "i(l1)"]);
    let sources = [dc("I1", "late", "0", 1.0), dc("V2", "Late", "OUT", 1.0), dc("V1", "in", "0", 1.0)];
    let circuit = bench("L2 In mid 1\nC1 mid Out 1\nR1 out 0 1\nL1 out 0 1", &sources);
    assert_eq!(circuit.mna().unknowns(), ["v(in)", "v(mid)", "v(out)", "v(late)", "i(v2)", "i(v1)", "i(l2)", "i(l1)"]);
}

const HIERARCHY: &str =
    ".subckt inner p q\nR1 p n 1\nL1 n q 1\n.ends\n.subckt outer in out unused\nX1 in out inner\nR1 out 0 1\n.ends\nRload x 0 1\nX9 x y z outer";

#[test]
fn hierarchy_is_flattened_with_its_names() {
    let sources = [dc("V1", "in", "x1.N", 1.0)];
    let mna = accepted(HIERARCHY, Some("OUTER"), &sources);
    // The port `unused` has no element and so no unknown.
    assert_eq!(mna.unknowns(), ["v(out)", "v(in)", "v(x1.n)", "i(v1)", "i(l.x1.l1)"]);
    let mna = accepted(HIERARCHY, None, &[dc("V1", "x", "0", 1.0)]);
    assert_eq!(mna.unknowns(), ["v(x)", "v(y)", "v(x9.x1.n)", "i(v1)", "i(l.x9.x1.l1)"]);
}

#[test]
fn a_port_and_a_net_between_two_sources_may_be_driven() {
    let text = ".subckt t p\nR1 a 0 1\n.ends";
    assert_eq!(accepted(text, Some("t"), &[dc("V1", "P", "a", 1.0)]).unknowns(), ["v(a)", "v(p)", "i(v1)"]);
    let sources = [dc("V1", "a", "m", 1.0), dc("V2", "M", "0", 1.0)];
    assert_eq!(accepted("R1 a 0 1", None, &sources).unknowns(), ["v(a)", "v(m)", "i(v1)", "i(v2)"]);
}

#[test]
fn sources_on_nets_that_nothing_uses_are_refused() {
    let vdd = [dc("V1", "vddd", "0", 1.8)];
    refused(build("R1 vdd 0 1", &vdd), "Invalid", &["\"V1\"", "\"vddd\""]);
    // Using a net twice does not make it known.
    refused(build("R1 vdd 0 1", &[dc("V1", "m", "m", 1.8)]), "Invalid", &["\"m\""]);
}

#[test]
fn source_names_are_checked() {
    let twice = [dc("V1", "a", "0", 1.0), dc("v1", "a", "0", 1.0)];
    refused(build("R1 a 0 1", &twice), "Invalid", &["\"v1\"", "two elements"]);
    let wrong = [Source { kind: SourceKind::Current, ..dc("V1", "a", "0", 1.0) }];
    refused(build("R1 a 0 1", &wrong), "Invalid", &["current source \"V1\"", "starts with I"]);
    let wrong = [Source { kind: SourceKind::Voltage, ..dc("I1", "a", "0", 1.0) }];
    refused(build("R1 a 0 1", &wrong), "Invalid", &["starts with V"]);
    for name in ["V 1", "V(1)", "V1\n", "V=2", "V\u{e9}"] {
        refused(build("R1 a 0 1", &[dc(name, "a", "0", 1.0)]), "Invalid", &["one word"]);
    }
    refused(build("R1 a 0 1", &[dc("", "a", "0", 1.0)]), "Invalid", &["must have a name"]);
    refused(build("R1 a 0 1", &[dc("I1", "a", "A", 1.0)]), "Invalid", &["\"I1\"", "both ends"]);
}

#[test]
fn ac_values_are_checked() {
    let with = |magnitude, phase_degrees| {
        let source = Source { ac: Some(AcStimulus { magnitude, phase_degrees }), ..dc("V1", "a", "0", 1.0) };
        build("R1 a 0 1", &[source])
    };
    assert!(with(0.0, 360.0).is_ok());
    refused(with(-1.0, 0.0), "Invalid", &["AC magnitude", "180"]);
    refused(with(1.0, 360.5), "Invalid", &["AC phase", "360"]);
    for bad in [1e-31, 1e31, f64::NAN, f64::INFINITY] {
        refused(with(bad, 0.0), "Invalid", &["AC magnitude"]);
        refused(with(1.0, bad), "Invalid", &["AC phase"]);
        refused(build("R1 a 0 1", &[dc("V1", "a", "0", bad)]), "Invalid", &["value", "\"V1\""]);
    }
    let bad = Source { value: SourceValue::PiecewiseLinear(vec![]), ..dc("V1", "a", "0", 1.0) };
    refused(build("R1 a 0 1", &[bad]), "Invalid", &["first point"]);
}

#[test]
fn semiconductors_are_refused_by_name_count_and_model() {
    let text = "R1 a 0 1\nM1 a b 0 0 nmos_lvt w=1u l=1u\nD1 a 0 diode\nQ1 a b 0 npn";
    refused(build(text, &[dc("V1", "a", "0", 1.0)]), "Unsupported", &["\"M1\"", "\"nmos_lvt\"", "first of 3", "§10.2"]);
    let text = ".subckt cell a\nD1 a 0 clamp\n.ends\nX1 a cell";
    refused(build(text, &[]), "Unsupported", &["\"D.X1.D1\"", "\"clamp\""]);
}

#[test]
fn values_that_something_could_change_are_refused() {
    let refuse = |text: &str, variant: &str, parts: &[&str]| refused(build(text, &[]), variant, parts);
    refuse("R1 a 0 1k rpoly", "Unsupported", &["\"R1\"", "\"rpoly\""]);
    refuse("R1 a 0 rpoly", "Unsupported", &["\"R1\"", "\"rpoly\""]);
    refuse("R1 a 0 1k tc1=0.1", "Unsupported", &["\"R1\"", "\"tc1\""]);
    refuse("C1 a 0 1p m=2", "Unsupported", &["\"C1\"", "\"m\""]);
    refuse("C1 a 0 1p IC=2", "Unsupported", &["\"C1\"", "TransientSetup::initial"]);
    refuse("R1 a 0 r=2", "Unsupported", &["\"R1\"", "\"r\""]);
    refuse("R1 a 0 {width*2}", "Invalid", &["\"R1\"", "{width*2}", "\"width\"", "not defined"]);
    refuse("R1 a 0 0", "Invalid", &["\"R1\"", "above 0", "0 V"]);
    refuse("R1 a 0 -5", "Invalid", &["\"R1\"", "above 0"]);
    refuse("L1 a 0 0", "Invalid", &["\"L1\"", "above 0"]);
    refuse("C1 a 0 -1p", "Invalid", &["\"C1\"", "above 0"]);
    refuse("C1 a 0 1e-31", "Invalid", &["\"C1\"", "1e-30"]);
    refuse("R1 a 0 1e31", "Invalid", &["\"R1\"", "1e30"]);
}

#[test]
fn values_reach_the_elements_as_spice_reads_them() {
    let mna = bench("R1 a 0 4.7k\nR2 a 0 1M\nC1 a 0 1.23456f\nL1 a 0 1e-19", &[]).mna();
    let kinds: Vec<_> = mna.elements.iter().map(|element| element.kind).collect();
    assert_eq!(kinds, [Kind::Resistor(4700.0), Kind::Resistor(0.001), Kind::Capacitor(1.23456e-15), Kind::Inductor(1e-19)]);
}

/// Parameters are worked out before the solver sees a value: those of the main circuit, defaults, and what an
/// instance sets.
#[test]
fn parameters_give_the_values_of_the_elements() {
    let text = ".param unit=1k half={unit/2}\n.subckt load a r=2k c=1p\n.param twice={2*r}\nR1 a 0 {twice}\nC1 a 0 {c}\n.ends\n\
                R0 in out {half}\nX1 out load\nX2 out load r={unit}";
    let values = |mna: Mna| -> Vec<_> { mna.elements.iter().map(|element| (element.name.clone(), element.kind)).collect() };
    let element = |name: &str, kind: Kind| (name.to_string(), kind);
    let expected = [
        element("R0", Kind::Resistor(500.0)),
        element("R.X1.R1", Kind::Resistor(4000.0)),
        element("C.X1.C1", Kind::Capacitor(1e-12)),
        element("R.X2.R1", Kind::Resistor(2000.0)),
        element("C.X2.C1", Kind::Capacitor(1e-12)),
    ];
    assert_eq!(values(accepted(text, None, &[])), expected);
    assert_eq!(values(accepted(text, Some("load"), &[])), [element("R1", Kind::Resistor(4000.0)), element("C1", Kind::Capacitor(1e-12))]);
    // Two in parallel are not silently one.
    refused(build(".subckt load a\nR1 a 0 1\n.ends\nX1 a load m=2", &[]), "Unsupported", &["\"R.X1.R1\"", "\"m\""]);
}

/// Values that ngspice 42 reads differently do not reach the solver. The refusals are those of `flatten`.
#[test]
fn a_value_with_two_readings_is_refused() {
    let refuse = |text: &str, parts: &[&str]| refused(build(text, &[]), "Unsupported", parts);
    let load = ".param r=1k\n.subckt load a r=2k s=1\nR1 a 0 {r}\nR2 a 0 {s}\n.ends\n";
    refuse(
        &format!("{load}X1 a load s={{2*r}}"),
        &["\"s\" of \"X1\"", "{2*r}", "subcircuit \"load\" has \"r\" too", "2000 or 4000", ".param r_outer={r}"],
    );
    refuse("R1 a 0 {5mil}", &["\"R1\"", "{5mil}", "MIL", "0.000127 or 0.005"]);
    refuse(".subckt load a\nR1 a 0 1 m=2\n.ends\nX1 a load m=3", &["\"X1\"", "\"R.X1.R1\"", "its m is 6 or 3"]);
    let accepted = accepted(&format!("{load}.param r_outer={{r}}\nX1 a load r={{r}} s={{2*r_outer}}\nR9 a 0 5mil"), None, &[]);
    let kinds: Vec<_> = accepted.elements.iter().map(|element| element.kind).collect();
    assert_eq!(kinds, [Kind::Resistor(0.000127), Kind::Resistor(1000.0), Kind::Resistor(2000.0)]);
}

/// SPICE3 has no `.global` and no `.temp`.
fn ngspice(text: &str) -> Netlist {
    parse(&format!("a test\n{text}\n"), Dialect::Ngspice).expect("the test netlist must parse")
}

/// What the solver does not read is refused, or belongs to a main circuit that is not simulated.
#[test]
fn sources_and_analyses_in_the_netlist_are_not_ignored() {
    for source in ["V1 a 0 1", "I1 a 0 1"] {
        refused(build(&format!("R1 a 0 1\n{source}"), &[]), "Unsupported", &[&format!("{:?}", &source[..2]), "is a source in the netlist"]);
    }
    let cell = ".subckt t a\nR1 a 0 1\n.ends\nX1 a t";
    for card in [".op", ".tran 1n 10n", ".save v(a)", ".ic v(a)=1", ".nodeset v(a)=1", ".temp 85", ".options reltol=1e-4"] {
        let netlist = ngspice(&format!("{cell}\n{card}"));
        refused(build_mna(&netlist, None, &[]), "Unsupported", &["are not read", "remove them"]);
        assert_eq!(build_mna(&netlist, Some("t"), &[]).map(|mna| mna.elements.len()), Ok(1), "{card}");
    }
    refused(build_mna(&netlist(&format!("{cell}\n.options scale=1u")), Some("t"), &[]), "Unsupported", &["scale"]);
    // A model that no device uses changes nothing.
    let text = "R1 a 0 1\n.model rpoly r rsh=5\n.subckt t a\n.model dio d\nR1 a 0 1\n.ends\nX1 a t";
    assert_eq!(accepted(text, None, &[]).elements.len(), 2);
}

/// A net that a `.global` card names is one net in every subcircuit, also below the main circuit.
#[test]
fn declared_global_nets_are_one_net() {
    let text = ".subckt t a\nR1 a vdd 1\n.ends\nX1 0 t\nX2 0 t";
    let nets = |text: &str| build_mna(&ngspice(text), None, &[]).map(|mna| mna.nets);
    assert_eq!(nets(text), Ok(vec!["X1.vdd".to_owned(), "X2.vdd".to_owned()]));
    assert_eq!(nets(&format!(".global vdd\n{text}")), Ok(vec!["vdd".to_owned()]));
}

/// A netlist built in code can hold what no text gives.
#[test]
fn netlists_built_by_hand_are_checked_too() {
    let base = netlist("R1 a 0 1");
    let with = |change: &dyn Fn(&mut DeviceInstance)| {
        let mut netlist = base.clone();
        change(&mut netlist.devices[0]);
        build_mna(&netlist, None, &[])
    };
    refused(with(&|device| device.value = None), "Invalid", &["\"R1\"", "no value"]);
    refused(with(&|device| device.terminals.push("b".into())), "Invalid", &["two terminals"]);
    refused(with(&|device| device.name = "V1".into()), "Invalid", &["element letter"]);
    refused(with(&|device| device.element = 'E'), "Unsupported", &["kind 'E'"]);
    let stimulus = netlist("V1 a 0 1").devices.remove(0).stimulus;
    refused(with(&|device| device.stimulus.clone_from(&stimulus)), "Invalid", &["\"R1\"", "a V or I has a stimulus"]);
    for (text, variant, part) in [("10A", "Unsupported", "ambiguous"), ("1e-12F", "Unsupported", "ambiguous"), ("nan", "Invalid", "not defined")] {
        refused(with(&|device| device.value = Some(text.into())), variant, &["\"R1\"", text, part]);
    }
}

#[test]
fn nets_that_some_simulators_ground_are_refused() {
    for net in ["gnd", "GND", "gnd!", "!gnd", "Ground", "00", "000", "x.gnd", "x.0"] {
        refused(build(&format!("R1 a {net} 1"), &[]), "Unsupported", &[&format!("{net:?}"), "ground"]);
    }
    // A source is refused for it too, on a port that no device uses.
    let text = ".subckt t gnd\nR1 a 0 1\n.ends";
    refused(build_mna(&netlist(text), Some("t"), &[dc("V1", "a", "gnd", 1.0)]), "Unsupported", &["\"gnd\""]);
    for net in ["agnd", "0a", "gnd1", "ground.x"] {
        assert!(build(&format!("R1 a {net} 1"), &[]).is_ok(), "{net}");
    }
}

#[test]
fn a_circuit_must_have_elements_and_a_top() {
    let text = ".subckt one a\nR1 a 0 1\n.ends\n.subckt two a\nR1 a 0 1\n.ends";
    refused(build(text, &[]), "Invalid", &["no devices", "\"one\", \"two\""]);
    refused(build("", &[]), "Invalid", &["no devices"]);
    refused(build_mna(&netlist(".subckt empty a\n.ends"), Some("empty"), &[]), "Invalid", &["no devices and no sources"]);
    refused(build_mna(&netlist(text), Some("three"), &[]), "Invalid", &["\"three\"", "not defined"]);
    refused(build(".include models.lib\nR1 a 0 1", &[]), "Unsupported", &["\"models.lib\"", "not read"]);
    let many: String = (0..12).map(|index| format!(".subckt s{index} a\nR1 a 0 1\n.ends\n")).collect();
    refused(build(&many, &[]), "Invalid", &["\"s7\" and 4 more"]);
}

#[test]
fn the_main_circuit_places_subcircuits_like_any_other() -> Result<()> {
    let text = "title\n.subckt half a b\nR1 a b 1k\n.ends\nX1 in out half\nX2 out 0 half\n";
    let netlist = parse(text, Dialect::Spice3)?;
    let mna = build_mna(&netlist, None, &[dc("V1", "in", "0", 1.0)])?;
    assert_eq!(mna.elements.iter().map(|element| element.name.as_str()).collect::<Vec<_>>(), ["R.X1.R1", "R.X2.R1", "V1"]);
    Ok(())
}

#[test]
fn the_number_of_elements_is_limited() {
    let limits = Limits { elements: 8, ..LIMITS };
    let resistors = |count: usize| netlist(&(0..count).map(|index| format!("R{index} a 0 1\n")).collect::<String>());
    let source = [dc("V1", "a", "0", 1.0)];
    assert!(build_within(&resistors(7), None, &source, &limits).is_ok());
    refused(build_within(&resistors(8), None, &source, &limits), "Unsupported", &["8 devices and 1 sources", "limit of 8"]);
}
