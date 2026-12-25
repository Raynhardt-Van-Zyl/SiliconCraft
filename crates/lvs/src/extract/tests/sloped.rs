//! Transistors with wires, cuts and gates that have sloped edges.

use proptest::prelude::*;
use siliconcraft_geometry::{Region, difference, union};

use super::definitions::own_tap;
use super::generated::orientations;
use super::matches::{Drawing, NAND2, inverter, inverter_netlist, nand2};
use super::*;

type Outline = Vec<Point>;
/// Some rectangles on one layer, and the corners of the polygon that takes their place.
type Exchange<'a> = (&'a [(LayerId, Rect)], &'a [(Coord, Coord)]);

fn polygon(points: &[(Coord, Coord)]) -> Outline {
    points.iter().map(|&(x, y)| p(x, y)).collect()
}

/// A rectangle without its corners. Each has two equal sides of this size.
fn chamfered(Rect { min, max }: Rect, cut: Coord) -> Outline {
    polygon(&[
        (min.x + cut, min.y),
        (max.x - cut, min.y),
        (max.x, min.y + cut),
        (max.x, max.y - cut),
        (max.x - cut, max.y),
        (min.x + cut, max.y),
        (min.x, max.y - cut),
        (min.x, min.y + cut),
    ])
}

/// Shapes in a cell that a top cell places turned, with the labels in the top cell.
fn placed(shapes: &[(LayerId, Outline)], labels: &[(LayerId, Point, &str)], to_top: Transform) -> Result<(Bench, ViewId, Vec<ShapeId>)> {
    let mut bench = Bench::new()?;
    let (leaf, below) = bench.cell("leaf")?;
    let (_, top) = bench.cell("top")?;
    let mut ids = Vec::new();
    for (layer, points) in shapes {
        ids.push(bench.database.insert_shape(below, *layer, Geometry::Polygon(Polygon { points: points.clone() }))?);
    }
    bench.database.place_instance(top, leaf, "leaf", to_top)?;
    for &(layer, at, text) in labels {
        bench.label(top, layer, to_top.apply(at)?, text)?;
    }
    Ok((bench, top, ids))
}

fn outlines(shapes: &[(LayerId, Rect)]) -> Vec<(LayerId, Outline)> {
    shapes.iter().map(|&(layer, area)| (layer, area.to_polygon().unwrap().points)).collect()
}

/// A drawing with octagons for its contacts and its metal, and with other polygons for some of its shapes. No exchange
/// changes a net.
fn sloped(drawing: &Drawing, instead: &[Exchange<'_>]) -> Vec<(LayerId, Outline)> {
    let exchanged: usize = instead.iter().map(|(straight, _)| straight.len()).sum();
    let mut left = 0;
    // The polygon takes the place of the first, so the nets keep their numbers.
    let shapes: Vec<_> = drawing
        .shapes
        .iter()
        .filter_map(|&(layer, area)| {
            if let Some((straight, points)) = instead.iter().find(|(straight, _)| straight.contains(&(layer, area))) {
                return (straight[0].1 == area).then(|| (layer, polygon(points)));
            }
            left += 1;
            Some(match layer {
                CONTACT => (layer, chamfered(area, 6)),
                METAL1 => (layer, chamfered(area, 8)),
                _ => (layer, area.to_polygon().unwrap().points),
            })
        })
        .collect();
    assert_eq!((left + exchanged, left + instead.len()), (drawing.shapes.len(), shapes.len()));
    shapes
}

/// The gate bends between the two transistors, and both taps have wires at 45 degrees.
fn sloped_inverter() -> Vec<(LayerId, Outline)> {
    sloped(
        &inverter(),
        &[
            (
                &[(GATE, rect(100, -20, 200, 600)), (GATE, rect(100, 580, 250, 920))],
                &[(100, -20), (200, -20), (200, 300), (250, 350), (250, 920), (100, 920)],
            ),
            (&[(METAL1, rect(540, -200, 580, 100))], &[(380, -100), (420, -100), (580, 60), (580, 100), (540, 100), (540, 60)]),
            (&[(METAL1, rect(540, 700, 580, 1060))], &[(540, 700), (580, 700), (580, 740), (840, 1000), (800, 1000), (540, 740)]),
        ],
    )
}

fn sloped_nand2() -> Vec<(LayerId, Outline)> {
    sloped(
        &nand2(),
        &[
            (
                &[(GATE, rect(100, -20, 200, 600)), (GATE, rect(100, 580, 250, 920))],
                &[(100, -20), (200, -20), (200, 300), (250, 350), (250, 920), (100, 920)],
            ),
            // This one starts to bend exactly at the edge of the active below and ends at that of the other.
            (
                &[(GATE, rect(390, -20, 490, 600)), (GATE, rect(390, 580, 540, 920))],
                &[(390, -20), (490, -20), (490, 240), (540, 600), (540, 920), (390, 920)],
            ),
        ],
    )
}

#[test]
fn circuits_with_sloped_wires_are_those_of_their_straight_twins() -> Result<()> {
    let cases = [(inverter(), sloped_inverter(), inverter_netlist('X')), (nand2(), sloped_nand2(), NAND2.to_owned())];
    for to_top in orientations() {
        for (straight, sloped, schematic) in &cases {
            let extract = |shapes: &[(LayerId, Outline)]| {
                let (bench, top, _) = placed(shapes, &straight.labels, to_top)?;
                bench.extract(top)
            };
            let [straight, sloped] = [extract(&outlines(&straight.shapes))?, extract(sloped)?];
            assert_eq!(sloped.findings(), []);
            assert_eq!(sloped.devices(), straight.devices());
            assert_eq!(sloped.bodies(), straight.bodies());
            assert_eq!(lines(&sloped), lines(&straight));
            let report = compared(&sloped, schematic, &CompareOptions::default())?;
            assert!(report.matched(), "{:?}", report.verdict);
            names_lead_back(&sloped, &report);
        }
    }
    Ok(())
}

#[test]
fn opens_shorts_and_loose_cuts_between_sloped_shapes_have_their_places() -> Result<()> {
    let labels = inverter().labels;
    let moved = |to_top: &Transform, area: Rect| Ok::<_, Refusal>(Rect::from_corners(to_top.apply(area.min)?, to_top.apply(area.max)?));
    for to_top in orientations() {
        let run = |shapes: &[(LayerId, Outline)]| {
            let (bench, top, _) = placed(shapes, &labels, to_top)?;
            bench.extract(top)
        };
        let whole = sloped_inverter();
        // Without the contact of the source of the NMOS.
        let contact = chamfered(rect(20, 20, 40, 40), 6);
        let open: Vec<_> = whole.iter().filter(|(_, points)| *points != contact).cloned().collect();
        assert_eq!(open.len() + 1, whole.len());
        let extraction = run(&open)?;
        assert_eq!(extraction.findings(), []);
        assert!(!matched(&extraction, &inverter_netlist('X')));

        // A bridge from the rail at y = -100 to the output, and the same bridge 1 nm short of the output.
        for (end, is_short) in [(290, true), (289, false)] {
            let mut bridged = whole.clone();
            bridged.push((METAL1, polygon(&[(700, -100), (710, -100), (800, end), (790, end)])));
            let extraction = run(&bridged)?;
            assert_eq!(matched(&extraction, &inverter_netlist('X')), !is_short);
            let findings: Vec<_> = extraction.findings().iter().map(|finding| (&finding.problem, &finding.places)).collect();
            if is_short {
                let [(Problem::Short { names, .. }, places)] = &findings[..] else { panic!("{findings:?}") };
                assert_eq!(names[..], ["OUT", "VSS"]);
                let labelled = [p(270, 450), p(300, -150)].map(|at| to_top.apply(at).unwrap());
                assert!(places.len() == 2 && places.iter().all(|place| labelled.contains(&place.area.min)), "{places:?}");
            } else {
                assert_eq!(findings, []);
            }
        }

        // A cut with a corner on the metal but no area there, and one with no metal at all.
        let mut loose = whole.clone();
        loose.push((CONTACT, polygon(&[(1060, 310), (1080, 300), (1080, 320)])));
        loose.push((CONTACT, chamfered(rect(2000, 0, 2020, 20), 6)));
        let extraction = run(&loose)?;
        let mut expected = [rect(1060, 300, 1080, 320), rect(2000, 0, 2020, 20)].map(|area| moved(&to_top, area).unwrap());
        let mut found: Vec<_> = extraction.findings().iter().map(|finding| (&finding.problem, finding.places[0].area)).collect();
        expected.sort_by_key(|area| (area.min.x, area.min.y));
        found.sort_by_key(|(_, area)| (area.min.x, area.min.y));
        assert_eq!(found, expected.map(|area| (&Problem::DanglingCut, area)));
    }
    Ok(())
}

/// The transistor of [`NMOS`] with another gate and other active, with a label on the gate at a point.
fn gated(gate: &[(Coord, Coord)], active: Rect, labels: [Point; 3], to_top: Transform) -> Result<(Result<Extraction>, ShapeId)> {
    let mut shapes = outlines(&NMOS);
    shapes[0].1 = active.to_polygon()?.points;
    shapes[1].1 = polygon(gate);
    let [source, gate, drain] = labels;
    let labels = [(ACTIVE, source, "S"), (GATE, gate, "G"), (ACTIVE, drain, "D"), NMOS_LABELS[3]];
    let (bench, top, ids) = placed(&shapes, &labels, to_top)?;
    Ok((bench.extract(top), ids[1]))
}

#[test]
fn a_gate_may_bend_anywhere_beside_the_active() -> Result<()> {
    let active = rect(0, 0, 300, 240);
    let beside = [p(50, 100), p(150, -10), p(250, 100)];
    let (over_260, over_261) = (rect(0, 0, 300, 260), rect(0, 0, 300, 261));
    // Bends at y = 260, runs to (300, 360), goes up and bends back.
    let long = &[(100, -20), (200, -20), (200, 260), (300, 360), (300, 500), (200, 500), (200, 400), (100, 300)][..];
    // Lies across the active and bends to the right of it.
    let lying = &[(-20, 100), (320, 100), (400, 180), (400, 280), (320, 200), (-20, 200)][..];
    for to_top in orientations() {
        for (gate, active, labels, channel, sizes) in [
            (&[(100, -20), (200, -20), (200, 240), (260, 300), (160, 300), (100, 240)][..], active, beside, rect(100, 0, 200, 240), "w=240n l=100n"),
            (lying, active, [p(50, 50), p(350, 180), p(50, 220)], rect(0, 100, 300, 200), "w=300n l=100n"),
            (long, over_260, beside, rect(100, 0, 200, 260), "w=260n l=100n"),
        ] {
            let extraction = gated(gate, active, labels, to_top)?.0?;
            assert_eq!(extraction.findings(), []);
            let channel = Rect::from_corners(to_top.apply(channel.min)?, to_top.apply(channel.max)?);
            assert_eq!(extraction.devices().iter().map(|device| device.channel).collect::<Vec<_>>(), [channel]);
            let schematic = NMOS_NETLIST.replace("w=240n l=100n", sizes);
            assert!(matched(&extraction, &schematic), "{sizes}");
        }

        // One nanometre further, an edge runs through the active. Which edges can be named depends on the gate.
        for (gate, active, edges) in [
            (&[(100, -20), (200, -20), (200, 239), (261, 300), (160, 300), (100, 240)][..], active, &[[p(200, 239), p(261, 300)]][..]),
            (long, over_261, &[[p(200, 260), p(300, 360)]]),
        ] {
            let (result, shape) = gated(gate, active, beside, to_top)?;
            let text = refusal(result);
            let start = format!(
                "lvs::extract_netlist does not support this: gate layer 2 over the active layers: {shape:?} in cell \"leaf\": its sloped edge from "
            );
            assert!(text.starts_with(&start), "{text}");
            let named = |&[a, b]: &[Point; 2]| {
                let [a, b] = [a, b].map(|end| to_top.apply(end).unwrap());
                [(a, b), (b, a)].iter().any(|(a, b)| text.contains(&format!("({}, {}) to ({}, {}) runs through the area", a.x, a.y, b.x, b.y)))
            };
            assert!(edges.iter().any(named), "{text}");
            let part = to_top.apply(p(0, 0))?;
            assert!(text.contains(&format!("({}, {})", part.x, part.y)) || text.contains(&part.x.to_string()), "{text}");
        }
    }
    Ok(())
}

/// The gate is read over all active layers together, wherever their shapes are.
#[test]
fn a_bent_gate_is_measured_with_a_second_active_layer() -> Result<()> {
    let mut bench = Bench::on(own_tap())?;
    let (_, view) = bench.cell("top")?;
    let tap = [(TAP, rect(0, -1000, 50, -950)), (PPLUS, rect(0, -1000, 50, -950))];
    bench.draw(view, &[&[NMOS[0], NMOS[2]], &tap[..]].concat())?;
    let bent = polygon(&[(100, -20), (200, -20), (200, 240), (260, 300), (160, 300), (100, 240)]);
    let gate = bench.database.insert_shape(view, GATE, Geometry::Polygon(Polygon { points: bent }))?;
    for (layer, at, text) in [NMOS_LABELS[0], (GATE, p(150, -10), "G"), NMOS_LABELS[2], (TAP, p(40, -1000), "B")] {
        bench.label(view, layer, at, text)?;
    }
    let extraction = bench.extract(view)?;
    assert_eq!((extraction.findings(), extraction.devices().len()), (&[][..], 1));
    assert!(matched(&extraction, NMOS_NETLIST));
    // The bend runs through active of the second layer.
    bench.draw(view, &[(TAP, rect(240, 290, 280, 330))])?;
    let text = refusal(bench.extract(view));
    assert!(text.contains(&format!("{gate:?} in cell \"top\"")) && text.contains("the area from (240, 290) to (280, 330)"), "{text}");
    Ok(())
}

/// Everything that a transistor is measured with has to be rectangles.
#[test]
fn a_transistor_with_a_sloped_part_is_refused_by_name() -> Result<()> {
    for (at, layer) in [(0, ACTIVE), (2, NPLUS), (3, ACTIVE), (4, PPLUS)] {
        let mut shapes = outlines(&NMOS);
        shapes[at].1 = chamfered(NMOS[at].1, 10);
        let (bench, top, ids) = placed(&shapes, &NMOS_LABELS, Transform::default())?;
        let text = refusal(bench.extract(top));
        assert!(text.contains(&format!("layer {}: {:?} in cell \"leaf\": ", layer.0, ids[at])) && text.contains("non-Manhattan"), "{text}");
    }
    // A gate whose slope another gate covers is refused as well, and so is one with a slope through a tap.
    for covered in [polygon(&[(120, -20), (180, -20), (200, 260)]), polygon(&[(0, -350), (30, -350), (0, -320)])] {
        let mut shapes = outlines(&NMOS);
        shapes.push((GATE, covered));
        let (bench, top, ids) = placed(&shapes, &NMOS_LABELS, Transform::default())?;
        let text = refusal(bench.extract(top));
        assert!(text.contains(&format!("gate layer 2 over the active layers: {:?} in cell \"leaf\"", ids[5])), "{text}");
    }
    Ok(())
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(1500))]

    /// The gate is judged twice: once for the channel, once where it separates the diffusion. Both have to agree on what is
    /// a rectangle, and on where it is.
    #[test]
    fn channels_and_nets_agree_on_every_gate(
        gates in prop::collection::vec(((0i64..14, 0i64..14), (-6i64..7, 1i64..7), (1i64..7, -3i64..7), any::<bool>()), 1..4),
        active in prop::collection::vec((0i64..14, 0i64..14, 1i64..8, 1i64..8), 1..4),
    ) {
        let mut bench = Bench::new()?;
        let (_, view) = bench.cell("top")?;
        let area = |&(x, y, width, height): &(i64, i64, i64, i64)| rect(x, y, x + width, y + height);
        bench.draw(view, &active.iter().map(|part| (ACTIVE, area(part))).collect::<Vec<_>>())?;
        for ((x, y), up, along, triangle) in gates {
            let points = if triangle {
                [p(x, y), p(x + along.0, y + along.1), p(x + up.0, y + up.1)].to_vec()
            } else {
                [p(x, y), p(x + along.0, y + along.1), p(x + along.0 + up.0, y + along.1 + up.1), p(x + up.0, y + up.1)].to_vec()
            };
            let outline = Polygon { points };
            prop_assume!(outline.signed_area2()? != 0);
            bench.database.insert_shape(view, GATE, Geometry::Polygon(outline))?;
        }
        let over = Region::from_rectangles(active.iter().map(area).collect())?;
        let gate = siliconcraft_layout::layer_over(&bench.database, view, GATE, &over);
        let separations = [Separation { conductor: ACTIVE, by: GATE }];
        let nets = extract_separated(&bench.database, view, &bench.technology, &separations);
        match (gate, nets) {
            (Ok(gate), Ok(nets)) => {
                let outside = difference(&over, &gate)?;
                let mut diffusion = Region::default();
                for net in 0..nets.nets().len() {
                    let more = nets.net_regions(net);
                    // A net of gates with slopes has no rectangles.
                    if let Some(more) = more.ok().as_ref().and_then(|layers| layers.get(&ACTIVE)) {
                        prop_assert!(siliconcraft_geometry::intersection(&diffusion, more)?.is_empty());
                        diffusion = union(&diffusion, more)?;
                    }
                }
                prop_assert_eq!(diffusion, outside);
            }
            (Err(gate), Err(nets)) => {
                prop_assert!(gate.to_string().contains("sloped edge") && nets.to_string().contains("sloped edge"), "{} {}", gate, nets);
            }
            (gate, nets) => prop_assert!(false, "{:?} {:?}", gate, nets.map(|_| ())),
        }
    }
}
