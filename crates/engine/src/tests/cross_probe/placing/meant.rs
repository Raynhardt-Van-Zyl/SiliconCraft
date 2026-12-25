//! What a probe says about the cell that was placed for the asked instance.

use super::*;
use crate::MeantPlace;

fn meant(chip: &Chip, probe: &CrossProbe, names: &str) -> TestResult<MeantPlace> {
    let path = chip.path(probe.views().1, names);
    Ok(chip.session.probe_instance(probe, &path)?.meant.ok_or("nothing was placed for it")?)
}

/// The cell for an instance of the same cell's schematic.
fn cell_for(chip: &Chip, layout: ViewId, instance: InstanceId) -> TestResult<InstanceId> {
    Ok(chip.session.database.placed_layout_of(layout, instance)?.ok_or("it is not placed")?)
}

#[test]
fn a_placed_cell_agrees_once_its_wires_are_right() -> TestResult {
    let (mut chip, schematic) = pair()?;
    let report = place(&mut chip, schematic, MISSING)?;
    let layout = report.layout.ok_or("no layout")?;
    // Without wires nothing says which transistor it is. Where it was placed is known all the same.
    let probe = chip.probe(layout, schematic)?;
    for (at, name) in ["M1", "M2"].into_iter().enumerate() {
        let MeantPlace { path, bounds, check } = meant(&chip, &probe, name)?;
        assert_eq!((path, bounds), (vec![cell_for(&chip, layout, report.placed[at].instance)?], Some(report.placed[at].bounds)));
        assert!(matches!(check, LinkCheck::Undecided(_)), "{check:?}");
    }

    wire(&mut chip, layout, &[(&report.placed[0], "OUT IN VSS VSS"), (&report.placed[1], "OUT IN VDD VDD")], "IN OUT VDD VSS")?;
    let probe = chip.probe(layout, schematic)?;
    assert_eq!(probe.basis(), Basis::Match);
    for placed in &report.placed {
        assert_eq!(meant(&chip, &probe, &placed.name)?.check, LinkCheck::Agrees(Basis::Match));
        let answer = chip.session.probe_instance(&probe, &[placed.instance])?;
        assert!(answer.is_certain() && answer.links[0].layout.len() == 1);
    }
    // The whole cell is no placed instance.
    assert_eq!(chip.session.probe_instance(&probe, &[])?.meant, None);
    let again = place(&mut chip, schematic, MISSING)?;
    assert!(again.present.iter().all(|present| present.check == LinkCheck::Agrees(Basis::Match)) && !again.needs_attention());

    // The records of one cell say nothing about another.
    let other = chip.schematic("OTHER", "IN OUT VDD VSS", &[("M1", "nmos_core", "w=300n l=100n", "OUT IN VSS VSS")])?;
    let probe = chip.probe(layout, other)?;
    assert_eq!(chip.session.probe_instance(&probe, &chip.path(other, "M1"))?.meant, None);
    // A cell without a record is not taken for the one of the instance because of its name.
    unlink(&mut chip, layout)?;
    let probe = chip.probe(layout, schematic)?;
    let answer = chip.session.probe_instance(&probe, &chip.path(schematic, "M1"))?;
    assert_eq!((answer.meant.as_ref(), answer.is_certain()), (None, true));
    Ok(())
}

#[test]
fn a_cell_that_is_wired_as_another_instance_is_reported_and_not_followed() -> TestResult {
    let mut chip = Chip::new()?;
    let parts = [("M1", "nmos_core", "w=300n l=100n", "Y A VSS VSS"), ("M2", "nmos_core", "w=300n l=100n", "Z B VSS VSS")];
    let schematic = chip.schematic("CELL", "Y A Z B VSS", &parts)?;
    let report = place(&mut chip, schematic, MISSING)?;
    let layout = report.layout.ok_or("no layout")?;
    // Each has the wires of the other. The circuit is right, so only the records are wrong.
    wire(&mut chip, layout, &[(&report.placed[0], "Z B VSS VSS"), (&report.placed[1], "Y A VSS VSS")], "Y A Z B VSS")?;
    let probe = chip.probe(layout, schematic)?;
    assert!(probe.report().matched());
    for (name, other) in [("M1", 1), ("M2", 0)] {
        let place = meant(&chip, &probe, name)?;
        let instead = vec![vec![report.placed[other].instance]];
        assert_eq!(place.check, LinkCheck::Contradicted { basis: Basis::Match, why: Contradiction::OtherInstance, instead, count: 1 });
        // The answer is the transistor that the drawing has for it.
        let answer = chip.session.probe_instance(&probe, &chip.path(schematic, name))?;
        assert!(answer.is_certain());
        let bounds = answer.bounds.ok_or("no bounds")?;
        assert!(report.placed[other].bounds.contains(bounds.min)? && report.placed[other].bounds.contains(bounds.max)?);
    }
    let again = place(&mut chip, schematic, MISSING)?;
    assert!(again.needs_attention() && again.present.iter().all(|present| present.state == PresentState::Current));
    Ok(())
}

/// The drawing says that the only cell is another instance than the one that is recorded. So that one is not missing.
#[test]
fn an_instance_that_another_cell_is_wired_as_gets_no_second_one() -> TestResult {
    let mut chip = Chip::new()?;
    let device = |name, nets| (name, "nmos_core", "w=300n l=100n", nets);
    let parts = [device("M1", "Y A VSS VSS"), device("M2", "Z B VSS VSS"), device("M3", "X C VSS VSS")];
    let schematic = chip.schematic("CELL", "Y A Z B X C VSS", &parts)?;
    let which = named(&chip, schematic, "M1");
    let report = place(&mut chip, schematic, which)?;
    let layout = report.layout.ok_or("no layout")?;
    wire(&mut chip, layout, &[(&report.placed[0], "Z B VSS VSS")], "Z B VSS")?;
    let probe = chip.probe(layout, schematic)?;
    assert!(matches!(meant(&chip, &probe, "M1")?.check, LinkCheck::Contradicted { why: Contradiction::OtherInstance, .. }));
    let expected = ["the cell that was placed for \"M1\" is connected as \"M2\", for which none was placed", "Name the instances to place"];
    assert_refused(&mut chip, &request(schematic, MISSING), &expected);
    // Somebody who names the instances has looked.
    let which = named(&chip, schematic, "M2 M3");
    assert_eq!(place(&mut chip, schematic, which)?.placed.len(), 2);
    Ok(())
}

/// The cell that is recorded for X1 is the block of X2, and X2 has none. X3 is another block.
#[test]
fn a_block_that_is_placed_for_another_one_gets_no_second_one() -> TestResult {
    let mut chip = Chip::new()?;
    for name in ["FIRST", "SECOND", "THIRD"] {
        chip.schematic(name, "A", &[])?;
        chip.layout(name, vec![(METAL1, boxed(0, 0, 200, 200))], &[])?;
    }
    let schematic = chip.schematic("TOP", "A", &[("X1", "FIRST", "", "A"), ("X2", "SECOND", "", "A"), ("X3", "THIRD", "", "A")])?;
    let layout = chip.layout("TOP", vec![], &[])?;
    let (master, placed_for) = (chip.cell("SECOND")?, chip.instance(schematic, "X1"));
    chip.run(vec![Command::PlaceFor { view: layout, master, placed_for, transform: at(0, 0) }])?;
    let expected = ["the cell that was placed for \"X1\" is the one of \"X2\", for which none was placed", "Name the instances to place"];
    assert_refused(&mut chip, &request(schematic, MISSING), &expected);
    let which = named(&chip, schematic, "X2");
    place(&mut chip, schematic, which)?;
    let report = place(&mut chip, schematic, MISSING)?;
    assert_eq!((report.placed.len(), report.placed[0].name.as_str(), report.needs_attention()), (1, "X3", true));
    // Two of one block, each with its own cell, are no reason to stop.
    let schematic = chip.schematic("PAIR", "A", &[("X1", "FIRST", "", "A"), ("X2", "FIRST", "", "A")])?;
    let which = named(&chip, schematic, "X1");
    place(&mut chip, schematic, which)?;
    assert_eq!(place(&mut chip, schematic, MISSING)?.placed.len(), 1);
    Ok(())
}

/// The cells of M1 and M2 are wired as each other. That says nothing about M3, which has none.
#[test]
fn a_contradiction_between_placed_cells_does_not_stop_the_others() -> TestResult {
    let mut chip = Chip::new()?;
    let device = |name, nets| (name, "nmos_core", "w=300n l=100n", nets);
    let parts = [device("M1", "Y A VSS VSS"), device("M2", "Z B VSS VSS"), device("M3", "X C VSS VSS")];
    let schematic = chip.schematic("CELL", "Y A Z B X C VSS", &parts)?;
    let which = named(&chip, schematic, "M1 M2");
    let report = place(&mut chip, schematic, which)?;
    let layout = report.layout.ok_or("no layout")?;
    wire(&mut chip, layout, &[(&report.placed[0], "Z B VSS VSS"), (&report.placed[1], "Y A VSS VSS")], "Y A Z B VSS")?;
    let report = place(&mut chip, schematic, MISSING)?;
    assert_eq!((report.placed.len(), report.placed[0].name.as_str(), report.needs_attention()), (1, "M3", true));
    assert!(report.present.iter().all(|present| matches!(present.check, LinkCheck::Contradicted { .. })), "{:?}", report.present);
    Ok(())
}

/// The size is no matter of the wires, so it does not make the cell that of another instance.
#[test]
fn a_changed_size_is_no_contradiction() -> TestResult {
    let (mut chip, schematic) = pair()?;
    let report = place(&mut chip, schematic, MISSING)?;
    let layout = report.layout.ok_or("no layout")?;
    wire(&mut chip, layout, &[(&report.placed[0], "OUT IN VSS VSS"), (&report.placed[1], "OUT IN VDD VDD")], "IN OUT VDD VSS")?;
    set(&mut chip, schematic, "M1", &[("w", "600n")])?;
    let probe = chip.probe(layout, schematic)?;
    assert!(!probe.report().matched());
    for name in ["M1", "M2"] {
        let check = meant(&chip, &probe, name)?.check;
        assert!(matches!(check, LinkCheck::Agrees(_)), "{name}: {check:?}");
    }
    let again = place(&mut chip, schematic, MISSING)?;
    assert!(matches!(again.present[0].state, PresentState::Changed { .. }) && again.needs_attention());
    Ok(())
}

#[test]
fn of_two_alike_the_record_names_the_cell_and_the_drawing_only_the_pair() -> TestResult {
    let mut chip = Chip::new()?;
    let parts = [("M1", "nmos_core", "w=300n l=100n", NETS), ("M2", "nmos_core", "w=300n l=100n", NETS)];
    let schematic = chip.schematic("CELL", "Y A VSS", &parts)?;
    let report = place(&mut chip, schematic, MISSING)?;
    let layout = report.layout.ok_or("no layout")?;
    wire(&mut chip, layout, &[(&report.placed[0], NETS), (&report.placed[1], NETS)], "Y A VSS")?;
    let probe = chip.probe(layout, schematic)?;
    for placed in &report.placed {
        let answer = chip.session.probe_instance(&probe, &[placed.instance])?;
        assert_eq!((answer.links[0].layout.len(), answer.is_certain()), (2, false));
        let place = answer.meant.ok_or("it is not placed")?;
        assert_eq!((place.bounds, place.check), (Some(placed.bounds), LinkCheck::Agrees(Basis::Match)));
    }

    // Part of the gate of the first is drawn from above, so its transistor is not wholly in the cell.
    let channel = moved(&report.placed[0].transform, rect(0, 0, 100, 300));
    chip.run(vec![Command::AddShape { view: layout, layer: GATE, geometry: Geometry::Rect(channel) }])?;
    let probe = chip.probe(layout, schematic)?;
    let check = meant(&chip, &probe, "M1")?.check;
    assert!(matches!(&check, LinkCheck::Undecided(why) if why.contains("shapes outside of the cell take part in its transistor")), "{check:?}");
    assert_eq!(meant(&chip, &probe, "M2")?.check, LinkCheck::Agrees(Basis::Match));
    Ok(())
}

#[test]
fn records_are_followed_through_placed_blocks() -> TestResult {
    let (mut chip, inner) = pair()?;
    let cells = place(&mut chip, inner, MISSING)?;
    let drawn = cells.layout.ok_or("no layout")?;
    wire(&mut chip, drawn, &[(&cells.placed[0], "OUT IN VSS VSS"), (&cells.placed[1], "OUT IN VDD VDD")], "IN OUT VDD VSS")?;
    let ports = "IN OUT VDD VSS";
    let schematic = chip.schematic("TOP", ports, &[("X1", "INV", "", ports), ("X2", "INV", "", "OUT Z VDD VSS")])?;
    let report = place(&mut chip, schematic, MISSING)?;
    let layout = report.layout.ok_or("no layout")?;
    let probe = chip.probe(layout, schematic)?;
    for block in &report.placed {
        for (at, cell) in cells.placed.iter().enumerate() {
            let place = meant(&chip, &probe, &format!("{}/{}", block.name, cell.name))?;
            let path = vec![cell_for(&chip, layout, block.instance)?, cell_for(&chip, drawn, cells.placed[at].instance)?];
            assert_eq!((place.path, place.bounds), (path, Some(moved(&block.transform, cell.bounds))));
        }
        assert_eq!(meant(&chip, &probe, &block.name)?.bounds, Some(block.bounds));
    }

    // The same in a block that is turned, and in one of those that is turned once more.
    let (one, two) = (
        Transform { offset: p(100_000, -5000), rotation: Rotation::R90, mirror_x: true },
        Transform { offset: p(-3000, 70_000), rotation: Rotation::R270, mirror_x: false },
    );
    let middle = chip.schematic("MIDDLE", ports, &[("X1", "INV", "", ports)])?;
    let which = placed_at(&chip, middle, "X1", one);
    place(&mut chip, middle, which)?;
    let outer = chip.schematic("OUTER", ports, &[("X1", "MIDDLE", "", ports)])?;
    let which = placed_at(&chip, outer, "X1", two);
    let layout = place(&mut chip, outer, which)?.layout.ok_or("no layout")?;
    let probe = chip.probe(layout, outer)?;
    for cell in &cells.placed {
        let place = meant(&chip, &probe, &format!("X1/X1/{}", cell.name))?;
        assert_eq!(place.bounds, Some(moved(&two, moved(&one, cell.bounds))));
        assert!(matches!(place.check, LinkCheck::Agrees(_)), "{:?}", place.check);
    }

    // One block alone, with the names of the nets on its own tracks.
    let one = chip.schematic("ONE", ports, &[("X1", "INV", "", ports)])?;
    let report = place(&mut chip, one, MISSING)?;
    let layout = report.layout.ok_or("no layout")?;
    let labels: Vec<_> = chip.session.database.view(drawn)?.shapes.values().cloned().collect();
    for shape in labels {
        if let Geometry::Label { at, text } = shape.geometry {
            let at = report.placed[0].transform.apply(at)?;
            chip.run(vec![Command::AddShape { view: layout, layer: shape.layer, geometry: Geometry::Label { at, text } }])?;
        }
    }
    let probe = chip.probe(layout, one)?;
    assert!(probe.report().matched());
    for name in ["X1", "X1/M1", "X1/M2"] {
        assert_eq!(meant(&chip, &probe, name)?.check, LinkCheck::Agrees(Basis::Match), "{name}");
    }

    // Another cell for the block, as an edit of the file could give, is no layout of it. Nothing below it is followed.
    let block = report.placed[0].instance;
    let other = chip.layout("OTHER", half_inverter(), &[])?;
    let other = chip.session.database.view(other)?.cell;
    let placed = cell_for(&chip, layout, block)?;
    chip.run(vec![
        Command::RemoveInstance { view: layout, instance: placed },
        Command::PlaceFor { view: layout, master: other, placed_for: block, transform: at(500, 0) },
    ])?;
    let probe = chip.probe(layout, one)?;
    for name in ["X1", "X1/M1"] {
        let place = meant(&chip, &probe, name)?;
        assert_eq!((place.path, place.bounds), (vec![cell_for(&chip, layout, block)?], Some(rect(470, -200, 1400, 900))));
        assert!(matches!(place.check, LinkCheck::Contradicted { why: Contradiction::OtherCell, .. }), "{:?}", place.check);
    }
    let again = place(&mut chip, one, MISSING)?;
    let changed = PresentState::Changed { asked: "cell \"INV\"".into(), drawn: "cell \"OTHER\"".into() };
    assert_eq!((states(&again), again.needs_attention()), (vec![("X1", &changed)], true));
    Ok(())
}

/// The layout of the block has one of its two transistors, and the other is drawn beside it.
#[test]
fn a_block_whose_transistor_is_drawn_elsewhere_is_reported() -> TestResult {
    let mut chip = Chip::new()?;
    let parts = [("M1", "nmos_core", "w=300n l=100n", "Y A VSS VSS"), ("M2", "nmos_core", "w=600n l=100n", "Y B VSS VSS")];
    let inner = chip.schematic("BLOCK", "Y A B VSS", &parts)?;
    let which = named(&chip, inner, "M1");
    let first = place(&mut chip, inner, which)?;
    let schematic = chip.schematic("TOP", "Y A B VSS", &[("X1", "BLOCK", "", "Y A B VSS")])?;
    let report = place(&mut chip, schematic, MISSING)?;
    let layout = report.layout.ok_or("no layout")?;
    let cell = PlacedLayout {
        pins: first.placed[0]
            .pins
            .iter()
            .map(|pin| PinMetal {
                terminal: pin.terminal.clone(),
                islands: pin.islands.iter().map(|(layer, area)| (*layer, moved(&report.placed[0].transform, *area))).collect(),
            })
            .collect(),
        ..first.placed[0].clone()
    };
    let params = MosParams { device: "nmos_core".into(), finger_width: 600, length: 100, fingers: 1, multiplier: 1, bulk_contact: true };
    let beside = siliconcraft_pcell::nmos(chip.session.technology()?, &params)?;
    let to = at(5000, 0);
    let loose = PlacedLayout {
        pins: beside
            .pins
            .iter()
            .map(|pin| PinMetal {
                terminal: pin.name.clone(),
                islands: pin.islands.iter().map(|island| (island.layer, moved(&to, island.area))).collect(),
            })
            .collect(),
        ..first.placed[0].clone()
    };
    let shapes = beside.shapes.iter().filter_map(|(layer, geometry)| match geometry {
        Geometry::Rect(area) => Some(Command::AddShape { view: layout, layer: *layer, geometry: Geometry::Rect(moved(&to, *area)) }),
        _ => None,
    });
    let shapes: Vec<_> = shapes.collect();
    chip.run(shapes)?;
    wire(&mut chip, layout, &[(&cell, "Y A VSS VSS"), (&loose, "Y B VSS VSS")], "Y A B VSS")?;
    let probe = chip.probe(layout, schematic)?;
    assert!(probe.report().matched());
    let check = meant(&chip, &probe, "X1")?.check;
    assert_eq!(check, LinkCheck::Contradicted { basis: Basis::Match, why: Contradiction::OtherTransistors, instead: vec![], count: 0 });
    // The layout of the block has no cell for this one, so nothing was meant for it.
    assert_eq!(chip.session.probe_instance(&probe, &chip.path(schematic, "X1/M2"))?.meant, None);
    assert_eq!(meant(&chip, &probe, "X1/M1")?.check, LinkCheck::Agrees(Basis::Match));
    Ok(())
}
