use siliconcraft_database::{Geometry, PortDirection};
use siliconcraft_geometry::{Rect, Transform};
use siliconcraft_pdk::LayerId;

use super::*;
use crate::testing::{Bench, InOut, Input, MOS, Output, at, mos, p, refusal, wire};
use crate::{Item, erc, generate_symbol, nets, to_netlist};

mod model;

const WHAT: &str = "schematic::check_edit";

/// Makes the change if `check_edit` accepts it.
fn change(bench: &mut Bench, view: ViewId, asked: Asked<'_>, make: impl FnOnce(&mut Bench) -> Result<()>) -> Result<()> {
    let mut after = bench.clone();
    make(&mut after)?;
    check_edit(&bench.db, &after.db, view, asked)?;
    *bench = after;
    Ok(())
}

/// Draws the first route that is accepted, with its dots, or gives the refusal of each.
fn draw(bench: &mut Bench, view: ViewId, from: (i64, i64), to: (i64, i64)) -> std::result::Result<Vec<Wire>, Vec<String>> {
    let (from, to) = (p(from.0, from.1), p(to.0, to.1));
    let mut refusals = Vec::new();
    for route in wire_routes(&bench.db, view, from, to).map_err(|refusal| vec![refusal.to_string()])? {
        let drawn = change(bench, view, Asked::Wire { from, to }, |after| {
            for &wire in &route {
                after.add(view, Item::Wire(wire))?;
            }
            for at in missing_dots(&after.db, view, &route)? {
                after.dot(view, at.x, at.y)?;
            }
            Ok(())
        });
        match drawn {
            Ok(()) => return Ok(route),
            Err(_) => refusals.push(refusal(drawn, WHAT)),
        }
    }
    Err(refusals)
}

fn place(bench: &mut Bench, view: ViewId, cell: CellId, name: &str, x: i64, y: i64, connect: bool) -> Result<InstanceId> {
    let mut placed = InstanceId(0);
    let mut after = bench.clone();
    after.place(view, cell, name, x, y).map(|id| placed = id)?;
    check_edit(&bench.db, &after.db, view, if connect { Asked::Pins(placed) } else { Asked::Nothing })?;
    *bench = after;
    Ok(placed)
}

fn label(bench: &mut Bench, view: ViewId, name: &str, x: i64, y: i64) -> Result<()> {
    change(bench, view, Asked::Label { at: p(x, y), name }, |after| after.label(view, name, x, y).map(drop))
}

/// The labels and ports as `name: pins`, for each net that has a pin, sorted.
fn pin_nets(bench: &Bench, view: ViewId) -> Result<Vec<String>> {
    let found = nets(&bench.db, view)?;
    let instances = &bench.db.view(view)?.instances;
    let mut lines: Vec<String> = found
        .nets
        .iter()
        .filter(|net| !net.pins.is_empty())
        .map(|net| {
            net.pins.iter().map(|pin| format!("{}.{}", instances.get(&pin.pin.instance).unwrap().name, pin.pin.pin)).collect::<Vec<_>>().join(" ")
        })
        .collect();
    lines.sort_unstable();
    Ok(lines)
}

/// A schematic `top` with the transistor MN at the origin: d (0, 200), g (-200, 0), s (0, -200) and
/// b (200, 0).
fn transistor() -> Result<(Bench, ViewId, CellId, InstanceId)> {
    let mut bench = Bench::new()?;
    let nch = bench.device("nch", &MOS)?;
    let (_, view) = bench.schematic("top")?;
    let instance = bench.place(view, nch, "MN", 0, 0)?;
    Ok((bench, view, nch, instance))
}

type End = (i64, i64);

/// A schematic with only these wires.
fn sheet(wires: &[(End, End)]) -> Result<(Bench, ViewId, Vec<ShapeId>)> {
    let mut bench = Bench::new()?;
    let (_, view) = bench.schematic("top")?;
    let ids = wires.iter().map(|&(from, to)| bench.wire(view, from, to)).collect::<Result<_>>()?;
    Ok((bench, view, ids))
}

#[test]
fn a_wire_takes_the_bend_that_touches_nothing_else() -> Result<()> {
    let (mut bench, view, ..) = transistor()?;
    // The first bend is at (200, 0), which is pin b.
    let expected = [wire((200, 400), (-200, 400)), wire((-200, 400), (-200, 0))];
    assert_eq!(draw(&mut bench, view, (-200, 0), (200, 400)), Ok(expected.to_vec()));
    assert_eq!(pin_nets(&bench, view)?, ["MN.b", "MN.d", "MN.g", "MN.s"]);
    // The other bend is still free, and would close a loop.
    for (from, to) in [((-200, 0), (200, 400)), ((200, 400), (-200, 0)), ((-200, 400), (-200, 0)), ((0, 400), (-200, 100))] {
        let refused = draw(&mut bench, view, from, to).unwrap_err().concat();
        assert!(refused.contains("already have wires between them"), "{refused}");
    }
    assert_eq!(bench.db.view(view)?.shapes.len(), 2);
    Ok(())
}

#[test]
fn a_wire_with_no_free_bend_is_refused_with_what_is_in_the_way_of_each() -> Result<()> {
    let (mut bench, view, ..) = transistor()?;
    let before = bench.db.clone();
    let refused = draw(&mut bench, view, (-200, 0), (200, 200)).unwrap_err();
    assert_eq!(refused.len(), 2);
    assert_eq!(
        refused[0],
        "the new wire from (-200, 0) to (200, 0), the new wire from (200, 0) to (200, 200) \
         would be connected to pin \"b\" of instance \"MN\" at (200, 0), which was not asked for"
    );
    assert!(refused[1].contains("connected to pin \"d\" of instance \"MN\" at (0, 200)"), "{}", refused[1]);
    assert_eq!(bench.db, before);
    // Two wires through a free point go around.
    assert!(draw(&mut bench, view, (-200, 0), (-200, 400)).is_ok());
    assert!(draw(&mut bench, view, (-200, 400), (200, 200)).is_ok());
    assert_eq!(pin_nets(&bench, view)?, ["MN.b", "MN.d", "MN.g", "MN.s"]);
    Ok(())
}

/// A check for merged nets alone would accept this one: only the net of `d` is in it.
#[test]
fn a_wire_with_two_free_ends_does_not_connect_the_pin_it_runs_over() -> Result<()> {
    let (mut bench, view, ..) = transistor()?;
    let refused = draw(&mut bench, view, (-100, 200), (100, 200)).unwrap_err().concat();
    let expected =
        "the new wire from (-100, 200) to (100, 200) would be connected to pin \"d\" of instance \"MN\" at (0, 200), which was not asked for";
    assert_eq!(refused, expected);
    assert!(draw(&mut bench, view, (-100, 200), (0, 200)).is_ok(), "an end on the pin asks for it");
    Ok(())
}

#[test]
fn a_wire_does_not_run_along_another() -> Result<()> {
    let (mut bench, view, ids) = sheet(&[((0, 0), (100, 0))])?;
    for (from, to) in [((50, 0), (150, 0)), ((-50, 0), (150, 0)), ((-50, 0), (1, 0))] {
        let refused = draw(&mut bench, view, from, to).unwrap_err().concat();
        assert!(refused.contains(&format!("would run along wire {} from (0, 0) to (100, 0)", ids[0].0)), "{refused}");
    }
    assert!(draw(&mut bench, view, (20, 0), (80, 0)).unwrap_err().concat().contains("already have wires"));
    assert!(draw(&mut bench, view, (100, 0), (150, 0)).is_ok());
    // On a line of many wires, the one in the way may start long before or after.
    let (mut bench, view, ids) = sheet(&[((0, 0), (0, 100)), ((0, 10), (0, 20)), ((0, 200), (0, 300))])?;
    for (from, to, other) in [((0, 90), (0, 150), 0), ((0, 150), (0, 201), 2)] {
        let refused = draw(&mut bench, view, from, to).unwrap_err().concat();
        assert!(refused.contains(&format!("along wire {} ", ids[other].0)), "{refused}");
    }
    assert!(draw(&mut bench, view, (0, 100), (0, 200)).is_ok(), "the old overlap blocks nothing");
    Ok(())
}

/// All four ways out of a crossing are taken by the two wires.
#[test]
fn a_wire_cannot_end_where_two_nets_cross() -> Result<()> {
    let (mut bench, view, ids) = sheet(&[((-100, 0), (100, 0)), ((0, -100), (0, 100))])?;
    for to in [(300, 300), (-300, 300), (300, -300), (-300, -300)] {
        let refused = draw(&mut bench, view, (0, 0), to).unwrap_err();
        assert_eq!(refused.len(), 2);
        for (reason, id) in refused.iter().zip(&ids) {
            assert!(reason.contains(&format!("would run along wire {} ", id.0)), "{reason}");
        }
    }
    change(&mut bench, view, Asked::Junction(p(0, 0)), |after| after.dot(view, 0, 0).map(drop))?;
    assert_eq!(nets(&bench.db, view)?.nets.len(), 1);
    assert!(draw(&mut bench, view, (100, 0), (300, 300)).is_ok());
    Ok(())
}

/// A pin on the crossing, whether it is asked for or not.
#[test]
fn a_pin_cannot_join_two_nets_that_cross() -> Result<()> {
    let (mut bench, view, _) = sheet(&[((-100, 0), (100, 0)), ((0, -100), (0, 100))])?;
    let one = bench.device("one", &[("p", (0, 0), InOut)])?;
    let connect = refusal(place(&mut bench, view, one, "I1", 0, 0, true), WHAT);
    assert!(connect.starts_with("pin \"p\" of instance \"I1\" at (0, 0) would join two wires that cross there"), "{connect}");
    assert!(refusal(place(&mut bench, view, one, "I1", 0, 0, false), WHAT).contains("which was not asked for"));
    bench.dot(view, 0, 0)?;
    place(&mut bench, view, one, "I1", 0, 0, true)?;
    Ok(())
}

#[test]
fn a_wire_cannot_take_the_meaning_from_a_label() -> Result<()> {
    // The label is on one wire, until another crosses exactly there.
    let (mut bench, view, _) = sheet(&[((0, 0), (400, 0))])?;
    let id = bench.label(view, "n", 200, 0)?;
    let refused = draw(&mut bench, view, (200, -200), (200, 200)).unwrap_err().concat();
    assert!(refused.contains("two unconnected wires cross") && refused.contains(&format!("label {} \"n\" at (200, 0)", id.0)), "{refused}");
    assert!(draw(&mut bench, view, (100, -200), (100, 200)).is_ok());
    Ok(())
}

#[test]
fn a_loose_label_joins_a_wire_that_ends_on_it_only() -> Result<()> {
    let (mut bench, view, _) = sheet(&[((0, 100), (50, 100))])?;
    let id = bench.label(view, "n", 200, 0)?;
    bench.label(view, "n", 0, 100)?;
    let other = bench.label(view, "m", 200, 50)?;
    let refused = draw(&mut bench, view, (0, 0), (400, 0)).unwrap_err().concat();
    assert!(refused.contains(&format!("connected to label {} \"n\" at (200, 0)", id.0)), "{refused}");
    // An end on it asks for the net with its name.
    assert!(draw(&mut bench, view, (0, 0), (200, 0)).is_ok());
    let found = nets(&bench.db, view)?;
    assert_eq!((found.nets.len(), found.loose.len()), (1, 1));
    // Going on from there runs over the other loose label, which names another net.
    let refused = draw(&mut bench, view, (200, 0), (200, 100)).unwrap_err().concat();
    assert!(refused.contains(&format!("label {} \"m\" at (200, 50)", other.0)), "{refused}");
    Ok(())
}

#[test]
fn pins_that_are_one_net_by_name_can_be_wired() -> Result<()> {
    let (mut bench, view, ..) = transistor()?;
    label(&mut bench, view, "VSS", 0, -200)?;
    label(&mut bench, view, "VSS", 200, 0)?;
    assert_eq!(draw(&mut bench, view, (0, -200), (200, 0)), Ok(vec![wire((0, -200), (200, -200)), wire((200, -200), (200, 0))]));
    assert_eq!(pin_nets(&bench, view)?, ["MN.d", "MN.g", "MN.s MN.b"]);
    assert!(draw(&mut bench, view, (0, -200), (200, 0)).is_err());
    Ok(())
}

#[test]
fn an_edit_cannot_leave_a_fault_that_stops_the_netlist() -> Result<()> {
    let (mut bench, view, nch, _) = transistor()?;
    label(&mut bench, view, "VDD", 0, 200)?;
    label(&mut bench, view, "VSS", 0, -200)?;
    let refused = draw(&mut bench, view, (0, 200), (0, -200)).unwrap_err();
    assert!(refused[0].starts_with("one net has the names [\"VDD\", \"VSS\"]: label "), "{}", refused[0]);
    let reason = |result| refusal(result, WHAT);
    assert!(reason(label(&mut bench, view, "vdd", 200, 0)).contains("differ only in case"));
    assert!(reason(label(&mut bench, view, "VSS", 0, 200)).contains("one net has the names"));
    assert!(reason(label(&mut bench, view, "Gnd", 200, 0)).contains("as the ground of every cell"));
    assert!(reason(label(&mut bench, view, "n", 7, 7)).starts_with("the label is not on a wire or a pin: the new label \"n\" at (7, 7)"));
    let port = change(&mut bench, view, Asked::Label { at: p(200, 0), name: "GND" }, |after| {
        after.port(view, "GND", InOut)?;
        after.label(view, "GND", 200, 0).map(drop)
    });
    assert!(reason(port).contains("as the ground of every cell"));
    let twin = reason(place(&mut bench, view, nch, "mn", 1000, 0, false).map(drop));
    assert!(twin.contains("instance \"MN\", instance \"mn\"") && twin.contains("differ only in case"), "{twin}");
    let dot = reason(change(&mut bench, view, Asked::Junction(p(0, 200)), |after| after.dot(view, 0, 200).map(drop)));
    assert!(dot.contains("the junction dot joins nothing"), "{dot}");
    // Other violations are for ERC to report: all of these pins are open.
    assert!(!erc(&bench.db, view)?.violations.is_empty());
    Ok(())
}

#[test]
fn a_fault_that_was_there_before_blocks_nothing_else() -> Result<()> {
    let (mut bench, view, ..) = transistor()?;
    let loose = bench.label(view, "far", 900, 900)?;
    for (name, x, y) in [("X", 0, 200), ("Y", 0, 200), ("gnd", 200, 0)] {
        bench.label(view, name, x, y)?;
    }
    // The net with two names can be drawn on, and so can the one named as ground.
    assert!(draw(&mut bench, view, (0, 200), (0, 400)).is_ok());
    assert!(draw(&mut bench, view, (200, 0), (300, 0)).is_ok());
    assert!(draw(&mut bench, view, (-200, 0), (-400, 0)).is_ok());
    let third = refusal(label(&mut bench, view, "Z", 0, 400), WHAT);
    assert!(third.contains("one net has the names [\"X\", \"Y\", \"Z\"]"), "{third}");
    assert!(refusal(label(&mut bench, view, "gnd", 300, 0), WHAT).contains("ground of every cell"));
    // A net can have any number of labels, and the first of them are enough to find it.
    for x in 0..6 {
        bench.label(view, "g", -200 - x, 0)?;
    }
    let many = refusal(label(&mut bench, view, "h", -400, 0), WHAT);
    assert!(many.ends_with(" and 2 more; a netlist cannot be made of that") && many.matches("\"g\" at (").count() == 5, "{many}");
    // The loose label is a fault that a wire can mend.
    assert!(draw(&mut bench, view, (900, 900), (0, -200)).is_ok());
    assert!(!nets(&bench.db, view)?.loose.iter().any(|found| found.shape == loose));
    Ok(())
}

/// ERC names a net after its lowest label, or else after its port. The first label on the net of a port
/// changes that, and the two names are the same fault as before.
#[test]
fn names_that_differ_in_case_are_the_same_fault_by_whatever_object() -> Result<()> {
    let (mut bench, view, nch, _) = transistor()?;
    bench.port(view, "vdd", InOut)?;
    bench.port(view, "VDD", InOut)?;
    label(&mut bench, view, "VDD", 0, 200)?;
    label(&mut bench, view, "vdd", 0, -200)?;
    assert!(refusal(label(&mut bench, view, "Vdd", 200, 0), WHAT).contains("differ only in case"), "a third spelling is new");
    bench.place(view, nch, "m1", 1000, 0)?;
    bench.place(view, nch, "M1", 2000, 0)?;
    assert!(draw(&mut bench, view, (-200, 0), (-300, 0)).is_ok());
    Ok(())
}

#[test]
fn a_repeated_label_or_dot_is_refused() -> Result<()> {
    let (mut bench, view, _) = sheet(&[((0, 0), (100, 0)), ((50, 0), (50, 50))])?;
    label(&mut bench, view, "n", 100, 0)?;
    let first = bench.db.view(view)?.shapes.keys().last().copied().unwrap();
    assert_eq!(refusal(label(&mut bench, view, "n", 100, 0), WHAT), format!("label {} \"n\" at (100, 0) is already there", first.0));
    label(&mut bench, view, "n", 0, 0)?;
    let mut dot = || change(&mut bench, view, Asked::Junction(p(50, 0)), |after| after.dot(view, 50, 0).map(drop));
    dot()?;
    assert!(refusal(dot(), WHAT).ends_with("at (50, 0) is already there"));
    Ok(())
}

/// The outline of a wire reaches 5 to each side of it.
#[test]
fn a_drawing_stays_within_the_coordinate_range() -> Result<()> {
    let columns = [(i64::MAX - 5, true), (i64::MAX - 4, false), (i64::MIN + 5, true), (i64::MIN + 4, false)];
    for (x, fits) in columns {
        let (mut bench, view, _) = sheet(&[])?;
        for (from, to) in [((x, -50), (x, 50)), ((-50, x), (50, x))] {
            let drawn = draw(&mut bench, view, from, to);
            assert_eq!(drawn.is_ok(), fits, "{x}: {drawn:?}");
            if let Err(refused) = drawn {
                assert_eq!(refused, ["the drawing would reach outside the coordinate range"]);
            }
        }
    }
    // From one end of the range to the other.
    let (mut bench, view, _) = sheet(&[])?;
    assert!(draw(&mut bench, view, (i64::MIN + 5, i64::MIN + 5), (i64::MAX - 5, i64::MAX - 5)).is_ok());

    let (mut bench, view, nch, _) = transistor()?;
    // The pin at x + 200 fits and the body of a symbol does not reach further, but the lead is drawn 5 wider.
    let symbol = bench.db.find_view(nch, ViewKind::Symbol)?.unwrap();
    bench.add(symbol, Item::Graphic(Geometry::Path(wire((100, 0), (200, 0)).path())))?;
    let reason = refusal(place(&mut bench, view, nch, "M1", i64::MAX - 200, 0, false).map(drop), WHAT);
    assert_eq!(reason, "the drawing would reach outside the coordinate range");
    place(&mut bench, view, nch, "M1", i64::MAX - 205, 0, false)?;
    let reason = refusal(place(&mut bench, view, nch, "M2", i64::MAX - 199, 1000, false).map(drop), WHAT);
    assert_eq!(reason, "pin \"b\" of instance \"M2\" would be outside the coordinate range");
    // Nor can a symbol get that lead when an instance of it is there.
    let (mut bench, view, nch, _) = transistor()?;
    bench.place(view, nch, "M1", i64::MAX - 200, 0)?;
    let mut after = bench.clone();
    after.add(symbol, Item::Graphic(Geometry::Path(wire((100, 0), (200, 0)).path())))?;
    let reason = refusal(check_symbol_edit(&bench.db, &after.db, nch), "schematic::check_symbol_edit");
    assert!(reason.contains("cell \"top\" places it") && reason.ends_with("the drawing would reach outside the coordinate range"), "{reason}");
    check_symbol_edit(&after.db, &after.db, nch)?;

    // A drawing that has no bounds already can be repaired step by step.
    let (mut bench, view, _) = sheet(&[((i64::MAX, 0), (i64::MAX, 10))])?;
    assert!(draw(&mut bench, view, (0, 0), (100, 0)).is_ok());
    Ok(())
}

#[test]
fn a_wire_gets_the_dots_that_show_what_it_joins() -> Result<()> {
    let dots = |bench: &Bench| -> Result<Vec<Point>> {
        let shapes = bench.db.view(view_of(bench)?)?.shapes.values();
        Ok(shapes.filter_map(|shape| if let Geometry::Rect(at) = shape.geometry { Some(at.min) } else { None }).collect())
    };
    fn view_of(bench: &Bench) -> Result<ViewId> {
        let top = bench.db.find_cell(bench.library, "top")?;
        Ok(bench.db.find_view(top, ViewKind::Schematic)?.unwrap())
    }
    let (mut bench, view, _) = sheet(&[((0, 200), (0, 400))])?;
    assert!(draw(&mut bench, view, (0, 300), (400, 300)).is_ok());
    assert_eq!(dots(&bench)?, [p(0, 300)]);
    // The fourth arm needs no second dot, and an end on a corner needs none.
    assert!(draw(&mut bench, view, (0, 300), (-400, 300)).is_ok());
    assert!(draw(&mut bench, view, (400, 300), (400, 500)).is_ok());
    assert_eq!(dots(&bench)?, [p(0, 300)]);
    assert!(!erc(&bench.db, view)?.violations.iter().any(|found| found.rule == ErcRule::JoinedCrossing));

    // Four arms at once: a wire over the end of another that is on the same net.
    let (mut bench, view, _) = sheet(&[((0, 0), (0, 100)), ((0, 100), (100, 100)), ((100, 100), (100, 0)), ((0, 0), (0, -100))])?;
    assert!(draw(&mut bench, view, (100, 0), (-100, 0)).is_ok());
    assert_eq!(dots(&bench)?, [p(0, 0)]);
    let with = nets(&bench.db, view)?.nets;
    let id = *bench.db.view(view)?.shapes.keys().last().unwrap();
    bench.db.remove_shape(view, id)?;
    let without = nets(&bench.db, view)?.nets;
    let wires =
        |nets: &[SchematicNet]| nets.iter().map(|net| net.shapes.iter().filter(|&&shape| shape != id).copied().collect()).collect::<Vec<Vec<_>>>();
    assert_eq!(wires(&with), wires(&without), "a dot shows a connection and makes none");
    // A dot that some other wire lacks is not this edit's to add.
    assert!(missing_dots(&bench.db, view, &[wire((100, 0), (100, 50))])?.is_empty());
    assert_eq!(missing_dots(&bench.db, view, &[wire((0, 0), (0, 50))])?, [p(0, 0)]);
    Ok(())
}

#[test]
fn a_part_touches_another_only_when_asked() -> Result<()> {
    let (mut bench, view, nch, _) = transistor()?;
    // The gate of the second one is at (200, 0).
    let reason = refusal(place(&mut bench, view, nch, "M2", 400, 0, false).map(drop), WHAT);
    let expected = "pin \"g\" of instance \"M2\" at (200, 0) would be connected to pin \"b\" of instance \"MN\" at (200, 0), which was not asked for";
    assert_eq!(reason, expected);
    let second = place(&mut bench, view, nch, "M2", 400, 0, true)?;
    assert_eq!(pin_nets(&bench, view)?, ["M2.b", "M2.d", "M2.s", "MN.b M2.g", "MN.d", "MN.g", "MN.s"]);
    let move_to =
        |bench: &mut Bench, x: i64, y: i64, asked| change(bench, view, asked, |after| after.db.move_instance(view, second, at(x, y)).map(drop));
    // Coming off a net needs no permission, and going back does.
    move_to(&mut bench, 1000, 0, Asked::Nothing)?;
    let reason = refusal(move_to(&mut bench, 400, 0, Asked::Nothing), WHAT);
    assert_eq!(reason, expected);
    move_to(&mut bench, 400, 0, Asked::Pins(second))?;
    assert_eq!(pin_nets(&bench, view)?.len(), 7);
    Ok(())
}

/// A pin may land on another place of the net it is on, and on nothing else.
#[test]
fn a_moved_pin_may_stay_on_its_own_net() -> Result<()> {
    let (mut bench, view, _, instance) = transistor()?;
    bench.wire(view, (-200, 0), (-400, 0))?;
    let turned = |bench: &mut Bench, transform: Transform, asked| {
        change(bench, view, asked, |after| after.db.move_instance(view, instance, transform).map(drop))
    };
    turned(&mut bench, at(-100, 0), Asked::Nothing)?;
    assert_eq!(nets(&bench.db, view)?.nets.len(), 4, "g is still on its wire");
    // Turned over, b is where g was.
    let over = Transform { rotation: siliconcraft_geometry::Rotation::R180, ..at(-100, 0) };
    let reason = refusal(turned(&mut bench, over, Asked::Nothing), WHAT);
    assert!(reason.starts_with("pin \"b\" of instance \"MN\" at (-300, 0) would be connected to "), "{reason}");
    turned(&mut bench, over, Asked::Pins(instance))?;
    Ok(())
}

#[test]
fn a_move_reports_the_dots_and_labels_that_it_leaves_behind() -> Result<()> {
    let (mut bench, view, _, instance) = transistor()?;
    bench.wire(view, (0, 200), (0, 400))?;
    let dot = bench.dot(view, 0, 200)?;
    let (on_pin, on_wire) = (bench.label(view, "A", -200, 0)?, bench.label(view, "Y", 0, 400)?);
    let (loose_dot, loose_label) = (bench.dot(view, 0, 300)?, bench.label(view, "Q", 5, 5)?);
    let mut after = bench.clone();
    after.db.move_instance(view, instance, at(1000, 0))?;
    after.label(view, "new", 6, 6)?;
    assert_eq!(loosened(&bench.db, &after.db, view)?, Loosened { dots: vec![dot], labels: vec![on_pin] });
    assert_eq!(loosened(&bench.db, &bench.db, view)?, Loosened::default());
    after.db.remove_shape(view, on_wire)?;
    after.db.remove_shape(view, loose_dot)?;
    after.db.remove_shape(view, loose_label)?;
    assert_eq!(loosened(&bench.db, &after.db, view)?.labels, [on_pin]);
    let kept = refusal(change(&mut bench, view, Asked::Nothing, |after| after.db.move_instance(view, instance, at(1000, 0)).map(drop)), WHAT);
    assert!(kept.contains(&format!("label {} \"A\"", on_pin.0)), "{kept}");
    Ok(())
}

#[test]
fn a_name_needs_a_label_unless_the_net_has_one() -> Result<()> {
    let (mut bench, view, _) = sheet(&[((0, 0), (100, 0)), ((50, -50), (50, 50)), ((0, 200), (100, 200))])?;
    bench.label(view, "n", 100, 0)?;
    bench.label(view, "m", 7, 7)?;
    let needs = |bench: &Bench, x, y, name| needs_label(&bench.db, view, p(x, y), name);
    assert!(!needs(&bench, 0, 0, "n")?);
    for (x, y, name) in [(0, 0, "m"), (0, 200, "n"), (50, 50, "n"), (50, 0, "n"), (7, 7, "m"), (8, 8, "n")] {
        assert!(needs(&bench, x, y, name)?, "{name} at ({x}, {y})");
    }
    // The net has the name, but its label is on nothing here.
    bench.label(view, "n", 9, 9)?;
    assert!(needs(&bench, 9, 9, "n")?);
    // A net is one, however it hangs together.
    bench.label(view, "n", 0, 200)?;
    assert!(!needs(&bench, 100, 200, "n")?);
    bench.dot(view, 50, 0)?;
    assert!(!needs(&bench, 50, 0, "n")?);
    Ok(())
}

#[test]
fn an_anchor_is_a_point_or_a_pin_that_exists() -> Result<()> {
    const WHAT: &str = "schematic::Anchor::resolve";
    let (mut bench, view, nch, instance) = transistor()?;
    let pin = |instance, name: &str| Anchor::Pin(PinRef { instance, pin: name.into() });
    assert_eq!(Anchor::At(p(3, 4)).resolve(&bench.db, view)?, p(3, 4));
    assert_eq!(pin(instance, "g").resolve(&bench.db, view)?, p(-200, 0));
    let turned = Transform { mirror_x: true, rotation: siliconcraft_geometry::Rotation::R90, offset: p(1000, 0) };
    let turned = bench.db.place_instance(view, nch, "M2", turned)?;
    // d (0, 200) is mirrored to (0, -200), then turned to (200, 0).
    assert_eq!(pin(turned, "d").resolve(&bench.db, view)?, p(1200, 0));
    let refused = |anchor: Anchor, bench: &Bench| refusal(anchor.resolve(&bench.db, view), WHAT);
    assert_eq!(refused(pin(instance, "G"), &bench), "instance \"MN\": it has no pin \"G\", only [\"d\", \"g\", \"s\", \"b\"]");
    assert!(refused(pin(InstanceId(999), "g"), &bench).contains("has no InstanceId(999)"));
    let names: Vec<String> = (0..25).map(|index| format!("p{index}")).collect();
    let wide: Vec<_> = names.iter().zip(0..).map(|(name, x)| (name.as_str(), (x, 0), InOut)).collect();
    let wide = bench.device("wide", &wide)?;
    let wide = bench.place(view, wide, "X1", 5000, 0)?;
    let reason = refused(pin(wide, "p25"), &bench);
    assert!(reason.contains("only [\"p0\", ") && reason.ends_with(", \"p19\"] and 5 more"), "{reason}");
    let far = bench.place(view, nch, "M3", i64::MAX, 0)?;
    assert!(refused(pin(far, "b"), &bench).contains("outside the coordinate range"));
    assert_eq!(pin(far, "g").resolve(&bench.db, view)?, p(i64::MAX - 200, 0));
    Ok(())
}

#[test]
fn a_view_that_cannot_be_read_is_refused_by_every_check() -> Result<()> {
    let (mut bench, view, ..) = transistor()?;
    let good = bench.db.clone();
    let id = bench.db.insert_shape(view, LayerId(1), Geometry::Rect(Rect { min: p(0, 0), max: p(1, 1) }))?;
    let bad = &bench.db;
    for reason in [
        refusal(check_edit(bad, &good, view, Asked::Nothing), WHAT),
        refusal(check_edit(&good, bad, view, Asked::Nothing), WHAT),
        refusal(loosened(bad, &good, view), "schematic::loosened"),
        refusal(wire_routes(bad, view, p(0, 0), p(1, 1)), "schematic::wire_routes"),
        refusal(missing_dots(bad, view, &[]), "schematic::missing_dots"),
        refusal(needs_label(bad, view, p(0, 0), "n"), "schematic::needs_label"),
    ] {
        assert!(reason.contains(&format!("{id:?} in a Schematic view: layer 1 has no meaning there")), "{reason}");
    }
    assert!(refusal(wire_routes(&good, view, p(1, 1), p(1, 1)), "schematic::route_wire").contains("both ends"));
    Ok(())
}

/// Replaces the symbol of a cell by one made from its ports.
fn regenerate(bench: &Bench, cell: CellId) -> Result<Bench> {
    let mut after = bench.clone();
    let drawn = generate_symbol(&bench.db, cell)?;
    let old = after.db.find_view(cell, ViewKind::Symbol)?.unwrap();
    after.change(|parts| {
        parts.views.retain(|view| view.id != old);
        parts.cells.iter_mut().for_each(|cell| cell.views.retain(|&view| view != old));
    })?;
    after.store(&drawn)?;
    Ok(after)
}

#[test]
fn a_symbol_may_not_change_what_its_parents_connect() -> Result<()> {
    const WHAT: &str = "schematic::check_symbol_edit";
    let mut bench = Bench::new()?;
    let inverter = bench.inverter()?;
    let (_, parent, [first, second]) = bench.buffer(inverter.cell)?;
    check_symbol_edit(&bench.db, &regenerate(&bench, inverter.cell)?.db, inverter.cell)?;

    // Input B takes the place of A, and with it the wire that led to A.
    let mut wider = bench.clone();
    wider.port(inverter.view, "B", Input)?;
    let after = regenerate(&wider, inverter.cell)?;
    let reason = refusal(check_symbol_edit(&wider.db, &after.db, inverter.cell), WHAT);
    assert!(reason.starts_with("cell \"buf\" places it as instance \"X1\", and its connections must stay the same: pin "), "{reason}");
    assert!(reason.ends_with("would be connected differently"), "{reason}");
    // Without parents there is nothing to keep.
    let mut alone = wider.clone();
    alone.db.remove_instance(parent, first)?;
    assert!(check_symbol_edit(&alone.db, &regenerate(&alone, inverter.cell)?.db, inverter.cell).is_err());
    alone.db.remove_instance(parent, second)?;
    check_symbol_edit(&alone.db, &regenerate(&alone, inverter.cell)?.db, inverter.cell)?;

    // With two inputs there is room for a second output, and nothing moves. The new pin is in the open.
    let mut nand = Bench::new()?;
    let (cell, view) = nand.schematic("nand")?;
    for (name, direction) in [("A", Input), ("B", Input), ("Y", Output)] {
        nand.port(view, name, direction)?;
    }
    let drawn = generate_symbol(&nand.db, cell)?;
    nand.store(&drawn)?;
    let (_, parent) = nand.schematic("top")?;
    nand.place(parent, cell, "X1", 0, 0)?;
    drawn.pins.iter().try_for_each(|pin| nand.wire(parent, (pin.at.x, pin.at.y), (pin.at.x, pin.at.y + 50)).map(drop))?;
    nand.port(view, "Z", Output)?;
    let after = regenerate(&nand, cell)?;
    check_symbol_edit(&nand.db, &after.db, cell)?;
    // Taking it away again is the same in reverse, unless something is on the pin.
    check_symbol_edit(&after.db, &nand.db, cell)?;
    let z = after.db.view(after.db.find_view(cell, ViewKind::Symbol)?.unwrap())?;
    let Some(Geometry::Label { at: z, .. }) =
        z.shapes.values().map(|shape| &shape.geometry).find(|text| matches!(text, Geometry::Label { text, .. } if text == "Z"))
    else {
        panic!("no pin Z");
    };
    for (name, item) in [("wire", Item::Wire(Wire { from: *z, to: p(z.x + 50, z.y) })), ("label", Item::Label { at: *z, name: "z".into() })] {
        let (mut before, mut wired) = (nand.clone(), after.clone());
        before.add(parent, item.clone())?;
        wired.add(parent, item)?;
        assert!(check_symbol_edit(&before.db, &wired.db, cell).is_err(), "a new pin on a {name}");
        assert!(check_symbol_edit(&wired.db, &before.db, cell).is_err(), "a vanished pin on a {name}");
    }

    // A parent that cannot be read has unknown connections.
    let id = nand.db.insert_shape(parent, LayerId(1), Geometry::Rect(Rect { min: p(0, 0), max: p(1, 1) }))?;
    let reason = refusal(check_symbol_edit(&nand.db, &regenerate(&nand, cell)?.db, cell), WHAT);
    assert!(reason.starts_with("cell \"top\" places it as instance \"X1\"") && reason.contains(&format!("{id:?}")), "{reason}");
    Ok(())
}

/// The inverter of the user guide, drawn by the rules of this module alone.
#[test]
fn an_inverter_can_be_drawn_step_by_step() -> Result<()> {
    let mut bench = Bench::new()?;
    let (nch, pch) = (bench.device("nch", &MOS)?, bench.device("pch", &mirrored(&MOS))?);
    let (cell, view) = bench.schematic("inv")?;
    let nmos = place(&mut bench, view, nch, "MN", 0, 0, false)?;
    let pmos = place(&mut bench, view, pch, "MP", 0, 600, false)?;
    for (instance, width) in [(nmos, "1u"), (pmos, "2u")] {
        bench.set(view, instance, &[("w", width), ("l", "130n")])?;
    }
    for (from, to) in [
        ((0, 200), (0, 400)),
        ((-200, 0), (-200, 600)),
        ((0, 800), (200, 600)),
        ((0, -200), (200, 0)),
        ((0, 300), (400, 300)),
        ((-200, 300), (-400, 300)),
    ] {
        assert!(draw(&mut bench, view, from, to).is_ok(), "{from:?} {to:?}");
    }
    for (name, direction, x, y) in [
        ("A", PortDirection::Input, -400, 300),
        ("Y", PortDirection::Output, 400, 300),
        ("VDD", PortDirection::Supply, 0, 800),
        ("VSS", PortDirection::Ground, 0, -200),
    ] {
        assert!(needs_label(&bench.db, view, p(x, y), name)?);
        change(&mut bench, view, Asked::Label { at: p(x, y), name }, |after| {
            after.port(view, name, direction)?;
            after.label(view, name, x, y).map(drop)
        })?;
    }
    let dots: Vec<Point> =
        bench.db.view(view)?.shapes.values().filter_map(|shape| if let Geometry::Rect(at) = shape.geometry { Some(at.min) } else { None }).collect();
    assert_eq!(dots, [p(0, 300), p(-200, 300)]);
    assert_eq!(erc(&bench.db, view)?.violations, []);
    let netlist = to_netlist(&bench.db, cell, &[mos("nch"), mos("pch")])?;
    let wired: Vec<String> = netlist.subcircuits[0].devices.iter().map(|device| device.terminals.join(" ")).collect();
    assert_eq!(wired, ["Y A VSS VSS", "Y A VDD VDD"]);
    Ok(())
}

/// The pins with top and bottom swapped.
fn mirrored(pins: &[(&'static str, (i64, i64), PortDirection)]) -> Vec<(&'static str, (i64, i64), PortDirection)> {
    pins.iter().map(|&(name, (x, y), direction)| (name, (x, -y), direction)).collect()
}
