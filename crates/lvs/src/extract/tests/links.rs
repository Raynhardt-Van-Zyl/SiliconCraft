//! What a drawn layout says about its schematic, also when it is not finished or not right.

use super::bodies::{extract_all, more_wells};
use super::matches::{Drawing, inverter, inverter_netlist};
use super::*;
use crate::{Basis, Correspondence, DeviceGroup, Linked, NetGroup, NetPlace, Side, Unlinked};

mod ground;

fn links(drawing: &Drawing, schematic: &str) -> Result<Correspondence> {
    links_of(&drawing.extract()?, schematic)
}

fn links_of(layout: &Extraction, schematic: &str) -> Result<Correspondence> {
    let schematic = netlist(schematic);
    let schematic = Source { netlist: &schematic, top: &schematic.subcircuits[0].name };
    Ok(correspond(layout, schematic, &CompareOptions::default())?.1)
}

/// The group of a schematic device, and whether its bulk was left out.
#[track_caller]
fn device<'a>(links: &'a Correspondence, name: &str) -> (Vec<&'a str>, Vec<&'a str>, bool) {
    let Linked::Group(at) = links.device(Side::Schematic, name) else { panic!("{name} is {:?}", links.device(Side::Schematic, name)) };
    let DeviceGroup { layout, schematic, bulk_open } = &links.device_groups()[at];
    let [layout, schematic] = [layout, schematic].map(|members| members.iter().flatten().map(String::as_str).collect());
    (layout, schematic, *bulk_open)
}

#[track_caller]
fn net<'a>(links: &'a Correspondence, name: &str) -> (Vec<&'a str>, Vec<&'a str>) {
    let Linked::Group(at) = links.net(Side::Schematic, name) else { panic!("{name} is {:?}", links.net(Side::Schematic, name)) };
    let NetGroup { layout, schematic } = &links.net_groups()[at];
    let [layout, schematic] = [layout, schematic].map(|nets| nets.iter().map(String::as_str).collect());
    (layout, schematic)
}

fn none(reason: Unlinked) -> Linked {
    Linked::None(reason)
}

/// The NMOS of the inverter alone, with labels on the diffusion and the gate instead of wires.
fn half() -> Drawing {
    let shapes = vec![(ACTIVE, rect(0, 0, 300, 240)), (GATE, rect(100, -20, 200, 600)), (NPLUS, rect(-30, -30, 330, 270))];
    Drawing { shapes, labels: vec![(ACTIVE, p(50, 100), "VSS"), (GATE, p(150, 400), "IN"), (ACTIVE, p(250, 100), "OUT")] }
}

/// Active with a bent gate, which is not understood and may be a transistor of any model.
fn bent_gate() -> [(LayerId, Rect); 3] {
    [(ACTIVE, rect(2000, 0, 2300, 240)), (GATE, rect(2100, -20, 2200, 120)), (GATE, rect(2150, 100, 2250, 260))]
}

#[test]
fn an_inverter_leads_from_each_side_to_the_other() -> Result<()> {
    let links = links(&inverter(), &inverter_netlist('X'))?;
    assert_eq!((links.basis(), links.findings()), (Basis::Match, 0));
    assert_eq!(device(&links, "mn"), (vec!["M_100_0"], vec!["MN"], false));
    assert_eq!(device(&links, "XP"), (vec!["XM_100_600"], vec!["XP"], false));
    for (name, port) in [("in", "IN"), ("out", "OUT"), ("vdd", "VDD"), ("vss", "VSS")] {
        assert_eq!(net(&links, name), (vec![port], vec![name]));
        assert_eq!(links.net(Side::Layout, name), links.net(Side::Schematic, name));
    }
    // By number, which is the order of the extraction.
    assert_eq!(links.device_groups().iter().map(|group| group.layout[0][0].as_str()).collect::<Vec<_>>(), ["M_100_0", "XM_100_600"]);
    Ok(())
}

/// The netlist has the lines of subcircuits after all others, and the extraction goes by place.
#[test]
fn groups_are_in_the_order_of_the_extraction() -> Result<()> {
    let mut flipped = inverter();
    flipped.shapes.iter_mut().for_each(|(_, area)| *area = rect(area.min.x, -area.max.y, area.max.x, -area.min.y));
    flipped.labels.iter_mut().for_each(|(_, at, _)| at.y = -at.y);
    let layout = flipped.extract()?;
    let found = links_of(&layout, &inverter_netlist('X'))?;
    assert_eq!((found.basis(), found.findings()), (Basis::Match, 0));
    let devices: Vec<_> = layout.devices().iter().map(|device| device.name.as_str()).collect();
    assert!(devices[0].starts_with("XM") && devices[1].starts_with("M_"), "{devices:?}");
    assert_eq!(found.device_groups().iter().map(|group| group.layout[0][0].as_str()).collect::<Vec<_>>(), devices);
    let nets: Vec<_> = found.net_groups().iter().map(|group| layout.net(&group.layout[0])).collect();
    assert_eq!(nets, (0..4).map(|net| Some(NetPlace::Conductors(net))).collect::<Vec<_>>());
    Ok(())
}

#[test]
fn a_layout_that_is_not_finished_is_linked_by_its_labels() -> Result<()> {
    let schematic = inverter_netlist('X');
    let found = links(&half(), &schematic)?;
    assert_eq!((found.basis(), found.findings()), (Basis::NamedNets, 1), "the substrate has no tap");
    assert_eq!(device(&found, "MN"), (vec!["M_100_0"], vec!["MN"], true));
    assert_eq!(found.device(Side::Schematic, "XP"), none(Unlinked::NoneOfModel));
    assert_eq!(net(&found, "out"), (vec!["OUT"], vec!["out"]));
    // Nothing in the layout has the supply yet. The schematic net is there all the same.
    assert_eq!(found.net(Side::Schematic, "vdd"), none(Unlinked::Undetermined));
    assert_eq!(found.net(Side::Layout, "_substrate"), none(Unlinked::Undetermined));

    // A bent gate can be the transistor that seems to be missing. What is there is linked as before.
    let mut bent = half();
    bent.shapes.extend(bent_gate());
    let found = links(&bent, &schematic)?;
    assert_eq!((found.findings(), found.device(Side::Schematic, "XP")), (2, none(Unlinked::Undetermined)));
    assert_eq!(device(&found, "MN"), (vec!["M_100_0"], vec!["MN"], true));

    // Without anything drawn, nothing is linked, and all of it is missing.
    let found = links(&Drawing { shapes: vec![], labels: vec![] }, &schematic)?;
    assert_eq!((found.basis(), found.device(Side::Schematic, "MN")), (Basis::NamedNets, none(Unlinked::NoneOfModel)));
    Ok(())
}

/// A tap decides the bulk. Then a wrong one is another connection.
#[test]
fn a_bulk_counts_as_soon_as_a_tap_decides_it() -> Result<()> {
    let tap = |label: &'static str| {
        let mut drawing = half();
        drawing.shapes.extend([NMOS[3], NMOS[4]]);
        drawing.labels.push((ACTIVE, p(50, -350), label));
        drawing
    };
    let schematic =
        "m\n.subckt s in out b vss\nMN out in vss b nmos_core_model w=240n l=100n\nMO out in vss in nmos_core_model w=240n l=100n\n.ends\n";
    let found = links(&tap("B"), schematic)?;
    assert_eq!((found.findings(), device(&found, "MN")), (0, (vec!["M_100_0"], vec!["MN"], false)));
    assert_eq!(found.device(Side::Schematic, "MO"), none(Unlinked::NoneConnectedAlike { same_model: 1 }));
    // Without the tap, either of them can be the one that is drawn.
    let found = links(&half(), schematic)?;
    assert_eq!(device(&found, "MO"), (vec!["M_100_0"], vec!["MN", "MO"], true));
    // The tap is there, and no label says what it is on.
    let mut unnamed = tap("B");
    unnamed.labels.pop();
    unnamed.shapes.push((CONTACT, rect(20, -360, 40, -340)));
    unnamed.shapes.push((METAL1, rect(0, -380, 60, -320)));
    let found = links(&unnamed, schematic)?;
    assert_eq!((found.findings(), found.device(Side::Layout, "M_100_0")), (0, none(Unlinked::Undetermined)));
    assert_eq!(found.device(Side::Schematic, "MN"), none(Unlinked::Undetermined));

    // Taps on two nets decide it as little as none, in one body or in two that are one piece of silicon.
    let mut twice = tap("B");
    twice.shapes.extend(super::bodies::tap(5000, 0));
    twice.labels.push((ACTIVE, p(5050, 50), "C"));
    let found = links(&twice, schematic)?;
    assert_eq!((found.findings(), device(&found, "MO")), (1, (vec!["M_100_0"], vec!["MN", "MO"], true)));
    twice.shapes.push((PWELL, rect(-600, -600, 600, 700)));
    let layout = extract_all(more_wells(), &twice.shapes, &twice.labels)?;
    assert!(matches!(layout.findings(), [Finding { problem: Problem::BodiesNotIsolated { .. }, .. }]), "{:?}", layout.findings());
    let found = links_of(&layout, &schematic.replace("nmos_core_model", "nmos_well"))?;
    assert_eq!(device(&found, "MO"), (vec!["M_100_0"], vec!["MN", "MO"], true));
    Ok(())
}

#[test]
fn a_transistor_with_other_connections_is_never_called_missing() -> Result<()> {
    // The gate of the PMOS ends before that of the NMOS begins, and has no label.
    let mut apart = inverter();
    apart.shapes[2] = (GATE, rect(100, -20, 200, 500));
    let found = links(&apart, &inverter_netlist('X'))?;
    assert_eq!((found.basis(), found.findings()), (Basis::NamedNets, 0));
    assert_eq!(found.device(Side::Schematic, "XP"), none(Unlinked::NoneConnectedAlike { same_model: 1 }));
    assert_eq!(found.device(Side::Layout, "XM_100_600"), none(Unlinked::Undetermined));
    assert_eq!(device(&found, "MN"), (vec!["M_100_0"], vec!["MN"], false));

    // A model that the schematic does not have is extra, whatever it is on.
    let one = "m\n.subckt s in out vdd vss\nMN out in vss vss nmos_core_model w=240n l=100n\n.ends\n";
    let found = links(&inverter(), one)?;
    assert_eq!(found.device(Side::Layout, "XM_100_600"), none(Unlinked::NoneOfModel));
    assert_eq!(device(&found, "MN"), (vec!["M_100_0"], vec!["MN"], false));
    // Something that was not understood in the layout does not hide anything in the schematic.
    let mut bent = inverter();
    bent.shapes.extend(bent_gate());
    let found = links(&bent, one)?;
    assert_eq!((found.findings(), found.device(Side::Layout, "XM_100_600")), (1, none(Unlinked::NoneOfModel)));
    Ok(())
}

#[test]
fn a_forgotten_label_keeps_its_net() -> Result<()> {
    let mut unnamed = inverter();
    unnamed.labels.remove(2);
    let found = links(&unnamed, &inverter_netlist('X'))?;
    let gate = unnamed.extract()?;
    let gate = gate.connectivity().net_at(GATE, p(150, 400))?.and_then(|net| gate.net_name(net)).unwrap();
    assert!(gate.starts_with("_net"), "{gate}");
    assert_eq!((found.basis(), net(&found, "in")), (Basis::ExceptPorts, (vec![gate], vec!["in"])));
    assert_eq!(device(&found, "XP"), (vec!["XM_100_600"], vec!["XP"], false));
    Ok(())
}

/// Two transistors on one piece of active with a common gate and source, and a label on each drain.
fn pair(first: &'static str, second: &'static str) -> Drawing {
    let mut shapes = vec![(ACTIVE, rect(0, 0, 700, 240)), (NPLUS, rect(-30, -30, 730, 270)), NMOS[3], NMOS[4]];
    shapes.extend([(GATE, rect(100, -20, 200, 300)), (GATE, rect(500, -20, 600, 300)), (GATE, rect(100, 260, 600, 300))]);
    let labels =
        vec![(ACTIVE, p(50, 100), first), (ACTIVE, p(350, 100), "VSS"), (ACTIVE, p(650, 100), second), (GATE, p(150, 280), "IN"), NMOS_LABELS[3]];
    Drawing { shapes, labels }
}

/// Extraction leaves the name on the first of the nets, which here is the wrong one.
#[test]
fn a_name_on_several_nets_points_to_none_of_them() -> Result<()> {
    let both = ["M_100_0", "M_500_0"];
    let schematic = |more: &str| {
        format!(
            "m\n.subckt s x out in vss b\nM1 x in vss b nmos_core_model w=240n l=100n\nM2 out in vss b nmos_core_model w=240n l=100n\n{more}.ends\n"
        )
    };
    let found = links(&pair("X", "OUT"), &schematic(""))?;
    assert_eq!((found.basis(), device(&found, "M2").0), (Basis::Match, vec!["M_500_0"]));
    // Both drains are called OUT. By the names of the netlist alone, M_100_0 would be the only one on that net.
    let wrong = pair("OUT", "OUT");
    let names: Vec<_> = lines(&wrong.extract()?).into_iter().map(|line| line.split(' ').nth(3).unwrap().to_owned()).collect();
    assert_eq!(names[0], "OUT", "{names:?}");
    let found = links(&wrong, &schematic(""))?;
    assert_eq!((found.basis(), found.findings(), device(&found, "M2").0), (Basis::ExceptPorts, 1, both.to_vec()));
    assert_eq!(net(&found, "out").0.len(), 2);
    // The length still tells them apart, because nothing speaks against it.
    let mut longer = pair("OUT", "OUT");
    longer.shapes[5].1.max.x += 20;
    let found = links(&longer, &schematic("").replacen("l=100n", "l=120n", 1))?;
    assert_eq!((found.basis(), found.findings()), (Basis::ExceptPorts, 1));
    assert_eq!((device(&found, "M1").0, device(&found, "M2").0), (vec![both[1]], vec![both[0]]));
    // The same with circuits that differ, where only names are left.
    let found = links(&wrong, &schematic("M3 b in in b nmos_core_model w=240n l=100n\n"))?;
    assert_eq!((found.basis(), found.findings(), device(&found, "M2")), (Basis::NamedNets, 1, (both.to_vec(), vec!["M2"], false)));
    assert_eq!(net(&found, "out").0.len(), 2);
    assert_eq!(found.device(Side::Schematic, "M1"), none(Unlinked::Undetermined), "the layout has no label X");
    // With other widths as well, the connections still say as much.
    let found = links(&wrong, &schematic("").replace("w=240n", "w=250n"))?;
    assert_eq!((found.basis(), device(&found, "M2").0), (Basis::Connections, both.to_vec()));
    // One drain has both names and the other has none. The extraction gives the net one of the names.
    for (first, second) in [("X", "OUT"), ("OUT", "X")] {
        let mut short = pair(first, second);
        short.labels[2].1 = p(60, 100);
        let found = links(&short, &schematic(""))?;
        assert_eq!((found.basis(), found.findings()), (Basis::ExceptPorts, 1));
        assert_eq!((device(&found, "M1").0, device(&found, "M2").0), (both.to_vec(), both.to_vec()));
    }
    Ok(())
}

/// A piece of the supply without transistors is no other candidate.
#[test]
fn a_name_on_a_loose_wire_does_not_take_anything_away() -> Result<()> {
    for (area, at) in [(rect(5000, 0, 5100, 100), p(5050, 50)), (rect(-9000, -9000, -8900, -8900), p(-8950, -8950))] {
        let mut drawing = inverter();
        drawing.shapes.insert(0, (METAL1, area));
        drawing.labels.push((METAL1, at, "VDD"));
        let found = links(&drawing, &inverter_netlist('X'))?;
        assert_eq!(found.findings(), 1);
        assert_eq!(device(&found, "XP"), (vec!["XM_100_600"], vec!["XP"], false));
        let supply = drawing.extract()?;
        let piece = supply.connectivity().net_at(METAL1, at)?.and_then(|net| supply.net_name(net)).unwrap();
        match found.basis() {
            // The wire took no part, unless its name did.
            Basis::Match => assert_eq!(found.net(Side::Layout, piece), none(Unlinked::NotCompared)),
            basis => assert_eq!((basis, net(&found, "vdd").0.len()), (Basis::NamedNets, 2)),
        }
    }
    Ok(())
}

#[test]
fn names_that_contradict_each_other_or_the_circuit_are_not_used() -> Result<()> {
    // One net has two names. The rest is linked without them.
    let mut two = inverter();
    two.labels.push((METAL1, p(270, 460), "VBIAS"));
    let schematic = inverter_netlist('X').replace("in out vdd vss\n", "in out vdd vss vbias\nMQ vbias vbias vbias vbias nmos_core_model w=1u l=1u\n");
    let found = links(&two, &schematic)?;
    assert_eq!((found.basis(), found.findings()), (Basis::NamedNets, 1));
    for name in ["out", "vbias"] {
        assert_eq!(found.net(Side::Schematic, name), none(Unlinked::Undetermined), "{name}");
    }
    assert_eq!(net(&found, "in"), (vec!["IN"], vec!["in"]));
    assert_eq!(found.device(Side::Schematic, "MN"), none(Unlinked::Undetermined));

    // The names of two nets are exchanged. The labels or the wires may be wrong, so neither net is used.
    let mut exchanged = inverter();
    (exchanged.labels[0].2, exchanged.labels[2].2) = ("IN", "VSS");
    let found = links(&exchanged, &inverter_netlist('X'))?;
    assert_eq!((found.basis(), found.findings()), (Basis::NamedNets, 0));
    for name in ["in", "vss"] {
        assert_eq!(found.net(Side::Schematic, name), none(Unlinked::Undetermined), "{name}");
    }
    assert_eq!((net(&found, "out"), net(&found, "vdd")), ((vec!["OUT"], vec!["out"]), (vec!["VDD"], vec!["vdd"])));
    assert_eq!(found.device(Side::Schematic, "MN"), none(Unlinked::Undetermined));
    Ok(())
}
