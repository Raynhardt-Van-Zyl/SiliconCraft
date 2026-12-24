//! The ground is one net on each side, whichever of its names the labels and the schematic have for it.

use siliconcraft_database::PortDirection;

use super::super::matches::grounded_netlist;
use super::*;

const NAMES: [&str; 3] = ["0", "gnd", "GND"];

/// The inverter with these labels on its ground rail in place of VSS.
fn grounded(labels: &[&'static str]) -> Drawing {
    let mut drawing = inverter();
    drawing.labels.remove(0);
    drawing.labels.extend(labels.iter().zip([100, 300, 700]).map(|(&label, x)| (METAL1, p(x, -150), label)));
    drawing
}

/// The drawing without the label of a net.
fn unnamed(mut drawing: Drawing, label: &str) -> Drawing {
    drawing.labels.retain(|(.., text)| *text != label);
    drawing
}

/// The drawing in a view that has these ports.
fn with_ports(drawing: &Drawing, ports: &[&str]) -> Result<Extraction> {
    let (mut bench, view) = drawn(documented(), &drawing.shapes, &drawing.labels)?;
    let net = bench.database.create_net(view, "intended")?;
    for name in ports {
        bench.database.create_port(view, name, net, PortDirection::InOut)?;
    }
    bench.extract(view)
}

/// The schematic with a transistor that no layout here has.
fn with_another(schematic: &str) -> String {
    schematic.replacen(".ends", "MQ in in in in nmos_core_model w=1u l=1u\n.ends", 1)
}

/// Each name of the ground leads to one group from either side, and the group has these nets.
#[track_caller]
fn assert_ground(links: &Correspondence, layout: &[&str], schematic: &str) {
    for name in NAMES {
        assert_eq!(net(links, name), (layout.to_vec(), vec![schematic]), "{name}");
        assert_eq!(links.net(Side::Layout, name), links.net(Side::Schematic, name));
    }
}

#[test]
fn every_name_of_the_ground_leads_to_it_on_every_basis() -> Result<()> {
    for (labels, spelled) in [(&["gnd"][..], "gnd"), (&["0"], "0"), (&["Gnd", "0"], "Gnd"), (&["GND", "gnd", "0"], "GND")] {
        let whole = grounded(labels).extract()?;
        assert_eq!(whole.findings(), [], "one name has no other");
        let open = unnamed(grounded(labels), "IN").extract()?;
        for (port, source, bulk) in
            ["", "gnd", "GND"].into_iter().flat_map(|port| NAMES.map(|source| (port, source, "0"))).chain([("GND", "gnd", "gnd")])
        {
            let schematic = grounded_netlist(port, source, bulk);
            let wide = schematic.replace("w=0.24u", "w=0.3u");
            for (layout, schematic, basis) in [
                (&whole, &schematic, Basis::Match),
                (&open, &schematic, Basis::ExceptPorts),
                (&open, &wide, Basis::Connections),
                (&whole, &with_another(&schematic), Basis::NamedNets),
            ] {
                let found = links_of(layout, schematic)?;
                assert_eq!((found.basis(), found.findings()), (basis, 0), "{labels:?} {schematic}");
                assert_ground(&found, &[spelled], if port.is_empty() { "0" } else { port });
                assert_eq!(device(&found, "MN"), (vec!["M_100_0"], vec!["MN"], false));
            }
        }
    }
    Ok(())
}

/// Another name for the ground is another name: the connections can still pair the two nets, and the names cannot.
#[test]
fn a_supply_with_another_name_is_not_the_ground() -> Result<()> {
    let vss = inverter_netlist('X');
    for label in NAMES {
        let layout = grounded(&[label]).extract()?;
        let found = links_of(&layout, &vss)?;
        assert_eq!((found.basis(), net(&found, "vss")), (Basis::ExceptPorts, (vec![label], vec!["vss"])));
        assert!(NAMES.iter().all(|name| found.net(Side::Layout, name) == found.net(Side::Schematic, "vss")));
        assert!(NAMES.iter().all(|name| found.net(Side::Schematic, name) == none(Unlinked::NotCompared)));
        let found = links_of(&layout, &with_another(&vss))?;
        assert_eq!((found.basis(), found.net(Side::Schematic, "vss")), (Basis::NamedNets, none(Unlinked::Undetermined)));
        assert_eq!(
            (found.net(Side::Layout, "gnd"), found.device(Side::Schematic, "MN")),
            (none(Unlinked::Undetermined), none(Unlinked::Undetermined))
        );

        let layout = inverter().extract()?;
        for (port, ground) in [("", "0"), (label, label)].into_iter().filter(|(port, _)| *port != "0") {
            let schematic = grounded_netlist(port, label, "0");
            let found = links_of(&layout, &schematic)?;
            assert_eq!((found.basis(), net(&found, "gnd")), (Basis::ExceptPorts, (vec!["VSS"], vec![ground])));
            assert_eq!(found.net(Side::Layout, "0"), none(Unlinked::NotCompared));
            let found = links_of(&layout, &with_another(&schematic))?;
            assert_eq!((found.basis(), found.net(Side::Schematic, "0")), (Basis::NamedNets, none(Unlinked::Undetermined)));
            assert_eq!(found.device(Side::Schematic, "MN"), none(Unlinked::Undetermined));
        }
    }
    Ok(())
}

/// Two transistors that only the names of their drains tell apart, and the first is on the ground.
fn drains(ground: &str) -> String {
    format!("m\n.subckt s in vss b out\nM1 {ground} in vss b nmos_core_model w=240n l=100n\nM2 out in vss b nmos_core_model w=240n l=100n\n.ends\n")
}

#[test]
fn gnd_and_0_on_one_net_are_one_name_and_another_one_contradicts_them() -> Result<()> {
    let both = vec!["M_100_0", "M_500_0"];
    for (first, second) in [("gnd", "0"), ("0", "GND")] {
        let mut drawing = unnamed(pair(first, "OUT"), "OUT");
        drawing.labels.push((ACTIVE, p(60, 100), second));
        for ground in NAMES {
            let found = links(&drawing, &drains(ground))?;
            assert_eq!((found.basis(), found.findings()), (Basis::ExceptPorts, 0), "only OUT is missing");
            assert_eq!((device(&found, "M1").0, device(&found, "M2").0), (vec!["M_100_0"], vec!["M_500_0"]));
        }
        drawing.labels.push((ACTIVE, p(70, 100), "VBIAS"));
        let found = links(&drawing, &drains("0"))?;
        assert_eq!((found.basis(), found.findings(), device(&found, "M1").0), (Basis::ExceptPorts, 1, both.clone()));
    }
    // In a view whose ports are others, the compared circuit has 0 for a net that is labelled gnd.
    let mut drawing = unnamed(pair("gnd", "OUT"), "OUT");
    let found = links_of(&with_ports(&drawing, &["IN", "VSS", "B"])?, &drains("0"))?;
    assert_eq!((found.basis(), device(&found, "M1").0), (Basis::ExceptPorts, vec!["M_100_0"]));
    assert_ground(&found, &["gnd"], "0");
    drawing.labels.push((ACTIVE, p(70, 100), "VBIAS"));
    let found = links_of(&with_ports(&drawing, &["IN", "VSS", "B"])?, &drains("0"))?;
    assert_eq!((found.basis(), device(&found, "M1").0), (Basis::ExceptPorts, both));
    Ok(())
}

/// The labels of the ground and of the input are exchanged. The labels or the wires may be wrong, so neither is used.
#[test]
fn a_ground_that_is_connected_as_another_net_is_not_used() -> Result<()> {
    for (label, port) in [("gnd", "GND"), ("GND", ""), ("0", "gnd"), ("0", "")] {
        let mut exchanged = grounded(&["IN"]);
        exchanged.labels[1].2 = label;
        let found = links(&exchanged, &grounded_netlist(port, "gnd", "0"))?;
        assert_eq!((found.basis(), found.findings()), (Basis::NamedNets, 0), "{label} {port:?}");
        for name in ["gnd", "0", "in"] {
            assert_eq!(found.net(Side::Schematic, name), none(Unlinked::Undetermined), "{label} {port:?} {name}");
        }
        assert_eq!(net(&found, "out"), (vec!["OUT"], vec!["out"]));
        assert_eq!(found.device(Side::Schematic, "MN"), none(Unlinked::Undetermined));
    }
    Ok(())
}

/// As for any other name, extraction leaves the ground on the first of the nets.
#[test]
fn a_ground_in_two_pieces_points_to_neither_of_them() -> Result<()> {
    let both = vec!["M_100_0", "M_500_0"];
    for (first, second) in [("gnd", "0"), ("0", "gnd"), ("GND", "gnd"), ("0", "0")] {
        let layout = pair(first, second).extract()?;
        for (text, basis) in [
            (drains("0"), Basis::ExceptPorts),
            (drains("gnd").replace("w=240n", "w=250n"), Basis::Connections),
            (with_another(&drains("GND")), Basis::NamedNets),
        ] {
            let found = links_of(&layout, &text)?;
            assert_eq!((found.basis(), found.findings(), device(&found, "M1").0), (basis, 1, both.clone()), "{first} {second}");
            let pieces = net(&found, "gnd").0;
            assert_eq!((pieces.len(), pieces.contains(&first)), (2, true), "{pieces:?}");
        }
    }

    // The source of the inverter is on one piece and the bulk on the other. Both are the ground by name.
    let mut open = inverter();
    open.shapes.retain(|shape| *shape != (METAL1, rect(0, -200, 900, -100)));
    open.shapes.push((METAL1, rect(0, -200, 400, -100)));
    open.labels[0].2 = "gnd";
    open.labels.push((METAL1, p(560, -150), "0"));
    let layout = open.extract()?;
    let tap = layout.connectivity().net_at(METAL1, p(560, -150))?.and_then(|net| layout.net_name(net)).unwrap();
    let source = layout.connectivity().net_at(METAL1, p(300, -150))?.and_then(|net| layout.net_name(net)).unwrap();
    let mut pieces = [source, tap];
    pieces.sort_by_key(|name| layout.connectivity().nets().iter().enumerate().position(|(net, _)| layout.net_name(net) == Some(name)));
    let found = links_of(&layout, &grounded_netlist("", "0", "0"))?;
    assert_eq!((found.basis(), found.findings()), (Basis::NamedNets, 1));
    assert_eq!(net(&found, "gnd"), (pieces.to_vec(), vec!["0"]));
    assert_eq!(found.net(Side::Layout, tap), found.net(Side::Layout, "gnd"));
    assert_eq!(device(&found, "MN"), (vec!["M_100_0"], vec!["MN"], false));

    // Such a finding stands for no transistor, so one that is not drawn is still said to be missing.
    let mut begun = half();
    begun.labels[0].2 = "gnd";
    begun.shapes.push((METAL1, rect(5000, 0, 5100, 100)));
    begun.labels.push((METAL1, p(5050, 50), "0"));
    let found = links(&begun, &grounded_netlist("", "0", "0"))?;
    assert_eq!((found.basis(), found.findings()), (Basis::NamedNets, 2), "with the substrate, which has no tap");
    assert_eq!(found.device(Side::Schematic, "XP"), none(Unlinked::NoneOfModel));
    assert_eq!(device(&found, "MN"), (vec!["M_100_0"], vec!["MN"], true));
    Ok(())
}

/// Extraction gives the name to the lower net, which can be a piece of metal without a transistor. The rail counts as the
/// ground all the same, by either name.
#[test]
fn a_loose_wire_with_a_name_of_the_ground_does_not_take_it_from_the_rail() -> Result<()> {
    for (area, at) in [(rect(5000, 0, 5100, 100), p(5050, 50)), (rect(-9000, -9000, -8900, -8900), p(-8950, -8950))] {
        for (rail, loose) in [("gnd", "0"), ("0", "gnd"), ("GND", "gnd"), ("0", "0")] {
            let mut drawing = grounded(&[rail]);
            drawing.shapes.insert(0, (METAL1, area));
            drawing.labels.push((METAL1, at, loose));
            let layout = drawing.extract()?;
            let named = |at: Point| Ok(layout.connectivity().net_at(METAL1, at)?.and_then(|net| layout.net_name(net)).unwrap());
            let (rail, loose) = (named(p(100, -150))?, named(at)?);
            for port in ["", "gnd"] {
                let found = links_of(&layout, &grounded_netlist(port, "gnd", "0"))?;
                assert_eq!((found.findings(), device(&found, "MN")), (1, (vec!["M_100_0"], vec!["MN"], false)));
                let (pieces, _) = net(&found, "0");
                match found.basis() {
                    // The wire took no part, unless the name is on it alone.
                    Basis::Match => assert_eq!((pieces, found.net(Side::Layout, loose)), (vec![rail], none(Unlinked::NotCompared))),
                    basis => assert_eq!((basis, pieces.len(), pieces.contains(&rail)), (Basis::NamedNets, 2, true)),
                }
            }
        }
    }
    Ok(())
}

/// The labels do not say whether the ground is a port, so the schematic does, also for the second look at the circuits
/// that wrong values or a repeated name take.
#[test]
fn the_ground_is_a_port_if_the_schematic_has_it_as_one() -> Result<()> {
    let ports = ["", "gnd", "GND"];
    // The source of two transistors whose drains have one name.
    let two = |ground: &'static str| {
        let mut drawing = pair("OUT", "OUT");
        drawing.labels[1].2 = ground;
        drawing
    };
    for (label, port) in ["gnd", "0"].into_iter().flat_map(|label| ports.map(|port| (label, port))) {
        let layout = two(label).extract()?;
        let ground = if port.is_empty() { "0" } else { port };
        let schematic = format!(
            "m\n.subckt s x out in b {port}\nM1 x in 0 b nmos_core_model w=240n l=100n\nM2 out in gnd b nmos_core_model w=240n l=100n\n.ends\n"
        );
        for (text, basis) in [(schematic.clone(), Basis::ExceptPorts), (schematic.replace("w=240n", "w=250n"), Basis::Connections)] {
            let found = links_of(&layout, &text)?;
            assert_eq!((found.basis(), found.findings(), net(&found, "out").0.len()), (basis, 1, 2));
            assert_ground(&found, &[label], ground);
        }
    }

    // A ground without a device. The netlist of the layout does not even have it if the label is 0.
    let mut alone = inverter();
    alone.shapes.push((METAL1, rect(5000, 5000, 5400, 5400)));
    let vss = inverter_netlist('X');
    for label in ["gnd", "0"] {
        let mut drawing = alone.clone();
        drawing.labels.push((METAL1, p(5200, 5200), label));
        let (whole, open) = (drawing.extract()?, unnamed(drawing, "IN").extract()?);
        for port in ["gnd", "GND"] {
            let schematic = vss.replace("vdd vss\n", &format!("vdd vss {port}\n"));
            for (layout, text, basis) in [
                (&whole, &schematic, Basis::Match),
                (&open, &schematic, Basis::ExceptPorts),
                (&open, &schematic.replace("W=0.24u", "W=0.3u"), Basis::Connections),
                (&whole, &with_another(&schematic), Basis::NamedNets),
            ] {
                let found = links_of(layout, text)?;
                assert_eq!((found.basis(), found.findings()), (basis, 0), "{label} {text}");
                assert_ground(&found, &[label], port);
                assert_eq!(net(&found, "vss"), (vec!["VSS"], vec!["vss"]));
            }
        }
    }
    Ok(())
}

/// The ports of a view name their nets, and a net that is no port keeps the name that its label has.
#[test]
fn a_view_with_ports_keeps_the_spelling_of_the_label() -> Result<()> {
    for (label, more, spelled) in
        [("gnd", None, "gnd"), ("GND", None, "GND"), ("0", None, "0"), ("0", Some("Gnd"), "Gnd"), ("gnd", Some("Gnd"), "gnd")]
    {
        let ports: Vec<&str> = ["IN", "OUT", "VDD"].into_iter().chain(more).collect();
        let layout = with_ports(&grounded(&[label]), &ports)?;
        assert_eq!(layout.findings(), []);
        for (port, ground) in [("", "0"), ("gnd", "gnd")] {
            let schematic = grounded_netlist(port, "gnd", "0");
            let basis = if port.is_empty() == more.is_none() { Basis::Match } else { Basis::ExceptPorts };
            for (text, basis) in [(&schematic, basis), (&with_another(&schematic), Basis::NamedNets)] {
                let found = links_of(&layout, text)?;
                assert_eq!(found.basis(), basis, "{label} {more:?} {port:?}");
                assert_ground(&found, &[spelled], ground);
                assert_eq!(device(&found, "MN"), (vec!["M_100_0"], vec!["MN"], false));
            }
        }
    }
    Ok(())
}

/// The layout joins a port gnd of a placed cell to vss as the instance says, and so do the links.
#[test]
fn a_port_gnd_of_a_placed_cell_is_the_net_that_its_instance_connects() -> Result<()> {
    let schematic = |supply: &str| {
        format!(
            "m\n.subckt top in out vdd {supply}\nX1 in out vdd {supply} cell\n.ends\n.subckt cell a y vp gnd\n\
             XP y a vp vp pmos_low_vt w=0.3u l=150n\nMN y a gnd gnd nmos_core_model l=0.1u w=0.24u\n.ends\n"
        )
    };
    for (label, supply, is_other, basis) in [
        ("VSS", "vss", true, Basis::Match),
        ("gnd", "vss", true, Basis::ExceptPorts),
        ("gnd", "gnd", false, Basis::Match),
        ("0", "GND", false, Basis::Match),
        ("VSS", "gnd", false, Basis::ExceptPorts),
    ] {
        let layout = grounded(&[label]).extract()?;
        let text = netlist(&schematic(supply));
        let (report, found) = correspond(&layout, Source { netlist: &text, top: "top" }, &CompareOptions::default())?;
        assert_eq!(!report.ground_ports.is_empty(), is_other, "{label} {supply}");
        assert_eq!((found.basis(), net(&found, supply)), (basis, (vec![label], vec![supply])));
        assert_eq!(device(&found, "M.X1.MN"), (vec!["M_100_0"], vec!["M.X1.MN"], false));
        // By names alone, the port says nothing: what counts is the net it is on.
        let found = links_of(&layout, &with_another(&schematic(supply)))?;
        assert_eq!(found.basis(), Basis::NamedNets);
        if basis == Basis::Match {
            assert_eq!(net(&found, supply), (vec![label], vec![supply]));
            assert_eq!(device(&found, "M.X1.MN").0, ["M_100_0"]);
        } else {
            assert_eq!(
                (found.net(Side::Layout, label), found.net(Side::Schematic, supply)),
                (none(Unlinked::Undetermined), none(Unlinked::Undetermined))
            );
            assert_eq!(found.device(Side::Schematic, "M.X1.MN"), none(Unlinked::Undetermined));
        }
    }
    Ok(())
}
