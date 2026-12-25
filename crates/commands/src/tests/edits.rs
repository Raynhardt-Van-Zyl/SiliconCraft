//! Changing, placing and removing what a view holds, one command at a time and in random sequences.

use std::collections::{BTreeMap, BTreeSet};

use proptest::prelude::*;
use siliconcraft_database::{CellView, Instance, LayoutLink, Port, Shape};
use siliconcraft_geometry::Rotation;

use super::plain::{Plain, PlainView};
use super::*;

const MISSING: u64 = u64::MAX;
const TURNED: Transform = Transform { rotation: Rotation::R90, mirror_x: true, offset: Point { x: -3, y: 4 } };

/// A layout `top` with two shapes, the first on a net, a placed `leaf`, and a port. Its schematic has an instance `m0`.
struct Design {
    database: Database,
    library: LibraryId,
    top: CellId,
    view: ViewId,
    leaf: CellId,
    shapes: [ShapeId; 2],
    nets: [NetId; 2],
    instance: InstanceId,
    port: PortId,
    meant: InstanceId,
}

fn design() -> Result<Design> {
    let mut database = Database::new()?;
    let library = database.create_library("lib")?;
    let leaf = database.create_cell(library, "leaf")?;
    database.add_view(leaf, ViewKind::Layout)?;
    let top = database.create_cell(library, "top")?;
    let view = database.add_view(top, ViewKind::Layout)?;
    let shapes = [database.insert_shape(view, METAL1, rect(1, 1))?, database.insert_shape(view, METAL1, rect(2, 1))?];
    let nets = [database.create_net(view, "in")?, database.create_net(view, "out")?];
    database.assign_net(view, shapes[0], Some(nets[0]))?;
    let instance = database.place_instance(view, leaf, "i0", Transform::default())?;
    let port = database.create_port(view, "p0", nets[0], PortDirection::Input)?;
    let schematic = database.add_view(top, ViewKind::Schematic)?;
    let meant = database.place_instance(schematic, leaf, "m0", Transform::default())?;
    Ok(Design { database, library, top, view, leaf, shapes, nets, instance, port, meant })
}

fn array(columns: u32, rows: u32) -> ArraySpec {
    ArraySpec { columns, rows, column_pitch: Point { x: 10, y: 0 }, row_pitch: Point { x: 0, y: -20 } }
}

/// The design without the two counters that undo never rewinds, in memory of its own.
fn content(database: &Database) -> Plain {
    Plain::of(database).at(0, Revision(0))
}

/// Every new command as a real change of `design`, with its tool name.
fn changes_of(design: &Design) -> [(&'static str, Command); 8] {
    let &Design { view, leaf, shapes: [shape, _], nets: [_, net], instance, port, meant, .. } = design;
    [
        ("layout.set_shape_geometry", Command::SetShapeGeometry { view, shape, geometry: rect(9, 9) }),
        ("layout.set_shape_layer", Command::SetShapeLayer { view, shape, layer: LayerId(2) }),
        ("cell.place_array", Command::PlaceArray { view, master: leaf, name: "a0".into(), transform: TURNED, array: array(3, 2) }),
        ("cell.place_for", Command::PlaceFor { view, master: leaf, placed_for: meant, transform: TURNED }),
        ("cell.move_instance", Command::MoveInstance { view, instance, transform: TURNED }),
        ("cell.remove_instance", Command::RemoveInstance { view, instance }),
        ("port.create", Command::CreatePort { view, name: "p1".into(), net, direction: PortDirection::Output }),
        ("port.remove", Command::RemovePort { view, port }),
    ]
}

/// The edited view after the named command of [`changes_of`], with every value it was given.
fn view_after(design: &Design, name: &str) -> Result<CellView> {
    let &Design { leaf, shapes: [shape, _], nets: [_, net], instance, port, meant, .. } = design;
    let new_id = design.database.to_parts().next_id;
    let mut view = design.database.view(design.view)?.clone();
    match name {
        "layout.set_shape_geometry" => view.shapes.values_mut().filter(|entry| entry.id == shape).for_each(|entry| entry.geometry = rect(9, 9)),
        "layout.set_shape_layer" => view.shapes.values_mut().filter(|entry| entry.id == shape).for_each(|entry| entry.layer = LayerId(2)),
        "cell.place_array" => {
            let id = InstanceId(new_id);
            let (name, array) = ("a0".into(), Some(array(3, 2)));
            view.instances.insert(id, Instance { id, name, master: leaf, transform: TURNED, array, parameters: vec![], placed_for: None });
        }
        "cell.place_for" => {
            let (id, name, placed_for) = (InstanceId(new_id), "m0".into(), Some(meant));
            view.instances.insert(id, Instance { id, name, master: leaf, transform: TURNED, array: None, parameters: vec![], placed_for });
        }
        "cell.move_instance" => view.instances.values_mut().filter(|entry| entry.id == instance).for_each(|entry| entry.transform = TURNED),
        "cell.remove_instance" => view.instances.retain(|&id, _| id != instance),
        "port.create" => {
            let id = PortId(new_id);
            view.ports.insert(id, Port { id, name: "p1".into(), net, direction: PortDirection::Output });
        }
        "port.remove" => view.ports.retain(|&id, _| id != port),
        other => return Err(Refusal::invalid("test", format!("no expected view for {other}"))),
    }
    Ok(view)
}

#[test]
fn each_edit_is_one_named_undoable_step_that_marks_its_cell_stale() -> Result<()> {
    let design = design()?;
    let mut names = BTreeSet::new();
    for (name, command) in changes_of(&design) {
        let (mut history, mut database) = (History::new()?, design.database.clone());
        assert_eq!(command.name()?, name);
        assert!(names.insert(name), "{name} names two commands");
        assert_eq!(command.permission()?, Permission::Edit);
        command.validate(&database)?;
        assert_eq!(database, design.database, "{name}: validating changes nothing");

        let edit = transaction(&database, name, vec![command])?;
        let preview = history.preview(&database, &edit)?;
        assert!(preview.warnings.is_empty());
        let changes = history.commit(&mut database, edit)?;
        assert_eq!(changes, preview.changes);
        assert_eq!((&changes.cells[..], &changes.views[..]), (&[design.top][..], &[design.view][..]), "{name}");
        assert_eq!(changes.revision, Revision(design.database.revision()?.0 + 1));
        assert_eq!(database.view(design.view)?, &view_after(&design, name)?, "{name}");
        assert_ne!(content(&database), content(&design.database), "{name}");
        assert_eq!(Database::from_parts(database.to_parts())?, database, "{name}: the result can be loaded");

        let edited = content(&database);
        let undone = history.undo(&mut database, Origin::Person)?.map(|changes| (changes.cells, changes.views));
        assert_eq!(undone, Some((vec![design.top], vec![design.view])));
        assert_eq!(content(&database), content(&design.database), "{name}: undo");
        assert!(history.redo(&mut database, Origin::Person)?.is_some());
        assert_eq!(content(&database), edited, "{name}: redo");
    }
    Ok(())
}

#[test]
fn edits_report_what_they_created_and_keep_ids_and_nets() -> Result<()> {
    let design = design()?;
    let (mut history, mut database) = (History::new()?, design.database.clone());
    let commands = changes_of(&design).map(|(_, command)| command).into();
    let changes = history.commit(&mut database, transaction(&design.database, "all of them", commands)?)?;
    let [Created::Instance(placed), Created::Instance(linked), Created::Port(port)] = changes.created[..] else {
        return Err(Refusal::invalid("test", format!("unexpected creations {:?}", changes.created)));
    };
    let view = database.view(design.view)?;
    let shape = Shape { id: design.shapes[0], layer: LayerId(2), geometry: rect(9, 9), net: Some(design.nets[0]) };
    assert_eq!(view.shapes.get(&design.shapes[0]), Some(&shape));
    assert_eq!(view.instances.keys().collect::<Vec<_>>(), [&placed, &linked]);
    assert_eq!(database.layout_link(design.view, linked)?, LayoutLink::To(design.meant));
    assert_eq!(database.layout_link(design.view, placed)?, LayoutLink::None);
    assert_eq!(view.instances.get(&placed).unwrap().array, Some(array(3, 2)));
    assert_eq!(view.ports.values().map(|port| (port.id, port.net)).collect::<Vec<_>>(), [(port, design.nets[1])]);
    assert_eq!(view.nets.len(), 2, "removing a port keeps its net");
    assert!(history.undo(&mut database, Origin::Person)?.is_some());
    assert_eq!(content(&database), content(&design.database), "one undo takes all of them back");
    Ok(())
}

/// Undo takes back the placed cell and its record together, and redo brings back both with their numbers. What happens to the
/// schematic afterwards never leads to another instance.
#[test]
fn the_record_of_a_placed_cell_follows_undo_and_redo() -> Result<()> {
    let design = design()?;
    let Design { top, view, leaf, meant, .. } = design;
    let (mut history, mut database) = (History::new()?, design.database.clone());
    let schematic = database.find_view(top, ViewKind::Schematic)?.ok_or_else(|| Refusal::invalid("test", "no schematic"))?;
    let place = Command::PlaceFor { view, master: leaf, placed_for: meant, transform: TURNED };
    let created = history.commit(&mut database, transaction(&design.database, "place", vec![place])?)?.created;
    let [Created::Instance(placed)] = created[..] else { return Err(Refusal::invalid("test", "expected one instance")) };
    assert_eq!(database.layout_link(view, placed)?, LayoutLink::To(meant));
    history.undo(&mut database, Origin::Person)?;
    assert!(database.layout_link(view, placed).is_err());
    assert_eq!(database.placed_layout_of(view, meant)?, None);
    history.redo(&mut database, Origin::Person)?;
    assert_eq!(database.layout_link(view, placed)?, LayoutLink::To(meant));

    let moved = Command::MoveInstance { view, instance: placed, transform: Transform::default() };
    let remove = Command::RemoveInstance { view: schematic, instance: meant };
    let again = Command::PlaceInstance { view: schematic, master: leaf, name: "m0".into(), transform: Transform::default() };
    for (command, expected) in [(moved, LayoutLink::To(meant)), (remove, LayoutLink::Gone(meant)), (again, LayoutLink::Gone(meant))] {
        let edit = transaction(&database, "edit", vec![command])?;
        history.commit(&mut database, edit)?;
        assert_eq!(database.layout_link(view, placed)?, expected);
    }
    for expected in [LayoutLink::Gone(meant), LayoutLink::To(meant), LayoutLink::To(meant)] {
        history.undo(&mut database, Origin::Person)?;
        assert_eq!(database.layout_link(view, placed)?, expected);
    }
    Ok(())
}

#[test]
fn a_refused_edit_undoes_the_ones_before_it() -> Result<()> {
    let mut design = design()?;
    let Design { view, leaf, shapes: [shape, _], nets: [net, _], meant, .. } = design;
    let schematic = design.database.find_view(design.top, ViewKind::Schematic)?.ok_or_else(|| Refusal::invalid("test", "no schematic"))?;
    let inverted = Geometry::Rect(Rect { min: Point { x: 1, y: 0 }, max: Point::default() });
    let place = |name: &str, array| Command::PlaceArray { view, master: leaf, name: name.into(), transform: Transform::default(), array };
    let for_instance = |view, master, placed_for| Command::PlaceFor { view, master, placed_for, transform: Transform::default() };
    let port = |name: &str, net| Command::CreatePort { view, name: name.into(), net, direction: PortDirection::Input };
    let refused = [
        Command::SetShapeGeometry { view, shape, geometry: inverted },
        Command::SetShapeGeometry { view, shape: ShapeId(MISSING), geometry: rect(1, 1) },
        Command::SetShapeLayer { view, shape: ShapeId(MISSING), layer: METAL1 },
        place("a1", array(0, 2)),
        place("a1", array(2, 0)),
        place("a0", array(1, 1)),
        Command::PlaceArray { view, master: design.top, name: "loop".into(), transform: Transform::default(), array: array(2, 2) },
        Command::RemoveInstance { view, instance: InstanceId(MISSING) },
        for_instance(view, leaf, InstanceId(MISSING)),
        // The good commands before it have placed one already.
        for_instance(view, leaf, meant),
        for_instance(schematic, leaf, meant),
        port("p1", net),
        port("p2", NetId(MISSING)),
        Command::RemovePort { view, port: PortId(MISSING) },
    ];
    let good = changes_of(&design).map(|(_, command)| command);
    let mut history = History::new()?;
    let before = design.database.clone();
    for command in refused {
        let doomed = transaction(&before, "doomed", good.iter().cloned().chain([command.clone()]).collect())?;
        assert!(matches!(history.commit(&mut design.database, doomed), Err(Refusal::Invalid { .. })), "{command:?}");
        assert_eq!(design.database, before, "{command:?}");
    }
    design.database.set_read_only(design.library, true)?;
    let locked = design.database.clone();
    for command in good {
        let edit = transaction(&locked, "locked", vec![command.clone()])?;
        let result = history.commit(&mut design.database, edit);
        assert!(matches!(&result, Err(Refusal::Invalid { reason, .. }) if reason.contains("read-only")), "{command:?}: {result:?}");
        assert!(command.validate(&locked).is_err());
        assert_eq!(design.database, locked);
    }
    assert!(!history.can_undo() && history.audit_log()?.is_empty());
    Ok(())
}

#[test]
fn a_transaction_that_changes_nothing_is_not_recorded_and_keeps_redo() -> Result<()> {
    let mut design = design()?;
    let Design { top, view, leaf, shapes: [shape, other], nets: [net, _], instance, .. } = design;
    let leaf_view = design.database.find_view(leaf, ViewKind::Layout)?.ok_or_else(|| Refusal::invalid("test", "the leaf has no layout"))?;
    let elsewhere = design.database.insert_shape(leaf_view, METAL1, rect(1, 1))?;
    let (mut history, mut database) = (History::new()?, design.database.clone());
    history.commit(&mut database, transaction(&design.database, "layer", vec![Command::SetShapeLayer { view, shape, layer: LayerId(2) }])?)?;
    history.undo(&mut database, Origin::Person)?;
    let (before, audit) = (database.clone(), history.audit_log()?);
    let same = vec![
        Command::SetShapeGeometry { view, shape, geometry: rect(1, 1) },
        Command::SetShapeLayer { view, shape, layer: METAL1 },
        Command::MoveInstance { view, instance, transform: Transform::default() },
        Command::AssignNet { view, shape, net: Some(net) },
        Command::SetShapeLayer { view: leaf_view, shape: elsewhere, layer: METAL1 },
    ];
    let nothing = transaction(&database, "the same again", same.clone())?;
    let preview = history.preview(&database, &nothing)?;
    assert!(preview.warnings.iter().any(|warning| warning.contains("changes nothing")), "{:?}", preview.warnings);
    let changes = history.commit(&mut database, nothing)?;
    assert_eq!(changes, preview.changes);
    assert_eq!(changes, ChangeSet { revision: before.revision()?, ..ChangeSet::default() });
    assert_eq!(database, before);
    assert_eq!(history.audit_log()?, audit);
    assert!(history.can_redo() && !history.can_undo());

    // Next to a real change, only the real change counts: the leaf's results stay valid.
    let mixed = same.into_iter().chain([Command::SetShapeGeometry { view, shape: other, geometry: rect(3, 3) }]).collect();
    let changes = history.commit(&mut database, transaction(&before, "one real change", mixed)?)?;
    assert_eq!(changes.revision, Revision(before.revision()?.0 + 1));
    assert_eq!((&changes.cells[..], &changes.views[..]), (&[top][..], &[view][..]));
    assert!(history.can_undo() && !history.can_redo());
    Ok(())
}

/// What a view should hold, kept with plain maps and no help from the database.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Model {
    next_id: u64,
    changes: u64,
    created: Vec<Created>,
    shapes: BTreeMap<ShapeId, Shape>,
    instances: BTreeMap<InstanceId, Instance>,
    ports: BTreeMap<PortId, Port>,
    nets: BTreeSet<NetId>,
}

impl Model {
    fn of(view: &CellView, next_id: u64) -> Model {
        let PlainView { shapes, instances, ports, nets, .. } = PlainView::of(view);
        Model { next_id, changes: 0, created: Vec::new(), shapes, instances, ports, nets: nets.into_keys().collect() }
    }

    fn new_id(&mut self) -> u64 {
        self.next_id += 1;
        self.next_id - 1
    }

    /// Apply a command: whether it is allowed. The commands here all edit the modelled view.
    fn apply(&mut self, command: &Command) -> bool {
        let (shapes, instances, ports) = (self.shapes.clone(), self.instances.clone(), self.ports.clone());
        let allowed = match command.clone() {
            Command::SetShapeGeometry { shape, geometry, .. } => {
                let upright = matches!(&geometry, Geometry::Rect(r) if r.min.x <= r.max.x);
                upright && self.shapes.get_mut(&shape).map(|entry| entry.geometry = geometry).is_some()
            }
            Command::SetShapeLayer { shape, layer, .. } => self.shapes.get_mut(&shape).map(|entry| entry.layer = layer).is_some(),
            Command::RemoveShape { shape, .. } => self.shapes.remove(&shape).is_some(),
            Command::RemoveInstance { instance, .. } => self.instances.remove(&instance).is_some(),
            Command::RemovePort { port, .. } => self.ports.remove(&port).is_some(),
            Command::PlaceArray { master, name, transform, array, .. } => {
                let free = self.instances.values().all(|instance| instance.name != name);
                let allowed = free && array.columns > 0 && array.rows > 0;
                if allowed {
                    let id = InstanceId(self.new_id());
                    self.created.push(Created::Instance(id));
                    self.instances.insert(id, Instance { id, name, master, transform, array: Some(array), parameters: vec![], placed_for: None });
                }
                allowed
            }
            Command::CreatePort { name, net, direction, .. } => {
                let allowed = self.nets.contains(&net) && self.ports.values().all(|port| port.name != name);
                if allowed {
                    let id = PortId(self.new_id());
                    self.created.push(Created::Port(id));
                    self.ports.insert(id, Port { id, name, net, direction });
                }
                allowed
            }
            other => panic!("the model does not cover {other:?}"),
        };
        self.changes += u64::from((shapes, instances, ports) != (self.shapes.clone(), self.instances.clone(), self.ports.clone()));
        allowed
    }
}

/// An edit before its target is known: `pick` counts through what the view holds, and one past the
/// end is an object that does not exist.
#[derive(Debug, Clone)]
enum Op {
    Geometry { pick: usize, width: i64 },
    Layer { pick: usize, layer: u32 },
    RemoveShape { pick: usize },
    Place { name: u8, columns: u32, rows: u32 },
    RemoveInstance { pick: usize },
    CreatePort { name: u8, pick: usize },
    RemovePort { pick: usize },
}

fn picked<T: Copy>(ids: impl Iterator<Item = T>, pick: usize, missing: T) -> T {
    let ids: Vec<_> = ids.chain([missing]).collect();
    ids[pick % ids.len()]
}

impl Op {
    fn command(&self, model: &Model, view: ViewId, leaf: CellId) -> Command {
        let shape = |pick| picked(model.shapes.keys().copied(), pick, ShapeId(MISSING));
        match *self {
            Op::Geometry { pick, width } => {
                let geometry = Geometry::Rect(Rect { min: Point::default(), max: Point { x: width, y: 1 } });
                Command::SetShapeGeometry { view, shape: shape(pick), geometry }
            }
            Op::Layer { pick, layer } => Command::SetShapeLayer { view, shape: shape(pick), layer: LayerId(layer) },
            Op::RemoveShape { pick } => Command::RemoveShape { view, shape: shape(pick) },
            Op::Place { name, columns, rows } => {
                Command::PlaceArray { view, master: leaf, name: format!("i{name}"), transform: Transform::default(), array: array(columns, rows) }
            }
            Op::RemoveInstance { pick } => {
                Command::RemoveInstance { view, instance: picked(model.instances.keys().copied(), pick, InstanceId(MISSING)) }
            }
            Op::CreatePort { name, pick } => {
                let net = picked(model.nets.iter().copied(), pick, NetId(MISSING));
                Command::CreatePort { view, name: format!("p{name}"), net, direction: PortDirection::InOut }
            }
            Op::RemovePort { pick } => Command::RemovePort { view, port: picked(model.ports.keys().copied(), pick, PortId(MISSING)) },
        }
    }
}

fn any_op() -> impl Strategy<Value = Op> {
    prop_oneof![
        3 => (0usize..3, -1i64..4).prop_map(|(pick, width)| Op::Geometry { pick, width }),
        2 => (0usize..3, 1u32..4).prop_map(|(pick, layer)| Op::Layer { pick, layer }),
        1 => (0usize..4).prop_map(|pick| Op::RemoveShape { pick }),
        2 => (0u8..5, 0u32..4, 1u32..u32::MAX).prop_map(|(name, columns, rows)| Op::Place { name, columns, rows }),
        1 => (0usize..4).prop_map(|pick| Op::RemoveInstance { pick }),
        2 => (0u8..5, 0usize..6).prop_map(|(name, pick)| Op::CreatePort { name, pick }),
        1 => (0usize..4).prop_map(|pick| Op::RemovePort { pick }),
    ]
}

proptest! {
    /// Every transaction does what the model says or nothing at all. Undoing all of them passes back
    /// through every earlier design to the first one, and redoing them returns to the last.
    #[test]
    fn random_edits_follow_the_model_and_undo_to_the_original(batches in prop::collection::vec(prop::collection::vec(any_op(), 1..4), 1..25)) {
        let Design { mut database, top, view, leaf, .. } = design()?;
        let mut history = History::new()?;
        let mut model = Model::of(database.view(view)?, database.to_parts().next_id);
        let mut passed = vec![content(&database)];
        for batch in batches {
            let before = database.clone();
            let base = before.revision()?;
            let commands: Vec<_> = batch.iter().map(|op| op.command(&model, view, leaf)).collect();
            let mut next = Model { changes: 0, created: vec![], ..model.clone() };
            let allowed = commands.iter().all(|command| next.apply(command));
            let result = history.commit(&mut database, transaction(&before, "random edits", commands)?);
            if !allowed {
                prop_assert!(matches!(&result, Err(Refusal::Invalid { .. })), "{:?}", result);
                prop_assert_eq!(&database, &before);
                continue;
            }
            let changed = next.changes > 0;
            let expected = ChangeSet {
                revision: Revision(base.0 + next.changes),
                cells: if changed { vec![top] } else { vec![] },
                views: if changed { vec![view] } else { vec![] },
                created: next.created.clone(),
            };
            prop_assert_eq!(result?, expected);
            let here = PlainView::of(database.view(view)?);
            prop_assert_eq!((&here.shapes, &here.instances, &here.ports), (&next.shapes, &next.instances, &next.ports));
            prop_assert_eq!(database.to_parts().next_id, next.next_id);
            prop_assert!(database.dangling_references()?.is_empty());
            prop_assert_eq!(&Database::from_parts(database.to_parts())?, &database, "every edited design can be loaded");
            if changed {
                passed.push(content(&database));
            } else {
                prop_assert_eq!(&database, &before);
            }
            model = next;
        }
        for (earlier, later) in passed.iter().zip(&passed[1..]).rev() {
            prop_assert_eq!(&content(&database), later);
            prop_assert!(history.undo(&mut database, Origin::Person)?.is_some());
            prop_assert_eq!(&content(&database), earlier);
        }
        prop_assert!(!history.can_undo());
        prop_assert_eq!(database.to_parts().next_id, model.next_id, "undo never rewinds the identifiers");
        for later in &passed[1..] {
            prop_assert!(history.redo(&mut database, Origin::Person)?.is_some());
            prop_assert_eq!(&content(&database), later);
        }
        prop_assert!(!history.can_redo());
    }
}
