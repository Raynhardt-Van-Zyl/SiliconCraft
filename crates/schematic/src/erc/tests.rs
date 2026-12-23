use proptest::collection::vec as list;
use proptest::prelude::*;
use proptest::sample::{select, subsequence};
use siliconcraft_database::{CellId, Refusal};
use siliconcraft_geometry::{Rotation, Transform};

use super::*;
use crate::testing::{Bench, Ground, InOut, Input, Output, Supply, at, mos, p, refusal, words};
use crate::{DeviceLine, Wire, nets, to_netlist};

/// A schematic `top`, with one-pin cells to place in it.
struct Drawing {
    bench: Bench,
    view: ViewId,
    input: CellId,
    output: CellId,
    inout: CellId,
    supply: CellId,
    ground: CellId,
    placed: usize,
}

impl std::ops::Deref for Drawing {
    type Target = Bench;
    fn deref(&self) -> &Bench {
        &self.bench
    }
}

impl std::ops::DerefMut for Drawing {
    fn deref_mut(&mut self) -> &mut Bench {
        &mut self.bench
    }
}

impl Drawing {
    fn new() -> Result<Self> {
        let mut bench = Bench::new()?;
        let mut one = |name: &str, direction| bench.device(name, &[("p", (0, 0), direction)]);
        let (input, output, inout) = (one("input", Input)?, one("output", Output)?, one("inout", InOut)?);
        let (supply, ground) = (one("supply", Supply)?, one("ground", Ground)?);
        let (_, view) = bench.schematic("top")?;
        Ok(Self { bench, view, input, output, inout, supply, ground, placed: 0 })
    }

    /// Place a one-pin cell and return its pin.
    fn pin(&mut self, cell: CellId, x: i64, y: i64) -> Result<ErcObject> {
        self.placed += 1;
        let (view, name) = (self.view, format!("I{}", self.placed));
        Ok(pin(self.bench.place(view, cell, &name, x, y)?, "p"))
    }

    /// A wire from (0, y) to (10, y).
    fn row(&mut self, y: i64) -> Result<ErcObject> {
        let view = self.view;
        self.bench.wire(view, (0, y), (10, y)).map(ErcObject::Shape)
    }

    fn name(&mut self, name: &str, x: i64, y: i64) -> Result<ErcObject> {
        let view = self.view;
        self.bench.label(view, name, x, y).map(ErcObject::Shape)
    }

    fn port(&mut self, name: &str, direction: PortDirection) -> Result<ErcObject> {
        let view = self.view;
        self.bench.port(view, name, direction).map(ErcObject::Port)
    }

    /// The violations of one rule, as objects and place.
    fn found(&self, rule: ErcRule) -> Result<Vec<(Vec<ErcObject>, Option<Point>)>> {
        found(&self.bench, self.view, rule)
    }
}

fn pin(instance: InstanceId, name: &str) -> ErcObject {
    ErcObject::Pin(PinRef { instance, pin: name.into() })
}

fn found(bench: &Bench, view: ViewId, rule: ErcRule) -> Result<Vec<(Vec<ErcObject>, Option<Point>)>> {
    let report = erc(&bench.db, view)?;
    assert_eq!((report.view, report.revision), (view, bench.db.revision()?));
    assert_eq!(report.checked, ErcRule::ALL);
    assert!(report.violations.iter().all(|found| !found.objects.is_empty() && !found.message.is_empty()));
    Ok(report.violations.into_iter().filter(|found| found.rule == rule).map(|found| (found.objects, found.at)).collect())
}

#[test]
fn every_rule_has_its_own_id() {
    let ids: BTreeSet<&str> = ErcRule::ALL.iter().map(|rule| rule.id()).collect();
    assert_eq!(ids.len(), ErcRule::ALL.len());
    for rule in ErcRule::ALL {
        // The id is the name of the rule in snake case.
        let words = rule.id().split('_').map(|word| word[..1].to_ascii_uppercase() + &word[1..]);
        assert_eq!(words.collect::<String>(), format!("{rule:?}"));
    }
    assert!(ErcRule::ALL.is_sorted());
}

#[test]
fn unconnected_pin() -> Result<()> {
    const RULE: ErcRule = ErcRule::UnconnectedPin;
    let mut top = Drawing::new()?;
    let open = top.pin(top.inout, 0, 0)?;
    top.row(0)?;
    top.name("n", 10, 0)?;
    assert_eq!(top.found(RULE)?, [(vec![open], Some(p(0, 0)))]);
    // Many instances have a pin of the same name.
    let message = erc(&top.db, top.view)?.violations.remove(0).message;
    assert_eq!(message, "pin \"p\" of instance \"I1\" connects to no other pin or port");
    let without_port = top.bench.clone();
    top.port("n", InOut)?;
    assert_eq!(top.found(RULE)?, []);
    top.bench = without_port;
    top.pin(top.inout, 10, 0)?;
    assert_eq!(top.found(RULE)?, []);
    Ok(())
}

#[test]
fn unconnected_port() -> Result<()> {
    const RULE: ErcRule = ErcRule::UnconnectedPort;
    let mut top = Drawing::new()?;
    let port = top.port("n", Input)?;
    assert_eq!(top.found(RULE)?, [(vec![port.clone()], None)]);
    // A label on nothing does not put the port anywhere.
    top.name("n", 3, 3)?;
    assert_eq!(top.found(RULE)?, [(vec![port.clone()], None)]);
    assert_eq!(top.found(ErcRule::LooseLabel)?.len(), 1);
    top.row(0)?;
    top.name("n", 5, 0)?;
    top.name("n", 0, 0)?;
    assert_eq!(top.found(RULE)?, [(vec![port], Some(p(5, 0)))]);
    top.pin(top.input, 10, 0)?;
    assert_eq!(top.found(RULE)?, []);
    Ok(())
}

#[test]
fn floating_input() -> Result<()> {
    const RULE: ErcRule = ErcRule::FloatingInput;
    let mut top = Drawing::new()?;
    let first = top.pin(top.input, 10, 0)?;
    assert_eq!(top.found(RULE)?, [], "one pin alone is unconnected");
    top.row(0)?;
    let second = top.pin(top.input, 0, 0)?;
    assert_eq!(top.found(RULE)?, [(vec![first.clone(), second.clone()], Some(p(10, 0)))]);
    top.name("n", 5, 0)?;
    let undriven = top.bench.clone();
    let port = top.port("n", Output)?;
    assert_eq!(top.found(RULE)?, [(vec![first, second, port], Some(p(10, 0)))]);
    for direction in [Input, InOut, Supply, Ground] {
        top.bench = undriven.clone();
        top.port("n", direction)?;
        assert_eq!(top.found(RULE)?, [], "{direction:?} port");
    }
    for driver in [top.output, top.inout] {
        top.bench = undriven.clone();
        top.pin(driver, 5, 0)?;
        assert_eq!(top.found(RULE)?, []);
    }
    // One pin and one port are two members too.
    let mut top = Drawing::new()?;
    let input = top.pin(top.input, 0, 0)?;
    top.name("n", 0, 0)?;
    let port = top.port("n", Output)?;
    assert_eq!(top.found(RULE)?, [(vec![input, port], Some(p(0, 0)))]);
    Ok(())
}

#[test]
fn undriven_supply() -> Result<()> {
    const RULE: ErcRule = ErcRule::UndrivenSupply;
    let mut top = Drawing::new()?;
    let first = top.pin(top.supply, 0, 0)?;
    assert_eq!(top.found(RULE)?, []);
    assert_eq!(top.found(ErcRule::UnconnectedPin)?.len(), 1);
    top.row(0)?;
    top.name("VDD", 5, 0)?;
    let second = top.pin(top.supply, 10, 0)?;
    assert_eq!(top.found(RULE)?, [(vec![first, second], Some(p(0, 0)))]);
    top.port("VDD", Supply)?;
    assert_eq!(top.found(RULE)?, []);

    let mut top = Drawing::new()?;
    let ground = top.pin(top.ground, 0, 0)?;
    top.name("n", 0, 0)?;
    top.port("n", Output)?;
    assert_eq!(top.found(RULE)?, [(vec![ground], Some(p(0, 0)))]);
    Ok(())
}

#[test]
fn output_conflict() -> Result<()> {
    const RULE: ErcRule = ErcRule::OutputConflict;
    let mut top = Drawing::new()?;
    top.row(0)?;
    top.name("n", 5, 0)?;
    let first = top.pin(top.output, 0, 0)?;
    top.pin(top.input, 10, 0)?;
    top.pin(top.inout, 10, 0)?;
    assert_eq!(top.found(RULE)?, []);
    let single = top.bench.clone();
    let second = top.pin(top.output, 10, 0)?;
    assert_eq!(top.found(RULE)?, [(vec![first.clone(), second], Some(p(0, 0)))]);
    for (direction, conflicts) in [(Output, false), (InOut, false), (Input, true), (Supply, true), (Ground, true)] {
        top.bench = single.clone();
        let port = top.port("n", direction)?;
        let expected = if conflicts { vec![(vec![first.clone(), port], Some(p(0, 0)))] } else { Vec::new() };
        assert_eq!(top.found(RULE)?, expected, "{direction:?} port");
    }
    Ok(())
}

#[test]
fn supply_short() -> Result<()> {
    const RULE: ErcRule = ErcRule::SupplyShort;
    let mut top = Drawing::new()?;
    top.row(0)?;
    top.name("n", 5, 0)?;
    let supply = top.pin(top.supply, 0, 0)?;
    top.pin(top.inout, 10, 0)?;
    assert_eq!(top.found(RULE)?, []);
    let clean = top.bench.clone();
    let ground = top.pin(top.ground, 10, 0)?;
    assert_eq!(top.found(RULE)?, [(vec![supply.clone(), ground], Some(p(0, 0)))]);
    top.bench = clean;
    let port = top.port("n", Ground)?;
    assert_eq!(top.found(RULE)?, [(vec![supply, port], Some(p(0, 0)))]);

    // The ground pin of a cell on the supply port of the sheet.
    let mut top = Drawing::new()?;
    let ground = top.pin(top.ground, 0, 0)?;
    top.name("VDD", 0, 0)?;
    let port = top.port("VDD", Supply)?;
    assert_eq!(top.found(RULE)?, [(vec![ground, port], Some(p(0, 0)))]);
    Ok(())
}

#[test]
fn name_conflict() -> Result<()> {
    const RULE: ErcRule = ErcRule::NameConflict;
    let mut top = Drawing::new()?;
    top.row(0)?;
    let labels = [top.name("b", 5, 0)?, top.name("b", 0, 0)?];
    let port = top.port("b", InOut)?;
    assert_eq!(top.found(RULE)?, []);
    let [first, second] = labels;
    let third = top.name("a", 10, 0)?;
    assert_eq!(top.found(RULE)?, [(vec![first, second, third, port], Some(p(5, 0)))]);
    Ok(())
}

#[test]
fn name_case() -> Result<()> {
    const RULE: ErcRule = ErcRule::NameCase;
    let mut top = Drawing::new()?;
    top.row(0)?;
    top.row(1)?;
    let upper = top.name("VDD", 5, 0)?;
    top.name("VDD", 0, 0)?;
    let clean = top.bench.clone();
    let lower = top.name("vdd", 0, 1)?;
    assert_eq!(top.found(RULE)?, [(vec![upper.clone(), lower], Some(p(5, 0)))]);
    // On one net the two spellings are a conflict and nothing else.
    top.bench = clean.clone();
    top.name("vdd", 10, 0)?;
    assert_eq!((top.found(RULE)?.len(), top.found(ErcRule::NameConflict)?.len()), (0, 1));
    // A port that has no label yet is a net too.
    top.bench = clean;
    let port = top.port("Vdd", Supply)?;
    let same = top.found(RULE)?;
    assert_eq!(same.len(), 1);
    assert!(same[0].0.len() == 2 && same[0].0.contains(&upper) && same[0].0.contains(&port));

    // Generated names carry the case of the pin.
    let mut top = Drawing::new()?;
    let cell = top.device("two", &[("y", (0, 0), InOut), ("Y", (5, 0), InOut)])?;
    let instance = {
        let view = top.view;
        top.place(view, cell, "I", 100, 0)?
    };
    assert_eq!(top.found(RULE)?, [(vec![pin(instance, "y"), pin(instance, "Y")], Some(p(100, 0)))]);
    let (view, input) = (top.view, top.input);
    let other = top.place(view, input, "i", 7, 7)?;
    let instances = vec![ErcObject::Instance(instance), ErcObject::Instance(other)];
    assert!(top.found(RULE)?.contains(&(instances, Some(p(100, 0)))));
    Ok(())
}

#[test]
fn global_name() -> Result<()> {
    const RULE: ErcRule = ErcRule::GlobalName;
    for name in ["0", "gnd", "GND", "Gnd"] {
        let mut top = Drawing::new()?;
        top.row(0)?;
        let label = top.name(name, 5, 0)?;
        assert_eq!(top.found(RULE)?, [(vec![label.clone()], Some(p(5, 0)))]);
        let port = top.port(name, Ground)?;
        assert_eq!(top.found(RULE)?, [(vec![label, port], Some(p(5, 0)))]);
    }
    let mut top = Drawing::new()?;
    let port = top.port("GND", Ground)?;
    assert_eq!(top.found(RULE)?, [(vec![port], None)]);
    let mut top = Drawing::new()?;
    top.row(0)?;
    top.row(1)?;
    top.name("VSS", 5, 0)?;
    top.name("gnd1", 5, 1)?;
    assert_eq!(top.found(RULE)?, []);
    Ok(())
}

#[test]
fn loose_label_and_loose_junction() -> Result<()> {
    let mut top = Drawing::new()?;
    let view = top.view;
    top.wire(view, (0, 0), (10, 0))?;
    top.wire(view, (5, -5), (5, 5))?;
    let nothing = top.name("a", 3, 3)?;
    let crossing = top.name("b", 5, 0)?;
    let lonely = ErcObject::Shape(top.dot(view, 2, 0)?);
    assert_eq!(top.found(ErcRule::LooseLabel)?, [(vec![nothing.clone()], Some(p(3, 3))), (vec![crossing], Some(p(5, 0)))]);
    assert_eq!(top.found(ErcRule::LooseJunction)?, [(vec![lonely.clone()], Some(p(2, 0)))]);
    let messages: Vec<String> = erc(&top.db, view)?.violations.into_iter().map(|found| found.message).collect();
    assert!(messages.contains(&"the label is not on a wire or a pin".into()) && messages.iter().any(|text| text.contains("could name either")));
    // A dot makes the crossing one net, which the label can name.
    top.dot(view, 5, 0)?;
    assert_eq!(top.found(ErcRule::LooseLabel)?, [(vec![nothing], Some(p(3, 3)))]);
    assert_eq!(top.found(ErcRule::LooseJunction)?, [(vec![lonely], Some(p(2, 0)))]);
    Ok(())
}

#[test]
fn dangling_wire() -> Result<()> {
    const RULE: ErcRule = ErcRule::DanglingWire;
    let mut top = Drawing::new()?;
    top.pin(top.inout, 0, 0)?;
    let wire = top.row(0)?;
    top.name("n", 5, 0)?;
    assert_eq!(top.found(RULE)?, [(vec![wire.clone()], Some(p(10, 0)))]);
    let view = top.view;
    let clean = top.bench.clone();
    // Another wire that ends at the same point is the same open end.
    let over = ErcObject::Shape(top.wire(view, (10, 0), (7, 0))?);
    assert_eq!(top.found(RULE)?, [(vec![wire, over], Some(p(10, 0)))]);
    top.bench = clean.clone();
    top.name("n", 10, 0)?;
    assert_eq!(top.found(RULE)?, []);
    // A straight joint has wire on both sides, so only the new end is open.
    top.bench = clean;
    let longer = ErcObject::Shape(top.wire(view, (10, 0), (20, 0))?);
    assert_eq!(top.found(RULE)?, [(vec![longer], Some(p(20, 0)))]);
    top.pin(top.inout, 20, 0)?;
    assert_eq!(top.found(RULE)?, []);
    Ok(())
}

#[test]
fn empty_net() -> Result<()> {
    const RULE: ErcRule = ErcRule::EmptyNet;
    let mut top = Drawing::new()?;
    let wire = top.row(0)?;
    assert_eq!(top.found(RULE)?, [(vec![wire.clone()], Some(p(0, 0)))]);
    let label = top.name("n", 5, 0)?;
    assert_eq!(top.found(RULE)?, [(vec![wire, label], Some(p(5, 0)))]);
    top.pin(top.inout, 7, 0)?;
    assert_eq!(top.found(RULE)?, []);
    Ok(())
}

#[test]
fn joined_crossing() -> Result<()> {
    const RULE: ErcRule = ErcRule::JoinedCrossing;
    let mut top = Drawing::new()?;
    let view = top.view;
    // Two corners that meet at a point look like a plain crossing.
    let mut corners = Vec::new();
    for end in [(0, 0), (5, 5), (10, 0), (5, -5)] {
        corners.push(ErcObject::Shape(top.wire(view, (5, 0), end)?));
    }
    assert_eq!(top.found(RULE)?, [(corners, Some(p(5, 0)))]);
    top.dot(view, 5, 0)?;
    assert_eq!(top.found(RULE)?, []);

    let mut top = Drawing::new()?;
    top.wire(view, (0, 0), (10, 0))?;
    top.wire(view, (5, -5), (5, 5))?;
    assert_eq!(top.found(RULE)?, [], "a plain crossing connects nothing");
    let on_it = top.pin(top.inout, 5, 0)?;
    assert_eq!(top.found(RULE)?, [(vec![on_it.clone()], Some(p(5, 0)))]);
    // Wires that leave in three directions cannot be taken for a crossing.
    top.wire(view, (5, 0), (5, 3))?;
    top.wire(view, (0, 9), (5, 9))?;
    top.wire(view, (5, 9), (10, 9))?;
    top.wire(view, (5, 9), (5, 12))?;
    assert_eq!(top.found(RULE)?.len(), 1);
    Ok(())
}

#[test]
fn stacked_instances() -> Result<()> {
    const RULE: ErcRule = ErcRule::StackedInstances;
    let mut top = Drawing::new()?;
    let view = top.view;
    top.pin(top.inout, 0, 0)?;
    top.pin(top.input, 0, 0)?;
    assert_eq!(top.found(RULE)?, [], "two one-pin cells at a point are a connection");
    let first = top.device("res", &[("a", (0, 0), InOut), ("b", (10, 0), InOut)])?;
    let other = top.device("cap", &[("n", (10, 0), InOut), ("p", (0, 0), InOut)])?;
    let one = top.place(view, first, "R1", 100, 0)?;
    let moved = top.place(view, first, "R2", 101, 0)?;
    assert_eq!(top.found(RULE)?, []);
    // Another cell, and one turned half round, have pins at the same points.
    let two = top.place(view, other, "C1", 100, 0)?;
    let turned = Transform { rotation: Rotation::R180, ..at(110, 0) };
    let three = top.db.place_instance(view, first, "R3", turned)?;
    let stack = |ids: &[InstanceId]| (ids.iter().map(|&id| ErcObject::Instance(id)).collect::<Vec<_>>(), Some(p(100, 0)));
    assert_eq!(top.found(RULE)?, [stack(&[one, two, three])]);
    top.db.remove_instance(view, one)?;
    top.db.move_instance(view, two, at(100, 1))?;
    assert_eq!(top.found(RULE)?, []);
    top.db.move_instance(view, moved, at(100, 0))?;
    assert_eq!(top.found(RULE)?, [stack(&[moved, three])]);
    Ok(())
}

#[test]
fn stale_symbol() -> Result<()> {
    const RULE: ErcRule = ErcRule::StaleSymbol;
    let mut bench = Bench::new()?;
    let inverter = bench.inverter()?;
    let (_, view, instances) = bench.buffer(inverter.cell)?;
    assert_eq!(found(&bench, view, RULE)?, []);
    let expected = [(instances.map(ErcObject::Instance).to_vec(), Some(p(0, 0)))];
    let clean = bench.clone();
    bench.port(inverter.view, "EN", Input)?;
    assert_eq!(found(&bench, view, RULE)?, expected);
    let message = erc(&bench.db, view)?.violations.remove(0).message;
    assert!(message.ends_with("only in the symbol: []; only in the schematic: [EN (Input)]"), "{message}");

    // The lists are in one order, whatever the port order.
    for name in ["C", "E", "B", "D", "F"] {
        bench.port(inverter.view, name, Input)?;
    }
    let message = erc(&bench.db, view)?.violations.remove(0).message;
    assert!(message.ends_with("only in the schematic: [B (Input), C (Input), D (Input), E (Input), EN (Input), F (Input)]"), "{message}");

    bench = clean;
    bench.change(|parts| {
        let view = parts.views.iter_mut().find(|found| found.id == inverter.view).unwrap();
        view.ports.values_mut().filter(|port| port.name == "Y").for_each(|port| port.direction = InOut);
    })?;
    assert_eq!(found(&bench, view, RULE)?, expected);
    Ok(())
}

#[test]
fn the_worked_examples_are_clean() -> Result<()> {
    let mut bench = Bench::new()?;
    let inverter = bench.inverter()?;
    let (_, buffer, _) = bench.buffer(inverter.cell)?;
    for view in [inverter.view, buffer] {
        assert_eq!(erc(&bench.db, view)?.violations, []);
    }
    Ok(())
}

#[test]
fn violations_are_sorted_and_a_view_is_never_checked_in_part() -> Result<()> {
    let mut top = Drawing::new()?;
    for x in [30, 0, 20] {
        top.pin(top.input, x, 0)?;
    }
    top.name("GND", 0, 0)?;
    top.row(9)?;
    let found: Vec<_> = erc(&top.db, top.view)?.violations.into_iter().map(|found| (found.rule, found.at)).collect();
    let expected = [
        (ErcRule::UnconnectedPin, Some(p(30, 0))),
        (ErcRule::UnconnectedPin, Some(p(0, 0))),
        (ErcRule::UnconnectedPin, Some(p(20, 0))),
        (ErcRule::GlobalName, Some(p(0, 0))),
        (ErcRule::DanglingWire, Some(p(0, 9))),
        (ErcRule::DanglingWire, Some(p(10, 9))),
        (ErcRule::EmptyNet, Some(p(0, 9))),
    ];
    assert_eq!(found, expected);

    let view = top.view;
    let bare = {
        let library = top.library;
        top.db.create_cell(library, "bare")?
    };
    top.place(view, bare, "I9", 0, 0)?;
    assert!(refusal(erc(&top.db, view), "schematic::erc").contains("has no symbol"));
    assert!(matches!(crate::layout_counterparts(&top.db, view, InstanceId(1)), Err(Refusal::NotImplemented { .. })));
    Ok(())
}

#[test]
fn a_hierarchy_passes_only_if_every_schematic_in_it_does() -> Result<()> {
    let table = [mos("nch"), mos("pch")];
    let mut bench = Bench::new()?;
    let inverter = bench.inverter()?;
    let (buf, buffer, _) = bench.buffer(inverter.cell)?;
    let clean = erc_hierarchy(&bench.db, buffer, &table)?;
    assert_eq!(clean.reports.iter().map(|report| report.view).collect::<Vec<_>>(), [buffer, inverter.view], "the top first, and each once");
    assert_eq!((clean.status(), clean.empty.len(), clean.undrawn.len()), (ErcStatus::PassedCheckedRules, 0, 0));

    // The fault is only in the child, and its own check says the same.
    let mut faulty = bench.clone();
    faulty.wire(inverter.view, (900, 900), (950, 900))?;
    let found = erc_hierarchy(&faulty.db, buffer, &table)?;
    assert_eq!(found.status(), ErcStatus::Failed);
    assert_eq!(found.reports[0].violations, []);
    assert_eq!(found.reports[1], erc(&faulty.db, inverter.view)?);

    // Without the device table nothing says that the transistors are complete.
    let unknown = erc_hierarchy(&bench.db, buffer, &table[..1])?;
    let pch = bench.db.find_cell(bench.library, "pch")?;
    assert_eq!((unknown.status(), &unknown.undrawn[..], &unknown.empty[..]), (ErcStatus::NotVerified, &[pch][..], &[][..]));

    // A schematic with nothing in it has no violation either.
    bench.db.add_view(pch, ViewKind::Schematic)?;
    let hollow = erc_hierarchy(&bench.db, buffer, &table)?;
    assert!(hollow.empty == [pch] && hollow.undrawn.is_empty());
    let stale = hollow.reports.iter().flat_map(|report| &report.violations).all(|found| found.rule == ErcRule::StaleSymbol);
    assert!(stale && hollow.status() == ErcStatus::Failed, "the symbol has pins that the schematic has not");
    let (_, alone) = bench.schematic("alone")?;
    assert_eq!(erc_hierarchy(&bench.db, alone, &table)?.status(), ErcStatus::NotVerified);

    // A violation outweighs what is missing.
    faulty.db.remove_instance(buffer, faulty.db.view(buffer)?.instances.keys().next().copied().unwrap())?;
    assert_eq!(erc_hierarchy(&faulty.db, buffer, &[])?.status(), ErcStatus::Failed);

    const WHAT: &str = "schematic::erc_hierarchy";
    let symbol = bench.db.find_view(inverter.cell, ViewKind::Symbol)?.unwrap();
    assert!(refusal(erc_hierarchy(&bench.db, symbol, &table), WHAT).contains("expected a schematic"));
    let bare = bench.db.create_cell(bench.library, "bare")?;
    bench.place(inverter.view, bare, "I9", 5000, 0)?;
    let reason = refusal(erc_hierarchy(&bench.db, buffer, &table), WHAT);
    assert!(reason.starts_with("cell \"inv\": ") && reason.contains("has no symbol"), "{reason}");
    assert_ne!(buf, bare);
    Ok(())
}

/// The buffer has 8 pins and the inverter 8 more, however often it is placed.
#[test]
fn a_hierarchy_with_too_many_pins_is_refused() -> Result<()> {
    let table = [mos("nch"), mos("pch")];
    let mut bench = Bench::new()?;
    let inverter = bench.inverter()?;
    let (_, buffer, _) = bench.buffer(inverter.cell)?;
    let reason = refusal(erc_hierarchy_within(&bench.db, buffer, &table, 15), "schematic::erc_hierarchy");
    assert_eq!(reason, "the hierarchy has 16 instance pins, more than the limit of 15");
    assert!(erc_hierarchy_within(&bench.db, buffer, &table, 16).is_ok());
    assert!(erc_hierarchy_within(&bench.db, inverter.view, &table, 10).is_ok());
    Ok(())
}

fn point() -> impl Strategy<Value = Point> {
    (0_i64..6, 0_i64..6).prop_map(|(x, y)| p(x, y))
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(1000))]

    /// Of the reasons to refuse a netlist, a name in doubt and a label or dot that does nothing are also
    /// violations. An editor looks for those rules, so it must not miss one or see one too many.
    #[test]
    fn a_netlist_is_refused_exactly_when_a_rule_that_stops_it_is_broken(
        wires in list((point(), any::<bool>(), 1_i64..4), 0..6),
        dots in list(point(), 0..3),
        pins in list(point(), 1..5),
        labels in list((point(), select(vec!["a", "A", "b", "gnd"])), 0..4),
        ports in subsequence(vec!["a", "b", "B", "0"], 0..3),
    ) {
        let wires = wires.into_iter().map(|(from, level, length)| {
            Wire { from, to: if level { p(from.x + length, from.y) } else { p(from.x, from.y + length) } }
        });
        let drawing = nets::tests::Drawing { wires: wires.collect(), dots, pins, labels, ports };
        let stored = drawing.store()?;
        let one = Device { cell: "one".into(), line: DeviceLine::Subcircuit { name: "one_model".into() }, terminals: words("p"), parameters: Vec::new() };
        let database = &stored.bench.db;
        let stops = erc(database, stored.view)?.violations.iter().any(|found| found.rule.stops_netlist());
        let netlist = to_netlist(database, database.view(stored.view)?.cell, &[one]);
        prop_assert_eq!(netlist.is_err(), stops, "{:?}", netlist);
    }
}
