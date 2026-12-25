//! Probing layouts whose gates, wires and cuts have sloped edges.

use super::*;

fn outline(points: &[(i64, i64)]) -> Geometry {
    Geometry::Polygon(Polygon { points: points.iter().map(|&(x, y)| p(x, y)).collect() })
}

/// A rectangle without its corners.
fn chamfered(Rect { min, max }: Rect, cut: i64) -> Geometry {
    outline(&[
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

/// The gate of both transistors of the inverter as one polygon that bends between them.
const BENT: [(i64, i64); 6] = [(100, -20), (200, -20), (200, 300), (250, 350), (250, 920), (100, 920)];

/// The inverter with octagons for its contacts and metal, a gate that bends, and a tap wire at 45 degrees.
fn sloped_inverter() -> Shapes {
    let change = |(layer, geometry): (LayerId, Geometry)| {
        let Geometry::Rect(area) = geometry else { return Some((layer, geometry)) };
        let geometry = if area == rect(100, -20, 200, 600) {
            outline(&BENT)
        } else if area == rect(100, 580, 250, 920) {
            return None;
        } else if area == rect(540, -200, 580, 100) {
            outline(&[(380, -100), (420, -100), (580, 60), (580, 100), (540, 100), (540, 60)])
        } else {
            match layer {
                CONTACT => chamfered(area, 6),
                METAL1 => chamfered(area, 8),
                _ => geometry,
            }
        };
        Some((layer, geometry))
    };
    inverter().into_iter().filter_map(change).collect()
}

fn names(answer: &PlaceAnswer) -> Vec<&str> {
    answer.here.iter().map(|device| device.name.as_str()).collect()
}

fn nets(answer: &PlaceAnswer) -> Vec<(&[LayerId], &str)> {
    answer.nets.iter().map(|(layers, net, _)| (&layers[..], net.name.as_str())).collect()
}

#[test]
fn an_inverter_with_sloped_wires_leads_both_ways() -> TestResult {
    let mut chip = Chip::new()?;
    let schematic = draw_inverter(&mut chip, "INV")?;
    // A gate of nothing whose box covers the channel of the NMOS. Its slope passes beside the active.
    let mut shapes = sloped_inverter();
    shapes.push((GATE, outline(&[(-800, 799), (-800, -800), (799, -800)])));
    // A piece of the gate that begins at the upper edge of that channel, so it shares an edge with it and no area.
    let beyond = outline(&[(100, 240), (200, 240), (250, 290), (150, 290)]);
    shapes.push((GATE, beyond.clone()));
    let layout = chip.layout("INV", shapes, &[])?;
    let probe = chip.probe(layout, schematic)?;
    assert!(probe.report().matched(), "{:?}", probe.report().verdict);

    let session = &chip.session;
    let placed = |found: &dyn Fn(&Shape) -> bool| {
        let view = session.database.view(layout).unwrap();
        let shape = view.shapes.values().find(|shape| found(shape)).unwrap();
        PlacedShape { path: vec![], shape: shape.id, layer: shape.layer }
    };
    let drawn = |geometry: Geometry| placed(&move |shape| shape.geometry == geometry);
    let gate = drawn(outline(&BENT));
    for (instance, name, channel, active) in
        [("MN", "M_100_0", rect(100, 0, 200, 240), boxed(0, 0, 300, 240)), ("MP", "XM_100_600", rect(100, 600, 250, 900), boxed(0, 600, 350, 900))]
    {
        let answer = session.probe_instance(&probe, &chip.path(schematic, instance))?;
        assert_eq!((chip.members(&probe, &answer.links[0]), answer.bounds), ([vec![name.to_owned()], vec![instance.to_owned()]], Some(channel)));
        assert!(answer.is_certain());
        let mut expected = [drawn(active), gate.clone()];
        expected.sort_unstable();
        assert_eq!(session.channel_shapes(&probe, name)?, expected);
    }
    for (name, bounds) in [("IN", rect(100, -20, 250, 920)), ("OUT", rect(200, 0, 350, 900)), ("VSS", rect(0, -200, 900, 240))] {
        let link = linked(session.probe_net(&probe, &net(&[], name))?.1);
        assert_eq!((&link.layout[..], link.is_certain()), (&[placed_net(name, number(&probe, name), bounds)][..], true));
    }

    // From the shapes. The box of the triangle is not what it covers.
    let from_gate = session.probe_shape(&probe, &gate)?;
    assert_eq!((names(&from_gate), nets(&from_gate)), (vec!["M_100_0", "XM_100_600"], vec![(&[GATE][..], "IN")]));
    let beyond = session.probe_shape(&probe, &drawn(beyond))?;
    assert_eq!((names(&beyond), nets(&beyond)), (vec![], vec![(&[GATE][..], "IN")]));
    let triangle = session.probe_shape(&probe, &drawn(outline(&[(-800, 799), (-800, -800), (799, -800)])))?;
    assert_eq!((names(&triangle), triangle.nets.len(), triangle.nets[0].1.bounds), (vec![], 1, Some(rect(-800, -800, 799, 799))));

    // From points on both sides of the slope of the gate and on it, and on the wire of the tap.
    for (at, expected) in [
        (p(224, 325), vec![(&[GATE][..], "IN")]),
        (p(225, 325), vec![(&[GATE][..], "IN")]),
        (p(226, 325), vec![]),
        (p(500, 0), vec![(&[METAL1][..], "VSS")]),
        (p(521, 0), vec![]),
    ] {
        let answer = session.probe_point(&probe, at)?;
        assert_eq!((names(&answer), nets(&answer)), (vec![], expected), "{at:?}");
    }
    Ok(())
}

/// The shapes of a channel in a placed cell, in every orientation.
#[test]
fn a_bent_gate_in_a_placed_cell_is_found_however_it_is_turned() -> TestResult {
    let mut chip = Chip::new()?;
    let schematic = draw_inverter(&mut chip, "INV")?;
    let (labels, shapes): (Shapes, Shapes) = sloped_inverter().into_iter().partition(|(_, geometry)| matches!(geometry, Geometry::Label { .. }));
    let part = chip.layout("PART", shapes, &[])?;
    let ids: Vec<_> = [outline(&BENT), boxed(0, 0, 300, 240), boxed(0, 600, 350, 900)]
        .into_iter()
        .map(|geometry| chip.session.database.view(part).unwrap().shapes.values().find(|shape| shape.geometry == geometry).unwrap().id)
        .collect();
    for way in 0..8 {
        let to_top = Transform { mirror_x: way >= 4, rotation: Rotation::from_quarter_turns(way % 4), offset: p(7000, -3000) };
        let moved_labels = labels.iter().filter_map(|(layer, geometry)| match geometry {
            Geometry::Label { at, text } => Some((*layer, Geometry::Label { at: to_top.apply(*at).unwrap(), text: text.clone() })),
            _ => None,
        });
        let layout = chip.layout(&format!("TOP{way}"), moved_labels.collect(), &[("PART", "x", to_top, None)])?;
        let probe = chip.probe(layout, schematic)?;
        assert!(probe.report().matched(), "{:?}", probe.report().verdict);
        let path = vec![PathStep { instance: chip.instance(layout, "x"), column: 0, row: 0 }];
        for (instance, channel, active) in [("MN", rect(100, 0, 200, 240), ids[1]), ("MP", rect(100, 600, 250, 900), ids[2])] {
            let answer = chip.session.probe_instance(&probe, &chip.path(schematic, instance))?;
            assert_eq!(answer.bounds, Some(moved(&to_top, channel)));
            let name = &answer.links[0].layout[0][0].name;
            let mut expected = [(ids[0], GATE), (active, ACTIVE)].map(|(shape, layer)| PlacedShape { path: path.clone(), shape, layer });
            expected.sort_unstable();
            assert_eq!(chip.session.channel_shapes(&probe, name)?, expected);
        }
        let from_gate = chip.session.probe_shape(&probe, &PlacedShape { path: path.clone(), shape: ids[0], layer: GATE })?;
        assert_eq!((from_gate.here.len(), nets(&from_gate)), (2, vec![(&[GATE][..], "IN")]));
    }
    Ok(())
}

#[test]
fn a_probe_over_a_gate_that_slopes_in_the_active_is_refused_by_name() -> TestResult {
    let mut chip = Chip::new()?;
    let schematic = draw_inverter(&mut chip, "INV")?;
    let mut shapes = sloped_inverter();
    shapes.push((GATE, outline(&[(100, 100), (90, 0), (100, 0)])));
    let layout = chip.layout("INV", shapes, &[])?;
    let text = reason(chip.probe(layout, schematic));
    assert!(text.contains("in cell \"INV\": its sloped edge from (90, 0) to (100, 100) runs through the area from (0, 0) to (300, 240)"), "{text}");
    Ok(())
}
