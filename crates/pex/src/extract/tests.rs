use siliconcraft_connectivity::extract_separated;
use siliconcraft_database::{CellId, Geometry, LibraryId, ViewId, ViewKind};
use siliconcraft_geometry::{Coord, Rect};
use siliconcraft_pdk::{
    BulkTap, DeviceDef, DeviceKind, GdsLayer, LayerPurpose, Millionths, MosLayout, PdkLock, Qualification, SizeLimits, SpiceDefinition, ViaDef,
    WireCapacitance,
};

use super::*;

mod model;
mod scale;

const ACTIVE: LayerId = LayerId(1);
const GATE: LayerId = LayerId(2);
const CONTACT: LayerId = LayerId(10);
const METAL1: LayerId = LayerId(11);
const VIA1: LayerId = LayerId(12);
const METAL2: LayerId = LayerId(13);
const LAYERS: [(LayerId, &str, bool); 6] = [
    (ACTIVE, "active", true),
    (GATE, "gate", true),
    (CONTACT, "contact", false),
    (METAL1, "metal1", true),
    (VIA1, "via1", false),
    (METAL2, "metal2", true),
];
const CUT: [Separation; 1] = [Separation { conductor: ACTIVE, by: GATE }];

/// The values of the example package: aF per um2 and aF per um.
fn declared() -> WireParasitics {
    let value = |value: u64| Millionths::new(value * 1_000_000).unwrap();
    let wire = |(layer, area, edge)| WireCapacitance { layer, area: value(area), edge: value(edge) };
    WireParasitics { source: "Made-up values".into(), capacitances: [(GATE, 100, 50), (METAL1, 40, 40), (METAL2, 20, 30)].map(wire).into() }
}

fn technology() -> Technology {
    let layer = |(id, name, conducting): (LayerId, &str, bool)| LayerDef {
        id,
        name: name.into(),
        gds: GdsLayer { layer: id.0 as u16, datatype: 0 },
        purpose: LayerPurpose::Drawing,
        conducting,
        conductor: None,
    };
    let via =
        |(name, bottom, cut, top): (&str, LayerId, LayerId, LayerId)| ViaDef { name: name.into(), bottom, cut, top, cut_size: 1, cut_spacing: 1 };
    let limits = SizeLimits { min: 1, max: None };
    let layout = MosLayout {
        active: ACTIVE,
        gate: GATE,
        implant: None,
        well: None,
        markers: Vec::new(),
        source_drain_via: "active_contact".into(),
        gate_via: "gate_contact".into(),
        bulk_tap: None,
        width: limits,
        length: limits,
    };
    Technology {
        name: "synthetic".into(),
        process: "Synthetic process".into(),
        lock: PdkLock { name: "synthetic".into(), version: "1".into(), sha256: "0".repeat(64) },
        qualification: Qualification::Experimental,
        grid: 1,
        layers: LAYERS.map(layer).into(),
        vias: [("active_contact", ACTIVE, CONTACT, METAL1), ("gate_contact", GATE, CONTACT, METAL1), ("via12", METAL1, VIA1, METAL2)].map(via).into(),
        rules: Vec::new(),
        devices: vec![DeviceDef {
            name: "nch".into(),
            kind: DeviceKind::Nmos,
            spice_model: "nch".into(),
            spice_definition: SpiceDefinition::Model,
            terminals: ["d", "g", "s", "b"].map(String::from).into(),
            parameters: Vec::new(),
            optional_parameters: Vec::new(),
            finger_count: None,
            layout: Some(layout),
        }],
        corners: Vec::new(),
        parasitics: Some(declared()),
    }
}

struct Design {
    database: Database,
    library: LibraryId,
    technology: Technology,
}

impl Design {
    fn new() -> Result<Self> {
        let mut database = Database::new()?;
        let library = database.create_library("lib")?;
        Ok(Self { database, library, technology: technology() })
    }

    fn cell(&mut self, name: &str, shapes: &[(LayerId, Rect)]) -> Result<(CellId, ViewId)> {
        let cell = self.database.create_cell(self.library, name)?;
        let view = self.database.add_view(cell, ViewKind::Layout)?;
        for &(layer, rect) in shapes {
            self.database.insert_shape(view, layer, Geometry::Rect(rect))?;
        }
        Ok((cell, view))
    }

    fn nets(&self, view: ViewId) -> Result<Connectivity> {
        extract_separated(&self.database, view, &self.technology, &CUT)
    }

    fn wires(&self, view: ViewId) -> Result<Wires> {
        extract(&self.database, &self.nets(view)?, &self.technology, Mode::CapacitanceOnly)
    }
}

/// One layout with these rectangles.
fn flat(shapes: &[(LayerId, [Coord; 4])]) -> Result<(Design, ViewId)> {
    let mut design = Design::new()?;
    let shapes: Vec<_> = shapes.iter().map(|&(layer, sides)| (layer, rect(sides))).collect();
    let (_, view) = design.cell("top", &shapes)?;
    Ok((design, view))
}

fn rect([x0, y0, x1, y1]: [Coord; 4]) -> Rect {
    Rect { min: Point { x: x0, y: y0 }, max: Point { x: x1, y: y1 } }
}

/// Layer, area, edge, overlapped area and value.
type Layer = (u32, i128, i128, Option<i128>, Option<&'static str>);

/// The place of a net as a layer and a corner, its layers and their sum.
type Net<'a> = ((u32, [Coord; 2]), &'a [Layer], Option<&'a str>);

/// The nets with a layer, by place.
fn assert_nets(wires: &Wires, expected: &[Net]) {
    let mut found: Vec<_> = wires.nets.iter().filter_map(|net| Some((net.place?, net))).collect();
    found.sort_by_key(|(place, _)| (place.0, place.1.y, place.1.x));
    let text = |text: Option<&str>| text.map(str::to_owned);
    let found: Vec<_> = found.into_iter().map(|((layer, at), net)| ((layer.0, [at.x, at.y]), net.layers.clone(), net.femtofarads.clone())).collect();
    let layer = |&(layer, area_nm2, edge_nm, overlapped_nm2, value): &Layer| LayerWire {
        layer: LayerId(layer),
        area_nm2,
        edge_nm,
        overlapped_nm2,
        femtofarads: text(value),
    };
    let expected: Vec<_> = expected.iter().map(|&(place, layers, sum)| (place, layers.iter().map(layer).collect::<Vec<_>>(), text(sum))).collect();
    assert_eq!(found, expected);
}

/// The one net of a layout with nothing but metal1.
fn assert_metal1(shapes: &[[Coord; 4]], area: i128, edge: i128, value: &'static str) -> Result<()> {
    let shapes: Vec<_> = shapes.iter().map(|&sides| (METAL1, sides)).collect();
    let (design, view) = flat(&shapes)?;
    let place = shapes.iter().map(|&(_, [x, y, ..])| (y, x)).min().map(|(y, x)| (11, [x, y])).unwrap();
    assert_nets(&design.wires(view)?, &[(place, &[(11, area, edge, Some(0), Some(value))], Some(value))]);
    Ok(())
}

/// 0.1 um2 at 40 aF and 2.2 um at 40 aF are 4 aF and 88 aF.
#[test]
fn a_line_has_one_value_however_it_is_drawn() -> Result<()> {
    for shapes in [
        &[[0, 0, 1000, 100]][..],
        &[[0, 0, 600, 100], [400, 0, 1000, 100]],
        &[[0, 0, 500, 100], [500, 0, 1000, 100]],
        &[[0, 0, 1000, 100], [0, 0, 1000, 100]],
        &[[0, 0, 1000, 40], [0, 40, 1000, 100]],
    ] {
        assert_metal1(shapes, 100_000, 2_200, "0.092")?;
    }
    Ok(())
}

#[test]
fn bends_and_holes_count_their_outline() -> Result<()> {
    // Two arms of 1000 by 100 that share a corner: 0.19 um2 and 4 um are 7.6 aF and 160 aF.
    assert_metal1(&[[0, 0, 1000, 100], [0, 0, 100, 1000]], 190_000, 4_000, "0.1676")?;
    // 1000 by 1000 without 800 by 800: 0.36 um2, and 4 um outside with 3.2 um inside, are 14.4 aF and 288 aF.
    let ring = [[0, 0, 1000, 100], [0, 900, 1000, 1000], [0, 0, 100, 1000], [900, 0, 1000, 1000]];
    assert_metal1(&ring, 360_000, 7_200, "0.3024")
}

/// Two squares of 100 nm that meet at a corner are two nets, and one if a square of metal2 joins them. Each has 0.4 um of
/// outline: together 0.02 um2 at 40 aF and 0.8 um at 40 aF, which is 0.8 aF and 32 aF.
#[test]
fn a_corner_joins_nothing_and_shortens_no_outline() -> Result<()> {
    let squares = [(METAL1, [0, 0, 100, 100]), (METAL1, [100, 100, 200, 200])];
    let (design, view) = flat(&squares)?;
    let one: &[Layer] = &[(11, 10_000, 400, Some(0), Some("0.0164"))];
    assert_nets(&design.wires(view)?, &[((11, [0, 0]), one, Some("0.0164")), ((11, [100, 100]), one, Some("0.0164"))]);

    let joined = [(METAL2, [0, 0, 200, 200]), (VIA1, [40, 40, 60, 60]), (VIA1, [140, 140, 160, 160])];
    let (design, view) = flat(&[&squares[..], &joined].concat())?;
    // Metal2 has 0.04 um2 at 20 aF and 0.8 um at 30 aF: 0.8 aF and 24 aF.
    let layers: &[Layer] = &[(11, 20_000, 800, Some(20_000), Some("0.0328")), (13, 40_000, 800, Some(20_000), Some("0.0248"))];
    assert_nets(&design.wires(view)?, &[((11, [0, 0]), layers, Some("0.0576"))]);
    Ok(())
}

#[test]
fn a_wire_over_another_has_the_value_that_it_has_alone() -> Result<()> {
    let (line, bridge) = ((METAL1, [0, 0, 1000, 100]), (METAL2, [400, -500, 500, 500]));
    let (design, view) = flat(&[line, bridge])?;
    // 0.1 um2 at 20 aF and 2.2 um at 30 aF: 2 aF and 66 aF.
    let nets: &[(_, &[Layer], _)] = &[
        ((11, [0, 0]), &[(11, 100_000, 2_200, Some(10_000), Some("0.092"))], Some("0.092")),
        ((13, [400, -500]), &[(13, 100_000, 2_200, Some(10_000), Some("0.068"))], Some("0.068")),
    ];
    assert_nets(&design.wires(view)?, nets);
    for (alone, place, value) in [(line, (11, [0, 0]), "0.092"), (bridge, (13, [400, -500]), "0.068")] {
        let (design, view) = flat(&[alone])?;
        assert_nets(&design.wires(view)?, &[(place, &[(place.0, 100_000, 2_200, Some(0), Some(value))], Some(value))]);
    }
    Ok(())
}

/// Each pad has 0.01 um2 and 0.4 um: 0.4 aF and 16 aF on metal1, 0.2 aF and 12 aF on metal2.
#[test]
fn a_via_joins_two_wires_and_adds_nothing_itself() -> Result<()> {
    let (design, view) = flat(&[(METAL1, [0, 0, 100, 100]), (VIA1, [40, 40, 60, 60]), (METAL2, [0, 0, 100, 100])])?;
    let layers: &[Layer] = &[(11, 10_000, 400, Some(10_000), Some("0.0164")), (13, 10_000, 400, Some(10_000), Some("0.0122"))];
    assert_nets(&design.wires(view)?, &[((11, [0, 0]), layers, Some("0.0286"))]);
    Ok(())
}

/// What counts of a gate is its area outside active, and its outline whose inner side is outside active.
#[test]
fn the_part_of_a_gate_over_active_belongs_to_the_transistor() -> Result<()> {
    let gate = |active: &[[Coord; 4]], gates: &[[Coord; 4]], expected: &[([Coord; 2], i128, i128, &'static str)]| -> Result<()> {
        let shapes = [active.iter().map(|&sides| (ACTIVE, sides)).collect::<Vec<_>>(), gates.iter().map(|&sides| (GATE, sides)).collect()].concat();
        let (design, view) = flat(&shapes)?;
        let layers: Vec<[Layer; 1]> = expected.iter().map(|&(_, area, edge, value)| [(2, area, edge, Some(0), Some(value))]).collect();
        let nets: Vec<_> = expected.iter().zip(&layers).map(|(&(at, .., value), layers)| ((2, at), &layers[..], Some(value))).collect();
        assert_nets(&design.wires(view)?, &nets);
        Ok(())
    };
    // Two end caps of 130 by 200: 0.052 um2 at 100 aF and 2 × (0.13 + 0.4) um at 50 aF are 5.2 aF and 53 aF.
    gate(&[[-300, 0, 430, 1000]], &[[0, -200, 130, 1200]], &[([0, -200], 52_000, 1_060, "0.0582")])?;
    // It ends on the edge of active, so that end is no edge of a wire. One cap of 100 by 100: 1 aF and 15 aF.
    gate(&[[-200, 0, 300, 200]], &[[0, 0, 100, 300]], &[([0, 0], 10_000, 300, "0.016")])?;
    // It touches active from outside, so that end is still there: 1 aF and 20 aF.
    gate(&[[-200, 0, 300, 200]], &[[0, 200, 100, 300]], &[([0, 200], 10_000, 400, "0.021")])?;
    // It runs along the side of active, and the side over active is no edge. Two caps of 100 by 100.
    gate(&[[0, 0, 300, 200]], &[[0, -100, 100, 300]], &[([0, -100], 20_000, 600, "0.032")])?;
    // Over two actives, the part between them has two sides of 300 and no ends: 0.06 um2 and 1.4 um are 6 aF and 70 aF.
    gate(&[[-200, 0, 300, 200], [-200, 500, 300, 700]], &[[0, -100, 100, 900]], &[([0, -100], 60_000, 1_400, "0.076")])?;
    // Two nets over one active: caps of 100 and 100, and of 100 and 200.
    let nets = [([0, -100], 20_000, 600, "0.032"), ([200, -100], 30_000, 800, "0.043")];
    gate(&[[-200, 0, 500, 200]], &[[0, -100, 100, 300], [200, -100, 300, 400]], &nets)?;
    // Wholly over active, there is no wire. That is a real 0.
    gate(&[[-200, 0, 300, 200]], &[[0, 50, 100, 150]], &[([0, 50], 0, 0, "0")])
}

/// A process can draw the active of thick transistors and that of taps on layers of their own, and let contacts conduct.
#[test]
fn no_active_and_no_contact_is_wire_however_many_layers_there_are() -> Result<()> {
    const THICK: LayerId = LayerId(3);
    const TAP: LayerId = LayerId(4);
    let shapes = [
        (ACTIVE, [-200, 0, 300, 200]),
        (THICK, [-200, 400, 300, 600]),
        (GATE, [0, -100, 100, 700]),
        (TAP, [1000, 0, 1100, 100]),
        (CONTACT, [1040, 40, 1060, 60]),
        (METAL1, [1000, 0, 1100, 100]),
        (CONTACT, [2000, 0, 2020, 20]),
    ];
    let mut design = Design::new()?;
    let Technology { layers, vias, devices, .. } = &mut design.technology;
    layers.iter_mut().find(|layer| layer.id == CONTACT).unwrap().conducting = true;
    for (id, name) in [(THICK, "thick"), (TAP, "tap")] {
        layers.push(LayerDef { id, name: name.into(), gds: GdsLayer { layer: id.0 as u16, datatype: 0 }, ..layers[0].clone() });
        vias.push(ViaDef { name: format!("{name}_contact"), bottom: id, ..vias[0].clone() });
    }
    let mut thick = DeviceDef { name: "thick".into(), ..devices[0].clone() };
    let layout = thick.layout.as_mut().unwrap();
    (layout.active, layout.source_drain_via) = (THICK, "thick_contact".into());
    layout.bulk_tap = Some(BulkTap { active: TAP, implant: None, via: "tap_contact".into(), abutted_min: None });
    devices.push(thick);
    let (_, view) = design.cell("top", &shapes.map(|(layer, sides)| (layer, rect(sides))))?;
    let cuts = [ACTIVE, THICK].map(|conductor| Separation { conductor, by: GATE });
    let nets = extract_separated(&design.database, view, &design.technology, &cuts)?;
    let wires = extract(&design.database, &nets, &design.technology, Mode::CapacitanceOnly)?;
    // Two caps of 100 by 100 and 200 between the actives: 0.04 um2 and 1 um are 4 aF and 50 aF.
    let expected: &[(_, &[Layer], _)] = &[
        ((2, [0, -100]), &[(2, 40_000, 1_000, Some(0), Some("0.054"))], Some("0.054")),
        ((11, [1000, 0]), &[(11, 10_000, 400, Some(10_000), Some("0.0164"))], Some("0.0164")),
    ];
    assert_nets(&wires, expected);
    // Two pieces of each active, and the loose contact.
    assert_eq!(wires.nets.iter().filter(|net| net.place.is_none() && net.femtofarads.as_deref() == Some("0")).count(), 5);
    Ok(())
}

/// A gate with metal over its end cap and over its channel. Only the first is wire with another conductor over it.
#[test]
fn the_overlapped_part_leaves_out_the_transistor_too() -> Result<()> {
    let (design, view) = flat(&[(ACTIVE, [-300, 0, 430, 1000]), (GATE, [0, -200, 130, 1200]), (METAL1, [-100, -150, 200, 500])])?;
    let wires = design.wires(view)?;
    // 0.195 um2 and 1.9 um of metal at 40 aF: 7.8 aF and 76 aF. Active is under 300 by 500 of it, and gate under 130 by 650.
    let nets: &[(_, &[Layer], _)] = &[
        ((2, [0, -200]), &[(2, 52_000, 1_060, Some(130 * 150), Some("0.0582"))], Some("0.0582")),
        ((11, [-100, -150]), &[(11, 195_000, 1_900, Some(300 * 500 + 130 * 150), Some("0.0838"))], Some("0.0838")),
    ];
    assert_nets(&wires, nets);
    // The source and the drain are nets of their own, without wire.
    let diffusion: Vec<_> = wires.nets.iter().filter(|net| net.place.is_none()).collect();
    assert_eq!(diffusion, [&NetWires { femtofarads: Some("0".into()), ..NetWires::default() }; 2]);
    Ok(())
}

#[test]
fn a_layer_without_a_value_leaves_no_sum_for_its_nets() -> Result<()> {
    let shapes = [(METAL1, [0, 0, 100, 100]), (VIA1, [40, 40, 60, 60]), (METAL2, [0, 0, 100, 100]), (METAL1, [500, 0, 600, 100])];
    let (mut design, view) = flat(&shapes)?;
    design.technology.parasitics.as_mut().unwrap().capacitances.pop();
    let metal1: Layer = (11, 10_000, 400, Some(10_000), Some("0.0164"));
    let alone: &[Layer] = &[(11, 10_000, 400, Some(0), Some("0.0164"))];
    let nets: &[(_, &[Layer], _)] =
        &[((11, [0, 0]), &[metal1, (13, 10_000, 400, Some(10_000), None)], None), ((11, [500, 0]), alone, Some("0.0164"))];
    assert_nets(&design.wires(view)?, nets);
    Ok(())
}

/// The stack of a layer over another holds the two wires and the area under one and under two.
#[test]
fn too_many_overlaps_are_not_measured_and_change_no_value() -> Result<()> {
    let (design, view) = flat(&[(METAL1, [0, 0, 1000, 100]), (METAL2, [400, -500, 500, 500])])?;
    let nets = design.nets(view)?;
    let within = |limit| extract_within(&design.database, &nets, &design.technology, Mode::CapacitanceOnly, limit);
    let all = within(MAX_STACKED)?;
    assert!(all.nets.iter().all(|net| net.layers.iter().all(|layer| layer.overlapped_nm2 == Some(10_000))));
    // The two crossing wires cover three rectangles.
    assert_eq!(within(3)?, all);
    let mut unmeasured = all;
    unmeasured.nets.iter_mut().flat_map(|net| &mut net.layers).for_each(|layer| layer.overlapped_nm2 = None);
    for limit in 0..3 {
        assert_eq!(within(limit)?, unmeasured);
    }

    // Two equal plates cover one rectangle, and both are held. The two dots on a plate are under two layers, one after the other.
    for (shapes, enough) in [
        (vec![(METAL1, [0, 0, 100, 100]), (METAL2, [0, 0, 100, 100])], 2),
        (vec![(ACTIVE, [0, 0, 100, 100]), (GATE, [0, 0, 10, 10]), (METAL1, [50, 50, 60, 60])], 2),
    ] {
        let (design, view) = flat(&shapes)?;
        let nets = design.nets(view)?;
        let is_measured = |limit| -> Result<bool> {
            let wires = extract_within(&design.database, &nets, &design.technology, Mode::CapacitanceOnly, limit)?;
            Ok(wires.nets.iter().flat_map(|net| &net.layers).all(|layer| layer.overlapped_nm2.is_some()))
        };
        assert_eq!((is_measured(enough - 1)?, is_measured(enough)?), (false, true), "{shapes:?}");
    }
    // An operation that refuses the size of its result is no refusal of the values.
    assert_eq!(super::within(9, Err(Refusal::unsupported("geometry", "too many rectangles"))), Ok(None));
    assert_eq!(super::within(9, Err(Refusal::overflow("geometry"))), Err(Refusal::overflow("geometry")));
    Ok(())
}

/// The line from one end of the range to the other has 2^64 - 1 nm2 and 2^65 nm. With 10^6 aF per um2 and per um, that is
/// 10^-3 fF for each nm2 and 1 fF for each nm.
#[test]
fn the_whole_range_is_exact_or_refused() -> Result<()> {
    let (lo, hi) = (Coord::MIN, Coord::MAX);
    let with = |shapes: &[(LayerId, [Coord; 4])], millionths: u64| -> Result<Wires> {
        let (mut design, view) = flat(shapes)?;
        let value = Millionths::new(millionths)?;
        for wire in &mut design.technology.parasitics.as_mut().unwrap().capacitances {
            (wire.area, wire.edge) = (value, value);
        }
        design.wires(view)
    };
    let largest = 1_000_000_000_000;
    // 36893488147419103232 fF and 18446744073709551.615 fF.
    let value = Some("36911934891492812783.615");
    let line = with(&[(METAL1, [lo, 0, hi, 1])], largest)?;
    assert_nets(&line, &[((11, [lo, 0]), &[(11, (1 << 64) - 1, 1 << 65, Some(0), value)], value)]);

    // 2^104 - 2^40 nm2 and 2 × (2^64 - 1 + 2^40) nm. With the smallest value they count 1 and 1000 times 10^-15 fF.
    let bar = [(METAL1, [lo, 0, hi, 1 << 40])];
    let units = ((1_i128 << 104) - (1 << 40) + 2000 * ((1 << 64) - 1 + (1 << 40))).to_string();
    let (whole, places) = units.split_at(units.len() - 15);
    assert_eq!(with(&bar, 1)?.nets[0].femtofarads, Some(format!("{whole}.{}", places.trim_end_matches('0'))));
    let overflow = Err(Refusal::overflow(WHAT));
    assert_eq!(with(&bar, largest), overflow);
    assert!(matches!(with(&[(METAL1, [lo, lo, hi, hi])], 1), Err(Refusal::Overflow { .. })));

    // Each of two layers fits and their sum does not.
    let plate = [0, 0, 1 << 43, 18_000_000_000_000];
    for layer in [METAL1, METAL2] {
        assert!(with(&[(layer, plate)], largest)?.nets[0].femtofarads.is_some());
    }
    assert_eq!(with(&[(METAL1, plate), (VIA1, [0, 0, 1, 1]), (METAL2, plate)], largest), overflow);
    Ok(())
}

#[test]
fn what_cannot_be_calculated_is_refused_with_the_reason() -> Result<()> {
    let (mut design, view) = flat(&[(ACTIVE, [0, 0, 300, 100]), (GATE, [100, -50, 200, 150]), (METAL1, [0, 0, 50, 50])])?;
    let nets = design.nets(view)?;
    let reason = |result: Result<Wires>| match result {
        Err(Refusal::Unsupported { what: WHAT, reason } | Refusal::Invalid { what: WHAT, reason } | Refusal::Conflict { what: WHAT, reason }) => {
            reason
        }
        other => panic!("not refused: {other:?}"),
    };
    let of = |design: &Design, nets: &Connectivity| reason(extract(&design.database, nets, &design.technology, Mode::CapacitanceOnly));

    let resistance = reason(extract(&design.database, &nets, &design.technology, Mode::ResistanceCapacitance));
    for missing in
        ["sheet and cut resistances with their width correction and temperature", "divides a wire into resistors", "where on its wire each pin is"]
    {
        assert!(resistance.contains(missing), "{resistance}");
    }
    let whole = siliconcraft_connectivity::extract(&design.database, view, &design.technology)?;
    assert!(of(&design, &whole).contains("the active of device \"nch\" is not cut under its gate in these nets"));

    let known = design.technology.clone();
    design.technology.parasitics = None;
    assert!(of(&design, &nets).contains("the package synthetic 1 declares no capacitance of wires: its pdk.toml has no parasitics_file"));
    design.technology = Technology { lock: PdkLock { sha256: "1".repeat(64), ..known.lock.clone() }, ..known.clone() };
    assert!(of(&design, &nets).contains("the nets were made with the package synthetic 1, and this is synthetic 1, or its files have changed"));
    design.technology = known.clone();
    let mut other = known.devices[0].clone();
    other.layout.as_mut().unwrap().active = GATE;
    other.layout.as_mut().unwrap().gate = METAL1;
    design.technology.devices.push(other);
    assert!(of(&design, &nets).contains("layer 2 is the gate of device \"nch\" and the active of another"));

    design.technology = known;
    design.database.insert_shape(view, METAL1, Geometry::Rect(rect([500, 0, 600, 100])))?;
    assert!(of(&design, &nets).contains("extract them again"));
    Ok(())
}

/// A connectivity of another design can have the revision and the package of this one.
#[test]
fn nets_of_another_layout_are_refused_where_they_do_not_fit() -> Result<()> {
    let (ours, view) = flat(&[(METAL1, [0, 0, 100, 50]), (METAL1, [0, 50, 200, 100])])?;
    for (theirs, reason) in [
        ([(METAL1, [0, 0, 100, 50]), (METAL1, [300, 0, 400, 100])], "the wire at (0, 50) on layer \"metal1\" is on no net"),
        ([(METAL1, [0, 0, 100, 50]), (METAL1, [0, 60, 200, 100])], "the wire at (0, 50) on layer \"metal1\" is on no net"),
        ([(METAL1, [0, 0, 100, 40]), (METAL1, [0, 50, 200, 100])], "touch and are on two nets"),
    ] {
        let (theirs, other) = flat(&theirs)?;
        assert_eq!((view, ours.database.revision()?), (other, theirs.database.revision()?));
        let result = extract(&ours.database, &theirs.nets(other)?, &ours.technology, Mode::CapacitanceOnly);
        assert!(matches!(&result, Err(Refusal::Invalid { what: WHAT, reason: given }) if given.contains(reason)), "{result:?}");
    }
    Ok(())
}
