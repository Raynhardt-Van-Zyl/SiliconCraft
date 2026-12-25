//! Placing the layout of schematic instances, from an empty project.

use std::collections::BTreeSet;

use siliconcraft_database::{DatabaseParts, LayoutLink};
use siliconcraft_pdk::{DesignRule, LayerDef, Permission, Technology};

use super::*;
use crate::placing::Limits as PlacingLimits;
use crate::{CellFrom, CellName, Contradiction, LinkCheck, PinMetal, PlaceReport, PlaceRequest, PlacedLayout, PresentState, Which};

mod limits;
mod meant;
mod random;

const MISSING: Which = Which::Missing { distance: None };
const PACKAGE: &str = "example";
const NETS: &str = "Y A VSS VSS";
/// More than any test here takes.
const ENOUGH: PlacingLimits = PlacingLimits { placed: 3, shapes: 100, islands: 100, compared: 1000, steps: 100_000 };

fn request(schematic: ViewId, which: Which) -> PlaceRequest {
    PlaceRequest { schematic, which, bulk_contact: true, ignore: vec![] }
}

fn place(chip: &mut Chip, schematic: ViewId, which: Which) -> Result<PlaceReport> {
    place_with(chip, schematic, which, true)
}

fn place_with(chip: &mut Chip, schematic: ViewId, which: Which, bulk_contact: bool) -> Result<PlaceReport> {
    let base = chip.base();
    chip.session.place_layouts(&PlaceRequest { bulk_contact, ..request(schematic, which) }, base, Origin::Person)
}

/// Some instances by name, in a row.
fn named(chip: &Chip, schematic: ViewId, names: &str) -> Which {
    let instances = names.split_whitespace().map(|name| chip.instance(schematic, name)).collect();
    Which::Named { instances, at: None, distance: None, replace: false }
}

fn replaced(chip: &Chip, schematic: ViewId, names: &str) -> Which {
    match named(chip, schematic, names) {
        Which::Named { instances, at, distance, .. } => Which::Named { instances, at, distance, replace: true },
        missing => missing,
    }
}

fn placed_at(chip: &Chip, schematic: ViewId, name: &str, to: Transform) -> Which {
    Which::Named { instances: vec![chip.instance(schematic, name)], at: Some(to), distance: None, replace: false }
}

fn set(chip: &mut Chip, schematic: ViewId, name: &str, values: &[(&str, &str)]) -> TestResult {
    let values: Vec<_> = values.iter().map(|(name, value)| ((*name).to_owned(), (*value).to_owned())).collect();
    let (instance, base) = (chip.instance(schematic, name), chip.base());
    chip.session.set_device_parameters(schematic, instance, &values, base, Origin::Person)?;
    Ok(())
}

/// Remove an instance from the schematic with the labels on its pins.
fn take_away(chip: &mut Chip, schematic: ViewId, name: &str) -> TestResult {
    let (id, view) = (chip.instance(schematic, name), chip.session.database.view(schematic)?);
    let x = view.instances.get(&id).ok_or("no such instance")?.transform.offset.x;
    let labels = view.shapes.values().filter(|shape| matches!(&shape.geometry, Geometry::Label { at, .. } if (at.x - x).abs() < 2000));
    let mut objects: Vec<_> = labels.map(|label| SchematicObject::Shape(label.id)).collect();
    objects.push(SchematicObject::Instance(id));
    chip.session.remove_from_schematic(schematic, &objects, chip.base(), Origin::Person)?;
    Ok(())
}

/// The design without its counter and its revision, which no undo takes back.
fn content(chip: &Chip) -> DatabaseParts {
    DatabaseParts { next_id: 0, revision: Revision(0), ..chip.session.database.to_parts() }
}

/// The name of each placed cell with the name of the instance that its record leads to, in the order of the names.
fn links(chip: &Chip, layout: ViewId, schematic: ViewId) -> Vec<(String, Option<String>)> {
    let design = &chip.session.database;
    let placed = design.view(layout).unwrap().instances.values();
    let mut links: Vec<_> = placed
        .map(|instance| {
            let meant = match design.layout_link(layout, instance.id).unwrap() {
                LayoutLink::To(meant) => Some(design.view(schematic).unwrap().instances.get(&meant).unwrap().name.clone()),
                LayoutLink::None => None,
                LayoutLink::Gone(_) => Some("gone".to_owned()),
            };
            (instance.name.clone(), meant)
        })
        .collect();
    links.sort();
    links
}

fn to(name: &str, meant: &str) -> (String, Option<String>) {
    (name.to_owned(), Some(meant.to_owned()))
}

/// A pair as the documentation has it, with nothing drawn yet.
fn pair() -> TestResult<(Chip, ViewId)> {
    let mut chip = Chip::new()?;
    let parts = [("M1", "nmos_core", "w=300n l=100n", "OUT IN VSS VSS"), ("M2", "pmos_low_vt", "w=300n l=150n", "OUT IN VDD VDD")];
    let schematic = chip.schematic("INV", "IN OUT VDD VSS", &parts)?;
    Ok((chip, schematic))
}

fn states(report: &PlaceReport) -> Vec<(&str, &PresentState)> {
    report.present.iter().map(|present| (present.name.as_str(), &present.state)).collect()
}

fn offsets(report: &PlaceReport) -> Vec<(i64, i64)> {
    report.placed.iter().map(|placed| (placed.transform.offset.x, placed.transform.offset.y)).collect()
}

/// Wires for placed transistors, each with the nets of its drain, gate, source and bulk: from every island of a pin a strip of
/// the second metal up to the track of its net, which is of the first metal and far above.
fn wires(placed: &[(&PlacedLayout, Vec<&str>)], labelled: &[&str]) -> Shapes {
    let mut islands: Vec<(Rect, &str)> = Vec::new();
    for (cell, nets) in placed {
        for (pin, net) in cell.pins.iter().zip(nets) {
            islands.extend(pin.islands.iter().map(|(_, area)| (*area, *net)));
        }
    }
    // The narrow ones have the fewest places for a strip.
    islands.sort_by_key(|(area, _)| (area.max.x - area.min.x, area.min.x, area.min.y));
    let (mut taken, mut tracks, mut shapes) = (Vec::<i64>::new(), BTreeMap::new(), Shapes::new());
    for (area, net) in &islands {
        let track = 100_000 + 200 * tracks.len() as i64;
        let track = *tracks.entry(*net).or_insert(track);
        let free = |x: &i64| taken.iter().all(|taken| (taken - x).abs() >= 40);
        let x = (area.min.x + 15..=area.max.x - 15).step_by(5).find(free).expect("a pin has no room for a wire");
        let y = (area.min.y + area.max.y) / 2;
        taken.push(x);
        shapes.extend([
            (VIA1, boxed(x - 10, y - 10, x + 10, y + 10)),
            (METAL2, boxed(x - 10, y - 10, x + 10, track + 20)),
            (VIA1, boxed(x - 10, track - 10, x + 10, track + 10)),
        ]);
    }
    let (left, right) = (taken.iter().min().unwrap_or(&0) - 100, taken.iter().max().unwrap_or(&0) + 100);
    for (net, track) in &tracks {
        shapes.push((METAL1, boxed(left, track - 20, right, track + 20)));
        if labelled.contains(net) {
            shapes.push((METAL1, label(left + 10, *track, net)));
        }
    }
    shapes
}

/// Draw wires to every placed transistor of a report, with the nets of each by its name.
fn wire(chip: &mut Chip, layout: ViewId, placed: &[(&PlacedLayout, &str)], labelled: &str) -> Result<()> {
    let placed: Vec<_> = placed.iter().map(|(cell, nets)| (*cell, nets.split_whitespace().collect())).collect();
    let shapes = wires(&placed, &labelled.split_whitespace().collect::<Vec<_>>());
    chip.run(shapes.into_iter().map(|(layer, geometry)| Command::AddShape { view: layout, layer, geometry }).collect())?;
    Ok(())
}

/// Every transistor of a layout as device, width and length, in order.
fn transistors(chip: &Chip, layout: ViewId) -> Result<Vec<(String, u64, u64)>> {
    let extraction = chip.session.extract_layout_netlist(layout)?;
    let mut found: Vec<_> = extraction.devices().iter().map(|device| (device.device.clone(), device.width, device.length)).collect();
    found.sort();
    Ok(found)
}

#[test]
fn an_empty_layout_gets_a_row_and_one_undo_takes_it_all_away() -> TestResult {
    let (mut chip, schematic) = pair()?;
    let (before, base) = (content(&chip), chip.base());
    let preview = chip.session.preview_layouts(&request(schematic, MISSING), base)?;
    assert_eq!((content(&chip), chip.base(), preview.layout), (before.clone(), base, None));

    let report = place(&mut chip, schematic, MISSING)?;
    let layout = report.layout.ok_or("no layout")?;
    assert_eq!(layout, chip.session.find_layout(LIBRARY, "INV")?);
    assert_eq!(PlaceReport { changes: None, layout: None, ..report.clone() }, preview);
    let [first, second] = &report.placed[..] else { return Err("not two cells".into()) };
    let pins = [
        ("d", METAL1, rect(305, 255, 375, 545)),
        ("g", METAL1, rect(185, 630, 255, 920)),
        ("s", METAL1, rect(65, 255, 135, 545)),
        ("b", METAL1, rect(30, 30, 410, 130)),
    ];
    let expected = PlacedLayout {
        instance: chip.instance(schematic, "M1"),
        name: "M1".into(),
        master: CellName { library: PACKAGE.into(), cell: first.master.cell.clone() },
        source: CellFrom::Generated,
        params: Some(MosParams { device: "nmos_core".into(), finger_width: 300, length: 100, fingers: 1, multiplier: 1, bulk_contact: true }),
        transform: at(170, 250),
        bounds: rect(0, 0, 440, 920),
        pins: pins.map(|(terminal, layer, area)| PinMetal { terminal: terminal.into(), islands: vec![(layer, area)] }).into(),
        ignored: vec![],
        replaced: None,
    };
    assert_eq!(first, &expected);
    // 120 nm from the first, which is the spacing of active, the largest that names one of the layers.
    assert_eq!((second.name.as_str(), second.transform, second.bounds.min, report.distance), ("M2", at(800, 320), p(560, 0), Some(120)));
    assert_eq!(report.without_spacing, ["nwell", "low_vt"]);
    assert_eq!(report.unchecked.iter().map(|rule| rule.rule_id.as_str()).collect::<Vec<_>>(), ["contact.landing"]);
    assert!(report.present.is_empty() && report.gone.is_empty() && !report.needs_attention());
    assert_eq!(links(&chip, layout, schematic), [to("M1", "M1"), to("M2", "M2")]);
    assert_eq!(transistors(&chip, layout)?, [("nmos_core".into(), 300, 100), ("pmos_low_vt".into(), 300, 150)]);
    assert!(chip.session.run_drc(layout)?.violations.is_empty());

    // The library of the package, two cells with a view each, the layout, and what it places: all one step.
    let after = content(&chip);
    assert_eq!(chip.session.database.libraries().map(|library| library.name.as_str()).collect::<Vec<_>>(), [LIBRARY, PACKAGE]);
    chip.session.undo()?.ok_or("nothing to undo")?;
    assert_eq!(content(&chip), before);
    chip.session.redo()?.ok_or("nothing to redo")?;
    assert_eq!(content(&chip), after);

    chip.session.save()?;
    let reopened = Session::open(&chip.session.dir)?;
    assert_eq!(reopened.database()?.to_parts(), chip.session.database.to_parts());
    Ok(())
}

#[test]
fn equal_transistors_share_a_cell_and_a_second_call_changes_nothing() -> TestResult {
    let mut chip = Chip::new()?;
    // The same size in three ways of writing it, two copies of it, and another one.
    let parts = [
        ("M1", "nmos_core", "w=1u l=100n", NETS),
        ("M2", "nmos_core", "w=1000n l=1e-7", NETS),
        ("M3", "nmos_core", "w=0.000001 l=100n m=1", NETS),
        ("M4", "nmos_core", "w=1u l=100n m=2", NETS),
        ("M5", "nmos_core", "w=1u l=105n", NETS),
    ];
    let schematic = chip.schematic("CELL", "Y A VSS", &parts)?;
    let report = place(&mut chip, schematic, MISSING)?;
    let layout = report.layout.ok_or("no layout")?;
    let cells: Vec<_> = report.placed.iter().map(|placed| &*placed.master.cell).collect();
    assert_eq!((cells[0], cells[0]), (cells[1], cells[2]));
    assert_eq!(cells.iter().collect::<BTreeSet<_>>().len(), 3);
    assert_eq!(report.placed.iter().map(|placed| &placed.source).filter(|source| **source == CellFrom::Generated).count(), 5);
    // Beside the one that stands for the device in schematics.
    assert_eq!(chip.session.database.library(chip.session.database.libraries().last().ok_or("none")?.id)?.cells.len(), 1 + 3);
    // Both copies are there, and the pins say that nothing joins them.
    assert_eq!(transistors(&chip, layout)?.len(), 6);
    assert_eq!(report.placed[3].pins[0].islands.len(), 2);

    let (before, base) = (chip.session.database.to_parts(), chip.base());
    let again = place(&mut chip, schematic, MISSING)?;
    assert_eq!((again.changes.as_ref(), again.placed.len(), again.layout), (None, 0, Some(layout)));
    assert_eq!(states(&again), ["M1", "M2", "M3", "M4", "M5"].map(|name| (name, &PresentState::Current)));
    assert!(!again.needs_attention());
    assert_eq!((chip.session.database.to_parts(), chip.base()), (before, base));

    // Without a contact to the substrate it is another cell, and the one that is there counts for both.
    let bare = PlaceRequest { bulk_contact: false, ..request(schematic, MISSING) };
    let again = chip.session.preview_layouts(&bare, base)?;
    assert!(again.placed.is_empty() && again.present.iter().all(|present| present.state == PresentState::Current));

    // A new instance goes right of the rest and uses the cell that is there.
    let origin = || Origin::Person;
    let placement = Placement { name: "M6".into(), transform: at(40_000, 0), touch: PinTouch::Refuse };
    chip.session.add_device(schematic, "nmos_core", &[("w".into(), "1u".into()), ("l".into(), "100n".into())], placement, chip.base(), origin())?;
    let right = chip.session.database.bounding_box(layout)?.max.x;
    let more = place(&mut chip, schematic, MISSING)?;
    let [only] = &more.placed[..] else { return Err("not one cell".into()) };
    assert_eq!((only.name.as_str(), &only.source, &*only.master.cell), ("M6", &CellFrom::Reused, cells[0]));
    assert_eq!((only.bounds.min.x, more.present.len()), (right + 120, 5));
    Ok(())
}

/// The refusal, after a check that it is the same for a preview and that nothing changed.
#[track_caller]
fn refused(chip: &mut Chip, request: &PlaceRequest) -> String {
    let (before, base) = (chip.session.database.to_parts(), chip.base());
    let refusal = chip.session.place_layouts(request, base, Origin::Person).unwrap_err();
    assert_eq!(chip.session.preview_layouts(request, base).unwrap_err(), refusal);
    assert_eq!(chip.session.database.to_parts(), before);
    refusal.to_string()
}

#[track_caller]
fn assert_refused(chip: &mut Chip, request: &PlaceRequest, expected: &[&str]) {
    let refusal = refused(chip, request);
    for part in expected {
        assert!(refusal.contains(part), "{part:?} is not in {refusal:?}");
    }
}

#[test]
fn an_instance_that_cannot_be_drawn_exactly_stops_the_whole_call() -> TestResult {
    let mut chip = Chip::new()?;
    chip.schematic("BLANK", "A", &[])?;
    chip.schematic("EMPTY", "A", &[])?;
    chip.layout("EMPTY", vec![], &[])?;
    let parts = [
        ("GOOD", "nmos_core", "w=300n l=100n", NETS),
        ("HALF", "nmos_core", "w=300.5n l=100n", NETS),
        ("OFF", "nmos_core", "w=303n l=100n", NETS),
        ("HUGE", "nmos_core", "w=2 l=100n", NETS),
        ("THIN", "nmos_core", "w=100n l=100n", NETS),
        ("UNSET", "nmos_core", "l=100n", NETS),
        ("AREA", "pmos_core", "w=300n l=100n ad=1p", NETS),
        ("R1", "gate_resistor", "w=1u l=1u", "Y A"),
        ("X1", "BLANK", "", "A"),
        ("X2", "EMPTY", "", "A"),
    ];
    let schematic = chip.schematic("TOP", "Y A VSS", &parts)?;
    let reasons = [
        "\"HALF\": w=\"300.5n\" is no whole number of nanometres",
        "\"OFF\": ",
        "\"HUGE\": ",
        "\"THIN\": ",
        "\"UNSET\": w is not set, and the size of a layout is never a default",
        "\"AREA\": ad=\"1p\" is not what a generator draws",
        "\"R1\": device \"gate_resistor\" is a resistor, and only transistors can be generated; draw it by hand",
        "\"X1\": cell \"BLANK\" has no layout",
        "\"X2\": cell \"EMPTY\" has an empty layout",
    ];
    let all = refused(&mut chip, &request(schematic, MISSING));
    for reason in reasons {
        assert!(all.contains(reason), "{reason:?} is not in {all}");
    }
    assert!(!all.contains("GOOD"), "{all}");
    // Each by itself, and together with one that could be placed.
    for (name, reason) in ["HALF", "OFF", "HUGE", "THIN", "UNSET", "AREA", "R1", "X1", "X2"].into_iter().zip(reasons) {
        for names in [name.to_owned(), format!("GOOD {name}")] {
            let request = request(schematic, named(&chip, schematic, &names));
            assert_refused(&mut chip, &request, &["nothing was placed", reason]);
        }
    }
    // The one with an area can be placed if the layout need not show it, and the report says so.
    let ignoring = PlaceRequest { ignore: vec!["AD".into()], ..request(schematic, named(&chip, schematic, "AREA")) };
    let base = chip.base();
    let report = chip.session.preview_layouts(&ignoring, base)?;
    assert_eq!(report.placed[0].ignored, [("ad".to_owned(), "1p".to_owned())]);
    let sizes = PlaceRequest { ignore: vec!["w".into()], ..request(schematic, named(&chip, schematic, "GOOD")) };
    assert_refused(&mut chip, &sizes, &["\"w\" says how the transistor is drawn, so it cannot be ignored"]);
    Ok(())
}

#[test]
fn a_request_that_makes_no_sense_is_refused() -> TestResult {
    let (mut chip, schematic) = pair()?;
    let (m1, m2) = (chip.instance(schematic, "M1"), chip.instance(schematic, "M2"));
    let which = |instances: &[InstanceId], at, distance, replace| Which::Named { instances: instances.to_vec(), at, distance, replace };
    let here = Some(at(1000, 1000));
    for (which, expected) in [
        (which(&[], None, None, false), "no instance is named"),
        (which(&[m1, m2, m1], None, None, false), "instance \"M1\" is named twice"),
        (which(&[InstanceId(9_999)], None, None, false), "the schematic has no instance 9999"),
        (which(&[m1, m2], here, None, false), "a position is for one instance, and 2 are named"),
        (which(&[m1], here, None, true), "a cell that is replaced keeps its position"),
        (which(&[m1], here, Some(500), false), "a distance has no meaning"),
        (which(&[m1], Some(at(1000, 1001)), None, false), "the position (1000, 1001) is off the grid of 5 nm"),
        (which(&[m1], None, Some(100), false), "a distance of 100 nm is too small: rule \"active.space\" asks for 120 nm"),
        (Which::Missing { distance: Some(119) }, "a distance of 119 nm is too small: rule \"active.space\" asks for 120 nm"),
        (Which::Missing { distance: Some(-1) }, "a distance of -1 nm is too small"),
    ] {
        assert_refused(&mut chip, &request(schematic, which), &[expected]);
    }
    for corner in [i64::MIN + 3, i64::MAX - 2] {
        let far = request(schematic, placed_at(&chip, schematic, "M1", at(corner, corner)));
        assert!(refused(&mut chip, &far).contains("overflow"), "{corner}");
    }
    let base = chip.base();
    let missing = request(schematic, MISSING);
    let stale = chip.session.place_layouts(&missing, Revision(base.0 - 1), Origin::Person);
    assert!(matches!(stale, Err(Refusal::Conflict { .. })), "{stale:?}");
    let layout = chip.layout("ELSE", vec![], &[])?;
    assert!(refused(&mut chip, &request(layout, MISSING)).contains("schematic"));
    // Without its package, a project says how to open it.
    chip.session.save()?;
    let closed = Session::open(&chip.session.dir)?;
    let refusal = closed.preview_layouts(&missing, closed.database()?.revision()?).unwrap_err().to_string();
    assert!(refusal.contains("open the project with its installed PDK"), "{refusal}");

    // More space than the rules ask for is fine, and it is on the grid.
    let wide = chip.session.preview_layouts(&request(schematic, Which::Missing { distance: Some(1001) }), chip.base())?;
    assert_eq!((offsets(&wide), wide.distance), (vec![(170, 250), (1685, 320)], Some(1001)));
    Ok(())
}

#[test]
fn a_position_is_where_the_origin_of_the_cell_goes() -> TestResult {
    let (mut chip, schematic) = pair()?;
    let which = placed_at(&chip, schematic, "M1", at(1000, 1000));
    let report = place(&mut chip, schematic, which)?;
    assert_eq!((report.placed[0].bounds, report.distance), (rect(830, 750, 1270, 1670), None));
    let turned = Transform { offset: p(5000, 0), rotation: Rotation::R90, mirror_x: true };
    let which = placed_at(&chip, schematic, "M2", turned);
    let report = place(&mut chip, schematic, which)?;
    let cell = chip.session.database.find_cell(chip.session.database.libraries().last().ok_or("none")?.id, &report.placed[0].master.cell)?;
    let view = chip.session.database.find_view(cell, ViewKind::Layout)?.ok_or("no view")?;
    assert_eq!((report.placed[0].transform, report.placed[0].bounds), (turned, moved(&turned, chip.session.database.bounding_box(view)?)));
    let layout = report.layout.ok_or("no layout")?;
    assert_eq!(transistors(&chip, layout)?.len(), 2);
    Ok(())
}

/// A cell of the design is placed as it is, and one that is named like a device never is.
#[test]
fn blocks_are_placed_with_their_own_layout_and_devices_are_generated() -> TestResult {
    let (mut chip, _, _) = drawn_inverter()?;
    let parts = [("X1", "INV", "", "A Y VDD VSS"), ("M1", "nmos_core", "w=300n l=100n", "Y A VSS VSS"), ("X2", "INV", "", "Y A VDD VSS")];
    let schematic = chip.schematic("TOP", "A Y VDD VSS", &parts)?;
    // Somebody drew something in the cell of the device. It says nothing about the size of a transistor.
    let device = chip.session.database.view(schematic)?.instances.get(&chip.instance(schematic, "M1")).ok_or("no M1")?.master;
    let made = chip.run(vec![Command::AddView { cell: device, kind: ViewKind::Layout }])?;
    let [Created::View(view)] = made[..] else { return Err("no view".into()) };
    chip.run(vec![Command::AddShape { view, layer: ACTIVE, geometry: boxed(0, 0, 100, 100) }])?;

    let report = place(&mut chip, schematic, MISSING)?;
    let masters: Vec<_> = report.placed.iter().map(|placed| (placed.name.as_str(), &*placed.master.library, &placed.source)).collect();
    assert_eq!(masters, [("X1", LIBRARY, &CellFrom::DesignCell), ("M1", PACKAGE, &CellFrom::Generated), ("X2", LIBRARY, &CellFrom::DesignCell)]);
    assert_eq!((&*report.placed[0].master.cell, &report.placed[0].params, report.placed[0].pins.len()), ("INV", &None, 0));
    assert_eq!(report.placed[0].bounds.min, p(0, 0));
    let layout = report.layout.ok_or("no layout")?;
    assert_eq!(transistors(&chip, layout)?.len(), 5);
    let again = place(&mut chip, schematic, MISSING)?;
    assert_eq!(states(&again), ["X1", "M1", "X2"].map(|name| (name, &PresentState::Current)));

    // A cell of the design takes no parameters, so one that is set would be lost.
    let x1 = chip.instance(schematic, "X1");
    chip.run(vec![Command::SetParameter { view: schematic, instance: x1, name: "scale".into(), value: "2".into() }])?;
    let which = replaced(&chip, schematic, "X1 M1");
    let kept = place(&mut chip, schematic, which)?;
    assert_eq!((kept.changes.as_ref(), kept.present.len()), (None, 2));
    let placed = chip.session.database.placed_layout_of(layout, x1)?.ok_or("X1 is not placed")?;
    chip.run(vec![Command::RemoveInstance { view: layout, instance: placed }])?;
    let which = named(&chip, schematic, "X1");
    assert_refused(&mut chip, &request(schematic, which), &["\"X1\": it sets parameters, and a cell of the design takes none"]);
    Ok(())
}

/// What a package without a layout for one kind and without a tap for the other gives, as that of a real process does.
#[test]
fn a_package_that_describes_only_a_part_draws_that_part_and_says_the_rest() -> TestResult {
    let (mut chip, schematic) = pair()?;
    let technology: &mut Technology = chip.session.technology.as_mut().ok_or("no technology")?;
    let device = |technology: &mut Technology, name: &str| -> usize { technology.devices.iter().position(|device| device.name == name).unwrap() };
    let (nmos, pmos) = (device(technology, "nmos_core"), device(technology, "pmos_low_vt"));
    technology.devices[pmos].layout = None;
    let layout = technology.devices[nmos].layout.as_mut().ok_or("no layout")?;
    layout.bulk_tap = None;

    let hint = "without a bulk contact (--no-tap) it can be drawn";
    let without = "\"M2\": ";
    assert_refused(&mut chip, &request(schematic, MISSING), &["\"M1\": ", hint, without, "draw it by hand"]);
    let bare = PlaceRequest { bulk_contact: false, ..request(schematic, MISSING) };
    let refusal = refused(&mut chip, &bare);
    assert!(refusal.contains(without) && !refusal.contains("\"M1\"") && !refusal.contains(hint), "{refusal}");
    let base = chip.base();
    let alone = PlaceRequest { bulk_contact: false, ..request(schematic, named(&chip, schematic, "M1")) };
    let report = chip.session.place_layouts(&alone, base, Origin::Person)?;
    assert_eq!(report.placed[0].pins[3], PinMetal { terminal: "b".into(), islands: vec![] });
    // The missing contact does not hide the transistor, so the next call can tell that it is there.
    let refusal = refused(&mut chip, &bare);
    assert!(refusal.contains(without) && !refusal.contains("\"M1\""), "{refusal}");
    Ok(())
}

#[test]
fn a_cell_that_is_there_already_is_compared_with_what_is_asked_now() -> TestResult {
    let mut chip = Chip::new()?;
    let parts = [("M1", "nmos_core", "w=1u l=100n", NETS), ("M2", "nmos_core", "w=1u l=100n", NETS), ("M3", "nmos_core", "w=1u l=200n", NETS)];
    let schematic = chip.schematic("CELL", "Y A VSS", &parts)?;
    let layout = place(&mut chip, schematic, MISSING)?.layout.ok_or("no layout")?;
    let first = chip.session.database.placed_layout_of(layout, chip.instance(schematic, "M1"))?.ok_or("M1 is not placed")?;

    set(&mut chip, schematic, "M1", &[("w", "2u")])?;
    let revision = chip.base();
    let report = place(&mut chip, schematic, MISSING)?;
    let changed = |asked: &str, drawn: &str| PresentState::Changed { asked: asked.into(), drawn: drawn.into() };
    let wider = changed("1 channel of nmos_core 2000 x 100", "1 channel of nmos_core 1000 x 100");
    assert_eq!(states(&report), [("M1", &wider), ("M2", &PresentState::Current), ("M3", &PresentState::Current)]);
    assert!(report.needs_attention() && report.changes.is_none());
    assert_eq!(chip.base(), revision);
    set(&mut chip, schematic, "M1", &[("w", "30.5n")])?;
    let report = place(&mut chip, schematic, MISSING)?;
    assert!(matches!(&report.present[0].state, PresentState::Unknown { reason } if reason.contains("30.5n")), "{report:?}");
    assert!(report.needs_attention());
    // As large in all, and two transistors.
    set(&mut chip, schematic, "M1", &[("w", "500n"), ("m", "2")])?;
    let report = place(&mut chip, schematic, MISSING)?;
    assert_eq!(report.present[0].state, changed("2 channels of nmos_core 500 x 100", "1 channel of nmos_core 1000 x 100"));

    // Moved and turned, it is the same cell with the same record.
    set(&mut chip, schematic, "M1", &[("w", "1u"), ("m", "1")])?;
    let away = Transform { offset: p(-7003, 12), rotation: Rotation::R270, mirror_x: true };
    chip.run(vec![Command::MoveInstance { view: layout, instance: first, transform: away }])?;
    let report = place(&mut chip, schematic, MISSING)?;
    assert!(!report.needs_attention() && report.present[0].placed == first, "{report:?}");

    // An edit of the shared cell shows for all that use it: a wire keeps the transistor, and more gate does not.
    let master = chip.session.database.view(layout)?.instances.get(&first).ok_or("M1 is gone")?.master;
    let view = chip.session.database.find_view(master, ViewKind::Layout)?.ok_or("no view")?;
    chip.run(vec![Command::AddShape { view, layer: METAL1, geometry: boxed(0, 2000, 100, 2100) }])?;
    let report = place(&mut chip, schematic, MISSING)?;
    let same = PresentState::SameTransistors;
    assert_eq!(states(&report), [("M1", &same), ("M2", &same), ("M3", &PresentState::Current)]);
    assert!(!report.needs_attention());
    let second = report.present[1].placed;
    chip.run(vec![Command::AddShape { view, layer: GATE, geometry: boxed(100, -65, 110, 1165) }])?;
    let longer = changed("1 channel of nmos_core 1000 x 100", "1 channel of nmos_core 1000 x 110");
    let report = place(&mut chip, schematic, MISSING)?;
    assert_eq!(states(&report), [("M1", &longer), ("M2", &longer), ("M3", &PresentState::Current)]);

    // The right ones go where the others were, which has to be a place on the grid.
    let which = replaced(&chip, schematic, "M1 M2 M3");
    assert_refused(&mut chip, &request(schematic, which.clone()), &["the placed cell \"M1\" is off the grid of 5 nm; move it onto the grid first"]);
    let away = Transform { offset: p(-7000, 10), ..away };
    chip.run(vec![Command::MoveInstance { view: layout, instance: first, transform: away }])?;
    let report = place(&mut chip, schematic, which)?;
    // Nothing changes the edited cell, and both share the new one beside it.
    let edited = chip.session.database.cell(master)?.name.clone();
    let [one, two] = &report.placed[..] else { return Err("not two cells".into()) };
    assert_eq!((one.transform, one.replaced, two.replaced, report.distance), (away, Some(first), Some(second), None));
    assert_eq!(*one.master.cell, format!("{edited}_2"));
    assert_eq!((&one.source, &two.master), (&CellFrom::BesideEdited { edited: edited.clone() }, &one.master));
    assert_eq!(states(&report), [("M3", &PresentState::Current)]);
    assert_eq!(links(&chip, layout, schematic), [to("M1", "M1"), to("M2", "M2"), to("M3", "M3")]);
    let report = place(&mut chip, schematic, MISSING)?;
    assert!(report.present.iter().all(|present| present.state == PresentState::Current), "{report:?}");

    // The one beside it is found again by the next instance. With all names taken by edited cells, there is none for it.
    let which = named(&chip, schematic, "M1");
    chip.run(vec![Command::RemoveInstance { view: layout, instance: report.present[0].placed }])?;
    let report = chip.session.preview_layouts(&request(schematic, which.clone()), chip.base())?;
    assert_eq!(
        (&*report.placed[0].master.cell, &report.placed[0].source),
        (format!("{edited}_2").as_str(), &CellFrom::BesideEdited { edited: edited.clone() })
    );
    let home = chip.session.database.cell(master)?.library;
    let beside = chip.session.database.find_cell(home, &format!("{edited}_2"))?;
    let view = chip.session.database.find_view(beside, ViewKind::Layout)?.ok_or("no view")?;
    chip.run(vec![Command::AddShape { view, layer: METAL1, geometry: boxed(0, 3000, 100, 3100) }])?;
    chip.run((3..=99).map(|number| Command::CreateCell { library: home, name: format!("{edited}_{number}") }).collect())?;
    assert_refused(&mut chip, &request(schematic, which), &[&format!("cell {edited:?} and all of its copies up to {edited}_99 were edited")]);
    Ok(())
}

#[test]
fn only_a_cell_that_is_to_be_replaced_gives_way() -> TestResult {
    let (mut chip, schematic) = pair()?;
    chip.layout("HAND", vec![(METAL1, boxed(0, 0, 200, 200))], &[])?;
    let layout = chip.layout("INV", vec![], &[("HAND", "M1", at(4000, 0), None), ("HAND", "M2", at(9000, 0), None)])?;
    let master = |chip: &Chip, name: &str| {
        let placed = chip.session.database.view(layout).unwrap().instances.values().find(|placed| placed.name == name).unwrap();
        (placed.id, placed.master, placed.transform)
    };
    // They have the names, and nothing records why they are there. So they are not taken for the layout of the instances.
    let why = ["\"M1\": the layout has a cell of this name, and nothing records that it was placed for this instance", "\"M2\": the layout has"];
    assert_refused(&mut chip, &request(schematic, MISSING), &why);
    let (old, _, old_place) = master(&chip, "M1");
    let which = replaced(&chip, schematic, "M1");
    let report = place(&mut chip, schematic, which)?;
    assert_eq!((report.placed[0].transform, report.placed[0].replaced), (old_place, Some(old)));
    assert_eq!(links(&chip, layout, schematic), [to("M1", "M1"), ("M2".into(), None)]);
    assert!(chip.session.database.view(layout)?.instances.get(&old).is_none());
    chip.session.undo()?.ok_or("nothing to undo")?;
    assert_eq!(master(&chip, "M1").0, old);
    chip.session.redo()?.ok_or("nothing to redo")?;

    // The instance is drawn anew with the same name, so the record leads to one that is gone. It never leads to the new one.
    let (placed, ..) = master(&chip, "M1");
    take_away(&mut chip, schematic, "M1")?;
    assert_eq!(links(&chip, layout, schematic), [to("M1", "gone"), ("M2".into(), None)]);
    let placement = Placement { name: "M1".into(), transform: at(0, 0), touch: PinTouch::Refuse };
    let values = [("w".to_owned(), "300n".to_owned()), ("l".to_owned(), "100n".to_owned())];
    chip.session.add_device(schematic, "nmos_core", &values, placement, chip.base(), Origin::Person)?;
    assert_eq!(links(&chip, layout, schematic), [to("M1", "gone"), ("M2".into(), None)]);
    let which = named(&chip, schematic, "M1");
    assert_refused(
        &mut chip,
        &request(schematic, which),
        &["\"M1\": the layout has a cell of this name that was placed for an instance that is gone"],
    );
    let both = replaced(&chip, schematic, "M1 M2");
    let report = place(&mut chip, schematic, both)?;
    let last = report.placed.last().ok_or("nothing was placed")?;
    assert_eq!((last.name.as_str(), last.replaced, &last.source, report.gone.len()), ("M1", Some(placed), &CellFrom::Reused, 0));
    assert_eq!(links(&chip, layout, schematic), [to("M1", "M1"), to("M2", "M2")]);

    // The record of an instance that is gone is listed until somebody takes the cell away.
    take_away(&mut chip, schematic, "M2")?;
    let report = place(&mut chip, schematic, MISSING)?;
    assert_eq!((report.gone.as_slice(), report.needs_attention(), report.changes.is_some()), (&["M2".to_owned()][..], true, false));
    // Its transistor could be that of a new instance, and the refusal says which cell it is in.
    let placement = Placement { name: "M3".into(), transform: at(50_000, 0), touch: PinTouch::Refuse };
    let values = [("w".to_owned(), "300n".to_owned()), ("l".to_owned(), "150n".to_owned())];
    chip.session.add_device(schematic, "pmos_low_vt", &values, placement, chip.base(), Origin::Person)?;
    assert_refused(&mut chip, &request(schematic, MISSING), &["in the cell \"M2\", whose instance is gone from the schematic. Name the instances"]);
    Ok(())
}

#[test]
fn arrays_are_neither_placed_nor_replaced() -> TestResult {
    let (mut chip, schematic) = pair()?;
    chip.layout("ELSE", vec![(METAL1, boxed(0, 0, 200, 200))], &[])?;
    let array = ArraySpec { columns: 2, rows: 1, column_pitch: p(1000, 0), row_pitch: p(0, 0) };
    chip.layout("INV", vec![], &[("ELSE", "M1", at(0, 0), Some(array)), ("ELSE", "M2", at(5000, 0), None)])?;
    for which in [replaced(&chip, schematic, "M1"), named(&chip, schematic, "M1")] {
        assert_refused(&mut chip, &request(schematic, which), &["\"M1\": the layout has an array of this name, which is not replaced"]);
    }
    let master = chip.session.database.view(schematic)?.instances.get(&chip.instance(schematic, "M1")).ok_or("no M1")?.master;
    chip.run(vec![Command::PlaceArray { view: schematic, master, name: "M3".into(), transform: at(0, 90_000), array }])?;
    let which = named(&chip, schematic, "M3");
    assert_refused(&mut chip, &request(schematic, which), &["\"M3\": it is an array, and only single instances have a layout"]);
    Ok(())
}

/// A transistor that no record explains could be one of those that are missing, so nothing is placed twice.
#[test]
fn what_is_missing_is_only_known_if_every_drawn_transistor_belongs_to_an_instance() -> TestResult {
    let (mut chip, schematic) = pair()?;
    let layout = chip.layout("INV", vec![(METAL1, boxed(0, 0, 100, 100))], &[])?;
    let which = placed_at(&chip, schematic, "M2", at(10_000, 0));
    place(&mut chip, schematic, which)?;
    let undo = |chip: &mut Chip, count: usize| -> TestResult {
        for _ in 0..count {
            chip.session.undo()?.ok_or("nothing to undo")?;
        }
        Ok(())
    };
    let twice = "Name the instances to place, so that none gets a second layout";
    // Drawn by hand in the layout itself, in a cell that was not placed for an instance, and half in one that was.
    let drawn = |shapes: Shapes| shapes.into_iter().map(|(layer, geometry)| Command::AddShape { view: layout, layer, geometry }).collect::<Vec<_>>();
    chip.run(drawn(N.shapes()))?;
    let expected = ["the layout has a transistor \"nmos_core\" at (100, 0) to (200, 240) that is in no cell placed for an instance", twice];
    assert_refused(&mut chip, &request(schematic, MISSING), &expected);
    // Somebody who names the instance has looked.
    let which = named(&chip, schematic, "M1");
    assert_eq!(chip.session.preview_layouts(&request(schematic, which), chip.base())?.placed.len(), 1);
    undo(&mut chip, 1)?;

    chip.layout("HAND", N.shapes(), &[])?;
    let master = chip.cell("HAND")?;
    chip.run(vec![Command::PlaceInstance { view: layout, master, name: "HAND".into(), transform: at(0, 5000) }])?;
    assert_refused(&mut chip, &request(schematic, MISSING), &["at (100, 5000) to (200, 5240) that is in no cell placed", twice]);
    undo(&mut chip, 1)?;

    let m2 = chip.session.database.placed_layout_of(layout, chip.instance(schematic, "M2"))?.ok_or("M2 is not placed")?;
    let placed = chip.session.database.view(layout)?.instances.get(&m2).ok_or("M2 is gone")?.transform;
    let half = moved(&placed, rect(0, 100, 150, 200));
    chip.run(vec![Command::AddShape { view: layout, layer: GATE, geometry: Geometry::Rect(half) }])?;
    assert_refused(&mut chip, &request(schematic, MISSING), &["that is in no cell placed for an instance, or not wholly", twice]);
    undo(&mut chip, 1)?;

    // A channel that the extraction does not understand could be anything.
    let bare = N.shapes().into_iter().filter(|(layer, _)| *layer != NPLUS).collect();
    chip.run(drawn(bare))?;
    assert_refused(
        &mut chip,
        &request(schematic, MISSING),
        &["the layout may have a transistor at (100, 0) to (200, 240) that is not understood", twice],
    );
    undo(&mut chip, 1)?;

    let report = place(&mut chip, schematic, MISSING)?;
    assert_eq!((report.placed.len(), report.present.len()), (1, 1));
    Ok(())
}

#[test]
fn limits_are_checked_before_anything_is_placed() -> TestResult {
    let mut chip = Chip::new()?;
    let parts = [("M1", "nmos_core", "w=300n l=100n", NETS), ("M2", "nmos_core", "w=300n l=105n", NETS), ("M3", "nmos_core", "w=300n l=105n", NETS)];
    let schematic = chip.schematic("CELL", "Y A VSS", &parts)?;
    let plan = |which, limits| chip.session.plan_layouts(&request(schematic, which), chip.base(), limits).map(|(report, _)| report.placed.len());
    let few = PlacingLimits { placed: 2, ..ENOUGH };
    let refusal = plan(MISSING, few).unwrap_err().to_string();
    assert!(refusal.contains("3 instances are above the limit of 2 in one call"), "{refusal}");
    assert!(plan(named(&chip, schematic, "M1 M2 M3"), few).is_err());
    assert_eq!(plan(named(&chip, schematic, "M1 M2"), few), Ok(2));
    // Each different transistor has 18 shapes, and the third is like the second.
    let refusal = plan(MISSING, PlacingLimits { shapes: 35, ..ENOUGH }).unwrap_err().to_string();
    assert!(refusal.contains("the different transistors have 36 shapes or more, above the limit of 35 in one call"), "{refusal}");
    assert_eq!(plan(MISSING, PlacingLimits { shapes: 36, ..ENOUGH }), Ok(3));
    // Each placed cell has four pins of one piece in the report, and two of them share a cell.
    let refusal = plan(MISSING, PlacingLimits { islands: 11, ..ENOUGH }).unwrap_err().to_string();
    assert!(refusal.contains("the pins of the placed cells have 12 pieces of metal, above the limit of 11 in one call"), "{refusal}");
    assert_eq!(plan(MISSING, PlacingLimits { islands: 12, ..ENOUGH }), Ok(3));
    // A single transistor of more shapes than a generator makes is refused by the generator.
    set(&mut chip, schematic, "M1", &[("m", "4294967295")])?;
    let which = named(&chip, schematic, "M1");
    assert_refused(&mut chip, &request(schematic, which), &["\"M1\": "]);
    Ok(())
}

/// A cell that was placed without a bulk contact is what the instance asks for, and somebody can still want the contact.
#[test]
fn replacing_adds_or_leaves_out_the_bulk_contact() -> TestResult {
    let (mut chip, schematic) = pair()?;
    let to = at(4000, 2000);
    let which = placed_at(&chip, schematic, "M1", to);
    place_with(&mut chip, schematic, which, false)?;
    for bulk_contact in [true, false] {
        // Without being asked to replace it, the call leaves it alone.
        let which = named(&chip, schematic, "M1");
        let report = place_with(&mut chip, schematic, which, bulk_contact)?;
        assert_eq!((states(&report), report.placed.len()), (vec![("M1", &PresentState::Current)], 0));
        let which = replaced(&chip, schematic, "M1");
        let report = place_with(&mut chip, schematic, which.clone(), bulk_contact)?;
        let placed = &report.placed[0];
        assert_eq!((placed.transform, placed.params.as_ref().map(|params| params.bulk_contact)), (to, Some(bulk_contact)));
        assert_eq!(links(&chip, report.layout.ok_or("no layout")?, schematic), [("M1".to_owned(), Some("M1".to_owned()))]);
        // Now it is the right one.
        let report = place_with(&mut chip, schematic, which, bulk_contact)?;
        assert_eq!((states(&report), report.placed.len()), (vec![("M1", &PresentState::Current)], 0));
    }
    Ok(())
}

/// Both cells have a record, and the transistor where they cross is in neither of them.
#[test]
fn a_transistor_of_two_placed_cells_together_can_be_what_is_missing() -> TestResult {
    let mut chip = Chip::new()?;
    let (gate, rest): (Shapes, Shapes) = N.shapes().into_iter().partition(|(layer, _)| *layer == GATE);
    for (name, shapes) in [("GATE", gate), ("REST", rest)] {
        chip.schematic(name, "A", &[])?;
        chip.layout(name, shapes, &[])?;
    }
    let parts = [("X1", "GATE", "", "A"), ("X2", "REST", "", "A"), ("M1", "nmos_core", "w=240n l=100n", "A A A A")];
    let schematic = chip.schematic("TOP", "A", &parts)?;
    for name in ["X1", "X2"] {
        let which = placed_at(&chip, schematic, name, at(0, 0));
        place(&mut chip, schematic, which)?;
    }
    assert_eq!(transistors(&chip, chip.session.find_layout(LIBRARY, "TOP")?)?.len(), 1);
    assert_refused(&mut chip, &request(schematic, MISSING), &["in no cell placed for an instance, or not wholly"]);
    Ok(())
}

/// The cell of M1 is replaced by a wider one, and M2 is placed in the same call.
#[test]
fn a_row_begins_right_of_the_cells_that_replace_others() -> TestResult {
    let (mut chip, schematic) = pair()?;
    let which = named(&chip, schematic, "M1");
    let old = place(&mut chip, schematic, which)?.placed[0].bounds;
    set(&mut chip, schematic, "M1", &[("m", "3")])?;
    let which = replaced(&chip, schematic, "M1 M2");
    let report = place(&mut chip, schematic, which)?;
    let [new, next] = &report.placed[..] else { return Err("not two cells".into()) };
    assert!(new.replaced.is_some() && new.bounds.max.x > old.max.x + 120, "{old:?} {new:?}");
    assert_eq!((next.bounds.min.x, report.distance), (new.bounds.max.x + 120, Some(120)));
    Ok(())
}

/// The spacing of a cut is part of its via, and a rule between two layers counts for a cell that has only the second one.
#[test]
fn a_distance_comes_from_every_rule_that_names_a_layer() -> TestResult {
    let mut chip = Chip::new()?;
    chip.schematic("BLOCK", "A", &[])?;
    chip.layout("BLOCK", vec![(VIA1, boxed(0, 0, 20, 20)), (METAL2, boxed(0, 0, 200, 200))], &[])?;
    let schematic = chip.schematic("TOP", "A", &[("X1", "BLOCK", "", "A")])?;
    let distance = |chip: &Chip| -> Result<Option<i64>> { Ok(chip.session.preview_layouts(&request(schematic, MISSING), chip.base())?.distance) };
    let before = distance(&chip)?.ok_or("no row")?;
    let technology = chip.session.technology.as_mut().ok_or("no technology")?;
    let mut rule = technology.rules.first().ok_or("no rule")?.clone();
    let of_cut = before + 400;
    technology.vias.iter_mut().filter(|via| via.cut == VIA1).for_each(|via| via.cut_spacing = of_cut);
    assert_eq!(distance(&chip)?, Some(of_cut));
    rule.rule = DesignRule::MinSpacing { layer: NWELL, other: Some(METAL2), overlap: Permission::Forbidden, spacing: of_cut + 100 };
    chip.session.technology.as_mut().ok_or("no technology")?.rules.push(rule);
    assert_eq!(distance(&chip)?, Some(of_cut + 100));
    let small = Which::Missing { distance: Some(of_cut) };
    assert_refused(&mut chip, &request(schematic, small), &["is too small", &format!("asks for {} nm", of_cut + 100)]);
    Ok(())
}

/// Every shape is as it was generated, and the cell would still give M2 something that nobody asked for.
#[test]
fn a_shared_cell_with_a_net_or_a_placed_cell_in_it_is_an_edited_one() -> TestResult {
    for is_net in [true, false] {
        let mut chip = Chip::new()?;
        let parts = [("M1", "nmos_core", "w=300n l=100n", NETS), ("M2", "nmos_core", "w=300n l=100n", NETS)];
        let schematic = chip.schematic("CELL", "Y A VSS", &parts)?;
        chip.layout("LEAF", vec![(METAL2, boxed(0, 0, 200, 200))], &[])?;
        let which = named(&chip, schematic, "M1");
        let report = place(&mut chip, schematic, which)?;
        let first = chip.session.database.view(report.layout.ok_or("no layout")?)?.instances.values().next().ok_or("no cell")?.master;
        let view = chip.session.database.find_view(first, ViewKind::Layout)?.ok_or("no view")?;
        let leaf = chip.cell("LEAF")?;
        chip.run(vec![if is_net {
            Command::CreateNet { view, name: "extra".into() }
        } else {
            Command::PlaceInstance { view, master: leaf, name: "extra".into(), transform: at(0, 0) }
        }])?;
        let which = named(&chip, schematic, "M2");
        let report = place(&mut chip, schematic, which)?;
        assert!(matches!(report.placed[0].source, CellFrom::BesideEdited { .. }), "{is_net}: {:?}", report.placed[0]);
    }
    Ok(())
}

/// A library that nobody may change can still give the cell that it has.
#[test]
fn a_read_only_library_gets_no_new_cell() -> TestResult {
    let mut chip = Chip::new()?;
    let parts = [("M1", "nmos_core", "w=300n l=100n", NETS), ("M2", "nmos_core", "w=300n l=100n", NETS), ("M3", "nmos_core", "w=600n l=100n", NETS)];
    let schematic = chip.schematic("CELL", "Y A VSS", &parts)?;
    let which = named(&chip, schematic, "M1");
    place(&mut chip, schematic, which)?;
    let mut parts = chip.session.database.to_parts();
    parts.libraries.iter_mut().filter(|library| library.name == PACKAGE).for_each(|library| library.read_only = true);
    chip.session.database = Database::from_parts(parts)?;
    let which = named(&chip, schematic, "M2 M3");
    let expected = ["\"M3\": library \"example\" is read-only, so the cell of the transistor cannot be added"];
    assert_refused(&mut chip, &request(schematic, which), &expected);
    let which = named(&chip, schematic, "M2");
    assert_eq!(place(&mut chip, schematic, which)?.placed[0].source, CellFrom::Reused);
    Ok(())
}

/// Somebody can draw a circuit of that name. It is not the transistor of the package.
#[test]
fn a_cell_with_the_name_of_a_device_and_a_schematic_is_not_generated() -> TestResult {
    let (mut chip, schematic) = pair()?;
    let instance = chip.instance(schematic, "M1");
    let cell = chip.session.database.view(schematic)?.instances.get(&instance).ok_or("no M1")?.master;
    chip.run(vec![Command::AddView { cell, kind: ViewKind::Schematic }])?;
    let which = named(&chip, schematic, "M1");
    let expected = ["\"M1\": cell \"nmos_core\" has a schematic, so it is not the PDK device of that name"];
    assert_refused(&mut chip, &request(schematic, which), &expected);
    Ok(())
}

/// A design can have a cell for one device in two libraries, and both ask for the same transistor.
#[test]
fn two_libraries_with_a_cell_for_the_device_share_the_transistor() -> TestResult {
    let (mut chip, schematic) = pair()?;
    let mut parts = chip.session.database.to_parts();
    parts.libraries.iter_mut().filter(|library| library.name == PACKAGE).for_each(|library| library.name = "earlier".into());
    chip.session.database = Database::from_parts(parts)?;
    let placement = Placement { name: "M3".into(), transform: at(40_000, 0), touch: PinTouch::Refuse };
    let values = [("w", "300n"), ("l", "100n")].map(|(name, value)| (name.to_owned(), value.to_owned()));
    chip.session.add_device(schematic, "nmos_core", &values, placement, chip.base(), Origin::Person)?;
    let report = place(&mut chip, schematic, MISSING)?;
    let masters: Vec<_> = report.placed.iter().map(|placed| (placed.name.as_str(), &placed.master)).collect();
    assert_eq!((masters.len(), masters[0].1, masters[2].0), (3, masters[2].1, "M3"));
    Ok(())
}

/// Nothing says how large a cell without a layout is, so nothing says what is beside it.
#[test]
fn a_row_does_not_begin_beside_a_cell_of_unknown_size() -> TestResult {
    let (mut chip, schematic) = pair()?;
    chip.schematic("MACRO", "A", &[])?;
    let layout = chip.layout("INV", vec![], &[])?;
    let master = chip.cell("MACRO")?;
    chip.run(vec![Command::PlaceInstance { view: layout, master, name: "X1".into(), transform: at(0, 0) }])?;
    let which = named(&chip, schematic, "M1");
    let expected = ["no place beside the layout, because cell \"MACRO\" is placed but has no Layout view. Give each instance a position"];
    assert_refused(&mut chip, &request(schematic, which), &expected);
    let which = placed_at(&chip, schematic, "M1", at(4000, 0));
    assert_eq!(place(&mut chip, schematic, which)?.placed.len(), 1);
    // A cell that takes the place of another one has a position.
    set(&mut chip, schematic, "M1", &[("w", "600n")])?;
    let which = replaced(&chip, schematic, "M1");
    let report = place(&mut chip, schematic, which)?;
    assert_eq!((report.placed.len(), report.placed[0].transform, report.distance), (1, at(4000, 0), None));
    let which = replaced(&chip, schematic, "M1 M2");
    assert_refused(&mut chip, &request(schematic, which), &expected);
    Ok(())
}

/// Two blocks with active up to their edges, which is the worst that two cells can have at a gap.
#[test]
fn cells_of_a_row_are_as_close_as_the_rules_allow() -> TestResult {
    let mut chip = Chip::new()?;
    chip.schematic("BLOCK", "A", &[])?;
    chip.layout("BLOCK", vec![(ACTIVE, boxed(0, 0, 200, 200))], &[])?;
    let schematic = chip.schematic("TOP", "A", &[("X1", "BLOCK", "", "A"), ("X2", "BLOCK", "", "A")])?;
    let report = place(&mut chip, schematic, MISSING)?;
    let layout = report.layout.ok_or("no layout")?;
    assert_eq!((offsets(&report), report.distance), (vec![(0, 0), (320, 0)], Some(120)));
    let broken = |chip: &Chip| -> Result<Vec<String>> {
        Ok(chip.session.run_drc(layout)?.violations.iter().map(|violation| violation.rule_id.clone()).collect())
    };
    assert_eq!(broken(&chip)?, Vec::<String>::new());
    let second = chip.session.database.placed_layout_of(layout, report.placed[1].instance)?.ok_or("X2 is not placed")?;
    chip.run(vec![Command::MoveInstance { view: layout, instance: second, transform: at(315, 0) }])?;
    assert_eq!(broken(&chip)?, ["active.space"]);
    Ok(())
}

/// Nothing that leaves the project, and nothing that is computed from the drawing, knows of the records.
#[test]
fn exports_and_comparisons_are_the_same_without_the_records() -> TestResult {
    let (mut chip, schematic) = pair()?;
    let layout = place(&mut chip, schematic, MISSING)?.layout.ok_or("no layout")?;
    let layer_map: BTreeMap<_, _> = chip.session.technology()?.layers.iter().map(|layer| (layer.id, layer.gds)).collect();
    let exported = |chip: &Chip| chip.session.export_gds(LIBRARY, "INV", "INVERTER", layer_map.clone(), GdsLimits::Release6);
    let compared = |chip: &Chip| chip.probe(layout, schematic).map(|probe| format!("{:?}", probe.report()));
    let (bytes, lvs, drc) = (exported(&chip)?, compared(&chip)?, chip.session.run_drc(layout)?);
    unlink(&mut chip, layout)?;
    assert!(links(&chip, layout, schematic).iter().all(|(_, meant)| meant.is_none()));
    assert_eq!((exported(&chip)?, chip.session.run_drc(layout)?), (bytes, drc));
    assert_eq!(compared(&chip)?, lvs);
    Ok(())
}

/// Take every record of a layout away, as another program could in the files.
fn unlink(chip: &mut Chip, layout: ViewId) -> Result<()> {
    let mut parts = chip.session.database.to_parts();
    for view in parts.views.iter_mut().filter(|view| view.id == layout) {
        let ids: Vec<InstanceId> = view.instances.values().map(|instance| instance.id).collect();
        for id in ids {
            if let Some(instance) = view.instances.get_mut(&id) {
                instance.placed_for = None;
            }
        }
    }
    chip.session.database = Database::from_parts(parts)?;
    Ok(())
}
