//! Leading from a drawn schematic to a drawn layout and back, on projects that start empty.

use siliconcraft_lvs::{ParallelTransistors, ParameterRule, Reduction, Verdict};

use super::*;
use crate::cross_probe::{COMPARISONS, Limits, OUTLINES};
use kit::*;

mod fingers;
mod ground;
mod kit;
mod placing;
mod random;

type TestResult<T = ()> = std::result::Result<T, Box<dyn std::error::Error>>;

const N: Fet = Fet { in_well: false, w: 240, l: 100 };
const WIDE: Fet = Fet { w: 480, ..N };
/// Far more steps than it takes to find the shapes of one channel, and far fewer than a thousand of them have.
const NEAR: usize = 100;
const P: Fet = Fet { in_well: true, w: 300, l: 150 };

/// The inverter in both editors.
fn drawn_inverter() -> TestResult<(Chip, ViewId, ViewId)> {
    let mut chip = Chip::new()?;
    let schematic = draw_inverter(&mut chip, "INV")?;
    let layout = chip.layout("INV", inverter(), &[])?;
    Ok((chip, layout, schematic))
}

fn placed_net(name: &str, number: usize, bounds: Rect) -> PlacedNet {
    PlacedNet { name: name.into(), place: Some(NetPlace::Conductors(number)), bounds: Some(bounds) }
}

/// The number of a net in the extraction by its name.
fn number(probe: &CrossProbe, name: &str) -> usize {
    match probe.extraction().net(name) {
        Some(NetPlace::Conductors(net)) => net,
        other => panic!("{name} is {other:?}"),
    }
}

#[test]
fn an_inverter_from_an_empty_project_leads_both_ways() -> TestResult {
    let (chip, layout, schematic) = drawn_inverter()?;
    let session = &chip.session;
    let probe = chip.probe(layout, schematic)?;
    assert_eq!((probe.basis(), probe.views(), probe.provenance().revision), (Basis::Match, (layout, schematic), chip.base()));
    assert!(probe.report().matched());

    let (mn, mp) = (chip.path(schematic, "MN"), chip.path(schematic, "MP"));
    let expected = [
        (&mn, "nmos_core", "M_100_0", rect(100, 0, 200, 240), p(200, 100)),
        (&mp, "pmos_low_vt", "XM_100_600", rect(100, 600, 250, 900), p(110, 890)),
    ];
    let mut links = Vec::new();
    for (path, device, name, channel, inside) in expected {
        let answer = session.probe_instance(&probe, path)?;
        let placed = PlacedDevice { name: name.into(), device: device.into(), active: ACTIVE, gate: GATE, channel };
        let drawn = DrawnDevice { path: path.clone(), device: device.into(), channels: Some(1) };
        let link = DeviceLink {
            basis: Basis::Match,
            findings: 0,
            bulk_open: false,
            other_type: false,
            layout: vec![vec![placed.clone()]],
            schematic: vec![vec![drawn]],
        };
        assert_eq!(answer, InstanceAnswer { links: vec![link.clone()], unlinked: vec![], bounds: Some(channel), complete: true, meant: None });
        assert!(answer.is_certain() && link.is_certain());
        // The way back, from a point of the channel.
        let back = session.probe_point(&probe, inside)?;
        assert_eq!((back.here, back.links), (vec![placed], vec![link.clone()]));
        links.push(link);
    }
    let all = session.probe_instance(&probe, &[])?;
    assert_eq!(all, InstanceAnswer { links, unlinked: vec![], bounds: Some(rect(100, 0, 250, 900)), complete: true, meant: None });

    for (name, bounds) in
        [("IN", rect(100, -20, 250, 920)), ("OUT", rect(200, 0, 350, 900)), ("VDD", rect(0, 600, 900, 1060)), ("VSS", rect(0, -200, 900, 240))]
    {
        let (place, counterpart) = session.probe_net(&probe, &net(&[], name))?;
        let number = number(&probe, name);
        let link = NetLink { basis: Basis::Match, findings: 0, layout: vec![placed_net(name, number, bounds)], schematic: vec![net(&[], name)] };
        assert_eq!((place, linked(counterpart.clone())), (net(&[], name), link));
        assert!(counterpart.is_certain());
        // Each conductor of the net leads back to it, among the nets of the shape.
        for shape in &probe.extraction().connectivity().nets()[number].shapes {
            let back = session.probe_shape(&probe, shape)?;
            assert!(back.nets.contains(&(vec![shape.layer], placed_net(name, number, bounds), counterpart.clone())), "{shape:?}");
        }
    }
    Ok(())
}

#[test]
fn a_point_gives_everything_that_is_there() -> TestResult {
    let (mut chip, layout, schematic) = drawn_inverter()?;
    let probe = chip.probe(layout, schematic)?;
    let on = |answer: &PlaceAnswer| {
        let here = answer.here.iter().map(|device| device.name.clone()).collect::<Vec<_>>();
        (here, answer.nets.iter().map(|(layers, net, _)| (layers.clone(), net.name.clone())).collect::<Vec<_>>())
    };
    let at = |x, y| chip.session.probe_point(&probe, p(x, y));
    // On the edge of the channel, the drain begins and the gate is not over yet.
    let edge = at(200, 100)?;
    assert_eq!(on(&edge), (vec!["M_100_0".into()], vec![(vec![ACTIVE], "OUT".into()), (vec![GATE], "IN".into())]));
    assert!(edge.is_certain());
    let gate = at(150, 400)?;
    assert_eq!(on(&gate), (vec![], vec![(vec![GATE], "IN".into())]));
    assert!(gate.is_certain() && gate.links.is_empty());
    // Under a contact, one net has two layers.
    assert_eq!(on(&at(30, 30)?), (vec![], vec![(vec![ACTIVE, METAL1], "VSS".into())]));
    for (x, y) in [(5000, 5000), (i64::MIN, i64::MIN), (i64::MAX, i64::MAX), (i64::MIN, i64::MAX)] {
        let nothing = at(x, y)?;
        assert_eq!(on(&nothing), (vec![], vec![]));
        assert!(!nothing.is_certain());
    }

    // Two pieces of metal that meet at a corner stay two nets, and both are given.
    chip.run(
        [boxed(3000, 0, 3100, 100), boxed(3100, 100, 3200, 200)].map(|geometry| Command::AddShape { view: layout, layer: METAL1, geometry }).into(),
    )?;
    let probe = chip.probe(layout, schematic)?;
    let corner = chip.session.probe_point(&probe, p(3100, 100))?;
    assert_eq!(corner.nets.len(), 2);
    for (_, piece, counterpart) in &corner.nets {
        assert_eq!((counterpart, piece.bounds.is_some()), (&NetCounterpart::None(NoLink::NotCompared), true));
    }
    assert!(!corner.is_certain());
    // The circuit still matches, so what is not that metal is as certain as before.
    assert!(chip.session.probe_point(&probe, p(200, 100))?.is_certain());
    Ok(())
}

/// Two inverters in a row, as two placed cells and as one flat drawing.
#[test]
fn two_stages_have_the_same_links_drawn_flat_and_in_cells() -> TestResult {
    let mut chip = Chip::new()?;
    draw_inverter(&mut chip, "INV")?;
    // The first output has the name of a pin of the second stage. They are other nets, and the top has an `IN` too.
    let ports = "IN OUT VDD VSS";
    let schematic = chip.schematic("BUF", ports, &[("X1", "INV", "", "IN mid VDD VSS"), ("X2", "INV", "", "mid OUT VDD VSS")])?;
    chip.schematic("FLATBUF", "IN OUT VDD VSS", &[("MA", "nmos_core", "w=1u l=1u", "OUT IN VSS VSS")])?;

    // Without the label IN and OUT of the stages, which are wrong for the row.
    let labels = |text: &str| matches!(text, "IN" | "OUT");
    let bare = |shapes: Shapes| shapes.into_iter().filter(|(_, geometry)| !matches!(geometry, Geometry::Label { text, .. } if labels(text)));
    let stage: Shapes = bare(inverter()).collect();
    chip.layout("INV", stage.clone(), &[])?;
    // The output of the first runs on at the height of the second gate, and lands on it beside its channel.
    let link = [
        (METAL1, boxed(240, 380, 1200, 420)),
        (CONTACT, boxed(1140, 390, 1160, 410)),
        (METAL1, boxed(900, -200, 1200, -100)),
        (METAL1, boxed(900, 1000, 1200, 1060)),
        (METAL1, label(300, -150, "VSS")),
        (METAL1, label(300, 1030, "VDD")),
        (GATE, label(150, 400, "IN")),
        (METAL1, label(1270, 450, "OUT")),
    ];
    let cells = chip.layout("BUF", link.to_vec(), &[("INV", "left", at(0, 0), None), ("INV", "right", at(1000, 0), None)])?;
    let copy = stage.iter().filter_map(|(layer, geometry)| match geometry {
        Geometry::Rect(area) => Some((*layer, Geometry::Rect(moved(&at(1000, 0), *area)))),
        _ => None,
    });
    let flat = chip.layout("FLATBUF", stage.iter().cloned().chain(copy).chain(link).collect(), &[])?;

    for layout in [cells, flat] {
        let probe = chip.probe(layout, schematic)?;
        assert!(probe.report().matched(), "{:?}", probe.report().verdict);
        for (instance, name, bounds) in [
            ("X1/MN", "M_100_0", rect(100, 0, 200, 240)),
            ("X1/MP", "XM_100_600", rect(100, 600, 250, 900)),
            ("X2/MN", "M_1100_0", rect(1100, 0, 1200, 240)),
            ("X2/MP", "XM_1100_600", rect(1100, 600, 1250, 900)),
        ] {
            let answer = chip.session.probe_instance(&probe, &chip.path(schematic, instance))?;
            assert_eq!(chip.members(&probe, &answer.links[0]), [[name.to_owned()], [instance.to_owned()]]);
            assert_eq!((answer.bounds, answer.is_certain()), (Some(bounds), true));
        }
        let block = chip.session.probe_instance(&probe, &chip.path(schematic, "X2"))?;
        assert_eq!((block.links.len(), block.bounds, block.is_certain()), (2, Some(rect(1100, 0, 1250, 900)), true));

        // A pin of a stage is the net outside, whatever the top calls its own.
        let (x1, x2) = (chip.path(schematic, "X1"), chip.path(schematic, "X2"));
        for (asked, outermost) in [((&x1, "IN"), "IN"), ((&x2, "IN"), "mid"), ((&x1, "OUT"), "mid"), ((&x2, "OUT"), "OUT"), ((&x2, "VSS"), "VSS")] {
            let (place, counterpart) = chip.session.probe_net(&probe, &net(asked.0, asked.1))?;
            assert_eq!(place, net(&[], outermost));
            let link = linked(counterpart);
            assert!(link.is_certain() && link.schematic == [place]);
            assert_eq!(link.layout[0].name == outermost, outermost != "mid", "no label names the net inside");
        }
        let middle = linked(chip.session.probe_net(&probe, &net(&[], "mid"))?.1);
        assert_eq!(middle.layout[0].bounds, Some(rect(200, -20, 1250, 920)));
    }
    Ok(())
}

#[test]
fn a_layout_that_is_only_begun_leads_to_what_is_there() -> TestResult {
    let mut chip = Chip::new()?;
    let schematic = draw_inverter(&mut chip, "INV")?;
    let layout = chip.layout("INV", half_inverter(), &[])?;
    let probe = chip.probe(layout, schematic)?;
    let (mn, mp) = (chip.path(schematic, "MN"), chip.path(schematic, "MP"));
    let answer = chip.session.probe_instance(&probe, &mn)?;
    let link = &answer.links[0];
    assert_eq!((link.basis, link.findings, link.bulk_open), (Basis::NamedNets, 1, true));
    assert_eq!(chip.members(&probe, link), [["M_100_0"], ["MN"]]);
    assert_eq!((answer.bounds, answer.complete, answer.is_certain()), (Some(rect(100, 0, 200, 240)), true, false));
    let missing = |probe: &CrossProbe| -> Result<_> { Ok(chip.session.probe_instance(probe, &mp)?.unlinked) };
    let device = DrawnDevice { path: mp.clone(), device: "pmos_low_vt".into(), channels: Some(1) };
    assert_eq!(missing(&probe)?, [(device.clone(), NoLink::NoneOfModel)]);
    let whole = chip.session.probe_instance(&probe, &[])?;
    assert_eq!((whole.links.len(), whole.unlinked.len(), whole.bounds, whole.complete), (1, 1, answer.bounds, false));
    // The substrate has no tap, so it is a net without a place among the conductors.
    let output = linked(chip.session.probe_net(&probe, &net(&[], "OUT"))?.1);
    assert_eq!((output.basis, output.layout[0].name.as_str(), output.is_certain()), (Basis::NamedNets, "OUT", false));

    // A bent gate may be the missing one, and then it is not called missing.
    let bent = [(ACTIVE, boxed(3000, 0, 3300, 240)), (GATE, boxed(3100, -20, 3200, 120)), (GATE, boxed(3150, 100, 3250, 260))];
    chip.run(bent.map(|(layer, geometry)| Command::AddShape { view: layout, layer, geometry }).into())?;
    let probe = chip.probe(layout, schematic)?;
    assert_eq!(chip.session.probe_instance(&probe, &mp)?.unlinked, [(device, NoLink::Undetermined)]);
    assert_eq!(chip.session.probe_instance(&probe, &mn)?.links[0].findings, 2);
    Ok(())
}

/// One instance and its fingers, and two instances that share them.
#[test]
fn merged_fingers_are_one_device_only_if_the_comparison_merged_them() -> TestResult {
    let mut chip = Chip::new()?;
    let net_list = "Y A VSS VSS";
    let one = chip.schematic("ONE", "Y A VSS", &[("M1", "nmos_core", "w=960n l=100n", net_list)])?;
    let folded = chip.schematic("FOLDED", "Y A VSS", &[("M1", "nmos_core", "w=240n l=100n m=4", net_list)])?;
    let two = chip.schematic("TWO", "Y A VSS", &[("M1", "nmos_core", "w=480n l=100n", net_list), ("M2", "nmos_core", "w=480n l=100n", net_list)])?;
    let block = chip.schematic("BLOCK", "Y A VSS", &[("X1", "TWO", "", "Y A VSS")])?;
    let layout = chip.layout("ONE", row(&[(N, "Y A VSS"); 4], "Y A VSS"), &[])?;
    let merged = |schematic, parallel_transistors| {
        let options = CompareOptions { reduction: Reduction { parallel_transistors, ..Reduction::default() }, ..CompareOptions::default() };
        chip.session.cross_probe(layout, schematic, &options)
    };
    let fingers = ["M_100_0", "M_5100_0", "M_10100_0", "M_15100_0"];
    for (schematic, how) in [(one, ParallelTransistors::AddWidths), (folded, ParallelTransistors::AddMultipliers)] {
        let probe = merged(schematic, how)?;
        let answer = chip.session.probe_instance(&probe, &chip.path(schematic, "M1"))?;
        assert_eq!(chip.members(&probe, &answer.links[0]), [[fingers.join("+")], ["M1".to_owned()]]);
        assert_eq!((answer.bounds, answer.is_certain(), answer.links[0].is_certain()), (Some(rect(100, 0, 15200, 240)), true, true));
        let finger = chip.session.probe_point(&probe, p(5150, 100))?;
        assert!(finger.is_certain() && finger.here[0].name == "M_5100_0" && finger.links == answer.links);
    }

    // Without merging the widths differ. No finger is named as the one.
    let probe = chip.probe(layout, one)?;
    let answer = chip.session.probe_instance(&probe, &chip.path(one, "M1"))?;
    assert_eq!(chip.members(&probe, &answer.links[0]), [fingers.map(str::to_owned).to_vec(), vec!["M1".to_owned()]]);
    assert_eq!((answer.links[0].basis, answer.complete, answer.is_certain()), (Basis::NamedNets, false, false));
    assert!(!answer.links[0].other_type, "four of a device and one of the same");

    // Which finger is whose is unknown, but together they are the block.
    let probe = merged(two, ParallelTransistors::AddWidths)?;
    let answer = chip.session.probe_instance(&probe, &chip.path(two, "M1"))?;
    assert_eq!(chip.members(&probe, &answer.links[0]), [[fingers.join("+")], ["M1+M2".to_owned()]]);
    assert!(answer.links[0].is_match() && !answer.links[0].is_certain());
    assert_eq!((answer.bounds, answer.complete), (None, false));
    assert!(chip.session.probe_instance(&probe, &[])?.is_certain());
    assert!(!chip.session.probe_point(&probe, p(5150, 100))?.is_certain());
    let probe = merged(block, ParallelTransistors::AddWidths)?;
    let answer = chip.session.probe_instance(&probe, &chip.path(block, "X1"))?;
    assert_eq!((answer.bounds, answer.is_certain()), (Some(rect(100, 0, 15200, 240)), true));
    Ok(())
}

/// Two equal devices or blocks in parallel cannot be told apart, and what stands around both can.
#[test]
fn equal_blocks_in_parallel_are_a_group() -> TestResult {
    let mut chip = Chip::new()?;
    chip.schematic(
        "STAGE",
        "Y A VDD VSS",
        &[("MN", "nmos_core", "w=240n l=100n", "Y A VSS VSS"), ("MP", "pmos_low_vt", "w=300n l=150n", "Y A VDD VDD")],
    )?;
    let nets = "Y A VDD VSS";
    chip.schematic("PAIR", nets, &[("X1", "STAGE", "", nets), ("X2", "STAGE", "", nets)])?;
    let top = chip.schematic("TOP", nets, &[("XP", "PAIR", "", nets), ("M9", "nmos_core", "w=480n l=100n", "Y A VSS VSS")])?;
    let fets = [(P, "Y A VDD VDD"), (N, "Y A VSS"), (WIDE, "Y A VSS"), (N, "Y A VSS"), (P, "Y A VDD VDD")];
    let layout = chip.layout("TOP", row(&fets, nets), &[])?;
    let probe = chip.probe(layout, top)?;
    let of = |names: &str| chip.session.probe_instance(&probe, &chip.path(top, names));
    let stage = of("XP/X1")?;
    let both = [[vec!["M_5100_0", "M_15100_0"], vec!["XP/X1/MN", "XP/X2/MN"]], [vec!["XM_100_0", "XM_20100_0"], vec!["XP/X1/MP", "XP/X2/MP"]]];
    let members: Vec<_> = stage.links.iter().map(|link| chip.members(&probe, link)).collect();
    assert_eq!(members, both.map(|sides| sides.map(|side| side.into_iter().map(str::to_owned).collect::<Vec<_>>())));
    assert_eq!((stage.bounds, stage.complete, stage.is_certain()), (None, false, false));
    assert_eq!(of("XP/X2")?, stage, "the other one has the same answer");
    let pair = of("XP")?;
    assert_eq!((&pair.links, pair.bounds, pair.is_certain()), (&stage.links, Some(rect(100, 0, 20250, 300)), true));
    // What is not in the symmetric part is certain, although the comparison had to guess somewhere.
    let other = of("M9")?;
    assert_eq!((other.bounds, other.is_certain(), other.links[0].is_certain()), (Some(rect(10100, 0, 10200, 480)), true, true));
    // One point of a member lists the group, and says which one is there.
    let here = chip.session.probe_point(&probe, p(150, 100))?;
    assert_eq!((here.here[0].name.as_str(), &here.links[0], here.is_certain()), ("XM_100_0", &stage.links[1], false));
    Ok(())
}

#[test]
fn what_is_missing_extra_or_not_recognised_is_told_apart() -> TestResult {
    let mut chip = Chip::new()?;
    let parts = [("M1", "nmos_core", "w=240n l=100n", "Y A VSS VSS"), ("R1", "gate_resistor", "w=1u l=1u", "Y A")];
    let schematic = chip.schematic("CELL", "Y A VSS", &parts)?;
    // A wire on its own, and one more in the layout.
    let (from, to) = (Anchor::At(p(0, 9000)), Anchor::At(p(400, 9000)));
    chip.session.draw_wire(schematic, &from, &to, chip.base(), Origin::Person)?;
    let nets = chip.session.schematic_nets(schematic)?;
    let wire = nets.nets.iter().find(|net| net.pins.is_empty() && net.ports.is_empty()).and_then(|net| net.name.single()).ok_or("no wire")?;
    let mut shapes = row(&[(N, "Y A VSS"), (P, "Y A VSS VSS")], "Y A VSS");
    shapes.push((METAL2, boxed(0, -9000, 100, -8900)));
    let layout = chip.layout("CELL", shapes, &[])?;
    let probe = chip.probe(layout, schematic)?;
    let answer = chip.session.probe_instance(&probe, &chip.path(schematic, "R1"))?;
    let resistor = DrawnDevice { path: chip.path(schematic, "R1"), device: "gate_resistor".into(), channels: None };
    assert_eq!(
        answer,
        InstanceAnswer { links: vec![], unlinked: vec![(resistor, NoLink::NotExtracted)], bounds: None, complete: false, meant: None }
    );
    let answer = chip.session.probe_instance(&probe, &chip.path(schematic, "M1"))?;
    assert_eq!((answer.links[0].basis, answer.complete, answer.is_certain()), (Basis::NamedNets, true, false));
    let extra = chip.session.probe_point(&probe, p(5150, 100))?;
    assert_eq!((extra.here.len(), extra.unlinked[0].1, extra.is_certain()), (1, NoLink::NoneOfModel, false));

    let none = |net: SchematicNetPlace| chip.session.probe_net(&probe, &net).map(|(_, counterpart)| counterpart);
    assert_eq!(none(net(&[], wire))?, NetCounterpart::None(NoLink::NotCompared));
    let metal = chip.session.probe_point(&probe, p(50, -8950))?;
    assert_eq!((metal.nets.len(), &metal.nets[0].2), (1, &NetCounterpart::None(NoLink::NotCompared)));
    Ok(())
}

/// Models are what is compared. Two devices of the PDK with one model are not the same device.
#[test]
fn another_device_with_the_same_model_is_no_certain_counterpart() -> TestResult {
    let mut chip = Chip::new()?;
    let technology = chip.session.technology.as_mut().ok_or("no technology")?;
    let nmos = technology.devices.iter().find(|device| device.name == "nmos_core").ok_or("no device")?.clone();
    technology.devices.push(siliconcraft_pdk::DeviceDef { name: "nmos_twin".into(), layout: None, ..nmos });
    let schematic = chip.schematic("CELL", "Y A VSS", &[("M1", "nmos_twin", "w=240n l=100n", "Y A VSS VSS")])?;
    let layout = chip.layout("CELL", row(&[(N, "Y A VSS")], "Y A VSS"), &[])?;
    let probe = chip.probe(layout, schematic)?;
    assert!(probe.report().matched() && probe.extraction().scope().unrecognised.iter().any(|other| other.device == "nmos_twin"));
    // The twin has no layout of its own, and the comparison still found its counterpart. Both ways say so.
    let answer = chip.session.probe_instance(&probe, &chip.path(schematic, "M1"))?;
    let link = &answer.links[0];
    assert_eq!((link.basis, link.other_type, link.is_match(), answer.complete, answer.is_certain()), (Basis::Match, true, false, true, false));
    assert_eq!((link.layout[0][0].device.as_str(), link.schematic[0][0].device.as_str()), ("nmos_core", "nmos_twin"));
    assert_eq!(chip.session.probe_point(&probe, p(150, 100))?.links, answer.links);
    Ok(())
}

/// A group with both of two devices that share a model on each side can still have too many of one of them.
#[test]
fn a_block_with_too_few_of_a_device_is_not_certain() -> TestResult {
    let twin_under_marker = |technology: &mut Technology| -> TestResult {
        let nmos = technology.devices.iter().find(|device| device.name == "nmos_core").ok_or("no device")?;
        let mut twin = siliconcraft_pdk::DeviceDef { name: "nmos_twin".into(), ..nmos.clone() };
        twin.layout.as_mut().ok_or("no layout")?.markers.push(LOW_VT);
        technology.devices.push(twin);
        Ok(())
    };
    let merge = Reduction { parallel_transistors: ParallelTransistors::AddWidths, ..Reduction::default() };
    let merged = CompareOptions { reduction: merge, ..CompareOptions::default() };
    // What is drawn and what is asked for, each with whether it is the twin. All are in parallel.
    let (core, twin) = ((N, false), (N, true));
    let (wide_core, wide_twin) = ((WIDE, false), (WIDE, true));
    for (options, drawn, asked, is_same) in [
        (CompareOptions::default(), vec![core, core, twin], vec![twin, core, core], true),
        (CompareOptions::default(), vec![core, core, twin], vec![core, twin, twin], false),
        (merged.clone(), vec![twin, twin], vec![wide_twin], true),
        (merged.clone(), vec![core, wide_twin], vec![wide_core, twin], false),
    ] {
        let mut chip = Chip::new()?;
        twin_under_marker(chip.session.technology.as_mut().ok_or("no technology")?)?;
        let name = |is_twin: bool| if is_twin { "nmos_twin" } else { "nmos_core" };
        let parts: Vec<_> = asked.iter().enumerate().map(|(at, (fet, is_twin))| (format!("M{at}"), name(*is_twin), fet.parameters())).collect();
        let parts: Vec<_> = parts.iter().map(|(part, device, values)| (part.as_str(), *device, values.as_str(), "Y A VSS VSS")).collect();
        let schematic = chip.schematic("CELL", "Y A VSS", &parts)?;
        let mut shapes = row(&drawn.iter().map(|(fet, _)| (*fet, "Y A VSS")).collect::<Vec<_>>(), "Y A VSS");
        for (at, (fet, _)) in drawn.iter().enumerate().filter(|(_, (_, is_twin))| *is_twin) {
            let x = 5000 * at as i64;
            shapes.push((LOW_VT, boxed(x - 30, -30, x + fet.l + 230, fet.w + 30)));
        }
        let layout = chip.layout("CELL", shapes, &[])?;
        let probe = chip.session.cross_probe(layout, schematic, &options)?;
        assert!(probe.report().matched(), "{:?}", probe.report().verdict);
        let answer = chip.session.probe_instance(&probe, &[])?;
        assert_eq!((answer.links.len(), answer.complete), (1, true));
        assert_eq!((answer.links[0].other_type, answer.is_certain()), (!is_same, is_same), "{drawn:?} for {asked:?}");
    }
    Ok(())
}

/// All eight ways to place a cell, and an array whose columns and rows are not at right angles.
#[test]
fn boxes_are_where_the_placements_put_them() -> TestResult {
    use Rotation::{R0, R90, R180, R270};
    let mut chip = Chip::new()?;
    let tall = Fet { in_well: false, w: 600, l: 150 };
    // The channel of the leaf is (0, 0) to (150, 600).
    let leaf = tall.shapes().into_iter().filter_map(|(layer, geometry)| match geometry {
        Geometry::Rect(area) => Some((layer, Geometry::Rect(moved(&at(-100, 0), area)))),
        _ => None,
    });
    chip.layout("LEAF", leaf.collect(), &[])?;
    let parts = [("M1", "nmos_core", "w=600n l=150n", "D G S B")];
    let schematic = chip.schematic("TOP", "D G S B", &parts)?;
    let offset = p(10_000, 5_000);
    let table = [
        (false, R0, rect(10_000, 5_000, 10_150, 5_600)),
        (false, R90, rect(9_400, 5_000, 10_000, 5_150)),
        (false, R180, rect(9_850, 4_400, 10_000, 5_000)),
        (false, R270, rect(10_000, 4_850, 10_600, 5_000)),
        (true, R0, rect(10_000, 4_400, 10_150, 5_000)),
        (true, R90, rect(10_000, 5_000, 10_600, 5_150)),
        (true, R180, rect(9_850, 5_000, 10_000, 5_600)),
        (true, R270, rect(9_400, 4_850, 10_000, 5_000)),
    ];
    for (index, (mirror_x, rotation, channel)) in table.into_iter().enumerate() {
        let transform = Transform { mirror_x, rotation, offset };
        let layout = chip.layout(&format!("ONE{index}"), vec![], &[("LEAF", "it", transform, None)])?;
        let probe = chip.probe(layout, schematic)?;
        let found: Vec<_> = probe.extraction().devices().iter().map(|device| device.channel).collect();
        assert_eq!(found, [channel], "{transform:?}");
        // Nothing is labelled, and one of a model stands against one, so this rests on connections alone.
        let corner = chip.session.probe_point(&probe, channel.max)?;
        assert_eq!(corner.here[0].channel, channel);
        let shapes = chip.session.channel_shapes(&probe, &corner.here[0].name)?;
        assert!(shapes.len() == 2 && shapes.iter().all(|shape| shape.path.len() == 1));
    }

    let array = ArraySpec { columns: 3, rows: 2, column_pitch: p(4_000, 70), row_pitch: p(500, -3_000) };
    let mirrored = Transform { mirror_x: true, rotation: R0, offset };
    let layout = chip.layout("ARRAY", vec![], &[("LEAF", "bank", mirrored, Some(array))])?;
    let probe = chip.probe(layout, schematic)?;
    assert_eq!(probe.extraction().devices().len(), 6);
    for (column, row) in (0..3).flat_map(|column| (0..2).map(move |row| (column, row))) {
        let (x, y) = (10_000 + 4_000 * i64::from(column) + 500 * i64::from(row), 4_400 + 70 * i64::from(column) - 3_000 * i64::from(row));
        let there = chip.session.probe_point(&probe, p(x + 75, y + 1))?;
        assert_eq!((there.here[0].channel, there.here[0].name.clone()), (rect(x, y, x + 150, y + 600), format!("M_{x}_{y}")));
        let shapes = chip.session.channel_shapes(&probe, &there.here[0].name)?;
        assert_eq!(shapes.iter().map(|shape| shape.layer).collect::<Vec<_>>(), [ACTIVE, GATE]);
        assert!(shapes.iter().all(|shape| (shape.path[0].column, shape.path[0].row) == (column, row)));
        for shape in &shapes {
            assert_eq!(chip.session.probe_shape(&probe, shape)?.here, there.here, "each element has its own");
        }
    }
    Ok(())
}

#[test]
fn a_shape_leads_to_its_channels_and_a_channel_to_its_shapes() -> TestResult {
    let mut chip = Chip::new()?;
    let schematic = chip.schematic("CELL", "A B", &[("M1", "nmos_core", "w=300n l=100n", "A B A B")])?;
    chip.layout("BAR", vec![(GATE, boxed(0, 0, 100, 1000))], &[])?;
    let layers = &mut chip.session.technology.as_mut().ok_or("no technology")?.layers;
    let marker = layers.iter().find(|layer| layer.id == LOW_VT).ok_or("no marker")?.clone();
    layers.push(siliconcraft_pdk::LayerDef { id: LayerId(40), name: "notes".into(), ..marker });
    let round = siliconcraft_geometry::Path { points: vec![p(0, -900), p(500, -900)], width: 40, end: PathEnd::Round };
    let ell = Polygon { points: [(4000, 0), (4700, 0), (4700, 100), (4100, 100), (4100, 900), (4000, 900)].map(|(x, y)| p(x, y)).into() };
    let foot = Polygon { points: [(2000, -200), (2500, -200), (2500, -100), (2200, -100), (2200, 300), (2000, 300)].map(|(x, y)| p(x, y)).into() };
    let shapes = [
        (NPLUS, boxed(-50, -250, 5000, 1000)),
        // One piece of active under two gates, one of which is in a cell of its own and also crosses the next piece.
        (ACTIVE, boxed(0, 0, 900, 300)),
        (GATE, boxed(200, -20, 300, 320)),
        (ACTIVE, boxed(0, 500, 900, 800)),
        // Active in three pieces side by side. The middle one is wholly under the gate. The first is an L that ends at
        // the channel, with its box around it.
        (ACTIVE, Geometry::Polygon(foot)),
        (ACTIVE, boxed(2200, 0, 2300, 300)),
        (ACTIVE, boxed(2300, 0, 2500, 300)),
        (GATE, boxed(2200, -20, 2300, 320)),
        // The box of an L is around a transistor that the L has no part in.
        (ACTIVE, Geometry::Polygon(ell)),
        (ACTIVE, boxed(4300, 400, 4600, 700)),
        (GATE, boxed(4400, 380, 4500, 720)),
        // A round end can be drawn on a layer that no one reads.
        (LayerId(40), Geometry::Path(round)),
        // Metal over a channel has no part in it.
        (METAL2, boxed(150, -50, 350, 350)),
    ];
    let layout = chip.layout("CELL", shapes.to_vec(), &[("BAR", "bar", at(600, -100), None)])?;
    let probe = chip.probe(layout, schematic)?;
    let view = chip.session.database()?.view(layout)?;
    let shape = |index: usize| {
        let shape = view.shapes.values().nth(index).unwrap();
        PlacedShape { path: vec![], shape: shape.id, layer: shape.layer }
    };
    let bar_view = chip.session.find_layout(LIBRARY, "BAR")?;
    let bar = PlacedShape {
        path: vec![PathStep { instance: view.instances.values().next().ok_or("no bar")?.id, column: 0, row: 0 }],
        shape: chip.session.database()?.view(bar_view)?.shapes.values().next().ok_or("no gate")?.id,
        layer: GATE,
    };
    let of = |shape: &PlacedShape| -> Result<_> {
        let answer = chip.session.probe_shape(&probe, shape)?;
        Ok((answer.here.into_iter().map(|device| device.name).collect::<Vec<_>>(), answer.nets.len()))
    };
    let names = |names: &[&str]| names.iter().map(|name| (*name).to_owned()).collect::<Vec<_>>();
    assert_eq!(of(&shape(1))?, (names(&["M_200_0", "M_600_0"]), 3), "source, middle and drain");
    assert_eq!(of(&bar)?, (names(&["M_600_0", "M_600_500"]), 1));
    assert_eq!(of(&shape(5))?, (names(&["M_2200_0"]), 0), "a covered piece is on no net");
    assert_eq!(of(&shape(4))?, (names(&[]), 1));
    assert_eq!(of(&shape(8))?, (names(&[]), 1));
    assert_eq!(of(&shape(12))?, (names(&[]), 1));
    // Without a net there is still a transistor that nothing in the schematic is known to stand for.
    let covered = chip.session.probe_shape(&probe, &shape(5))?;
    assert_eq!((covered.unlinked.len(), covered.is_certain()), (1, false));
    assert_eq!(chip.session.channel_shapes(&probe, "m_600_0")?, [shape(1), bar.clone()]);
    assert_eq!(chip.session.channel_shapes(&probe, "M_600_500")?, [shape(3), bar.clone()]);
    assert_eq!(chip.session.channel_shapes(&probe, "M_2200_0")?, [shape(5), shape(7)]);
    assert_eq!(chip.session.channel_shapes(&probe, "M_4400_400")?, [shape(9), shape(10)]);

    let refused = [
        (shape(0), "on layer 3 neither conducts nor joins layers"),
        (PlacedShape { layer: GATE, ..shape(1) }, "is on layer 1 and not on 2"),
        (PlacedShape { shape: ShapeId(99_999), ..shape(1) }, "there is no shape 99999 at the path []"),
        (PlacedShape { path: vec![], ..bar.clone() }, "at the path []"),
        (PlacedShape { path: vec![PathStep { column: 1, ..bar.path[0] }], ..bar }, "column: 1"),
    ];
    for (shape, expected) in refused {
        let reason = reason(chip.session.probe_shape(&probe, &shape));
        assert!(reason.contains(expected), "{reason}");
    }
    assert!(reason(chip.session.channel_shapes(&probe, "M_1_1")).contains("no transistor \"M_1_1\""));
    Ok(())
}

/// An unfinished layout can have ports that nothing is drawn for.
#[test]
fn a_layout_port_without_a_net_is_named_and_spoils_no_answer() -> TestResult {
    let mut chip = Chip::new()?;
    let parts = [("MN", "nmos_core", "w=240n l=100n", "OUT IN VSS VSS"), ("MP", "pmos_low_vt", "w=300n l=150n", "OUT IN VDD VDD")];
    let schematic = chip.schematic("INV", "IN OUT VDD VSS EN SEL", &parts)?;
    let wire = rect(5000, 0, 5400, 100);
    let bias = vec![(METAL1, Geometry::Rect(wire)), (METAL1, label(5200, 50, "BIAS"))];
    // What is drawn beside the inverter, two more ports, and what the net EN leads to.
    let cases = [
        ("NONE", vec![], ["EN", "SEL"], Basis::Match, vec![("EN", None)]),
        ("ONE", bias.clone(), ["BIAS", "gnd"], Basis::ExceptPorts, vec![("gnd", None), ("BIAS", Some(wire))]),
        // The label puts the port on the net VSS, which keeps its name.
        (
            "SHORT",
            [bias, vec![(METAL1, label(700, -150, "gnd"))]].concat(),
            ["BIAS", "gnd"],
            Basis::ExceptPorts,
            vec![("gnd", None), ("BIAS", Some(wire))],
        ),
    ];
    for (name, beside, ports, basis, expected) in cases {
        let is_drawn = !beside.is_empty();
        let layout = chip.layout(name, [inverter(), beside].concat(), &[])?;
        for port in ["IN", "OUT", "VDD", "VSS"].into_iter().chain(ports) {
            chip.port(layout, port)?;
        }
        let probe = chip.probe(layout, schematic)?;
        assert_eq!(probe.basis(), basis, "{name}");
        let (_, counterpart) = chip.session.probe_net(&probe, &net(&[], "EN"))?;
        assert!(!counterpart.is_certain(), "{name}");
        let link = linked(counterpart);
        assert_eq!(link.layout.iter().map(|net| (&net.name[..], net.bounds)).collect::<Vec<_>>(), expected, "{name}");
        assert!(link.layout.iter().all(|net| net.place.is_some() == net.bounds.is_some()), "{link:?}");
        // The wire that is drawn leads to the same group.
        let answer = chip.session.probe_point(&probe, p(5200, 50))?;
        let nets: Vec<_> = answer.nets.into_iter().map(|(layers, net, to)| (layers, net.name, linked(to))).collect();
        assert_eq!(nets, if is_drawn { vec![(vec![METAL1], "BIAS".to_owned(), link)] } else { vec![] }, "{name}");
    }
    Ok(())
}

#[test]
fn a_label_is_no_shape_to_ask_about_and_a_loose_cut_is_on_nothing() -> TestResult {
    let (mut chip, layout, schematic) = drawn_inverter()?;
    let made = chip.run(vec![Command::AddShape { view: layout, layer: CONTACT, geometry: boxed(5000, 0, 5020, 20) }])?;
    let [Created::Shape(cut)] = made[..] else { return Err("no shape".into()) };
    let probe = chip.probe(layout, schematic)?;
    let label =
        chip.session.database()?.view(layout)?.shapes.values().find(|shape| matches!(shape.geometry, Geometry::Label { .. })).ok_or("none")?;
    let own = |shape, layer| PlacedShape { path: vec![], shape, layer };
    assert!(reason(chip.session.probe_shape(&probe, &own(label.id, label.layer))).contains("is a label"));
    let cut = chip.session.probe_shape(&probe, &own(cut, CONTACT))?;
    assert_eq!(cut, PlaceAnswer { here: vec![], links: vec![], unlinked: vec![], nets: vec![] });
    assert!(!cut.is_certain());
    // The cut is a finding, and with one nothing is certain although the rest matches.
    assert!(matches!(&probe.report().verdict, Verdict::Incomplete { findings: 1, .. }));
    let answer = chip.session.probe_instance(&probe, &chip.path(schematic, "MN"))?;
    assert_eq!((answer.links[0].basis, answer.links[0].findings, answer.complete, answer.is_certain()), (Basis::Match, 1, true, false));
    assert!(!chip.session.probe_net(&probe, &net(&[], "IN"))?.1.is_certain());
    Ok(())
}

#[test]
fn a_probe_that_is_out_of_date_is_refused_and_not_followed() -> TestResult {
    let (mut chip, layout, schematic) = drawn_inverter()?;
    let mn = chip.path(schematic, "MN");
    let probe = chip.probe(layout, schematic)?;
    let shape = probe.extraction().connectivity().nets()[0].shapes[0].clone();
    let asked = |session: &Session, probe: &CrossProbe| {
        // An object that is not there must not hide that the probe is old.
        let missing = PlacedShape { shape: ShapeId(99_999), ..shape.clone() };
        [
            is_stale(session.probe_instance(probe, &mn)),
            is_stale(session.probe_instance(probe, &[InstanceId(99_999)])),
            is_stale(session.probe_net(probe, &net(&[], "IN"))),
            is_stale(session.probe_net(probe, &net(&[], "nowhere"))),
            is_stale(session.probe_point(probe, p(0, 0))),
            is_stale(session.probe_shape(probe, &shape)),
            is_stale(session.probe_shape(probe, &missing)),
            is_stale(session.channel_shapes(probe, "M_100_0")),
            is_stale(session.channel_shapes(probe, "nothing")),
        ]
    };
    let current = [false; 9];
    let stale = [true; 9];
    assert_eq!(asked(&chip.session, &probe), current);
    chip.session.save()?;
    assert_eq!(asked(&chip.session, &probe), current, "saving changes no design");

    // An edit in a cell that neither view uses counts too: nobody has shown that it does not matter.
    let first = chip.base();
    chip.layout("OTHER", vec![], &[])?;
    assert_eq!(asked(&chip.session, &probe), stale);
    let reason = chip.session.probe_instance(&probe, &mn).unwrap_err().to_string();
    let expected = format!("it was made at revision {}, and the design is at revision {}", first.0, chip.base().0);
    assert!(reason.contains(&expected), "{reason}");
    // Undoing it brings back the design, at a later revision.
    while chip.session.database.views().count() > 5 && chip.session.undo()?.is_some() {}
    assert_eq!(asked(&chip.session, &probe), stale);

    let probe = chip.probe(layout, schematic)?;
    chip.run(vec![Command::AddShape { view: layout, layer: METAL2, geometry: boxed(0, 0, 9, 9) }])?;
    assert_eq!(asked(&chip.session, &probe), stale);
    chip.session.undo()?.ok_or("nothing to undo")?;
    assert_eq!(asked(&chip.session, &probe), stale);
    let undone = chip.probe(layout, schematic)?;
    assert_eq!(asked(&chip.session, &undone), current);
    chip.session.redo()?.ok_or("nothing to redo")?;
    assert_eq!(asked(&chip.session, &undone), stale);
    Ok(())
}

/// The number of a revision says nothing about another session.
#[test]
fn a_probe_of_another_session_is_refused_at_the_same_revision() -> TestResult {
    let (mut chip, layout, schematic) = drawn_inverter()?;
    chip.session.save()?;
    let (dir, package) = (chip.session.dir.clone(), chip.session.package.clone().ok_or("no package")?);
    let probe = chip.probe(layout, schematic)?;
    let again = Session::open_with_pdk(&dir, &package)?;
    assert_eq!(again.database()?, chip.session.database()?);
    let refused = again.probe_instance(&probe, &[]);
    assert!(matches!(&refused, Err(Refusal::Conflict { reason, .. }) if reason.contains("another session")), "{refused:?}");
    assert!(chip.session.probe_instance(&probe, &[])?.is_certain());
    // Nor does the probe of a session that is gone fit the next one.
    let old = again.cross_probe(layout, schematic, &CompareOptions::default())?;
    drop(again);
    for _ in 0..20 {
        assert!(is_stale(Session::open_with_pdk(&dir, &package)?.probe_instance(&old, &[])));
    }
    Ok(())
}

#[test]
fn what_is_not_in_the_schematic_is_refused_with_the_step() -> TestResult {
    let mut chip = Chip::new()?;
    draw_inverter(&mut chip, "INV")?;
    let top = chip.schematic("TOP", "IN OUT VDD VSS", &[("X1", "INV", "", "IN OUT VDD VSS")])?;
    let layout = chip.layout("TOP", inverter(), &[])?;
    let probe = chip.probe(layout, top)?;
    let x1 = chip.path(top, "X1");
    let missing = |path: &[InstanceId]| reason(chip.session.probe_instance(&probe, path));
    assert!(missing(&[InstanceId(99_999)]).contains("step 1 of the path, instance 99999, is not placed there"));
    assert!(missing(&[x1[0], InstanceId(99_999)]).contains("step 2 of the path"));
    assert!(reason(chip.session.probe_net(&probe, &net(&x1, "mid"))).contains("there is no net \"mid\""));
    let find = |names: &[&str]| chip.session.find_schematic_path(top, names);
    assert_eq!((find(&[])?, find(&["X1"])?), (vec![], x1.clone()));
    for (names, expected) in [
        (&["x1"][..], "there is no instance \"x1\" in the schematic"),
        (&["X1", "M7"], "there is no instance \"M7\" in \"X1\""),
        (&["X1", "MN", "d"], "\"X1/MN\" has no schematic, so \"d\" is not in it"),
    ] {
        let reason = reason(find(names));
        assert!(reason.contains(expected), "{reason}");
    }
    let find = |names: &[&str], name: &str| chip.session.find_schematic_net(top, names, name);
    assert_eq!((find(&[], "OUT")?, find(&["X1"], "OUT")?), (net(&[], "OUT"), net(&x1, "OUT")));
    for (names, name, expected) in [
        (&[][..], "out", "there is no net \"out\" in the schematic"),
        (&["X1"], "mid", "there is no net \"mid\" in \"X1\""),
        (&["X1", "MN"], "d", "\"X1/MN\" has no schematic, so \"d\" is not in it"),
        (&["X2"], "OUT", "there is no instance \"X2\" in the schematic"),
    ] {
        let reason = reason(find(names, name));
        assert!(reason.contains(expected), "{reason}");
    }
    // Each side has to be what it is asked as, and the PDK has to be there.
    assert!(chip.probe(top, top).is_err() && chip.probe(layout, layout).is_err());
    assert!(reason(chip.session.find_schematic_path(layout, &[])).contains("expected a schematic"));
    chip.session.save()?;
    let unverified = Session::open(&chip.session.dir)?;
    assert!(reason(unverified.cross_probe(layout, top, &CompareOptions::default())).contains("installed PDK"));
    Ok(())
}

#[test]
fn an_answer_is_counted_before_it_is_built() -> TestResult {
    let mut chip = Chip::new()?;
    let pair = [("M1", "nmos_core", "w=240n l=100n", "Y A VSS VSS"), ("M2", "nmos_core", "w=240n l=100n", "Y A VSS VSS")];
    chip.schematic("PAIR", "Y A VSS", &pair)?;
    let top = chip.schematic("TOP", "Y A VSS", &[("X1", "PAIR", "", "Y A VSS")])?;
    let layout = chip.layout("TOP", row(&[(N, "Y A VSS"); 2], "Y A VSS"), &[])?;
    let mut probe = chip.probe(layout, top)?;
    let limits = probe.limits;
    let gate = PlacedShape { path: vec![], shape: ShapeId(0), layer: GATE };
    let gate = probe.extraction().connectivity().nets()[number(&probe, "A")].shapes.iter().find(|shape| shape.layer == GATE).cloned().unwrap_or(gate);
    // Two transistors on each side, whose paths have two instances each.
    probe.limits.listed = 4;
    probe.limits.steps = 4;
    assert_eq!(chip.session.probe_instance(&probe, &[])?.links[0].layout.len(), 2);
    probe.limits.listed = 3;
    assert!(reason(chip.session.probe_instance(&probe, &[])).contains("has 4 devices and nets or more, above the limit of 3"));
    probe.limits.listed = 1;
    assert!(reason(chip.session.probe_instance(&probe, &[])).contains("there are 2 devices under this path"));
    probe.limits = Limits { steps: 3, ..limits };
    assert!(reason(chip.session.probe_instance(&probe, &[])).contains("have 4 instances together, above the limit of 3"));
    // A place: one transistor, its net and their groups.
    probe.limits = Limits { listed: 1 + 1 + 4 + 2, ..limits };
    assert_eq!(chip.session.probe_shape(&probe, &gate)?.nets.len(), 1);
    probe.limits.listed -= 1;
    assert!(reason(chip.session.probe_shape(&probe, &gate)).contains("above the limit of 7"));

    // The boxes that one lookup looks at.
    probe.limits = limits;
    let shapes = chip.session.channel_shapes(&probe, "M_100_0")?;
    assert_eq!(shapes.len(), 2);
    let is_whole = |most: usize| {
        probe.limits.hits = most;
        let found = chip.session.channel_shapes(&probe, "M_100_0");
        let is_whole = found.as_ref() == Ok(&shapes);
        assert!(is_whole || reason(found).contains(&format!("which takes {most} steps at most")));
        is_whole
    };
    // A limit leaves the whole answer or none, and never a part of it.
    let answered: Vec<bool> = (0..NEAR).map(is_whole).collect();
    assert!(answered.is_sorted() && !answered[2] && answered[NEAR - 1], "{answered:?}");
    probe.limits.hits = 1;
    assert!(chip.session.probe_shape(&probe, &gate).is_ok());
    probe.limits.hits = 0;
    assert!(reason(chip.session.probe_shape(&probe, &gate)).contains("limit of one lookup"));
    assert!(reason(chip.session.probe_point(&probe, p(150, 100))).contains("limit of one lookup"));
    assert!(chip.session.probe_point(&probe, p(-900, 100)).is_ok());
    Ok(())
}

#[test]
fn a_gate_over_many_fingers_lists_each_of_them_once() -> TestResult {
    const FINGERS: i64 = 1000;
    let mut chip = Chip::new()?;
    let schematic = chip.schematic("CELL", "D G S", &[("M1", "nmos_core", "w=240u l=100n", "D G S S")])?;
    // A comb of gate over one strip of active, and a contact for the source and the drain in turn.
    let right = 300 * FINGERS;
    let mut shapes = vec![(ACTIVE, boxed(0, 0, right + 200, 240)), (NPLUS, boxed(-30, -30, right + 230, 270))];
    let mut outline = vec![p(200, 300)];
    for finger in 0..FINGERS {
        let x = 300 * finger + 200;
        outline.extend([p(x, -20), p(x + 100, -20), p(x + 100, 300), p(x + 300, 300)]);
    }
    outline.pop();
    outline.extend([p(right, 400), p(200, 400)]);
    shapes.push((GATE, Geometry::Polygon(Polygon { points: outline })));
    for side in 0..=FINGERS {
        let (x, up) = (300 * side + if side == 0 { 100 } else { 50 }, side % 2 == 0);
        shapes.push((CONTACT, boxed(x - 10, 110, x + 10, 130)));
        shapes.push((METAL1, if up { boxed(x - 20, 100, x + 20, 1000) } else { boxed(x - 20, -500, x + 20, 140) }));
    }
    shapes.extend([(METAL1, boxed(0, 960, right + 200, 1000)), (METAL1, boxed(0, -500, right + 200, -460))]);
    shapes.extend([(METAL1, label(100, 980, "S")), (METAL1, label(400, -480, "D")), (GATE, label(210, 350, "G"))]);
    let tap = [(ACTIVE, boxed(-900, 900, -800, 1000)), (PPLUS, boxed(-930, 870, -770, 1030)), (CONTACT, boxed(-860, 970, -840, 990))];
    shapes.extend(tap.into_iter().chain([(METAL1, boxed(-900, 960, 0, 1000))]));
    let layout = chip.layout("CELL", shapes, &[])?;
    let options = CompareOptions {
        reduction: Reduction { parallel_transistors: ParallelTransistors::AddWidths, ..Reduction::default() },
        ..CompareOptions::default()
    };
    let mut probe = chip.session.cross_probe(layout, schematic, &options)?;
    assert!(probe.report().matched(), "{:?}", probe.report().verdict);
    let gate = probe.extraction().connectivity().nets()[number(&probe, "G")].shapes[0].clone();
    let answer = chip.session.probe_shape(&probe, &gate)?;
    assert_eq!((answer.here.len(), answer.links.len(), answer.links[0].layout[0].len()), (1000, 1, 1000));
    assert!(answer.is_certain());
    // No lookup compares again.
    let before = COMPARISONS.get();
    for finger in 0..FINGERS {
        let there = chip.session.probe_point(&probe, p(300 * finger + 250, 100))?;
        assert_eq!((there.here.len(), &there.links), (1, &answer.links));
    }
    assert_eq!(COMPARISONS.get(), before);
    // The shapes of one channel take no look at the other fingers, and the comb is not divided again for each.
    let divided = OUTLINES.get();
    probe.limits.hits = NEAR;
    for finger in &answer.here {
        let shapes = chip.session.channel_shapes(&probe, &finger.name)?;
        assert_eq!((shapes.len(), &shapes[1]), (2, &gate));
    }
    assert_eq!(OUTLINES.get(), divided);
    drop(chip.session.cross_probe(layout, schematic, &options)?);
    assert_eq!(COMPARISONS.get(), before + 1);
    Ok(())
}

/// Every one of the drains leads to all of them. The answer has that group once and not once for each.
#[test]
fn equal_nets_on_one_shape_share_their_group() -> TestResult {
    const TEETH: i64 = 20;
    let mut chip = Chip::new()?;
    let parts: Vec<_> = (0..TEETH).map(|at| (format!("M{at}"), format!("d{at} G S S"))).collect();
    let parts: Vec<_> = parts.iter().map(|(name, nets)| (name.as_str(), "nmos_core", "w=240n l=100n", nets.as_str())).collect();
    let schematic = chip.schematic("CELL", "G S", &parts)?;
    // A comb of active with a gate over all its teeth.
    let mut comb = vec![p(0, 0), p(0, -200), p(500 * TEETH, -200), p(500 * TEETH, 0)];
    for tooth in (0..TEETH).rev() {
        let x = 500 * tooth;
        comb.extend([p(x + 240, 0), p(x + 240, 400), p(x, 400), p(x, 0)]);
    }
    comb.pop();
    let shapes = vec![
        (ACTIVE, Geometry::Polygon(Polygon { points: comb })),
        (NPLUS, boxed(-30, -230, 500 * TEETH + 30, 430)),
        (GATE, boxed(-50, 100, 500 * TEETH + 50, 200)),
        (GATE, label(-20, 150, "G")),
        (ACTIVE, label(10, -100, "S")),
        (ACTIVE, boxed(-900, -200, -800, -100)),
        (PPLUS, boxed(-930, -230, -770, -70)),
        (CONTACT, boxed(-860, -160, -840, -140)),
        (METAL1, boxed(-880, -180, 60, -120)),
        (CONTACT, boxed(20, -160, 40, -140)),
    ];
    let layout = chip.layout("CELL", shapes, &[])?;
    let mut probe = chip.probe(layout, schematic)?;
    assert!(probe.report().matched(), "{:?}", probe.report().verdict);
    let comb = chip.session.database()?.view(layout)?.shapes.values().next().ok_or("no comb")?;
    let comb = PlacedShape { path: vec![], shape: comb.id, layer: comb.layer };
    // The transistors and nets there, and both sides of the group of transistors, of the source and of the drains.
    let teeth = TEETH as usize;
    probe.limits.listed = teeth + (teeth + 1) + 2 * teeth + 2 + 2 * teeth;
    let answer = chip.session.probe_shape(&probe, &comb)?;
    assert_eq!((answer.here.len(), answer.links.len(), answer.nets.len()), (teeth, 1, teeth + 1));
    let drains: Vec<_> =
        answer.nets.iter().filter(|(_, net, _)| net.name != "S").map(|(_, net, counterpart)| (net, linked(counterpart.clone()))).collect();
    assert_eq!(drains.len(), teeth);
    for (net, link) in &drains {
        assert_eq!((link.layout.len(), link.schematic.len(), link), (teeth, teeth, &drains[0].1));
        assert!(link.layout.contains(net));
    }
    probe.limits.listed -= 1;
    assert!(reason(chip.session.probe_shape(&probe, &comb)).contains("above the limit"));
    Ok(())
}

/// A cell with as many placed cells is no slower to look into.
#[test]
fn the_shapes_of_a_channel_are_found_without_a_look_at_every_placed_cell() -> TestResult {
    let mut chip = Chip::new()?;
    let schematic = chip.schematic("CELL", "D G S", &[("M1", "nmos_core", "w=240n l=100n", "D G S S")])?;
    chip.layout("LEAF", N.shapes(), &[])?;
    let names: Vec<String> = (0..1000).map(|at| format!("u{at}")).collect();
    let placed: Vec<_> = names.iter().zip(0..).map(|(name, index)| ("LEAF", name.as_str(), at(1000 * index, 0), None)).collect();
    let layout = chip.layout("CELL", vec![], &placed)?;
    let mut probe = chip.probe(layout, schematic)?;
    probe.limits.hits = NEAR;
    assert_eq!(probe.extraction().devices().len(), 1000);
    for (index, name) in names.iter().enumerate() {
        let shapes = chip.session.channel_shapes(&probe, &format!("M_{}_0", 1000 * index + 100))?;
        assert_eq!(shapes.iter().map(|shape| shape.layer).collect::<Vec<_>>(), [ACTIVE, GATE]);
        assert!(shapes.iter().all(|shape| shape.path[0].instance == chip.instance(layout, name)));
    }
    Ok(())
}

/// The box of a polygon can be on a channel that the polygon is not on, however the cell is placed.
#[test]
fn a_polygon_is_only_on_its_own_channel_at_both_ends_of_the_range() -> TestResult {
    let mut chip = Chip::new()?;
    let schematic = chip.schematic("CELL", "D G S", &[("M1", "nmos_core", "w=240n l=100n", "D G S S")])?;
    let polygon = |points: &[(i64, i64)]| Geometry::Polygon(Polygon { points: points.iter().map(|&(x, y)| p(x, y)).collect() });
    let wire = siliconcraft_geometry::Path { points: vec![p(550, 40), p(550, 300)], width: 40, end: PathEnd::Flush };
    // The gate of the first transistor turns above both, so its box is around the second. The first corner is the origin.
    let shapes = vec![
        (NPLUS, boxed(0, 0, 800, 310)),
        (ACTIVE, boxed(50, 50, 350, 290)),
        (GATE, polygon(&[(150, 30), (250, 30), (250, 320), (800, 320), (800, 360), (150, 360)])),
        (ACTIVE, polygon(&[(400, 50), (700, 50), (700, 290), (450, 290), (450, 200), (400, 200)])),
        (GATE, Geometry::Path(wire)),
    ];
    chip.layout("LEAF", shapes, &[])?;
    let leaf = chip.session.find_layout(LIBRARY, "LEAF")?;
    let ids: Vec<_> = chip.session.database()?.view(leaf)?.shapes.keys().copied().collect();
    let channels = [(rect(150, 50, 250, 290), [ids[1], ids[2]]), (rect(530, 50, 570, 290), [ids[3], ids[4]])];
    let size = rect(0, 0, 800, 360);
    for (index, turn) in (0..8).enumerate() {
        let linear = Transform { mirror_x: turn >= 4, rotation: Rotation::from_quarter_turns(turn % 4), ..Transform::default() };
        let whole = moved(&linear, size);
        let ends = [p(i64::MIN - whole.min.x, i64::MIN - whole.min.y), p(i64::MAX - whole.max.x, i64::MAX - whole.max.y)];
        for (end, offset) in ends.into_iter().enumerate() {
            let to_top = Transform { offset, ..linear };
            let layout = chip.layout(&format!("AT{index}_{end}"), vec![], &[("LEAF", "it", to_top, None)])?;
            let probe = chip.probe(layout, schematic)?;
            assert_eq!(probe.extraction().devices().len(), 2);
            for (channel, expected) in &channels {
                let there = chip.session.probe_point(&probe, moved(&to_top, *channel).min)?;
                assert_eq!(there.here.iter().map(|device| device.channel).collect::<Vec<_>>(), [moved(&to_top, *channel)]);
                let shapes = chip.session.channel_shapes(&probe, &there.here[0].name)?;
                assert_eq!(shapes.iter().map(|shape| shape.shape).collect::<Vec<_>>(), expected, "{to_top:?}");
            }
        }
    }
    Ok(())
}

/// A channel can go on where the coordinates of a placed cell end, if the shape in the cell is a part of it.
#[test]
fn a_channel_can_reach_past_the_last_coordinate_of_a_placed_cell() -> TestResult {
    let mut chip = Chip::new()?;
    let schematic = chip.schematic("CELL", "D G S", &[("M1", "nmos_core", "w=240n l=100n", "D G S S")])?;
    let end = i64::MAX;
    let half = Polygon { points: [(end - 150, 0), (end, 0), (end, 240), (end - 150, 240)].map(|(x, y)| p(x, y)).into() };
    chip.layout("HALF", vec![(ACTIVE, Geometry::Polygon(half))], &[])?;
    let shapes = vec![(NPLUS, boxed(-30, -30, 330, 270)), (ACTIVE, boxed(150, 0, 300, 240)), (GATE, boxed(100, -20, 200, 260))];
    let layout = chip.layout("CELL", shapes, &[("HALF", "half", at(150 - end, 0), None)])?;
    let probe = chip.probe(layout, schematic)?;
    assert_eq!(probe.extraction().devices().iter().map(|device| device.channel).collect::<Vec<_>>(), [rect(100, 0, 200, 240)]);
    let shapes = chip.session.channel_shapes(&probe, "M_100_0")?;
    assert_eq!(shapes.iter().map(|shape| (shape.path.len(), shape.layer)).collect::<Vec<_>>(), [(0, ACTIVE), (0, GATE), (1, ACTIVE)]);
    Ok(())
}

#[test]
fn the_same_design_and_options_give_the_same_answers() -> TestResult {
    let mut chip = Chip::new()?;
    let nets = "Y A VSS VSS";
    let parts = [("M3", "nmos_core", "w=250n l=100n", nets), ("M1", "nmos_core", "w=240n l=100n", nets), ("M2", "nmos_core", "w=240n l=100n", nets)];
    let schematic = chip.schematic("CELL", "Y A VSS", &parts)?;
    let layout = chip.layout("CELL", row(&[(N, "Y A VSS"); 3], "Y A VSS"), &[])?;
    // Every edge of the options is kept and reported.
    let rule = ParameterRule { element: 'M', parameter: "w".into(), check: siliconcraft_lvs::Check::Within { ppm: 10 } };
    let options = CompareOptions { parameters: vec![rule], ..CompareOptions::default() };
    let answers = || -> Result<_> {
        let probe = chip.session.cross_probe(layout, schematic, &options)?;
        assert_eq!(probe.report().options.parameters, options.parameters);
        let nets: Vec<_> = ["Y", "A", "VSS"].into_iter().map(|name| chip.session.probe_net(&probe, &net(&[], name))).collect::<Result<_>>()?;
        Ok((chip.session.probe_instance(&probe, &[])?, chip.session.probe_point(&probe, p(150, 100))?, nets))
    };
    let first = answers()?;
    // M3 has another width than any drawn one, so connections alone are left, and they do not tell the three apart.
    assert_eq!((first.0.links.len(), first.0.links[0].basis, first.0.complete, first.0.is_certain()), (1, Basis::Connections, true, false));
    for _ in 0..3 {
        assert_eq!(answers()?, first);
    }
    Ok(())
}
