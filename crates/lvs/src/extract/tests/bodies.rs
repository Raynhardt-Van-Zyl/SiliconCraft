//! Taps, wells and the substrate, and diffusion that is none of them.

use super::*;

const NMOS_AT: Coord = 0;

/// The shapes of [`NMOS`] without its tap.
fn untapped() -> Vec<(LayerId, Rect)> {
    NMOS[..3].to_vec()
}

pub(super) fn tap(x: Coord, y: Coord) -> [(LayerId, Rect); 2] {
    [(ACTIVE, rect(x, y, x + 100, y + 100)), (PPLUS, rect(x, y, x + 100, y + 100))]
}

fn on(layer: LayerId, area: Rect) -> Place {
    Place { layer, area }
}

pub(super) fn extract_all(technology: Technology, shapes: &[(LayerId, Rect)], labels: &[(LayerId, Point, &str)]) -> Result<Extraction> {
    let (bench, view) = drawn(technology, shapes, labels)?;
    bench.extract(view)
}

fn bulks(extraction: &Extraction) -> Vec<&str> {
    extraction.devices().iter().map(|device| extraction.bodies()[device.body].net.as_str()).collect()
}

#[test]
fn the_substrate_takes_its_net_from_connected_taps_that_agree() -> Result<()> {
    let run = |taps: &[(LayerId, Rect)], labels: &[(LayerId, Point, &str)]| {
        let shapes: Vec<_> = untapped().into_iter().chain(taps.iter().copied()).collect();
        extract_all(documented(), &shapes, labels)
    };
    let (one, two) = (tap(1000, NMOS_AT), tap(2000, 0));
    let both: Vec<_> = one.into_iter().chain(two).collect();
    let label = |x, text| (ACTIVE, p(x, 50), text);
    let places = [on(ACTIVE, rect(1000, 0, 1100, 100)), on(ACTIVE, rect(2000, 0, 2100, 100))];

    let extraction = run(&one, &[label(1050, "VSS")])?;
    assert_eq!((extraction.findings(), extraction.bodies().len()), (&[][..], 1));
    let expected = Body { kind: BodyKind::Substrate, place: None, net: "VSS".into(), tap_nets: vec!["VSS".into()], taps: 1, devices: 1 };
    assert_eq!((&extraction.bodies()[0], &extraction.scope().substrate), (&expected, &expected));

    // Two taps on one net, by metal and contacts.
    let wire = [(CONTACT, rect(1040, 40, 1060, 60)), (CONTACT, rect(2040, 40, 2060, 60)), (METAL1, rect(1000, 0, 2100, 100))];
    let joined: Vec<_> = both.iter().copied().chain(wire).collect();
    let extraction = run(&joined, &[(METAL1, p(1500, 50), "VSS")])?;
    assert_eq!((extraction.findings(), extraction.bodies()[0].taps, bulks(&extraction)), (&[][..], 2, vec!["VSS"]));

    // Two taps on two nets are not joined, and neither is taken.
    let extraction = run(&both, &[label(1050, "VSS"), label(2050, "GNDA")])?;
    let nets = vec!["VSS".to_owned(), "GNDA".to_owned()];
    assert_eq!(extraction.findings(), [Finding { problem: Problem::TapsDisagree { body: 0, nets: nets.clone() }, places: places.to_vec() }]);
    assert_eq!((bulks(&extraction), &extraction.bodies()[0].tap_nets), (vec!["_substrate"], &nets));
    assert_eq!(extraction.net("_SUBSTRATE"), Some(NetPlace::Body(0)));
    let named = "t\n.subckt s VSS GNDA\nM1 d g s VSS nmos_core_model w=240n l=100n\n.ends\n";
    assert!(!matched(&extraction, named));
    // Without a device as well.
    let extraction = extract_all(documented(), &both, &[label(1050, "VSS"), label(2050, "GNDA")])?;
    assert_eq!(problems(&extraction), [Problem::TapsDisagree { body: 0, nets }]);

    // A tap that nothing connects to is no tap, beside a connected one or alone.
    let extraction = run(&both, &[label(1050, "VSS")])?;
    assert_eq!((extraction.findings(), extraction.bodies()[0].taps, extraction.scope().idle_diffusion), (&[][..], 1, 1));
    let extraction = run(&one, &[])?;
    assert_eq!(extraction.findings(), [Finding { problem: Problem::BodyWithoutTap { body: 0 }, places: vec![] }]);
    assert_eq!((bulks(&extraction), extraction.scope().idle_diffusion), (vec!["_substrate"], 1));
    let text = refusal(extraction.netlist());
    assert!(text.contains("The first of 1 findings: the substrate has transistors and no connected tap"), "{text}");
    // A contact without metal connects nothing, and is reported by itself.
    let stray: Vec<_> = one.into_iter().chain([(CONTACT, rect(1040, 40, 1060, 60))]).collect();
    let extraction = run(&stray, &[])?;
    let cut = Finding { problem: Problem::DanglingCut, places: vec![on(CONTACT, rect(1040, 40, 1060, 60))] };
    assert_eq!(extraction.findings()[1..], [cut]);
    assert_eq!(extraction.bodies()[0].taps, 0);
    Ok(())
}

/// A transistor of pmos_low_vt in a well, with room for taps from x = 400.
fn pmos(more: &[(LayerId, Rect)]) -> Vec<(LayerId, Rect)> {
    let shapes = [
        (ACTIVE, rect(0, 0, 350, 300)),
        (GATE, rect(100, -20, 250, 320)),
        (PPLUS, rect(-30, -30, 380, 330)),
        (LOW_VT, rect(-30, -30, 380, 330)),
        (NWELL, rect(-240, -320, 1000, 400)),
    ];
    shapes.into_iter().chain(more.iter().copied()).collect()
}

fn well_tap(x: Coord, y: Coord) -> [(LayerId, Rect); 2] {
    [(ACTIVE, rect(x, y, x + 100, y + 100)), (NPLUS, rect(x, y, x + 100, y + 100))]
}

#[test]
fn a_well_takes_its_net_from_its_own_taps() -> Result<()> {
    let label = |x, text| (ACTIVE, p(x, 50), text);
    let extraction = extract_all(documented(), &pmos(&well_tap(500, 0)), &[label(550, "VDD")])?;
    assert_eq!((extraction.findings(), bulks(&extraction)), (&[][..], vec!["VDD"]));
    let substrate = Body { kind: BodyKind::Substrate, place: None, net: "_substrate".into(), tap_nets: vec![], taps: 0, devices: 0 };
    let well = Body {
        kind: BodyKind::Well(NWELL),
        place: Some(rect(-240, -320, 1000, 400)),
        net: "VDD".into(),
        tap_nets: vec!["VDD".into()],
        taps: 1,
        devices: 1,
    };
    assert_eq!(extraction.bodies(), [substrate, well.clone()], "the substrate has no device and needs no tap");
    assert!(lines(&extraction)[0].starts_with("XM_100_0 _net") && lines(&extraction)[0].ends_with(" VDD pmos_low_vt w=300n l=150n"));

    // Without a tap, and with taps on two nets. A tap in the substrate does not count.
    let place = on(NWELL, rect(-240, -320, 1000, 400));
    let extraction = extract_all(documented(), &pmos(&tap(1200, 0)), &[label(1250, "VSS")])?;
    assert_eq!(extraction.findings(), [Finding { problem: Problem::BodyWithoutTap { body: 1 }, places: vec![place] }]);
    assert_eq!((bulks(&extraction), extraction.bodies()[0].net.as_str()), (vec!["_well5_n240_n320"], "VSS"));
    assert_eq!(extraction.net("_well5_n240_n320"), Some(NetPlace::Body(1)));
    let both: Vec<_> = well_tap(500, 0).into_iter().chain(well_tap(700, 0)).collect();
    let extraction = extract_all(documented(), &pmos(&both), &[label(550, "VDD"), label(750, "VDDA")])?;
    assert_eq!(problems(&extraction), [Problem::TapsDisagree { body: 1, nets: vec!["VDD".into(), "VDDA".into()] }]);
    assert_eq!(bulks(&extraction), ["_well5_n240_n320"]);

    // A well with nothing in it does not change the netlist, so it is no finding. It is counted.
    let empty: Vec<_> = pmos(&well_tap(500, 0)).into_iter().chain([(NWELL, rect(5000, 0, 5100, 100))]).collect();
    let extraction = extract_all(documented(), &empty, &[label(550, "VDD")])?;
    assert_eq!((extraction.findings(), extraction.bodies().len(), extraction.bodies()[2].net.as_str()), (&[][..], 3, "_well5_5000_0"));
    assert_eq!(extraction.scope().idle_wells, 1);
    // A tap that something connects to decides its net, and a well with a transistor has a finding of its own.
    let idle = |shapes: &[(LayerId, Rect)], labels: &[(LayerId, Point, &str)]| -> Result<_> {
        let extraction = extract_all(documented(), shapes, labels)?;
        Ok((extraction.scope().idle_wells, problems(&extraction)))
    };
    let tied: Vec<_> = well_tap(500, 0).into_iter().chain([(NWELL, rect(400, -100, 700, 200))]).collect();
    assert_eq!(idle(&tied, &[label(550, "VDD")])?, (0, vec![]));
    assert_eq!(idle(&tied, &[])?, (1, vec![]));
    assert_eq!(idle(&pmos(&[]), &[])?, (0, vec![Problem::BodyWithoutTap { body: 1 }]));
    assert_eq!(idle(&tap(1200, 0), &[])?, (0, vec![]), "the substrate is no well");
    Ok(())
}

/// Every net of a comparison is looked up by its name, so this may not be a search through all wells.
#[test]
fn each_of_many_wells_is_found_by_the_name_of_its_own_net() -> Result<()> {
    // The names do not sort as the places do, and three wells of four are on the nets of their taps.
    let well = |at: Coord| (NWELL, rect(at * 500, 3 * at, at * 500 + 400, 3 * at + 400));
    let taps = || (-100..100).filter(|at| at % 4 != 0).map(|at| (at * 500 + 50, 3 * at + 50));
    let shapes: Vec<_> = (-100..100).map(well).chain(taps().flat_map(|(x, y)| well_tap(x, y))).collect();
    let supplies: Vec<_> = (0..taps().count()).map(|number| format!("VDD{number}")).collect();
    let labels: Vec<_> = taps().zip(&supplies).map(|((x, y), name)| (ACTIVE, p(x + 50, y + 50), name.as_str())).collect();
    let extraction = extract_all(documented(), &shapes, &labels)?;
    let bodies = extraction.bodies();
    let own: Vec<_> = (1..bodies.len()).filter(|&body| bodies[body].tap_nets.is_empty()).collect();
    assert_eq!((bodies.len(), own.len()), (201, 50));
    for body in own {
        let name = &bodies[body].net;
        assert_eq!((extraction.net(name), extraction.net(&name.to_uppercase())), (Some(NetPlace::Body(body)), Some(NetPlace::Body(body))));
    }
    assert!(matches!(extraction.net("vdd7"), Some(NetPlace::Conductors(_))));
    assert_eq!((extraction.net("_well5_1_1"), extraction.net("")), (None, None));
    Ok(())
}

#[test]
fn a_tap_across_the_edge_of_a_well_is_in_neither_body() -> Result<()> {
    // The well ends at x = 1000. The tap reaches out by 1 nm, or ends at the edge.
    let run = |x| extract_all(documented(), &pmos(&well_tap(x, 0)), &[(ACTIVE, p(x + 50, 50), "VDD")]);
    let extraction = run(901)?;
    let across = Finding { problem: Problem::PartlyCovered { by: vec![NWELL] }, places: vec![on(ACTIVE, rect(901, 0, 1001, 100))] };
    assert_eq!(extraction.findings()[..1], [across]);
    assert_eq!(problems(&extraction)[1], Problem::BodyWithoutTap { body: 1 });
    assert_eq!(problems(&run(900)?), []);
    // Next to the well it is n-type diffusion in the p-type substrate: a diode.
    assert_eq!(problems(&run(1000)?)[0], Problem::UnexplainedDiffusion { covers: vec![NPLUS] });
    Ok(())
}

#[test]
fn diffusion_beside_no_channel_is_a_tap_or_idle_or_reported() -> Result<()> {
    let square = |x: Coord| rect(x, 0, x + 100, 100);
    let place = |x| vec![on(ACTIVE, square(x))];
    let run = |covers: &[(LayerId, Rect)], labels: &[(LayerId, Point, &str)]| {
        let shapes: Vec<_> = [(ACTIVE, square(0))].into_iter().chain(covers.iter().copied()).collect();
        extract_all(documented(), &shapes, labels)
    };
    let label = [(ACTIVE, p(50, 50), "A")];
    for (covers, expected) in [
        (vec![(PPLUS, square(0))], None),
        (vec![(NPLUS, square(0)), (NWELL, square(0))], None),
        // A marker does not matter to a tap, whole or in part.
        (vec![(PPLUS, square(0)), (LOW_VT, rect(0, 0, 50, 100))], None),
        (vec![(NPLUS, square(0))], Some(Problem::UnexplainedDiffusion { covers: vec![NPLUS] })),
        (vec![], Some(Problem::UnexplainedDiffusion { covers: vec![] })),
        (vec![(PPLUS, square(0)), (NWELL, square(0))], Some(Problem::UnexplainedDiffusion { covers: vec![PPLUS, NWELL] })),
        (vec![(PPLUS, rect(0, 0, 99, 100))], Some(Problem::PartlyCovered { by: vec![PPLUS] })),
        (vec![(PPLUS, square(0)), (NPLUS, rect(99, 99, 200, 200))], Some(Problem::PartlyCovered { by: vec![NPLUS] })),
    ] {
        let extraction = run(&covers, &label)?;
        let expected: Vec<_> = expected.map(|problem| Finding { problem, places: place(0) }).into_iter().collect();
        assert_eq!(extraction.findings(), expected, "{covers:?}");
        let taps: usize = extraction.bodies().iter().map(|body| body.taps).sum();
        assert_eq!((taps, extraction.scope().idle_diffusion), (usize::from(expected.is_empty()), 0), "{covers:?}");
        // Nothing connects to it without the label.
        let idle = run(&covers, &[])?;
        assert_eq!((idle.findings(), idle.scope().idle_diffusion), (&[][..], 1), "{covers:?}");
    }
    // A tap with a gate over it is a channel, and no device has these layers.
    let extraction = run(&[(PPLUS, square(0)), (GATE, rect(40, -10, 60, 110))], &label)?;
    assert_eq!(problems(&extraction)[0], Problem::NoSuchDevice { covers: vec![PPLUS] });
    // A tap that meets the corner of a channel in one point is beside no channel.
    let corner = [(ACTIVE, square(-100)), (PPLUS, square(-100)), (ACTIVE, rect(0, 100, 300, 340)), (GATE, rect(0, 100, 50, 340))];
    let extraction = extract_all(documented(), &corner, &[(ACTIVE, p(-50, 50), "B")])?;
    assert_eq!((problems(&extraction), extraction.bodies()[0].taps), (vec![Problem::ChannelSides { full: 1, partial: 0 }], 1));
    // Diffusion that is half source and half tap belongs to its channel.
    let butted: Vec<_> = untapped().into_iter().chain([(ACTIVE, rect(300, 0, 400, 240)), (PPLUS, rect(330, 0, 400, 240))]).collect();
    let extraction = extract_all(documented(), &butted, &[(ACTIVE, p(350, 50), "S")])?;
    let expected = Finding { problem: Problem::PartlyCovered { by: vec![NPLUS, PPLUS] }, places: vec![on(ACTIVE, rect(100, 0, 200, 240))] };
    assert_eq!(extraction.findings(), [expected]);
    Ok(())
}

#[test]
fn wells_of_cells_that_abut_are_one_and_corners_do_not_join_them() -> Result<()> {
    let run = |second: Rect| {
        let mut bench = Bench::new()?;
        let (left, left_view) = bench.cell("left")?;
        bench.draw(left_view, &pmos(&[]))?;
        let (right, right_view) = bench.cell("right")?;
        bench.draw(right_view, &[(NWELL, second)])?;
        bench.draw(right_view, &well_tap(1500, second.min.y))?;
        bench.label(right_view, ACTIVE, p(1550, second.min.y + 50), "inside")?;
        let (_, top) = bench.cell("top")?;
        for (name, cell) in [("left", left), ("right", right)] {
            bench.database.place_instance(top, cell, name, Transform::default())?;
        }
        bench.label(top, ACTIVE, p(1550, second.min.y + 50), "VDD")?;
        bench.extract(top)
    };
    let extraction = run(rect(1000, -320, 2000, 400))?;
    assert_eq!((extraction.findings(), extraction.bodies().len(), bulks(&extraction)), (&[][..], 2, vec!["VDD"]));
    let extraction = run(rect(1000, 400, 2000, 900))?;
    assert_eq!((problems(&extraction), extraction.bodies().len()), (vec![Problem::BodyWithoutTap { body: 1 }], 3));
    Ok(())
}

/// The documented package with a second PMOS device in a deep well, and a second NMOS device in a p-well.
pub(super) fn more_wells() -> Technology {
    let mut technology = documented();
    declare(&mut technology, DEEP_NWELL, false);
    declare(&mut technology, PWELL, false);
    for (from, name, well) in [(1, "pmos_deep", DEEP_NWELL), (0, "nmos_well", PWELL)] {
        let mut device = technology.devices[from].clone();
        (device.name, device.spice_model) = (name.into(), name.into());
        device.layout.as_mut().unwrap().well = Some(well);
        technology.devices.push(device);
    }
    technology
}

#[test]
fn wells_that_are_one_piece_of_silicon_may_not_be_on_two_nets() -> Result<()> {
    let tapped = |layer, area: Rect, implant| {
        let tap = rect(area.min.x + 10, area.min.y + 10, area.min.x + 60, area.min.y + 60);
        ([(layer, area), (ACTIVE, tap), (implant, tap)], p(tap.min.x + 5, tap.min.y + 5))
    };
    let first = rect(0, 0, 100, 100);
    let run = |(layer, area): (LayerId, Rect), nets: [&str; 2]| {
        let ((one, at), (other, there)) = (tapped(NWELL, first, NPLUS), tapped(layer, area, NPLUS));
        extract_all(more_wells(), &[one, other].concat(), &[(ACTIVE, at, nets[0]), (ACTIVE, there, nets[1])])
    };
    let joined = |nets: [&str; 2], area| Finding {
        problem: Problem::BodiesNotIsolated { bodies: vec![1, 2], nets: nets.map(str::to_owned).to_vec() },
        places: vec![on(NWELL, first), on(DEEP_NWELL, area)],
    };
    // Every side, and an overlap. One step away, or at a corner, they are apart.
    for area in [
        rect(100, 0, 200, 100),
        rect(-100, 0, 0, 100),
        rect(0, 100, 100, 200),
        rect(0, -100, 100, 0),
        rect(90, 90, 190, 190),
        rect(100, 99, 200, 199),
    ] {
        let extraction = run((DEEP_NWELL, area), ["VDD", "VDDH"])?;
        assert_eq!(extraction.findings(), [joined(["VDD", "VDDH"], area)], "{area:?}");
    }
    for area in [rect(101, 0, 201, 100), rect(100, 100, 200, 200), rect(-100, -100, 0, 0), rect(-100, 100, 0, 200)] {
        assert_eq!(run((DEEP_NWELL, area), ["VDD", "VDDH"])?.findings(), [], "{area:?}");
    }

    // The substrate and a p-well are one piece wherever they are.
    let ((well, at), far) = (tapped(PWELL, first, PPLUS), tap(5000, 0));
    let shapes: Vec<_> = well.into_iter().chain(far).collect();
    let extraction = extract_all(more_wells(), &shapes, &[(ACTIVE, at, "VPW"), (ACTIVE, p(5050, 50), "VSS")])?;
    let nets = vec!["VPW".to_owned(), "VSS".to_owned()];
    let expected = Finding { problem: Problem::BodiesNotIsolated { bodies: vec![0, 1], nets }, places: vec![on(PWELL, first)] };
    assert_eq!(extraction.findings(), [expected]);
    // A body whose own taps disagree, or that has none, says nothing about the others.
    let extraction = extract_all(more_wells(), &well, &[(ACTIVE, at, "VPW")])?;
    assert_eq!((extraction.findings(), extraction.bodies()[1].net.as_str()), (&[][..], "VPW"));
    Ok(())
}

#[test]
fn a_device_in_a_p_well_has_the_well_as_its_bulk() -> Result<()> {
    let mut shapes = NMOS.to_vec();
    shapes.push((PWELL, rect(-100, -500, 400, 400)));
    let extraction = extract_all(more_wells(), &shapes, &NMOS_LABELS)?;
    assert_eq!((extraction.findings(), extraction.devices()[0].device.as_str(), extraction.devices()[0].body), (&[][..], "nmos_well", 1));
    // Its tap stays in the substrate if the well is too small.
    shapes[5].1 = rect(-100, -200, 400, 400);
    let extraction = extract_all(more_wells(), &shapes, &NMOS_LABELS)?;
    assert_eq!((problems(&extraction), extraction.bodies()[0].taps), (vec![Problem::BodyWithoutTap { body: 1 }], 1));
    Ok(())
}
