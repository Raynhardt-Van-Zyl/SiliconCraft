use proptest::prelude::*;
use proptest::sample::{select, subsequence};
use siliconcraft_database::{CellId, ViewId};
use siliconcraft_netlist::{DeviceInstance, Dialect, Netlist, Subcircuit, flatten, flatten_as_drawn, parse};

use super::*;
use crate::testing::{Bench, InOut, MOS, mos, refusal};
use crate::{Device, DeviceLine, to_netlist, to_netlist_with_names};

fn table() -> Vec<Device> {
    let library = Device { cell: "xch".into(), line: DeviceLine::Subcircuit { name: "lib_x".into() }, ..mos("xch") };
    [mos("nch"), mos("pch"), library].map(|device| Device { parameters: Vec::new(), ..device }).into()
}

/// The table for an inverter that sets its sizes.
fn sized() -> Vec<Device> {
    vec![mos("nch"), mos("pch")]
}

fn place(path: &[InstanceId], net: &str) -> SchematicNetPlace {
    SchematicNetPlace { path: path.to_vec(), net: net.into() }
}

#[test]
fn names_lead_down_the_hierarchy_and_back() -> Result<()> {
    let mut bench = Bench::new()?;
    let inverter = bench.inverter()?;
    let (cell, _, [first, second]) = bench.buffer(inverter.cell)?;
    let (netlist, names) = to_netlist_with_names(&bench.db, cell, &sized())?;
    assert_eq!(netlist, to_netlist(&bench.db, cell, &sized())?);
    let expected = [
        ("M.X1.MN", [first, inverter.nmos]),
        ("M.X1.MP", [first, inverter.pmos]),
        ("M.X2.MN", [second, inverter.nmos]),
        ("M.X2.MP", [second, inverter.pmos]),
    ];
    assert_eq!(names.devices_under(&[], 4)?, expected.map(|(_, path)| path.to_vec()));
    assert_eq!(names.devices_under(&[second], 2)?, [expected[2].1, expected[3].1]);
    assert_eq!(names.devices_under(&expected[1].1, 1)?, [expected[1].1]);
    for (name, path) in expected {
        assert_eq!((names.device_name(&path)?.as_str(), names.device_path(name)), (name, Some(path.to_vec())));
        assert_eq!(names.device_path(&name.to_lowercase()), Some(path.to_vec()));
    }
    // At the top of its own cell, a device has the name of its line alone.
    let (_, inside) = to_netlist_with_names(&bench.db, inverter.cell, &sized())?;
    assert_eq!((inside.device_name(&[inverter.nmos])?.as_str(), inside.device_path("mn")), ("MN", Some(vec![inverter.nmos])));
    for name in ["", ".", "MN", "M.X1", "M.X1.", "X.X1.MN", "R.X1.MN", "X1.MN", "M.MN", "M.X3.MN", "M.X1.X1.MN", "M..MN", "X1"] {
        assert_eq!(names.device_path(name), None, "{name:?}");
    }

    // The net between the two is the output of one and the input of the other. It is not the net A of anything else.
    let middle = format!("_n{}_Y", first.0);
    for (path, net, outermost) in [
        (vec![first], "A", place(&[], "IN")),
        (vec![second], "A", place(&[], &middle)),
        (vec![first], "Y", place(&[], &middle)),
        (vec![second], "VSS", place(&[], "VSS")),
        (vec![], "OUT", place(&[], "OUT")),
    ] {
        assert_eq!(names.outermost(&place(&path, net))?, outermost);
        assert_eq!((names.net_name(&place(&path, net))?, names.net_place(&outermost.net.to_uppercase())), (outermost.net.clone(), Some(outermost)));
    }
    assert_eq!((names.net_place("X1.A"), names.net_place("X1"), names.net_place("X3.n")), (None, None, None), "no such names are in a flat netlist");
    Ok(())
}

#[test]
fn a_net_that_only_has_wires_has_a_name_too() -> Result<()> {
    let mut bench = Bench::new()?;
    let inverter = bench.inverter()?;
    let wire = bench.wire(inverter.view, (5000, 5000), (5200, 5000))?;
    let (cell, _, [first, _]) = bench.buffer(inverter.cell)?;
    let (_, names) = to_netlist_with_names(&bench.db, cell, &sized())?;
    let (net, flat) = (format!("_w{}", wire.0), format!("X1._w{}", wire.0));
    assert_eq!((names.net_name(&place(&[first], &net))?, names.net_place(&flat)), (flat.clone(), Some(place(&[first], &net))));
    Ok(())
}

#[test]
fn what_is_not_there_is_refused_with_the_step() -> Result<()> {
    let mut bench = Bench::new()?;
    let inverter = bench.inverter()?;
    let (cell, _, [first, _]) = bench.buffer(inverter.cell)?;
    let (_, names) = to_netlist_with_names(&bench.db, cell, &sized())?;
    let nowhere = InstanceId(9999);
    let missing = |result: Result<Vec<Vec<InstanceId>>>, expected: &str| {
        let reason = refusal(result, WHAT);
        assert!(reason.contains(expected), "{reason}");
    };
    missing(names.devices_under(&[nowhere], 9), "step 1 of the path, instance 9999, is not placed there");
    missing(names.devices_under(&[first, nowhere], 9), "step 2 of the path");
    missing(names.devices_under(&[first, inverter.nmos, nowhere], 9), "is a device, and nothing is inside it");
    assert!(refusal(names.device_name(&[first]), WHAT).contains("ends in a schematic"));
    assert!(refusal(names.device_name(&[]), WHAT).contains("ends in a schematic"));
    for (net, expected) in [
        (place(&[], "A"), "there is no net \"A\""),
        (place(&[first], "a"), "there is no net \"a\""),
        (place(&[first, inverter.nmos], "d"), "ends at a device"),
        (place(&[nowhere], "A"), "is not placed there"),
    ] {
        assert!(refusal(names.outermost(&net), WHAT).contains(expected), "{net:?}");
        assert!(refusal(names.net_name(&net), WHAT).contains(expected), "{net:?}");
    }
    Ok(())
}

/// No drawing gets this far, because its netlist is refused. If one did, its names would follow the wires as a comparison
/// does, and not join a port `gnd` to the ground as a simulator does.
#[test]
fn a_port_called_gnd_is_on_the_net_outside_as_a_comparison_reads_it() -> Result<()> {
    let text = "m\n.subckt cell a gnd\nM1 a a gnd gnd nch\n.ends\n.subckt top in vss GND\nX1 in vss cell\nX2 in gnd cell\n.ends\n";
    let netlist = parse(text, Dialect::Ngspice)?;
    let own = |names: &[&str]| names.iter().map(|&name| name.to_owned()).collect::<Vec<_>>();
    let named = |ports: &[&str]| NamedCell::new(own(ports).into_iter(), own(ports).into_iter());
    let (mut cell, mut top) = (named(&["a", "gnd"]), named(&["in", "vss", "GND"]));
    let [transistor, first, second] = [1, 2, 3].map(InstanceId);
    cell.add_element(transistor, "M1".into(), 'M');
    top.add_circuit(first, "X1".into(), 0, own(&["in", "vss"]));
    top.add_circuit(second, "X2".into(), 0, own(&["in", "GND"]));
    let names = NetlistNames::new(vec![cell, top]);

    let flat = flatten_as_drawn(&netlist, "top")?;
    for (device, placed, outside) in [(&flat.devices[0], first, "vss"), (&flat.devices[1], second, "GND")] {
        assert_eq!(names.device_name(&[placed, transistor])?, device.name);
        assert_eq!(names.outermost(&place(&[placed], "gnd"))?, place(&[], outside));
        assert_eq!((names.net_name(&place(&[placed], "gnd"))?.as_str(), outside), (outside, device.terminals[2].as_str()));
    }
    // The top is found by each name of the ground, and spelled as it is drawn. A port inside has no flat name.
    for name in ["0", "gnd", "GND", "Gnd"] {
        assert_eq!((names.net_place(name), names.net_place(&format!("X1.{name}"))), (Some(place(&[], "GND")), None), "{name}");
    }
    assert!(refusal(names.outermost(&place(&[], "0")), WHAT).contains("there is no net \"0\""), "drawn names are exact");
    Ok(())
}

/// Cells that each place the one before: `each` times, down to a single transistor.
fn tower(levels: usize, each: usize) -> Result<(Bench, CellId, Vec<InstanceId>)> {
    let mut bench = Bench::new()?;
    let mut inner = bench.device("nch", &MOS)?;
    let mut path = Vec::new();
    for level in 0..levels {
        let (cell, view) = bench.schematic(&format!("level{level}"))?;
        for copy in 0..each {
            let instance = bench.place(view, inner, &format!("I{copy}"), 1000 * copy as i64, 0)?;
            if copy == 0 {
                path.push(instance);
            }
        }
        bench.symbol(cell, &[])?;
        inner = cell;
    }
    path.reverse();
    Ok((bench, inner, path))
}

#[test]
fn devices_are_counted_before_they_are_listed() -> Result<()> {
    // The lowest cell has two transistors, and each of the others places the one below it twice.
    let (bench, top, path) = tower(60, 2)?;
    let (_, names) = to_netlist_with_names(&bench.db, top, &table())?;
    let reason = refusal(names.devices_under(&[], 1000), WHAT);
    assert!(reason.contains(&format!("there are {} devices", 1_u64 << 60)) && reason.contains("limit of 1000"), "{reason}");
    assert_eq!(names.devices_under(&path[..57], 8)?.len(), 8);
    assert!(refusal(names.devices_under(&path[..57], 7), WHAT).contains("there are 8 devices"));
    // More than any number can count is still more than the limit.
    let (bench, top, _) = tower(150, 2)?;
    let (_, names) = to_netlist_with_names(&bench.db, top, &table())?;
    assert!(names.devices_under(&[], usize::MAX).is_err());
    Ok(())
}

#[test]
fn a_deep_hierarchy_is_walked_without_recursion_and_its_paths_are_counted() -> Result<()> {
    let (bench, top, path) = tower(3000, 1)?;
    let (_, names) = to_netlist_with_names(&bench.db, top, &table())?;
    assert_eq!(names.devices_under(&[], 1)?, std::slice::from_ref(&path));
    let name = names.device_name(&path)?;
    assert_eq!((name.split('.').count(), names.device_path(&name)), (3001, Some(path.clone())));
    // One path of 3000 instances. The limit counts them all, also those that were asked for.
    for from in [&path[..0], &path[..2000]] {
        assert_eq!(names.devices_within(from, 1, 3000)?.len(), 1);
        assert!(refusal(names.devices_within(from, 1, 2999), WHAT).contains("3000 instances together, more than the limit of 2999"));
    }
    Ok(())
}

/// One cell of a random hierarchy. A master is a device below 2 and else a cell from before.
#[derive(Debug, Clone)]
struct Cell {
    ports: Vec<&'static str>,
    /// The name, the master, and for each pin a number for the net, or none.
    instances: Vec<(&'static str, usize, Vec<Option<usize>>)>,
}

const INNER: [&str; 3] = ["n", "A2", "mid"];

fn cells() -> impl Strategy<Value = Vec<Cell>> {
    let names = subsequence(vec!["1", "M2", "m3", "X1", "x4", "P", "XM5", "7", "R1", "MX6", "xm9"], 1..5).prop_shuffle();
    let ports = subsequence(vec!["A", "y", "VDD"], 0..4).prop_shuffle();
    let masters = prop::collection::vec((0..8_usize, prop::collection::vec(prop::option::weighted(0.8, 0..6_usize), 4)), 5);
    let cell = (names, ports, masters).prop_map(|(names, ports, masters)| Cell {
        ports,
        instances: names.into_iter().zip(masters).map(|(name, (master, nets))| (name, master, nets)).collect(),
    });
    prop::collection::vec(cell, 1..5)
}

/// The pins of the symbol of a cell or device, 200 apart.
fn pins<'a>(names: &[&'a str]) -> Vec<(&'a str, (i64, i64), siliconcraft_database::PortDirection)> {
    names.iter().zip(0..).map(|(&name, at)| (name, (200 * at, 0), InOut)).collect()
}

/// A drawn hierarchy: its top, and for each schematic the net that each pin of each instance is on, by its local name.
struct Drawn {
    bench: Bench,
    top: CellId,
    nets: HashMap<(InstanceId, String), String>,
    masters: HashMap<InstanceId, usize>,
    /// The number of a schematic among the masters, by the id of its view.
    views: Vec<ViewId>,
}

fn draw(cells: &[Cell]) -> Result<Drawn> {
    let mut bench = Bench::new()?;
    let terminals = ["d", "g", "s", "b"];
    let mut masters =
        vec![(bench.device("nch", &pins(&terminals))?, terminals.to_vec()), (bench.device("xch", &pins(&terminals))?, terminals.to_vec())];
    let mut drawn = (HashMap::new(), HashMap::new(), Vec::new());
    for (number, cell) in cells.iter().enumerate() {
        let (id, view) = bench.schematic(&format!("c{number}"))?;
        for port in &cell.ports {
            bench.port(view, port, InOut)?;
        }
        let named: Vec<&str> = cell.ports.iter().chain(&INNER).copied().collect();
        let mut lines = Vec::new();
        for (index, (name, master, nets)) in cell.instances.iter().enumerate() {
            // More devices than blocks, and nothing that a SPICE name cannot tell apart.
            let master = if *master < 4 { master % 2 } else { master % masters.len() };
            let line = folded(&crate::netlisting::element_name(if master == 0 { 'M' } else { 'X' }, name));
            if lines.contains(&line) {
                continue;
            }
            lines.push(line);
            let x = 5000 * index as i64;
            let (cell, pins) = &masters[master];
            let instance = bench.place(view, *cell, name, x, 0)?;
            drawn.1.insert(instance, master);
            for (pin, net) in pins.iter().zip(nets) {
                let net = net.map(|net| named[net % named.len()]);
                drawn.0.insert((instance, (*pin).to_owned()), net.map_or_else(|| format!("_n{}_{pin}", instance.0), str::to_owned));
                if let Some(net) = net {
                    let at = pins.iter().position(|other| other == pin).unwrap() as i64;
                    bench.label(view, net, x + 200 * at, 0)?;
                }
            }
        }
        bench.symbol(id, &pins(&cell.ports))?;
        masters.push((id, cell.ports.clone()));
        drawn.2.push(view);
    }
    let top = masters.last().unwrap().0;
    Ok(Drawn { bench, top, nets: drawn.0, masters: drawn.1, views: drawn.2 })
}

/// The transistors of the library on `M` lines, as a comparison reads them.
fn with_transistors(mut netlist: Netlist) -> Netlist {
    for circuit in &mut netlist.subcircuits {
        let (library, others): (Vec<_>, Vec<_>) = std::mem::take(&mut circuit.instances).into_iter().partition(|line| line.subcircuit == "lib_x");
        circuit.instances = others;
        circuit.devices.extend(library.into_iter().map(|line| DeviceInstance {
            name: line.name,
            element: 'M',
            terminals: line.connections,
            value: None,
            model: Some(line.subcircuit),
            stimulus: None,
            parameters: line.parameters,
        }));
    }
    netlist
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(300))]

    /// The names are those that flattening really gives, one for each device and net, and each leads back.
    #[test]
    fn names_agree_with_the_flattened_netlist(cells in cells(), upper in select(vec![false, true])) {
        let drawn = draw(&cells)?;
        let (netlist, names) = to_netlist_with_names(&drawn.bench.db, drawn.top, &table())?;
        let Subcircuit { devices, ports, .. } = flatten(&with_transistors(netlist), &format!("c{}", cells.len() - 1))?;
        let paths = names.devices_under(&[], usize::MAX)?;
        let flat: Vec<&str> = devices.iter().map(|device| device.name.as_str()).collect();
        prop_assert_eq!(&paths.iter().map(|path| names.device_name(path)).collect::<Result<Vec<_>>>()?, &flat);
        let mut nets: Vec<&str> = ports.iter().map(String::as_str).collect();
        for (path, device) in paths.iter().zip(&devices) {
            let spelled = if upper { device.name.to_uppercase() } else { device.name.to_lowercase() };
            prop_assert_eq!(names.device_path(&spelled), Some(path.clone()));
            // The path is a real one: each instance is placed in the cell of the one before.
            let mut view = *drawn.views.last().unwrap();
            for instance in path {
                prop_assert!(drawn.bench.db.view(view)?.instances.contains_key(instance));
                if let Some(inner) = drawn.masters[instance].checked_sub(2) {
                    view = drawn.views[inner];
                }
            }
            // Each terminal is on the net that is drawn at the pin, and that net is the one outside of all ports.
            let (own, around) = path.split_last().unwrap();
            for (pin, flat) in ["d", "g", "s", "b"].into_iter().zip(&device.terminals) {
                let drawn = place(around, &drawn.nets[&(*own, pin.to_owned())]);
                prop_assert_eq!(&names.net_name(&drawn)?, flat);
                let outermost = names.outermost(&drawn)?;
                prop_assert_eq!(names.net_place(flat), Some(outermost.clone()));
                prop_assert_eq!(&names.outermost(&outermost)?, &outermost);
                nets.push(flat);
            }
        }
        // Different nets are at different places.
        let places = |mut nets: Vec<&str>| {
            nets.sort_unstable();
            nets.dedup();
            let mut places: Vec<_> = nets.iter().map(|net| names.net_place(net)).collect();
            let count = places.len();
            places.sort_unstable();
            places.dedup();
            (count, places.len(), places.contains(&None))
        };
        let (count, different, is_missing) = places(nets);
        prop_assert!(count == different && !is_missing);
    }
}
