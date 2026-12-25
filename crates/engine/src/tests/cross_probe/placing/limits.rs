//! What one call may take, however little of a file asks for it.

use std::sync::Arc;

use super::*;
use crate::MeantPlace;

/// The cell of the design with this name, placed in a layout for an instance of the schematic.
fn place_for(chip: &mut Chip, layout: ViewId, schematic: ViewId, cell: &str, name: &str, to: Transform) -> TestResult {
    let (master, placed_for) = (chip.cell(cell)?, chip.instance(schematic, name));
    chip.run(vec![Command::PlaceFor { view: layout, master, placed_for, transform: to }])?;
    Ok(())
}

fn plan(chip: &Chip, schematic: ViewId, which: Which, limits: PlacingLimits) -> Result<PlaceReport> {
    chip.session.plan_layouts(&request(schematic, which), chip.base(), limits).map(|(report, _)| report)
}

fn unknown(report: &PlaceReport) -> Vec<Option<&str>> {
    let reasons =
        report.present.iter().map(|present| if let PresentState::Unknown { reason } = &present.state { Some(reason.as_str()) } else { None });
    reasons.collect()
}

/// Each asks for a transistor of its own, so nothing is known from the one before.
#[test]
fn what_is_there_is_compared_up_to_a_limit_and_the_rest_is_unknown() -> TestResult {
    let mut chip = Chip::new()?;
    let parts = [("M1", "nmos_core", "w=300n l=100n", NETS), ("M2", "nmos_core", "w=300n l=105n", NETS), ("M3", "nmos_core", "w=300n l=110n", NETS)];
    let schematic = chip.schematic("CELL", "Y A VSS", &parts)?;
    chip.layout("HAND", N.shapes(), &[])?;
    chip.layout("OTHER", N.shapes(), &[])?;
    let array = ArraySpec { columns: 2, rows: 2, column_pitch: p(1000, 0), row_pitch: p(0, 1000) };
    chip.layout("ARRAY", vec![], &[("HAND", "A", at(0, 0), Some(array))])?;
    let layout = chip.layout("CELL", vec![], &[])?;
    for (index, (cell, name)) in [("ARRAY", "M1"), ("ARRAY", "M2"), ("OTHER", "M3")].into_iter().enumerate() {
        place_for(&mut chip, layout, schematic, cell, name, at(0, 5000 * index as i64))?;
    }
    let which = || named(&chip, schematic, "M1 M2 M3");
    assert_eq!(unknown(&plan(&chip, schematic, which(), ENOUGH)?), [None; 3]);

    // Four placed cells of three shapes are one cell for both of the first, and the other one has three more.
    let less = "too many to compare all in one call; name fewer instances";
    let most = |compared| PlacingLimits { compared, ..ENOUGH };
    assert_eq!(unknown(&plan(&chip, schematic, which(), most(19))?), [None; 3]);
    let some = plan(&chip, schematic, which(), most(18))?;
    let [None, None, Some(reason)] = unknown(&some)[..] else { return Err(format!("{:?}", some.present).into()) };
    assert_eq!(reason, format!("the cells that are there have more than 18 shapes and placed cells, {less}"));
    assert!(some.needs_attention());
    assert!(unknown(&plan(&chip, schematic, which(), most(15))?).iter().all(Option::is_some));

    // With and without a bulk contact, a transistor is generated twice to be compared.
    let shapes = |shapes| PlacingLimits { shapes, ..ENOUGH };
    let some = plan(&chip, schematic, which(), shapes(20))?;
    let [None, Some(reason), Some(_)] = unknown(&some)[..] else { return Err(format!("{:?}", some.present).into()) };
    assert_eq!(reason, format!("the transistors that they ask for have more than 20 shapes, {less}"));
    Ok(())
}

/// The only cell is wired as M2, which has none. A search that is given up must not end with a second layout for M2.
#[test]
fn a_check_that_is_given_up_places_nothing_that_is_missing() -> TestResult {
    let mut chip = Chip::new()?;
    let device = |name, nets| (name, "nmos_core", "w=300n l=100n", nets);
    let schematic = chip.schematic("CELL", "Y A Z B VSS", &[device("M1", "Y A VSS VSS"), device("M2", "Z B VSS VSS")])?;
    let which = named(&chip, schematic, "M1");
    let report = place(&mut chip, schematic, which)?;
    wire(&mut chip, report.layout.ok_or("no layout")?, &[(&report.placed[0], "Z B VSS VSS")], "Z B VSS")?;
    let is_given_up = |steps| -> TestResult<bool> {
        let limits = PlacingLimits { steps, ..ENOUGH };
        let refusal = plan(&chip, schematic, MISSING, limits).unwrap_err().to_string();
        assert!(refusal.ends_with("Name the instances to place, so that none gets a second layout"), "{steps}: {refusal}");
        let named = plan(&chip, schematic, named(&chip, schematic, "M1"), limits)?;
        let check = &named.present[0].check;
        let is_given_up = matches!(check, LinkCheck::Undecided(why) if why.contains("to compare them all in one call"));
        assert!(is_given_up || matches!(check, LinkCheck::Contradicted { .. }), "{steps}: {check:?}");
        assert_eq!(refusal.contains("connected as \"M2\""), !is_given_up, "{steps}: {refusal}");
        Ok(is_given_up)
    };
    let given_up = (0..NEAR).map(is_given_up).collect::<TestResult<Vec<_>>>()?;
    assert!(given_up[0] && !given_up[NEAR - 1] && given_up.iter().rev().is_sorted(), "{given_up:?}");
    Ok(())
}

/// Each cell needs few steps, and all of them come out of one number.
#[test]
fn the_steps_of_all_placed_cells_count_together() -> TestResult {
    let mut chip = Chip::new()?;
    let device = |name| (name, "nmos_core", "w=300n l=100n", NETS);
    let schematic = chip.schematic("CELL", "Y A VSS", &[device("M1"), device("M2"), device("M3")])?;
    place(&mut chip, schematic, MISSING)?;
    let needed = |names: &str| -> TestResult<usize> {
        for steps in 0..NEAR {
            let report = plan(&chip, schematic, named(&chip, schematic, names), PlacingLimits { steps, ..ENOUGH })?;
            let is_given_up = |check: &LinkCheck| matches!(check, LinkCheck::Undecided(why) if why.contains("to compare them all in one call"));
            if !report.present.iter().any(|present| is_given_up(&present.check)) {
                return Ok(steps);
            }
        }
        Err("more steps than expected".into())
    };
    let (one, all) = (needed("M1")?, needed("M1 M2 M3")?);
    assert!(one > 1 && all > 2 * one, "{one} {all}");
    Ok(())
}

/// A few of the reasons are listed, and nothing is generated only to say that there are more.
#[test]
fn a_call_with_enough_wrong_looks_at_no_more() -> TestResult {
    let mut chip = Chip::new()?;
    let names: Vec<_> = (0..23).map(|at| format!("M{at}")).collect();
    let parts: Vec<_> = names.iter().map(|name| (name.as_str(), "nmos_core", "w=300.5n l=100n", NETS)).collect();
    let schematic = chip.schematic("CELL", "Y A VSS", &parts)?;
    let refusal = refused(&mut chip, &request(schematic, MISSING));
    assert!(refusal.contains("\"M19\": ") && !refusal.contains("\"M20\""), "{refusal}");
    assert!(refusal.ends_with("; 3 other instances were not looked at"), "{refusal}");
    // A name that is taken needs no such look, so all of them are counted.
    let placed: Vec<_> = names.iter().map(|name| ("HAND", name.as_str(), at(0, 0), None)).collect();
    chip.layout("HAND", N.shapes(), &[])?;
    chip.layout("CELL", vec![], &placed)?;
    let refusal = refused(&mut chip, &request(schematic, MISSING));
    assert!(refusal.ends_with("; and 3 more"), "{refusal}");
    Ok(())
}

/// A library and a cell can have names of any length, and one of them can stand for very many instances.
#[test]
fn a_long_name_is_not_repeated_for_every_instance() -> TestResult {
    const LONG: usize = 100_000;
    let mut chip = Chip::new()?;
    for name in ["FIRST", "SECOND"] {
        chip.schematic(name, "A", &[])?;
        chip.layout(name, vec![(METAL1, boxed(0, 0, 200, 200))], &[])?;
    }
    let schematic = chip.schematic("TOP", "A", &[("X1", "FIRST", "", "A"), ("X2", "FIRST", "", "A"), ("X3", "FIRST", "", "A")])?;
    let layout = chip.layout("TOP", vec![], &[])?;
    place_for(&mut chip, layout, schematic, "SECOND", "X3", at(0, 0))?;
    chip.schematic("MACRO", "A", &[])?;
    let master = chip.cell("MACRO")?;
    chip.run(vec![Command::PlaceInstance { view: layout, master, name: "HOLE".into(), transform: at(0, 0) }])?;
    let mut parts = chip.session.database.to_parts();
    parts.libraries.iter_mut().filter(|library| library.name == LIBRARY).for_each(|library| library.name = "l".repeat(LONG));
    for cell in &mut parts.cells {
        if ["FIRST", "SECOND", "MACRO"].contains(&cell.name.as_str()) {
            cell.name = format!("{}{}", cell.name, "c".repeat(LONG));
        }
    }
    chip.session.database = Database::from_parts(parts)?;

    let which = named(&chip, schematic, "X3");
    let report = chip.session.preview_layouts(&request(schematic, which), chip.base())?;
    let PresentState::Changed { asked, drawn } = &report.present[0].state else { return Err(format!("{:?}", report.present).into()) };
    assert!(asked.starts_with("cell \"FIRSTccc") && drawn.starts_with("cell \"SECONDccc") && asked.len() + drawn.len() < 200);
    // The reason why nothing can be compared quotes a cell, and it is that of every placed cell.
    let LinkCheck::Undecided(why) = &report.present[0].check else { return Err(format!("{:?}", report.present).into()) };
    assert!(why.ends_with("ccc...") && why.len() < 1100, "{}", why.len());

    let hole = chip.session.database.view(layout)?.instances.values().find(|placed| placed.name == "HOLE").ok_or("no hole")?.id;
    chip.run(vec![Command::RemoveInstance { view: layout, instance: hole }])?;
    let which = named(&chip, schematic, "X1 X2");
    let report = chip.session.preview_layouts(&request(schematic, which), chip.base())?;
    let [one, two] = &report.placed[..] else { return Err("not two cells".into()) };
    assert_eq!((one.master.library.len(), one.master.cell.len()), (LONG, 5 + LONG));
    assert!(Arc::ptr_eq(&one.master.library, &two.master.library) && Arc::ptr_eq(&one.master.cell, &two.master.cell));
    Ok(())
}

/// A layer that takes no part in the comparison can have shapes anywhere. The probe answers without the record, so it does with it.
#[test]
fn a_box_that_leaves_the_range_leaves_the_answer() -> TestResult {
    let (mut chip, schematic) = pair()?;
    let layers = &mut chip.session.technology.as_mut().ok_or("no technology")?.layers;
    let outline = LayerId(99);
    layers.push(LayerDef { id: outline, name: "outline".into(), ..layers.iter().find(|layer| layer.id == LOW_VT).ok_or("no marker")?.clone() });
    let report = place(&mut chip, schematic, MISSING)?;
    let layout = report.layout.ok_or("no layout")?;
    let placed = chip.session.database.placed_layout_of(layout, report.placed[0].instance)?.ok_or("M1 is not placed")?;
    let master = chip.session.database.view(layout)?.instances.get(&placed).ok_or("M1 is gone")?.master;
    let view = chip.session.database.find_view(master, ViewKind::Layout)?.ok_or("no view")?;
    chip.run(vec![Command::AddShape { view, layer: outline, geometry: boxed(i64::MAX - 20, 0, i64::MAX - 10, 10) }])?;

    // Placed in another layout, this one has no box even by itself.
    let ports = "IN OUT VDD VSS";
    let top = chip.schematic("TOP", ports, &[("X1", "INV", "", ports)])?;
    let above = chip.layout("TOP", vec![], &[])?;
    place_for(&mut chip, above, top, "INV", "X1", at(0, 0))?;
    let probe = chip.probe(above, top)?;
    let block = chip.session.probe_instance(&probe, &chip.path(top, "X1"))?.meant.ok_or("nothing was placed for it")?;
    assert!(matches!(&block.check, LinkCheck::Undecided(why) if why.contains("overflow")) && block.bounds.is_none(), "{block:?}");

    let probe = chip.probe(layout, schematic)?;
    let answer = chip.session.probe_instance(&probe, &chip.path(schematic, "M1"))?;
    let MeantPlace { path, bounds, check } = answer.meant.ok_or("nothing was placed for it")?;
    assert_eq!((path, bounds), (vec![placed], None));
    assert!(matches!(&check, LinkCheck::Undecided(why) if why.contains("overflow")), "{check:?}");
    let which = named(&chip, schematic, "M1 M2");
    let report = place(&mut chip, schematic, which)?;
    assert_eq!((report.present[0].check.clone(), report.present.len()), (check, 2));

    // The cell can be wired as an instance that is new, and nobody can tell. So that one does not get its layout by a search.
    let values = [("w".to_owned(), "300n".to_owned()), ("l".to_owned(), "100n".to_owned())];
    let placement = Placement { name: "M3".into(), transform: at(50_000, 0), touch: PinTouch::Refuse };
    chip.session.add_device(schematic, "nmos_core", &values, placement, chip.base(), Origin::Person)?;
    let expected = ["can be that of another instance, and that could not be checked", "overflow", "Name the instances to place"];
    assert_refused(&mut chip, &request(schematic, MISSING), &expected);
    Ok(())
}
