//! What undo keeps, how much memory that takes, and that every earlier design comes back as it was.

use proptest::prelude::*;
use proptest::sample::Index;
use siliconcraft_database::Shape;
use siliconcraft_geometry::{Path, PathEnd, Polygon};

use super::plain::Plain;
use super::*;

const MISSING: u64 = u64::MAX;

fn commit(history: &mut History, database: &mut Database, commands: Vec<Command>) -> Result<ChangeSet> {
    let transaction = transaction(database, "edit", commands)?;
    history.commit(database, transaction)
}

fn undo_all(history: &mut History, database: &mut Database) -> Result<usize> {
    let mut undone = 0;
    while history.undo(database, Origin::Person)?.is_some() {
        undone += 1;
    }
    Ok(undone)
}

/// A square of its own for each index, `by` further to the right.
fn square(index: usize, by: i64) -> Geometry {
    let min = Point { x: (index % 100) as i64 * 20 + by, y: (index / 100) as i64 * 20 };
    Geometry::Rect(Rect { min, max: Point { x: min.x + 10, y: min.y + 10 } })
}

/// A view with this many squares, made outside a history.
fn squares(count: usize) -> Result<(Database, ViewId, Vec<ShapeId>)> {
    let mut database = Database::new()?;
    let library = database.create_library("lib")?;
    let cell = database.create_cell(library, "squares")?;
    let view = database.add_view(cell, ViewKind::Layout)?;
    let shapes = (0..count).map(|index| database.insert_shape(view, METAL1, square(index, 0))).collect::<Result<_>>()?;
    Ok((database, view, shapes))
}

impl History {
    /// Check the bytes that every step carries against its two states, whichever way the design has moved since.
    fn assert_bytes(&self, database: &Database) {
        let own = |step: &Step| {
            let lists = step.label.capacity() + 8 * step.cells.capacity() + 8 * step.views.capacity();
            size_of::<Step>() + 96 + lists
        };
        let later = self.undo.iter().skip(1).map(|step| &step.state).chain([database]);
        for (step, later) in self.undo.iter().zip(later) {
            assert_eq!(step.bytes, step.state.bytes_beside(later) + own(step), "to undo {:?}", step.label);
        }
        // The last step to redo is the next, and its state is the later one.
        let earlier = self.redo.iter().skip(1).map(|step| &step.state).chain([database]);
        for (step, earlier) in self.redo.iter().zip(earlier) {
            assert_eq!(step.bytes, earlier.bytes_beside(&step.state) + own(step), "to redo {:?}", step.label);
        }
        assert_eq!(self.reach().undo_bytes, self.undo.iter().map(|step| step.bytes).sum::<usize>());
    }
}

/// The state before each edit holds a text of a known size, and the text takes nearly all of its step.
#[test]
fn the_oldest_steps_go_when_all_of_them_hold_too_much() -> Result<()> {
    let (mut history, mut database) = (History::new()?, Database::new()?);
    let (_, view) = setup(&mut history, &mut database)?;
    let label = |size: usize| Geometry::Label { at: Point { x: 0, y: 0 }, text: "x".repeat(size) };
    let shape = database.insert_shape(view, METAL1, label(40_000))?;
    history.most_bytes = 100_000;
    let mut kept = Vec::new();
    // Each edit leaves behind the text of the one before it: 40, 50, 30, 150 and 5 parts of a limit of 100.
    for (next, left) in [(50_000, 40), (30_000, 50), (150_000, 30), (5_000, 150), (1, 5)] {
        commit(&mut history, &mut database, vec![Command::SetShapeGeometry { view, shape, geometry: label(next) }])?;
        history.assert_bytes(&database);
        let steps: Vec<_> = history.undo.iter().map(|step| step.bytes / 1000).collect();
        assert!(steps.last().is_some_and(|&bytes| (left..left + 3).contains(&bytes)), "{steps:?}");
        let reach = history.reach();
        assert!(reach.undo_bytes <= history.most_bytes.max(history.undo[history.undo.len() - 1].bytes));
        kept.push((reach.undo_steps, reach.dropped_by_size, reach.dropped_by_count));
    }
    assert_eq!(kept, [(1, 0, 0), (2, 0, 0), (2, 1, 0), (1, 3, 0), (1, 4, 0)]);
    assert_eq!(undo_all(&mut history, &mut database)?, 1);
    assert_eq!(database.view(view)?.shapes.get(&shape).map(|shape| &shape.geometry), Some(&label(5_000)));

    // Steps that hold exactly as much as the limit all stay, and one byte less is too little for them.
    let edit = || vec![Command::SetShapeGeometry { view, shape, geometry: label(6) }];
    let with_limit = |most_bytes: usize| -> Result<UndoReach> {
        let (mut trial, mut design) = (History { most_bytes, ..history.clone() }, database.clone());
        commit(&mut trial, &mut design, edit())?;
        commit(&mut trial, &mut design, vec![Command::SetShapeLayer { view, shape, layer: LayerId(9) }])?;
        Ok(trial.reach())
    };
    let all = with_limit(usize::MAX)?;
    assert_eq!((all.undo_steps, with_limit(all.undo_bytes)?), (2, all));
    assert_eq!(with_limit(all.undo_bytes - 1)?.undo_steps, 1);

    history.most_bytes = 0;
    for size in [7, 8] {
        commit(&mut history, &mut database, vec![Command::SetShapeGeometry { view, shape, geometry: label(size) }])?;
    }
    assert_eq!(undo_all(&mut history, &mut database)?, 1, "the last transaction can always be undone");
    assert_eq!(database.view(view)?.shapes.get(&shape).map(|shape| &shape.geometry), Some(&label(7)));
    Ok(())
}

#[test]
fn undo_keeps_the_last_200_steps() -> Result<()> {
    let (mut database, view, shapes) = squares(3)?;
    let mut history = History::new()?;
    for step in 0..UNDO_LIMIT + 5 {
        let edit = Command::SetShapeGeometry { view, shape: shapes[0], geometry: square(0, 1 + step as i64) };
        commit(&mut history, &mut database, vec![edit])?;
        assert_eq!(history.reach().dropped_by_count, (step + 1).saturating_sub(UNDO_LIMIT));
    }
    let reach = history.reach();
    assert_eq!((reach.undo_steps, reach.redo_steps, reach.dropped_by_count, reach.dropped_by_size), (UNDO_LIMIT, 0, 5, 0));
    assert_eq!(undo_all(&mut history, &mut database)?, UNDO_LIMIT);
    assert_eq!(database.view(view)?.shapes.get(&shapes[0]).map(|shape| &shape.geometry), Some(&square(0, 5)));
    let reach = history.reach();
    assert_eq!((reach.undo_steps, reach.redo_steps, reach.undo_bytes, reach.dropped_by_count), (0, UNDO_LIMIT, 0, 5));
    assert_eq!((UNDO_BYTES, history.most_bytes), (1 << 30, 1 << 30));
    Ok(())
}

#[test]
fn a_person_is_told_why_undo_ends() {
    let told = |dropped_by_count, dropped_by_size| UndoReach { dropped_by_count, dropped_by_size, ..UndoReach::default() }.explanation();
    assert_eq!(told(0, 0), None);
    assert_eq!(told(1, 0).as_deref(), Some("1 earlier edit can no longer be undone: undo keeps at most 200 edits"));
    assert_eq!(told(5, 0).as_deref(), Some("5 earlier edits can no longer be undone: undo keeps at most 200 edits"));
    let with_size = "3 earlier edits can no longer be undone: undo keeps at most 200 edits and about 1 GiB of earlier states";
    assert_eq!(told(1, 2).as_deref(), Some(with_size));
}

/// The limits took five steps here, and a change from outside the history the other 200.
#[test]
fn a_person_is_told_of_every_step_that_is_gone() -> Result<()> {
    let (mut database, view, shapes) = squares(3)?;
    let mut history = History::new()?;
    let edit = |step: usize| vec![Command::SetShapeGeometry { view, shape: shapes[0], geometry: square(0, 1 + step as i64) }];
    for step in 0..UNDO_LIMIT + 5 {
        commit(&mut history, &mut database, edit(step))?;
    }
    database.create_net(view, "from elsewhere")?;
    commit(&mut history, &mut database, edit(UNDO_LIMIT + 5))?;
    assert_eq!(undo_all(&mut history, &mut database)?, 1);
    let reach = history.reach();
    assert_eq!((reach.dropped_by_count, reach.dropped_by_size, reach.dropped_by_outside_change), (5, 0, UNDO_LIMIT));
    let told = "205 earlier edits can no longer be undone: undo keeps at most 200 edits, and the design was changed outside the undo history";
    assert_eq!(reach.explanation().as_deref(), Some(told));

    // Another change from outside takes the step that is made again here.
    history.redo(&mut database, Origin::Person)?;
    database.create_net(view, "from elsewhere again")?;
    commit(&mut history, &mut database, edit(UNDO_LIMIT + 6))?;
    assert_eq!((history.reach().dropped_by_count, history.reach().dropped_by_outside_change), (5, UNDO_LIMIT + 1));
    Ok(())
}

/// A step takes what the older state holds, not what the newer one got.
#[test]
fn a_step_takes_what_it_replaced() -> Result<()> {
    let (mut database, view, _) = squares(1000)?;
    let mut history = History::new()?;
    let added = (1000..2000).map(|index| Command::AddShape { view, layer: METAL1, geometry: square(index, 0) }).collect();
    commit(&mut history, &mut database, added)?;
    let bytes = history.undo[0].bytes;
    assert!(bytes < 20 << 10, "adding shapes keeps {bytes} bytes");
    history.assert_bytes(&database);
    history.undo(&mut database, Origin::Person)?;
    assert_eq!((history.redo[0].bytes, history.reach().undo_bytes), (bytes, 0));
    history.assert_bytes(&database);
    history.redo(&mut database, Origin::Person)?;
    assert_eq!((history.undo[0].bytes, history.reach().undo_bytes), (bytes, bytes));
    history.assert_bytes(&database);

    let shapes: Vec<_> = database.view(view)?.shapes.keys().copied().collect();
    let moved = shapes.iter().enumerate().map(|(index, &shape)| Command::SetShapeGeometry { view, shape, geometry: square(index, 3) });
    commit(&mut history, &mut database, moved.collect())?;
    let bytes = history.undo[1].bytes;
    assert!(bytes >= 2000 * size_of::<Shape>(), "moving every shape keeps {bytes} bytes");
    history.assert_bytes(&database);
    Ok(())
}

/// Undo and redo only move what a history holds from one side to the other. The steps to redo can hold far more
/// than the design does, all of it from steps that were counted before the undo.
#[test]
fn undo_takes_no_memory_and_frees_none() -> Result<()> {
    const STEPS: usize = 5;
    let (mut database, view, shapes) = squares(1000)?;
    let design = database.bytes_beside(&Database::new()?);
    let mut history = History::new()?;
    for step in 1..=STEPS {
        let moved = shapes.iter().enumerate().map(|(index, &shape)| Command::SetShapeGeometry { view, shape, geometry: square(index, step as i64) });
        commit(&mut history, &mut database, moved.collect())?;
    }
    // Each state beside the one next to it, on the side of the current design.
    let held = |history: &History, database: &Database| -> Result<(usize, usize, usize)> {
        let beside = |steps: &[Step]| {
            let nearer = steps.iter().skip(1).map(|step| &step.state).chain([database]);
            steps.iter().zip(nearer).map(|(step, nearer)| step.state.bytes_beside(nearer)).sum::<usize>()
        };
        Ok((beside(&history.undo), database.bytes_beside(&Database::new()?), beside(&history.redo)))
    };
    let (undo, current, redo) = held(&history, &database)?;
    assert_eq!(redo, 0);
    let all = undo + current;
    for undone in 1..=STEPS {
        history.undo(&mut database, Origin::Person)?;
        let (undo, current, redo) = held(&history, &database)?;
        assert_eq!((undo + current + redo, history.redo.len()), (all, undone));
    }
    let (undo, _, redo) = held(&history, &database)?;
    assert_eq!((undo, history.reach().undo_bytes), (0, 0));
    assert!(redo > (STEPS - 1) * design, "{redo} bytes to redo beside a design of {design}");
    commit(&mut history, &mut database, vec![Command::RemoveShape { view, shape: shapes[0] }])?;
    assert_eq!((history.reach().redo_steps, held(&history, &database)?.2), (0, 0));
    Ok(())
}

/// Every earlier position of 20,000 squares comes back, and a step is far smaller than the view. Without
/// sharing the steps would take some hundred megabytes.
#[test]
fn many_small_edits_of_a_large_view_can_be_undone() -> Result<()> {
    const COUNT: usize = 20_000;
    let (mut database, view, shapes) = squares(COUNT)?;
    let mut history = History::new()?;
    let mut positions = vec![0; COUNT];
    let mut moves = Vec::new();
    let assert_at = |database: &Database, positions: &[i64]| -> Result<()> {
        let here = &database.view(view)?.shapes;
        let expected = shapes.iter().zip(positions.iter().enumerate()).map(|(&id, (index, &by))| (id, square(index, by)));
        assert!(here.iter().map(|(&id, shape)| (id, shape.geometry.clone())).eq(expected));
        Ok(())
    };
    for step in 0..UNDO_LIMIT {
        // 7919 is prime, so the edits are spread over the view.
        let index = step * 7919 % COUNT;
        let edit = Command::SetShapeGeometry { view, shape: shapes[index], geometry: square(index, 1 + step as i64) };
        commit(&mut history, &mut database, vec![edit])?;
        moves.push((index, positions[index], 1 + step as i64));
        positions[index] = 1 + step as i64;
        assert!(history.undo[step].bytes < 8 << 10, "{} bytes", history.undo[step].bytes);
        assert_at(&database, &positions)?;
    }
    for &(index, from, _) in moves.iter().rev() {
        assert!(history.undo(&mut database, Origin::Person)?.is_some());
        positions[index] = from;
        assert_at(&database, &positions)?;
    }
    assert!(!history.can_undo());
    for &(index, _, to) in &moves {
        assert!(history.redo(&mut database, Origin::Person)?.is_some());
        positions[index] = to;
        assert_at(&database, &positions)?;
    }
    history.assert_bytes(&database);
    Ok(())
}

/// The view that is not edited costs nothing, however large it is.
#[test]
fn edits_beside_a_large_view_keep_their_steps() -> Result<()> {
    let (mut database, large, _) = squares(2000)?;
    let library = database.create_library("beside")?;
    let cell = database.create_cell(library, "small")?;
    let small = database.add_view(cell, ViewKind::Layout)?;
    // One copy of the large view would fill this. The forty steps take about half of it.
    let mut history = History { most_bytes: database.bytes_beside(&Database::new()?), ..History::new()? };
    for index in 0..40 {
        commit(&mut history, &mut database, vec![Command::AddShape { view: small, layer: METAL1, geometry: square(index, 0) }])?;
    }
    assert_eq!(undo_all(&mut history, &mut database)?, 40);
    assert!(database.view(small)?.shapes.is_empty() && database.view(large)?.shapes.len() == 2000);
    Ok(())
}

/// Nothing goes deeper on the stack because there are more steps or shapes.
#[test]
fn a_long_history_is_made_and_dropped_on_a_small_stack() -> Result<()> {
    let work = || -> Result<usize> {
        let (mut database, view, shapes) = squares(10_000)?;
        let mut history = History::new()?;
        for step in 0..UNDO_LIMIT {
            let index = step * 7919 % shapes.len();
            commit(&mut history, &mut database, vec![Command::RemoveShape { view, shape: shapes[index] }])?;
        }
        let undone = undo_all(&mut history, &mut database)?;
        drop((history, database));
        Ok(undone)
    };
    let thread = std::thread::Builder::new().stack_size(128 << 10).spawn(work);
    let undone = thread.map(std::thread::JoinHandle::join).map_err(|error| Refusal::invalid("test", error.to_string()))?;
    assert_eq!(undone.unwrap()?, UNDO_LIMIT);
    Ok(())
}

/// One command, whose target is only known when the commands before it have run.
#[derive(Debug, Clone)]
struct Op {
    kind: usize,
    view: Index,
    object: Index,
    other: Index,
    value: u32,
}

fn picked<T: Copy>(ids: impl Iterator<Item = T>, pick: &Index, missing: T) -> T {
    let ids: Vec<_> = ids.collect();
    if ids.is_empty() { missing } else { ids[pick.index(ids.len())] }
}

impl Op {
    const KINDS: usize = 20;

    fn geometry(&self) -> Geometry {
        let points = vec![Point { x: 0, y: 0 }, Point { x: 10 + i64::from(self.value), y: 0 }, Point { x: 10 + i64::from(self.value), y: 9 }];
        match self.value % 4 {
            0 => Geometry::Polygon(Polygon { points }),
            1 => Geometry::Path(Path { points, width: 2, end: PathEnd::Flush }),
            2 => Geometry::Label { at: points[1], text: format!("label {}", self.value) },
            _ => square(self.value as usize, 0),
        }
    }

    fn command(&self, design: &Database) -> Command {
        let library = picked(design.libraries().map(|library| library.id), &self.object, LibraryId(MISSING));
        let cell = picked(design.cells().map(|cell| cell.id), &self.object, CellId(MISSING));
        let view = picked(design.views().map(|view| view.id), &self.view, ViewId(MISSING));
        let here = design.view(view).unwrap();
        let shape = picked(here.shapes.keys().copied(), &self.object, ShapeId(MISSING));
        let instance = picked(here.instances.keys().copied(), &self.object, InstanceId(MISSING));
        let net = picked(here.nets.keys().copied(), &self.other, NetId(MISSING));
        let port = picked(here.ports.keys().copied(), &self.object, PortId(MISSING));
        let name = format!("n{}", self.value);
        let layer = LayerId(self.value % 3);
        let transform = Transform { offset: Point { x: i64::from(self.value % 3), y: 0 }, ..Transform::default() };
        match self.kind {
            0 => Command::CreateLibrary { name },
            1 => Command::CreateCell { library, name },
            2 => Command::AddView { cell, kind: if self.value.is_multiple_of(2) { ViewKind::Layout } else { ViewKind::Schematic } },
            3 | 4 => Command::AddShape { view, layer, geometry: self.geometry() },
            5 => {
                let placements = vec![LayoutPlacement { name: "below".into(), master: 1, transform, array: None }];
                let top = LayoutDefinition { name: format!("{name} top"), shapes: vec![(layer, self.geometry())], placements };
                let below = LayoutDefinition { name: format!("{name} below"), shapes: vec![(layer, square(1, 0)); 5], placements: vec![] };
                Command::AppendLayouts { library, layouts: vec![top, below] }
            }
            6 | 7 => Command::SetShapeGeometry { view, shape, geometry: self.geometry() },
            8 => Command::SetShapeLayer { view, shape, layer },
            9 | 10 => Command::RemoveShape { view, shape },
            11 => Command::PlaceInstance { view, master: cell, name, transform },
            12 => {
                let array = ArraySpec { columns: 2, rows: 3, column_pitch: Point { x: 9, y: 0 }, row_pitch: Point { x: 0, y: 9 } };
                Command::PlaceArray { view, master: cell, name, transform, array }
            }
            13 => Command::MoveInstance { view, instance, transform },
            14 => Command::RemoveInstance { view, instance },
            15 => Command::SetParameter { view, instance, name: format!("p{}", self.value % 3), value: name },
            16 => Command::CreateNet { view, name },
            17 => Command::AssignNet { view, shape, net: (!self.value.is_multiple_of(4)).then_some(net) },
            18 if self.value.is_multiple_of(3) => Command::RemovePort { view, port },
            19 => {
                let schematics = design.views().filter(|view| view.kind == ViewKind::Schematic);
                let drawn = schematics.flat_map(|schematic| schematic.instances.keys().map(|&instance| (schematic.cell, instance)));
                let (parent, placed_for) = picked(drawn, &self.other, (CellId(MISSING), InstanceId(MISSING)));
                let view = design.find_view(parent, ViewKind::Layout).ok().flatten().unwrap_or(view);
                Command::PlaceFor { view, master: cell, placed_for, transform }
            }
            _ => Command::CreatePort { view, name, net, direction: PortDirection::InOut },
        }
    }
}

fn any_op() -> impl Strategy<Value = Op> {
    let pick = any::<Index>;
    (0..Op::KINDS, pick(), pick(), pick(), 0u32..40).prop_map(|(kind, view, object, other, value)| Op { kind, view, object, other, value })
}

#[derive(Debug, Clone)]
enum Action {
    /// A transaction, or only its preview, or a draft of it that is dropped. `fail` puts a refused command in it.
    Edit {
        ops: Vec<Op>,
        fail: Option<Index>,
        only_try: bool,
    },
    Undo,
    Redo,
}

fn any_action() -> impl Strategy<Value = Action> {
    let edit = (prop::collection::vec(any_op(), 1..6), prop::option::weighted(0.2, any::<Index>()), prop::bool::weighted(0.15));
    prop_oneof![
        5 => edit.prop_map(|(ops, fail, only_try)| Action::Edit { ops, fail, only_try }),
        2 => Just(Action::Undo),
        1 => Just(Action::Redo),
    ]
}

/// Every design that undo and redo can return to, and which one is current.
struct Model {
    states: Vec<Plain>,
    position: usize,
    next_id: u64,
    revision: Revision,
    actions: usize,
    /// What each step takes, by the rule in the documentation of the limit.
    steps: Vec<usize>,
    dropped_by_size: usize,
}

impl Model {
    fn assert_matches(&self, history: &History, database: &Database) {
        let expected = self.states[self.position].clone().at(self.next_id, self.revision);
        assert_eq!(Plain::of(database), expected);
        assert_eq!(expected.build(), *database, "the design can be loaded");
        let redo_steps = self.states.len() - 1 - self.position;
        assert_eq!((history.can_undo(), history.can_redo()), (self.position > 0, redo_steps > 0));
        let undo_bytes = self.steps[..self.position].iter().sum();
        let UndoReach { undo_steps, redo_steps: redo, .. } = history.reach();
        assert_eq!((undo_steps, redo), (self.position, redo_steps));
        let dropped_by_size = self.dropped_by_size;
        assert_eq!(history.reach(), UndoReach { undo_steps, redo_steps, undo_bytes, dropped_by_size, ..UndoReach::default() });
        assert_eq!(history.audit_log().unwrap().len(), self.actions);
        history.assert_bytes(database);
    }

    fn committed(&mut self, after: Plain, bytes: usize, most_bytes: usize) {
        self.states.truncate(self.position + 1);
        self.steps.truncate(self.position);
        (self.next_id, self.revision) = (after.next_id, after.revision);
        self.states.push(after);
        self.steps.push(bytes);
        while self.steps.len() > 1 && self.steps.iter().sum::<usize>() > most_bytes {
            self.steps.remove(0);
            self.states.remove(0);
            self.dropped_by_size += 1;
        }
        self.position = self.steps.len();
        self.actions += 1;
    }
}

/// Two libraries, and a layout with this many shapes and some of everything else.
fn start(shapes: usize) -> Result<Database> {
    let (mut database, view, ids) = squares(shapes)?;
    let library = database.create_library("two")?;
    let master = database.create_cell(library, "master")?;
    database.add_view(master, ViewKind::Layout)?;
    for (index, &shape) in ids.iter().take(40).enumerate() {
        let net = database.create_net(view, &format!("net {index}"))?;
        database.assign_net(view, shape, Some(net))?;
        database.create_port(view, &format!("port {index}"), net, PortDirection::Input)?;
        database.place_instance(view, master, &format!("placed {index}"), Transform::default())?;
    }
    let schematic = database.add_view(database.view(view)?.cell, ViewKind::Schematic)?;
    for index in 0..8 {
        database.place_instance(schematic, master, &format!("drawn {index}"), Transform::default())?;
    }
    Ok(database)
}

fn follow_the_states(shapes: usize, most_bytes: usize, actions: Vec<Action>) -> Result<()> {
    let mut database = start(shapes)?;
    let mut history = History { most_bytes, ..History::new()? };
    let first = Plain::of(&database);
    let (next_id, revision) = (first.next_id, first.revision);
    let mut model = Model { states: vec![first], position: 0, next_id, revision, actions: 0, steps: vec![], dropped_by_size: 0 };
    for action in actions {
        let before = database.clone();
        match action {
            Action::Edit { ops, fail, only_try } => {
                // The commands name what the ones before them created, so a draft finds them.
                let mut draft = Draft::new(&database)?;
                let mut commands = Vec::new();
                let mut refused = false;
                let failing = fail.map(|fail| fail.index(ops.len() + 1));
                for index in 0..=ops.len() {
                    let command = if failing == Some(index) {
                        Command::RemoveShape { view: ViewId(MISSING), shape: ShapeId(MISSING) }
                    } else if let Some(op) = ops.get(index) {
                        op.command(draft.design())
                    } else {
                        break;
                    };
                    commands.push(command.clone());
                    if draft.run(command).is_err() {
                        refused = true;
                        break;
                    }
                }
                let drafted = Plain::of(draft.design());
                drop(draft);
                let edit = transaction(&database, "random edits", commands)?;
                let preview = history.preview(&database, &edit);
                assert_eq!(preview.is_err(), refused, "{preview:?}");
                if refused || only_try {
                    assert!(!refused || history.commit(&mut database, edit).is_err());
                    assert_eq!((database.bytes_beside(&before), before.bytes_beside(&database)), (0, 0), "nothing was copied");
                } else {
                    // The same edit of a design that shares nothing.
                    let mut alone = model.states[model.position].clone().at(model.next_id, model.revision).build();
                    let expected = History::new()?.commit(&mut alone, edit.clone())?;
                    let changes = history.commit(&mut database, edit)?;
                    assert_eq!((&changes, &preview?.changes), (&expected, &expected));
                    let after = Plain::of(&alone);
                    assert_eq!(after, drafted);
                    if changes.revision != model.revision {
                        let bytes = history.undo[history.undo.len() - 1].bytes;
                        model.committed(after, bytes, most_bytes);
                        assert!(history.reach().undo_bytes <= most_bytes.max(bytes));
                    }
                }
            }
            Action::Undo | Action::Redo => {
                let undo = matches!(action, Action::Undo);
                let possible = if undo { model.position > 0 } else { model.position + 1 < model.states.len() };
                let changes = if undo { history.undo(&mut database, Origin::Person)? } else { history.redo(&mut database, Origin::Person)? };
                assert_eq!(changes.is_some(), possible);
                if possible {
                    model.position = if undo { model.position - 1 } else { model.position + 1 };
                    model.revision.0 += 1;
                    model.actions += 1;
                }
            }
        }
        model.assert_matches(&history, &database);
    }
    // Back through every state to the first, and forward to the last.
    while history.undo(&mut database, Origin::Person)?.is_some() {
        (model.position, model.revision.0, model.actions) = (model.position - 1, model.revision.0 + 1, model.actions + 1);
        model.assert_matches(&history, &database);
    }
    assert_eq!(model.position, 0);
    while history.redo(&mut database, Origin::Person)?.is_some() {
        (model.position, model.revision.0, model.actions) = (model.position + 1, model.revision.0 + 1, model.actions + 1);
        model.assert_matches(&history, &database);
    }
    assert_eq!(model.position, model.states.len() - 1);
    Ok(())
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(120))]

    /// Transactions of every kind of command, some refused half way, mixed with undo and redo, previews and
    /// drafts that are dropped. Every state is compared as a whole with a copy that shares nothing with it.
    #[test]
    fn every_earlier_design_comes_back_as_it_was(
        shapes in prop_oneof![Just(2usize), Just(40)],
        most_bytes in prop_oneof![Just(UNDO_BYTES), Just(12_000)],
        actions in prop::collection::vec(any_action(), 1..25),
    ) {
        follow_the_states(shapes, most_bytes, actions)?;
    }
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(12))]

    /// The same in a view whose maps are three nodes deep.
    #[test]
    fn every_earlier_large_design_comes_back_as_it_was(actions in prop::collection::vec(any_action(), 1..25)) {
        follow_the_states(1100, UNDO_BYTES, actions)?;
    }
}
