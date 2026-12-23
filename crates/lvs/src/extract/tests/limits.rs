//! Limits, and the ends of the coordinate range.

use siliconcraft_netlist::parse_spice_number;

use super::*;

const MOST: Limits = Limits { channels: 16, diffusion: 17, wells: 4 };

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
    Ok(())
}

/// Nothing is traced before the channels are counted, and coincident shapes count once.
#[test]
fn channels_are_counted_after_merging_and_before_connectivity() -> Result<()> {
    let mut shapes = row(17);
    shapes.push((METAL1, rect(0, 0, 10, 10)));
    let (mut bench, view) = drawn(documented(), &shapes, &[])?;
    let triangle = Geometry::Polygon(Polygon { points: vec![p(0, 0), p(90, 0), p(0, 90)] });
    bench.database.insert_shape(view, METAL2, triangle)?;
    let run = |limits| extract_within(&bench.database, view, &bench.technology, limits);
    assert!(refusal(run(MOST)).contains("17 rectangles under gates"));
    assert!(refusal(run(LIMITS)).contains("Manhattan"));

    let same: Vec<_> = (0..9).flat_map(|_| row(16)).collect();
    let (bench, view) = drawn(documented(), &same, &[])?;
    assert_eq!(extract_within(&bench.database, view, &bench.technology, MOST)?.devices().len(), 16);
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
