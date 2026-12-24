//! Layouts with a net that is labelled as the ground. No schematic has such a net, because its netlist is refused.

use siliconcraft_schematic::Item;

use super::*;

const NAMES: [&str; 3] = ["0", "gnd", "GND"];

/// The drawing with these labels in place of the one with the name VSS, beside each other on the rail.
fn relabelled(mut shapes: Shapes, labels: &[&str]) -> Shapes {
    shapes.retain(|(_, geometry)| !matches!(geometry, Geometry::Label { text, .. } if &**text == "VSS"));
    shapes.extend(labels.iter().zip([100, 300, 700]).map(|(name, x)| (METAL1, label(x, -150, name))));
    shapes
}

#[test]
fn a_supply_labelled_as_the_ground_is_linked_by_its_connections_and_shown_as_labelled() -> TestResult {
    let mut chip = Chip::new()?;
    let schematic = draw_inverter(&mut chip, "INV")?;
    let mn = chip.path(schematic, "MN");
    for (at, (labels, spelled)) in
        [(&["gnd"][..], "gnd"), (&["0"], "0"), (&["GND"], "GND"), (&["0", "gnd"], "gnd"), (&["GND", "Gnd", "0"], "GND")].into_iter().enumerate()
    {
        let layout = chip.layout(&format!("WHOLE{at}"), relabelled(inverter(), labels), &[])?;
        let probe = chip.probe(layout, schematic)?;
        // Several of these labels on one net are one name. What is left is that VSS is on one side only.
        assert_eq!((probe.basis(), probe.extraction().findings()), (Basis::ExceptPorts, &[][..]), "{labels:?}");
        let ground = placed_net(spelled, number(&probe, spelled), rect(0, -200, 900, 240));
        assert!(NAMES.iter().all(|name| probe.extraction().net(name) == Some(ground.place)));
        let link = NetLink { basis: Basis::ExceptPorts, findings: 0, layout: vec![ground.clone()], schematic: vec![net(&[], "VSS")] };
        let (place, counterpart) = chip.session.probe_net(&probe, &net(&[], "VSS"))?;
        assert_eq!((place, linked(counterpart.clone())), (net(&[], "VSS"), link));
        assert!(!counterpart.is_certain());
        let back = chip.session.probe_point(&probe, p(300, -150))?;
        assert_eq!(back.nets, [(vec![METAL1], ground, counterpart)]);
        assert_eq!(chip.members(&probe, &chip.session.probe_instance(&probe, &mn)?.links[0]), [["M_100_0"], ["MN"]]);
        // The schematic has no net of these names, so no port of a cell can be one of them on another net.
        for name in NAMES {
            assert!(reason(chip.session.probe_net(&probe, &net(&[], name))).contains(&format!("there is no net {name:?}")));
        }
        assert_eq!(probe.report().ground_ports, []);

        // By names alone, a net with another name has no counterpart, and nor has the transistor on it.
        let layout = chip.layout(&format!("HALF{at}"), relabelled(half_inverter(), labels), &[])?;
        let probe = chip.probe(layout, schematic)?;
        assert_eq!(probe.basis(), Basis::NamedNets);
        assert_eq!(chip.session.probe_net(&probe, &net(&[], "VSS"))?.1, NetCounterpart::None(NoLink::Undetermined));
        let back = chip.session.probe_point(&probe, p(300, -150))?;
        let [(_, found, NetCounterpart::None(NoLink::Undetermined))] = &back.nets[..] else { panic!("{:?}", back.nets) };
        assert_eq!(found.name, spelled);
        let answer = chip.session.probe_instance(&probe, &mn)?;
        assert_eq!((answer.links.len(), answer.unlinked[0].1), (0, NoLink::Undetermined));
        assert_eq!(linked(chip.session.probe_net(&probe, &net(&[], "OUT"))?.1).layout[0].name, "OUT");
    }
    Ok(())
}

/// Two pieces of metal with the two names are one name on two nets, as with any other name that is there twice.
#[test]
fn the_names_of_the_ground_on_separate_metal_leave_nothing_certain() -> TestResult {
    let mut chip = Chip::new()?;
    let schematic = draw_inverter(&mut chip, "INV")?;
    for (at, pair) in [["gnd", "0"], ["0", "gnd"], ["VSS", "VSS"]].into_iter().enumerate() {
        let mut shapes = relabelled(inverter(), &[]);
        shapes.extend([(METAL1, label(300, -150, pair[0])), (METAL1, boxed(5000, 0, 5400, 100)), (METAL1, label(5200, 50, pair[1]))]);
        let layout = chip.layout(&format!("APART{at}"), shapes, &[])?;
        let probe = chip.probe(layout, schematic)?;
        assert_eq!(probe.extraction().findings().len(), 1, "{:?}", probe.extraction().findings());
        let answer = chip.session.probe_net(&probe, &net(&[], "IN"))?.1;
        assert!(!answer.is_certain() && linked(answer).findings == 1);
        assert!(!chip.session.probe_instance(&probe, &[])?.is_certain());

        // Such a finding stands for no transistor, so one that is not drawn is still said to be missing.
        let mut shapes = relabelled(half_inverter(), &[]);
        shapes.extend([(METAL1, label(300, -150, pair[0])), (METAL1, boxed(5000, 0, 5400, 100)), (METAL1, label(5200, 50, pair[1]))]);
        let layout = chip.layout(&format!("BEGUN{at}"), shapes, &[])?;
        let probe = chip.probe(layout, schematic)?;
        assert_eq!(probe.extraction().findings().len(), 2, "with the substrate, which has no tap");
        let answer = chip.session.probe_instance(&probe, &chip.path(schematic, "MP"))?;
        assert_eq!(answer.unlinked[0].1, NoLink::NoneOfModel);
    }
    Ok(())
}

/// A simulator connects these to the ground of every cell, whatever is drawn. An answer that follows the wires would then
/// be about another circuit than the netlist.
#[test]
fn a_schematic_with_a_net_or_port_called_as_the_ground_is_refused() -> TestResult {
    const REASON: &str = "is the ground of every cell to a simulator";
    const EDIT: &str = "as the ground of every cell";
    for name in NAMES {
        let (mut chip, layout, schematic) = drawn_inverter()?;
        let free = Anchor::At(p(9000, 9000));
        chip.session.draw_wire(schematic, &free, &Anchor::At(p(9400, 9000)), chip.base(), Origin::Person)?;
        assert!(chip.probe(layout, schematic)?.report().matched());
        let base = chip.base();
        assert!(reason(chip.session.add_net_label(schematic, name, &free, base, Origin::Person)).contains(EDIT));
        assert!(reason(chip.session.add_port(schematic, name, PortDirection::Ground, &free, base, Origin::Person)).contains(EDIT));

        // A command that knows nothing of schematics can write it all the same: the label of a net, then a port.
        let (layer, geometry) = Item::Label { at: p(9000, 9000), name: name.to_owned() }.to_shape()?;
        let made = chip.run(vec![Command::AddShape { view: schematic, layer, geometry }])?;
        assert!(reason(chip.probe(layout, schematic)).contains(&format!("net {name:?} from")));
        let [Created::Shape(shape)] = made[..] else { panic!("{made:?}") };
        chip.run(vec![Command::RemoveShape { view: schematic, shape }])?;
        let made = chip.run(vec![Command::CreateNet { view: schematic, name: name.to_owned() }])?;
        let [Created::Net(record)] = made[..] else { panic!("{made:?}") };
        chip.run(vec![Command::CreatePort { view: schematic, name: name.to_owned(), net: record, direction: PortDirection::Ground }])?;
        assert!(reason(chip.probe(layout, schematic)).contains(REASON));

        // The same port in a placed cell, on the net VSS outside.
        let cell = chip.session.database.view(schematic)?.cell;
        chip.session.generate_symbol(cell, true, chip.base(), Origin::Person)?;
        chip.session.create_schematic(LIBRARY, "TOP", chip.base(), Origin::Person)?;
        let top = chip.session.find_schematic(LIBRARY, "TOP")?;
        let placement = Placement { name: "X1".into(), transform: at(0, 0), touch: PinTouch::Refuse };
        chip.session.add_instance(top, cell, placement, chip.base(), Origin::Person)?;
        let pin = Anchor::Pin(PinRef { instance: chip.instance(top, "X1"), pin: name.to_owned() });
        chip.session.add_net_label(top, "VSS", &pin, chip.base(), Origin::Person)?;
        let refused = reason(chip.probe(layout, top));
        assert!(refused.contains("cell \"INV\"") && refused.contains(REASON), "{refused}");
    }
    Ok(())
}
