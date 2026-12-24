//! Drawing, checking and netlisting schematics through a session, on a project that is bound to the package
//! of docs/pdk-package-format.md.

use siliconcraft_database::{DatabaseParts, NetId};
use siliconcraft_netlist::{self as netlist, Netlist};
use siliconcraft_pdk::DeviceDef;

use super::*;

type TestResult = std::result::Result<(), Box<dyn std::error::Error>>;

const LIBRARY: &str = "work";

fn origin() -> Origin {
    Origin::Agent { client: "schematic agent".into() }
}

/// A saved project with the empty library `work`, and the folder of its package.
pub(super) fn project(scratch: &Scratch) -> std::result::Result<(Session, PathBuf), Box<dyn std::error::Error>> {
    let package = scratch.0.join("package");
    write_documented_pdk(&package)?;
    let mut session = Session::create(&scratch.0.join("chip"), "Chip", Some(&package))?;
    session.execute(transaction(Revision(0), vec![create_library(LIBRARY)]))?;
    session.save()?;
    Ok((session, package))
}

/// The design without the two counters that undo never rewinds.
fn content(session: &Session) -> DatabaseParts {
    DatabaseParts { next_id: 0, revision: Revision(0), ..session.database.to_parts() }
}

fn p(x: i64, y: i64) -> Point {
    Point { x, y }
}

fn free(x: i64, y: i64) -> Anchor {
    Anchor::At(p(x, y))
}

fn at(x: i64, y: i64) -> Transform {
    Transform { offset: p(x, y), ..Transform::default() }
}

fn values(text: &str) -> Vec<(String, String)> {
    text.split_whitespace().filter_map(|pair| pair.split_once('=')).map(|(name, value)| (name.to_owned(), value.to_owned())).collect()
}

fn placement(name: &str, x: i64, y: i64) -> Placement {
    Placement { name: name.to_owned(), transform: at(x, y), touch: PinTouch::Refuse }
}

pub(super) fn reason_of<T: std::fmt::Debug>(result: Result<T>) -> String {
    match result {
        Err(Refusal::Invalid { reason, .. } | Refusal::Unsupported { reason, .. }) => reason,
        other => panic!("expected a refusal, got {other:?}"),
    }
}

/// Shorthand for one schematic of a session. Each edit is made at the current revision.
pub(super) struct Sheet<'a> {
    session: &'a mut Session,
    view: ViewId,
}

impl Sheet<'_> {
    fn base(&self) -> Revision {
        self.session.database.revision().unwrap()
    }

    fn view(&self) -> &siliconcraft_database::CellView {
        self.session.database.view(self.view).unwrap()
    }

    fn instance(&self, name: &str) -> InstanceId {
        self.view().instances.values().find(|instance| instance.name == name).unwrap().id
    }

    fn pin(&self, name: &str) -> Anchor {
        let (instance, pin) = name.split_once('.').unwrap();
        Anchor::Pin(PinRef { instance: self.instance(instance), pin: pin.to_owned() })
    }

    fn device(&mut self, name: &str, device: &str, x: i64, y: i64, parameters: &str) -> Result<ChangeSet> {
        self.session.add_device(self.view, device, &values(parameters), placement(name, x, y), self.base(), origin())
    }

    fn wire(&mut self, from: &Anchor, to: &Anchor) -> Result<ChangeSet> {
        self.session.draw_wire(self.view, from, to, self.base(), origin())
    }

    fn label(&mut self, name: &str, at: &Anchor) -> Result<ChangeSet> {
        self.session.add_net_label(self.view, name, at, self.base(), origin())
    }

    fn junction(&mut self, at: &Anchor) -> Result<ChangeSet> {
        self.session.add_junction(self.view, at, self.base(), origin())
    }

    fn port(&mut self, name: &str, direction: PortDirection, at: &Anchor) -> Result<ChangeSet> {
        self.session.add_port(self.view, name, direction, at, self.base(), origin())
    }

    fn move_to(&mut self, name: &str, transform: Transform, touch: PinTouch) -> Result<ChangeSet> {
        self.session.move_schematic_instance(self.view, self.instance(name), transform, touch, self.base(), origin())
    }

    fn set(&mut self, name: &str, parameters: &str) -> Result<ChangeSet> {
        self.session.set_device_parameters(self.view, self.instance(name), &values(parameters), self.base(), origin())
    }

    fn remove(&mut self, objects: &[SchematicObject]) -> Result<ChangeSet> {
        self.session.remove_from_schematic(self.view, objects, self.base(), origin())
    }

    /// Run commands that no rule for schematics looks at.
    fn raw(&mut self, commands: Vec<Command>) -> Result<Vec<Created>> {
        Ok(self.session.execute(transaction(self.base(), commands))?.created)
    }

    fn raw_item(&mut self, item: &Item) -> Result<ShapeId> {
        let (layer, geometry) = item.to_shape()?;
        let made = self.raw(vec![Command::AddShape { view: self.view, layer, geometry }])?;
        let [Created::Shape(id)] = made[..] else { panic!("no shape in {made:?}") };
        Ok(id)
    }

    /// The nets with a pin or a port, as `name: pins` in the order of the nets. Nets without a name have none.
    fn nets(&self) -> Result<Vec<String>> {
        let view = self.view();
        let found = self.session.schematic_nets(self.view)?;
        let used = found.nets.iter().filter(|net| !net.pins.is_empty() || !net.ports.is_empty());
        Ok(used
            .map(|net| {
                let name = if let NetName::Named(name) = &net.name { format!("{name}:") } else { "-:".to_owned() };
                net.pins.iter().fold(name, |line, pin| format!("{line} {}.{}", view.instances.get(&pin.pin.instance).unwrap().name, pin.pin.pin))
            })
            .collect())
    }

    fn dots(&self) -> Vec<Point> {
        let items = self.view().shapes.values().map(|shape| Item::from_shape(ViewKind::Schematic, shape));
        items.filter_map(|item| if let Ok(Item::Junction(at)) = item { Some(at) } else { None }).collect()
    }

    fn port_names(&self) -> Vec<&str> {
        self.view().ports.values().map(|port| port.name.as_str()).collect()
    }
}

fn sheet<'a>(session: &'a mut Session, cell: &str) -> Result<Sheet<'a>> {
    let base = session.database.revision()?;
    session.create_schematic(LIBRARY, cell, base, origin())?;
    let view = session.find_schematic(LIBRARY, cell)?;
    Ok(Sheet { session, view })
}

/// The inverter of the README.
pub(super) fn inverter(session: &mut Session) -> Result<Sheet<'_>> {
    use PortDirection::{Ground, Input, Output, Supply};
    let mut sheet = sheet(session, "INV")?;
    sheet.device("MN", "nmos_core", 0, 0, "w=1u l=130n")?;
    sheet.device("MP", "pmos_core", 0, 600, "l=130n w=2u")?;
    for (from, to) in [("MN.d", "MP.d"), ("MN.g", "MP.g"), ("MP.s", "MP.b"), ("MN.s", "MN.b")] {
        let (from, to) = (sheet.pin(from), sheet.pin(to));
        sheet.wire(&from, &to)?;
    }
    sheet.wire(&free(0, 300), &free(400, 300))?;
    sheet.wire(&free(-200, 300), &free(-400, 300))?;
    let (vdd, vss) = (sheet.pin("MP.s"), sheet.pin("MN.s"));
    for (name, direction, at) in [("A", Input, &free(-400, 300)), ("Y", Output, &free(400, 300)), ("VDD", Supply, &vdd), ("VSS", Ground, &vss)] {
        sheet.port(name, direction, at)?;
    }
    let cell = sheet.view().cell;
    let base = sheet.base();
    sheet.session.generate_symbol(cell, false, base, origin())?;
    Ok(sheet)
}

type Step = (&'static str, fn(&mut Session, Revision) -> Result<ChangeSet>);

/// Every edit once, in an order in which each can be made. Together they draw two inverters in a row.
const STEPS: [Step; 13] = [
    ("create", |session, base| session.create_schematic(LIBRARY, "TOP", base, origin())),
    ("device", |session, base| {
        session.add_device(session.find_schematic(LIBRARY, "TOP")?, "nmos_core", &values("w=1u"), placement("M1", 0, 0), base, origin())
    }),
    ("place", |session, base| {
        let inverter = session.database.view(session.find_schematic(LIBRARY, "INV")?)?.cell;
        session.add_instance(session.find_schematic(LIBRARY, "TOP")?, inverter, placement("X1", 2000, 0), base, origin())
    }),
    ("set", |session, base| {
        on_top(session, "M1", |session, view, id| session.set_device_parameters(view, id, &values("l=130n m=2"), base, origin()))
    }),
    ("wire", |session, base| session.draw_wire(session.find_schematic(LIBRARY, "TOP")?, &free(0, 200), &free(400, 500), base, origin())),
    ("crossing wire", |session, base| session.draw_wire(session.find_schematic(LIBRARY, "TOP")?, &free(200, 100), &free(200, 300), base, origin())),
    ("junction", |session, base| session.add_junction(session.find_schematic(LIBRARY, "TOP")?, &free(200, 200), base, origin())),
    ("label", |session, base| session.add_net_label(session.find_schematic(LIBRARY, "TOP")?, "n", &free(400, 500), base, origin())),
    ("port", |session, base| session.add_port(session.find_schematic(LIBRARY, "TOP")?, "IN", PortDirection::Input, &free(-200, 0), base, origin())),
    ("move", |session, base| {
        on_top(session, "X1", |session, view, id| session.move_schematic_instance(view, id, at(3000, 0), PinTouch::Refuse, base, origin()))
    }),
    ("symbol", |session, base| {
        let cell = session.database.view(session.find_schematic(LIBRARY, "TOP")?)?.cell;
        session.generate_symbol(cell, false, base, origin())
    }),
    ("remove", |session, base| {
        on_top(session, "X1", |session, view, id| session.remove_from_schematic(view, &[SchematicObject::Instance(id)], base, origin()))
    }),
    ("replace symbol", |session, base| {
        let cell = session.database.view(session.find_schematic(LIBRARY, "INV")?)?.cell;
        session.generate_symbol(cell, true, base, origin())
    }),
];

fn on_top(session: &mut Session, name: &str, edit: impl FnOnce(&mut Session, ViewId, InstanceId) -> Result<ChangeSet>) -> Result<ChangeSet> {
    let view = session.find_schematic(LIBRARY, "TOP")?;
    let id = session.database.view(view)?.instances.values().find(|instance| instance.name == name).unwrap().id;
    edit(session, view, id)
}

/// Nothing that a refusal must leave alone: the design, its revision, the audit log and the events.
fn assert_untouched(session: &Session, before: &Database, entries: usize, events: &Receiver<Event>, what: &str) {
    assert_eq!(&session.database, before, "{what}");
    assert_eq!(session.audit_log().map(|log| log.len()), Ok(entries), "{what}");
    assert_eq!(events.try_recv(), Err(TryRecvError::Empty), "{what}");
}

#[test]
fn every_edit_is_one_undoable_step_and_a_refused_one_is_none() -> TestResult {
    let scratch = Scratch::new()?;
    let (mut session, package) = project(&scratch)?;
    let cell = inverter(&mut session)?.view().cell;
    // A symbol that is not the generated one, for the last step.
    let symbol = session.database.find_view(cell, ViewKind::Symbol)?.ok_or("no symbol")?;
    let (layer, geometry) = Item::Graphic(Geometry::Label { at: p(0, 0), text: "old".into() }).to_shape()?;
    session.execute(transaction(session.database.revision()?, vec![Command::AddShape { view: symbol, layer, geometry }]))?;
    session.save()?;
    let work = session.database.libraries().find(|library| library.name == LIBRARY).ok_or("no library")?.id;

    let events = session.subscribe()?;
    for (name, step) in STEPS {
        let before = session.database.clone();
        let (base, entries) = (before.revision()?, session.audit_log()?.len());
        for stale in [base.0 - 1, base.0 + 1] {
            assert!(matches!(step(&mut session, Revision(stale)), Err(Refusal::Conflict { .. })), "{name}");
        }
        assert_untouched(&session, &before, entries, &events, name);

        let mut locked = Session::open_with_pdk(&session.dir, &package)?;
        locked.database.set_read_only(work, true)?;
        let (kept, locked_base) = (locked.database.clone(), locked.database.revision()?);
        let locked_events = locked.subscribe()?;
        let reason = reason_of(step(&mut locked, locked_base));
        assert!(reason.contains("library \"work\" is read-only"), "{name}: {reason}");
        assert_untouched(&locked, &kept, 0, &locked_events, name);

        let before = content(&session);
        let changes = step(&mut session, base)?;
        assert_eq!(changes.revision, session.database.revision()?, "{name}");
        assert_eq!(events.try_recv()?, Event::Changed(changes), "{name}");
        let log = session.audit_log()?;
        assert_eq!((log.len(), &log[entries].origin), (entries + 1, &origin()), "{name}");
        let after = content(&session);
        assert_ne!(after, before, "{name}");
        session.undo()?.ok_or("nothing to undo")?;
        assert_eq!(content(&session), before, "{name}");
        session.redo()?.ok_or("nothing to redo")?;
        assert_eq!(content(&session), after, "{name}");
        session.save()?;
        assert_eq!(&Session::open(&session.dir)?.database, &session.database, "{name}");
        while events.try_recv().is_ok() {}
    }
    Ok(())
}

type Refused = (&'static str, fn(&mut Session, ViewId, Revision) -> Result<ChangeSet>);

/// One edit for each reason that this file or a check behind it gives. The view is that of the inverter.
const REFUSED: [Refused; 33] = [
    ("no library named", |session, _, base| session.create_schematic("other", "NEW", base, origin())),
    ("already has a schematic", |session, _, base| session.create_schematic(LIBRARY, "INV", base, origin())),
    ("is not a name of 1 to 128", |session, _, base| session.create_schematic(LIBRARY, "my-amp", base, origin())),
    ("is the name of the PDK device \"nmos_core\"", |session, _, base| session.create_schematic(LIBRARY, "NMOS_core", base, origin())),
    ("has no device \"nch\", only [\"nmos_core\", \"pmos_low_vt\", \"pmos_core\", \"gate_resistor\"]", |session, view, base| {
        session.add_device(view, "nch", &[], placement("M1", 5000, 0), base, origin())
    }),
    ("is not a name of 1 to 128", |session, view, base| session.add_device(view, "nmos_core", &[], placement("M[1]", 5000, 0), base, origin())),
    ("no parameter \"W\", only [\"w\", \"l\", \"m\"]", |session, view, base| {
        session.add_device(view, "nmos_core", &values("l=1u W=1u"), placement("M1", 5000, 0), base, origin())
    }),
    ("parameter \"w\" is given twice", |session, view, base| {
        session.add_device(view, "nmos_core", &values("w=1u l=1u w=1u"), placement("M1", 5000, 0), base, origin())
    }),
    ("MN", |session, view, base| session.add_device(view, "nmos_core", &[], placement("MN", 5000, 0), base, origin())),
    ("differ only in case", |session, view, base| session.add_device(view, "nmos_core", &[], placement("mn", 5000, 0), base, origin())),
    ("pin \"g\" of instance \"M1\" at (200, 0) would be connected to", |session, view, base| {
        session.add_device(view, "nmos_core", &[], placement("M1", 400, 0), base, origin())
    }),
    ("", |session, view, base| session.add_instance(view, CellId(u64::MAX), placement("X1", 5000, 0), base, origin())),
    ("", |session, view, base| {
        let cell = session.database.view(view)?.cell;
        session.add_instance(view, cell, placement("X1", 5000, 0), base, origin())
    }),
    ("has no InstanceId(999999)", |session, view, base| {
        session.move_schematic_instance(view, InstanceId(999_999), at(0, 0), PinTouch::Refuse, base, origin())
    }),
    ("would be on nothing", |session, view, base| {
        let ends_there = |shape: &&Shape| matches!(&shape.geometry, Geometry::Path(path) if path.points.ends_with(&[p(400, 300)]));
        let wire = session.database.view(view)?.shapes.values().find(ends_there).map_or(ShapeId(1), |shape| shape.id);
        session.remove_from_schematic(view, &[SchematicObject::Shape(wire)], base, origin())
    }),
    ("has no InstanceId(999999)", |session, view, base| session.set_device_parameters(view, InstanceId(999_999), &values("w=1u"), base, origin())),
    ("both ends", |session, view, base| session.draw_wire(view, &free(7, 7), &free(7, 7), base, origin())),
    ("already have wires between them", |session, view, base| session.draw_wire(view, &free(0, 200), &free(0, 400), base, origin())),
    ("is not on a wire or a pin", |session, view, base| session.add_net_label(view, "n", &free(7, 7), base, origin())),
    ("one net has the names [\"A\", \"Y\"]", |session, view, base| session.add_net_label(view, "A", &free(0, 300), base, origin())),
    ("is already there", |session, view, base| session.add_net_label(view, "A", &free(-400, 300), base, origin())),
    ("buses are not supported", |session, view, base| session.add_net_label(view, "d[3:0]", &free(-400, 300), base, origin())),
    ("the junction dot joins nothing", |session, view, base| session.add_junction(view, &free(-400, 300), base, origin())),
    ("is already there", |session, view, base| session.add_junction(view, &free(0, 300), base, origin())),
    ("one net has the names [\"A\", \"B\"]", |session, view, base| {
        session.add_port(view, "B", PortDirection::Input, &free(-400, 300), base, origin())
    }),
    ("\"A\"", |session, view, base| session.add_port(view, "A", PortDirection::Input, &free(-400, 300), base, origin())),
    ("one net has the names [\"A\", \"gnd\"]", |session, view, base| {
        session.add_port(view, "gnd", PortDirection::Ground, &free(-400, 300), base, origin())
    }),
    ("starts with _", |session, view, base| session.add_port(view, "_a", PortDirection::Input, &free(-400, 300), base, origin())),
    ("nothing is named", |session, view, base| session.remove_from_schematic(view, &[], base, origin())),
    ("named twice", |session, view, base| {
        let id = session.database.view(view)?.instances.keys().next().copied().unwrap_or(InstanceId(1));
        session.remove_from_schematic(view, &[SchematicObject::Instance(id); 2], base, origin())
    }),
    ("999999", |session, view, base| session.remove_from_schematic(view, &[SchematicObject::Shape(ShapeId(999_999))], base, origin())),
    ("999999", |session, view, base| session.remove_from_schematic(view, &[SchematicObject::Port(PortId(999_999))], base, origin())),
    ("has no schematic", |session, _, base| {
        let devices = session.database.libraries().find(|library| library.name == "example").unwrap().id;
        session.generate_symbol(session.database.find_cell(devices, "nmos_core")?, false, base, origin())
    }),
];

#[test]
fn a_refused_edit_gives_its_reason_and_changes_nothing() -> TestResult {
    let scratch = Scratch::new()?;
    let (mut session, _) = project(&scratch)?;
    let view = inverter(&mut session)?.view;
    let (before, entries, events) = (session.database.clone(), session.audit_log()?.len(), session.subscribe()?);
    let base = before.revision()?;
    for (index, (expected, edit)) in REFUSED.into_iter().enumerate() {
        let what = format!("edit {index}, {expected}");
        assert!(matches!(edit(&mut session, view, Revision(base.0 - 1)), Err(Refusal::Conflict { .. })), "{what}");
        let result = edit(&mut session, view, base);
        let reason = result.map(|_| String::new()).map_or_else(|refusal| refusal.to_string(), |_| panic!("{what} was accepted"));
        assert!(reason.contains(expected), "{what}: {reason}");
        assert_untouched(&session, &before, entries, &events, &what);
    }
    // A symbol view has none of these edits.
    let cell = session.database.view(view)?.cell;
    let symbol = session.database.find_view(cell, ViewKind::Symbol)?.ok_or("no symbol")?;
    for (index, (_, edit)) in REFUSED.into_iter().enumerate() {
        let refusal = edit(&mut session, symbol, base).err().ok_or("accepted")?.to_string();
        let ignores_the_view = refusal.contains("create_schematic") || refusal.contains("generate_symbol") || refusal.contains("schematic::check_");
        assert!(ignores_the_view || refusal.contains("is a Symbol view, expected a schematic"), "edit {index}: {refusal}");
    }
    assert_untouched(&session, &before, entries, &events, "in a symbol");
    Ok(())
}

#[test]
fn the_inverter_of_the_readme_is_drawn_checked_and_netlisted() -> TestResult {
    let scratch = Scratch::new()?;
    let (mut session, _) = project(&scratch)?;
    let sheet = inverter(&mut session)?;
    assert_eq!(sheet.nets()?, ["Y: MN.d MP.d", "A: MN.g MP.g", "VSS: MN.s MN.b", "VDD: MP.s MP.b"]);
    assert_eq!(sheet.dots(), [p(0, 300), p(-200, 300)]);
    let view = sheet.view;
    let revision = session.database.revision()?;
    let result = session.schematic_netlist(view)?;
    let lock = session.technology()?.lock.clone();
    let title = format!("* INV, revision {}, PDK example 1.0.0 (SHA-256 {})", revision.0, lock.sha256);
    let cards = ".subckt INV A Y VDD VSS\nMN Y A VSS VSS nmos_core_model w=1u l=130n\nMP Y A VDD VDD pmos_core_model w=2u l=130n\n.ends INV\n";
    assert_eq!(result.netlist.title, title);
    assert!(result.text.starts_with(&title) && result.text.contains(cards), "{}", result.text);
    assert_eq!(netlist::parse(&result.text, netlist::Dialect::Ngspice)?, result.netlist);
    // A test bench that includes the file has a title of its own, and cards before and after it. Without the
    // asterisk the first line would be a current source, and an `.end` would cut off what follows.
    let bench = format!("test bench\nR1 Y 0 1k\n{}X1 A Y VDD 0 INV\n.end\n", result.text);
    let bench = netlist::parse(&bench, netlist::Dialect::Ngspice)?;
    assert_eq!((bench.devices.len(), bench.instances.len()), (1, 1));
    let used = Netlist { title: title.clone(), devices: Vec::new(), instances: Vec::new(), ..bench };
    assert_eq!(used, result.netlist);
    let provenance = &result.provenance;
    assert_eq!((provenance.revision, &provenance.pdk, provenance.tool.as_str()), (revision, &lock, "siliconcraft-schematic"));
    assert_eq!(result.erc, session.run_erc(view)?);
    assert_eq!((result.erc.found.status(), &result.erc.provenance), (ErcStatus::PassedCheckedRules, provenance));

    // The file is new or is not written.
    let file = scratch.0.join("inverter.cir");
    assert_eq!(session.export_netlist_file(view, &file)?, result);
    assert_eq!(fs::read_to_string(&file)?, result.text);
    fs::write(&file, "mine")?;
    assert!(session.export_netlist_file(view, &file).is_err());
    assert_eq!(fs::read_to_string(&file)?, "mine");

    // An unsaved edit is in both, and a fault that is only reported does not stop the file.
    let mut sheet = Sheet { session: &mut session, view };
    sheet.device("M3", "nmos_core", 3000, 0, "w=1u")?;
    let reason = reason_of(sheet.session.schematic_netlist(view));
    assert!(reason.contains("\"M3\"") && reason.contains("\"l\""), "{reason}");
    let other = scratch.0.join("other.cir");
    assert!(sheet.session.export_netlist_file(view, &other).is_err());
    assert!(!other.exists());
    sheet.set("M3", "l=130n")?;
    let open = sheet.session.export_netlist_file(view, &other)?;
    assert_eq!((open.erc.found.status(), open.netlist.subcircuits[0].devices.len()), (ErcStatus::Failed, 3));
    assert!(other.exists());
    Ok(())
}

#[test]
fn a_check_or_a_netlist_needs_the_verified_package() -> TestResult {
    let scratch = Scratch::new()?;
    let (mut session, _) = project(&scratch)?;
    let view = inverter(&mut session)?.view;
    session.save()?;
    let mut without = Session::open(&session.dir)?;
    let base = without.database.revision()?;
    let id = without.database.view(view)?.instances.values().next().ok_or("no instance")?.id;
    for refused in [
        without.run_erc(view).map(drop),
        without.schematic_netlist(view).map(drop),
        without.add_device(view, "nmos_core", &[], placement("M9", 5000, 0), base, origin()).map(drop),
        without.set_device_parameters(view, id, &values("m=2"), base, origin()).map(drop),
        without.create_schematic(LIBRARY, "NEW", base, origin()).map(drop),
    ] {
        assert!(reason_of(refused).contains("open the project with its installed PDK package, --pdk <folder> of \"example\" version \"1.0.0\""));
    }
    let named = reason_of(without.create_schematic(LIBRARY, "NEW", base, origin()));
    let start = "the name \"NEW\" cannot be checked against the devices of the PDK, because the technology of the project is not loaded";
    assert!(named.starts_with(start), "{named}");
    // Everything else is drawing, and needs no device.
    let mut sheet = Sheet { session: &mut without, view };
    sheet.wire(&free(400, 300), &free(600, 500))?;
    assert_eq!(sheet.nets()?.len(), 4);

    // A project without a PDK can hold schematics too.
    let mut bare = Session::create(&scratch.0.join("bare"), "Bare", None)?;
    bare.execute(transaction(Revision(0), vec![create_library(LIBRARY)]))?;
    bare.create_schematic(LIBRARY, "nmos_core", Revision(1), origin())?;
    let view = bare.find_schematic(LIBRARY, "nmos_core")?;
    assert!(reason_of(bare.run_erc(view)).contains("made without a PDK package"));
    Ok(())
}

#[test]
fn a_port_is_one_step_with_its_net_and_label() -> TestResult {
    let scratch = Scratch::new()?;
    let (mut session, _) = project(&scratch)?;
    let mut sheet = sheet(&mut session, "TOP")?;
    sheet.device("M1", "nmos_core", 0, 0, "")?;
    let (base, next) = (sheet.base(), sheet.session.database.to_parts().next_id);
    let gate = sheet.pin("M1.g");
    let made = sheet.port("IN", PortDirection::Input, &gate)?;
    let (net, port, label) = (NetId(next), PortId(next + 1), ShapeId(next + 2));
    assert_eq!(made.created, [Created::Net(net), Created::Port(port), Created::Shape(label)]);
    assert_eq!(made.revision, Revision(base.0 + 3));
    assert_eq!(sheet.view().ports.get(&port).unwrap().net, net);
    assert_eq!(sheet.nets()?, ["-: M1.d", "IN: M1.g", "-: M1.s", "-: M1.b"]);
    sheet.session.undo()?.ok_or("nothing to undo")?;
    assert!(sheet.view().ports.is_empty() && sheet.view().nets.is_empty());
    sheet.session.redo()?.ok_or("nothing to redo")?;

    // A net that has the label needs no other. A port that comes back is last, on the record it had.
    let drain = sheet.pin("M1.d");
    sheet.label("OUT", &drain)?;
    let made = sheet.port("OUT", PortDirection::Output, &drain)?;
    assert!(matches!(made.created[..], [Created::Net(_), Created::Port(_)]), "{:?}", made.created);
    assert_eq!(sheet.port_names(), ["IN", "OUT"]);
    sheet.remove(&[SchematicObject::Port(port)])?;
    assert_eq!(sheet.nets()?[1], "IN: M1.g", "the label stays");
    let made = sheet.port("IN", PortDirection::InOut, &gate)?;
    let [Created::Port(again)] = made.created[..] else { return Err(format!("{:?}", made.created).into()) };
    assert_eq!((sheet.port_names(), sheet.view().ports.get(&again).unwrap().net), (vec!["OUT", "IN"], net));

    // A net with the name somewhere else becomes one with this one, as labels do.
    let source = sheet.pin("M1.s");
    let bulk = sheet.pin("M1.b");
    sheet.label("VSS", &source)?;
    let made = sheet.port("VSS", PortDirection::Ground, &bulk)?;
    assert_eq!(made.created.len(), 3);
    assert_eq!(sheet.nets()?[2], "VSS: M1.s M1.b");
    Ok(())
}

#[test]
fn a_device_brings_its_cell_with_it_in_one_step() -> TestResult {
    let scratch = Scratch::new()?;
    let (mut session, _) = project(&scratch)?;
    let mut sheet = sheet(&mut session, "TOP")?;
    let empty = content(sheet.session);
    let made = sheet.device("M1", "nmos_core", 0, 0, "w=1u l=130n")?.created;
    assert!(matches!(made[..], [Created::Library(_), Created::Cell(_), Created::View(_), .., Created::Instance(_)]), "{made:?}");
    let library = sheet.session.database.libraries().find(|library| library.name == "example").ok_or("no device library")?;
    let cell = sheet.session.database.find_cell(library.id, "nmos_core")?;
    let library = library.id;
    let symbol = sheet.session.symbol(cell)?;
    let pins: Vec<_> = symbol.pins.iter().map(|pin| (pin.name.as_str(), pin.at)).collect();
    assert_eq!(pins, [("d", p(0, 200)), ("g", p(-200, 0)), ("s", p(0, -200)), ("b", p(200, 0))]);
    sheet.session.undo()?.ok_or("nothing to undo")?;
    assert_eq!(content(sheet.session), empty, "one undo takes the library away too");
    sheet.session.redo()?.ok_or("nothing to redo")?;

    let made = sheet.device("M2", "nmos_core", 1000, 0, "")?.created;
    assert!(matches!(made[..], [Created::Instance(_)]), "{made:?}");
    let made = sheet.device("M3", "pmos_core", 2000, 0, "")?.created;
    assert!(matches!(made[..], [Created::Cell(_), Created::View(_), .., Created::Instance(_)]), "{made:?}");

    // The library is like any other. Somebody can redraw a symbol in it, and it stays as it is.
    let view = sheet.session.database.find_view(cell, ViewKind::Symbol)?.ok_or("no symbol")?;
    let (layer, geometry) = Item::Graphic(Geometry::Label { at: p(0, 50), text: "mine".into() }).to_shape()?;
    sheet.raw(vec![Command::AddShape { view, layer, geometry }])?;
    let drawn = sheet.session.symbol(cell)?;
    sheet.device("M4", "nmos_core", 3000, 0, "")?;
    assert_eq!(sheet.session.symbol(cell)?, drawn);

    // Read-only, it gives what it has.
    sheet.session.database.set_read_only(library, true)?;
    sheet.device("M5", "pmos_core", 4000, 0, "")?;
    let before = sheet.session.database.clone();
    let reason = reason_of(sheet.device("M6", "gate_resistor", 5000, 0, ""));
    assert!(reason.contains("library \"example\" is read-only"), "{reason}");
    assert_eq!(sheet.session.database, before);
    Ok(())
}

#[test]
fn a_cell_that_is_not_the_device_is_never_placed_for_it() -> TestResult {
    let scratch = Scratch::new()?;
    let (mut session, _) = project(&scratch)?;
    let mut sheet = sheet(&mut session, "TOP")?;
    let [Created::Library(library)] = sheet.raw(vec![create_library("example")])?[..] else { return Err("no library".into()) };
    let mut cell = |name: &str, kind| -> Result<(CellId, ViewId)> {
        let [Created::Cell(cell)] = sheet.raw(vec![Command::CreateCell { library, name: name.into() }])?[..] else { panic!("no cell") };
        let [Created::View(view)] = sheet.raw(vec![Command::AddView { cell, kind }])?[..] else { panic!("no view") };
        Ok((cell, view))
    };
    let (drawn, _) = cell("nmos_core", ViewKind::Schematic)?;
    cell("pmos_core", ViewKind::Symbol)?;
    cell("gate_resistor", ViewKind::Layout)?;
    let before = sheet.session.database.clone();
    for (device, expected) in
        [("nmos_core", "has a schematic"), ("pmos_core", "missing [\"b\", \"d\", \"g\", \"s\"]"), ("gate_resistor", "has no symbol")]
    {
        let reason = reason_of(sheet.device("X1", device, 0, 0, ""));
        assert!(reason.contains("library \"example\"") && reason.contains(&format!("{device:?}")) && reason.contains(expected), "{reason}");
    }
    assert_eq!(sheet.session.database, before);
    // Parameters are for devices.
    let view = sheet.session.database.find_view(drawn, ViewKind::Schematic)?.ok_or("no schematic")?;
    let [Created::Net(net)] = sheet.raw(vec![Command::CreateNet { view, name: "a".into() }])?[..] else { return Err("no net".into()) };
    sheet.raw(vec![Command::CreatePort { view, name: "a".into(), net, direction: PortDirection::InOut }])?;
    let base = sheet.base();
    sheet.session.generate_symbol(drawn, false, base, origin())?;
    // Under its name the netlist could mean the device or the cell, so it is not placed as a cell either.
    let base = sheet.base();
    let reason = reason_of(sheet.session.add_instance(sheet.view, drawn, placement("X1", 0, 0), base, origin()));
    assert!(reason.contains("cell \"nmos_core\" has a schematic, so it is not the PDK device of that name"), "{reason}");
    sheet.raw(vec![Command::PlaceInstance { view: sheet.view, master: drawn, name: "X1".into(), transform: at(0, 0) }])?;
    assert!(reason_of(sheet.set("X1", "w=1u")).contains("has a schematic, and such cells have no parameters"));
    Ok(())
}

/// The cells of the devices stay as they are when a project is bound to another version of its package.
#[test]
fn a_new_package_version_gives_the_lines_and_refuses_devices_that_changed() -> TestResult {
    let scratch = Scratch::new()?;
    let (mut session, _) = project(&scratch)?;
    let view = inverter(&mut session)?.view;
    let find = |session: &Session, name: &str| -> Result<CellId> {
        let library = session.database.libraries().find(|library| library.name == "example").unwrap().id;
        session.database.find_cell(library, name)
    };
    let (nmos, pmos) = (find(&session, "nmos_core")?, find(&session, "pmos_core")?);
    fn declared(session: &mut Session) -> &mut DeviceDef {
        session.technology.as_mut().unwrap().devices.iter_mut().find(|device| device.name == "nmos_core").unwrap()
    }
    for lock in [&mut session.technology.as_mut().unwrap().lock, session.technology_lock.as_mut().unwrap()] {
        lock.version = "2.0.0".into();
    }

    // Another model, another order of the same terminals, and a parameter that instances do not set yet.
    declared(&mut session).spice_model = "nmos_v2".into();
    declared(&mut session).terminals.reverse();
    let result = session.schematic_netlist(view)?;
    assert!(result.text.contains("PDK example 2.0.0 ") && result.text.contains("\nMN VSS VSS A Y nmos_v2 w=1u l=130n\n"), "{}", result.text);
    declared(&mut session).parameters.push("nf".into());
    let reason = reason_of(session.schematic_netlist(view));
    assert!(reason.contains("instance \"MN\": parameter \"nf\" is not set"), "{reason}");

    // Another name of a terminal: the cell is not that device any more, whichever way it is placed.
    declared(&mut session).terminals = ["drain", "gate", "source", "bulk"].map(String::from).to_vec();
    let mut sheet = Sheet { session: &mut session, view };
    let before = sheet.session.database.clone();
    let base = sheet.base();
    let refusals = [
        sheet.device("M3", "nmos_core", 5000, 0, "").map(drop),
        sheet.session.add_instance(view, nmos, placement("M3", 5000, 0), base, origin()).map(drop),
        sheet.session.schematic_netlist(view).map(drop),
    ];
    for refused in refusals {
        let reason = reason_of(refused);
        assert!(
            reason.contains("the symbol of cell \"nmos_core\" does not have the terminals of the device: pins too many [\"b\", \"d\""),
            "{reason}"
        );
    }
    assert_eq!(sheet.session.database, before);
    sheet.session.add_instance(view, pmos, placement("M3", 5000, 0), base, origin())?;
    Ok(())
}

/// An instance cannot be renamed, so one that no netlist could hold beside the others is not placed.
#[test]
fn a_part_whose_name_a_netlist_could_not_tell_apart_is_not_placed() -> TestResult {
    let scratch = Scratch::new()?;
    let (mut session, _) = project(&scratch)?;
    let big = inverter(&mut session)?.view().cell;
    let mut leaf = sheet(&mut session, "inv")?;
    leaf.device("M1", "nmos_core", 0, 0, "w=1u l=1u")?;
    let gate = leaf.pin("M1.g");
    leaf.port("G", PortDirection::Input, &gate)?;
    let (small, base) = (leaf.view().cell, leaf.base());
    leaf.session.generate_symbol(small, false, base, origin())?;

    let mut top = sheet(&mut session, "TOP")?;
    let place = |top: &mut Sheet<'_>, cell, name: &str, x| {
        let base = top.base();
        top.session.add_instance(top.view, cell, placement(name, x, 0), base, origin())
    };
    // Transistors are `M` lines, and `pmos_low_vt` is a subcircuit of the model library.
    top.device("1", "nmos_core", 0, 0, "w=1u l=1u")?;
    top.device("M2", "pmos_low_vt", 1000, 0, "w=1u l=1u")?;
    place(&mut top, big, "3", 2000)?;
    let before = top.session.database.clone();
    let refusals = [
        (top.device("m1", "pmos_core", 5000, 0, ""), "instances \"1\" and \"m1\" would be elements \"M1\" and \"m1\", one name in SPICE"),
        (top.device("XM2", "pmos_low_vt", 5000, 0, ""), "instances \"M2\" and \"XM2\" would be elements \"XM2\" and \"XM2\""),
        (place(&mut top, big, "xm2", 5000), "instances \"M2\" and \"xm2\" would be elements"),
        (place(&mut top, big, "X3", 5000), "instances \"3\" and \"X3\" would be elements"),
        (place(&mut top, small, "X4", 5000), "cells \"INV\" of library \"work\" and \"inv\" of library \"work\" would be subcircuits with one name"),
    ];
    for (refused, expected) in refusals {
        let reason = reason_of(refused);
        assert!(reason.contains(expected), "{reason}");
    }
    assert_eq!(top.session.database, before);
    // The same number on another letter is another name.
    top.device("X1", "gate_resistor", 5000, 0, "w=1u l=1u")?;
    top.device("2", "nmos_core", 6000, 0, "w=1u l=1u")?;
    let view = top.view;
    assert!(session.schematic_netlist(view).is_ok());

    // Without the package the letter of a device is unknown, and that of a cell is not.
    session.save()?;
    let mut without = Session::open(&session.dir)?;
    let mut top = Sheet { session: &mut without, view };
    assert!(reason_of(place(&mut top, big, "x3", 7000)).contains("one name in SPICE"));
    place(&mut top, big, "XM2", 7000)?;
    // What is there already blocks no other part, and the netlist still says it.
    session.execute(transaction(
        session.database.revision()?,
        vec![Command::PlaceInstance { view, master: small, name: "X9".into(), transform: at(9000, 0) }],
    ))?;
    let mut top = Sheet { session: &mut session, view };
    place(&mut top, big, "X10", 12000)?;
    assert!(reason_of(top.session.schematic_netlist(view)).contains("one name in SPICE"));
    Ok(())
}

#[test]
fn parameters_are_set_together_or_not_at_all() -> TestResult {
    let scratch = Scratch::new()?;
    let (mut session, _) = project(&scratch)?;
    let mut sheet = sheet(&mut session, "TOP")?;
    sheet.device("M1", "nmos_core", 0, 0, "l=130n")?;
    let before = sheet.session.database.clone();
    for (bad, expected) in [
        ("W=1u", "only [\"w\", \"l\", \"m\"]"),
        ("w=1M", "1M"),
        ("w={2*l}", "{2*l}"),
        ("ad=1p", "no parameter \"ad\""),
        ("m=2 m=2", "is given twice"),
        ("m=2 w=1u l=x", "\"l\""),
    ] {
        let reason = reason_of(sheet.set("M1", bad));
        assert!(reason.contains(expected), "{bad}: {reason}");
        assert_eq!(sheet.session.database, before, "{bad}");
    }
    sheet.set("M1", "w=1u m=2")?;
    let id = sheet.instance("M1");
    assert_eq!(sheet.view().instances.get(&id).unwrap().parameters, values("l=130n w=1u m=2"));
    let (base, entries) = (sheet.base(), sheet.session.audit_log()?.len());
    let same = sheet.set("M1", "m=2 w=1u")?;
    assert_eq!((same, sheet.base(), sheet.session.audit_log()?.len()), (ChangeSet { revision: base, ..ChangeSet::default() }, base, entries));
    // A cell of any library can have the name of a device, and is one.
    let foreign = reason_of(sheet.session.set_device_parameters(sheet.view, InstanceId(1), &values("w=1u"), base, origin()));
    assert!(foreign.contains("has no InstanceId(1)"), "{foreign}");
    Ok(())
}

#[test]
fn a_part_can_be_moved_away_and_put_back() -> TestResult {
    let scratch = Scratch::new()?;
    let (mut session, _) = project(&scratch)?;
    let mut sheet = inverter(&mut session)?;
    let view = sheet.view;
    let cards = |sheet: &Sheet<'_>| -> Result<Vec<netlist::Subcircuit>> { Ok(sheet.session.schematic_netlist(view)?.netlist.subcircuits) };
    let (netlist, drawn) = (cards(&sheet)?, content(sheet.session));
    // The label VSS is on a wire, so it keeps its meaning.
    sheet.move_to("MN", at(5000, 0), PinTouch::Refuse)?;
    assert_eq!(sheet.nets()?, ["-: MN.d", "-: MN.g", "-: MN.s", "-: MN.b", "Y: MP.d", "A: MP.g", "VDD: MP.s MP.b", "VSS:"]);
    let before = sheet.session.database.clone();
    let reason = reason_of(sheet.move_to("MN", at(0, 0), PinTouch::Refuse));
    assert!(reason.contains("pin \"d\" of instance \"MN\" at (0, 200)") && reason.contains("not asked for"), "{reason}");
    assert_eq!(sheet.session.database, before);
    sheet.move_to("MN", at(0, 0), PinTouch::Connect)?;
    assert_eq!((cards(&sheet)?, content(sheet.session)), (netlist, drawn));
    let base = sheet.base();
    assert_eq!(sheet.move_to("MN", at(0, 0), PinTouch::Refuse)?, ChangeSet { revision: base, ..ChangeSet::default() });
    Ok(())
}

#[test]
fn a_move_takes_dots_that_do_nothing_and_leaves_no_such_label() -> TestResult {
    let scratch = Scratch::new()?;
    let (mut session, _) = project(&scratch)?;
    let mut sheet = sheet(&mut session, "TOP")?;
    sheet.device("M1", "nmos_core", 0, 0, "")?;
    sheet.wire(&free(0, 200), &free(0, 400))?;
    sheet.junction(&free(0, 200))?;
    let far = sheet.raw_item(&Item::Junction(p(9, 9)))?;
    let before = content(sheet.session);
    sheet.move_to("M1", at(1000, 0), PinTouch::Refuse)?;
    assert_eq!(sheet.dots(), [p(9, 9)], "what did nothing before is not this edit's to remove");
    sheet.session.undo()?.ok_or("nothing to undo")?;
    assert_eq!(content(sheet.session), before);
    let gate = sheet.pin("M1.g");
    sheet.label("G", &gate)?;
    let label = *sheet.view().shapes.keys().last().ok_or("no label")?;
    let before = sheet.session.database.clone();
    let reason = reason_of(sheet.move_to("M1", at(1000, 0), PinTouch::Refuse));
    assert_eq!(reason, format!("label {} \"G\" at (-200, 0) would be on nothing; remove it as well", label.0));
    assert_eq!(sheet.session.database, before);
    // With the part, the label has to go too.
    let part = SchematicObject::Instance(sheet.instance("M1"));
    assert!(reason_of(sheet.remove(&[part])).contains(&format!("label {} \"G\"", label.0)));
    sheet.remove(&[part, SchematicObject::Shape(label)])?;
    assert_eq!(sheet.dots(), [p(9, 9)]);
    assert!(sheet.view().shapes.contains_key(&far));
    Ok(())
}

/// Every subset of the objects of a drawing with a T of wires, a dot, two labels, a port and two parts.
#[test]
fn whatever_can_be_removed_leaves_a_drawing_that_means_something() -> TestResult {
    let scratch = Scratch::new()?;
    let (mut session, _) = project(&scratch)?;
    let mut sheet = sheet(&mut session, "TOP")?;
    sheet.device("M1", "nmos_core", 0, 0, "")?;
    sheet.device("M2", "nmos_core", 0, 1000, "")?;
    let (from, to) = (sheet.pin("M1.d"), sheet.pin("M2.s"));
    sheet.wire(&from, &to)?;
    sheet.wire(&free(0, 500), &free(300, 500))?;
    sheet.port("OUT", PortDirection::Output, &free(300, 500))?;
    let gate = sheet.pin("M2.g");
    sheet.label("IN", &gate)?;
    let view = sheet.view();
    let instances = view.instances.keys().map(|&id| SchematicObject::Instance(id));
    let objects: Vec<_> = instances
        .chain(view.ports.keys().map(|&id| SchematicObject::Port(id)))
        .chain(view.shapes.keys().map(|&id| SchematicObject::Shape(id)))
        .collect();
    assert_eq!(objects.len(), 8);
    let whole = content(sheet.session);
    let mut refused = 0;
    for subset in 1_usize..1 << objects.len() {
        let picked: Vec<_> = objects.iter().enumerate().filter(|(index, _)| subset >> index & 1 == 1).map(|(_, &object)| object).collect();
        if let Err(refusal) = sheet.remove(&picked) {
            assert!(refusal.to_string().contains("would be on nothing"), "{refusal}");
            assert_eq!(content(sheet.session), whole, "{picked:?}");
            refused += 1;
            continue;
        }
        let nets = sheet.session.schematic_nets(sheet.view)?;
        assert!(nets.loose.is_empty(), "{picked:?} leaves {:?}", nets.loose);
        let left = sheet.view();
        for object in picked {
            assert!(match object {
                SchematicObject::Instance(id) => !left.instances.contains_key(&id),
                SchematicObject::Port(id) => !left.ports.contains_key(&id),
                SchematicObject::Shape(id) => !left.shapes.contains_key(&id),
            });
        }
        sheet.session.undo()?.ok_or("nothing to undo")?;
    }
    // `IN` stands on a pin only, and `OUT` at the free end of a wire: a quarter of the subsets takes the one
    // from under its label, and a quarter the other.
    assert_eq!(refused, 64 + 64 - 16);
    Ok(())
}

#[test]
fn a_drawing_that_cannot_be_read_can_only_be_repaired() -> TestResult {
    let scratch = Scratch::new()?;
    let (mut session, _) = project(&scratch)?;
    let mut sheet = inverter(&mut session)?;
    let whole = content(sheet.session);
    let made = sheet.raw(vec![Command::AddShape { view: sheet.view, layer: LayerId(1), geometry: Geometry::Rect(rect(0, 0, 1, 1)) }])?;
    let [Created::Shape(bad)] = made[..] else { return Err("no shape".into()) };
    let before = sheet.session.database.clone();
    let place = free(0, 300);
    let edits = [
        sheet.wire(&place, &free(0, 1000)),
        sheet.label("n", &place),
        sheet.junction(&place),
        sheet.port("n", PortDirection::Input, &place),
        sheet.device("M3", "nmos_core", 5000, 0, ""),
        sheet.move_to("MN", at(5000, 0), PinTouch::Connect),
        sheet.set("MN", "m=2"),
    ];
    for edit in edits {
        let reason = reason_of(edit);
        assert!(reason.contains(&format!("{bad:?} in a Schematic view: layer 1 has no meaning there")), "{reason}");
    }
    assert!(sheet.session.run_erc(sheet.view).is_err() && sheet.session.schematic_nets(sheet.view).is_err());
    assert_eq!(sheet.session.database, before);
    assert!(reason_of(sheet.remove(&[SchematicObject::Shape(ShapeId(bad.0 + 1))])).contains("no shape"));
    sheet.remove(&[SchematicObject::Shape(bad)])?;
    assert_eq!(content(sheet.session), whole);
    sheet.wire(&free(400, 300), &free(600, 300))?;
    Ok(())
}

#[test]
fn a_symbol_is_replaced_only_on_request_and_never_under_a_part() -> TestResult {
    let scratch = Scratch::new()?;
    let (mut session, _) = project(&scratch)?;
    let mut sheet = inverter(&mut session)?;
    let (cell, view) = (sheet.view().cell, sheet.view);
    let base = sheet.base();
    let same = sheet.session.generate_symbol(cell, false, base, origin())?;
    assert_eq!(same, ChangeSet { revision: base, ..ChangeSet::default() });
    // A parent with a wire on input A.
    let base = sheet.base();
    sheet.session.create_schematic(LIBRARY, "BUF", base, origin())?;
    let parent = sheet.session.find_schematic(LIBRARY, "BUF")?;
    let base = sheet.base();
    sheet.session.add_instance(parent, cell, placement("X1", 0, 0), base, origin())?;
    let base = sheet.base();
    sheet.session.draw_wire(parent, &free(-200, 200), &free(-400, 200), base, origin())?;

    sheet.port("B", PortDirection::Input, &free(5000, 0)).err().ok_or("a port needs something to be on")?;
    sheet.wire(&free(5000, 0), &free(5200, 0))?;
    sheet.port("B", PortDirection::Input, &free(5000, 0))?;
    let before = sheet.session.database.clone();
    let base = sheet.base();
    let kept = reason_of(sheet.session.generate_symbol(cell, false, base, origin()));
    assert!(kept.contains("has another symbol"), "{kept}");
    let moved = reason_of(sheet.session.generate_symbol(cell, true, base, origin()));
    assert!(moved.contains("cell \"BUF\"") && moved.contains("instance \"X1\"") && moved.contains("connected differently"), "{moved}");
    assert_eq!(sheet.session.database, before);

    let mut top = Sheet { session: &mut *sheet.session, view: parent };
    let part = SchematicObject::Instance(top.instance("X1"));
    top.remove(&[part])?;
    let base = sheet.base();
    sheet.session.generate_symbol(cell, true, base, origin())?;
    let symbol = sheet.session.symbol(cell)?;
    assert_eq!(symbol.pins.iter().map(|pin| pin.name.as_str()).collect::<Vec<_>>(), ["A", "Y", "VDD", "VSS", "B"]);
    assert_eq!(sheet.session.symbol(cell)?, siliconcraft_schematic::generate_symbol(&sheet.session.database, cell)?);
    assert!(sheet.session.schematic_nets(view).is_ok());

    // Whatever is in the old view goes, and a net record that would make the new symbol unreadable refuses it.
    let symbol_view = sheet.session.database.find_view(cell, ViewKind::Symbol)?.unwrap();
    let master = sheet.view().instances.values().next().unwrap().master;
    sheet.raw(vec![Command::PlaceInstance { view: symbol_view, master, name: "I1".into(), transform: at(0, 0) }])?;
    assert!(reason_of(sheet.session.symbol(cell)).contains("places instance \"I1\""));
    let base = sheet.base();
    sheet.session.generate_symbol(cell, true, base, origin())?;
    assert_eq!(sheet.session.symbol(cell)?, symbol);
    let mut parts = sheet.session.database.to_parts();
    parts.views.iter_mut().find(|view| view.id == symbol_view).unwrap().nets.values_mut().next().unwrap().global = true;
    let good = std::mem::replace(&mut sheet.session.database, Database::from_parts(parts)?);
    let base = sheet.base();
    let reason = reason_of(sheet.session.generate_symbol(cell, true, base, origin()));
    assert!(reason.contains("the symbol of cell \"INV\"") && reason.contains("is global"), "{reason}");
    sheet.session.database = good;

    // A cell without a symbol cannot be placed, unless a command does it without these checks. Its first
    // symbol makes that schematic readable.
    let mut leaf = self::sheet(&mut session, "LEAF")?;
    leaf.device("M1", "nmos_core", 0, 0, "")?;
    let gate = leaf.pin("M1.g");
    leaf.port("G", PortDirection::Input, &gate)?;
    let (cell, base) = (leaf.view().cell, leaf.base());
    assert!(reason_of(session.add_instance(parent, cell, placement("X2", 0, 0), base, origin())).contains("has no symbol"));
    let raw = Command::PlaceInstance { view: parent, master: cell, name: "X2".into(), transform: at(9000, 0) };
    session.execute(transaction(base, vec![raw]))?;
    assert!(session.schematic_nets(parent).is_err());
    session.generate_symbol(cell, false, session.database.revision()?, origin())?;
    assert!(session.schematic_nets(parent).is_ok());
    Ok(())
}

/// The inverter of the README in one draft, by the names of its parts.
fn draw_inverter(draft: &mut SchematicDraft<'_>) -> Result<()> {
    use PortDirection::{Ground, Input, Output, Supply};
    draft.add_device("nmos_core", &values("w=1u l=130n"), &placement("MN", 0, 0))?;
    draft.add_device("pmos_core", &values("l=130n w=2u"), &placement("MP", 0, 600))?;
    let pin = |draft: &SchematicDraft<'_>, name: &str| -> Result<Anchor> {
        let (instance, pin) = name.split_once('.').unwrap();
        let instance = draft.view()?.instances.values().find(|placed| placed.name == instance).unwrap().id;
        Ok(Anchor::Pin(PinRef { instance, pin: pin.to_owned() }))
    };
    for (from, to) in [("MN.d", "MP.d"), ("MN.g", "MP.g"), ("MP.s", "MP.b"), ("MN.s", "MN.b")] {
        let (from, to) = (pin(draft, from)?, pin(draft, to)?);
        draft.draw_wire(&from, &to)?;
    }
    draft.draw_wire(&free(0, 300), &free(400, 300))?;
    draft.draw_wire(&free(-200, 300), &free(-400, 300))?;
    let (vdd, vss) = (pin(draft, "MP.s")?, pin(draft, "MN.s")?);
    for (name, direction, at) in [("A", Input, &free(-400, 300)), ("Y", Output, &free(400, 300)), ("VDD", Supply, &vdd), ("VSS", Ground, &vss)] {
        draft.add_port(name, direction, at)?;
    }
    draft.generate_symbol(false)
}

#[test]
fn a_draft_draws_what_the_single_edits_draw_and_is_one_step() -> TestResult {
    let (one, many) = (Scratch::new()?, Scratch::new()?);
    let (mut drafted, _) = project(&one)?;
    let (mut single, _) = project(&many)?;
    inverter(&mut single)?;

    drafted.create_schematic(LIBRARY, "INV", Revision(1), origin())?;
    let view = drafted.find_schematic(LIBRARY, "INV")?;
    let (empty, entries, base) = (content(&drafted), drafted.audit_log()?.len(), drafted.database.revision()?);
    assert!(matches!(drafted.draft_schematic(view, Revision(1)), Err(Refusal::Conflict { .. })));
    let mut draft = drafted.draft_schematic(view, base)?;
    draw_inverter(&mut draft)?;
    let transaction = draft.into_transaction(Some("Draw an inverter".into()), origin())?;
    assert_eq!(content(&drafted), empty, "a draft changes nothing");
    drafted.execute(transaction)?;
    assert_eq!(drafted.database, single.database);
    let log = drafted.audit_log()?;
    assert_eq!((log.len(), log[entries].label.as_str()), (entries + 1, "Draw an inverter"));
    drafted.undo()?.ok_or("nothing to undo")?;
    assert_eq!(content(&drafted), empty);
    Ok(())
}

fn transaction_of_a_layout(database: &Database, view: ViewId) -> Result<Transaction> {
    Ok(transaction(database.revision()?, vec![Command::AddView { cell: database.view(view)?.cell, kind: ViewKind::Layout }]))
}

#[test]
fn a_draft_goes_on_after_a_refused_edit_as_if_it_had_not_been_asked() -> TestResult {
    let scratch = Scratch::new()?;
    let (mut session, _) = project(&scratch)?;
    session.create_schematic(LIBRARY, "INV", Revision(1), origin())?;
    let view = session.find_schematic(LIBRARY, "INV")?;
    let base = session.database.revision()?;
    let mut clean = session.draft_schematic(view, base)?;
    let nmos = clean.add_device("nmos_core", &[], &placement("M1", 0, 0))?;
    let mut tried = clean.clone();
    // Each of these has run some of its commands when it is refused.
    assert!(reason_of(tried.add_device("nmos_core", &values("w=1u"), &placement("M2", 0, 0))).contains("would be connected to"));
    assert!(reason_of(tried.add_port("d[0]", PortDirection::Input, &free(0, 200))).contains("buses are not supported"));
    assert!(reason_of(tried.remove_from_schematic(&[SchematicObject::Instance(nmos), SchematicObject::Instance(nmos)])).contains("named twice"));
    assert!(reason_of(tried.draw_wire(&free(0, 200), &free(0, 200))).contains("both ends"));
    assert!(reason_of(tried.generate_symbol(false)).contains("no ports"));
    for draft in [&mut clean, &mut tried] {
        draft.draw_wire(&free(0, 200), &free(0, 400))?;
        draft.add_port("D", PortDirection::InOut, &free(0, 400))?;
    }
    assert_eq!(tried.design(), clean.design());
    assert_eq!(tried.view()?.instances.len(), 1);
    let transaction = tried.into_transaction(None, origin())?;
    assert_eq!((transaction.base, transaction.label.as_str()), (base, "Make 3 edits of a schematic"));
    assert_eq!(transaction, clean.into_transaction(None, origin())?);

    let mut single = session.draft_schematic(view, base)?;
    single.add_device("nmos_core", &[], &placement("M1", 0, 0))?;
    assert_eq!(single.into_transaction(None, origin())?.label, "Place device \"M1\" of \"nmos_core\"");

    let empty = session.draft_schematic(view, base)?.into_transaction(None, origin())?;
    assert_eq!(session.execute(empty)?.revision, base, "a draft without edits is no step");
    let layout = session.execute(transaction_of_a_layout(&session.database, view)?)?;
    let [Created::View(layout)] = layout.created[..] else { return Err("no view".into()) };
    let kind = reason_of(session.draft_schematic(layout, session.database.revision()?).map(drop));
    assert!(kind.contains("is a Layout view, expected a schematic"), "{kind}");
    Ok(())
}

#[test]
fn the_pins_of_a_device_are_known_before_its_first_use_and_follow_its_cell() -> TestResult {
    let scratch = Scratch::new()?;
    let (mut session, _) = project(&scratch)?;
    let places = |session: &Session| -> Result<Vec<(String, Point)>> {
        Ok(session.device_pins("nmos_core")?.into_iter().map(|pin| (pin.name, pin.at)).collect())
    };
    let generated: Vec<_> = [("d", p(0, 200)), ("g", p(-200, 0)), ("s", p(0, -200)), ("b", p(200, 0))].map(|(name, at)| (name.to_owned(), at)).into();
    assert_eq!(places(&session)?, generated);
    assert!(session.device_pins("nch").is_err());
    let mut sheet = sheet(&mut session, "TOP")?;
    sheet.device("M1", "nmos_core", 0, 0, "")?;
    assert_eq!(places(&session)?, generated);

    // Its symbol can be redrawn, and the next part has the new pins.
    let library = session.database.libraries().find(|library| library.name == "example").ok_or("no library")?.id;
    let cell = session.database.find_cell(library, "nmos_core")?;
    let symbol = session.database.find_view(cell, ViewKind::Symbol)?.ok_or("no symbol")?;
    let is_gate = |shape: &&siliconcraft_database::Shape| matches!(&shape.geometry, Geometry::Label { text, .. } if text == "g");
    let gate = session.database.view(symbol)?.shapes.values().find(is_gate).ok_or("no gate")?.id;
    let moved = Command::SetShapeGeometry { view: symbol, shape: gate, geometry: Geometry::Label { at: p(-400, 0), text: "g".into() } };
    session.execute(transaction(session.database.revision()?, vec![moved]))?;
    assert_eq!(places(&session)?[1], ("g".to_owned(), p(-400, 0)));

    let locked = Session::open(&session.dir)?;
    assert!(reason_of(locked.device_pins("nmos_core")).contains("installed PDK"));
    Ok(())
}

#[test]
fn only_faults_that_stop_a_netlist_are_named_as_such() -> TestResult {
    let scratch = Scratch::new()?;
    let (mut session, _) = project(&scratch)?;
    let mut sheet = inverter(&mut session)?;
    // A wire to nowhere breaks a rule, and the netlist is written all the same.
    sheet.wire(&free(5000, 0), &free(5200, 0))?;
    assert_eq!(sheet.session.netlist_faults(sheet.view)?, []);
    assert!(sheet.session.schematic_netlist(sheet.view).is_ok());
    let label = sheet.raw_item(&Item::Label { at: p(7000, 7000), name: "lost".into() })?;
    let faults = sheet.session.netlist_faults(sheet.view)?;
    assert_eq!(
        faults.iter().map(|fault| (fault.rule, &fault.objects[..])).collect::<Vec<_>>(),
        [(ErcRule::LooseLabel, &[ErcObject::Shape(label)][..])]
    );
    assert!(sheet.session.schematic_netlist(sheet.view).is_err());
    // No package is needed.
    let view = sheet.view;
    session.save()?;
    assert_eq!(Session::open(&session.dir)?.netlist_faults(view)?, faults);
    Ok(())
}
