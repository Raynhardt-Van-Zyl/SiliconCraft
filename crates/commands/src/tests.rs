use siliconcraft_geometry::{Point, Rect};

use super::*;

mod abstracts;
mod edits;

const METAL1: LayerId = LayerId(1);

fn rect(x1: i64, y1: i64) -> Geometry {
    Geometry::Rect(Rect { min: Point { x: 0, y: 0 }, max: Point { x: x1, y: y1 } })
}

fn transaction(database: &Database, label: &str, commands: Vec<Command>) -> Result<Transaction> {
    Ok(Transaction { label: label.to_string(), origin: Origin::Person, base: database.revision()?, commands })
}

fn empty_database_at_revision(revision: u64) -> Result<Database> {
    let mut parts = Database::new()?.to_parts();
    parts.revision = Revision(revision);
    Database::from_parts(parts)
}

/// A library with a cell `top` and its layout view, built through commands.
fn setup(history: &mut History, database: &mut Database) -> Result<(CellId, ViewId)> {
    let created = history.commit(database, transaction(database, "library", vec![Command::CreateLibrary { name: "lib".into() }])?)?.created;
    let [Created::Library(library)] = created[..] else {
        return Err(Refusal::invalid("test", "expected one library"));
    };
    let created = history.commit(database, transaction(database, "cell", vec![Command::CreateCell { library, name: "top".into() }])?)?.created;
    let [Created::Cell(cell)] = created[..] else {
        return Err(Refusal::invalid("test", "expected one cell"));
    };
    let created = history.commit(database, transaction(database, "view", vec![Command::AddView { cell, kind: ViewKind::Layout }])?)?.created;
    let [Created::View(view)] = created[..] else {
        return Err(Refusal::invalid("test", "expected one view"));
    };
    Ok((cell, view))
}

#[test]
fn append_layouts_resolves_batch_local_masters_and_refuses_bad_indices_atomically() -> Result<()> {
    let mut database = Database::new()?;
    let library = database.create_library("import")?;
    let mut history = History::new()?;
    let parent = |master| LayoutDefinition {
        name: "PARENT".into(),
        shapes: vec![],
        placements: vec![LayoutPlacement { name: "child".into(), master, transform: Transform::default(), array: None }],
    };
    let child = LayoutDefinition { name: "CHILD".into(), shapes: vec![(METAL1, rect(6, 8))], placements: vec![] };
    let before = database.clone();
    let invalid = transaction(&database, "bad batch", vec![Command::AppendLayouts { library, layouts: vec![parent(2), child.clone()] }])?;
    assert!(matches!(history.commit(&mut database, invalid), Err(Refusal::Invalid { reason, .. }) if reason.contains("master index 2")));
    assert_eq!(database, before);
    assert!(history.audit_log()?.is_empty());

    let command = Command::AppendLayouts { library, layouts: vec![parent(1), child] };
    let good = transaction(&database, "forward layout batch", vec![command])?;
    let preview = history.preview(&database, &good)?;
    assert_eq!(database, before);
    let changes = history.commit(&mut database, good)?;
    assert_eq!(changes, preview.changes);
    let [Created::Cell(parent), Created::View(view), Created::Cell(child), Created::View(_), Created::Instance(instance), Created::Shape(_)] =
        changes.created[..]
    else {
        return Err(Refusal::invalid("test", "unexpected layout batch creations"));
    };
    assert_eq!(changes.cells, [parent, child]);
    assert_eq!(database.view(view)?.instances[&instance].master, child);
    assert_eq!(database.flatten(view)?.len(), 1);
    Ok(())
}

#[test]
fn a_transaction_applies_all_its_commands_or_none() -> Result<()> {
    let (mut history, mut database) = (History::new()?, Database::new()?);
    let (cell, view) = setup(&mut history, &mut database)?;
    let before = database.clone();
    let audit_before = history.audit_log()?;
    let doomed = transaction(
        &database,
        "two shapes and a bad one",
        vec![
            Command::AddShape { view, layer: METAL1, geometry: rect(1, 1) },
            Command::AddShape { view, layer: METAL1, geometry: rect(2, 2) },
            Command::RemoveShape { view, shape: ShapeId(999) },
        ],
    )?;
    assert!(matches!(history.commit(&mut database, doomed), Err(Refusal::Invalid { .. })));
    assert_eq!(database, before, "nothing changed");
    assert_eq!(history.audit_log()?, audit_before, "nothing was logged");
    let good = transaction(
        &database,
        "two shapes",
        vec![Command::AddShape { view, layer: METAL1, geometry: rect(1, 1) }, Command::AddShape { view, layer: METAL1, geometry: rect(2, 2) }],
    )?;
    let changes = history.commit(&mut database, good)?;
    assert_eq!(database.view(view)?.shapes.len(), 2);
    assert_eq!(changes.cells, vec![cell]);
    assert_eq!(changes.views, vec![view]);
    assert_eq!(changes.created.len(), 2);
    assert_eq!(changes.revision, database.revision()?);
    Ok(())
}

#[test]
fn a_transaction_that_runs_out_of_revisions_leaves_no_partial_changes() -> Result<()> {
    let (mut history, mut database) = (History::new()?, empty_database_at_revision(u64::MAX - 3)?);
    let earlier = transaction(&database, "earlier", vec![Command::CreateLibrary { name: "earlier".into() }])?;
    history.commit(&mut database, earlier)?;
    history.undo(&mut database, Origin::Person)?;
    assert_eq!(database.revision()?, Revision(u64::MAX - 1));
    let before = database.clone();
    let audit = history.audit_log()?;
    let doomed = transaction(
        &database,
        "two libraries",
        vec![Command::CreateLibrary { name: "first".into() }, Command::CreateLibrary { name: "second".into() }],
    )?;

    assert!(matches!(history.preview(&database, &doomed), Err(Refusal::Overflow { .. })));
    assert!(matches!(history.commit(&mut database, doomed), Err(Refusal::Overflow { .. })));
    assert_eq!(database, before);
    assert_eq!(history.audit_log()?, audit);
    assert_eq!(history.current, Some(Revision(u64::MAX - 1)));
    assert!(!history.can_undo());
    assert!(history.can_redo());

    let redone = history.redo(&mut database, Origin::Person)?;
    assert_eq!(redone.map(|changes| changes.revision), Some(Revision(u64::MAX)));
    assert_eq!(database.libraries().map(|library| library.name.as_str()).collect::<Vec<_>>(), ["earlier"]);
    Ok(())
}

#[test]
fn a_stale_transaction_is_a_conflict() -> Result<()> {
    let (mut history, mut database) = (History::new()?, Database::new()?);
    let (_, view) = setup(&mut history, &mut database)?;
    let first = transaction(&database, "first", vec![Command::CreateNet { view, name: "a".into() }])?;
    let second = transaction(&database, "second", vec![Command::CreateNet { view, name: "b".into() }])?;
    history.commit(&mut database, first)?;
    assert!(matches!(history.commit(&mut database, second.clone()), Err(Refusal::Conflict { .. })));
    assert!(matches!(history.preview(&database, &second), Err(Refusal::Conflict { .. })));
    Ok(())
}

#[test]
fn a_preview_reports_without_changing_anything() -> Result<()> {
    let (mut history, mut database) = (History::new()?, Database::new()?);
    let (cell, view) = setup(&mut history, &mut database)?;
    let before = database.clone();
    let planned = transaction(&database, "shape", vec![Command::AddShape { view, layer: METAL1, geometry: rect(1, 1) }])?;
    let preview = history.preview(&database, &planned)?;
    assert_eq!(database, before);
    assert_eq!(preview.changes.cells, vec![cell]);
    assert!(preview.warnings.is_empty());
    // The preview predicts the commit exactly.
    assert_eq!(history.commit(&mut database, planned)?, preview.changes);
    let empty = transaction(&database, "nothing", Vec::new())?;
    assert_eq!(history.preview(&database, &empty)?.warnings.len(), 1);
    Ok(())
}

#[test]
fn undo_and_redo_restore_states_without_rewinding() -> Result<()> {
    let (mut history, mut database) = (History::new()?, Database::new()?);
    let (_, view) = setup(&mut history, &mut database)?;
    let without = database.view(view)?.clone();
    let add = transaction(&database, "shape", vec![Command::AddShape { view, layer: METAL1, geometry: rect(1, 1) }])?;
    let added = history.commit(&mut database, add)?;
    let with = database.view(view)?.clone();
    let Some(undone) = history.undo(&mut database, Origin::Person)? else {
        return Err(Refusal::invalid("test", "nothing undone"));
    };
    assert_eq!(database.view(view)?, &without);
    assert!(undone.revision > added.revision, "undo moves the revision forward");
    assert_eq!(undone.views, vec![view]);
    let Some(redone) = history.redo(&mut database, Origin::Person)? else {
        return Err(Refusal::invalid("test", "nothing redone"));
    };
    assert_eq!(database.view(view)?, &with);
    assert!(redone.revision > undone.revision);
    // Undo, then a new edit: redo is gone, and the undone shape's id is not reused.
    history.undo(&mut database, Origin::Person)?;
    let again = transaction(&database, "another", vec![Command::AddShape { view, layer: METAL1, geometry: rect(3, 3) }])?;
    let created = history.commit(&mut database, again)?.created;
    assert!(!history.can_redo());
    assert!(created[0] > added.created[0]);
    Ok(())
}

#[test]
fn undo_with_nothing_to_undo_is_none() -> Result<()> {
    for revision in [0, u64::MAX] {
        let (mut history, mut database) = (History::new()?, empty_database_at_revision(revision)?);
        let empty = transaction(&database, "nothing", Vec::new())?;
        assert_eq!(history.commit(&mut database, empty)?.revision, Revision(revision));
        assert!(history.audit_log()?.is_empty());
        assert_eq!(history.undo(&mut database, Origin::Person)?, None);
        assert_eq!(history.redo(&mut database, Origin::Person)?, None);
    }
    Ok(())
}

#[test]
fn undo_overflow_keeps_the_design_and_history() -> Result<()> {
    let (mut history, mut database) = (History::new()?, empty_database_at_revision(u64::MAX - 1)?);
    let transaction = transaction(&database, "library", vec![Command::CreateLibrary { name: "lib".into() }])?;
    assert_eq!(history.commit(&mut database, transaction)?.revision, Revision(u64::MAX));
    let before = database.clone();
    let audit = history.audit_log()?;

    assert!(matches!(history.undo(&mut database, Origin::Person), Err(Refusal::Overflow { what: "commands::History::undo" })));
    assert_eq!(database, before);
    assert_eq!(history.audit_log()?, audit);
    assert_eq!(history.current, Some(Revision(u64::MAX)));
    assert_eq!(history.undo.len(), 1);
    assert!(!history.can_redo());
    Ok(())
}

#[test]
fn redo_overflow_keeps_the_design_and_history() -> Result<()> {
    let (mut history, mut database) = (History::new()?, empty_database_at_revision(u64::MAX - 2)?);
    let transaction = transaction(&database, "library", vec![Command::CreateLibrary { name: "lib".into() }])?;
    history.commit(&mut database, transaction)?;
    let undone = history.undo(&mut database, Origin::Person)?;
    assert_eq!(undone.map(|changes| changes.revision), Some(Revision(u64::MAX)));
    let before = database.clone();
    let audit = history.audit_log()?;

    assert!(matches!(history.redo(&mut database, Origin::Person), Err(Refusal::Overflow { what: "commands::History::redo" })));
    assert_eq!(database, before);
    assert_eq!(history.audit_log()?, audit);
    assert_eq!(history.current, Some(Revision(u64::MAX)));
    assert_eq!(history.redo.len(), 1);
    assert!(!history.can_undo());
    Ok(())
}

#[test]
fn undo_refuses_to_discard_changes_made_elsewhere() -> Result<()> {
    let (mut history, mut database) = (History::new()?, Database::new()?);
    let (_, view) = setup(&mut history, &mut database)?;
    database.create_net(view, "sneaky")?;
    assert!(matches!(history.undo(&mut database, Origin::Person), Err(Refusal::Conflict { .. })));
    // A new commit through the history accepts the outside change and drops the unsafe older steps.
    let next = transaction(&database, "net", vec![Command::CreateNet { view, name: "n".into() }])?;
    history.commit(&mut database, next)?;
    history.undo(&mut database, Origin::Person)?;
    assert!(!history.can_undo());
    assert_eq!(database.view(view)?.nets.len(), 1, "the outside change survives");
    Ok(())
}

#[test]
fn the_audit_log_records_who_did_what() -> Result<()> {
    let (mut history, mut database) = (History::new()?, Database::new()?);
    let (_, view) = setup(&mut history, &mut database)?;
    let agent = Origin::Agent { client: "test-client".into() };
    let mut net = transaction(&database, "agent net", vec![Command::CreateNet { view, name: "n".into() }])?;
    net.origin = agent.clone();
    history.commit(&mut database, net)?;
    history.undo(&mut database, Origin::Person)?;
    let log = history.audit_log()?;
    let tail: Vec<_> = log.iter().rev().take(2).map(|e| (e.action, e.label.as_str(), e.origin.clone())).collect();
    assert_eq!(tail, vec![(AuditAction::Undo, "agent net", Origin::Person), (AuditAction::Commit, "agent net", agent)]);
    assert!(log.windows(2).all(|w| w[0].revision < w[1].revision), "revisions only increase");
    Ok(())
}

#[test]
fn commands_have_stable_names_and_validate_on_a_copy() -> Result<()> {
    let (mut history, mut database) = (History::new()?, Database::new()?);
    let (_, view) = setup(&mut history, &mut database)?;
    let command = Command::CreateNet { view, name: "n".into() };
    assert_eq!(command.name()?, "net.create");
    assert_eq!(command.permission()?, Permission::Edit);
    let before = database.clone();
    command.validate(&database)?;
    assert_eq!(database, before);
    assert!(Command::RemoveShape { view, shape: ShapeId(999) }.validate(&database).is_err());
    Ok(())
}

/// Undo keeps whole copies of the design, so a large design can take back fewer transactions, and always
/// the last one.
#[test]
fn undo_keeps_fewer_steps_of_a_large_design() -> Result<()> {
    let (mut history, mut database) = (History::new()?, Database::new()?);
    let (_, view) = setup(&mut history, &mut database)?;
    let draw = |history: &mut History, database: &mut Database, count: usize| -> Result<()> {
        let commands = vec![Command::AddShape { view, layer: METAL1, geometry: rect(1, 1) }; count];
        history.commit(database, transaction(database, "draw", commands)?).map(|_| ())
    };
    let undo_all = |history: &mut History, database: &mut Database| -> Result<usize> {
        let mut undone = 0;
        while history.undo(database, Origin::Person)?.is_some() {
            undone += 1;
        }
        Ok(undone)
    };
    draw(&mut history, &mut database, 1000)?;
    // Room for copies of 1000, 1001 and 1002 shapes. The small steps before them do not fit too.
    let step = snapshot_bytes(&database, &[database.view(view)?.cell], &[view]);
    history.undo_bytes = 3 * step + (1 + 2) * 2 * size_of::<Shape>();
    for _ in 0..3 {
        draw(&mut history, &mut database, 1)?;
    }
    assert_eq!(undo_all(&mut history, &mut database)?, 3);
    assert_eq!(database.view(view)?.shapes.len(), 1000, "the first step left is after the large one");
    // The steps take as much room when they are made again: with one more, only the last two fit.
    while history.redo(&mut database, Origin::Person)?.is_some() {}
    draw(&mut history, &mut database, 1)?;
    assert_eq!(undo_all(&mut history, &mut database)?, 2);
    assert_eq!(database.view(view)?.shapes.len(), 1002);
    history.undo_bytes = 0;
    draw(&mut history, &mut database, 1)?;
    assert_eq!(undo_all(&mut history, &mut database)?, 1, "the last transaction can always be undone");
    Ok(())
}

/// Snapshots share the views that a step leaves alone, so a large view costs nothing while another is edited.
#[test]
fn edits_beside_a_large_view_keep_their_steps() -> Result<()> {
    let (mut history, mut database) = (History::new()?, Database::new()?);
    let (_, large) = setup(&mut history, &mut database)?;
    let library = database.create_library("beside")?;
    let cell = database.create_cell(library, "small")?;
    let small = database.add_view(cell, ViewKind::Layout)?;
    for _ in 0..1000 {
        database.insert_shape(large, METAL1, rect(1, 1))?;
    }
    let of_large = snapshot_bytes(&database, &[database.view(large)?.cell], &[large]);
    history.undo_bytes = of_large;
    for _ in 0..40 {
        let commands = vec![Command::AddShape { view: small, layer: METAL1, geometry: rect(1, 1) }];
        let transaction = transaction(&database, "draw", commands)?;
        history.commit(&mut database, transaction)?;
    }
    let mut undone = 0;
    while history.undo(&mut database, Origin::Person)?.is_some() {
        undone += 1;
    }
    assert_eq!(undone, 40);
    assert!(database.view(small)?.shapes.is_empty());
    Ok(())
}

/// The estimate counts what a design is made of. Its limit is far above the designs of the other tests.
#[test]
fn the_size_of_a_copy_counts_every_kind_of_content() -> Result<()> {
    let (mut history, mut database) = (History::new()?, Database::new()?);
    let copy_bytes = |database: &Database| {
        let cells: Vec<_> = database.libraries().flat_map(|library| library.cells.clone()).collect();
        let views: Vec<_> = cells.iter().filter_map(|&cell| database.cell(cell).ok()).flat_map(|cell| cell.views.clone()).collect();
        snapshot_bytes(database, &cells, &views)
    };
    assert_eq!((history.undo_bytes, copy_bytes(&database)), (1 << 30, 0));
    let (_, view) = setup(&mut history, &mut database)?;
    let library = database.create_library("a")?;
    let long = "x".repeat(1000);
    let mut last = copy_bytes(&database);
    let mut grew = |database: &Database, least: usize| {
        let bytes = copy_bytes(database);
        let grown = bytes - last;
        last = bytes;
        assert!((least..least + 1000).contains(&grown), "{grown} for {least}");
    };
    let master = database.create_cell(library, &long)?;
    grew(&database, 1000);
    let outline = vec![Point { x: 0, y: 0 }; 1000];
    let path = siliconcraft_geometry::Path { points: outline.clone(), width: 2, end: siliconcraft_geometry::PathEnd::Flush };
    for (geometry, bytes) in [
        (Geometry::Polygon(siliconcraft_geometry::Polygon { points: outline }), 16_000),
        (Geometry::Path(path), 16_000),
        (Geometry::Label { at: Point { x: 0, y: 0 }, text: long.clone() }, 1000),
        (rect(1, 1), 2 * size_of::<Shape>()),
    ] {
        database.insert_shape(view, METAL1, geometry)?;
        grew(&database, bytes);
    }
    let instance = database.place_instance(view, master, &long, Transform::default())?;
    grew(&database, 1000);
    database.set_parameter(view, instance, &long, &long)?;
    grew(&database, 2000);
    let net = database.create_net(view, &long)?;
    grew(&database, 1000);
    database.create_port(view, &long, net, PortDirection::Input)?;
    grew(&database, 1000);

    // The record of an abstract: its structure, its sites, and the shapes outside the first PORT block.
    let mut abstract_bytes = |change: &dyn Fn(&mut AbstractDefinition)| -> Result<usize> {
        let mut definition = abstracts::definition("a");
        change(&mut definition);
        let library = database.create_library(&format!("library {}", database.revision()?.0))?;
        let before = copy_bytes(&database);
        database.append_abstract(library, &definition)?;
        Ok(copy_bytes(&database) - before)
    };
    let plain = abstract_bytes(&|_| ())?;
    assert_eq!(abstract_bytes(&|definition| definition.foreign = Some(long.clone()))?, plain + 999);
    assert_eq!(abstract_bytes(&|definition| definition.sites = vec![long.clone(); 2])?, plain + 2 * (size_of::<String>() + 1000));
    let blocks = 100 * (2 * size_of::<Shape>() + size_of::<LaterPort>());
    assert_eq!(abstract_bytes(&|definition| definition.pins[0].ports = vec![vec![(METAL1, rect(1, 1))]; 101])?, plain + blocks);
    let clock = |definition: &mut AbstractDefinition| definition.pins[0].attributes.usage = siliconcraft_database::PinUse::Clock;
    assert_eq!(abstract_bytes(&clock)?, plain + size_of::<AbstractPin>());
    Ok(())
}

/// A long transaction says which of its commands was refused.
#[test]
fn a_refused_command_is_named_by_its_position() -> Result<()> {
    let (mut history, mut database) = (History::new()?, Database::new()?);
    let (_, view) = setup(&mut history, &mut database)?;
    let draw = |x: i64| Command::AddShape { view, layer: METAL1, geometry: rect(x, 1) };
    let mut reason = |commands: Vec<Command>| -> Result<String> {
        let transaction = transaction(&database, "draw", commands)?;
        let previewed = history.preview(&database, &transaction).err();
        match history.commit(&mut database, transaction) {
            Err(refusal @ Refusal::Invalid { .. }) if previewed.as_ref() == Some(&refusal) => Ok(refusal.to_string()),
            other => Err(Refusal::invalid("test", format!("{other:?}, previewed {previewed:?}"))),
        }
    };
    let several = reason(vec![draw(1), draw(2), draw(-1), draw(3)])?;
    assert!(several.ends_with("refused invalid input: command 3 of 4 (layout.create_shape): an inverted rectangle"), "{several}");
    let alone = reason(vec![draw(-1)])?;
    assert!(alone.ends_with("refused invalid input: an inverted rectangle"), "{alone}");
    Ok(())
}

#[test]
fn undo_is_bounded() -> Result<()> {
    let (mut history, mut database) = (History::new()?, Database::new()?);
    let (_, view) = setup(&mut history, &mut database)?;
    for i in 0..UNDO_LIMIT + 5 {
        let t = transaction(&database, "net", vec![Command::CreateNet { view, name: format!("n{i}") }])?;
        history.commit(&mut database, t)?;
    }
    let mut undone = 0;
    while history.undo(&mut database, Origin::Person)?.is_some() {
        undone += 1;
    }
    assert_eq!(undone, UNDO_LIMIT);
    Ok(())
}
