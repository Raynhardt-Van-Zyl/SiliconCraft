//! Every number and every problem of the definitions, each next to its nearest legal neighbour.

use super::*;

/// The gate and active of [`NMOS`] in the order of its shapes.
const ACTIVE_AT: usize = 0;
const GATE_AT: usize = 1;
const NPLUS_AT: usize = 2;

fn extract_with(technology: Technology, shapes: &[(LayerId, Rect)]) -> Result<Extraction> {
    let (bench, view) = drawn(technology, shapes, &NMOS_LABELS)?;
    bench.extract(view)
}

/// The extraction with one gate and one active.
fn gate_over(gate: Rect, active: Rect) -> Result<Extraction> {
    let (bench, view) = drawn(documented(), &nmos_with(&[(GATE_AT, gate), (ACTIVE_AT, active), (NPLUS_AT, rect(-200, -200, 500, 500))], &[]), &[])?;
    bench.extract(view)
}

/// A finding makes the result incomplete, refuses the netlist, and is never part of a match.
#[track_caller]
fn is_reported(extraction: &Extraction, expected: &[(Problem, &[Place])]) {
    let expected: Vec<_> = expected.iter().map(|(problem, places)| Finding { problem: problem.clone(), places: places.to_vec() }).collect();
    assert_eq!(extraction.findings(), expected);
    assert!(!extraction.is_complete());
    let text = refusal(extraction.netlist());
    assert!(text.starts_with("lvs::Extraction::netlist") && text.contains(&expected[0].problem.to_string()), "{text}");
    assert!(text.contains(&format!("The first of {} findings", expected.len())), "{text}");
    let report = compared(extraction, NMOS_NETLIST, &CompareOptions::default()).unwrap();
    assert!(matches!(&report.verdict, Verdict::Incomplete { findings, .. } if *findings == expected.len()), "{:?}", report.verdict);
    assert!(!report.matched());
    names_lead_back(extraction, &report);
}

#[track_caller]
fn is_clean(extraction: &Extraction) {
    assert_eq!(extraction.findings(), []);
    assert!(extraction.is_complete() && extraction.netlist().is_ok());
    assert!(matched(extraction, NMOS_NETLIST));
}

fn on(layer: LayerId, area: Rect) -> Place {
    Place { layer, area }
}

#[test]
fn a_transistor_has_its_size_its_nets_and_its_place() -> Result<()> {
    let extraction = base()?;
    is_clean(&extraction);
    assert_eq!(lines(&extraction), ["M_100_0 D G S B nmos_core_model w=240n l=100n"]);
    let expected = ExtractedDevice {
        name: "M_100_0".into(),
        device: "nmos_core".into(),
        active: ACTIVE,
        gate: GATE,
        channel: rect(100, 0, 200, 240),
        width: 240,
        length: 100,
        body: 0,
    };
    assert_eq!(extraction.devices(), std::slice::from_ref(&expected));
    assert_eq!(extraction.device("m_100_0"), Some(&expected));
    assert_eq!(extraction.device("M_100_1"), None);
    assert_eq!((extraction.top(), extraction.cell()), ("top", "top"));
    assert_eq!(extraction.partial_netlist().subcircuits[0].ports, ["B", "D", "G", "S"]);

    // The parts of the diffusion are two nets, and the names lead to them.
    let Some(NetPlace::Conductors(drain)) = extraction.net("d") else { panic!("{:?}", extraction.net("d")) };
    assert_eq!(extraction.net_name(drain), Some("D"));
    assert_eq!(extraction.connectivity().net_rectangles(drain)?[&ACTIVE], [rect(200, 0, 300, 240)]);
    assert_eq!((extraction.net("q"), extraction.net_name(99)), (None, None));
    assert_eq!(extraction.provenance().revision, extraction.connectivity().provenance().revision);
    Ok(())
}

#[test]
fn a_turned_transistor_keeps_its_width_and_length() -> Result<()> {
    let mut bench = Bench::new()?;
    let (cell, view) = bench.cell("device")?;
    bench.draw(view, &NMOS)?;
    let (_, top) = bench.cell("top")?;
    let turned = Transform { rotation: Rotation::R90, offset: p(1000, 500), ..Transform::default() };
    bench.database.place_instance(top, cell, "turned", turned)?;
    let extraction = bench.extract(top)?;
    let [device] = extraction.devices() else { panic!("{:?}", extraction.devices()) };
    assert_eq!((device.channel, device.width, device.length), (rect(760, 600, 1000, 700), 240, 100));
    assert_eq!(device.name, "M_760_600");
    Ok(())
}

/// Every number about the shape of a channel in the definitions.
#[test]
fn a_channel_needs_diffusion_along_two_opposite_sides_and_nowhere_else() -> Result<()> {
    let active = rect(0, 0, 300, 240);
    let sides = |full, partial| Err(Problem::ChannelSides { full, partial });
    for (what, gate, active, expected) in [
        ("across", rect(100, -20, 200, 260), active, Ok((240, 100))),
        ("flush at both edges", rect(100, 0, 200, 240), active, Ok((240, 100))),
        ("1 past both edges", rect(100, -1, 200, 241), active, Ok((240, 100))),
        ("ends 1 inside", rect(100, 1, 200, 260), active, sides(3, 0)),
        ("ends inside", rect(100, 50, 200, 300), active, sides(3, 0)),
        ("inside on all sides", rect(100, 50, 200, 100), active, sides(4, 0)),
        ("over the edge", rect(-50, -20, 50, 260), active, sides(1, 0)),
        ("over everything", rect(-50, -20, 350, 260), active, sides(0, 0)),
        ("over a corner", rect(-50, -20, 50, 100), active, sides(2, 0)),
        ("1 of diffusion left", rect(1, -20, 299, 260), active, Ok((240, 298))),
        ("along x", rect(-20, 100, 320, 200), active, Ok((300, 100))),
    ] {
        let extraction = gate_over(gate, active)?;
        let found = match extraction.devices() {
            [device] => Ok((device.width, device.length)),
            _ => Err(extraction.findings()[0].problem.clone()),
        };
        assert_eq!(found, expected, "{what}");
    }
    Ok(())
}

#[test]
fn only_the_part_of_the_diffusion_against_the_channel_counts() -> Result<()> {
    // The drain is narrower than the channel, or wider, or there are two of them.
    for (drain, expected) in [
        (vec![rect(200, 0, 300, 120)], Err((1, 1))),
        (vec![rect(200, 0, 300, 239)], Err((1, 1))),
        (vec![rect(200, 0, 300, 240)], Ok(240)),
        (vec![rect(200, -60, 300, 300)], Ok(240)),
        (vec![rect(200, 0, 300, 100), rect(200, 140, 300, 240)], Err((1, 1))),
        (vec![rect(200, 0, 300, 100), rect(200, 100, 300, 240)], Ok(240)),
        (vec![rect(200, 240, 300, 300)], Err((1, 0))),
    ] {
        let mut shapes = nmos_with(&[(ACTIVE_AT, rect(0, 0, 200, 240)), (NPLUS_AT, rect(-200, -200, 500, 500))], &[]);
        shapes.extend(drain.iter().map(|&area| (ACTIVE, area)));
        let (bench, view) = drawn(documented(), &shapes, &[])?;
        let extraction = bench.extract(view)?;
        match expected {
            Ok(width) => assert_eq!(extraction.devices().iter().map(|device| device.width).collect::<Vec<_>>(), [width], "{drain:?}"),
            Err((full, partial)) => assert_eq!(extraction.findings()[0].problem, Problem::ChannelSides { full, partial }, "{drain:?}"),
        }
    }
    Ok(())
}

#[test]
fn channels_that_are_not_rectangles_are_reported() -> Result<()> {
    let place = |x0, y0, x1, y1| vec![on(ACTIVE, rect(x0, y0, x1, y1))];
    let bent = extract_with(documented(), &nmos_with(&[], &[(GATE, rect(200, 100, 260, 160))]))?;
    is_reported(&bent, &[(Problem::ChannelNotRectangle, &place(100, 0, 260, 240))]);
    // A ring gate, crossing gates and an L of active under one gate.
    for shapes in [
        nmos_with(
            &[(GATE_AT, rect(50, 50, 100, 200))],
            &[(GATE, rect(200, 50, 250, 200)), (GATE, rect(50, 50, 250, 80)), (GATE, rect(50, 170, 250, 200))],
        ),
        nmos_with(&[], &[(GATE, rect(-20, 100, 320, 140))]),
        nmos_with(&[(ACTIVE_AT, rect(0, 0, 150, 240))], &[(ACTIVE, rect(150, 0, 300, 100))]),
    ] {
        let (bench, view) = drawn(documented(), &shapes, &[])?;
        let extraction = bench.extract(view)?;
        assert_eq!((extraction.devices().len(), &extraction.findings()[0].problem), (0, &Problem::ChannelNotRectangle), "{shapes:?}");
    }
    // A bend beside the active leaves the channel straight.
    is_clean(&extract_with(documented(), &nmos_with(&[], &[(GATE, rect(200, 240, 260, 260))]))?);
    Ok(())
}

/// Active around one gate, so that source and drain are one piece.
#[test]
fn diffusion_that_meets_itself_around_the_gate_is_both_source_and_drain() -> Result<()> {
    // The gate ends in the gap that the active leaves above it.
    let around = [(ACTIVE, rect(0, 240, 50, 300)), (ACTIVE, rect(250, 240, 300, 300)), (ACTIVE, rect(0, 300, 300, 360))];
    let shapes = nmos_with(&[(GATE_AT, rect(100, -20, 200, 250)), (NPLUS_AT, rect(-30, -30, 330, 390))], &around);
    let (bench, view) = drawn(documented(), &shapes, &[(ACTIVE, p(20, 100), "S"), (GATE, p(150, 0), "G"), (ACTIVE, p(50, -350), "B")])?;
    let extraction = bench.extract(view)?;
    assert_eq!(problems(&extraction), []);
    assert_eq!(lines(&extraction), ["M_100_0 S G S B nmos_core_model w=240n l=100n"]);
    Ok(())
}

/// The documented package with a second gate layer, which no device uses yet.
fn two_gates() -> Technology {
    let mut technology = documented();
    declare(&mut technology, GATE2, true);
    let mut other = technology.devices[0].clone();
    (other.name, other.spice_model) = ("nmos_other".into(), "nmos_other_model".into());
    other.layout.as_mut().unwrap().gate = GATE2;
    technology.devices.push(other);
    technology
}

#[test]
fn two_gate_layers_over_one_channel_are_reported() -> Result<()> {
    let channel = [on(ACTIVE, rect(100, 0, 200, 240))];
    let both = Problem::SeveralGates { gates: vec![GATE, GATE2] };
    // Over all of the channel, over a corner of it, and beside it.
    is_reported(&extract_with(two_gates(), &nmos_with(&[], &[(GATE2, rect(100, -20, 200, 260))]))?, &[(both.clone(), &channel)]);
    is_reported(&extract_with(two_gates(), &nmos_with(&[], &[(GATE2, rect(100, 239, 101, 260))]))?, &[(both, &channel)]);
    is_clean(&extract_with(two_gates(), &nmos_with(&[], &[(GATE2, rect(100, 240, 200, 260))]))?);
    // On its own it is the gate of the other device.
    let other = extract_with(two_gates(), &nmos_with(&[(GATE_AT, rect(0, 0, 0, 0))], &[(GATE2, rect(100, -20, 200, 260))]))?;
    assert_eq!(other.devices()[0].device, "nmos_other");
    Ok(())
}

/// The documented package with a tap active of its own.
pub(super) fn own_tap() -> Technology {
    let mut technology = documented();
    declare(&mut technology, TAP, true);
    layout_of(&mut technology, "nmos_core").bulk_tap.as_mut().unwrap().active = TAP;
    technology
}

#[test]
fn diffusion_layers_that_meet_are_reported_and_a_gap_is_enough() -> Result<()> {
    let tap = |x, y| [(TAP, rect(x, y, x + 50, y + 50)), (PPLUS, rect(x, y, x + 50, y + 50))];
    let labels = [(ACTIVE, p(50, 100), "S"), (GATE, p(150, 250), "G"), (ACTIVE, p(250, 100), "D"), (TAP, p(40, -1000), "B")];
    let run = |more: &[(LayerId, Rect)]| {
        let own = [(TAP, rect(0, -1000, 50, -950)), (PPLUS, rect(0, -1000, 50, -950))];
        let shapes: Vec<_> = nmos_with(&[(3, rect(0, 0, 0, 0)), (4, rect(0, 0, 0, 0))], more).into_iter().chain(own).collect();
        let (bench, view) = drawn(own_tap(), &shapes, &labels)?;
        bench.extract(view)
    };
    is_clean(&run(&[])?);
    let meets = Problem::DiffusionLayersMeet { other: TAP };
    let channel = [on(ACTIVE, rect(100, 0, 200, 240))];
    // Beside the drain, over the source, and over the channel itself, where the gate covers all of it.
    is_reported(&run(&tap(300, 0))?, &[(meets.clone(), &channel)]);
    is_reported(&run(&tap(10, 10)[..1])?, &[(meets.clone(), &channel)]);
    is_reported(
        &run(&[(TAP, rect(120, 50, 180, 90))])?,
        &[(meets.clone(), &channel), (Problem::ChannelSides { full: 0, partial: 0 }, &[on(TAP, rect(120, 50, 180, 90))])],
    );
    // One step away, and at a corner only.
    is_clean(&run(&tap(301, 0)[..1])?);
    is_clean(&run(&tap(300, 240)[..1])?);

    // Both are connected pieces beside no channel. Only the connected one is reported.
    let apart = [(ACTIVE, rect(0, 1000, 50, 1050)), (PPLUS, rect(0, 1000, 90, 1050)), (TAP, rect(50, 1000, 90, 1050))];
    let (bench, view) = drawn(own_tap(), &apart, &[(TAP, p(80, 1020), "B")])?;
    let extraction = bench.extract(view)?;
    assert_eq!(
        extraction.findings(),
        [Finding { problem: Problem::DiffusionLayersMeet { other: ACTIVE }, places: vec![on(TAP, rect(50, 1000, 90, 1050))] }]
    );
    assert_eq!(extraction.scope().idle_diffusion, 1);
    let moved = [(ACTIVE, rect(0, 1000, 50, 1050)), (PPLUS, rect(0, 1000, 91, 1050)), (TAP, rect(51, 1000, 91, 1050))];
    let (bench, view) = drawn(own_tap(), &moved, &[(TAP, p(80, 1020), "B")])?;
    assert_eq!((bench.extract(view)?.findings(), bench.extract(view)?.bodies()[0].taps), (&[][..], 1));
    Ok(())
}

/// Each active layer is read by itself, and still everything is in one order: from below, then from the left.
#[test]
fn transistors_and_findings_are_in_the_order_of_their_places() -> Result<()> {
    let mut technology = documented();
    declare(&mut technology, TAP, true);
    let mut other = technology.devices[0].clone();
    other.name = "nmos_other".into();
    other.layout.as_mut().unwrap().active = TAP;
    technology.devices.push(other);
    let places = [(ACTIVE, 0, 1000), (ACTIVE, 3000, 0), (TAP, 2000, 500), (TAP, 1000, 0)];
    let run = |implant: bool| {
        let one = |&(layer, x, y): &(LayerId, Coord, Coord)| {
            let covers = implant.then(|| (NPLUS, rect(x, y, x + 300, y + 240)));
            [(layer, rect(x, y, x + 300, y + 240)), (GATE, rect(x + 100, y - 20, x + 200, y + 260))].into_iter().chain(covers)
        };
        let shapes: Vec<_> = places.iter().flat_map(one).chain([(ACTIVE, rect(500, 700, 600, 800))]).collect();
        let (bench, view) = drawn(technology.clone(), &shapes, &[(ACTIVE, p(550, 750), "X")])?;
        bench.extract(view)
    };
    let names: Vec<_> = run(true)?.devices().iter().map(|device| device.name.clone()).collect();
    assert_eq!(names, ["M_1100_0", "M_3100_0", "M_2100_500", "M_100_1000"]);
    let channel = |layer, x, y| Finding { problem: Problem::NoSuchDevice { covers: vec![] }, places: vec![on(layer, rect(x, y, x + 100, y + 240))] };
    let piece = Finding { problem: Problem::UnexplainedDiffusion { covers: vec![] }, places: vec![on(ACTIVE, rect(500, 700, 600, 800))] };
    assert_eq!(run(false)?.findings(), [channel(TAP, 1100, 0), channel(ACTIVE, 3100, 0), channel(TAP, 2100, 500), piece, channel(ACTIVE, 100, 1000)]);
    Ok(())
}

#[test]
fn a_cover_that_is_1_nm_short_is_reported_wherever_it_ends() -> Result<()> {
    let channel = [on(ACTIVE, rect(100, 0, 200, 240))];
    is_clean(&extract_with(documented(), &nmos_with(&[(NPLUS_AT, rect(0, 0, 300, 240))], &[]))?);
    let short = [
        rect(1, 0, 300, 240),
        rect(0, 1, 300, 240),
        rect(0, 0, 299, 240),
        rect(0, 0, 300, 239),
        rect(0, 0, 200, 240),
        rect(100, 0, 200, 240),
        rect(0, 0, 100, 240),
        rect(299, 239, 400, 400),
    ];
    for nplus in short {
        let extraction = extract_with(documented(), &nmos_with(&[(NPLUS_AT, nplus)], &[]))?;
        is_reported(&extraction, &[(Problem::PartlyCovered { by: vec![NPLUS] }, &channel)]);
    }
    // Other layers over a part of it count in the same way, and those that only touch it do not.
    for (layer, area, expected) in [
        (LOW_VT, rect(299, 0, 400, 240), Some(vec![LOW_VT])),
        (NWELL, rect(-50, -50, 150, 300), Some(vec![NWELL])),
        (LOW_VT, rect(300, 0, 400, 240), None),
        (PPLUS, rect(-100, 240, 400, 300), None),
    ] {
        let extraction = extract_with(documented(), &nmos_with(&[], &[(layer, area)]))?;
        match expected {
            Some(by) => is_reported(&extraction, &[(Problem::PartlyCovered { by }, &channel)]),
            None => is_clean(&extraction),
        }
    }
    let both = extract_with(documented(), &nmos_with(&[(NPLUS_AT, rect(0, 0, 200, 240))], &[(PPLUS, rect(200, 0, 300, 240))]))?;
    is_reported(&both, &[(Problem::PartlyCovered { by: vec![NPLUS, PPLUS] }, &channel)]);
    Ok(())
}

#[test]
fn the_layers_over_a_channel_have_to_be_those_of_one_device() -> Result<()> {
    let channel = [on(ACTIVE, rect(100, 0, 200, 240))];
    let all = rect(-50, -50, 350, 290);
    let none = rect(0, 0, 0, 0);
    let unknown = |covers: &[LayerId]| Problem::NoSuchDevice { covers: covers.to_vec() };
    for (nplus, more, covers) in [
        (all, vec![(LOW_VT, all)], vec![NPLUS, LOW_VT]),
        (all, vec![(NWELL, all)], vec![NPLUS, NWELL]),
        (none, vec![(PPLUS, all), (LOW_VT, all)], vec![PPLUS, LOW_VT]),
        (none, vec![(PPLUS, all)], vec![PPLUS]),
        (none, vec![], vec![]),
    ] {
        let extraction = extract_with(documented(), &nmos_with(&[(NPLUS_AT, nplus)], &more))?;
        is_reported(&extraction, &[(unknown(&covers), &channel)]);
    }
    // The layers of the two other devices, which differ by a marker.
    for (marker, device) in [(none, "pmos_core"), (all, "pmos_low_vt")] {
        let pmos = extract_with(documented(), &nmos_with(&[(NPLUS_AT, none)], &[(PPLUS, all), (NWELL, all), (LOW_VT, marker)]))?;
        assert_eq!(pmos.devices()[0].device, device);
    }
    Ok(())
}

/// The documented package with a second NMOS device that has these markers and limits.
fn with_second(markers: &[LayerId], model: &str, change: impl Fn(&mut MosLayout)) -> Technology {
    let mut technology = documented();
    declare(&mut technology, THICK, false);
    let mut second = technology.devices[0].clone();
    (second.name, second.spice_model) = ("nmos_second".into(), model.into());
    let layout = second.layout.as_mut().unwrap();
    layout.markers = markers.to_vec();
    change(layout);
    technology.devices.push(second);
    technology
}

#[test]
fn devices_that_differ_by_a_marker_are_told_apart_and_equal_ones_are_not() -> Result<()> {
    let marked = || with_second(&[THICK], "nmos_core_model", |_| ());
    let all = (THICK, rect(-50, -50, 350, 290));
    let extraction = extract_with(marked(), &NMOS)?;
    assert_eq!(extraction.devices()[0].device, "nmos_core");
    // The model says nothing about which of the two it is, so the scope does.
    let shared = [("nmos_core_model".to_owned(), vec!["nmos_core".to_owned(), "nmos_second".to_owned()])];
    assert_eq!(extraction.scope().shared_models, shared);
    let extraction = extract_with(marked(), &nmos_with(&[], &[all]))?;
    assert_eq!((extraction.devices()[0].device.as_str(), &extraction.scope().shared_models[..]), ("nmos_second", &shared[..]));
    assert!(matched(&extraction, NMOS_NETLIST));

    // The same layers cannot tell devices apart, whatever their sizes and whether or not they share a model.
    let channel = [on(ACTIVE, rect(100, 0, 200, 240))];
    let both = Problem::SeveralDevices { devices: vec!["nmos_core".into(), "nmos_second".into()] };
    for model in ["nmos_core_model", "another"] {
        is_reported(&extract_with(with_second(&[], model, |_| ()), &NMOS)?, &[(both.clone(), &channel)]);
    }
    let mut disjoint = with_second(&[], "another", |layout| layout.length = SizeLimits { min: 500, max: Some(1000) });
    layout_of(&mut disjoint, "nmos_core").length = SizeLimits { min: 100, max: Some(500) };
    let long = nmos_with(&[(GATE_AT, rect(100, -20, 700, 260)), (ACTIVE_AT, rect(0, 0, 800, 240)), (NPLUS_AT, rect(0, 0, 800, 240))], &[]);
    let (bench, view) = drawn(disjoint, &long, &[])?;
    assert_eq!(problems(&bench.extract(view)?)[..1], [both]);
    Ok(())
}

#[test]
fn sizes_outside_the_limits_are_reported_with_the_device() -> Result<()> {
    let wide = |width| {
        let shapes =
            nmos_with(&[(ACTIVE_AT, rect(0, 0, 300, width)), (GATE_AT, rect(100, -20, 200, width + 20)), (NPLUS_AT, rect(0, 0, 300, width))], &[]);
        let labels = [(ACTIVE, p(50, 100), "S"), (GATE, p(150, 0), "G"), (ACTIVE, p(250, 100), "D"), (ACTIVE, p(50, -350), "B")];
        let (bench, view) = drawn(documented(), &shapes, &labels)?;
        bench.extract(view)
    };
    let outside = |width, length| Problem::OutsideLimits { device: "nmos_core".into(), width, length };
    for (width, reported) in [(195, true), (200, false), (10_000, false), (10_005, true)] {
        let extraction = wide(width as Coord)?;
        assert_eq!(extraction.devices().iter().map(|device| device.width).collect::<Vec<_>>(), [width]);
        let expected = Finding { problem: outside(width, 100), places: vec![on(ACTIVE, rect(100, 0, 200, width as Coord))] };
        assert_eq!(extraction.findings(), if reported { vec![expected] } else { vec![] });
        let schematic = NMOS_NETLIST.replace("240n", &format!("{width}n"));
        let report = compared(&extraction, &schematic, &CompareOptions::default())?;
        // The netlist does not change, so only the verdict shows it.
        match &report.verdict {
            Verdict::Incomplete { findings: 1, found } if reported => assert!(matches!(**found, Verdict::Matched(_))),
            Verdict::Matched(_) if !reported => {}
            other => panic!("{width}: {other:?}"),
        }
    }
    let short = extract_with(documented(), &nmos_with(&[(GATE_AT, rect(100, -20, 199, 260))], &[]))?;
    assert_eq!(problems(&short), [outside(240, 99)]);
    Ok(())
}

#[test]
fn a_size_that_the_netlist_would_not_show_is_reported() -> Result<()> {
    let with = |parameters: &[&str], length: SizeLimits| {
        let mut technology = documented();
        technology.devices[0].parameters = parameters.iter().map(|&name| name.to_owned()).collect();
        layout_of(&mut technology, "nmos_core").length = length;
        extract_with(technology, &NMOS)
    };
    let any = SizeLimits { min: 100, max: None };
    let channel = [on(ACTIVE, rect(100, 0, 200, 240))];
    let hidden = |size| Problem::SizeNotInNetlist { device: "nmos_core".into(), size };

    // The declared spelling and order are kept.
    assert_eq!(lines(&with(&["L", "nf", "W", "ad", "m"], any)?), ["M_100_0 D G S B nmos_core_model L=100n W=240n"]);
    let extraction = with(&["L", "nf", "W", "ad", "m"], any)?;
    assert_eq!(extraction.scope().not_given, [("nmos_core".to_owned(), ["nf", "ad", "m"].map(str::to_owned).to_vec())]);
    is_clean(&extraction);

    is_reported(&with(&["w"], any)?, &[(hidden("l"), &channel)]);
    is_reported(&with(&["w"], SizeLimits { min: 100, max: Some(105) })?, &[(hidden("l"), &channel)]);
    is_reported(&with(&[], any)?, &[(hidden("w"), &channel), (hidden("l"), &channel)]);
    // One length only needs no parameter, because the limits say what it is.
    let fixed = SizeLimits { min: 100, max: Some(100) };
    let extraction = with(&["w"], fixed)?;
    assert_eq!((lines(&extraction), extraction.findings()), (vec!["M_100_0 D G S B nmos_core_model w=240n".to_owned()], &[][..]));
    is_reported(
        &with(&["w"], SizeLimits { min: 105, max: Some(105) })?,
        &[(Problem::OutsideLimits { device: "nmos_core".into(), width: 240, length: 100 }, &channel)],
    );
    Ok(())
}

#[test]
fn problems_say_in_one_line_what_to_change() {
    let every = [
        (Problem::ChannelNotRectangle, "use a straight gate"),
        (Problem::SeveralGates { gates: vec![GATE, GATE2] }, "gates on layers 2, 21 cover the channel"),
        (Problem::ChannelSides { full: 3, partial: 0 }, "along 3 whole sides and part of 0"),
        (Problem::DiffusionLayersMeet { other: TAP }, "meets diffusion on layer 20"),
        (Problem::PartlyCovered { by: vec![NPLUS] }, "a part of the diffusion is under layer 3"),
        (Problem::NoSuchDevice { covers: vec![] }, "no device under exactly no layer"),
        (Problem::SeveralDevices { devices: vec!["a".into(), "b".into()] }, "declares a, b with exactly these layers"),
        (Problem::OutsideLimits { device: "a".into(), width: 5, length: 6 }, "a is 5 nm wide and 6 nm long"),
        (Problem::SizeNotInNetlist { device: "a".into(), size: "l" }, "no parameter \"l\", so its length cannot be compared"),
        (Problem::UnexplainedDiffusion { covers: vec![NPLUS] }, "under layer 3 is neither the source, drain nor tap"),
        (Problem::BodyWithoutTap { body: 0 }, "the substrate has transistors and no connected tap"),
        (Problem::TapsDisagree { body: 2, nets: vec!["a".into(), "b".into()] }, "the taps of well 2 are on different nets: a, b"),
        (Problem::BodiesNotIsolated { bodies: vec![0, 1], nets: vec!["a".into(), "b".into()] }, "the substrate, well 1 are one piece of silicon"),
        (Problem::Short { net: 3, names: vec!["a".into(), "b".into()] }, "net 3 has several names: a, b"),
        (Problem::NameOnSeveralNets { name: "a".into(), nets: vec![0, 3] }, "\"a\" names nets that do not connect: 0, 3"),
        (
            Problem::GroundOnSeveralNets { names: vec!["0".into(), "GND".into()], nets: vec![2, 5] },
            "\"0\", \"GND\" are all names of the ground, but the nets with them do not connect: 2, 5",
        ),
        (Problem::UnusableName { name: "a b".into() }, "\"a b\" cannot be a name in the netlist"),
        (Problem::PortWithoutNet { name: "a".into() }, "no label puts the port \"a\" on a net"),
        (Problem::LooseLabel { text: "a".into(), conductor: None }, "the label \"a\" is not on one conductor of its layer"),
        (
            Problem::LooseLabel { text: "gap".into(), conductor: Some(METAL1) },
            "the label \"gap\" is not on one conductor of layer 11, which its layer belongs to",
        ),
        (Problem::DanglingCut, "a conductor that it does not join"),
        (Problem::WithoutArea, "no width or no height"),
        (
            Problem::UncoveredPin { conductor: METAL1, gap: p(-3, 7) },
            "the pin is not wholly on layer 11, which its layer belongs to: nothing is there at (-3, 7); a pin is not read as conductor",
        ),
    ];
    for (problem, expected) in every {
        let text = problem.to_string();
        assert!(text.contains(expected) && !text.contains('\n'), "{text}");
    }
}
