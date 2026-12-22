//! Random edits against the tables as plain lists, which are searched in full for every edit.

use proptest::prelude::*;
use proptest::sample::Index;
use siliconcraft_geometry::{Point, Rect};
use siliconcraft_pdk::LayerId;

use super::*;
use crate::*;

impl Tables {
    /// Check everything derived against the tables.
    fn assert_derived(&self) {
        self.assert_nesting();
        for library in self.libraries.values() {
            let names = library.cells.iter().map(|cell| (self.cells[cell].name.as_str(), cell.0));
            library.derived.assert_only(names.collect());
        }
        for view in self.views.values() {
            let instances = view.instances.values().map(|instance| (instance.name.as_str(), instance.id.0));
            let nets = view.nets.values().map(|net| (net.name.as_str(), net.id.0));
            let ports = view.ports.values().map(|port| (port.name.as_str(), port.id.0));
            view.derived.assert_only(instances.chain(nets).chain(ports).collect());
        }
    }
}

#[derive(Debug, Clone)]
enum Op {
    CreateCell { library: Index, name: usize },
    AddView { cell: Index, kind: ViewKind },
    AddShape { view: Index },
    Place { view: Index, master: Index, name: usize, columns: Option<u32> },
    RemoveInstance { view: Index, instance: Index },
    Move { view: Index, instance: Index, x: i64 },
    CreateNet { view: Index, name: usize },
    CreatePort { view: Index, net: Index, name: usize },
    RemovePort { view: Index, port: Index },
    Lock { library: Index, read_only: bool },
    Load,
    Keep,
    Restore { kept: Index },
}

fn any_op() -> impl Strategy<Value = Op> {
    let pick = any::<Index>;
    let name = || 0usize..5;
    prop_oneof![
        3 => (pick(), name()).prop_map(|(library, name)| Op::CreateCell { library, name }),
        3 => (pick(), prop_oneof![Just(ViewKind::Layout), Just(ViewKind::Schematic)]).prop_map(|(cell, kind)| Op::AddView { cell, kind }),
        1 => pick().prop_map(|view| Op::AddShape { view }),
        8 => (pick(), pick(), name(), prop::option::of(0u32..3))
            .prop_map(|(view, master, name, columns)| Op::Place { view, master, name, columns }),
        3 => (pick(), pick()).prop_map(|(view, instance)| Op::RemoveInstance { view, instance }),
        1 => (pick(), pick(), 0i64..3).prop_map(|(view, instance, x)| Op::Move { view, instance, x }),
        2 => (pick(), name()).prop_map(|(view, name)| Op::CreateNet { view, name }),
        2 => (pick(), pick(), name()).prop_map(|(view, net, name)| Op::CreatePort { view, net, name }),
        1 => (pick(), pick()).prop_map(|(view, port)| Op::RemovePort { view, port }),
        1 => (pick(), prop::bool::weighted(0.3)).prop_map(|(library, read_only)| Op::Lock { library, read_only }),
        1 => Just(Op::Load),
        2 => Just(Op::Keep),
        2 => pick().prop_map(|kept| Op::Restore { kept }),
    ]
}

/// The design as plain lists, in which every question is a search from start to end.
struct Model(DatabaseParts);

type Outcome = std::result::Result<(), String>;

impl Model {
    /// Whether `from` is or contains `to`.
    fn contains(&self, from: CellId, to: CellId) -> bool {
        let (mut pending, mut seen) = (vec![from], Vec::new());
        while let Some(cell) = pending.pop() {
            if cell == to {
                return true;
            }
            if !seen.contains(&cell) {
                seen.push(cell);
                let views = self.0.views.iter().filter(|view| view.cell == cell);
                pending.extend(views.flat_map(|view| view.instances.values().map(|instance| instance.master)));
            }
        }
        false
    }

    fn editable(&self, library: LibraryId) -> Outcome {
        match self.0.libraries.iter().find(|entry| entry.id == library) {
            Some(entry) if entry.read_only => Err(format!("library {:?} is read-only", entry.name)),
            _ => Ok(()),
        }
    }

    fn editable_view(&self, view: usize) -> Outcome {
        let cell = self.0.cells.iter().find(|cell| cell.id == self.0.views[view].cell);
        cell.map_or(Ok(()), |cell| self.editable(cell.library))
    }

    fn new_id(&mut self) -> u64 {
        self.0.next_id += 1;
        self.0.revision.0 += 1;
        self.0.next_id - 1
    }
}

fn name(index: usize) -> &'static str {
    ["a", "b", "c", "d", "e"][index]
}

fn outcome<T>(result: Result<T>) -> Outcome {
    match result {
        Ok(_) => Ok(()),
        Err(Refusal::Invalid { reason, .. }) => Err(reason),
        Err(other) => Err(format!("{other:?}")),
    }
}

/// Make one edit in the database and in the model. Returns what each of them says.
fn edit(db: &mut Database, model: &mut Model, op: &Op) -> Option<(Outcome, Outcome)> {
    let parts = &model.0;
    let view_at = |pick: &Index| (!parts.views.is_empty()).then(|| pick.index(parts.views.len()));
    let cell_at = |pick: &Index| (!parts.cells.is_empty()).then(|| parts.cells[pick.index(parts.cells.len())].id);
    let key = |pick: &Index, keys: Vec<u64>| if keys.is_empty() { 9999 } else { keys[pick.index(keys.len())] };
    Some(match *op {
        Op::CreateCell { library, name: index } => {
            let library = parts.libraries[library.index(parts.libraries.len())].id;
            let result = outcome(db.create_cell(library, name(index)));
            let twin = parts.cells.iter().any(|cell| cell.library == library && cell.name == name(index));
            let expected = model.editable(library).and(if twin {
                Err(format!("a cell named {:?} already exists in this library", name(index)))
            } else {
                Ok(())
            });
            if expected.is_ok() {
                let id = CellId(model.new_id());
                model.0.cells.push(Cell { id, library, name: name(index).into(), views: Vec::new() });
                model.0.libraries.iter_mut().filter(|entry| entry.id == library).for_each(|entry| entry.cells.push(id));
            }
            (result, expected)
        }
        Op::AddView { cell, kind } => {
            let cell = cell_at(&cell)?;
            let result = outcome(db.add_view(cell, kind));
            let library = parts.cells.iter().find(|entry| entry.id == cell)?.library;
            let twin = parts.views.iter().any(|view| view.cell == cell && view.kind == kind);
            let expected = model.editable(library).and(if twin { Err(format!("the cell already has a {kind:?} view")) } else { Ok(()) });
            if expected.is_ok() {
                let id = ViewId(model.new_id());
                let (shapes, instances, nets, ports) = Default::default();
                model.0.views.push(CellView { id, cell, kind, shapes, instances, nets, ports });
                model.0.cells.iter_mut().filter(|entry| entry.id == cell).for_each(|entry| entry.views.push(id));
            }
            (result, expected)
        }
        Op::AddShape { view } => {
            let view = view_at(&view)?;
            let geometry = Geometry::Rect(Rect { min: Point { x: 0, y: 0 }, max: Point { x: 1, y: 1 } });
            let result = outcome(db.insert_shape(parts.views[view].id, LayerId(1), geometry.clone()));
            let expected = model.editable_view(view);
            if expected.is_ok() {
                let id = ShapeId(model.new_id());
                model.0.views[view].shapes.insert(id, Shape { id, layer: LayerId(1), geometry, net: None });
            }
            (result, expected)
        }
        Op::Place { view, master, name: index, columns } => {
            let (view, master, name) = (view_at(&view)?, cell_at(&master)?, name(index));
            let (id, parent) = (parts.views[view].id, parts.views[view].cell);
            let transform = Transform::default();
            let array = columns.map(|columns| ArraySpec { columns, rows: 1, column_pitch: Point { x: 5, y: 0 }, row_pitch: Point { x: 0, y: 5 } });
            let result = outcome(match array {
                Some(array) => db.place_array_instance(id, master, name, transform, array),
                None => db.place_instance(id, master, name, transform),
            });
            let expected = if columns == Some(0) {
                Err("an instance array needs positive row and column counts".into())
            } else if model.contains(master, parent) {
                Err(format!("placing {master:?} in {parent:?} would make the hierarchy cyclic"))
            } else if let Err(reason) = model.editable_view(view) {
                Err(reason)
            } else if parts.views[view].instances.values().any(|instance| instance.name == name) {
                Err(format!("an instance named {name:?} already exists in this view"))
            } else {
                Ok(())
            };
            if expected.is_ok() {
                let id = InstanceId(model.new_id());
                model.0.views[view].instances.insert(id, Instance { id, name: name.into(), master, transform, array, parameters: Vec::new() });
            }
            (result, expected)
        }
        Op::RemoveInstance { view, instance } => {
            let view = view_at(&view)?;
            let instance = InstanceId(key(&instance, parts.views[view].instances.keys().map(|id| id.0).collect()));
            let id = parts.views[view].id;
            let result = outcome(db.remove_instance(id, instance));
            let mut expected = model.editable_view(view);
            if expected.is_ok() {
                match model.0.views[view].instances.remove(&instance) {
                    Some(_) => model.0.revision.0 += 1,
                    None => expected = Err(format!("no instance {instance:?} in {id:?}")),
                }
            }
            (result, expected)
        }
        Op::Move { view, instance, x } => {
            let view = view_at(&view)?;
            let instance = InstanceId(key(&instance, parts.views[view].instances.keys().map(|id| id.0).collect()));
            let id = parts.views[view].id;
            let transform = Transform { offset: Point { x, y: 0 }, ..Transform::default() };
            let result = outcome(db.move_instance(id, instance, transform));
            let mut expected = model.editable_view(view);
            if expected.is_ok() {
                match model.0.views[view].instances.get_mut(&instance) {
                    Some(entry) if entry.transform == transform => {}
                    Some(entry) => {
                        entry.transform = transform;
                        model.0.revision.0 += 1;
                    }
                    None => expected = Err(format!("no instance {instance:?} in {id:?}")),
                }
            }
            (result, expected)
        }
        Op::CreateNet { view, name: index } => {
            let (view, name) = (view_at(&view)?, name(index));
            let result = outcome(db.create_net(parts.views[view].id, name));
            let twin = parts.views[view].nets.values().any(|net| net.name == name);
            let expected =
                model.editable_view(view).and(if twin { Err(format!("a net named {name:?} already exists in this view")) } else { Ok(()) });
            if expected.is_ok() {
                let id = NetId(model.new_id());
                model.0.views[view].nets.insert(id, Net { id, name: name.into(), global: false });
            }
            (result, expected)
        }
        Op::CreatePort { view, net, name: index } => {
            let (view, name) = (view_at(&view)?, name(index));
            let net = NetId(key(&net, parts.views[view].nets.keys().map(|id| id.0).collect()));
            let here = &parts.views[view];
            let result = outcome(db.create_port(here.id, name, net, PortDirection::Input));
            let expected = if let Err(reason) = model.editable_view(view) {
                Err(reason)
            } else if !here.nets.contains_key(&net) {
                Err(format!("no net {net:?} in {:?}", here.id))
            } else if here.ports.values().any(|port| port.name == name) {
                Err(format!("a port named {name:?} already exists in this view"))
            } else {
                Ok(())
            };
            if expected.is_ok() {
                let id = PortId(model.new_id());
                model.0.views[view].ports.insert(id, Port { id, name: name.into(), net, direction: PortDirection::Input });
            }
            (result, expected)
        }
        Op::RemovePort { view, port } => {
            let view = view_at(&view)?;
            let port = PortId(key(&port, parts.views[view].ports.keys().map(|id| id.0).collect()));
            let id = parts.views[view].id;
            let result = outcome(db.remove_port(id, port));
            let mut expected = model.editable_view(view);
            if expected.is_ok() {
                match model.0.views[view].ports.remove(&port) {
                    Some(_) => model.0.revision.0 += 1,
                    None => expected = Err(format!("no port {port:?} in {id:?}")),
                }
            }
            (result, expected)
        }
        Op::Lock { library, read_only } => {
            let index = library.index(parts.libraries.len());
            let result = outcome(db.set_read_only(parts.libraries[index].id, read_only));
            if parts.libraries[index].read_only != read_only {
                model.0.libraries[index].read_only = read_only;
                model.0.revision.0 += 1;
            }
            (result, Ok(()))
        }
        Op::Load | Op::Keep | Op::Restore { .. } => return None,
    })
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(400))]

    /// Every edit does what a search from start to end says, with the same refusals. What is derived
    /// fits the tables after each edit, after loading, and in every copy that was kept meanwhile.
    #[test]
    fn random_edits_match_a_full_search(ops in prop::collection::vec(any_op(), 1..80)) {
        let mut db = Database::new()?;
        db.create_library("one")?;
        db.create_library("two")?;
        let mut model = Model(db.to_parts());
        let mut kept = vec![(db.clone(), db.to_parts())];
        for op in &ops {
            match op {
                Op::Load => db = Database::from_parts(db.to_parts())?,
                Op::Keep => kept.push((db.clone(), db.to_parts())),
                Op::Restore { kept: pick } => {
                    let (copy, parts) = &kept[pick.index(kept.len())];
                    db.restore(copy.clone())?;
                    let (next_id, revision) = (model.0.next_id.max(parts.next_id), Revision(model.0.revision.0 + 1));
                    model = Model(DatabaseParts { next_id, revision, ..parts.clone() });
                }
                _ => {
                    if let Some((result, expected)) = edit(&mut db, &mut model, op) {
                        prop_assert_eq!(result, expected, "{:?}", op);
                    }
                }
            }
            prop_assert_eq!(&db.to_parts(), &model.0, "{:?}", op);
            db.tables.assert_derived();
        }
        // The levels depend on the order of the edits, and nobody can tell.
        let loaded = Database::from_parts(model.0)?;
        prop_assert_eq!(&loaded, &db);
        prop_assert_eq!(format!("{loaded:?}"), format!("{db:?}"));
        for (copy, parts) in kept {
            prop_assert_eq!(copy.to_parts(), parts, "an edit changed a copy");
            copy.tables.assert_derived();
        }
    }
}

/// Different names with one hash cannot be made here, so the index gets entries that are wrong.
#[test]
fn names_that_share_a_hash_are_told_apart() -> Result<()> {
    let mut db = Database::new()?;
    let library = db.create_library("lib")?;
    let (first, second) = (db.create_cell(library, "first")?, db.create_cell(library, "second")?);
    let view = db.add_view(first, ViewKind::Layout)?;
    let (instance, net) = (db.place_instance(view, second, "x", Transform::default())?, db.create_net(view, "y")?);
    let port = db.create_port(view, "p", net, PortDirection::Input)?;
    if let Some(entry) = db.tables.libraries.get_mut(&library) {
        let names = &mut Arc::make_mut(entry).derived;
        names.insert("second", first.0);
        names.insert("third", first.0);
        names.insert("third", 999);
    }
    if let Some(entry) = db.tables.views.get_mut(&view) {
        for id in [instance.0, net.0, port.0, 999] {
            Arc::make_mut(entry).derived.insert("z", id);
        }
    }
    assert_eq!((db.find_cell(library, "first")?, db.find_cell(library, "second")?), (first, second));
    assert!(db.find_cell(library, "third").is_err());
    // An instance, a net and a port may have the same name.
    for name in ["z", "w"] {
        db.place_instance(view, second, name, Transform::default())?;
        let net = db.create_net(view, name)?;
        db.create_port(view, name, net, PortDirection::Input)?;
    }
    Ok(())
}

#[test]
fn a_design_prints_as_its_tables_and_counters() -> Result<()> {
    let mut db = Database::new()?;
    let library = db.create_library("lib")?;
    let cell = db.create_cell(library, "a")?;
    db.add_view(cell, ViewKind::Layout)?;
    let expected = "Database { \
        libraries: {LibraryId(1): Library { id: LibraryId(1), name: \"lib\", cells: [CellId(2)], read_only: false }}, \
        cells: {CellId(2): Cell { id: CellId(2), library: LibraryId(1), name: \"a\", views: [ViewId(3)] }}, \
        views: {ViewId(3): CellView { id: ViewId(3), cell: CellId(2), kind: Layout, shapes: {}, instances: {}, nets: {}, ports: {} }}, \
        next_id: 4, revision: Revision(3) }";
    assert_eq!(format!("{db:?}"), expected);
    Ok(())
}

/// One differing record makes two designs differ, even when their identifiers and revisions are the same.
#[test]
fn designs_are_equal_only_when_every_record_is() -> Result<()> {
    let build = |library: &str, cell: &str, layer: u32| -> Result<Database> {
        let mut db = Database::new()?;
        let library = db.create_library(library)?;
        let cell = db.create_cell(library, cell)?;
        let view = db.add_view(cell, ViewKind::Layout)?;
        db.insert_shape(view, LayerId(layer), Geometry::Label { at: Point { x: 0, y: 0 }, text: "t".into() })?;
        Ok(db)
    };
    let db = build("lib", "a", 1)?;
    assert_eq!(db, build("lib", "a", 1)?);
    for other in [build("other", "a", 1)?, build("lib", "b", 1)?, build("lib", "a", 2)?] {
        assert_eq!((other.next_id, other.revision), (db.next_id, db.revision));
        assert_ne!(db, other);
    }
    Ok(())
}

/// How many library, cell and view records two databases do not share.
fn own_records(a: &Database, b: &Database) -> [usize; 3] {
    fn own<K: Ord, V>(a: &BTreeMap<K, Arc<V>>, b: &BTreeMap<K, Arc<V>>) -> usize {
        a.iter().filter(|(key, value)| b.get(key).is_none_or(|other| !Arc::ptr_eq(value, other))).count()
    }
    [own(&a.tables.libraries, &b.tables.libraries), own(&a.tables.cells, &b.tables.cells), own(&a.tables.views, &b.tables.views)]
}

#[test]
fn an_edit_copies_only_the_records_it_changes() -> Result<()> {
    let mut db = Database::new()?;
    let library = db.create_library("lib")?;
    let mut cells = Vec::new();
    for index in 0..20 {
        let cell = db.create_cell(library, &format!("c{index}"))?;
        cells.push((cell, db.add_view(cell, ViewKind::Layout)?));
        if index > 0 {
            db.place_instance(cells[index].1, cells[index - 1].0, "below", Transform::default())?;
        }
    }
    let (first, top) = (cells[0].0, cells[19].1);
    let before = db.clone();
    assert_eq!(own_records(&db, &before), [0, 0, 0]);
    db.create_net(top, "n")?;
    assert_eq!(own_records(&db, &before), [0, 0, 1]);

    // A placement also changes how the two cells are nested, unless one like it is there already.
    let before = db.clone();
    let instance = db.place_instance(top, first, "far", Transform::default())?;
    assert_eq!(own_records(&db, &before), [0, 2, 1]);
    let before = db.clone();
    db.place_instance(top, first, "again", Transform::default())?;
    assert_eq!(own_records(&db, &before), [0, 1, 1]);
    let before = db.clone();
    db.remove_instance(top, instance)?;
    assert_eq!(own_records(&db, &before), [0, 1, 1]);

    let before = db.clone();
    db.create_cell(library, "new")?;
    assert_eq!(own_records(&db, &before), [1, 1, 0]);
    Ok(())
}

/// An edit that is refused, or that sets a value that is there already, leaves every record shared.
#[test]
fn an_edit_that_changes_nothing_copies_nothing() -> Result<()> {
    let mut db = Database::new()?;
    let library = db.create_library("lib")?;
    let (cell, master) = (db.create_cell(library, "a")?, db.create_cell(library, "b")?);
    let view = db.add_view(cell, ViewKind::Layout)?;
    let square = |size| Geometry::Rect(Rect { min: Point { x: 0, y: 0 }, max: Point { x: size, y: size } });
    let shape = db.insert_shape(view, LayerId(1), square(1))?;
    let instance = db.place_instance(view, master, "i", Transform::default())?;
    let net = db.create_net(view, "n")?;
    db.assign_net(view, shape, Some(net))?;
    db.set_parameter(view, instance, "w", "2u")?;
    let before = db.clone();

    assert_eq!(db.set_shape_geometry(view, shape, square(1))?, square(1));
    assert_eq!(db.set_shape_layer(view, shape, LayerId(1))?, LayerId(1));
    assert_eq!(db.assign_net(view, shape, Some(net))?, Some(net));
    assert_eq!(db.move_instance(view, instance, Transform::default())?, Transform::default());
    assert_eq!(db.set_parameter(view, instance, "w", "2u")?, Some("2u".into()));
    db.set_read_only(library, false)?;
    assert_eq!((own_records(&db, &before), &db), ([0, 0, 0], &before));

    let (no_shape, no_instance) = (ShapeId(999), InstanceId(999));
    let refused = |what: &str, result: Outcome| assert_eq!(result, Err(format!("no {what} in {view:?}")));
    refused("shape ShapeId(999)", outcome(db.set_shape_geometry(view, no_shape, square(2))));
    refused("shape ShapeId(999)", outcome(db.set_shape_layer(view, no_shape, LayerId(2))));
    refused("shape ShapeId(999)", outcome(db.assign_net(view, no_shape, None)));
    refused("net NetId(999)", outcome(db.assign_net(view, no_shape, Some(NetId(999)))));
    refused("shape ShapeId(999)", outcome(db.remove_shape(view, no_shape)));
    refused("instance InstanceId(999)", outcome(db.move_instance(view, no_instance, Transform::default())));
    refused("instance InstanceId(999)", outcome(db.set_parameter(view, no_instance, "w", "3u")));
    refused("instance InstanceId(999)", outcome(db.remove_instance(view, no_instance)));
    assert_eq!((own_records(&db, &before), &db), ([0, 0, 0], &before));

    // At the end of the revision counter every change is refused, and what is no change is not.
    db.revision = Revision(u64::MAX);
    let before = db.clone();
    let full = |result: Outcome| assert!(result.as_ref().is_err_and(|reason| reason.contains("Overflow")), "{result:?}");
    full(outcome(db.set_shape_geometry(view, shape, square(2))));
    full(outcome(db.set_shape_layer(view, shape, LayerId(2))));
    full(outcome(db.assign_net(view, shape, None)));
    full(outcome(db.remove_shape(view, shape)));
    full(outcome(db.move_instance(view, instance, Transform { offset: Point { x: 1, y: 0 }, ..Transform::default() })));
    full(outcome(db.set_parameter(view, instance, "w", "3u")));
    full(outcome(db.set_parameter(view, instance, "l", "1u")));
    full(outcome(db.set_read_only(library, true)));
    db.set_shape_layer(view, shape, LayerId(1))?;
    db.set_read_only(library, false)?;
    assert_eq!((own_records(&db, &before), &db), ([0, 0, 0], &before));

    // The value of another parameter is a change.
    db.revision = Revision(1);
    assert_eq!(db.set_parameter(view, instance, "l", "2u")?, None);
    assert_eq!(db.set_parameter(view, instance, "l", "2u")?, Some("2u".into()));
    assert_eq!(db.revision, Revision(2));
    Ok(())
}
