//! The wires of drawn layouts as capacitors in their schematics, on projects that start empty.

use std::collections::BTreeSet;

use siliconcraft_lvs::{self as lvs, Check, ParallelTransistors, ParameterRule, Reduction};
use siliconcraft_netlist::{DeviceInstance, Dialect, Netlist, write};
use siliconcraft_pdk::{DeviceKind, LayerDef};
use siliconcraft_pex::{Node, Parasitics, back_annotate, read_spef, write_spef};

use super::kit::*;
use super::*;
use crate::{Annotation, Blocker, LayoutWires, NOT_IN_WIRE_CAPACITANCE, PreparedSimulation, SimulatedWires, SimulationJob, WIRE_CAPACITANCE};

const N: Fet = Fet { in_well: false, w: 240, l: 100 };
const WIDE: Fet = Fet { w: 480, ..N };
const P: Fet = Fet { in_well: true, w: 300, l: 150 };
const N_SIZE: &str = "w=240n l=100n";
const P_SIZE: &str = "w=300n l=150n";

fn wires(chip: &Chip, layout: ViewId, schematic: ViewId) -> Result<LayoutWires> {
    chip.session.extract_wires(layout, Some(schematic), &CompareOptions::default())
}

/// The nets of the schematic with their values, in byte order.
fn values(wires: &LayoutWires) -> Vec<(&str, &str)> {
    let mut values: Vec<_> = wires.names.iter().map(|(&net, name)| (&**name, wires.wires.nets[net].femtofarads.as_deref().unwrap())).collect();
    values.sort_unstable();
    values
}

/// The nets with a capacitor in the file, with their values, in the order of the file.
fn sections(wires: &LayoutWires) -> Vec<(&str, &str)> {
    let nets = &wires.annotation.as_ref().unwrap().parasitics.nets;
    nets.iter().map(|net| (&*net.net, &*net.total_capacitance)).collect()
}

fn spef(wires: &LayoutWires) -> String {
    write_spef(&wires.annotation.as_ref().unwrap().parasitics).unwrap()
}

/// The circuit with the capacitors of these parasitics.
fn with_wires(Annotation { circuit, .. }: &Annotation, parasitics: &Parasitics, substrate: Option<&str>) -> Netlist {
    back_annotate(circuit, &circuit.subcircuits[0].name, parasitics, substrate.unwrap_or("0")).unwrap().netlist
}

/// The schematic with its capacitors has to be the circuit of the layout with the same capacitors, which are put there without
/// a look at the schematic. If the schematic gets none, the circuit of the layout must not have one either.
pub(super) fn check_the_layout_circuit(chip: &Chip, layout: ViewId, schematic: ViewId, options: &CompareOptions) -> LayoutWires {
    let wires = chip.session.extract_wires(layout, Some(schematic), options).unwrap();
    let mut extracted = wires.extraction.netlist().unwrap().clone();
    let substrate = &wires.layout_substrate;
    let circuit = &mut extracted.subcircuits[0];
    let used: BTreeSet<String> = circuit.devices.iter().flat_map(|device| &device.terminals).cloned().collect();
    let used = &used | &circuit.instances.iter().flat_map(|instance| &instance.connections).chain(&circuit.ports).cloned().collect();
    let before = circuit.devices.len();
    for (number, net) in wires.wires.nets.iter().enumerate() {
        let name = wires.extraction.net_name(number).unwrap();
        let value = net.femtofarads.as_deref().unwrap();
        // A net without a transistor is no part of the circuit. The capacitor of the substrate does nothing.
        if used.contains(name) && name != substrate && value != "0" {
            circuit.devices.push(DeviceInstance {
                name: format!("Cw{number}"),
                element: 'C',
                terminals: vec![name.to_owned(), if wires.substrate.is_some() { substrate.clone() } else { "0".into() }],
                value: Some(format!("{value}f")),
                model: None,
                parameters: Vec::new(),
                stimulus: None,
            });
        }
    }
    if circuit.devices.len() == before {
        assert_eq!(wires.annotation, Err(Blocker::NoWire));
        return wires;
    }
    let annotation = wires.annotation.as_ref().unwrap();
    let drawn = with_wires(annotation, &annotation.parasitics, wires.substrate.as_deref());
    let options = CompareOptions { device_subcircuits: vec!["pmos_low_vt".into()], ..options.clone() };
    let [drawn_top, layout_top] = [&drawn, &extracted].map(|netlist| netlist.subcircuits[0].name.clone());
    let sides = [LvsSource { netlist: &extracted, top: &layout_top }, LvsSource { netlist: &drawn, top: &drawn_top }];
    let report = lvs::compare(sides[0], sides[1], &options).unwrap();
    assert!(report.matched(), "{:?}", report.verdict);
    wires
}

/// Check a testbench around a cell, with the wires of its layout if there are options for the comparison.
fn prepare(chip: &Chip, view: ViewId, testbench: &str, options: Option<&CompareOptions>) -> Result<PreparedSimulation> {
    let path = chip.session.dir.join("tb.cir");
    fs::write(&path, testbench).unwrap();
    chip.session.prepare_simulation(&SimulationJob { view, testbench: &path, corner: Some("typical"), parasitics: options })
}

const TESTBENCH: &str = "\
Step of an inverter
VDD vdd 0 1.8
VIN in 0 PULSE(0 1.8 1n 1p 1p 5n 10n)
X1 out in 0 vdd INV
.tran 1p 10n
";

/// Each value by hand, with area in nm2 and outline in nm. The gate has 100 and 50 aF for um2 and um, metal1 has 40 and 40.
///
/// - `IN` is what is left of the gate beside active: 100 × 20 under the NMOS with an edge of 100 + 2 × 20, the part between the
///   transistors with 100 × 360 + 50 × 20 and 360 + 340 + 50 + 20, and 150 × 20 on top with 150 + 2 × 20. Together 42,000 and
///   1,100: 4.2 aF + 55 aF.
/// - `OUT` is 60 × 900: 54,000 and 1,920, which is 2.16 aF + 76.8 aF.
/// - `VDD` is 900 × 60 with legs of 60 × 140 and 40 × 300: 74,400 and 2,800, which is 2.976 aF + 112 aF.
/// - `VSS` is 900 × 100 with legs of 60 × 160 and 40 × 200: 107,600 and 2,720, which is 4.304 aF + 108.8 aF.
#[test]
fn the_wires_of_an_inverter_are_capacitors_of_its_schematic() -> TestResult {
    let mut chip = Chip::new()?;
    let schematic = draw_inverter(&mut chip, "INV")?;
    let layout = chip.layout("INV", inverter(), &[])?;
    let before = chip.session.database()?.clone();
    let found = check_the_layout_circuit(&chip, layout, schematic, &CompareOptions::default());
    assert_eq!(values(&found), [("IN", "0.0592"), ("OUT", "0.07896"), ("VDD", "0.114976"), ("VSS", "0.113104")]);
    assert_eq!((found.substrate.as_deref(), found.without_junctions, found.alike.len()), (Some("VSS"), (2, 2), 0));
    assert!(found.comparison.as_ref().is_some_and(LvsReport::matched));
    assert_eq!(sections(&found), [("OUT", "0.07896"), ("IN", "0.0592"), ("VDD", "0.114976")]);
    assert_eq!(chip.session.database()?, &before);

    let revision = chip.base().0;
    let lock = chip.session.technology()?.lock.clone();
    let annotation = found.annotation.as_ref().unwrap();
    let notes = &annotation.parasitics.header.design_flow;
    let expected = [
        "PIN_CAP NONE".to_owned(),
        format!("REVISION {revision}"),
        format!("PDK {} {} (SHA-256 {})", lock.name, lock.version, lock.sha256),
        format!("TOOL SiliconCraft wire capacitance {}", env!("CARGO_PKG_VERSION")),
        "VALUES Made-up round values for a made-up process".to_owned(),
        WIRE_CAPACITANCE.to_owned(),
        NOT_IN_WIRE_CAPACITANCE.to_owned(),
        "Every capacitor goes to the net VSS, on which the substrate is.".to_owned(),
        "2 of 2 transistors do not give all of ad, as, pd and ps. Unless the model works them out, a simulation lacks the capacitance of their \
         junctions."
            .to_owned(),
    ];
    assert_eq!(notes, &expected);
    for word in ["coupling", "resistance", "contacts", "junctions", "corner", "temperature", "neither an upper nor a lower bound"] {
        assert!(notes.iter().any(|note| note.contains(word)), "{word}");
    }

    // The file is new or not written.
    let path = chip.session.dir.join("inv.spef");
    let bytes = chip.session.export_spef_file(&found, &path)?;
    let text = fs::read_to_string(&path)?;
    assert_eq!((text.len(), &text), (bytes, &spef(&found)));
    assert_eq!(read_spef(&text)?, annotation.parasitics);
    assert!(chip.session.export_spef_file(&found, &path).is_err());
    assert_eq!(fs::read_to_string(&path)?, text);
    Ok(())
}

#[test]
fn a_simulation_gets_the_wires_and_nothing_else_changes() -> TestResult {
    let mut chip = Chip::new()?;
    let schematic = draw_inverter(&mut chip, "INV")?;
    let options = CompareOptions::default();
    let refused = reason(prepare(&chip, schematic, TESTBENCH, Some(&options)));
    assert!(refused.contains("the cell \"INV\" has no layout"), "{refused}");
    chip.layout("INV", inverter(), &[])?;

    let ideal = prepare(&chip, schematic, TESTBENCH, None)?;
    let wired = prepare(&chip, schematic, TESTBENCH, Some(&options))?;
    let head = "\
Step of an inverter
.subckt INV OUT IN VSS VDD
MN OUT IN VSS VSS nmos_core_model w=240n l=100n
";
    let tail = "\
XMP OUT IN VDD VDD pmos_low_vt w=300n l=150n
.ends INV
VDD vdd 0 DC 1.8
VIN in 0 PULSE(0 1.8 1n 1p 1p 5n 10n)
X1 out in 0 vdd INV
.end
";
    let capacitors = "C.OUT.1 OUT VSS 0.07896f\nC.IN.1 IN VSS 0.0592f\nC.VDD.1 VDD VSS 0.114976f\n";
    assert_eq!(write(ideal.circuit(), Dialect::Ngspice)?, format!("{head}{tail}"));
    assert_eq!(write(wired.circuit(), Dialect::Ngspice)?, format!("{head}{capacitors}{tail}"));
    assert_eq!((ideal.parasitics(), ideal.analysis(), ideal.corner()), (None, wired.analysis(), wired.corner()));
    let expected = SimulatedWires {
        source: "Made-up round values for a made-up process".into(),
        capacitors: 3,
        total_femtofarads: "0.253136".into(),
        substrate: Some("VSS".into()),
        ideal_nets: vec!["VSS".into()],
        ideal_cells: Vec::new(),
        alike: Vec::new(),
        without_junctions: (2, 2),
        unread_layers: Vec::new(),
    };
    assert_eq!(wired.parasitics(), Some(&expected));
    Ok(())
}

/// A project in which every transistor can have a multiplier and the sizes of its junctions.
fn chip_with_all_parameters() -> TestResult<Chip> {
    let mut chip = Chip::new()?;
    for device in &mut chip.session.technology.as_mut().ok_or("no technology")?.devices {
        for name in ["m", "ad", "as", "pd", "ps"].map(str::to_owned) {
            if !device.parameters.contains(&name) {
                device.parameters.push(name.clone());
                device.optional_parameters.push(name);
            }
        }
    }
    Ok(chip)
}

/// Two inverters in a cell, with a transistor of the substrate beside it.
fn buffer(chip: &mut Chip) -> TestResult<(ViewId, ViewId)> {
    draw_inverter(chip, "INV")?;
    let ports = "IN OUT VDD VSS";
    chip.schematic("BUF", ports, &[("X1", "INV", "", "IN mid VDD VSS"), ("X2", "INV", "", "mid OUT VDD VSS")])?;
    let top = chip.schematic("TOP", ports, &[("XB", "BUF", "", "IN OUT VDD VSS"), ("M9", "nmos_core", "w=480n l=100n", "OUT IN VSS VSS")])?;
    let fets = [(P, "OUT n VDD VDD"), (N, "n IN VSS"), (WIDE, "OUT IN VSS"), (P, "n IN VDD VDD"), (N, "OUT n VSS")];
    let layout = chip.layout("TOP", row(&fets, ports), &[])?;
    Ok((top, layout))
}

#[test]
fn a_hierarchy_becomes_one_flat_circuit_with_the_same_devices() -> TestResult {
    let mut chip = Chip::new()?;
    let (top, layout) = buffer(&mut chip)?;
    let options = CompareOptions::default();
    let found = check_the_layout_circuit(&chip, layout, top, &options);
    assert!(sections(&found).iter().any(|(net, _)| *net == "XB/mid"));
    // Every pin has the path of its device in the drawn hierarchy, also on a transistor that is an `X` line.
    let connections = found.annotation.as_ref().unwrap().parasitics.nets.iter().flat_map(|net| &net.connections);
    let devices: BTreeSet<&str> =
        connections.filter_map(|on| if let Node::Pin { instance, .. } = &on.node { Some(&**instance) } else { None }).collect();
    assert_eq!(devices, ["M9", "XB/X1/MN", "XB/X1/XMP", "XB/X2/MN", "XB/X2/XMP"].into());

    let testbench = "\
Buffer
VDD vdd 0 1.8
VIN in 0 0
X1 in out vdd 0 TOP
X2 out load 0 vdd stage
.subckt stage a y vss vdd
Xa y a vss vdd INV
.ends
.op
.save v(x1.xb.mid) @m.x1.m9[id] @m.x1.m.xb.x1.mn[id] @m.x1.x.xb.x2.xmp.m1[id] @m.x2.xa.mn[id] @m.x9.xb.x1.mn[id]
.end
";
    let prepared = prepare(&chip, top, testbench, Some(&options))?;
    let cell = prepared.circuit().subcircuits.iter().find(|cell| cell.name == "TOP").ok_or("no cell")?;
    let mut text = write(&Netlist { subcircuits: vec![cell.clone()], ..Netlist::default() }, Dialect::Ngspice)?;
    for (net, value) in sections(&found) {
        let net = net.replace('/', ".");
        let line = format!("C.{net}.1 {net} VSS {value}f\n");
        assert!(text.contains(&line), "{line}{text}");
        text = text.replace(&line, "");
    }
    let expected = "\
.subckt TOP IN OUT VDD VSS
M9 OUT IN VSS VSS nmos_core_model w=480n l=100n
M.XB.X1.MN XB.mid IN VSS VSS nmos_core_model w=240n l=100n
M.XB.X2.MN OUT XB.mid VSS VSS nmos_core_model w=240n l=100n
X.XB.X1.XMP XB.mid IN VDD VDD pmos_low_vt w=300n l=150n
X.XB.X2.XMP OUT XB.mid VDD VDD pmos_low_vt w=300n l=150n
.ends TOP
.end
";
    assert_eq!(text.trim_start(), expected);
    let simulated = prepared.parasitics().ok_or("no wires")?;
    assert_eq!((simulated.capacitors, &simulated.ideal_nets[..], &simulated.ideal_cells[..]), (4, &["VSS".to_owned()][..], &["INV".to_owned()][..]));

    // A device below the cell has another name in ngspice, wherever the testbench places the cell.
    for (old, new) in [
        ("@m.x1.xb.x1.mn[id]", "@m.x1.m.xb.x1.mn[id]"),
        ("@M.X1.XB.x2.MN[gm]", "@M.X1.m.xb.x2.mn[gm]"),
        ("@m.x1.xb.x1.xmp.m1[id]", "@m.x1.x.xb.x1.xmp.m1[id]"),
        ("@m.xw.x.xb.x1.mn[id]", ""),
        ("@m.xw.xt.xb.x1.mn[id]", "@m.xw.xt.m.xb.x1.mn[id]"),
    ] {
        let around = "Xw in o2 0 vdd around\n.subckt around a y vss vdd\nXt a y vdd vss TOP\n.ends\n.op\n";
        let text = testbench.replace(".op\n", around).replace("v(x1.xb.mid)", old);
        assert!(prepare(&chip, top, &text, None).is_ok(), "{old}");
        let result = prepare(&chip, top, &text, Some(&options));
        if new.is_empty() {
            assert!(result.is_ok(), "{result:?}");
        } else {
            let reason = reason(result);
            assert!(reason.contains(&format!("it saves {old:?}")) && reason.ends_with(&format!("device is {new:?}")), "{reason}");
        }
    }
    Ok(())
}

/// One name for a `.model` and for a subcircuit of the library is allowed. Which of them a transistor has is on its line.
#[test]
fn a_transistor_keeps_its_line_if_a_library_subcircuit_has_the_name_of_its_model() -> TestResult {
    let mut chip = Chip::new()?;
    let core = chip.session.technology.as_mut().ok_or("no technology")?.devices.iter_mut().find(|device| device.name == "pmos_core");
    core.ok_or("no device")?.spice_model = "pmos_low_vt".into();
    let ports = "Y A B VDD";
    let parts = [("MA", "pmos_core", P_SIZE, "Y A VDD VDD"), ("MB", "pmos_low_vt", P_SIZE, "Y B VDD VDD")];
    let leaf = chip.schematic("PAIR", ports, &parts)?;
    let top = chip.schematic("TOP", ports, &[("X1", "PAIR", "", ports)])?;
    // Only the second one is under the marker.
    let shapes: Shapes = row(&[(P, "Y A VDD VDD"), (P, "Y B VDD VDD")], ports);
    let is_marker_of_the_first = |(layer, geometry): &(LayerId, Geometry)| *layer == LOW_VT && *geometry == boxed(-30, -30, 380, 330);
    let shapes: Shapes = shapes.into_iter().filter(|shape| !is_marker_of_the_first(shape)).collect();
    for (name, view, lines) in [
        ("PAIR", leaf, ["\nMA Y A VDD VDD pmos_low_vt ", "\nXMB Y B VDD VDD pmos_low_vt "]),
        ("TOP", top, ["\nM.X1.MA Y A VDD VDD pmos_low_vt ", "\nX.X1.XMB Y B VDD VDD pmos_low_vt "]),
    ] {
        chip.layout(name, shapes.clone(), &[])?;
        let prepared = prepare(&chip, view, &format!("Pair\nVDD vdd 0 1\nX1 y a b vdd {name}\n.op\n"), Some(&CompareOptions::default()))?;
        let text = write(prepared.circuit(), Dialect::Ngspice)?;
        assert!(lines.iter().all(|line| text.contains(line)), "{text}");
    }
    Ok(())
}

/// A comparison leaves out what is drawn on a layer that the package gives no meaning. Whoever has only the file has to know.
#[test]
fn layers_that_took_no_part_are_in_the_file_and_in_the_simulation() -> TestResult {
    for (name, shown) in [("thick", "thick"), ("a \"thick\" one", "layer 20")] {
        let mut chip = Chip::new()?;
        let layers = &mut chip.session.technology.as_mut().ok_or("no technology")?.layers;
        let marker = layers.iter().find(|layer| layer.id == LOW_VT).ok_or("no marker")?.clone();
        layers.push(LayerDef { id: LayerId(20), name: name.into(), gds: GdsLayer { layer: 20, datatype: 0 }, ..marker });
        let schematic = draw_inverter(&mut chip, "INV")?;
        let layout = chip.layout("INV", inverter(), &[])?;
        let note = "took no part";
        assert!(!spef(&wires(&chip, layout, schematic)?).contains(note));
        chip.run(vec![Command::AddShape { view: layout, layer: LayerId(20), geometry: boxed(0, 0, 100, 100) }])?;
        let text = spef(&wires(&chip, layout, schematic)?);
        assert!(text.contains(&format!("\"Layers with shapes that {note}: {shown}.\"")), "{text}");
        let prepared = prepare(&chip, schematic, TESTBENCH, Some(&CompareOptions::default()))?;
        assert_eq!(prepared.parasitics().ok_or("no wires")?.unread_layers, [name]);
    }
    Ok(())
}

/// A transistor that stands for several fingers keeps its `m`, in the cell and below it.
#[test]
fn a_multiplier_stays_with_its_transistor() -> TestResult {
    let mut chip = chip_with_all_parameters()?;
    let ports = "Y A VDD VSS";
    let parts = [("MN", "nmos_core", "w=240n l=100n m=2", "Y A VSS VSS"), ("MP", "pmos_low_vt", "w=300n l=150n m=3 ad=1p", "Y A VDD VDD")];
    chip.schematic("FOLDED", ports, &parts)?;
    let top = chip.schematic("TOP", ports, &[("X1", "FOLDED", "", ports)])?;
    let fets = [(P, "Y A VDD VDD"), (N, "Y A VSS"), (P, "Y A VDD VDD"), (N, "Y A VSS"), (P, "Y A VDD VDD")];
    let layout = chip.layout("TOP", row(&fets, ports), &[])?;
    let ignored = ParameterRule { element: 'M', parameter: "ad".into(), check: Check::Ignored };
    let reduction = Reduction { parallel_transistors: ParallelTransistors::AddMultipliers, ..Reduction::default() };
    let options = CompareOptions { reduction, parameters: vec![ignored], ..CompareOptions::default() };
    let found = check_the_layout_circuit(&chip, layout, top, &options);
    assert!(spef(&found).contains("\"Not compared: ad and as. So the choice"));
    let prepared = prepare(&chip, top, "Folded\nVDD vdd 0 1\nX1 y a 0 vdd TOP\n.op\n", Some(&options))?;
    let text = write(prepared.circuit(), Dialect::Ngspice)?;
    for line in ["M.X1.MN Y A VSS VSS nmos_core_model w=240n l=100n m=2", "X.X1.XMP Y A VDD VDD pmos_low_vt w=300n l=150n m=3 ad=1p"] {
        assert!(text.contains(&format!("\n{line}\n")), "{line}\n{text}");
    }
    Ok(())
}

#[test]
fn a_net_that_is_only_diffusion_gets_no_capacitor() -> TestResult {
    let mut chip = Chip::new()?;
    let parts = [("M1", "nmos_core", N_SIZE, "Y A n VSS"), ("M2", "nmos_core", N_SIZE, "n B VSS VSS")];
    let schematic = chip.schematic("STACK", "Y A B VSS", &parts)?;
    let shapes = vec![
        (ACTIVE, boxed(0, 0, 500, 240)),
        (NPLUS, boxed(-30, -30, 530, 270)),
        (GATE, boxed(100, -20, 200, 260)),
        (GATE, boxed(300, -20, 400, 260)),
        (GATE, label(150, 250, "A")),
        (GATE, label(350, 250, "B")),
        (CONTACT, boxed(20, 20, 40, 40)),
        (METAL1, boxed(10, 10, 60, 60)),
        (METAL1, label(20, 20, "Y")),
        (CONTACT, boxed(460, 20, 480, 40)),
        (METAL1, boxed(450, 10, 900, 60)),
        (METAL1, label(460, 20, "VSS")),
        (ACTIVE, boxed(800, 0, 900, 100)),
        (PPLUS, boxed(770, -30, 930, 130)),
        (CONTACT, boxed(840, 20, 860, 40)),
    ];
    let layout = chip.layout("STACK", shapes, &[])?;
    let found = check_the_layout_circuit(&chip, layout, schematic, &CompareOptions::default());
    // Two ends of 100 by 20 on each gate: 0.4 aF and 14 aF. The metal on Y is a square of 50: 0.1 aF and 8 aF.
    assert_eq!(sections(&found), [("Y", "0.0081"), ("A", "0.0144"), ("B", "0.0144")]);
    assert!(values(&found).contains(&("n", "0")));
    let testbench = "Stack\nVA a 0 1\nX1 y a n2 0 STACK\n.op\n";
    let simulated = prepare(&chip, schematic, testbench, Some(&CompareOptions::default()))?;
    assert_eq!(simulated.parasitics().ok_or("no wires")?.ideal_nets, ["VSS", "n"]);
    Ok(())
}

/// The substrate is on a net without a transistor, which the schematic does not have.
#[test]
fn without_a_net_for_the_substrate_the_capacitors_go_to_the_ground() -> TestResult {
    let mut chip = Chip::new()?;
    let schematic = chip.schematic("PULL", "Y A VDD", &[("MP", "pmos_low_vt", P_SIZE, "Y A VDD VDD")])?;
    let layout = chip.layout("PULL", row(&[(P, "Y A VDD VDD")], "Y A VDD"), &[])?;
    let found = check_the_layout_circuit(&chip, layout, schematic, &CompareOptions::default());
    assert_eq!((found.substrate.as_ref(), found.names.len()), (None, 3));
    assert!(found.wires.nets.iter().enumerate().any(|(net, wires)| !found.names.contains_key(&net) && wires.place.is_some()));
    let text = spef(&found);
    assert!(text.contains("Every capacitor goes to node 0, because no net of the schematic is that of the substrate."), "{text}");
    assert!(!text.contains("*GROUND_NETS"));
    let prepared = prepare(&chip, schematic, "Pull\nVDD vdd 0 1\nX1 y a vdd PULL\n.op\n", Some(&CompareOptions::default()))?;
    let cell = &prepared.circuit().subcircuits[0];
    assert_eq!(cell.devices.iter().map(|device| (device.element, device.terminals[1].as_str())).collect::<Vec<_>>(), [('C', "0"); 3]);
    assert_eq!(prepared.parasitics().ok_or("no wires")?.substrate, None);
    Ok(())
}

/// A package can declare the well of an NMOS, which is p-type like the substrate and one piece of silicon with it. The tap of
/// the inverter is then in the well, and the substrate has none of its own.
#[test]
fn a_tap_in_a_p_type_well_is_a_tap_of_the_substrate() -> TestResult {
    const PWELL: LayerId = LayerId(21);
    let mut chip = Chip::new()?;
    let technology = chip.session.technology.as_mut().ok_or("no technology")?;
    let n_well = technology.layers.iter().find(|layer| layer.id == NWELL).ok_or("no well")?.clone();
    technology.layers.push(LayerDef { id: PWELL, name: "pwell".into(), gds: GdsLayer { layer: 21, datatype: 0 }, ..n_well });
    let transistors = technology.devices.iter_mut().filter(|device| device.kind == DeviceKind::Nmos);
    transistors.filter_map(|device| device.layout.as_mut()).for_each(|layout| layout.well = Some(PWELL));

    let schematic = draw_inverter(&mut chip, "INV")?;
    let shapes: Shapes = inverter().into_iter().chain([(PWELL, boxed(-240, -300, 900, 440))]).collect();
    let layout = chip.layout("INV", shapes, &[])?;
    let found = check_the_layout_circuit(&chip, layout, schematic, &CompareOptions::default());
    assert_eq!(found.extraction.scope().substrate.taps, 0);
    assert_eq!((found.substrate.as_deref(), found.layout_substrate.as_str()), (Some("VSS"), "VSS"));
    assert_eq!(sections(&found), [("OUT", "0.07896"), ("IN", "0.0592"), ("VDD", "0.114976")]);
    let text = spef(&found);
    assert!(text.contains("Every capacitor goes to the net VSS, on which the substrate is."), "{text}");
    let prepared = prepare(&chip, schematic, TESTBENCH, Some(&CompareOptions::default()))?;
    let simulated = prepared.parasitics().ok_or("no wires")?;
    assert_eq!((simulated.substrate.as_deref(), &simulated.ideal_nets[..]), (Some("VSS"), &["VSS".to_owned()][..]));

    // The layout says so without a schematic too.
    let alone = chip.session.extract_wires(layout, None, &CompareOptions::default())?;
    assert_eq!((alone.layout_substrate.as_str(), alone.substrate), ("VSS", None));

    // A second well on another net leaves nobody certain which of the two the substrate is on.
    let other: Shapes = vec![
        (PWELL, boxed(2000, 0, 2300, 300)),
        (ACTIVE, boxed(2100, 100, 2200, 200)),
        (PPLUS, boxed(2070, 70, 2230, 230)),
        (CONTACT, boxed(2140, 140, 2160, 160)),
        (METAL1, boxed(2100, 100, 2200, 200)),
        (METAL1, label(2150, 150, "VB")),
    ];
    let shapes = inverter().into_iter().chain([(PWELL, boxed(-240, -300, 900, 440))]).chain(other).collect();
    let two = chip.layout("TWO", shapes, &[])?;
    let two = chip.session.extract_wires(two, None, &CompareOptions::default())?;
    assert_eq!(two.extraction.bodies().iter().flat_map(|body| &body.tap_nets).collect::<Vec<_>>(), ["VDD", "VSS", "VB"]);
    assert_eq!(two.layout_substrate, "_substrate");
    Ok(())
}

#[test]
fn without_a_match_there_are_values_and_no_file_and_no_simulation() -> TestResult {
    let options = CompareOptions::default();
    let swapped = || {
        let swap = |(layer, geometry)| match geometry {
            Geometry::Label { at, text } if text == "IN" => (layer, Geometry::Label { at, text: "OUT".into() }),
            Geometry::Label { at, text } if text == "OUT" => (layer, Geometry::Label { at, text: "IN".into() }),
            other => (layer, other),
        };
        inverter().into_iter().map(swap).collect::<Shapes>()
    };
    let without = |layer| inverter().into_iter().filter(|(of, _)| *of != layer).collect::<Shapes>();
    for (shapes, what) in [(swapped(), "labels"), (half_inverter(), "a transistor"), (without(LOW_VT), "a device"), (without(NPLUS), "a finding")] {
        let mut chip = Chip::new()?;
        let schematic = draw_inverter(&mut chip, "INV")?;
        let layout = chip.layout("INV", shapes, &[])?;
        let found = wires(&chip, layout, schematic)?;
        assert_eq!(found.annotation, Err(Blocker::NotMatched), "{what}");
        assert!(found.names.is_empty() && found.substrate.is_none() && found.alike.is_empty() && !found.comparison.as_ref().unwrap().matched());
        assert!(found.wires.nets.iter().any(|net| net.femtofarads.as_deref() == Some("0.07896")), "the wire that is OUT in the other tests");
        let path = chip.session.dir.join("inv.spef");
        let refused = reason(chip.session.export_spef_file(&found, &path));
        assert!(refused.contains("the layout does not match its schematic"), "{refused}");
        assert!(!path.exists());
        let refused = reason(prepare(&chip, schematic, TESTBENCH, Some(&options)));
        assert!(refused.contains("the wires of the layout cannot be added: the layout does not match its schematic"), "{refused}");
        assert!(prepare(&chip, schematic, TESTBENCH, None).is_ok());

        let alone = chip.session.extract_wires(layout, None, &options)?;
        assert_eq!((&alone.annotation, &alone.comparison, alone.without_junctions), (&Err(Blocker::NoSchematic), &None, (0, 0)));
        assert_eq!(alone.wires, found.wires);
        assert!(reason(chip.session.export_spef_file(&alone, &path)).contains("the cell has no schematic"));
    }
    Ok(())
}

#[test]
fn a_layer_without_a_value_stops_what_needs_all_of_them() -> TestResult {
    let mut chip = Chip::new()?;
    chip.session.technology.as_mut().ok_or("no technology")?.parasitics.as_mut().ok_or("no values")?.capacitances.retain(|wire| wire.layer != METAL2);
    let schematic =
        chip.schematic("INV", "OUT IN VSS VDD", &[("MN", "nmos_core", N_SIZE, "OUT IN VSS VSS"), ("MP", "pmos_low_vt", P_SIZE, "OUT IN VDD VDD")])?;
    // A piece of metal2 that nothing connects to is no wire of the circuit.
    let floating = inverter().into_iter().chain([(METAL2, boxed(2000, 0, 2100, 100))]).collect();
    let layout = chip.layout("INV", floating, &[])?;
    let found = wires(&chip, layout, schematic)?;
    assert_eq!(sections(&found).len(), 3);
    assert!(found.wires.nets.iter().any(|net| net.femtofarads.is_none()));
    assert!(prepare(&chip, schematic, TESTBENCH, Some(&CompareOptions::default())).is_ok());

    // A piece on one of its nets is.
    let bridge = [(METAL2, boxed(240, 700, 300, 760)), (VIA1, boxed(260, 720, 280, 740))];
    chip.run(bridge.map(|(layer, geometry)| Command::AddShape { view: layout, layer, geometry }).into())?;
    let found = wires(&chip, layout, schematic)?;
    assert_eq!((&found.annotation, found.names.len()), (&Err(Blocker::NotCovered(vec![METAL2])), 4));
    for refused in [
        reason(chip.session.export_spef_file(&found, &chip.session.dir.join("inv.spef"))),
        reason(prepare(&chip, schematic, TESTBENCH, Some(&CompareOptions::default()))),
    ] {
        assert!(refused.contains("nets of the schematic have wire on \"metal2\", for which the package declares no capacitance"), "{refused}");
    }
    chip.session.technology.as_mut().ok_or("no technology")?.parasitics = None;
    assert!(reason(wires(&chip, layout, schematic)).contains("the package example 1.0.0 declares no capacitance of wires"));
    Ok(())
}

/// Gates that end on the edge of active, and names on the diffusion itself.
#[test]
fn a_circuit_without_a_wire_gives_no_file() -> TestResult {
    let mut chip = Chip::new()?;
    let schematic = chip.schematic("BARE", "Y A VSS", &[("M1", "nmos_core", N_SIZE, "Y A VSS VSS")])?;
    let shapes = vec![
        (ACTIVE, boxed(0, 0, 300, 240)),
        (NPLUS, boxed(-30, -30, 330, 270)),
        (GATE, boxed(100, 0, 200, 240)),
        (GATE, label(150, 120, "A")),
        (ACTIVE, label(250, 120, "Y")),
        (ACTIVE, label(50, 120, "VSS")),
        (METAL1, boxed(10, 10, 700, 60)),
        (CONTACT, boxed(20, 20, 40, 40)),
        (CONTACT, boxed(640, 20, 660, 40)),
        (ACTIVE, boxed(600, 0, 700, 100)),
        (PPLUS, boxed(570, -30, 730, 130)),
    ];
    let layout = chip.layout("BARE", shapes, &[])?;
    let found = wires(&chip, layout, schematic)?;
    assert!(found.comparison.as_ref().is_some_and(LvsReport::matched), "{:?}", found.comparison);
    // Only the net of the substrate has a wire.
    assert_eq!(found.annotation, Err(Blocker::NoWire));
    assert!(reason(chip.session.export_spef_file(&found, &chip.session.dir.join("bare.spef"))).contains("there is nothing to add"));
    Ok(())
}

/// The same shapes in another order, from a fixed sequence of pseudorandom numbers.
fn shuffled(shapes: &Shapes, seed: u64) -> Shapes {
    let mut state = seed;
    let mut keyed: Vec<_> = shapes
        .iter()
        .map(|shape| {
            state = state.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1_442_695_040_888_963_407);
            (state >> 33, shape.clone())
        })
        .collect();
    keyed.sort_by_key(|(key, _)| *key);
    keyed.into_iter().map(|(_, shape)| shape).collect()
}

/// A name, the ports, the schematic, the layout with its labels, and the nets that cannot be told apart.
type Symmetric<'a> = (&'a str, &'a str, Vec<(&'a str, &'a str, &'a str, &'a str)>, Vec<(Fet, &'a str)>, Vec<Vec<&'a str>>);

fn symmetric<'a>() -> [Symmetric<'a>; 4] {
    let (n, p) = ("nmos_core", "pmos_low_vt");
    [
        (
            "LATCH",
            "VDD VSS",
            vec![
                ("M1", n, N_SIZE, "q qb VSS VSS"),
                ("M2", n, N_SIZE, "qb q VSS VSS"),
                ("M3", p, P_SIZE, "q qb VDD VDD"),
                ("M4", p, P_SIZE, "qb q VDD VDD"),
            ],
            vec![(N, "x y VSS"), (P, "x y VDD VDD"), (P, "y x VDD VDD"), (N, "y x VSS")],
            vec![vec!["q", "qb"]],
        ),
        (
            "BRANCHES",
            "Y A B VSS",
            vec![
                ("M1", n, N_SIZE, "Y A n1 VSS"),
                ("M2", n, N_SIZE, "n1 B VSS VSS"),
                ("M3", n, N_SIZE, "Y A n2 VSS"),
                ("M4", n, N_SIZE, "n2 B VSS VSS"),
            ],
            vec![(N, "Y A a"), (N, "Y A b"), (N, "a B VSS"), (N, "b B VSS")],
            vec![vec!["n1", "n2"]],
        ),
        (
            "PLAIN",
            "Y A VDD VSS",
            vec![("M1", n, N_SIZE, "Y A VSS VSS"), ("M2", p, P_SIZE, "Y A VDD VDD")],
            vec![(N, "Y A VSS"), (P, "Y A VDD VDD")],
            vec![],
        ),
        // The groups have the order of the schematic, which is that of neither the layout nor the alphabet.
        (
            "GROUPS",
            "Y Z A B VSS",
            vec![
                ("M1", n, N_SIZE, "Y A n1 VSS"),
                ("M2", n, N_SIZE, "n1 B VSS VSS"),
                ("M3", n, N_SIZE, "Y A n2 VSS"),
                ("M4", n, N_SIZE, "n2 B VSS VSS"),
                ("M5", n, N_SIZE, "Z A k2 VSS"),
                ("M6", n, N_SIZE, "k2 B VSS VSS"),
                ("M7", n, N_SIZE, "Z A k1 VSS"),
                ("M8", n, N_SIZE, "k1 B VSS VSS"),
            ],
            vec![(N, "Z A p"), (N, "Z A q"), (N, "Y A r"), (N, "Y A s"), (N, "p B VSS"), (N, "q B VSS"), (N, "r B VSS"), (N, "s B VSS")],
            vec![vec!["n1", "n2"], vec!["k2", "k1"]],
        ),
    ]
}

#[test]
fn the_order_of_the_shapes_changes_no_byte_of_the_file() -> TestResult {
    for (name, ports, parts, fets, alike) in symmetric() {
        let shapes = row(&fets, ports);
        let mut first: Option<(String, Vec<Vec<String>>)> = None;
        for seed in 0..12 {
            let mut chip = Chip::new()?;
            let schematic = chip.schematic(name, ports, &parts)?;
            let shapes = if seed == 0 { shapes.clone() } else { shuffled(&shapes, seed) };
            let layout = chip.layout(name, shapes, &[])?;
            let found = check_the_layout_circuit(&chip, layout, schematic, &CompareOptions::default());
            let result = (spef(&found), found.alike.clone());
            let (text, groups) = first.get_or_insert_with(|| result.clone());
            assert_eq!((&result.0, &result.1), (&*text, &*groups), "{name}, seed {seed}");
        }
        let (text, groups) = first.ok_or("no run")?;
        assert_eq!(groups, alike, "{name}");
        for group in alike {
            let note = format!("The comparison does not tell {} apart, so their values may be exchanged.", group.join(" and "));
            assert!(text.contains(&note), "{text}");
        }
    }
    Ok(())
}

/// Which of two nets that are alike gets which value is a choice. The circuit is the same either way, unless the schematic has
/// a difference that was not compared.
#[test]
fn exchanged_values_of_nets_that_are_alike_give_the_same_circuit() -> TestResult {
    for (name, ports, mut parts, fets, alike) in symmetric().into_iter().take(2) {
        for is_equal in [true, false] {
            if !is_equal {
                parts[0].2 = "w=240n l=100n ad=1p";
            }
            let mut chip = chip_with_all_parameters()?;
            let schematic = chip.schematic(name, ports, &parts)?;
            let layout = chip.layout(name, row(&fets, ports), &[])?;
            let ignored = ["ad"].map(|parameter| ParameterRule { element: 'M', parameter: parameter.into(), check: Check::Ignored });
            let options = CompareOptions { parameters: ignored.into(), ..CompareOptions::default() };
            let found = check_the_layout_circuit(&chip, layout, schematic, &options);
            assert_eq!(found.alike, alike);
            let annotation = found.annotation.as_ref().unwrap();
            let mut exchanged = annotation.parasitics.clone();
            let [first, second] = [0, 1].map(|at| exchanged.nets.iter().position(|net| *net.net == *alike[0][at]).unwrap());
            let values = [first, second].map(|at| exchanged.nets[at].total_capacitance.clone());
            assert_ne!(values[0], values[1], "the wires are unequal");
            for (at, value) in [(second, &values[0]), (first, &values[1])] {
                exchanged.nets[at].total_capacitance.clone_from(value);
                exchanged.nets[at].capacitors[0].value.clone_from(value);
            }
            let circuits = [&annotation.parasitics, &exchanged].map(|parasitics| with_wires(annotation, parasitics, found.substrate.as_deref()));
            let sides = circuits.each_ref().map(|netlist| LvsSource { netlist, top: name });
            assert_eq!(lvs::compare(sides[0], sides[1], &CompareOptions::default())?.matched(), is_equal, "{name}");
        }
    }
    Ok(())
}

/// The fields of [`LayoutWires`] are open to every caller. What does not fit its circuit gets into no file.
#[test]
fn values_that_do_not_fit_the_circuit_get_into_no_file() -> TestResult {
    let mut chip = Chip::new()?;
    let schematic = draw_inverter(&mut chip, "INV")?;
    let layout = chip.layout("INV", inverter(), &[])?;
    let found = wires(&chip, layout, schematic)?;
    let path = chip.session.dir.join("inv.spef");
    let refused = |change: &dyn Fn(&mut Parasitics), expected: &str| {
        let mut found = found.clone();
        change(&mut found.annotation.as_mut().unwrap().parasitics);
        let reason = reason(chip.session.export_spef_file(&found, &path));
        assert!(reason.contains(expected) && !path.exists(), "{reason}");
    };
    refused(&|parasitics| parasitics.nets[0].net = "nowhere".into(), "\"nowhere\" is not in the subcircuit \"INV\"");
    let unfit = "the capacitors do not fit the circuit of the schematic";
    refused(&|parasitics| parasitics.nets[0].total_capacitance = "1".into(), unfit);
    refused(
        &|parasitics| {
            parasitics.nets.retain(|net| *net.net != *"VDD");
            parasitics.nets[0].capacitors[0].to = Some(Node::Port("VDD".into()));
        },
        unfit,
    );
    refused(
        &|parasitics| {
            let mut second = parasitics.nets[0].capacitors[0].clone();
            second.id = 2;
            parasitics.nets[0].total_capacitance = "0.15792".into();
            parasitics.nets[0].capacitors.push(second);
        },
        unfit,
    );
    chip.session.export_spef_file(&found, &path)?;
    assert_eq!(fs::read_to_string(&path)?, spef(&found));
    Ok(())
}

#[test]
fn a_long_group_of_nets_is_cut() {
    let names: Vec<String> = (1..=22).map(|number| format!("n{number}")).collect();
    let text = |count: usize| crate::alike_text(&names[..count]);
    assert_eq!(text(3), "The comparison does not tell n1, n2 and n3 apart, so their values may be exchanged.");
    assert!(text(20).contains(", n19 and n20 apart") && text(22).contains(", n19, n20 and 2 more apart"), "{}", text(22));
}

#[test]
fn a_transistor_needs_all_four_sizes_of_its_junctions() -> TestResult {
    let sizes = ["", "ad=1p as=1p pd=1u", "ad=1p as=1p pd=1u ps=1u"];
    let mut chip = chip_with_all_parameters()?;
    let part = |index: usize| ("nmos_core", format!("{N_SIZE} {}", sizes[index]));
    let leaf = [("M1", part(0)), ("M2", part(1)), ("M3", part(2))];
    let leaf: Vec<_> = leaf.iter().map(|(name, (device, values))| (*name, *device, values.as_str(), "Y A VSS VSS")).collect();
    chip.schematic("LEAF", "Y A VSS", &leaf)?;
    let whole = part(2).1;
    let top = [("X1", "LEAF", "", "Y A VSS"), ("X2", "LEAF", "", "Y A VSS"), ("M1", "nmos_core", whole.as_str(), "Y A VSS VSS")];
    let top = chip.schematic("TOP", "Y A VSS", &top)?;
    let layout = chip.layout("TOP", row(&[(N, "Y A VSS"); 7], "Y A VSS"), &[])?;
    let ignored = ["ad", "pd"].map(|parameter| ParameterRule { element: 'M', parameter: parameter.into(), check: Check::Ignored });
    let options = CompareOptions { parameters: ignored.into(), ..CompareOptions::default() };
    let found = check_the_layout_circuit(&chip, layout, top, &options);
    assert_eq!(found.without_junctions, (4, 7));
    // They are counted without a match too.
    assert_eq!(wires(&chip, layout, top)?.without_junctions, (4, 7));
    let prepared = prepare(&chip, top, "Seven\nVA a 0 1\nX1 y a 0 TOP\n.op\n", Some(&options))?;
    assert_eq!(prepared.parasitics().ok_or("no wires")?.without_junctions, (4, 7));
    Ok(())
}
