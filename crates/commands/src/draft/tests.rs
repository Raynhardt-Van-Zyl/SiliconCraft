use proptest::prelude::*;
use siliconcraft_database::{CellId, Geometry, InstanceId, LibraryId, NetId, PortDirection, ShapeId, ViewId, ViewKind};
use siliconcraft_geometry::{Point, Rect, Transform};
use siliconcraft_pdk::LayerId;

use super::*;
use crate::{History, LayoutDefinition, LayoutPlacement};

fn rect(width: i64) -> Geometry {
    Geometry::Rect(Rect { min: Point::default(), max: Point { x: width, y: 1 } })
}

fn is_refused<T: std::fmt::Debug>(result: Result<T>, from: &str) -> bool {
    matches!(&result, Err(Refusal::Invalid { what, reason }) if *what == from && reason.contains("was refused"))
}

#[test]
fn a_later_command_names_what_an_earlier_one_created() -> Result<()> {
    let mut database = Database::new()?;
    let library = database.create_library("lib")?;
    let cell = database.create_cell(library, "inv")?;
    let view = database.add_view(cell, ViewKind::Schematic)?;
    let before = database.clone();

    let mut draft = Draft::new(&database)?;
    let [Created::Net(net)] = draft.run(Command::CreateNet { view, name: "A".into() })?[..] else { panic!("expected one net") };
    let [Created::Port(port)] = draft.run(Command::CreatePort { view, name: "A".into(), net, direction: PortDirection::Input })?[..] else {
        panic!("expected one port");
    };
    assert_eq!(draft.design().view(view)?.ports.get(&port).unwrap().net, net);
    assert_eq!(database, before, "trying commands leaves the database alone");

    let tried = draft.design().clone();
    let transaction = draft.into_transaction("add port A".into(), Origin::Person)?;
    assert_eq!((transaction.base, transaction.commands.len()), (before.revision()?, 2));
    let mut history = History::new()?;
    let changes = history.commit(&mut database, transaction)?;
    assert_eq!(changes.created, [Created::Net(net), Created::Port(port)]);
    assert_eq!(database, tried);
    assert!(history.undo(&mut database, Origin::Person)?.is_some());
    assert!(!history.can_undo(), "both commands are one step");
    Ok(())
}

#[test]
fn a_draft_with_a_refused_command_is_of_no_further_use() -> Result<()> {
    let mut database = Database::new()?;
    let library = database.create_library("lib")?;
    // The first cell exists on the copy when the placement in it is refused.
    let half = LayoutDefinition {
        name: "HALF".into(),
        shapes: vec![],
        placements: vec![LayoutPlacement { name: "i".into(), master: 7, transform: Transform::default(), array: None }],
    };
    let mut draft = Draft::new(&database)?;
    draft.run(Command::CreateCell { library, name: "a".into() })?;
    assert!(draft.run(Command::AppendLayouts { library, layouts: vec![half] }).is_err());
    assert!(draft.design().find_cell(library, "HALF").is_ok());
    assert!(is_refused(draft.run(Command::CreateCell { library, name: "b".into() }), "commands::Draft::run"));
    assert!(is_refused(draft.into_transaction("half".into(), Origin::Person), "commands::Draft::into_transaction"));
    Ok(())
}

#[test]
fn a_draft_of_an_older_revision_does_not_commit() -> Result<()> {
    let mut database = Database::new()?;
    let mut history = History::new()?;
    let mut draft = Draft::new(&database)?;
    draft.run(Command::CreateLibrary { name: "late".into() })?;
    let first = Draft::new(&database).and_then(|mut draft| {
        draft.run(Command::CreateLibrary { name: "first".into() })?;
        draft.into_transaction("first".into(), Origin::Person)
    })?;
    history.commit(&mut database, first)?;
    let before = database.clone();
    let late = history.commit(&mut database, draft.into_transaction("late".into(), Origin::Person)?);
    assert!(matches!(late, Err(Refusal::Conflict { .. })));
    assert_eq!(database, before);
    Ok(())
}

/// What a random command does. `a`, `b` and `c` pick among the objects that the draft then holds.
#[derive(Debug, Clone, Copy)]
struct Op {
    kind: u8,
    a: usize,
    b: usize,
    c: u8,
}

impl Op {
    fn command(self, design: &Database) -> Command {
        fn pick<T: Copy>(ids: &[T], at: usize, missing: T) -> T {
            // One past the end is an object that does not exist.
            ids.get(at % (ids.len() + 1)).copied().unwrap_or(missing)
        }
        const MISSING: u64 = u64::MAX;
        let parts = design.to_parts();
        let libraries: Vec<_> = parts.libraries.iter().map(|library| library.id).collect();
        let cells: Vec<_> = parts.cells.iter().map(|cell| cell.id).collect();
        let views: Vec<_> = parts.views.iter().map(|view| view.id).collect();
        let (library, cell, view) =
            (pick(&libraries, self.a, LibraryId(MISSING)), pick(&cells, self.b, CellId(MISSING)), pick(&views, self.a, ViewId(MISSING)));
        let held = design.view(view).ok();
        let shapes: Vec<_> = held.iter().flat_map(|view| view.shapes.keys().copied()).collect();
        let instances: Vec<_> = held.iter().flat_map(|view| view.instances.keys().copied()).collect();
        let nets: Vec<_> = held.iter().flat_map(|view| view.nets.keys().copied()).collect();
        let ports: Vec<_> = held.iter().flat_map(|view| view.ports.keys().copied()).collect();
        let name = format!("n{}", self.c);
        let instance = pick(&instances, self.b, InstanceId(MISSING));
        let moved = Transform { offset: Point { x: i64::from(self.c), y: 0 }, ..Transform::default() };
        match self.kind {
            0 => Command::CreateLibrary { name },
            1 => Command::CreateCell { library, name },
            2 => Command::AddView { cell, kind: if self.c.is_multiple_of(2) { ViewKind::Schematic } else { ViewKind::Layout } },
            3 | 4 => Command::AddShape { view, layer: LayerId(1), geometry: rect(i64::from(self.c)) },
            5 => Command::RemoveShape { view, shape: pick(&shapes, self.b, ShapeId(MISSING)) },
            6 | 7 => Command::PlaceInstance { view, master: cell, name, transform: moved },
            8 => Command::MoveInstance { view, instance, transform: moved },
            9 => Command::RemoveInstance { view, instance },
            10 => Command::SetParameter { view, instance, name, value: "1".into() },
            11 => Command::CreateNet { view, name },
            12 => Command::CreatePort { view, name, net: pick(&nets, self.b, NetId(MISSING)), direction: PortDirection::Input },
            13 => Command::RemovePort { view, port: pick(&ports, self.b, siliconcraft_database::PortId(MISSING)) },
            14 => {
                let schematics = parts.views.iter().filter(|view| view.kind == ViewKind::Schematic);
                let drawn: Vec<_> = schematics.flat_map(|view| view.instances.keys().map(|&instance| (view.cell, instance))).collect();
                let (parent, placed_for) = pick(&drawn, self.b, (CellId(MISSING), InstanceId(MISSING)));
                let layout = design.find_view(parent, ViewKind::Layout).ok().flatten();
                Command::PlaceFor { view: layout.unwrap_or(view), master: cell, placed_for, transform: moved }
            }
            _ => {
                let placements = vec![LayoutPlacement { name: "i".into(), master: self.b % 3, transform: moved, array: None }];
                let layout = |name: String, placements| LayoutDefinition { name, shapes: vec![(LayerId(1), rect(2))], placements };
                Command::AppendLayouts { library, layouts: vec![layout(format!("{name}a"), vec![]), layout(format!("{name}b"), placements)] }
            }
        }
    }
}

fn op() -> impl Strategy<Value = Op> {
    (0u8..16, 0usize..8, 0usize..8, 0u8..6).prop_map(|(kind, a, b, c)| Op { kind, a, b, c })
}

proptest! {
    /// Drafts of random commands, on a design that earlier drafts, undo and redo built: the ids of `run` are
    /// those of the commit, and the committed design is the one the draft showed.
    #[test]
    fn a_commit_creates_what_the_draft_said(drafts in prop::collection::vec((prop::collection::vec(op(), 1..8), 0u8..4), 1..12)) {
        let mut database = Database::new()?;
        let mut history = History::new()?;
        let start = ["lib", "other"].into_iter().try_fold(Draft::new(&database)?, |mut draft, name| {
            let [Created::Library(library)] = draft.run(Command::CreateLibrary { name: name.into() })?[..] else { panic!("no library") };
            let [Created::Cell(cell)] = draft.run(Command::CreateCell { library, name: name.into() })?[..] else { panic!("no cell") };
            draft.run(Command::AddView { cell, kind: ViewKind::Schematic })?;
            Ok::<_, Refusal>(draft)
        })?;
        history.commit(&mut database, start.into_transaction("start".into(), Origin::Person)?)?;
        for (ops, travel) in drafts {
            let before = database.clone();
            let mut draft = Draft::new(&database)?;
            let mut created = Vec::new();
            for op in ops {
                let command = op.command(draft.design());
                let good = draft.clone();
                match draft.run(command.clone()) {
                    Ok(ids) => {
                        prop_assert!(command.validate(good.design()).is_ok());
                        created.extend(ids);
                    }
                    Err(_) => {
                        prop_assert!(command.validate(good.design()).is_err());
                        prop_assert!(is_refused(draft.run(command), "commands::Draft::run"));
                        prop_assert!(is_refused(draft.into_transaction("x".into(), Origin::Person), "commands::Draft::into_transaction"));
                        draft = good;
                    }
                }
            }
            prop_assert_eq!(&database, &before);
            let shown = draft.design().clone();
            let changes = history.commit(&mut database, draft.into_transaction("draft".into(), Origin::Person)?)?;
            prop_assert_eq!(changes.created, created);
            prop_assert_eq!(&database, &shown);
            // Undo gives back the content but not the counters, so the next draft starts from other ids.
            if travel > 0 {
                history.undo(&mut database, Origin::Person)?;
            }
            if travel > 1 {
                history.redo(&mut database, Origin::Person)?;
            }
        }
    }
}
