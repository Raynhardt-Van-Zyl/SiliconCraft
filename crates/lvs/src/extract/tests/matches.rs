//! Layouts of small circuits against their schematics, and what may never match.

use siliconcraft_database::PortDirection;
use siliconcraft_schematic::{Device, DeviceLine, DeviceParameter, Element, Item, generate_symbol, to_netlist};

use super::*;
use crate::{Check, ParallelTransistors, ParameterRule, Reduction, Side, compare};

type Label = (LayerId, Point, &'static str);

/// Shapes and labels of one cell.
#[derive(Clone)]
pub(super) struct Drawing {
    pub(super) shapes: Vec<(LayerId, Rect)>,
    pub(super) labels: Vec<Label>,
}

impl Drawing {
    pub(super) fn extract(&self) -> Result<Extraction> {
        let (bench, view) = drawn(documented(), &self.shapes, &self.labels)?;
        bench.extract(view)
    }

    /// The drawing without the shape at a position that has exactly this outline.
    fn without(&self, layer: LayerId, area: Rect) -> Self {
        let mut changed = self.clone();
        let count = changed.shapes.len();
        changed.shapes.retain(|shape| *shape != (layer, area));
        assert_eq!(changed.shapes.len() + 1, count, "{layer:?} {area:?}");
        changed
    }

    fn with(&self, layer: LayerId, area: Rect) -> Self {
        let mut changed = self.clone();
        changed.shapes.push((layer, area));
        changed
    }
}

const RAILS: [Label; 2] = [(METAL1, Point { x: 300, y: -150 }, "VSS"), (METAL1, Point { x: 300, y: 1030 }, "VDD")];

/// Contacts, 20 on a side.
fn cuts(at: &[(Coord, Coord)]) -> Vec<(LayerId, Rect)> {
    at.iter().map(|&(x, y)| (CONTACT, rect(x, y, x + 20, y + 20))).collect()
}

/// An NMOS of 240 by 100 under a PMOS of 300 by 150, each with a tap. The output runs on to x = 1060 at the
/// height of the gate contact, so that the next inverter of a row can be 900 further.
pub(super) fn inverter() -> Drawing {
    let mut shapes = vec![
        (ACTIVE, rect(0, 0, 300, 240)),
        (NPLUS, rect(-30, -30, 330, 270)),
        (GATE, rect(100, -20, 200, 600)),
        (GATE, rect(100, 580, 250, 920)),
        (ACTIVE, rect(0, 600, 350, 900)),
        (PPLUS, rect(-30, 570, 380, 930)),
        (LOW_VT, rect(-30, 570, 380, 930)),
        (NWELL, rect(-240, 450, 900, 1100)),
        (ACTIVE, rect(500, 50, 600, 150)),
        (PPLUS, rect(470, 20, 630, 180)),
        (ACTIVE, rect(500, 650, 600, 750)),
        (NPLUS, rect(470, 620, 630, 780)),
        // Ground, supply and output.
        (METAL1, rect(0, -200, 900, -100)),
        (METAL1, rect(0, -200, 60, 60)),
        (METAL1, rect(540, -200, 580, 100)),
        (METAL1, rect(0, 1000, 900, 1060)),
        (METAL1, rect(0, 860, 60, 1060)),
        (METAL1, rect(540, 700, 580, 1060)),
        (METAL1, rect(240, 0, 300, 900)),
        (METAL1, rect(240, 290, 1060, 330)),
    ];
    shapes.extend(cuts(&[(20, 20), (550, 60), (20, 870), (550, 710), (260, 100), (260, 700)]));
    let labels = [RAILS[0], RAILS[1], (GATE, p(150, 400), "IN"), (METAL1, p(270, 450), "OUT")];
    Drawing { shapes, labels: labels.to_vec() }
}

/// The schematic, with the lower case and units of another author.
pub(super) fn inverter_netlist(pmos: char) -> String {
    format!(
        "two transistors\n.subckt inv in out vdd vss\n{} out in vdd vdd {} w=0.3u l=150n\nMN out in vss vss NMOS_CORE_MODEL L=0.1u W=0.24u\n.ends\n",
        if pmos == 'X' { "XP" } else { "MP" },
        "pmos_low_vt"
    )
}

pub(super) const NAND2: &str = "a gate
.subckt nand2 A B Y VDD VSS
XA Y A VDD VDD pmos_low_vt w=300n l=150n
XB Y B VDD VDD pmos_low_vt w=300n l=150n
MA Y A mid VSS nmos_core_model w=240n l=100n
MB mid B VSS VSS nmos_core_model w=240n l=100n
.ends
";

/// Two NMOS in series and two PMOS side by side, each pair on one piece of active.
pub(super) fn nand2() -> Drawing {
    let mut shapes = vec![
        (ACTIVE, rect(0, 0, 640, 240)),
        (NPLUS, rect(-30, -30, 670, 270)),
        (GATE, rect(100, -20, 200, 600)),
        (GATE, rect(100, 580, 250, 920)),
        (GATE, rect(390, -20, 490, 600)),
        (GATE, rect(390, 580, 540, 920)),
        (ACTIVE, rect(0, 600, 640, 900)),
        (PPLUS, rect(-30, 570, 670, 930)),
        (LOW_VT, rect(-30, 570, 670, 930)),
        (NWELL, rect(-240, 450, 1100, 1100)),
        (ACTIVE, rect(800, 50, 900, 150)),
        (PPLUS, rect(770, 20, 930, 180)),
        (ACTIVE, rect(800, 650, 900, 750)),
        (NPLUS, rect(770, 620, 930, 780)),
        (METAL1, rect(0, -200, 900, -100)),
        (METAL1, rect(560, -200, 620, 60)),
        (METAL1, rect(840, -200, 880, 100)),
        (METAL1, rect(0, 1000, 900, 1060)),
        (METAL1, rect(0, 860, 60, 1060)),
        (METAL1, rect(580, 860, 640, 1060)),
        (METAL1, rect(840, 700, 880, 1060)),
        // The output, from the middle of the PMOS to the end of the NMOS.
        (METAL1, rect(300, 400, 340, 800)),
        (METAL1, rect(20, 400, 340, 440)),
        (METAL1, rect(20, 100, 60, 440)),
    ];
    shapes.extend(cuts(&[(580, 20), (850, 60), (20, 870), (600, 870), (850, 710), (310, 700), (30, 110)]));
    let labels = [RAILS[0], RAILS[1], (GATE, p(150, 500), "A"), (GATE, p(450, 500), "B"), (METAL1, p(320, 600), "Y")];
    Drawing { shapes, labels: labels.to_vec() }
}

#[test]
fn an_inverter_and_a_gate_match_their_schematics() -> Result<()> {
    let extraction = inverter().extract()?;
    assert_eq!(extraction.findings(), []);
    let expected = "top\n.subckt top IN OUT VDD VSS\nM_100_0 OUT IN VSS VSS nmos_core_model w=240n l=100n\nXM_100_600 OUT IN VDD VDD pmos_low_vt w=300n l=150n\n.ends top\n.end\n";
    let text = write(extraction.netlist()?, Dialect::Ngspice)?;
    assert_eq!(text.split_whitespace().collect::<Vec<_>>(), expected.split_whitespace().collect::<Vec<_>>());
    let report = compared(&extraction, &inverter_netlist('X'), &CompareOptions::default())?;
    let Verdict::Matched(mapping) = &report.verdict else { panic!("{:?}", report.verdict) };
    let pairs: Vec<_> = mapping.devices.iter().map(|pair| (pair.layout.as_str(), pair.schematic.as_str())).collect();
    assert_eq!(pairs, [("M_100_0", "MN"), ("XM_100_600", "XP")]);
    assert_eq!((extraction.net("out"), extraction.device("xm_100_600").map(|device| device.channel)), {
        let net = extraction.connectivity().net_at(METAL1, p(270, 450))?;
        (net.map(NetPlace::Conductors), Some(rect(100, 600, 250, 900)))
    });
    names_lead_back(&extraction, &report);
    // A library transistor on an M line is the same device, and the report counts it: ngspice needs an X line.
    assert_eq!(report.model_lines, 0);
    let on_m = compared(&extraction, &inverter_netlist('M'), &CompareOptions::default())?;
    assert_eq!((on_m.matched(), on_m.model_lines), (true, 1));
    let with_card = inverter_netlist('M').replacen(".subckt", ".model pmos_low_vt pmos level=1\n.subckt", 1);
    let text = refusal(compared(&extraction, &with_card, &CompareOptions::default()));
    assert!(text.contains("\"MP\" in \"inv\" uses the model \"pmos_low_vt\", for which the netlist has a .model card"), "{text}");

    let extraction = nand2().extract()?;
    assert_eq!((extraction.findings(), extraction.devices().len()), (&[][..], 4));
    assert!(matched(&extraction, NAND2));
    // The two inputs are not the same: A is on the transistor next to the output.
    assert!(!matched(&extraction, &NAND2.replace("MA Y A", "MA Y B").replace("MB mid B", "MB mid A")));
    Ok(())
}

/// The inverter without a port for the ground, with these names for it at the source and the bulk of the NMOS.
pub(super) fn grounded_netlist(port: &str, source: &str, bulk: &str) -> String {
    format!(
        "grounded\n.subckt inv in out vdd {port}\nXP out in vdd vdd pmos_low_vt w=0.3u l=150n\nMN out in {source} {bulk} nmos_core_model l=0.1u w=0.24u\n.ends\n"
    )
}

/// The labels do not say whether the ground is a port, so the schematic does.
#[test]
fn a_net_labelled_gnd_or_0_is_the_ground_of_the_schematic() -> Result<()> {
    let names = ["0", "gnd", "GND"];
    for labels in [&["gnd"][..], &["0"], &["Gnd", "0"], &["GND", "gnd", "0"]] {
        let mut drawing = inverter();
        drawing.labels.remove(0);
        drawing.labels.extend(labels.iter().zip([100, 300, 700]).map(|(&label, x)| (METAL1, p(x, -150), label)));
        let extraction = drawing.extract()?;
        assert_eq!(extraction.findings(), [], "{labels:?}");
        for (source, bulk) in names.into_iter().flat_map(|source| names.map(|bulk| (source, bulk))) {
            for port in ["", "gnd", "GND"] {
                let text = grounded_netlist(port, source, bulk);
                let report = compared(&extraction, &text, &CompareOptions::default())?;
                assert!(report.matched(), "{labels:?} {text}{:?}", report.verdict);
                names_lead_back(&extraction, &report);
            }
        }
        for (port, source, bulk) in
            [("vss", "vss", "vss"), ("vss", "0", "vss"), ("vss", "vss", "gnd"), ("", "gnd", "vdd"), ("", "0", "n"), ("", "gnd!", "gnd!")]
        {
            assert!(!matched(&extraction, &grounded_netlist(port, source, bulk)), "{labels:?} {source} {bulk}");
        }
    }
    // Labelled as another net, it is not the ground.
    let extraction = inverter().extract()?;
    assert!(names.iter().all(|name| !matched(&extraction, &grounded_netlist("", name, name))));
    Ok(())
}

/// The net `0` cannot be a port of the extracted netlist, and without a device nothing else there names it.
#[test]
fn a_ground_without_a_device_is_a_port_if_the_schematic_has_it() -> Result<()> {
    let circuit = |port: &str| {
        format!(
            "open\n.subckt inv in out vdd vss {port}\nXP out in vdd vdd pmos_low_vt w=0.3u l=150n\nMN out in vss vss nmos_core_model l=0.1u w=0.24u\n.ends\n"
        )
    };
    for label in ["gnd", "0"] {
        let mut drawing = inverter().with(METAL1, rect(5000, 5000, 5400, 5400));
        drawing.labels.push((METAL1, p(5200, 5200), label));
        let extraction = drawing.extract()?;
        assert_eq!(extraction.findings(), []);
        for port in ["gnd", "GND"] {
            let report = compared(&extraction, &circuit(port), &CompareOptions::default())?;
            let Verdict::Matched(mapping) = &report.verdict else { panic!("{label} {port}: {:?}", report.verdict) };
            assert!(mapping.nets.iter().any(|pair| (&*pair.layout, &*pair.schematic) == (label, port)), "{:?}", mapping.nets);
            names_lead_back(&extraction, &report);
        }
        // A port that no net has is still missing.
        assert!(!matched(&extraction, &circuit("gnd sub")));
    }
    // Without a label there is no ground.
    assert!(!matched(&inverter().extract()?, &circuit("gnd")));
    Ok(())
}

/// With the names taken as two nets on both sides, or as one net without a look at the metal, this would match.
#[test]
fn an_open_between_gnd_and_0_never_matches() -> Result<()> {
    let mut drawing = inverter().without(METAL1, rect(0, -200, 900, -100)).with(METAL1, rect(0, -200, 400, -100));
    drawing.labels[0].2 = "gnd";
    drawing.labels.push((METAL1, p(560, -150), "0"));
    let extraction = drawing.extract()?;
    let at = |x| Place { layer: METAL1, area: rect(x, -150, x, -150) };
    let [Finding { problem: Problem::GroundOnSeveralNets { names, nets }, places }] = extraction.findings() else {
        panic!("{:?}", extraction.findings())
    };
    assert_eq!((&names[..], nets.len()), (&["0".to_owned(), "gnd".to_owned()][..], 2));
    let mut places = places.clone();
    places.sort_by_key(|place| place.area.min.x);
    assert_eq!(places, [at(300), at(560)]);
    let lines = lines(&extraction);
    assert!(!lines[0].contains(" gnd 0 ") && !lines[0].contains(" gnd gnd "), "{lines:?}");
    for (source, bulk) in [("gnd", "0"), ("0", "gnd"), ("0", "0"), ("gnd", "gnd"), ("gnd", "n"), ("n", "0")] {
        for port in ["", "gnd"] {
            let report = compared(&extraction, &grounded_netlist(port, source, bulk), &CompareOptions::default())?;
            assert!(matches!(report.verdict, Verdict::Incomplete { .. }) && !report.matched(), "{source} {bulk}");
            names_lead_back(&extraction, &report);
        }
    }
    // The two pieces with one more wire between them.
    let joined = drawing.with(METAL1, rect(300, -200, 560, -180)).extract()?;
    assert_eq!(joined.findings(), []);
    assert!(matched(&joined, &grounded_netlist("", "gnd", "0")));
    Ok(())
}

/// A view that has ports says which nets are ports, and that has to agree.
#[test]
fn a_ground_port_of_the_view_needs_one_in_the_schematic() -> Result<()> {
    let mut drawing = inverter();
    drawing.labels[0].2 = "0";
    for (more, with_port) in [(None, false), (Some("GND"), true)] {
        let (mut bench, view) = drawn(documented(), &drawing.shapes, &drawing.labels)?;
        let net = bench.database.create_net(view, "intended")?;
        for name in ["IN", "OUT", "VDD"].into_iter().chain(more) {
            bench.database.create_port(view, name, net, PortDirection::InOut)?;
        }
        let extraction = bench.extract(view)?;
        assert_eq!(extraction.findings(), []);
        assert_eq!(matched(&extraction, &grounded_netlist("", "gnd", "0")), !with_port);
        assert_eq!(matched(&extraction, &grounded_netlist("gnd", "gnd", "0")), with_port);
    }
    Ok(())
}

/// The nets that the transistors of a schematic connect to, by line and position.
fn terminals(netlist: &Netlist) -> Vec<(bool, usize, usize)> {
    let circuit = &netlist.subcircuits[0];
    let devices = (0..circuit.devices.len()).flat_map(|at| (0..4).map(move |terminal| (true, at, terminal)));
    devices.chain((0..circuit.instances.len()).flat_map(|at| (0..4).map(move |terminal| (false, at, terminal)))).collect()
}

#[test]
fn one_change_of_the_schematic_never_matches() -> Result<()> {
    for (drawing, text) in [(inverter(), inverter_netlist('X')), (nand2(), NAND2.to_owned())] {
        let extraction = drawing.extract()?;
        let matches = |schematic: &Netlist| {
            let report = compare_layout(&extraction, Source { netlist: schematic, top: &schematic.subcircuits[0].name }, &CompareOptions::default());
            report.map(|report| {
                names_lead_back(&extraction, &report);
                report.matched()
            })
        };
        let schematic = netlist(&text);
        assert!(matches(&schematic)?);
        let circuit = &schematic.subcircuits[0];
        let used = circuit.devices.iter().flat_map(|device| &device.terminals).chain(circuit.instances.iter().flat_map(|line| &line.connections));
        let nets: std::collections::BTreeSet<String> = used.cloned().chain(["elsewhere".to_owned()]).collect();
        let mut count = 0;
        for (is_device, line, terminal) in terminals(&schematic) {
            for net in &nets {
                let mut changed = schematic.clone();
                let circuit = &mut changed.subcircuits[0];
                let place =
                    if is_device { &mut circuit.devices[line].terminals[terminal] } else { &mut circuit.instances[line].connections[terminal] };
                if place == net {
                    continue;
                }
                place.clone_from(net);
                assert!(!matches(&changed)?, "{changed:?}");
                count += 1;
            }
        }
        assert_eq!(count, terminals(&schematic).len() * (nets.len() - 1));
        // One grid step in a size, another model, a parameter more, a device less and one more.
        for (from, to) in [
            ("0.3u", "0.305u"),
            ("0.24u", "0.235u"),
            ("L=0.1u", "L=0.105u"),
            ("l=150n", "l=145n"),
            ("w=240n", "w=245n"),
            ("NMOS_CORE_MODEL", "nmos_core"),
            ("nmos_core_model", "other"),
            ("w=300n", "w=300n m=2"),
            ("w=300n", "w=300n nf=1"),
            (".ends", "MX elsewhere elsewhere elsewhere elsewhere nmos_core_model w=240n l=100n\n.ends"),
        ] {
            if let Some((before, after)) = text.split_once(from) {
                assert!(!matches(&netlist(&format!("{before}{to}{after}")))?, "{from} {to}");
            }
        }
        let without: String =
            text.lines().filter(|line| !line.starts_with("MN") && !line.starts_with("MB")).map(|line| format!("{line}\n")).collect();
        assert!(!matches(&netlist(&without))?);
    }
    Ok(())
}

#[test]
fn one_change_of_the_layout_never_matches() -> Result<()> {
    let schematic = inverter_netlist('X');
    let inverter = inverter();
    let run = |drawing: &Drawing| {
        let extraction = drawing.extract()?;
        let report = compared(&extraction, &schematic, &CompareOptions::default())?;
        names_lead_back(&extraction, &report);
        assert_eq!(matches!(report.verdict, Verdict::Incomplete { .. }), !extraction.is_complete());
        Ok::<_, Refusal>((report.matched(), problems(&extraction)))
    };
    assert_eq!(run(&inverter)?, (true, vec![]));

    // Every contact and every wire in turn. All of them are needed.
    let removable = inverter.shapes.iter().filter(|(layer, _)| [CONTACT, METAL1].contains(layer));
    let mut count = 0;
    for &(layer, area) in removable.filter(|(_, area)| *area != rect(240, 290, 1060, 330)) {
        assert!(!run(&inverter.without(layer, area))?.0, "{layer:?} {area:?}");
        count += 1;
    }
    assert_eq!(count, 13);
    // The taps, with their contacts left hanging or taken away as well.
    for (area, cut, body) in [(rect(500, 50, 600, 150), (550, 60), 0), (rect(500, 650, 600, 750), (550, 710), 1)] {
        let (matched, found) = run(&inverter.without(ACTIVE, area))?;
        assert_eq!((matched, found), (false, vec![Problem::BodyWithoutTap { body }, Problem::DanglingCut]));
        let (matched, found) = run(&inverter.without(ACTIVE, area).without(CONTACT, cuts(&[cut])[0].1))?;
        assert_eq!((matched, found), (false, vec![Problem::BodyWithoutTap { body }]));
    }
    // Both sizes of both transistors, by one grid step.
    let (gate, active) = (rect(100, -20, 200, 600), rect(0, 0, 300, 240));
    let (upper_gate, upper_active) = (rect(100, 580, 250, 920), rect(0, 600, 350, 900));
    for (layer, from, to) in [
        (GATE, gate, rect(100, -20, 205, 600)),
        (GATE, gate, rect(95, -20, 200, 600)),
        (ACTIVE, active, rect(0, 0, 300, 245)),
        (ACTIVE, active, rect(0, 5, 300, 240)),
        (GATE, upper_gate, rect(100, 580, 255, 920)),
        (ACTIVE, upper_active, rect(0, 600, 350, 905)),
    ] {
        let (matched, found) = run(&inverter.without(layer, from).with(layer, to))?;
        assert_eq!((matched, found), (false, vec![]), "{to:?}");
    }
    // Two labels exchanged, each pair in turn.
    for (first, second) in (0..4).flat_map(|first| (first + 1..4).map(move |second| (first, second))) {
        let mut changed = inverter.clone();
        (changed.labels[first].2, changed.labels[second].2) = (changed.labels[second].2, changed.labels[first].2);
        assert_eq!(run(&changed)?, (false, vec![]), "{first} {second}");
    }
    // A label taken away, and one more.
    for at in 0..4 {
        let mut changed = inverter.clone();
        changed.labels.remove(at);
        assert!(!run(&changed)?.0);
    }
    // The marker of the PMOS, without which it is another device, a marker on the NMOS, and the implants exchanged.
    let marker = rect(-30, 570, 380, 930);
    assert_eq!(run(&inverter.without(LOW_VT, marker))?, (false, vec![]));
    assert_eq!(run(&inverter.with(LOW_VT, rect(-30, -30, 330, 270)))?.1, [Problem::NoSuchDevice { covers: vec![NPLUS, LOW_VT] }]);
    let swapped = inverter.without(NPLUS, rect(-30, -30, 330, 270)).with(PPLUS, rect(-30, -30, 330, 270));
    assert_eq!(run(&swapped)?.1, [Problem::NoSuchDevice { covers: vec![PPLUS] }]);
    // A wire that joins the output with the supply.
    let (matched, found) = run(&inverter.with(METAL1, rect(240, 860, 300, 1010)))?;
    assert_eq!((matched, &found[0]), (false, &Problem::Short { net: 1, names: vec!["OUT".into(), "VDD".into()] }));
    Ok(())
}

/// A row of inverters, each output on the next input.
#[test]
fn a_chain_of_fifty_placed_inverters_matches() -> Result<()> {
    const COUNT: i64 = 50;
    let inverter = inverter();
    let chain = |count: i64, split: bool| {
        let mut bench = Bench::new()?;
        let (cell, view) = bench.cell("inverter")?;
        bench.draw(view, &inverter.shapes)?;
        // The input of each comes from the metal of the one before.
        bench.draw(view, &cuts(&[(140, 300)]))?;
        bench.draw(view, &[(METAL1, rect(130, 290, 170, 330))])?;
        bench.label(view, METAL1, p(270, 450), "inside")?;
        let (_, top) = bench.cell("chain")?;
        let at = |x| Transform { offset: p(x, 0), ..Transform::default() };
        let row = |columns: i64| ArraySpec { columns: columns as u32, rows: 1, column_pitch: p(900, 0), row_pitch: p(0, 0) };
        let first = if split { 20 } else { count };
        bench.database.place_array_instance(top, cell, "first", at(0), row(first))?;
        if split {
            bench.database.place_array_instance(top, cell, "rest", at(900 * first), row(count - first))?;
        }
        for (layer, at, text) in [RAILS[0], RAILS[1], (GATE, p(150, 400), "IN"), (METAL1, p(900 * count - 900 + 270, 450), "OUT")] {
            bench.label(top, layer, at, text)?;
        }
        bench.extract(top)
    };
    let stage = "m\n.subckt inv a y vdd vss\nXP y a vdd vdd pmos_low_vt w=300n l=150n\nMN y a vss vss nmos_core_model w=240n l=100n\n.ends\n";
    let schematic = |count: i64| {
        let net = |at| {
            if at == 0 {
                "in".to_owned()
            } else if at == count {
                "out".to_owned()
            } else {
                format!("n{at}")
            }
        };
        let stages: String = (0..count).rev().map(|at| format!("X{at} {} {} vdd vss inv\n", net(at), net(at + 1))).collect();
        netlist(&format!("{stage}.subckt chain in out vdd vss\n{stages}.ends\n"))
    };
    let one = chain(COUNT, false)?;
    assert_eq!((one.findings(), one.devices().len(), one.bodies().len()), (&[][..], 100, 2));
    assert_eq!((one.bodies()[0].taps, one.bodies()[1].taps), (50, 50));
    let matches = |extraction: &Extraction, schematic: &Netlist| {
        compare_layout(extraction, Source { netlist: schematic, top: "chain" }, &CompareOptions::default()).map(|report| report.matched())
    };
    let fitting = schematic(COUNT);
    assert!(matches(&one, &fitting)?);
    let two = chain(COUNT, true)?;
    assert_eq!((two.devices(), two.partial_netlist()), (one.devices(), one.partial_netlist()));
    assert!(!matches(&one, &schematic(COUNT - 1))?);
    assert!(!matches(&chain(COUNT - 1, false)?, &fitting)?);
    // One stage of the fifty that takes its input from two stages back.
    let mut changed = fitting.clone();
    let stages = &mut changed.subcircuits[1].instances;
    let line = stages.iter_mut().find(|line| line.name == "X25").unwrap();
    line.connections[0] = "n23".into();
    assert!(!matches(&one, &changed)?);
    Ok(())
}

/// The netlist of a drawn schematic, with the devices of the package.
fn drawn_schematic(technology: &Technology) -> Result<Netlist> {
    let mut database = Database::new()?;
    let library = database.create_library("lib")?;
    let pins = ["d", "g", "s", "b"];
    let at = |pin: usize| p(200 * pin as Coord, 0);
    let mut masters = Vec::new();
    for device in &technology.devices[..2] {
        let cell = database.create_cell(library, &device.name)?;
        let view = database.add_view(cell, ViewKind::Symbol)?;
        for (pin, name) in pins.into_iter().enumerate() {
            let (layer, geometry) = Item::Pin { at: at(pin), name: name.into() }.to_shape()?;
            database.insert_shape(view, layer, geometry)?;
            let net = database.create_net(view, name)?;
            database.create_port(view, name, net, PortDirection::InOut)?;
        }
        masters.push(cell);
    }
    let cell = database.create_cell(library, "inv")?;
    let view = database.add_view(cell, ViewKind::Schematic)?;
    for name in ["IN", "OUT", "VDD", "VSS"] {
        let net = database.create_net(view, name)?;
        database.create_port(view, name, net, PortDirection::InOut)?;
    }
    for (row, master, sizes, nets) in [
        (0, masters[0], [("w", "240n"), ("l", "0.1u")], ["OUT", "IN", "VSS", "VSS"]),
        (1000, masters[1], [("w", "0.3u"), ("l", "150n")], ["OUT", "IN", "VDD", "VDD"]),
    ] {
        let offset = p(0, row);
        let instance = database.place_instance(view, master, &format!("T{row}"), Transform { offset, ..Transform::default() })?;
        for (name, value) in sizes {
            database.set_parameter(view, instance, name, value)?;
        }
        for (pin, name) in nets.into_iter().enumerate() {
            let (layer, geometry) = Item::Label { at: p(at(pin).x, row), name: name.into() }.to_shape()?;
            database.insert_shape(view, layer, geometry)?;
        }
    }
    generate_symbol(&database, cell)?;
    let device = |device: &siliconcraft_pdk::DeviceDef| Device {
        cell: device.name.clone(),
        line: match device.spice_definition {
            SpiceDefinition::Model => DeviceLine::Element { element: Element::M, model: Some(device.spice_model.clone()), value: None },
            SpiceDefinition::Subcircuit => DeviceLine::Subcircuit { name: device.spice_model.clone() },
        },
        terminals: pins.map(str::to_owned).to_vec(),
        parameters: device.parameters.iter().map(|name| DeviceParameter { name: name.clone(), required: false }).collect(),
    };
    to_netlist(&database, cell, &technology.devices[..2].iter().map(device).collect::<Vec<_>>())
}

#[test]
fn a_drawn_schematic_and_a_drawn_layout_match() -> Result<()> {
    let schematic = drawn_schematic(&documented())?;
    let extraction = inverter().extract()?;
    let options = CompareOptions::default();
    assert!(compare_layout(&extraction, Source { netlist: &schematic, top: "inv" }, &options)?.matched());
    let short = inverter().without(GATE, rect(100, 580, 250, 920)).with(GATE, rect(100, 580, 245, 920)).extract()?;
    assert!(!compare_layout(&short, Source { netlist: &schematic, top: "inv" }, &options)?.matched());
    Ok(())
}

#[test]
fn a_finding_makes_every_verdict_incomplete() -> Result<()> {
    let base = Drawing { shapes: NMOS.to_vec(), labels: NMOS_LABELS.to_vec() };
    // A bent gate beside the transistor. The schematic has both, so the device that seems to be missing is there.
    let bent = [
        (ACTIVE, rect(1000, 0, 1300, 240)),
        (GATE, rect(1100, -20, 1200, 120)),
        (GATE, rect(1150, 100, 1250, 260)),
        (NPLUS, rect(970, -30, 1330, 270)),
    ];
    let both = Drawing { shapes: base.shapes.iter().copied().chain(bent).collect(), ..base.clone() };
    let extraction = both.extract()?;
    assert_eq!(problems(&extraction), [Problem::ChannelNotRectangle]);
    let schematic = NMOS_NETLIST.replace(".ends", "M2 x G y B nmos_core_model w=240n l=100n\n.ends");
    let report = compared(&extraction, &schematic, &CompareOptions::default())?;
    let Verdict::Incomplete { findings: 1, found } = &report.verdict else { panic!("{:?}", report.verdict) };
    let Verdict::Mismatched { mismatches, .. } = &**found else { panic!("{found:?}") };
    assert!(mismatches.iter().any(|mismatch| matches!(mismatch, Mismatch::Devices { side: Side::Schematic, .. })), "{mismatches:?}");
    assert!(!report.matched());
    // Neither does a schematic without the second match.
    let report = compared(&extraction, NMOS_NETLIST, &CompareOptions::default())?;
    let Verdict::Incomplete { findings: 1, found } = &report.verdict else { panic!("{:?}", report.verdict) };
    assert!(matches!(**found, Verdict::Matched(_)));
    assert!(!report.matched());
    names_lead_back(&extraction, &report);

    // The comparison of two netlists has no such verdict and no scope.
    let schematic = netlist(NMOS_NETLIST);
    let plain = |top| Source { netlist: extraction.partial_netlist(), top };
    let report = compare(plain(extraction.top()), Source { netlist: &schematic, top: "s" }, &CompareOptions::default())?;
    assert!(report.matched() && report.layout.is_none() && report.provenance.is_none());
    Ok(())
}

#[test]
fn a_report_names_the_revision_and_refuses_another() -> Result<()> {
    let extraction = base()?;
    let report = compared(&extraction, NMOS_NETLIST, &CompareOptions::default())?;
    let made_from = |provenance: &siliconcraft_database::Provenance| (provenance.revision, provenance.pdk.clone());
    assert_eq!(report.provenance.as_ref().map(made_from), Some(made_from(extraction.provenance())));
    let mut design = report.options.design.clone().unwrap();
    let options = |design: &crate::DesignRevision| CompareOptions { design: Some(design.clone()), ..CompareOptions::default() };
    assert!(compared(&extraction, NMOS_NETLIST, &options(&design))?.matched());
    design.revision.0 += 1;
    let text = refusal(compared(&extraction, NMOS_NETLIST, &options(&design)));
    assert!(text.contains(&format!("the options name revision {}", design.revision.0)), "{text}");
    design.revision.0 -= 1;
    design.pdk.version.push('x');
    assert!(refusal(compared(&extraction, NMOS_NETLIST, &options(&design))).contains("but the layout was extracted from"));
    Ok(())
}

#[test]
fn four_fingers_are_a_multiplier_or_a_width_only_when_asked() -> Result<()> {
    // Four fingers of 300 by 100 on one piece of active. The drains and the sources are named.
    let mut drawing =
        Drawing { shapes: vec![(ACTIVE, rect(0, 0, 900, 300)), (NPLUS, rect(-30, -30, 930, 330)), NMOS[3], NMOS[4]], labels: vec![NMOS_LABELS[3]] };
    drawing.shapes.push((METAL1, rect(0, 40, 900, 60)));
    drawing.shapes.push((METAL1, rect(0, 240, 900, 260)));
    drawing.shapes.push((GATE, rect(100, 320, 800, 360)));
    for finger in 0..4 {
        drawing.shapes.push((GATE, rect(100 + 200 * finger, -20, 200 + 200 * finger, 340)));
    }
    drawing.shapes.extend(cuts(&[(40, 40), (440, 40), (840, 40), (240, 240), (640, 240)]));
    drawing.labels.extend([(METAL1, p(450, 50), "S"), (METAL1, p(450, 250), "D"), (GATE, p(450, 340), "G")]);
    let extraction = drawing.extract()?;
    assert_eq!((extraction.findings(), extraction.devices().len()), (&[][..], 4));
    use ParallelTransistors::{AddMultipliers, AddWidths, Keep};
    let ignored = |parameter: &str| vec![ParameterRule { element: 'M', parameter: parameter.into(), check: Check::Ignored }];
    for (device, rules, matching) in [
        ("w=300n l=100n m=4", vec![], vec![AddMultipliers, AddWidths]),
        ("w=1.2u l=100n", vec![], vec![AddWidths]),
        ("w=1.2u l=100n nf=4", vec![], vec![]),
        ("w=1.2u l=100n nf=4", ignored("nf"), vec![AddWidths]),
        ("w=1.2u l=100n nf=3", ignored("nf"), vec![AddWidths]),
        ("w=1.5u l=100n", vec![], vec![]),
        ("w=300n l=100n m=5", vec![], vec![]),
    ] {
        for parallel_transistors in [Keep, AddMultipliers, AddWidths] {
            let reduction = Reduction { parallel_transistors, ..Reduction::default() };
            let options = CompareOptions { reduction, parameters: rules.clone(), ..CompareOptions::default() };
            let report = compared(&extraction, &format!("t\n.subckt s D G S B\nM1 D G S B nmos_core_model {device}\n.ends\n"), &options)?;
            assert_eq!(report.matched(), matching.contains(&parallel_transistors), "{device} {parallel_transistors:?}: {:?}", report.verdict);
            assert_eq!((&report.options.parameters, report.options.reduction), (&rules, reduction));
            assert_eq!(report.layout_merges.is_empty(), parallel_transistors == Keep);
        }
    }
    Ok(())
}

/// The caller names no parameter for that, because the technology does.
#[test]
fn a_technology_says_which_parameter_counts_the_fingers_in_a_width() -> Result<()> {
    let mut technology = documented();
    technology.devices[0].parameters.push("nf".into());
    technology.devices[0].finger_count = Some("nf".into());
    let (bench, view) = drawn(technology, &NMOS, &NMOS_LABELS)?;
    let extraction = bench.extract(view)?;
    assert_eq!(extraction.scope().not_given, [("nmos_core".to_owned(), vec!["m".to_owned()])]);
    for (device, matching) in [("w=240n l=100n nf=1", true), ("w=240n l=100n nf=2", false), ("w=480n l=100n nf=2", false)] {
        let report =
            compared(&extraction, &format!("t\n.subckt s D G S B\nM1 D G S B nmos_core_model {device}\n.ends\n"), &CompareOptions::default())?;
        assert_eq!((report.matched(), report.fingers.len()), (matching, usize::from(!matching)), "{device}: {:?}", report.verdict);
    }
    Ok(())
}

#[test]
fn devices_of_one_model_are_listed_because_the_netlist_cannot_tell_them_apart() -> Result<()> {
    let mut technology = documented();
    let mut thick = technology.devices[0].clone();
    thick.name = "nmos_low_vt".into();
    // SPICE reads this as the same model.
    thick.spice_model = "NMOS_core_model".into();
    thick.layout.as_mut().unwrap().markers.push(LOW_VT);
    technology.devices.push(thick);
    // Only the wrong one is drawn. The netlist is the same, so the match needs the list.
    let shapes = nmos_with(&[], &[(LOW_VT, rect(-30, -30, 330, 270))]);
    let (bench, view) = drawn(technology, &shapes, &NMOS_LABELS)?;
    let extraction = bench.extract(view)?;
    let report = compared(&extraction, NMOS_NETLIST, &CompareOptions::default())?;
    assert!(report.matched());
    assert_eq!(extraction.devices()[0].device, "nmos_low_vt");
    let shared = vec![("nmos_core_model".to_owned(), vec!["nmos_core".to_owned(), "nmos_low_vt".to_owned()])];
    assert_eq!(report.layout.unwrap().shared_models, shared);
    Ok(())
}

/// A library can define its resistors as subcircuits too, even with four terminals.
#[test]
fn only_transistors_of_the_library_are_compared_as_transistors() -> Result<()> {
    let mut technology = documented();
    let resistor = technology.devices.iter_mut().find(|device| device.kind == DeviceKind::Resistor).unwrap();
    resistor.spice_definition = SpiceDefinition::Subcircuit;
    resistor.spice_model = "rpoly".into();
    let (bench, view) = drawn(technology, &NMOS, &NMOS_LABELS)?;
    let extraction = bench.extract(view)?;
    assert!(matched(&extraction, NMOS_NETLIST));
    let text = refusal(compared(&extraction, &NMOS_NETLIST.replace(".ends", "XR D G S B rpoly\n.ends"), &CompareOptions::default()));
    assert!(text.contains("rpoly") && text.contains("is not defined"), "{text}");
    Ok(())
}
