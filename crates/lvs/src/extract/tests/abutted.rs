//! Taps that abut the diffusion of a transistor. The technology says how large such a tap has to be.

use siliconcraft_geometry::Rotation;

use super::*;

/// The documented package with sources of nmos_core that need no implant, and taps that may abut.
fn silicided() -> Technology {
    with_sizes([Some(250), Some(350)])
}

/// The size for taps in the substrate and in the n-well.
fn with_sizes([substrate, well]: [Option<Coord>; 2]) -> Technology {
    let mut technology = documented();
    layout_of(&mut technology, "nmos_core").implant = None;
    for layout in technology.devices.iter_mut().filter_map(|device| device.layout.as_mut()) {
        let min = if layout.well.is_some() { well } else { substrate };
        layout.bulk_tap.as_mut().unwrap().abutted_min = min;
    }
    technology
}

/// A transistor 600 wide and 100 long, with its source under p+ from `edge` on.
fn tied(edge: Coord) -> Vec<(LayerId, Rect)> {
    vec![(ACTIVE, rect(0, 0, 1000, 600)), (GATE, rect(400, -180, 500, 780)), (PPLUS, rect(edge, -100, 1100, 700))]
}

const NAMES: [(LayerId, Point, &str); 3] =
    [(ACTIVE, Point { x: 50, y: 100 }, "D"), (GATE, Point { x: 450, y: 700 }, "G"), (ACTIVE, Point { x: 990, y: 100 }, "S")];

const TIED: &str = "t\n.subckt s D G S\nM1 D G S S nmos_core_model w=600n l=100n\n.ends\n";

fn run(technology: Technology, shapes: &[(LayerId, Rect)], labels: &[(LayerId, Point, &str)]) -> Result<Extraction> {
    let (bench, view) = drawn(technology, shapes, labels)?;
    bench.extract(view)
}

fn active(area: Rect) -> Vec<Place> {
    vec![Place { layer: ACTIVE, area }]
}

fn taps(extraction: &Extraction) -> (usize, usize, usize) {
    let scope = extraction.scope();
    (extraction.bodies().iter().map(|body| body.taps).sum(), scope.shorted_junctions, scope.idle_diffusion)
}

#[test]
fn a_source_tied_to_the_substrate_is_one_transistor_and_one_tap_in_all_orientations() -> Result<()> {
    for (rotation, mirror_x) in
        [Rotation::R0, Rotation::R90, Rotation::R180, Rotation::R270].into_iter().flat_map(|turn| [(turn, false), (turn, true)])
    {
        let place = Transform { mirror_x, rotation, offset: p(-7, 13) };
        let mut bench = Bench::on(silicided())?;
        let (cell, view) = bench.cell("inside")?;
        bench.draw(view, &tied(700))?;
        let (_, top) = bench.cell("top")?;
        bench.database.place_instance(top, cell, "i", place)?;
        for (layer, at, text) in NAMES {
            bench.label(top, layer, place.apply(at)?, text)?;
        }
        let extraction = bench.extract(top)?;
        assert_eq!((extraction.findings(), taps(&extraction)), (&[][..], (1, 0, 0)));
        assert_eq!((extraction.devices().len(), extraction.devices()[0].width, extraction.devices()[0].length), (1, 600, 100));
        assert_eq!((extraction.bodies()[0].net.as_str(), extraction.bodies()[0].taps), ("S", 1));
        assert!(matched(&extraction, TIED));
        assert!(!matched(&extraction, &TIED.replace("D G S S", "D G S D")));
        assert!(!matched(&extraction, &TIED.replace("w=600n", "w=300n")));
    }
    Ok(())
}

#[test]
fn an_abutted_tap_has_to_hold_the_smallest_square_exactly() -> Result<()> {
    let too_small = |area| Finding { problem: Problem::PartlyCovered { by: vec![PPLUS] }, places: active(area) };
    let untied = Finding { problem: Problem::BodyWithoutTap { body: 0 }, places: vec![] };
    for edge in [749, 750] {
        assert_eq!(run(silicided(), &tied(edge), &NAMES)?.findings(), []);
    }
    // One step less, and a sliver of implant over a source. Neither ties the substrate to the source.
    for edge in [751, 980, 999] {
        let extraction = run(silicided(), &tied(edge), &NAMES)?;
        assert_eq!(problems(&extraction), [Problem::PartlyCovered { by: vec![PPLUS] }, Problem::BodyWithoutTap { body: 0 }]);
        assert_eq!(extraction.findings()[0], too_small(rect(edge, 0, 1000, 600)));
        assert_ne!(extraction.bodies()[0].net, "S");
        assert_eq!(extraction.findings()[1].problem, untied.problem);
    }
    // Too narrow the other way.
    let mut low = tied(700);
    low[0].1.max.y = 249;
    assert_eq!(run(silicided(), &low, &NAMES)?.findings()[0], too_small(rect(700, 0, 1000, 249)));

    // A square that no rectangle of the tap holds alone, in the corner of an L with arms of 200.
    let with_notch = |x: Coord| -> Vec<(LayerId, Rect)> {
        let mut shapes = tied(1000);
        shapes.truncate(2);
        shapes.extend([(ACTIVE, rect(1000, 0, 1000 + x, 200)), (ACTIVE, rect(1000, 200, 1400, 400)), (PPLUS, rect(1000, 0, 1400, 400))]);
        shapes
    };
    assert_eq!(run(silicided(), &with_notch(250), &NAMES)?.findings(), []);
    assert_eq!(run(silicided(), &with_notch(249), &NAMES)?.findings()[0], too_small(rect(1000, 0, 1400, 400)));
    Ok(())
}

/// Implants cut the diffusion into more rectangles than it has, so the limit holds for those too.
#[test]
fn the_pieces_between_implants_are_counted() -> Result<()> {
    let (bench, view) = drawn(silicided(), &tied(700), &NAMES)?;
    let run = |diffusion| extract_within(&bench.database, view, &bench.technology, Limits { diffusion, ..LIMITS });
    assert_eq!(run(3)?.findings(), []);
    let reason = "the merged active has 3 rectangles outside gates, divided at the edges of implants, more than the limit of 2";
    assert_eq!(refusal(run(2)), format!("lvs::extract_netlist does not support this: {reason}"));
    Ok(())
}

/// Every further implant can double the regions that are compared with the next one.
#[test]
fn too_many_combinations_of_implants_are_refused() -> Result<()> {
    let implants: Vec<_> = (30..37).map(LayerId).collect();
    let mut technology = silicided();
    let like = technology.device("nmos_core")?.clone();
    for &implant in &implants {
        declare(&mut technology, implant, false);
        let name = format!("nmos{}", implant.0);
        technology.devices.push(DeviceDef { name: name.clone(), spice_model: name.clone(), ..like.clone() });
        layout_of(&mut technology, &name).implant = Some(implant);
    }
    // Square number n is under the implants whose bits n has.
    let squares = |count: usize| -> Vec<(LayerId, Rect)> {
        let places = (0..count).zip((0..).step_by(200)).map(|(number, x)| (number, rect(x, 0, x + 100, 100)));
        let under = |number: usize| implants.iter().enumerate().filter(move |(bit, _)| number >> bit & 1 == 1).map(|(_, &implant)| implant);
        places.flat_map(|(number, area)| [ACTIVE].into_iter().chain(under(number)).map(move |layer| (layer, area))).collect()
    };
    assert_eq!(run(technology.clone(), &squares(64), &[])?.scope().idle_diffusion, 64);
    let reason = "active layer 1 is under more than 64 different sets of implants";
    assert_eq!(refusal(run(technology, &squares(65), &[])), format!("lvs::extract_netlist does not support this: {reason}"));
    Ok(())
}

/// Doubling an L with arms as long as the coordinate range is refused, not wrapped around.
#[test]
fn a_tap_too_long_to_measure_is_refused() -> Result<()> {
    let end = Coord::MAX;
    let shapes =
        [(ACTIVE, rect(-end, 0, end, 100)), (ACTIVE, rect(0, 100, 100, 400)), (PPLUS, rect(-end, 0, end, 400)), (ACTIVE, rect(0, 400, 100, 500))];
    let labels = [(ACTIVE, p(50, 50), "S")];
    assert!(refusal(run(silicided(), &shapes, &labels)).contains("overflow"));
    // A plain long strip needs no doubling. It is low and holds no square.
    let strip = [(ACTIVE, rect(-end, 0, end, 249)), (PPLUS, rect(0, 0, end, 249))];
    assert!(problems(&run(silicided(), &strip, &labels)?).contains(&Problem::PartlyCovered { by: vec![PPLUS] }));
    let strip = [(ACTIVE, rect(-end, 0, end, 250)), (PPLUS, rect(0, 0, end, 250))];
    assert_eq!(taps(&run(silicided(), &strip, &labels)?), (1, 1, 0));
    Ok(())
}

#[test]
fn an_implant_that_ends_along_a_channel_leaves_no_transistor() -> Result<()> {
    let channel = |area| vec![Finding { problem: Problem::PartlyCovered { by: vec![PPLUS] }, places: active(area) }];
    let of_channel = |extraction: &Extraction| {
        assert_eq!(extraction.devices(), []);
        extraction.findings()[..1].to_vec()
    };
    // The implant begins at the gate, in the channel, or covers half of the source along it, or one step.
    for area in [rect(500, -100, 1100, 700), rect(499, -100, 1100, 700), rect(500, 300, 1100, 700), rect(500, 599, 1100, 700)] {
        let mut shapes = tied(700);
        shapes[2].1 = area;
        assert_eq!(of_channel(&run(silicided(), &shapes, &NAMES)?), channel(rect(400, 0, 500, 600)), "{area:?}");
    }
    // One step away from the gate is a tap beside a source that is one step long.
    assert_eq!(run(silicided(), &tied(501), &NAMES)?.findings(), []);
    Ok(())
}

/// Without the size nothing changes: diffusion with two implants is one piece, and belongs to its channel.
#[test]
fn a_package_that_gives_no_size_has_no_abutted_taps() -> Result<()> {
    let extraction = run(with_sizes([None; 2]), &tied(700), &NAMES)?;
    assert_eq!(extraction.findings()[0], Finding { problem: Problem::PartlyCovered { by: vec![PPLUS] }, places: active(rect(400, 0, 500, 600)) });
    assert_eq!(extraction.devices(), []);
    // The taps of the other device say that the surface connects implants. It does not help the tap of this one.
    let extraction = run(with_sizes([None, Some(250)]), &tied(700), &NAMES)?;
    assert_eq!(extraction.findings()[0], Finding { problem: Problem::PartlyCovered { by: vec![PPLUS] }, places: active(rect(700, 0, 1000, 600)) });
    assert_eq!(extraction.devices().len(), 1);
    Ok(())
}

#[test]
fn a_source_tied_to_a_substrate_on_another_net_is_reported() -> Result<()> {
    let mut shapes = tied(700);
    shapes.extend([(ACTIVE, rect(3000, 0, 3300, 300)), (PPLUS, rect(3000, 0, 3300, 300))]);
    let labels = [&NAMES[..], &[(ACTIVE, p(3100, 100), "VSS")]].concat();
    let extraction = run(silicided(), &shapes, &labels)?;
    assert_eq!(problems(&extraction), [Problem::TapsDisagree { body: 0, nets: vec!["S".into(), "VSS".into()] }]);
    // A wire between the two makes them one net.
    shapes.extend([(CONTACT, rect(900, 280, 920, 300)), (CONTACT, rect(3140, 200, 3160, 220)), (METAL1, rect(900, 200, 3160, 300))]);
    let extraction = run(silicided(), &shapes, &NAMES)?;
    assert_eq!((extraction.findings(), taps(&extraction)), (&[][..], (2, 0, 0)));
    Ok(())
}

/// Metal is not needed: the source is a net because the transistor has it.
#[test]
fn a_tie_counts_without_any_wire_on_its_diffusion() -> Result<()> {
    let extraction = run(silicided(), &tied(700), &NAMES[..2])?;
    assert_eq!((extraction.findings(), taps(&extraction)), (&[][..], (1, 0, 0)));
    let line = &extraction.partial_netlist().subcircuits[0].devices[0];
    let [first, _, second, bulk] = &line.terminals[..] else { panic!("{line:?}") };
    assert!((first == bulk) != (second == bulk), "{line:?}");
    // The same diffusion without a gate is connected to nothing, and one conductor.
    let mut shapes = tied(700);
    shapes.remove(1);
    assert_eq!(taps(&run(silicided(), &shapes, &[])?), (0, 0, 1));
    Ok(())
}

/// A rail with its implant, and a spur of the rail that leaves the implant.
#[test]
fn a_spur_that_a_tap_shorts_is_counted_and_no_finding() -> Result<()> {
    let rail = [(ACTIVE, rect(0, 0, 2000, 300)), (PPLUS, rect(-50, -50, 2050, 350))];
    let spur = (ACTIVE, rect(400, 300, 500, 900));
    let outside = active(rect(400, 350, 500, 900));
    let labels = [(ACTIVE, p(1000, 100), "VSS")];
    let extraction = run(silicided(), &[&rail[..], &[spur]].concat(), &labels)?;
    assert_eq!((extraction.findings(), taps(&extraction)), (&[][..], (1, 1, 0)));
    assert_eq!(extraction.scope().shorted_junctions, 1);

    // Alone on a net, nothing explains it.
    let unexplained = Problem::UnexplainedDiffusion { covers: vec![] };
    let alone = run(silicided(), &[spur], &[(ACTIVE, p(450, 800), "VSS")])?;
    assert_eq!(alone.findings(), [Finding { problem: unexplained.clone(), places: active(rect(400, 300, 500, 900)) }]);
    // Neither does a tap too small to count.
    let small = [(ACTIVE, rect(0, 0, 2000, 240)), (PPLUS, rect(-50, -50, 2050, 240)), (ACTIVE, rect(400, 240, 500, 900))];
    let extraction = run(silicided(), &small, &labels)?;
    assert_eq!(extraction.findings().len(), 2);
    assert!(problems(&extraction).contains(&unexplained));
    assert_eq!(taps(&extraction), (0, 0, 0));
    // A piece under layers that are no source stays a finding beside a good tap.
    let extraction = run(silicided(), &[&rail[..], &[spur, (NPLUS, rect(300, 350, 600, 1000))]].concat(), &labels)?;
    assert_eq!(extraction.findings(), [Finding { problem: Problem::UnexplainedDiffusion { covers: vec![NPLUS] }, places: outside }]);
    Ok(())
}

/// A tap shorts a junction to its own body. The junction of diffusion with another body stays.
#[test]
fn a_tap_of_another_body_shorts_nothing() -> Result<()> {
    let shapes = |tap: &[LayerId]| -> Vec<(LayerId, Rect)> {
        [(ACTIVE, rect(0, 0, 800, 400))].into_iter().chain(tap.iter().map(|&layer| (layer, rect(400, -100, 900, 500)))).collect()
    };
    let labels = [(ACTIVE, p(100, 100), "A")];
    assert_eq!(taps(&run(silicided(), &shapes(&[PPLUS]), &labels)?), (1, 1, 0));
    let extraction = run(silicided(), &shapes(&[NPLUS, NWELL]), &labels)?;
    assert_eq!(extraction.findings(), [Finding { problem: Problem::UnexplainedDiffusion { covers: vec![] }, places: active(rect(0, 0, 400, 400)) }]);
    assert_eq!(taps(&extraction), (1, 0, 0));
    // A second spur that touches the tap in a corner only.
    let mut corner = shapes(&[PPLUS]);
    corner.extend([(ACTIVE, rect(900, 500, 1000, 800)), (ACTIVE, rect(800, 400, 900, 500))]);
    assert_eq!(taps(&run(silicided(), &corner, &labels)?).1, 1);
    Ok(())
}

/// The edges of wells and markers divide nothing.
#[test]
fn a_well_that_ends_over_a_source_is_reported() -> Result<()> {
    for layer in [NWELL, LOW_VT] {
        let mut shapes = tied(700);
        shapes.push((layer, rect(600, -100, 1100, 700)));
        let extraction = run(silicided(), &shapes, &NAMES)?;
        assert_eq!(extraction.devices(), [], "{layer:?}");
        assert!(problems(&extraction).contains(&Problem::PartlyCovered { by: vec![layer] }), "{:?}", extraction.findings());
    }
    Ok(())
}

/// Two drains on one strip, with the implant and the well of the PMOS beginning on one line. There each drain touches the
/// body of the other transistor, which no netlist shows.
#[test]
fn a_well_that_ends_with_an_implant_between_two_drains_is_reported() -> Result<()> {
    let shapes = |well: Coord| {
        vec![
            (ACTIVE, rect(0, 0, 2000, 600)),
            (GATE, rect(500, -180, 600, 900)),
            (GATE, rect(1600, -180, 1700, 900)),
            (GATE, rect(500, 800, 1700, 900)),
            // The taps abut the sources, so that every body is on a net.
            (PPLUS, rect(-100, -100, 300, 700)),
            (PPLUS, rect(1000, -100, 1750, 700)),
            (NPLUS, rect(1750, -100, 2200, 700)),
            (NWELL, rect(well, -300, 2300, 950)),
        ]
    };
    let labels = [(ACTIVE, p(50, 100), "VSS"), (GATE, p(550, 850), "A"), (ACTIVE, p(990, 100), "Y"), (ACTIVE, p(1990, 100), "VDD")];
    let mut technology = with_sizes([Some(250), Some(250)]);
    technology.devices.retain(|device| device.name == "nmos_core" || device.name == "pmos_core");
    let schematic = "t\n.subckt inv A Y VDD VSS\nMN Y A VSS VSS nmos_core_model w=600n l=100n\nMP Y A VDD VDD pmos_core_model w=600n l=100n\n.ends\n";
    let channels = [rect(500, 0, 600, 600), rect(1600, 0, 1700, 600)];
    let crossed = channels.map(|area| Finding { problem: Problem::PartlyCovered { by: vec![NWELL] }, places: active(area) });
    for well in [1000, 999, 1001, 900, 1100] {
        let extraction = run(technology.clone(), &shapes(well), &labels)?;
        assert!(!matched(&extraction, schematic), "{well}");
        assert_eq!(extraction.findings(), crossed, "{well}");
    }
    // A gap in the strip leaves two drains, each in its own body.
    let mut apart = shapes(1000);
    apart[0].1.max.x = 900;
    apart.push((ACTIVE, rect(1100, 0, 2000, 600)));
    apart.extend([(CONTACT, rect(850, 100, 870, 120)), (CONTACT, rect(1150, 100, 1170, 120)), (METAL1, rect(840, 90, 1180, 130))]);
    let extraction = run(technology, &apart, &[labels[0], labels[1], (METAL1, p(1000, 100), "Y"), labels[3]])?;
    assert_eq!(extraction.findings(), []);
    assert!(matched(&extraction, schematic));
    Ok(())
}

#[test]
fn a_technology_with_two_sizes_for_one_tap_is_refused() -> Result<()> {
    let mut technology = silicided();
    let mut second = technology.devices[0].clone();
    (second.name, second.spice_model) = ("second".into(), "second".into());
    second.layout.as_mut().unwrap().markers = vec![LOW_VT];
    second.layout.as_mut().unwrap().bulk_tap.as_mut().unwrap().abutted_min = Some(260);
    technology.devices.push(second);
    let text = refusal(run(technology.clone(), &tied(700), &NAMES));
    assert!(text.contains("another smallest abutted size"), "{text}");
    technology.devices.pop();
    layout_of(&mut technology, "nmos_core").bulk_tap.as_mut().unwrap().abutted_min = Some(0);
    let text = refusal(run(technology, &tied(700), &NAMES));
    assert!(text.contains("smallest abutted tap that is not positive"), "{text}");
    Ok(())
}
