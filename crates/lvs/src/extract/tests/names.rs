//! Names of nets, ports, devices and the circuit.

use std::collections::{BTreeMap, BTreeSet};

use proptest::prelude::*;
use siliconcraft_database::PortDirection;

use super::*;

/// Six separate pieces of metal, of which the first has the lowest net number.
fn wires(labels: &[(usize, &str)]) -> Result<(Bench, ViewId)> {
    let shapes: Vec<_> = (0..6).map(|index| (METAL1, rect(100 * index, 0, 100 * index + 50, 50))).collect();
    let labels: Vec<_> = labels.iter().map(|&(wire, text)| (METAL1, p(100 * wire as Coord + 25, 25), text)).collect();
    drawn(documented(), &shapes, &labels)
}

fn names(extraction: &Extraction) -> Vec<&str> {
    (0..extraction.connectivity().nets().len()).filter_map(|net| extraction.net_name(net)).collect()
}

fn ports(extraction: &Extraction) -> &[String] {
    &extraction.partial_netlist().subcircuits[0].ports
}

fn anchor(wire: usize) -> Place {
    let at = p(100 * wire as Coord + 25, 25);
    Place { layer: METAL1, area: Rect { min: at, max: at } }
}

#[test]
fn labels_name_nets_without_regard_to_case_and_never_join_them() -> Result<()> {
    // Two spellings on one net are one name.
    let (bench, view) = wires(&[(0, "vdd"), (0, "VDD"), (2, "out")])?;
    let extraction = bench.extract(view)?;
    assert_eq!(extraction.findings(), []);
    assert_eq!(names(&extraction), ["VDD", "_net1", "out", "_net3", "_net4", "_net5"]);
    assert_eq!(ports(&extraction), ["VDD", "out"]);
    assert_eq!(extraction.connectivity().shorts()?, []);

    // The same two on two nets are one name on two nets. The lower one keeps it.
    let (bench, view) = wires(&[(0, "Vdd"), (3, "VDD")])?;
    let extraction = bench.extract(view)?;
    let expected = Finding { problem: Problem::NameOnSeveralNets { name: "VDD".into(), nets: vec![0, 3] }, places: vec![anchor(0), anchor(3)] };
    assert_eq!(extraction.findings(), [expected]);
    assert_eq!(names(&extraction), ["Vdd", "_net1", "_net2", "_net3", "_net4", "_net5"]);
    assert_eq!((ports(&extraction), extraction.net("vDd")), (&["Vdd".to_owned()][..], Some(NetPlace::Conductors(0))));
    assert_eq!(extraction.connectivity().opens()?, [siliconcraft_connectivity::Open { name: "VDD".into(), nets: vec![0, 3] }]);

    // Two names on one net.
    let (bench, view) = wires(&[(1, "b"), (1, "A"), (1, "a"), (4, "b")])?;
    let extraction = bench.extract(view)?;
    assert_eq!(
        extraction.findings(),
        [
            Finding { problem: Problem::Short { net: 1, names: vec!["A".into(), "b".into()] }, places: vec![anchor(1), anchor(1)] },
            Finding { problem: Problem::NameOnSeveralNets { name: "b".into(), nets: vec![1, 4] }, places: vec![anchor(1), anchor(4)] },
        ]
    );
    assert_eq!(names(&extraction), ["_net0", "A", "_net2", "_net3", "_net4", "_net5"]);
    Ok(())
}

/// The ground has two names. On one net they are no short, and on two nets they do not join them.
#[test]
fn the_labels_0_and_gnd_are_one_name() -> Result<()> {
    let (bench, view) = wires(&[(0, "0"), (0, "gnd"), (0, "GND"), (2, "gnd!"), (3, "x.gnd")])?;
    let extraction = bench.extract(view)?;
    assert_eq!(extraction.findings(), []);
    // Of the two, gnd can be a port.
    assert_eq!(names(&extraction)[..4], ["GND", "_net1", "gnd!", "x.gnd"]);
    assert_eq!(ports(&extraction), ["GND", "gnd!", "x.gnd"]);
    for name in ["0", "gnd", "Gnd"] {
        assert_eq!(extraction.net(name), Some(NetPlace::Conductors(0)));
    }

    // An open names both labels and the nets, whichever comes first.
    for (first, second, names_found) in [("gnd", "0", ["0", "gnd"]), ("0", "GND", ["0", "GND"])] {
        let (bench, view) = wires(&[(1, first), (4, second)])?;
        let extraction = bench.extract(view)?;
        let problem = Problem::GroundOnSeveralNets { names: names_found.map(str::to_owned).to_vec(), nets: vec![1, 4] };
        assert_eq!(extraction.findings(), [Finding { problem, places: vec![anchor(1), anchor(4)] }]);
        assert_eq!(names(&extraction), ["_net0", first, "_net2", "_net3", "_net4", "_net5"]);
        assert_eq!((extraction.net("0"), extraction.net("gnd")), (Some(NetPlace::Conductors(1)), Some(NetPlace::Conductors(1))));
    }
    let (bench, view) = wires(&[(1, "gnd"), (4, "GND")])?;
    assert_eq!(problems(&bench.extract(view)?), [Problem::NameOnSeveralNets { name: "GND".into(), nets: vec![1, 4] }]);

    // A port gnd of the view is on the net labelled 0, and gives it the name that a port can have.
    let (mut bench, view) = wires(&[(0, "A"), (2, "0")])?;
    let net = bench.database.create_net(view, "intended")?;
    for name in ["0", "gnd", "GND", "A"] {
        bench.database.create_port(view, name, net, PortDirection::InOut)?;
    }
    let extraction = bench.extract(view)?;
    assert_eq!(problems(&extraction), [Problem::UnusableName { name: "0".into() }, Problem::UnusableName { name: "GND".into() }]);
    assert_eq!((ports(&extraction), names(&extraction)[2]), (&["gnd".to_owned(), "A".to_owned()][..], "gnd"));
    write(extraction.partial_netlist(), Dialect::Ngspice)?;
    Ok(())
}

#[test]
fn generated_names_give_way_to_labels() -> Result<()> {
    let (bench, view) = wires(&[(0, "_NET3"), (1, "_net3_"), (2, "_Substrate"), (4, "0")])?;
    let extraction = bench.extract(view)?;
    assert_eq!(extraction.findings(), []);
    assert_eq!(names(&extraction), ["_NET3", "_net3_", "_Substrate", "_net3__", "0", "_net5"]);
    assert_eq!(extraction.bodies()[0].net, "_substrate_");
    // The net 0 is ground, which is never a port.
    assert_eq!(ports(&extraction), ["_NET3", "_Substrate", "_net3_"]);
    for (net, name) in names(&extraction).into_iter().enumerate() {
        assert_eq!(extraction.net(&name.to_ascii_uppercase()), Some(NetPlace::Conductors(net)));
    }
    assert_eq!(extraction.net("_SUBSTRATE_"), Some(NetPlace::Body(0)));
    write(extraction.netlist()?, Dialect::Spice3)?;
    Ok(())
}

#[test]
fn names_that_a_netlist_cannot_hold_are_reported() -> Result<()> {
    let (bench, view) = wires(&[(0, "a b"), (1, "x,y"), (1, "ok"), (2, "n\u{e9}t")])?;
    let extraction = bench.extract(view)?;
    let unusable = |name: &str, wire| Finding { problem: Problem::UnusableName { name: name.into() }, places: vec![anchor(wire)] };
    assert_eq!(extraction.findings(), [unusable("a b", 0), unusable("x,y", 1), unusable("n\u{e9}t", 2)]);
    assert_eq!(names(&extraction)[..3], ["_net0", "ok", "_net2"]);
    write(extraction.partial_netlist(), Dialect::Ngspice)?;
    Ok(())
}

#[test]
fn ports_of_the_view_are_the_ports_and_need_a_label() -> Result<()> {
    let (mut bench, view) = wires(&[(0, "IN"), (1, "OUT"), (2, "MID"), (3, "vdd")])?;
    assert_eq!(ports(&bench.extract(view)?), ["IN", "MID", "OUT", "vdd"]);
    let net = bench.database.create_net(view, "intended")?;
    for name in ["VDD", "OUT", "IN"] {
        bench.database.create_port(view, name, net, PortDirection::InOut)?;
    }
    let extraction = bench.extract(view)?;
    assert_eq!((extraction.findings(), extraction.scope().ports), (&[][..], PortSource::ViewPorts));
    assert_eq!(ports(&extraction), ["vdd", "OUT", "IN"], "in stored order, spelled as the net is");

    // One without a label, two that differ in case only, ground, and one that is no name.
    for name in ["EN", "out", "0", "a b"] {
        bench.database.create_port(view, name, net, PortDirection::Input)?;
    }
    let extraction = bench.extract(view)?;
    let expected = [
        Problem::PortWithoutNet { name: "EN".into() },
        Problem::UnusableName { name: "out".into() },
        Problem::UnusableName { name: "0".into() },
        Problem::UnusableName { name: "a b".into() },
    ];
    assert_eq!(problems(&extraction), expected);
    assert!(extraction.findings().iter().all(|finding| finding.places.is_empty()));
    assert_eq!(ports(&extraction), ["vdd", "OUT", "IN", "EN"]);
    write(extraction.partial_netlist(), Dialect::Ngspice)?;
    Ok(())
}

#[test]
fn two_ports_on_one_shorted_net_stay_two_ports() -> Result<()> {
    let (mut bench, view) = wires(&[(0, "A"), (0, "B")])?;
    let net = bench.database.create_net(view, "intended")?;
    for name in ["B", "A"] {
        bench.database.create_port(view, name, net, PortDirection::InOut)?;
    }
    let extraction = bench.extract(view)?;
    assert_eq!(problems(&extraction), [Problem::Short { net: 0, names: vec!["A".into(), "B".into()] }]);
    assert_eq!((ports(&extraction), extraction.net("B")), (&["B".to_owned(), "A".to_owned()][..], None));
    Ok(())
}

#[test]
fn labels_that_name_nothing_are_told_apart() -> Result<()> {
    let (mut bench, view) = wires(&[(0, "A")])?;
    declare(&mut bench.technology, TEXT, false);
    bench.label(view, METAL1, p(75, 25), "gap")?;
    bench.label(view, TEXT, p(25, 25), "text")?;
    bench.draw(view, &[(METAL1, rect(50, 50, 80, 80))])?;
    bench.label(view, METAL1, p(50, 50), "corner")?;
    let (cell, inner) = bench.cell("inner")?;
    bench.draw(inner, &[(METAL1, rect(0, 1000, 50, 1050))])?;
    bench.label(inner, METAL1, p(25, 1025), "B")?;
    bench.label(inner, METAL1, p(999, 1025), "nowhere")?;
    bench.database.place_instance(view, cell, "inner", Transform::default())?;
    let extraction = bench.extract(view)?;
    let loose = |text: &str, x, y| Finding {
        problem: Problem::LooseLabel { text: text.into(), conductor: None },
        places: vec![Place { layer: METAL1, area: rect(x, y, x, y) }],
    };
    assert_eq!(extraction.findings(), [loose("gap", 75, 25), loose("corner", 50, 50)]);
    assert_eq!((extraction.scope().labels_not_read, ports(&extraction)), (1, &["A".to_owned()][..]));
    assert_eq!(extraction.net("B"), None, "a label inside a placed cell is local to it");
    Ok(())
}

#[test]
fn the_circuit_is_named_after_its_cell_if_that_can_be() -> Result<()> {
    let mut technology = documented();
    let resistor = technology.devices.iter_mut().find(|device| device.kind == DeviceKind::Resistor).unwrap();
    resistor.kind = DeviceKind::Nmos;
    resistor.spice_definition = SpiceDefinition::Subcircuit;
    resistor.spice_model = "Layout_Cell".into();
    let mut bench = Bench::on(technology)?;
    for (cell, top) in [("inv", "inv"), ("inv x4", "layout_cell_"), ("PMOS_low_vt", "layout_cell_"), ("nmos_core_model", "nmos_core_model")] {
        let (_, view) = bench.cell(cell)?;
        let extraction = bench.extract(view)?;
        assert_eq!((extraction.top(), extraction.cell()), (top, cell));
        assert_eq!(extraction.netlist()?.subcircuits[0].name, top);
    }
    Ok(())
}

#[test]
fn rectangles_without_area_and_stray_cuts_have_their_place_in_top_coordinates() -> Result<()> {
    let mut bench = Bench::new()?;
    let (cell, inner) = bench.cell("inner")?;
    bench.draw(inner, &[(METAL1, rect(10, 20, 10, 40)), (CONTACT, rect(0, 0, 5, 7)), (NPLUS, rect(3, 3, 3, 9))])?;
    let (_, view) = bench.cell("top")?;
    let turned = Transform { rotation: Rotation::R90, offset: p(1000, 0), ..Transform::default() };
    let array = ArraySpec { columns: 2, rows: 2, column_pitch: p(0, 500), row_pitch: p(3000, 7000) };
    bench.database.place_array_instance(view, cell, "inner", turned, array)?;
    let found = bench.extract(view)?;
    let at = |problem: &Problem, layer, area| Finding { problem: problem.clone(), places: vec![Place { layer, area }] };
    assert_eq!(
        found.findings(),
        [
            at(&Problem::DanglingCut, CONTACT, rect(993, 0, 1000, 5)),
            at(&Problem::DanglingCut, CONTACT, rect(3993, 7000, 4000, 7005)),
            at(&Problem::DanglingCut, CONTACT, rect(993, 500, 1000, 505)),
            at(&Problem::DanglingCut, CONTACT, rect(3993, 7500, 4000, 7505)),
            at(&Problem::WithoutArea, METAL1, rect(960, 10, 980, 10)),
            at(&Problem::WithoutArea, METAL1, rect(3960, 7010, 3980, 7010)),
            at(&Problem::WithoutArea, METAL1, rect(960, 510, 980, 510)),
            at(&Problem::WithoutArea, METAL1, rect(3960, 7510, 3980, 7510)),
        ]
    );
    Ok(())
}

/// The one name that these labels give, whichever way they write it.
fn name_of(text: &str) -> &str {
    match text {
        "0" | "gnd" | "GND" => "the ground",
        "VDD" => "vdd",
        _ => text,
    }
}

/// The squares that connect over their sides, with one number for each piece.
fn pieces(squares: &BTreeSet<(Coord, Coord)>) -> BTreeMap<(Coord, Coord), usize> {
    let mut pieces = BTreeMap::new();
    for (number, &first) in squares.iter().enumerate() {
        let mut pending = vec![first];
        while let Some((x, y)) = pending.pop() {
            if squares.contains(&(x, y)) && !pieces.contains_key(&(x, y)) {
                pieces.insert((x, y), number);
                pending.extend([(x - 1, y), (x + 1, y), (x, y - 1), (x, y + 1)]);
            }
        }
    }
    pieces
}

/// The nets with several names, each with those names, and the names on several nets.
type Judged<'a> = (BTreeMap<usize, BTreeSet<&'a str>>, BTreeMap<&'a str, Vec<usize>>);

proptest! {
    #![proptest_config(ProptestConfig::with_cases(1000))]

    /// The nets of a layout and its netlist come from two crates. They agree on what a label joins and what it does
    /// not, and with a model that fills squares and has the names in a table.
    #[test]
    fn nets_and_netlist_judge_every_label_alike(
        metal in prop::collection::vec((0i64..7, 0i64..7, 1i64..5, 1i64..3, any::<bool>()), 1..12),
        labels in prop::collection::vec((0i64..8, 0i64..8, any::<bool>(), prop::sample::select(vec!["gnd", "GND", "0", "vdd", "VDD", "out"])), 0..12),
    ) {
        let metal: Vec<_> = metal.into_iter().map(|(x, y, long, wide, upright)| if upright { (x, y, wide, long) } else { (x, y, long, wide) }).collect();
        let shapes: Vec<_> = metal.iter().map(|&(x, y, w, h)| (METAL1, rect(10 * x, 10 * y, 10 * (x + w), 10 * (y + h)))).collect();
        let drawn_labels: Vec<_> =
            labels.iter().map(|&(x, y, on_metal, text)| (if on_metal { METAL1 } else { METAL1_TEXT }, p(10 * x + 5, 10 * y + 5), text)).collect();
        let (bench, view) = drawn(documented(), &shapes, &drawn_labels)?;
        let nets = siliconcraft_connectivity::extract(&bench.database, view, &bench.technology)?;
        let extraction = bench.extract(view)?;

        let squares = metal.iter().flat_map(|&(x, y, w, h)| (x..x + w).flat_map(move |x| (y..y + h).map(move |y| (x, y)))).collect();
        let pieces = pieces(&squares);
        let mut names: BTreeMap<usize, BTreeSet<&str>> = BTreeMap::new();
        let mut places: BTreeMap<&str, BTreeSet<(Coord, Coord)>> = BTreeMap::new();
        for &(x, y, _, text) in labels.iter().filter(|(x, y, ..)| pieces.contains_key(&(*x, *y))) {
            let net = nets.net_on_square(METAL1, p(10 * x, 10 * y))?;
            names.entry(net.ok_or_else(|| TestCaseError::fail("no net on metal"))?).or_default().insert(name_of(text));
            places.entry(name_of(text)).or_default().insert((x, y));
        }
        let on = |name: &str| names.iter().filter(|(_, names)| names.contains(name)).map(|(net, _)| *net).collect::<Vec<_>>();
        let opens = places.keys().map(|&name| (name, on(name))).filter(|(_, nets)| nets.len() > 1).collect();
        let expected: Judged<'_> = (names.iter().filter(|(_, names)| names.len() > 1).map(|(net, names)| (*net, names.clone())).collect(), opens);

        let one = |names: &[String]| names.iter().map(|name| name_of(name).to_owned()).collect::<BTreeSet<_>>();
        let judged = |(shorts, opens): &Judged<'_>| {
            let shorts: Vec<_> = shorts.iter().map(|(net, names)| (*net, names.iter().map(|&name| name.to_owned()).collect::<BTreeSet<_>>())).collect();
            (shorts, opens.iter().map(|(name, nets)| (BTreeSet::from([(*name).to_owned()]), nets.clone())).collect::<BTreeSet<_>>())
        };
        let shorts: Vec<_> = nets.shorts()?.iter().map(|short| (short.net, one(&short.names))).collect();
        let opens: BTreeSet<_> = nets.opens()?.into_iter().map(|open| (one(&[open.name]), open.nets)).collect();
        prop_assert_eq!((shorts, opens), judged(&expected));

        let (mut shorts, mut opens) = (Vec::new(), BTreeSet::new());
        for problem in problems(&extraction) {
            match problem {
                Problem::Short { net, names } => shorts.push((net, one(&names))),
                Problem::NameOnSeveralNets { name, nets } => prop_assert!(opens.insert((one(&[name]), nets))),
                Problem::GroundOnSeveralNets { names, nets } => prop_assert!(opens.insert((one(&names), nets))),
                Problem::LooseLabel { .. } => {}
                other => prop_assert!(false, "{:?}", other),
            }
        }
        prop_assert_eq!((shorts, opens), judged(&expected));

        // What could have shown a short or an open counts the same names.
        let repeated = places.values().filter(|places| places.len() > 1).count();
        prop_assert_eq!(nets.coverage(), siliconcraft_connectivity::NameCoverage { names: places.len(), repeated });
    }
}
