//! Limits, and the ends of the coordinate range.

use siliconcraft_netlist::parse_spice_number;

use super::*;

const MOST: Limits = Limits { channels: 16, diffusion: 17, wells: 4, lists: 1 << 20 };

fn run(shapes: &[(LayerId, Rect)], limits: Limits) -> Result<Extraction> {
    let (bench, view) = drawn(documented(), shapes, &[])?;
    extract_within(&bench.database, view, &bench.technology, limits)
}

/// Gates in a row over one piece of active.
fn row(count: i64) -> Vec<(LayerId, Rect)> {
    let gates = (0..count).map(|at| (GATE, rect(200 * at + 100, -20, 200 * at + 200, 260)));
    [(ACTIVE, rect(0, 0, 200 * count + 100, 240)), (NPLUS, rect(-30, -30, 200 * count + 130, 270))].into_iter().chain(gates).collect()
}

#[test]
fn each_limit_holds_up_to_its_number_and_refuses_the_next() -> Result<()> {
    assert_eq!(run(&row(15), MOST)?.devices().len(), 15);
    assert_eq!(run(&row(16), MOST)?.devices().len(), 16);
    let text = refusal(run(&row(17), MOST));
    assert_eq!(text, "lvs::extract_netlist does not support this: the merged active has 17 rectangles under gates, more than the limit of 16");
    // Crossing stripes have a channel at every crossing.
    let stripes = |across: i64, up: i64| -> Vec<_> {
        let active = (0..up).map(|at| (ACTIVE, rect(0, 100 * at, 10_000, 100 * at + 50)));
        active.chain((0..across).map(|at| (GATE, rect(100 * at + 50, -10, 100 * at + 100, 10_000)))).collect()
    };
    let text = refusal(run(&stripes(5, 4), MOST));
    assert!(text.contains("20 rectangles under gates, more than the limit of 16"), "{text}");

    let text = refusal(run(&row(16), Limits { diffusion: 16, ..MOST }));
    assert!(text.contains("the merged active has 17 rectangles outside gates, more than the limit of 16"), "{text}");

    let wells = |count: i64| (0..count).map(|at| (NWELL, rect(100 * at, 0, 100 * at + 50, 50))).collect::<Vec<_>>();
    for count in [3, 4] {
        assert_eq!(run(&wells(count), MOST)?.bodies().len(), 1 + count as usize);
    }
    let text = refusal(run(&wells(5), MOST));
    assert!(text.contains("the merged wells have 5 rectangles, more than the limit of 4"), "{text}");
    assert_eq!((LIMITS.channels, LIMITS.diffusion, LIMITS.wells, LIMITS.lists), (1 << 18, 1 << 21, 1 << 18, 1 << 30));
    Ok(())
}

/// Nothing is traced before the channels are counted, and coincident shapes count once.
#[test]
fn channels_are_counted_after_merging_and_before_connectivity() -> Result<()> {
    let mut shapes = row(17);
    shapes.push((METAL1, rect(0, 0, 10, 10)));
    let (mut bench, view) = drawn(documented(), &shapes, &[])?;
    let wire = Geometry::Path(Path { points: vec![p(0, 0), p(90, 90)], width: 20, end: PathEnd::Flush });
    bench.database.insert_shape(view, METAL2, wire)?;
    let run = |limits| extract_within(&bench.database, view, &bench.technology, limits);
    assert!(refusal(run(MOST)).contains("17 rectangles under gates"));
    assert!(refusal(run(LIMITS)).contains("a sloped wire"));

    let same: Vec<_> = (0..9).flat_map(|_| row(16)).collect();
    let (bench, view) = drawn(documented(), &same, &[])?;
    assert_eq!(extract_within(&bench.database, view, &bench.technology, MOST)?.devices().len(), 16);
    Ok(())
}

/// A technology in which `devices` devices have the layers of nmos_core and names of `length` bytes.
fn twins(devices: usize, length: usize) -> Technology {
    let mut technology = documented();
    let like = technology.devices[0].clone();
    technology.devices = (0..devices).map(|at| DeviceDef { name: format!("{}{at}", "n".repeat(length - 1)), ..like.clone() }).collect();
    technology
}

/// Whatever a result repeats for each transistor, well or finding is counted before it is made. The name here
/// makes up nearly all of the bytes, so the limit also shows how often it is there.
#[test]
fn names_that_a_result_repeats_are_counted_before_they_are_made() -> Result<()> {
    const LENGTH: usize = 20_000;
    let name = "n".repeat(LENGTH);
    let metal = |shapes: Vec<(LayerId, Rect)>| shapes.into_iter().chain([(METAL1, rect(0, 0, 1000, 300))]).collect::<Vec<_>>();
    // Fingers with one gate, and a tap in each of three wells under one piece of metal.
    let fingers = metal(vec![]).into_iter().chain(row(5)).chain([(GATE, rect(100, 250, 1100, 260))]).collect::<Vec<_>>();
    let wells = metal(
        (0..3)
            .flat_map(|at| {
                [(NWELL, 0, 250), (ACTIVE, 50, 200), (NPLUS, 50, 200), (CONTACT, 100, 120)]
                    .map(|(layer, from, to)| (layer, rect(300 * at + from, from, 300 * at + to, to)))
            })
            .collect(),
    );
    // A transistor with all four terminals on one piece of metal.
    let mut tied = metal(NMOS.map(|(layer, area)| (layer, rect(area.min.x, area.min.y + 400, area.max.x, area.max.y + 400))).to_vec());
    tied.extend([(20, 420), (120, 645), (250, 420), (50, 50)].map(|(x, y)| (CONTACT, rect(x, y, x + 20, y + 10))));
    tied.push((METAL1, rect(0, 0, 300, 700)));
    // A device whose limits every finger breaks, and one of which only the model name is long.
    let mut wide = twins(1, LENGTH);
    layout_of(&mut wide, &format!("{}0", "n".repeat(LENGTH - 1))).width.min = 1000;
    let mut model = documented();
    model.devices[0].spice_model = name.clone();
    let on_gate = [(GATE, p(150, 255), &*name)];
    for (technology, shapes, labels, copies, last) in [
        (documented(), &fingers, &on_gate[..], 5, "the transistor at (900, 0) to (1000, 240) on layer 1"),
        (documented(), &tied, &[(METAL1, p(5, 5), &*name)], 6, "the transistor at (100, 400) to (200, 640) on layer 1"),
        (model, &fingers, &[], 5, "the transistor at (900, 0) to (1000, 240) on layer 1"),
        (twins(1, LENGTH), &fingers, &[], 5, "the transistor at (900, 0) to (1000, 240) on layer 1"),
        (wide, &fingers, &[], 10, "the transistor at (900, 0) to (1000, 240) on layer 1"),
        (twins(3, LENGTH), &fingers, &[], 15, "the finding at (900, 0) to (1000, 240) on layer 1"),
        (documented(), &wells, &[(METAL1, p(5, 5), &*name)], 6, "the taps of the well at (600, 0) to (850, 250) on layer 5"),
    ] {
        let (bench, view) = drawn(technology, shapes, labels)?;
        let run = |lists| extract_within(&bench.database, view, &bench.technology, Limits { lists, ..MOST });
        let limit = copies * LENGTH;
        let reason = format!("the names and layer lists take more than the limit of {limit} bytes, counted up to {last}");
        assert_eq!(refusal(run(limit)), format!("lvs::extract_netlist does not support this: {reason}"));
        assert!(run(limit + LENGTH / 2).is_ok(), "{copies} copies up to {last}");
    }
    Ok(())
}

#[test]
fn a_finding_counts_the_names_and_layers_that_other_findings_may_repeat() {
    let names = || vec!["a".to_owned(), "bcd".to_owned()];
    let layers = || vec![NPLUS, NWELL, LOW_VT];
    for (problem, size) in [
        (Problem::SeveralGates { gates: layers() }, (3, 0)),
        (Problem::PartlyCovered { by: layers() }, (3, 0)),
        (Problem::NoSuchDevice { covers: layers() }, (3, 0)),
        (Problem::UnexplainedDiffusion { covers: layers() }, (3, 0)),
        (Problem::SeveralDevices { devices: names() }, (2, 4)),
        (Problem::TapsDisagree { body: 1, nets: names() }, (2, 4)),
        (Problem::BodiesNotIsolated { bodies: vec![1, 2], nets: names() }, (2, 4)),
        (Problem::OutsideLimits { device: "abc".into(), width: 1, length: 1 }, (1, 3)),
        (Problem::SizeNotInNetlist { device: "abc".into(), size: "w" }, (1, 3)),
        (Problem::DanglingCut, (0, 0)),
        (Problem::UncoveredPin { conductor: METAL1, gap: p(1, 2) }, (0, 0)),
    ] {
        assert_eq!(problem.size(), size, "{problem}");
    }
}

/// Stripes that halve again and again give each island of a row a combination of its own. Then every layer over
/// all of them is one more entry for each island, and the combinations without it are gone.
#[test]
fn layers_over_many_islands_take_room_for_the_combinations_that_are_left() -> Result<()> {
    const ISLANDS: i64 = 8;
    const OVER_ALL: i64 = 40;
    let mut technology = documented();
    let layers: Vec<_> = (100..103 + OVER_ALL as u32).map(LayerId).collect();
    layers.iter().for_each(|&layer| declare(&mut technology, layer, false));
    layout_of(&mut technology, "nmos_core").markers = layers.clone();
    let mut shapes: Vec<_> = (0..ISLANDS).map(|at| (ACTIVE, rect(100 * at, 0, 100 * at + 50, 50))).collect();
    for (bit, &layer) in layers.iter().enumerate() {
        let on = |at: &i64| bit >= 3 || at >> bit & 1 == 1;
        shapes.extend((0..ISLANDS).filter(on).map(|at| (layer, rect(100 * at, 0, 100 * at + 50, 50))));
    }
    let (bench, view) = drawn(technology, &shapes, &[])?;
    let run = |lists| extract_within(&bench.database, view, &bench.technology, Limits { lists, ..MOST });
    // The 3 stripes are over half of the islands each, and one combination is there before any layer.
    let entries = (ISLANDS * (1 + OVER_ALL) + 3 * ISLANDS / 2 - 1) as usize;
    // The name of the substrate comes on top.
    assert_eq!(run(ITEM_BYTES * (entries + 1))?.scope().idle_diffusion, ISLANDS as usize);
    assert_eq!(
        refusal(run(ITEM_BYTES * entries - 1)),
        format!(
            "lvs::extract_netlist does not support this: layer 142 over active layer 1: the names and layer lists take more than the limit of {} \
             bytes, counted up to the combinations of this layer with others",
            ITEM_BYTES * entries - 1
        )
    );
    Ok(())
}

/// The geometry operations know rectangles only, so a limit of theirs has to come with the layers. The two arrays
/// cross in a few more places than an intersection may have.
#[test]
fn a_limit_of_a_geometry_operation_names_the_layers() -> Result<()> {
    const LINES: u32 = 2897;
    let length = 100 * i64::from(LINES);
    let mut bench = Bench::new()?;
    let (_, top) = bench.cell("top")?;
    for (name, layer, line, columns, rows) in
        [("diffusion", ACTIVE, rect(0, 0, length, 50), 1, LINES), ("gate", GATE, rect(0, 0, 50, length), LINES, 1)]
    {
        let (cell, view) = bench.cell(name)?;
        bench.draw(view, &[(layer, line)])?;
        let array = ArraySpec { columns, rows, column_pitch: p(100, 0), row_pitch: p(0, 100) };
        bench.database.place_array_instance(top, cell, name, Transform::default(), array)?;
    }
    assert_eq!(
        refusal(bench.extract(top)),
        "lvs::extract_netlist does not support this: active layer 1 under the gates: the result has more than the limit of 8388608 rectangles"
    );
    Ok(())
}

const LOW: Coord = Coord::MIN;
const HIGH: Coord = Coord::MAX;

#[test]
fn a_transistor_over_the_whole_plane_has_exact_sizes() -> Result<()> {
    let full = rect(LOW, LOW, HIGH, HIGH);
    for (gate, width, length) in [
        (rect(-50, LOW, 50, HIGH), u64::MAX, 100),
        (rect(LOW + 1, LOW, HIGH - 1, HIGH), u64::MAX, u64::MAX - 2),
        (rect(LOW, -50, HIGH, 50), u64::MAX, 100),
    ] {
        let extraction = run(&[(ACTIVE, full), (GATE, gate), (NPLUS, full)], LIMITS)?;
        let [device] = extraction.devices() else { panic!("{:?}", extraction.findings()) };
        assert_eq!((device.width, device.length, device.channel), (width, length, gate));
        let outside = Problem::OutsideLimits { device: "nmos_core".into(), width, length };
        assert_eq!(problems(&extraction), [outside, Problem::BodyWithoutTap { body: 0 }]);
        let line = &extraction.partial_netlist().subcircuits[0].devices[0];
        for ((name, text), size) in line.parameters.iter().zip([width, length]) {
            let exact = format!("{}.{:09}", size / 1_000_000_000, size % 1_000_000_000);
            assert_eq!(parse_spice_number(text)?, parse_spice_number(&exact)?, "{name}");
        }
        let written = write(extraction.partial_netlist(), Dialect::Ngspice)?;
        assert_eq!(&netlist(&written), extraction.partial_netlist());
    }
    // An implant that lacks the last square of the plane.
    let short = [(ACTIVE, full), (GATE, rect(-50, LOW, 50, HIGH)), (NPLUS, rect(LOW, LOW, HIGH, HIGH - 1)), (NPLUS, rect(LOW, LOW, HIGH - 1, HIGH))];
    assert_eq!(problems(&run(&short, LIMITS)?), [Problem::PartlyCovered { by: vec![NPLUS] }]);
    Ok(())
}

#[test]
fn transistors_in_the_corners_of_the_plane_are_like_any_other() -> Result<()> {
    let expected = base()?;
    // The drawing is from (-30, -430) to (330, 270).
    for (x, y) in [(LOW + 30, LOW + 430), (HIGH - 330, LOW + 430), (LOW + 30, HIGH - 270), (HIGH - 330, HIGH - 270)] {
        let moved = |at: Point| p(at.x + x, at.y + y);
        let shapes: Vec<_> = NMOS.iter().map(|(layer, area)| (*layer, Rect { min: moved(area.min), max: moved(area.max) })).collect();
        let labels: Vec<_> = NMOS_LABELS.iter().map(|&(layer, at, text)| (layer, moved(at), text)).collect();
        let (bench, view) = drawn(documented(), &shapes, &labels)?;
        let extraction = bench.extract(view)?;
        assert_eq!(extraction.findings(), []);
        let device = &extraction.devices()[0];
        assert_eq!((device.width, device.length), (expected.devices()[0].width, expected.devices()[0].length));
        assert!(matched(&extraction, NMOS_NETLIST));
        assert_eq!(extraction.device(&device.name), Some(device));
    }
    // Wells in opposite corners, and two layers that meet at the edge of the range.
    let mut technology = documented();
    declare(&mut technology, DEEP_NWELL, false);
    let mut deep = technology.devices[1].clone();
    deep.name = "pmos_deep".into();
    deep.layout.as_mut().unwrap().well = Some(DEEP_NWELL);
    technology.devices.push(deep);
    let (bench, view) =
        drawn(technology, &[(NWELL, rect(LOW, LOW, 0, 0)), (DEEP_NWELL, rect(0, 0, HIGH, HIGH)), (NWELL, rect(HIGH - 1, LOW, HIGH, 0))], &[])?;
    assert_eq!(bench.extract(view)?.bodies().len(), 4);
    Ok(())
}
